//! One bounded document with what is known about a panel, for whoever ports it.
//! It quotes recovered code, so it goes to the cache and never into the ledger.

use super::Feature;
use devx_scripts::il2cpp::Il2CppDumpReport;
use devx_scripts::index::{ScriptIndex, UseKind};
use devx_unity_schema::ui::UiPanelDoc;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

/// Pseudo-C beyond this is left out and named, unless the caller asks for more.
pub const PSEUDO_C_BYTES: usize = 200_000;

const CALLEES_PER_METHOD: usize = 40;

/// Method entry points of the feature -> the names they call.
fn callees(index: &ScriptIndex, feature: &Feature) -> Vec<(String, Vec<String>)> {
    let mut names: BTreeMap<u64, &devx_scripts::index::IndexedMethod> = BTreeMap::new();
    for method in &index.methods {
        // Folded bodies share an address; the first name stands for them.
        names.entry(method.rva).or_insert(method);
    }
    feature
        .source
        .methods
        .iter()
        .map(|method| {
            let rva = u64::from_str_radix(method.rva.trim_start_matches("0x"), 16).unwrap_or(0);
            let called: BTreeSet<String> = index
                .calls
                .range((rva, 0)..=(rva, u64::MAX))
                .filter_map(|(_, to)| names.get(to))
                // The hotfix dispatch every method starts with says nothing.
                .filter(|m| !m.class.starts_with("IFix."))
                .map(|m| format!("{}.{}", m.class, m.name))
                .collect();
            let strings = index
                .uses
                .range((rva, UseKind::String, String::new())..(rva, UseKind::Type, String::new()))
                .map(|(_, _, text)| format!("{text:?}"));
            let mut all: Vec<String> = called.into_iter().chain(strings).collect();
            if all.len() > CALLEES_PER_METHOD {
                let more = all.len() - CALLEES_PER_METHOD;
                all.truncate(CALLEES_PER_METHOD);
                all.push(format!("and {more} more"));
            }
            (method.name.clone(), all)
        })
        .collect()
}

/// Cuts before a method header and says which methods were left out.
fn bounded(pseudo_c: &str, budget: usize) -> (&str, Vec<&str>) {
    if pseudo_c.len() <= budget {
        return (pseudo_c, Vec::new());
    }
    let cut = pseudo_c
        .match_indices("// RVA: ")
        .map(|(at, _)| at)
        .take_while(|&at| at <= budget)
        .last()
        .unwrap_or(0);
    let left_out = pseudo_c[cut..]
        .lines()
        .filter_map(|line| line.trim().strip_prefix("// RVA: "))
        .filter_map(|rest| rest.split_whitespace().next())
        .collect();
    (&pseudo_c[..cut], left_out)
}

pub fn brief(
    report: &Il2CppDumpReport,
    index: &ScriptIndex,
    feature: &Feature,
    panel: Option<&UiPanelDoc>,
    pseudo_c_bytes: usize,
) -> Result<String, String> {
    let class = &feature.source.class;
    let ty = report
        .type_named(class)
        .ok_or_else(|| format!("no type `{class}` in this input"))?;
    let mut script = report
        .script_ir(ty.type_def_index)
        .map_err(|e| e.to_string())?;
    if let Some(panel) = panel {
        script.bind_panel(panel);
    }
    let mut out = String::new();
    let list = |names: &BTreeSet<String>| {
        if names.is_empty() {
            "none found".to_owned()
        } else {
            names.iter().cloned().collect::<Vec<_>>().join(", ")
        }
    };
    // Writing to a String cannot fail.
    let _ = write!(
        out,
        "# {} ({class})\n\n\
         Trust order: ARM64, then serialized data and cfg, then pseudo-C. Check every branch \
         of the pseudo-C against `devx_cli disasm-il2cpp <apk> --rva <rva> --disasm` before \
         porting it, tag each rule with its source and write \"unknown\" instead of guessing. The \
         call lists leave out the IFix hotfix dispatch.\n\n\
         Module `{}`, plugin `{}`. Bundle: {}.\nOpens: {}.\nConfiguration classes \
         called: {}.\n",
        feature.id,
        feature.target.module,
        feature.target.plugin,
        feature.source.bundle.as_deref().unwrap_or("not installed"),
        list(&feature.source.opens),
        list(&feature.cfg_tables),
    );
    out.push_str("\n## Fields\n\n");
    for field in script.fields.iter().filter(|f| !f.is_static) {
        let slot = script.controller.iter().find(|c| c.field == field.name);
        let _ = write!(out, "- `{} {}`", field.ty, field.name);
        if let Some(slot) = slot {
            let _ = write!(out, " = GameObjects[{}] ({})", slot.slot, slot.evidence);
        }
        out.push('\n');
    }
    out.push_str("\n## Listeners\n\n");
    for handler in &script.handlers {
        let _ = writeln!(
            out,
            "- {} {} -> {} ({})",
            handler.target, handler.event, handler.callback, handler.evidence
        );
    }
    out.push_str("\n## Methods: direct calls and strings (exact, from ARM64)\n\n");
    for (method, (name, called)) in feature.source.methods.iter().zip(callees(index, feature)) {
        let _ = writeln!(out, "- {name} {}: {}", method.rva, called.join(", "));
    }
    let api: Vec<_> = devx_script_ir::API
        .iter()
        .filter(|(unity, _)| {
            let member = unity.rsplit('.').next().unwrap_or(unity);
            script.pseudo_c.contains(member)
        })
        .collect();
    if !api.is_empty() {
        out.push_str("\n## Unity calls with a known Bevy counterpart\n\n");
        for (unity, bevy) in api {
            let _ = writeln!(out, "- {unity} -> {bevy}");
        }
    }
    if !feature.unknowns.is_empty() {
        out.push_str("\n## Open unknowns\n\n");
        for unknown in &feature.unknowns {
            let _ = writeln!(out, "- {unknown}");
        }
    }
    // Lambdas and coroutines live in nested types.
    let nested = format!("{}/", ty.full_name);
    let inner: Vec<usize> = report
        .types
        .iter()
        .filter(|t| t.full_name.starts_with(&nested))
        .map(|t| t.type_def_index)
        // Some nested types come with their parent's listing already.
        .filter(|index| {
            !script
                .pseudo_c
                .contains(&format!("// TypeDefIndex: {index}\n"))
        })
        .collect();
    let mut pseudo_c = script.pseudo_c.clone();
    for (_, text) in report
        .format_types_pseudo_c(&inner)
        .map_err(|e| e.to_string())?
    {
        pseudo_c.push('\n');
        pseudo_c.push_str(&text);
    }
    let (shown, left_out) = bounded(&pseudo_c, pseudo_c_bytes);
    let _ = write!(
        out,
        "\n## Pseudo-C (unverified)\n\n```csharp\n{}\n```\n",
        shown.trim_end()
    );
    if !left_out.is_empty() {
        let _ = writeln!(
            out,
            "\nLeft out for size ({} methods), read them by RVA: {}",
            left_out.len(),
            left_out.join(" ")
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::bounded;

    #[test]
    fn long_pseudo_c_is_cut_between_methods() {
        let text = "class A {\n// RVA: 0x10 x\nvoid a() {}\n// RVA: 0x20 x\nvoid b() {}\n}";
        let (shown, left_out) = bounded(text, 40);
        assert_eq!(shown, "class A {\n// RVA: 0x10 x\nvoid a() {}\n");
        assert_eq!(left_out, ["0x20"]);
        assert_eq!(bounded(text, 1000), (text, Vec::new()));
    }
}
