//! Turns the binary's View classes into ledger features.

use super::{Feature, Kind, Method, MethodStatus, Source, Status, Target};
use devx_scripts::bindings::opened_panel;
use devx_scripts::il2cpp::Il2CppDumpReport;
use devx_scripts::index::{ScriptIndex, UseKind};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// A panel class as found in the binary and the game's installed assets.
#[derive(Debug, Default)]
pub struct PanelClass {
    pub id: String,
    /// Dotted, as the script index writes it.
    pub class: String,
    /// The nearest base that is itself a panel.
    pub base: Option<String>,
    pub bundle: Option<String>,
    /// The game already has the panel's JSON.
    pub installed: bool,
}

/// The classes of one assembly that derive from `View`, the game's panel base.
pub fn panel_classes(report: &Il2CppDumpReport, assembly: &str) -> Vec<PanelClass> {
    let mut found = Vec::new();
    for ty in report.types.iter().filter(|t| t.assembly_name == assembly) {
        let mut parent = ty.parent.as_str();
        let mut bases = Vec::new();
        // Bounded so a damaged parent chain cannot loop.
        for _ in 0..16 {
            if parent.rsplit('.').next() == Some("View") {
                found.push((ty.full_name.replace('/', "."), ty.name.clone(), bases));
                break;
            }
            let Some(next) = report.type_named(parent) else {
                break;
            };
            bases.push(next.full_name.replace('/', "."));
            parent = &next.parent;
        }
    }
    // The short name is the panel's name; a repeated one needs the full name.
    let mut uses: BTreeMap<String, usize> = BTreeMap::new();
    for (_, name, _) in &found {
        *uses.entry(name.clone()).or_default() += 1;
    }
    let ids: BTreeMap<String, String> = found
        .iter()
        .map(|(class, name, _)| {
            let id = if uses[name] == 1 { name } else { class };
            (class.clone(), file_safe(id))
        })
        .collect();
    found
        .into_iter()
        .map(|(class, _, bases)| PanelClass {
            id: ids[&class].clone(),
            base: bases.iter().find_map(|b| ids.get(b).cloned()),
            class,
            bundle: None,
            installed: false,
        })
        .collect()
}

fn file_safe(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub(super) fn snake(id: &str) -> String {
    let chars: Vec<char> = id.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        let after_word = i > 0 && chars[i - 1].is_lowercase();
        let ends_acronym = i > 0
            && chars[i - 1].is_uppercase()
            && chars.get(i + 1).is_some_and(|n| n.is_lowercase());
        if c.is_uppercase() && (after_word || ends_acronym) && !out.ends_with('_') {
            out.push('_');
        }
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out
}

/// Generated forwarders the original's hotfix system adds to every class.
fn boilerplate(name: &str) -> bool {
    name == ".cctor" || name.contains("iFixBaseProxy")
}

/// The methods that carry the class's behaviour: its own, its lambdas' and its
/// coroutines'.
fn behaviour(index: &ScriptIndex, class: &str) -> Vec<(String, u64)> {
    let nested = format!("{class}.");
    let mut methods = Vec::new();
    for method in &index.methods {
        let name = method.name.as_str();
        if method.class == class {
            if !boilerplate(name) {
                methods.push((name.to_owned(), method.rva));
            }
        } else if let Some(inner) = method.class.strip_prefix(&nested) {
            // In a compiler-made holder only the bodies written by hand count.
            let compiler_made = inner.starts_with('<');
            let written = name.starts_with('<') || name == "MoveNext";
            if !boilerplate(name) && (!compiler_made && name != ".ctor" || written) {
                methods.push((format!("{inner}.{name}"), method.rva));
            }
        }
    }
    methods.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
    methods.dedup();
    methods
}

/// Distance in "can open" steps from what the game already has.
fn depths(features: &BTreeMap<String, Feature>) -> BTreeMap<&str, u32> {
    let roots: Vec<&str> = features
        .values()
        // The lobby is where the rebuilt game starts, ported or not.
        .filter(|f| f.status.usable() || f.id == "MainPanel")
        .map(|f| f.id.as_str())
        .collect();
    let mut depth: BTreeMap<&str, u32> = roots.iter().map(|id| (*id, 0)).collect();
    let mut queue: VecDeque<&str> = roots.into();
    while let Some(id) = queue.pop_front() {
        for opened in &features[id].source.opens {
            if let Some((key, _)) = features.get_key_value(opened)
                && !depth.contains_key(key.as_str())
            {
                depth.insert(key, depth[id] + 1);
                queue.push_back(key);
            }
        }
    }
    depth
}

/// Refreshes what the sources say about each panel and keeps everything that
/// records work: statuses, notes, checks, unknowns and extra dependencies.
pub fn plan(
    index: &ScriptIndex,
    classes: &[PanelClass],
    apk_sha256: &str,
    mut features: BTreeMap<String, Feature>,
) -> BTreeMap<String, Feature> {
    let mut uses: BTreeMap<u64, Vec<(UseKind, &str)>> = BTreeMap::new();
    for (rva, kind, value) in &index.uses {
        uses.entry(*rva).or_default().push((*kind, value));
    }
    let tables: BTreeMap<u64, &str> = index
        .methods
        .iter()
        .filter(|m| m.class.starts_with("cfg.") && m.name.starts_with("Get"))
        .map(|m| (m.rva, m.class.as_str()))
        .collect();
    for panel in classes {
        let found = behaviour(index, &panel.class);
        let mut opens = BTreeSet::new();
        let mut cfg_tables = BTreeSet::new();
        for &(_, rva) in &found {
            for (kind, value) in uses.get(&rva).into_iter().flatten() {
                if *kind == UseKind::Method {
                    opens.extend(opened_panel(value));
                }
            }
            for (_, to) in index.calls.range((rva, 0)..=(rva, u64::MAX)) {
                cfg_tables.extend(tables.get(to).map(|t| (*t).to_owned()));
            }
        }
        let feature = features.entry(panel.id.clone()).or_insert_with(|| Feature {
            id: panel.id.clone(),
            kind: Kind::Panel,
            title: panel.id.clone(),
            status: if panel.installed {
                Status::Installed
            } else {
                Status::Todo
            },
            priority: 0,
            wave: None,
            deps: panel.base.iter().cloned().collect(),
            source: Source::default(),
            cfg_tables: BTreeSet::new(),
            target: Target {
                module: format!("ported::{}", snake(&panel.id)),
                plugin: format!("{}Plugin", panel.id.replace('.', "")),
            },
            checks: Vec::new(),
            unknowns: Vec::new(),
            installed_sha256: None,
            blocked: String::new(),
        });
        let old = std::mem::take(&mut feature.source.methods);
        let methods = found
            .iter()
            .map(|(name, rva)| {
                let rva = format!("0x{rva:X}");
                // Addresses move between versions, so fall back on a unique name.
                let same = old.iter().find(|m| m.name == *name && m.rva == rva);
                let named = || {
                    let mut all = old.iter().filter(|m| m.name == *name);
                    all.next().filter(|_| all.next().is_none())
                };
                let before = same.or_else(named);
                Method {
                    name: name.clone(),
                    status: before.map_or(MethodStatus::Todo, |m| m.status),
                    note: before.map(|m| m.note.clone()).unwrap_or_default(),
                    rva,
                }
            })
            .collect();
        feature.source = Source {
            apk_sha256: apk_sha256.to_owned(),
            bundle: panel.bundle.clone(),
            class: panel.class.clone(),
            methods,
            opens,
        };
        feature.cfg_tables = cfg_tables;
    }
    let depth: BTreeMap<String, u32> = depths(&features)
        .into_iter()
        .map(|(id, d)| (id.to_owned(), d))
        .collect();
    for feature in features.values_mut() {
        // Depth first, then size; unreached panels come last.
        let size = feature.source.methods.len().min(999) as u32;
        feature.priority = depth.get(&feature.id).copied().unwrap_or(999) * 1000 + size;
    }
    features
}

#[cfg(test)]
mod tests {
    use super::*;
    use devx_scripts::index::IndexedMethod;

    fn method(rva: u64, class: &str, name: &str) -> IndexedMethod {
        IndexedMethod {
            rva,
            size: 4,
            assembly: "Assembly-CSharp.dll".to_owned(),
            class: class.to_owned(),
            name: name.to_owned(),
        }
    }

    fn panel(id: &str, installed: bool) -> PanelClass {
        PanelClass {
            id: id.to_owned(),
            class: format!("SC.UI.{id}"),
            installed,
            ..PanelClass::default()
        }
    }

    #[test]
    fn planning_twice_changes_nothing_and_keeps_recorded_work() {
        let mut index = ScriptIndex {
            methods: vec![
                method(0x10, "SC.UI.MainPanel", "onInit"),
                method(0x20, "SC.UI.MainPanel.<>c", "<onInit>b__0"),
                method(0x24, "SC.UI.MainPanel.<>c", ".ctor"),
                method(0x28, "SC.UI.MainPanel", "<>iFixBaseProxy_onInit"),
                method(0x30, "SC.UI.MailPanel", "onInit"),
                method(0x40, "cfg.ItemCfg", "Get"),
            ],
            ..ScriptIndex::default()
        };
        index.uses.insert((
            0x20,
            UseKind::Method,
            "ViewMgr.ShowView<MailPanel>".to_owned(),
        ));
        index.calls.insert((0x30, 0x40));
        let classes = [panel("MainPanel", true), panel("MailPanel", false)];
        let first = plan(&index, &classes, "apk", BTreeMap::new());
        let main = &first["MainPanel"];
        assert_eq!(main.status, Status::Installed);
        assert_eq!(
            main.source
                .methods
                .iter()
                .map(|m| &m.name)
                .collect::<Vec<_>>(),
            ["onInit", "<>c.<onInit>b__0"]
        );
        assert!(main.source.opens.contains("MailPanel"));
        assert_eq!(first["MailPanel"].priority, 1001);
        assert_eq!(first["MailPanel"].target.module, "ported::mail_panel");
        assert_eq!(
            first["MailPanel"].cfg_tables,
            BTreeSet::from(["cfg.ItemCfg".to_owned()])
        );
        assert_eq!(plan(&index, &classes, "apk", first.clone()), first);

        let mut worked = first;
        let mail = worked.get_mut("MailPanel").unwrap();
        mail.status = Status::Implemented;
        mail.source.methods[0].status = MethodStatus::Ported;
        index.methods[4].rva = 0x50;
        let moved = plan(&index, &classes, "newer", worked);
        assert_eq!(moved["MailPanel"].status, Status::Implemented);
        assert_eq!(
            moved["MailPanel"].source.methods[0].status,
            MethodStatus::Ported
        );
        assert_eq!(moved["MailPanel"].source.methods[0].rva, "0x50");
        assert_eq!(moved["MailPanel"].priority, 1);
    }

    #[test]
    fn plan_keeps_the_wave() {
        let index = ScriptIndex::default();
        let classes = [panel("MainPanel", true), panel("MailPanel", false)];
        let mut features = plan(&index, &classes, "apk", BTreeMap::new());
        assert_eq!(super::super::next(&features).unwrap().id, "MainPanel");
        features.get_mut("MailPanel").unwrap().wave = Some(1);
        let again = plan(&index, &classes, "newer", features);
        assert_eq!(again["MailPanel"].wave, Some(1));
        assert!(again["MailPanel"].priority > again["MainPanel"].priority);
        assert_eq!(super::super::next(&again).unwrap().id, "MailPanel");
    }

    #[test]
    fn the_lobby_stays_a_root_once_another_panel_is_ported() {
        let mut index = ScriptIndex {
            methods: vec![method(0x10, "SC.UI.MainPanel", "onInit")],
            ..ScriptIndex::default()
        };
        index.uses.insert((
            0x10,
            UseKind::Method,
            "ViewMgr.ShowView<StorePanel>".to_owned(),
        ));
        let classes = [
            panel("MainPanel", true),
            panel("MailPanel", false),
            panel("StorePanel", false),
        ];
        let mut features = plan(&index, &classes, "apk", BTreeMap::new());
        features.get_mut("MailPanel").unwrap().status = Status::Implemented;
        let again = plan(&index, &classes, "apk", features);
        assert_eq!(again["StorePanel"].priority, 1000);
    }

    #[test]
    fn module_names_are_snake_case() {
        for (id, expected) in [
            ("MailPanel", "mail_panel"),
            ("SDKLoginPanel", "sdk_login_panel"),
            ("BattlePanel_Talent", "battle_panel_talent"),
            ("m_lefttop", "m_lefttop"),
            ("WorldCup2022BetPanel", "world_cup2022bet_panel"),
        ] {
            assert_eq!(snake(id), expected);
        }
    }
}
