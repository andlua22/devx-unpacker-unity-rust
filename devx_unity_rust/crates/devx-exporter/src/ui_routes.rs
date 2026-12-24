//! `ui_routes.json`: for every component that registers listeners, which field
//! and slot each one is on, which method it calls, and what that method can
//! open or send. Read from ARM64; nothing is inferred from names.

use devx_scripts::{
    bindings::read_references, il2cpp::Il2CppDumpReport, il2cpp::Il2CppRecoveredType,
};
use devx_unity_schema::ui::UiPanelDoc;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Debug, Serialize)]
pub struct Route {
    pub target: String,
    /// Root `GameObjectData` slot of the target field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot_index: Option<usize>,
    pub event: String,
    pub callback: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rva: Option<u64>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub opens: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub sends: BTreeSet<String>,
}

#[derive(Debug, Serialize)]
pub struct Controller {
    pub class: String,
    pub routes: Vec<Route>,
    pub slots: Vec<devx_script_ir::SlotField>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct UiRoutes {
    /// What an absent entry does not mean.
    pub limitations: [&'static str; 3],
    pub routes: usize,
    pub resolved_callbacks: usize,
    pub slots_from_arm64: usize,
    pub slots_by_name: usize,
    pub controllers: Vec<Controller>,
}

/// Components only: listeners are registered by `MonoBehaviour`s.
fn is_component(report: &Il2CppDumpReport, ty: &Il2CppRecoveredType) -> bool {
    let mut parent = ty.parent.as_str();
    // Bounded so a damaged parent chain cannot loop.
    for _ in 0..16 {
        if parent.rsplit('.').next() == Some("MonoBehaviour") {
            return true;
        }
        let Some(next) = report.type_named(parent) else {
            break;
        };
        parent = &next.parent;
    }
    false
}

pub fn ui_routes(
    report: &Il2CppDumpReport,
    assembly: &str,
    panels: &BTreeMap<String, UiPanelDoc>,
) -> Result<UiRoutes, String> {
    let in_assembly = |t: &&Il2CppRecoveredType| t.assembly_name == assembly;
    // Metadata usages name a nested type with a dot; the report uses `/`.
    let by_dotted: HashMap<String, usize> = report
        .types
        .iter()
        .filter(in_assembly)
        .map(|t| (t.full_name.replace('/', "."), t.type_def_index))
        .collect();
    let mut types: Vec<_> = report
        .types
        .iter()
        .filter(in_assembly)
        .filter(|t| is_component(report, t))
        .collect();
    types.sort_by(|a, b| a.full_name.cmp(&b.full_name));
    // type -> name -> its body, or `None` when overloads share the name.
    let mut members: HashMap<usize, HashMap<String, Option<(u64, usize)>>> = HashMap::new();
    let mut out = UiRoutes {
        limitations: [
            "opens: panels the callback's own body references; its branches decide which, \
             and panels opened through another method are not followed.",
            "sends: only message classes whose metadata slot is named; slots this binary \
             holds already initialised are not, so an empty list means unknown (IL-1).",
            "routes: registrations in the ARM64 of components of one assembly. Not \
             prefab-serialised calls or ones made inside lambdas; a target of `unknown` \
             is a parameter, local or created object, such as a list cell.",
        ],
        ..Default::default()
    };
    for ty in types {
        let mut script = report
            .controller_ir(ty.type_def_index)
            .map_err(|e| format!("{}: {e}", ty.full_name))?;
        let simple = ty.full_name.rsplit('.').next().unwrap_or(&ty.full_name);
        if let Some(panel) = panels.get(simple) {
            script.bind_panel(panel);
        }
        if script.handlers.is_empty() && script.controller.is_empty() {
            continue;
        }
        let slot_of: HashMap<&str, usize> = script
            .controller
            .iter()
            .map(|c| (c.field.as_str(), c.slot))
            .collect();
        let mut routes = Vec::new();
        for handler in &script.handlers {
            let mut route = Route {
                target: handler.target.clone(),
                slot_index: slot_of.get(handler.target.as_str()).copied(),
                event: handler.event.clone(),
                callback: handler.callback.clone(),
                rva: None,
                opens: BTreeSet::new(),
                sends: BTreeSet::new(),
            };
            let own = handler.method_index.and_then(|index| {
                let method = script.methods.iter().find(|m| m.index == index)?;
                Some((method.rva, method.body_size))
            });
            let mut body = own;
            if body.is_none()
                && let Some((owner, method)) = handler.callback.rsplit_once('.')
                && let Some(&index) = by_dotted.get(owner)
                && index != ty.type_def_index
            {
                if let std::collections::hash_map::Entry::Vacant(entry) = members.entry(index) {
                    let mut found = HashMap::new();
                    for m in report.list_type_methods(index).map_err(|e| e.to_string())? {
                        found
                            .entry(m.name)
                            .and_modify(|body| *body = None)
                            .or_insert(Some((m.rva, m.body_size)));
                    }
                    entry.insert(found);
                }
                body = members[&index].get(method).copied().flatten();
            }
            if let Some((rva, size)) = body
                && rva != 0
                && size != 0
            {
                let listing = report
                    .method_listing(rva, size)
                    .map_err(|e| e.to_string())?;
                read_references(&listing, &mut route.opens, &mut route.sends);
                route.rva = Some(rva);
            }
            out.routes += 1;
            out.resolved_callbacks += usize::from(route.rva.is_some());
            routes.push(route);
        }
        for held in &script.controller {
            if held.evidence.starts_with("ARM64") {
                out.slots_from_arm64 += 1;
            } else {
                out.slots_by_name += 1;
            }
        }
        script.diagnostics.retain(|d| d.contains("lot "));
        out.controllers.push(Controller {
            class: ty.full_name.clone(),
            routes,
            slots: script.controller,
            diagnostics: script.diagnostics,
        });
    }
    Ok(out)
}
