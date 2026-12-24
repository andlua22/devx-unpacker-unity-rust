//! A whole-binary index: exact direct calls, and the strings, types, method
//! references and `this` fields each method body uses. Read from ARM64.

use crate::bindings::{field_accesses, instructions};
use crate::il2cpp::{Il2CppDumpReport, Il2CppRecoveredType};
use crate::{ScriptError, ScriptResult};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedMethod {
    pub rva: u64,
    pub size: usize,
    pub assembly: String,
    pub class: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum UseKind {
    String,
    Type,
    /// A `MethodInfo` reference: a delegate target or a generic instantiation.
    Method,
    Read,
    Write,
}

const KINDS: [(UseKind, &str); 5] = [
    (UseKind::String, "string"),
    (UseKind::Type, "type"),
    (UseKind::Method, "method"),
    (UseKind::Read, "read"),
    (UseKind::Write, "write"),
];

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScriptIndex {
    /// Every method with a body; folded bodies share an `rva`.
    pub methods: Vec<IndexedMethod>,
    /// (caller rva, callee rva) for `BL`, and for `B` out of the caller.
    pub calls: BTreeSet<(u64, u64)>,
    pub uses: BTreeSet<(u64, UseKind, String)>,
}

/// `$+0x5a7f9c` relative to the instruction at `from`.
fn branch_target(from: u64, operand: &str) -> Option<u64> {
    let relative = operand.trim().strip_prefix('$')?;
    let (sign, hex) = relative.split_at_checked(1)?;
    let distance = u64::from_str_radix(hex.strip_prefix("0x")?, 16).ok()?;
    match sign {
        "+" => from.checked_add(distance),
        "-" => from.checked_sub(distance),
        _ => None,
    }
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

impl ScriptIndex {
    /// Adds the calls and references of one body. `starts` are all method
    /// entry points; a branch to anything else is a runtime helper.
    fn add_body(&mut self, rva: u64, size: usize, listing: &str, starts: &BTreeSet<u64>) {
        let own = rva..rva + size as u64;
        for (address, instruction, comment) in instructions(listing) {
            if let Some((mnemonic @ ("BL" | "B"), operand)) = instruction.split_once(' ')
                && let Some(target) = branch_target(address, operand)
                && starts.contains(&target)
                && (mnemonic == "BL" || !own.contains(&target))
            {
                self.calls.insert((rva, target));
            }
            let used = if let Some(method) = comment.strip_prefix("method: ") {
                Some((UseKind::Method, method.trim_end_matches("()")))
            } else if let Some(name) = comment.strip_prefix("type: typeof(") {
                name.strip_suffix(')').map(|name| (UseKind::Type, name))
            } else {
                comment
                    .strip_prefix("str: \"")
                    .and_then(|text| text.strip_suffix('"'))
                    .map(|text| (UseKind::String, text))
            };
            if let Some((kind, value)) = used {
                self.uses.insert((rva, kind, value.to_owned()));
            }
        }
    }

    pub fn build(report: &Il2CppDumpReport) -> ScriptResult<Self> {
        if !report.arch.eq_ignore_ascii_case("arm64") {
            return Err(ScriptError::InvalidIl2Cpp(format!(
                "the script index reads ARM64, not {}",
                report.arch
            )));
        }
        let mut index = Self::default();
        // rva -> (size, the type that reads it, whether it has `this`)
        let mut bodies: BTreeMap<u64, (usize, &Il2CppRecoveredType, bool)> = BTreeMap::new();
        for ty in &report.types {
            for method in report.list_type_methods(ty.type_def_index)? {
                if method.rva == 0 || method.body_size == 0 {
                    continue;
                }
                index.methods.push(IndexedMethod {
                    rva: method.rva,
                    size: method.body_size,
                    assembly: ty.assembly_name.clone(),
                    class: ty.full_name.replace('/', "."),
                    name: method.name,
                });
                // A folded body belongs to no one type: its fields stay unnamed.
                bodies
                    .entry(method.rva)
                    .and_modify(|body| body.2 = false)
                    .or_insert((method.body_size, ty, !method.is_static));
            }
        }
        let starts: BTreeSet<u64> = bodies.keys().copied().collect();
        for (&rva, &(size, ty, instance)) in &bodies {
            let listing = report.method_listing(rva, size)?;
            index.add_body(rva, size, &listing, &starts);
            if !instance {
                continue;
            }
            for (offset, write) in field_accesses(&listing) {
                if let Some((declaring, field)) = report.field_at(ty, offset) {
                    let kind = if write { UseKind::Write } else { UseKind::Read };
                    let name = format!("{}.{field}", declaring.full_name.replace('/', "."));
                    index.uses.insert((rva, kind, name));
                }
            }
        }
        index.methods.sort_by(|a, b| {
            (a.rva, &a.assembly, &a.class, &a.name).cmp(&(b.rva, &b.assembly, &b.class, &b.name))
        });
        Ok(index)
    }

    /// Writes `methods.tsv`, `calls.tsv` and `uses.tsv`. `methods.tsv` goes
    /// last and marks the directory as complete.
    pub fn write_dir(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut calls = String::new();
        for (from, to) in &self.calls {
            let _ = writeln!(calls, "{from:x}\t{to:x}");
        }
        std::fs::write(dir.join("calls.tsv"), calls)?;
        let mut uses = String::new();
        for (rva, kind, value) in &self.uses {
            let kind = KINDS.iter().find(|k| k.0 == *kind).map_or("", |k| k.1);
            let _ = writeln!(uses, "{rva:x}\t{kind}\t{}", escape(value));
        }
        std::fs::write(dir.join("uses.tsv"), uses)?;
        let mut methods = String::new();
        for m in &self.methods {
            let _ = writeln!(
                methods,
                "{:x}\t{}\t{}\t{}\t{}",
                m.rva,
                m.size,
                escape(&m.assembly),
                escape(&m.class),
                escape(&m.name)
            );
        }
        let partial = dir.join("methods.tsv.partial");
        std::fs::write(&partial, methods)?;
        std::fs::rename(partial, dir.join("methods.tsv"))
    }

    pub fn read_dir(dir: &Path) -> std::io::Result<Self> {
        let damaged = |name: &str| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, format!("damaged {name}"))
        };
        let hex = |text: &str| u64::from_str_radix(text, 16).ok();
        let mut index = Self::default();
        for line in std::fs::read_to_string(dir.join("methods.tsv"))?.lines() {
            let [rva, size, assembly, class, name] = line.split('\t').collect::<Vec<_>>()[..]
            else {
                return Err(damaged("methods.tsv"));
            };
            index.methods.push(IndexedMethod {
                rva: hex(rva).ok_or_else(|| damaged("methods.tsv"))?,
                size: size.parse().map_err(|_| damaged("methods.tsv"))?,
                assembly: unescape(assembly),
                class: unescape(class),
                name: unescape(name),
            });
        }
        for line in std::fs::read_to_string(dir.join("calls.tsv"))?.lines() {
            let call = line
                .split_once('\t')
                .and_then(|(from, to)| Some((hex(from)?, hex(to)?)));
            index
                .calls
                .insert(call.ok_or_else(|| damaged("calls.tsv"))?);
        }
        for line in std::fs::read_to_string(dir.join("uses.tsv"))?.lines() {
            let mut parts = line.splitn(3, '\t');
            let entry = parts
                .next()
                .and_then(hex)
                .zip(parts.next())
                .zip(parts.next());
            let ((rva, kind), value) = entry.ok_or_else(|| damaged("uses.tsv"))?;
            let kind = KINDS.iter().find(|k| k.1 == kind).map(|k| k.0);
            index.uses.insert((
                rva,
                kind.ok_or_else(|| damaged("uses.tsv"))?,
                unescape(value),
            ));
        }
        Ok(index)
    }

    /// Entry points named by `query`: a `0x…` RVA or `Namespace.Class.Method`.
    pub fn resolve(&self, query: &str) -> Vec<u64> {
        if let Some(hex) = query.strip_prefix("0x") {
            return u64::from_str_radix(hex, 16).ok().into_iter().collect();
        }
        let mut found: Vec<u64> = self
            .methods
            .iter()
            .filter(|m| {
                query
                    .strip_suffix(m.name.as_str())
                    .and_then(|rest| rest.strip_suffix('.'))
                    == Some(m.class.as_str())
            })
            .map(|m| m.rva)
            .collect();
        found.dedup();
        found
    }

    /// Every `Class.Method` compiled to the body at `rva`.
    pub fn names(&self, rva: u64) -> Vec<String> {
        let start = self.methods.partition_point(|m| m.rva < rva);
        self.methods[start..]
            .iter()
            .take_while(|m| m.rva == rva)
            .map(|m| format!("{}.{}", m.class, m.name))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies_give_direct_calls_and_references_and_survive_the_disk() {
        let listing = "\
0x1000:  BL $+0x1000  // CALL → A.B
0x1004:  BL $+0x5000  // CALL → IL2CPP_Box
0x1008:  B $+0x8
0x100c:  LDR x0, [x0]  // str: \"tab\there\"
0x1010:  LDR x0, [x0]  // type: typeof(gs.CGet)
0x1014:  LDR x0, [x0]  // method: N.C.OnClick()
0x1018:  B $+0xfe8  // TAIL CALL → A.B
";
        let starts = BTreeSet::from([0x1000, 0x1010, 0x2000]);
        let mut index = ScriptIndex::default();
        index.add_body(0x1000, 0x20, listing, &starts);
        assert_eq!(
            index.calls,
            BTreeSet::from([(0x1000, 0x2000)]),
            "the helper call and the branch inside the body are no edges"
        );
        assert_eq!(
            index.uses.iter().map(|u| u.2.as_str()).collect::<Vec<_>>(),
            ["tab\there", "gs.CGet", "N.C.OnClick"]
        );
        index.methods.push(IndexedMethod {
            rva: 0x2000,
            size: 8,
            assembly: "Assembly-CSharp.dll".into(),
            class: "N.C".into(),
            name: "OnClick".into(),
        });
        let dir = tempfile::tempdir().unwrap();
        index.write_dir(dir.path()).unwrap();
        let read = ScriptIndex::read_dir(dir.path()).unwrap();
        assert_eq!(read, index);
        assert_eq!(read.resolve("N.C.OnClick"), [0x2000]);
        assert_eq!(read.resolve("0x1000"), [0x1000]);
        assert_eq!(read.names(0x2000), ["N.C.OnClick"]);
    }
}
