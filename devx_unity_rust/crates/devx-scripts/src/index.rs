//! A whole-binary index: exact direct calls, and the strings, types, method
//! references and `this` fields each method body uses. Read from ARM64.

use crate::bindings::{branch_target, field_accesses, instructions};
use crate::il2cpp::{Il2CppDumpReport, Il2CppRecoveredField, Il2CppRecoveredType};
use crate::{ScriptError, ScriptResult};
use std::collections::{BTreeMap, BTreeSet, HashMap};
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
    /// (rva, name) of each generic instantiation a call goes to. Its body is no
    /// method definition, so `methods` has no row for it. A shared body carries
    /// the one name the listing gives it.
    pub instantiations: BTreeSet<(u64, String)>,
}

/// The one of `fields` at `offset` of a class's static storage. A constant has
/// no storage, and a thread-static field has a negative offset.
fn static_field(fields: &[Il2CppRecoveredField], offset: u64) -> Option<&Il2CppRecoveredField> {
    fields
        .iter()
        .find(|f| f.is_static && !f.is_const && f.offset >= 0 && f.offset as u64 == offset)
}

/// The generic instantiation a call comment names; runtime helpers are not calls.
fn instantiation(comment: &str) -> Option<&str> {
    let name = comment
        .strip_prefix("CALL → ")
        .or_else(|| comment.strip_prefix("TAIL CALL → "))?;
    (name.contains('<') && !name.starts_with("IL2CPP_")).then_some(name)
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
    /// entry points; a branch to anything else is a generic instantiation when
    /// the listing names it one, else a runtime helper.
    fn add_body(&mut self, rva: u64, size: usize, listing: &str, starts: &BTreeSet<u64>) {
        let own = rva..rva + size as u64;
        for line in instructions(listing) {
            let (address, instruction, comment) = (line.address, line.instruction, line.comment);
            if let Some((mnemonic @ ("BL" | "B"), operand)) = instruction.split_once(' ')
                && let Some(target) = branch_target(address, operand)
                && (mnemonic == "BL" || !own.contains(&target))
            {
                if starts.contains(&target) {
                    self.calls.insert((rva, target));
                } else if let Some(name) = instantiation(comment) {
                    self.calls.insert((rva, target));
                    self.instantiations.insert((target, name.to_owned()));
                }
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
        // Full name -> the one type that bears it; `None` when two do.
        let mut classes: HashMap<String, Option<&Il2CppRecoveredType>> = HashMap::new();
        for ty in &report.types {
            classes
                .entry(ty.full_name.replace('/', "."))
                .and_modify(|held| *held = None)
                .or_insert(Some(ty));
        }
        for (&rva, &(size, ty, instance)) in &bodies {
            let listing = report.method_listing(rva, size)?;
            index.add_body(rva, size, &listing, &starts);
            let touched = field_accesses(&listing, report.noreturn()?, instance);
            let own = touched.accesses.iter().filter_map(|&(offset, write)| {
                let (declaring, field) = report.field_at(ty, offset)?;
                Some((declaring, field, write))
            });
            let statics = touched.statics.iter().filter_map(|(class, offset, write)| {
                let declaring = (*classes.get(class)?)?;
                Some((declaring, static_field(&declaring.fields, *offset)?, *write))
            });
            for (declaring, field, write) in own.chain(statics) {
                let kind = if write { UseKind::Write } else { UseKind::Read };
                let class = declaring.full_name.replace('/', ".");
                index
                    .uses
                    .insert((rva, kind, format!("{class}.{}", field.name)));
            }
        }
        index.methods.sort_by(|a, b| {
            (a.rva, &a.assembly, &a.class, &a.name).cmp(&(b.rva, &b.assembly, &b.class, &b.name))
        });
        Ok(index)
    }

    /// Writes `calls.tsv`, `uses.tsv`, `instantiations.tsv` and `methods.tsv`,
    /// which goes last and marks the directory as complete.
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
        let mut instantiations = String::new();
        for (rva, name) in &self.instantiations {
            let _ = writeln!(instantiations, "{rva:x}\t{}", escape(name));
        }
        std::fs::write(dir.join("instantiations.tsv"), instantiations)?;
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
        for line in std::fs::read_to_string(dir.join("instantiations.tsv"))?.lines() {
            let entry = line
                .split_once('\t')
                .and_then(|(rva, name)| Some((hex(rva)?, unescape(name))));
            index
                .instantiations
                .insert(entry.ok_or_else(|| damaged("instantiations.tsv"))?);
        }
        Ok(index)
    }

    /// Entry points named by `query`: a `0x…` RVA, `Namespace.Class.Method`, or
    /// a generic instantiation as listings name it, such as `List<object>.Add`.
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
        found.extend(
            self.instantiations
                .iter()
                .filter(|(_, name)| name == query)
                .map(|(rva, _)| *rva),
        );
        found.sort_unstable();
        found.dedup();
        found
    }

    /// Every `Class.Method` or generic instantiation at `rva`.
    pub fn names(&self, rva: u64) -> Vec<String> {
        let start = self.methods.partition_point(|m| m.rva < rva);
        let instantiated = self
            .instantiations
            .range((rva, String::new())..)
            .take_while(|(at, _)| *at == rva)
            .map(|(_, name)| name.clone());
        self.methods[start..]
            .iter()
            .take_while(|m| m.rva == rva)
            .map(|m| format!("{}.{}", m.class, m.name))
            .chain(instantiated)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_static_offset_names_only_a_static_field_with_storage() {
        let field = |name: &str, offset, is_static, is_const| Il2CppRecoveredField {
            name: name.into(),
            type_name: "int".into(),
            is_public: true,
            is_static,
            is_const,
            offset,
        };
        let fields = [
            field("Limit", 0, true, true),
            field("instanceField", 0, false, false),
            field("perThread", -1, true, false),
            field("Total", 0, true, false),
        ];
        let at = |offset| static_field(&fields, offset).map(|f| f.name.as_str());
        assert_eq!(at(0), Some("Total"));
        assert_eq!(at(4), None);
    }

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
0x101c:  BL $+0x1fe4  // CALL → ViewMgr.ShowView<object>
";
        let starts = BTreeSet::from([0x1000, 0x1010, 0x2000]);
        let mut index = ScriptIndex::default();
        index.add_body(0x1000, 0x20, listing, &starts);
        assert_eq!(
            index.calls,
            BTreeSet::from([(0x1000, 0x2000), (0x1000, 0x3000)]),
            "a generic instantiation is an edge; the helper call and the branch inside the body are not"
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
        assert_eq!(read.resolve("ViewMgr.ShowView<object>"), [0x3000]);
        assert_eq!(read.names(0x3000), ["ViewMgr.ShowView<object>"]);
    }
}
