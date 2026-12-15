//! Navigation IR for supplied scripts. Retains original renderings and records provenance.
use devx_unity_schema::{ObjectId, ui::UiPanelDoc};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

pub const API: &[(&str, &str)] = &[
    ("GameObject.SetActive", "set_active"),
    ("Transform.localPosition", "Transform::translation"),
    ("Transform.localRotation", "Transform::rotation"),
    ("MonoBehaviour.StartCoroutine", "start_coroutine"),
    ("Time.deltaTime", "UnityTime::delta"),
    ("Time.timeScale", "UnityTime::time_scale"),
    ("Object.Instantiate", "scenes::instantiate"),
    (
        "SceneManager.LoadSceneAsync",
        "scenes::SceneManager::stream",
    ),
    ("Resources.Load", "AssetServer::load"),
    ("UnityEvent.Invoke", "UnityEvent::invoke"),
    ("Animator.SetTrigger", "AnimatorSimState::fire_trigger"),
    ("Physics.Raycast", "physics::PhysicsWorld::raycast"),
    (
        "Physics.OverlapSphere",
        "physics::PhysicsWorld::overlap_sphere",
    ),
    (
        "NavMesh.CalculatePath",
        "navigation::NavMesh::calculate_path",
    ),
    (
        "NavMeshAgent.SetDestination",
        "navigation::NavMeshAgent::set_destination",
    ),
    (
        "CharacterController.Move",
        "physics::CharacterController::displacement",
    ),
    ("AudioSource.Play", "environment::AudioSource::playing"),
];
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    pub ty: String,
    pub offset: i32,
    pub is_static: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Method {
    pub index: usize,
    pub name: String,
    pub signature: String,
    pub rva: u64,
    pub body_size: usize,
    pub is_abstract: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Symbol {
    Type,
    Field(usize),
    Method(usize),
    Component(ObjectId),
    Resource(ObjectId),
    Api(String),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Link {
    pub from: Symbol,
    pub to: Symbol,
    pub evidence: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Script {
    pub assembly: String,
    pub name: String,
    pub base: String,
    pub fields: Vec<Field>,
    pub methods: Vec<Method>,
    #[serde(default)]
    pub csharp: String,
    #[serde(default)]
    pub pseudo_c: String,
    #[serde(default)]
    pub links: Vec<Link>,
    #[serde(default)]
    pub diagnostics: Vec<String>,
}
impl Script {
    /// Identifier hits are deliberately labelled as candidates. Overloads remain separate.
    pub fn index(&mut self) {
        self.links.clear();
        self.diagnostics.clear();
        self.diagnostics.push(
            "Recovered method bodies are unverified. Identifier matches are candidates.".into(),
        );
        for i in 0..self.fields.len() {
            self.links.push(Link {
                from: Symbol::Type,
                to: Symbol::Field(i),
                evidence: "metadata".into(),
            })
        }
        for m in &self.methods {
            self.links.push(Link {
                from: Symbol::Type,
                to: Symbol::Method(m.index),
                evidence: "metadata".into(),
            });
            if !m.is_abstract && (m.rva == 0 || m.body_size == 0) {
                self.diagnostics
                    .push(format!("Method {} has no confirmed body", m.index));
            }
        }
        let mut method = Symbol::Type;
        for mut line in self.pseudo_c.lines() {
            if let Some((id, body)) = self
                .methods
                .iter()
                .filter(|m| !m.signature.is_empty())
                .find_map(|m| {
                    line.split_once(&m.signature)
                        .map(|(_, body)| (m.index, body))
                })
            {
                method = Symbol::Method(id);
                // The opening brace and the entire body may share the signature line.
                line = body;
            }
            for word in line
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .filter(|s| !s.is_empty())
            {
                let hits = self
                    .fields
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| f.name == word)
                    .map(|(i, _)| Symbol::Field(i))
                    .chain(
                        self.methods
                            .iter()
                            .filter(|m| m.name == word)
                            .map(|m| Symbol::Method(m.index)),
                    );
                for to in hits {
                    if to != method {
                        self.links.push(Link {
                            from: method.clone(),
                            to,
                            evidence: "identifier candidate".into(),
                        })
                    }
                }
            }
            for &(unity, runtime) in API {
                if line.contains(unity) {
                    self.links.push(Link {
                        from: method.clone(),
                        to: Symbol::Api(unity.into()),
                        evidence: runtime.into(),
                    })
                }
            }
        }
    }
    pub fn bind_panel(&mut self, doc: &UiPanelDoc) {
        for b in &doc.script_bindings {
            if self.name != b.script_name && self.name.rsplit('.').next() != Some(&b.script_name) {
                continue;
            }
            let field = self
                .fields
                .iter()
                .position(|f| f.name == b.field_name)
                .map_or(Symbol::Type, Symbol::Field);
            let mut source = field;
            if let Some(id) = b.owner_component_ref.and_then(|r| doc.identity(r)) {
                let to = Symbol::Component(id);
                self.links.push(Link {
                    from: source,
                    to: to.clone(),
                    evidence: b.field_name.clone(),
                });
                source = to;
            }
            if let Some(id) = b.target_go_ref.and_then(|r| doc.identity(r)) {
                self.links.push(Link {
                    from: source,
                    to: Symbol::Resource(id),
                    evidence: format!("{} {:?} in {}", b.field_name, b.slot_index, doc.name),
                })
            } else {
                self.diagnostics.push(format!(
                    "Missing source identity for {} in {}",
                    b.field_name, doc.name
                ))
            }
        }
    }
    pub fn neighbors<'a>(&'a self, symbol: &'a Symbol) -> impl Iterator<Item = &'a Link> {
        self.links
            .iter()
            .filter(move |l| &l.from == symbol || &l.to == symbol)
    }
    pub fn render(&self, format: &str) -> Result<String, String> {
        match format {
            "ir" => serde_json::to_string_pretty(self).map_err(|e| e.to_string()),
            "csharp" if !self.csharp.is_empty() => Ok(self.csharp.clone()),
            "pseudo-c" if !self.pseudo_c.is_empty() => Ok(self.pseudo_c.clone()),
            "rust" => Ok(self.scaffold()),
            _ => Err(format!("unavailable script view {format}")),
        }
    }
    fn scaffold(&self) -> String {
        fn ident(s: &str) -> String {
            s.chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect()
        }
        let mut out = format!(
            "// UNVERIFIED scaffold. Check field types and implement all method bodies.\n#[derive(Default)]\npub struct Script_{} {{\n",
            ident(&self.name)
        );
        for (i, f) in self.fields.iter().enumerate() {
            let ty = match f.ty.as_str() {
                "float" | "System.Single" => "f32",
                "int" | "System.Int32" => "i32",
                "string" | "System.String" => "String",
                "bool" | "System.Boolean" => "bool",
                _ => "Option<()>",
            };
            writeln!(
                out,
                "    // UNVERIFIED {:?}, static = {}",
                f.ty, f.is_static
            )
            .unwrap();
            writeln!(out, "    pub field_{i}_{}: {ty},", ident(&f.name)).unwrap();
        }
        writeln!(out, "}}\nimpl Script_{} {{", ident(&self.name)).unwrap();
        for (i, m) in self.methods.iter().enumerate() {
            writeln!(out,"    // UNVERIFIED {:?} at {:#x}\n    pub fn method_{i}_{}(&mut self) {{ todo!(\"UNVERIFIED\") }}",m.signature,m.rva,ident(&m.name)).unwrap();
        }
        out.push_str("}\n");
        out
    }
}
