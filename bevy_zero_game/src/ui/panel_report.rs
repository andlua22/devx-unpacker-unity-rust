//! Which exported panels the client loads, and which of their controls no code
//! acts on. Both are read from the client's own source text, so this is a
//! developer's report and a ratchet, not an exact list: a control counts as
//! bound when a file that loads its panel writes its name, or, in a ported
//! panel, when it lies under a slot the panel listens on. So a name written for
//! another purpose counts as bound, and a control that a hand-written panel
//! reaches only through a slot or a list counts as unbound.

use std::collections::BTreeMap;
use std::path::Path;

use bevy::prelude::*;
use devx_unity_schema::AssetRef;

use crate::config::resolve_assets_root;
use crate::ported::runtime::{PanelRegistry, slot_targets};
use crate::ui::panel_loader::{
    BoundNodeButtonMeta, BoundUiPanel, UiPanelDoc, UiPanelNodeDto, load_ui_panel_doc,
};

/// Files that name panels without loading them for a player.
const NOT_LOADERS: [&str; 4] = [
    "main.rs",
    "smoke_scenario.rs",
    "ui/panel_loader.rs",
    "ui/panel_report.rs",
];

/// The client's source files, without their test modules.
pub struct ClientSources(Vec<String>);

impl ClientSources {
    pub fn read() -> Result<Self, String> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
            for entry in std::fs::read_dir(dir)? {
                let path = entry?.path();
                if path.is_dir() {
                    walk(&path, root, out)?;
                    continue;
                }
                let name = path.strip_prefix(root).unwrap_or(&path);
                if path.extension().is_none_or(|e| e != "rs")
                    || NOT_LOADERS.iter().any(|skip| name == Path::new(skip))
                {
                    continue;
                }
                let mut text = std::fs::read_to_string(&path)?;
                if let Some(tests) = text.find("\n#[cfg(test)]\nmod ") {
                    text.truncate(tests);
                }
                out.push(text);
            }
            Ok(())
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        walk(&root, &root, &mut files).map_err(|e| format!("{}: {e}", root.display()))?;
        Ok(Self(files))
    }

    /// The files that name the panel as a string.
    fn loading(&self, panel: &str) -> Vec<&str> {
        let written = [
            format!("\"{panel}\""),
            format!("\"{panel}.json\""),
            format!("\"ui_panels/{panel}.json\""),
        ];
        self.0
            .iter()
            .filter(|text| written.iter().any(|w| text.contains(w.as_str())))
            .map(String::as_str)
            .collect()
    }

    #[cfg(test)]
    fn loads(&self, panel: &str) -> bool {
        !self.loading(panel).is_empty()
    }
}

/// The names of the exported panels, from the files in `assets/ui_panels`.
pub fn exported_panels() -> Result<Vec<String>, String> {
    let dir = resolve_assets_root().join("ui_panels");
    let mut names = Vec::new();
    for entry in std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().is_some_and(|e| e == "json")
            && let Some(name) = path.file_stem()
        {
            names.push(name.to_string_lossy().into_owned());
        }
    }
    names.sort();
    Ok(names)
}

/// The interactive nodes of a panel file that no code acts on. `listened` holds
/// the objects a ported panel listens on, and is `None` for a hand-written one.
fn unbound_in_doc(doc: &UiPanelDoc, sources: &[&str], listened: Option<&[AssetRef]>) -> Vec<String> {
    fn visit(
        node: &UiPanelNodeDto,
        sources: &[&str],
        listened: Option<&[AssetRef]>,
        under: bool,
        out: &mut Vec<String>,
    ) {
        let under = under
            || listened.is_some_and(|slots| node.go_ref.is_some_and(|r| slots.contains(&r)));
        // A scroll view takes a drag, not a click.
        if node.is_interactive && node.widget_kind.as_deref() != Some("ScrollRect") {
            let bound = if listened.is_some() {
                under
            } else {
                written(sources, &node.name)
            };
            if !bound {
                out.push(node.name.clone());
            }
        }
        for child in &node.children {
            visit(child, sources, listened, under, out);
        }
    }
    let mut out = Vec::new();
    visit(&doc.root, sources, listened, false, &mut out);
    out
}

fn written(sources: &[&str], name: &str) -> bool {
    let name = format!("\"{name}\"");
    sources.iter().any(|text| text.contains(&name))
}

/// For every exported panel the client loads, the names of its unbound controls.
pub fn unbound_controls(registry: &PanelRegistry) -> Result<BTreeMap<String, Vec<String>>, String> {
    let sources = ClientSources::read()?;
    let mut report = BTreeMap::new();
    for panel in exported_panels()? {
        let files = sources.loading(&panel);
        if files.is_empty() {
            continue;
        }
        let asset = format!("ui_panels/{panel}.json");
        let doc = load_ui_panel_doc(&asset)?;
        let listened = registry
            .0
            .iter()
            .find(|entry| entry.asset == asset)
            .map(|entry| slot_targets(&doc, &entry.clicks));
        report.insert(panel, unbound_in_doc(&doc, &files, listened.as_deref()));
    }
    Ok(report)
}

/// The same for the buttons on screen now, which include those that code made
/// clickable. They are grouped by the panel each one names: a HUD or lobby
/// screen keeps its `BoundUiPanel` inside a component of its own.
pub fn unbound_open_controls(world: &mut World) -> Result<BTreeMap<String, Vec<String>>, String> {
    let sources = ClientSources::read()?;
    let open: Vec<BoundUiPanel> = world
        .query::<&BoundUiPanel>()
        .iter(world)
        .cloned()
        .collect();
    let buttons: Vec<(Entity, String, String)> = world
        .query::<(Entity, &BoundNodeButtonMeta)>()
        .iter(world)
        .map(|(e, meta)| (e, meta.panel_name.clone(), meta.node_name.clone()))
        .collect();
    let registry = world.get_resource::<PanelRegistry>();
    let mut report: BTreeMap<String, Vec<String>> = open
        .iter()
        .map(|panel| (panel.panel_name.clone(), Vec::new()))
        .collect();
    for (_, of, _) in &buttons {
        report.entry(of.clone()).or_default();
    }
    for (name, unbound) in &mut report {
        let asset = format!("ui_panels/{name}.json");
        // A ported panel is always a component: its slots say what it listens on.
        let listened: Option<Vec<Entity>> = registry
            .and_then(|registry| registry.0.iter().find(|entry| entry.asset == asset))
            .map(|entry| {
                open.iter()
                    .filter(|panel| panel.panel_name == *name)
                    .flat_map(|panel| {
                        entry
                            .clicks
                            .iter()
                            .filter_map(|&slot| panel.game_object_slot(slot))
                            .flat_map(|entity| panel.subtree_entities(entity))
                    })
                    .collect()
            });
        let files = sources.loading(name);
        for (entity, of, node) in &buttons {
            if of != name {
                continue;
            }
            let bound = match &listened {
                Some(listened) => listened.contains(entity),
                None => written(&files, node),
            };
            if !bound {
                unbound.push(node.clone());
            }
        }
        unbound.sort();
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::state::app::StatesPlugin;
    use std::collections::BTreeSet;

    #[derive(serde::Deserialize)]
    struct Unused {
        groups: Vec<Group>,
    }

    #[derive(serde::Deserialize)]
    struct Group {
        reason: String,
        panels: Vec<String>,
    }

    fn port_file(name: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../port")
            .join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    #[test]
    fn manifest_lists_every_panel_file() {
        let manifest: devx_unity_schema::BevyExportManifest = serde_json::from_str(
            &std::fs::read_to_string(resolve_assets_root().join("manifest.json")).unwrap(),
        )
        .unwrap();
        let listed: BTreeSet<_> = manifest
            .ui_panels
            .iter()
            .map(|panel| panel.asset_path.clone())
            .collect();
        let files: BTreeSet<_> = exported_panels()
            .unwrap()
            .iter()
            .map(|name| format!("ui_panels/{name}.json"))
            .collect();
        assert_eq!(listed, files, "left: in the manifest, right: in assets");
    }

    #[test]
    fn every_panel_is_loaded_or_listed_as_unused() {
        let unused: Unused = serde_json::from_str(&port_file("panels-unused.json")).unwrap();
        let mut listed = BTreeSet::new();
        for group in &unused.groups {
            assert!(!group.reason.trim().is_empty(), "a group without a reason");
            for panel in &group.panels {
                assert!(listed.insert(panel.as_str()), "{panel} is listed twice");
            }
        }
        let sources = ClientSources::read().unwrap();
        let exported = exported_panels().unwrap();
        let mut missing = Vec::new();
        let mut stale = Vec::new();
        for panel in &exported {
            match (sources.loads(panel), listed.remove(panel.as_str())) {
                (false, false) => missing.push(panel),
                (true, true) => stale.push(panel),
                _ => {}
            }
        }
        assert!(
            missing.is_empty(),
            "no code loads these; add them to port/panels-unused.json: {missing:?}"
        );
        assert!(
            stale.is_empty(),
            "these are loaded now; take them out of port/panels-unused.json: {stale:?}"
        );
        assert!(listed.is_empty(), "listed but not exported: {listed:?}");
    }

    #[test]
    fn unbound_counts_do_not_rise() {
        let baseline: BTreeMap<String, usize> =
            serde_json::from_str(&port_file("controls-baseline.json")).unwrap();
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            StatesPlugin,
            crate::ported::PortedPlugin,
        ));
        let report = unbound_controls(app.world().resource::<PanelRegistry>()).unwrap();
        let risen: Vec<_> = report
            .iter()
            .filter(|(panel, unbound)| unbound.len() > baseline.get(*panel).copied().unwrap_or(0))
            .map(|(panel, unbound)| {
                let before = baseline.get(panel).copied().unwrap_or(0);
                format!("{panel}: {before} -> {} {unbound:?}", unbound.len())
            })
            .collect();
        assert!(
            risen.is_empty(),
            "controls with no action rose above port/controls-baseline.json:\n{}",
            risen.join("\n")
        );
    }

    #[test]
    fn open_buttons_are_listed_when_their_panel_sits_in_a_holder() {
        let mut world = World::new();
        for node_name in ["btn_setting", "btn_nobody_reads_this"] {
            world.spawn(BoundNodeButtonMeta {
                panel_name: "BattlePanel".to_owned(),
                node_name: node_name.to_owned(),
                preview_mode: false,
            });
        }
        let report = unbound_open_controls(&mut world).unwrap();
        assert_eq!(report["BattlePanel"], ["btn_nobody_reads_this"]);
    }
}
