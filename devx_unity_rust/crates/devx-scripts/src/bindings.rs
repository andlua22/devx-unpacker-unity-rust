//! Reads what a controller method wires up, from its ARM64 listing: which
//! `GameObjectData` slot each field is filled from, and which method each
//! button listener calls.
//!
//! The walk follows the control flow: a value survives a join only when every
//! path agrees on it, so what two branches disagree about stays unknown.

use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Where a listened-to object was reached from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Root {
    /// Instance field of the controller, by offset.
    Field(u64),
    /// Root `GameObjectData` slot that no field holds.
    Slot(usize),
    /// A parameter, a local, a new or looked-up object.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    /// The member at this offset of the object so far.
    Member(u64),
    /// A member reached through its property.
    Named(&'static str),
    /// `GetComponent<T>` on the same object; empty when `T` is not named.
    Component(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub root: Root,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The member at this offset of a `<name>Listener` class.
    Listener(String, u64),
    /// The member at this offset of the source object itself.
    Member(u64),
    /// Passed to `AddListener`.
    AddListener,
}

#[derive(Debug, Default)]
pub struct Setup {
    /// (slot, field offset) -> component taken from the slot's object, if one
    /// was; empty when its type is not named.
    pub slots: BTreeMap<(usize, u64), Option<String>>,
    /// (source, event, callback as its `MethodInfo` label names it).
    pub handlers: Vec<(Source, Event, String)>,
    /// Offsets of `this` read (`false`) or written (`true`).
    pub accesses: BTreeSet<(u64, bool)>,
    /// (class, offset) of the static fields read or written, as `accesses`.
    pub statics: BTreeSet<(String, u64, bool)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Value {
    This,
    SelfObject,
    /// The controller's own `GameObjectData`.
    Data,
    Imm(u64),
    Slot(usize, Option<String>),
    Field(u64),
    Step(Box<Value>, Step),
    Method(String),
    /// What `<class>Listener.Get` returned for a source.
    Listener(String, Box<Source>),
    /// Any other call result, told apart by the address of its call.
    Result(u64),
    /// A value plus a constant, left by `ADD` or a writeback address.
    Offset(Box<Value>, u64),
    /// The metadata slot of a class, the class itself and its static fields.
    ClassSlot(String),
    Class(String),
    Statics(String),
    /// Read from a cache owner, by owner and offset.
    Cell(String, u64),
}

impl Value {
    /// The objects whose fields are known to cache a delegate: a class's
    /// static fields, and a closure this method created.
    fn cache_owner(&self) -> Option<String> {
        match self {
            Value::Statics(class) => Some(class.clone()),
            Value::Result(call) => Some(format!("#{call:X}")),
            _ => None,
        }
    }
}

/// Where `static_fields` sits in `Il2CppClass`.
const STATIC_FIELDS: u64 = 0xb8;

#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    registers: HashMap<u8, Value>,
    stack: HashMap<u64, Value>,
    /// Field offset -> what this method last stored there.
    fields: HashMap<u64, Value>,
    /// Delegate object -> the method it was built on; empty when paths differ.
    delegates: BTreeMap<u64, String>,
    /// (owner, offset) -> the delegate last stored there: the cache C# keeps
    /// for a lambda.
    cached: BTreeMap<(String, u64), u64>,
}

const SP: u8 = 31;

fn register(text: &str) -> Option<u8> {
    let text = text.trim();
    if text == "sp" {
        return Some(SP);
    }
    let number: u8 = text.strip_prefix(['x', 'w'])?.parse().ok()?;
    (number < 31).then_some(number)
}

fn immediate(text: &str) -> Option<u64> {
    let text = text.trim().strip_prefix('#')?;
    match text.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

/// `[x19, #0x50]` -> (19, 0x50), with or without the writeback `!`.
/// Register offsets are refused.
fn address(text: &str) -> Option<(u8, u64)> {
    let text = text.trim();
    let text = text.strip_suffix('!').unwrap_or(text);
    let inner = text.strip_prefix('[')?.strip_suffix(']')?;
    match inner.split_once(',') {
        Some((base, offset)) => Some((register(base)?, immediate(offset)?)),
        None => Some((register(inner)?, 0)),
    }
}

/// `$+0x5a7f9c` relative to the instruction at `from`.
pub(crate) fn branch_target(from: u64, operand: &str) -> Option<u64> {
    let relative = operand.trim().strip_prefix('$')?;
    let (sign, hex) = relative.split_at_checked(1)?;
    let distance = u64::from_str_radix(hex.strip_prefix("0x")?, 16).ok()?;
    match sign {
        "+" => from.checked_add(distance),
        "-" => from.checked_sub(distance),
        _ => None,
    }
}

/// Splits operands at top-level commas.
fn operands(text: &str) -> Vec<&str> {
    let (mut parts, mut depth, mut start) = (Vec::new(), 0, 0);
    for (i, c) in text.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(text[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(text[start..].trim());
    parts
}

fn generic_argument(label: &str) -> Option<String> {
    let inner = label.trim_end_matches("()").strip_suffix('>')?;
    let open = inner.find('<')?;
    let argument = &inner[open + 1..];
    (argument != "object").then(|| argument.to_owned())
}

/// Keeps the entries both maps agree on.
fn agreed<K: std::hash::Hash + Eq + Clone, V: Clone + PartialEq>(
    a: &HashMap<K, V>,
    b: &HashMap<K, V>,
) -> HashMap<K, V> {
    a.iter()
        .filter(|(key, value)| b.get(key) == Some(value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

impl State {
    fn join(&self, other: &Self) -> Self {
        let mut delegates = self.delegates.clone();
        for (id, callback) in &other.delegates {
            let held = delegates.entry(*id).or_insert_with(|| callback.clone());
            if held != callback {
                held.clear();
            }
        }
        let mut cached = self.cached.clone();
        cached.extend(other.cached.iter().map(|(field, id)| (field.clone(), *id)));
        let mut registers = agreed(&self.registers, &other.registers);
        // `cache ?? (cache = new ...)`: one path reads the cell, the other
        // built the delegate and stored it there.
        for (a, b) in [(self, other), (other, self)] {
            for (register, value) in &a.registers {
                if let Value::Cell(class, offset) = value
                    && let Some(Value::Result(id)) = b.registers.get(register)
                    && b.cached.get(&(class.clone(), *offset)) == Some(id)
                {
                    registers.insert(*register, Value::Result(*id));
                }
            }
        }
        Self {
            registers,
            stack: agreed(&self.stack, &other.stack),
            fields: agreed(&self.fields, &other.fields),
            delegates,
            cached,
        }
    }

    fn get(&self, register: u8) -> Option<&Value> {
        self.registers.get(&register)
    }

    fn set(&mut self, register: u8, value: Option<Value>) {
        match value {
            Some(value) => self.registers.insert(register, value),
            None => self.registers.remove(&register),
        };
    }

    /// The value a register points into, and how far.
    fn pointer(&self, register: u8, offset: u64) -> Option<(Value, u64)> {
        match self.get(register)? {
            Value::Offset(value, by) => Some(((**value).clone(), by.checked_add(offset)?)),
            value => Some((value.clone(), offset)),
        }
    }

    /// `[base, #off]!` leaves the address in the base register.
    fn write_back(&mut self, text: &str) {
        if let Some((base, offset)) = text.strip_suffix('!').and_then(address)
            && base != SP
        {
            let moved = self
                .pointer(base, offset)
                .map(|(value, by)| Value::Offset(Box::new(value), by));
            self.set(base, moved);
        }
    }

    fn load(&mut self, base: u8, offset: u64, setup: &mut Setup) -> Option<Value> {
        if base == SP {
            return self.stack.get(&offset).cloned();
        }
        let (value, offset) = self.pointer(base, offset)?;
        match value {
            Value::ClassSlot(class) if offset == 0 => Some(Value::Class(class)),
            Value::Class(class) if offset == STATIC_FIELDS => Some(Value::Statics(class)),
            owner @ (Value::Statics(_) | Value::Result(_)) => {
                let owner = owner.cache_owner()?;
                Some(
                    self.cached
                        .get(&(owner.clone(), offset))
                        .map_or(Value::Cell(owner, offset), |id| Value::Result(*id)),
                )
            }
            Value::This => {
                setup.accesses.insert((offset, false));
                Some(Value::Field(offset))
            }
            // `*method_info_cell` is still that method.
            Value::Method(label) if offset == 0 => Some(Value::Method(label)),
            Value::Data | Value::Slot(..) | Value::Field(_) | Value::Step(..) => {
                let object = match self.held(&value) {
                    Value::Data => Value::Data,
                    _ => value,
                };
                Some(Value::Step(Box::new(object), Step::Member(offset)))
            }
            _ => None,
        }
    }

    /// What a field holds, when this method filled it.
    fn held(&self, value: &Value) -> Value {
        match value {
            Value::Field(offset) => self.fields.get(offset).unwrap_or(value).clone(),
            _ => value.clone(),
        }
    }

    fn store(&mut self, value: Option<Value>, base: u8, offset: u64, setup: &mut Setup) {
        if base == SP {
            match value {
                Some(value) => self.stack.insert(offset, value),
                None => self.stack.remove(&offset),
            };
            return;
        }
        let target = self.pointer(base, offset);
        let Some((target, offset)) = target else {
            return;
        };
        if let (Some(owner), Some(Value::Result(id))) = (target.cache_owner(), &value)
            && self.delegates.contains_key(id)
        {
            self.cached.insert((owner, offset), *id);
        }
        if target == Value::This {
            setup.accesses.insert((offset, true));
            let Some(value) = value.map(|v| self.held(&v)) else {
                self.fields.remove(&offset);
                return;
            };
            if let Value::Slot(slot, component) = &value {
                setup.slots.insert((*slot, offset), component.clone());
            }
            self.fields.insert(offset, value);
            return;
        }
        let Some(Value::Result(id)) = value else {
            return;
        };
        let Some(callback) = self.delegates.get(&id).filter(|c| !c.is_empty()) else {
            return;
        };
        let (source, event) = match target {
            Value::Listener(class, source) => (*source, Event::Listener(class, offset)),
            // Only an object with a known origin: a closure field is no listener.
            object @ (Value::Slot(..) | Value::Field(_) | Value::Step(..)) => {
                (self.source(&object), Event::Member(offset))
            }
            _ => return,
        };
        // A listener class is one by name, whatever object it was asked for.
        if source.root != Root::Unknown || matches!(event, Event::Listener(..)) {
            setup.handlers.push((source, event, callback.clone()));
        }
    }

    /// The field or slot an object was reached from.
    fn source(&self, value: &Value) -> Source {
        let plain = |root| Source {
            root,
            steps: Vec::new(),
        };
        match value {
            Value::Field(offset) => plain(Root::Field(*offset)),
            Value::Step(of, step) => {
                let mut source = self.source(of);
                source.steps.push(step.clone());
                source
            }
            Value::Listener(_, source) => (**source).clone(),
            Value::Slot(slot, _) => plain(
                self.fields
                    .iter()
                    .filter(|(_, held)| matches!(held, Value::Slot(other, None) if other == slot))
                    .map(|(offset, _)| *offset)
                    .min()
                    .map_or(Root::Slot(*slot), Root::Field),
            ),
            _ => plain(Root::Unknown),
        }
    }

    fn call(&mut self, callee: &str, at: u64, setup: &mut Setup) {
        let arguments: Vec<Option<Value>> = (0..8).map(|r| self.get(r).cloned()).collect();
        let first = arguments[0].clone();
        let method = arguments.iter().skip(1).find_map(|a| match a {
            Some(Value::Method(label)) => Some(label.clone()),
            _ => None,
        });
        let name = callee.rsplit('.').next().unwrap_or(callee);
        let mut result = None;
        if matches!(name, "get_gameObject" | "get_transform") {
            result = match first {
                Some(Value::This | Value::SelfObject) => Some(Value::SelfObject),
                other => other,
            };
        } else if name.starts_with("GetComponent") || name.starts_with("AddComponent") {
            let component = method.as_deref().and_then(generic_argument);
            result = match first.as_ref().map(|v| (self.held(v), v)) {
                Some((Value::This | Value::SelfObject, _))
                    if component.as_deref().is_none_or(|c| c == "GameObjectData") =>
                {
                    Some(Value::Data)
                }
                Some((Value::Slot(slot, _), _)) => {
                    Some(Value::Slot(slot, Some(component.unwrap_or_default())))
                }
                Some((_, object @ (Value::Field(_) | Value::Step(..)))) => Some(Value::Step(
                    Box::new(object.clone()),
                    Step::Component(component.unwrap_or_default()),
                )),
                _ => None,
            };
        } else if name == "get_Item" {
            if let (Some(Value::Step(of, Step::Member(_))), Some(Value::Imm(index))) =
                (&first, &arguments[1])
                && self.held(of) == Value::Data
            {
                result = Some(Value::Slot(*index as usize, None));
            }
        } else if let Some(class) = callee
            .strip_suffix(".Get")
            .filter(|class| class.ends_with("Listener"))
        {
            let source = first.map(|v| self.source(&v)).unwrap_or(Source {
                root: Root::Unknown,
                steps: Vec::new(),
            });
            result = Some(Value::Listener(class.to_owned(), Box::new(source)));
        } else if let Some(property) = ["onClick", "onValueChanged", "onEndEdit"]
            .into_iter()
            .find(|property| name.strip_prefix("get_") == Some(property))
        {
            result = first.map(|v| Value::Step(Box::new(v), Step::Named(property)));
        } else if callee == "Delegate.Combine" {
            result = arguments[1].clone();
        } else if callee.contains("ClassCast") || callee.contains("castclass") {
            result = first;
        } else if callee.ends_with("..ctor") {
            if let (Some(Value::Result(id)), Some(Value::Method(label))) = (first, &arguments[2]) {
                self.delegates.insert(id, label.clone());
            }
        } else if name == "AddListener"
            && let Some(Value::Result(id)) = arguments[1]
            && let Some(callback) = self.delegates.get(&id).filter(|c| !c.is_empty())
        {
            let source = first.map(|v| self.source(&v)).unwrap_or(Source {
                root: Root::Unknown,
                steps: Vec::new(),
            });
            setup
                .handlers
                .push((source, Event::AddListener, callback.clone()));
        }
        self.clobber();
        self.registers
            .insert(0, result.unwrap_or(Value::Result(at)));
    }

    /// Drops what a call does not preserve.
    fn clobber(&mut self) {
        self.registers.retain(|register, _| *register >= 19);
    }

    /// Records a load or store through a class's static fields. Every width and
    /// register file counts, so it goes by the address alone; an address only
    /// passed on, such as a `ref` argument, is neither.
    fn static_access(&self, mnemonic: &str, parts: &[&str], setup: &mut Setup) {
        let write = match mnemonic.get(..2) {
            Some("LD") => false,
            Some("ST") => true,
            _ => return,
        };
        // The status register of an exclusive store comes before the value.
        let Some(at) = parts.iter().position(|part| part.starts_with('[')) else {
            return;
        };
        let Some((base, offset)) = address(parts[at]) else {
            return;
        };
        let Some((Value::Statics(class), offset)) = self.pointer(base, offset) else {
            return;
        };
        let second = matches!(mnemonic, "LDP" | "STP" | "LDPSW").then(|| {
            offset
                + match parts[0].chars().next() {
                    _ if mnemonic == "LDPSW" => 4,
                    Some('w' | 's') => 4,
                    Some('q') => 16,
                    _ => 8,
                }
        });
        for offset in [Some(offset), second].into_iter().flatten() {
            setup.statics.insert((class.clone(), offset, write));
        }
    }

    fn step(&mut self, line: &Line, setup: &mut Setup) {
        let (mnemonic, rest) = line
            .instruction
            .split_once(' ')
            .unwrap_or((line.instruction, ""));
        let parts = operands(rest);
        self.static_access(mnemonic, &parts, setup);
        let comment = line.comment;
        let callee = comment
            .strip_prefix("CALL → ")
            .or_else(|| comment.strip_prefix("TAIL CALL → "));
        match mnemonic {
            "BL" | "BLR" => self.call(callee.unwrap_or(""), line.address, setup),
            "B" => {
                if let Some(callee) = callee {
                    self.call(callee, line.address, setup);
                }
            }
            "STR" | "STUR" => {
                if let [source, target, ..] = parts[..]
                    && let Some((base, offset)) = address(target)
                {
                    let value = register(source).and_then(|r| self.get(r).cloned());
                    self.store(value, base, offset, setup);
                    self.write_back(target);
                }
            }
            "STP" => {
                if let [a, b, target, ..] = parts[..]
                    && let Some((base, offset)) = address(target)
                {
                    for (source, offset) in [(a, offset), (b, offset + 8)] {
                        let value = register(source).and_then(|r| self.get(r).cloned());
                        self.store(value, base, offset, setup);
                    }
                    self.write_back(target);
                }
            }
            "CMP" | "CMN" | "TST" | "CBZ" | "CBNZ" | "TBZ" | "TBNZ" | "BR" | "RET" => {}
            m if m.starts_with("B.") || m.starts_with("ST") => {}
            "LDP" => {
                if let [a, b, from, ..] = parts[..] {
                    let at = address(from);
                    let values = [0, 8].map(|step| {
                        at.and_then(|(base, offset)| self.load(base, offset + step, setup))
                    });
                    for (dest, value) in [a, b].into_iter().zip(values) {
                        if let Some(dest) = register(dest) {
                            self.set(dest, value);
                        }
                    }
                    self.write_back(from);
                }
            }
            _ => {
                let Some(dest) = parts.first().and_then(|p| register(p)) else {
                    return;
                };
                let value = match (mnemonic, &parts[1..]) {
                    ("MOV", [source]) if matches!(*source, "wzr" | "xzr") => Some(Value::Imm(0)),
                    ("MOV", [source]) => immediate(source)
                        .map(Value::Imm)
                        .or_else(|| register(source).and_then(|r| self.get(r).cloned())),
                    ("LDR" | "LDUR", [from, ..]) => {
                        if let Some(label) = comment.strip_prefix("method: ") {
                            Some(Value::Method(label.to_owned()))
                        } else if let Some(class) = comment
                            .strip_prefix("type: typeof(")
                            .and_then(|rest| rest.strip_suffix(')'))
                        {
                            Some(Value::ClassSlot(class.to_owned()))
                        } else {
                            address(from).and_then(|(base, offset)| self.load(base, offset, setup))
                        }
                    }
                    ("ADD", [source, by]) => register(source)
                        .zip(immediate(by))
                        .filter(|(r, _)| *r != SP)
                        .and_then(|(r, by)| self.pointer(r, by))
                        .map(|(value, by)| Value::Offset(Box::new(value), by)),
                    _ => None,
                };
                self.set(dest, value);
                if let Some(from) = parts.get(1).filter(|_| mnemonic.starts_with("LD")) {
                    self.write_back(from);
                }
            }
        }
    }
}

pub(crate) struct Line<'a> {
    pub address: u64,
    pub instruction: &'a str,
    pub comment: &'a str,
}

/// The instruction lines of a listing: `0x…:  MNEMONIC ops  // note`.
pub(crate) fn instructions(listing: &str) -> impl Iterator<Item = Line<'_>> {
    listing.lines().filter_map(|line| {
        let (head, body) = line.split_once(": ")?;
        let address = u64::from_str_radix(head.trim_start().strip_prefix("0x")?, 16).ok()?;
        let (instruction, comment) = body.split_once("//").unwrap_or((body, ""));
        Some(Line {
            address,
            instruction: instruction.trim(),
            comment: comment.trim(),
        })
    })
}

/// How control leaves an instruction.
enum Flow {
    Next,
    Jump(Option<u64>),
    Branch(Option<u64>),
    /// An indirect jump: a switch table.
    Table,
    Stop,
}

fn flow(line: &Line) -> Flow {
    let (mnemonic, rest) = line
        .instruction
        .split_once(' ')
        .unwrap_or((line.instruction, ""));
    let target = || branch_target(line.address, rest.rsplit(',').next().unwrap_or(rest));
    match mnemonic {
        "B" if line.comment.starts_with("TAIL CALL") => Flow::Stop,
        "B" => Flow::Jump(target()),
        "CBZ" | "CBNZ" | "TBZ" | "TBNZ" => Flow::Branch(target()),
        m if m.starts_with("B.") => Flow::Branch(target()),
        "BR" => Flow::Table,
        "RET" => Flow::Stop,
        "BL" if line.comment.contains("Raise") => Flow::Stop,
        _ => Flow::Next,
    }
}

/// `noreturn` holds the runtime helpers that only raise; most have no name.
fn walk(listing: &str, noreturn: &BTreeSet<u64>, instance: bool, setup: &mut Setup) {
    let lines: Vec<Line> = instructions(listing).collect();
    if lines.is_empty() {
        return;
    }
    let index_of: HashMap<u64, usize> = lines
        .iter()
        .enumerate()
        .map(|(i, line)| (line.address, i))
        .collect();
    let leaves = |line: &Line| match flow(line) {
        Flow::Next
            if line
                .instruction
                .strip_prefix("BL ")
                .and_then(|operand| branch_target(line.address, operand))
                .is_some_and(|target| noreturn.contains(&target)) =>
        {
            Flow::Stop
        }
        other => other,
    };
    let mut starts = BTreeSet::from([0]);
    for (i, line) in lines.iter().enumerate() {
        match leaves(line) {
            Flow::Next => continue,
            Flow::Jump(target) | Flow::Branch(target) => {
                starts.extend(target.and_then(|t| index_of.get(&t)));
            }
            Flow::Table | Flow::Stop => {}
        }
        if i + 1 < lines.len() {
            starts.insert(i + 1);
        }
    }
    let starts: Vec<usize> = starts.into_iter().collect();
    let block_at = |index: usize| starts.binary_search(&index).ok();
    let body = |block: usize| {
        let end = starts.get(block + 1).copied().unwrap_or(lines.len());
        &lines[starts[block]..end]
    };
    let mut tables = Vec::new();
    let mut successors: Vec<Vec<usize>> = (0..starts.len())
        .map(|block| {
            let Some(last) = body(block).last() else {
                return Vec::new();
            };
            let next = (block + 1 < starts.len()).then_some(block + 1);
            let to = |target: Option<u64>| {
                target
                    .and_then(|t| index_of.get(&t))
                    .and_then(|&i| block_at(i))
            };
            match leaves(last) {
                Flow::Next => next.into_iter().collect(),
                Flow::Jump(target) => to(target).into_iter().collect(),
                Flow::Branch(target) => to(target).into_iter().chain(next).collect(),
                Flow::Table => {
                    tables.push(block);
                    Vec::new()
                }
                Flow::Stop => Vec::new(),
            }
        })
        .collect();
    // A switch table's targets are the blocks nothing else leads to.
    let reached: BTreeSet<usize> = successors.iter().flatten().copied().collect();
    let orphans: Vec<usize> = (1..starts.len()).filter(|b| !reached.contains(b)).collect();
    for block in tables {
        successors[block].clone_from(&orphans);
    }

    let mut entry = State::default();
    if instance {
        entry.registers.insert(0, Value::This);
    }
    let mut inputs: Vec<Option<State>> = vec![None; starts.len()];
    inputs[0] = Some(entry);
    let mut work = BTreeSet::from([0]);
    while let Some(block) = work.pop_first() {
        let Some(mut state) = inputs[block].clone() else {
            continue;
        };
        let mut scratch = Setup::default();
        for line in body(block) {
            state.step(line, &mut scratch);
        }
        for &next in &successors[block] {
            let joined = match &inputs[next] {
                Some(held) => held.join(&state),
                None => state.clone(),
            };
            if inputs[next].as_ref() != Some(&joined) {
                inputs[next] = Some(joined);
                work.insert(next);
            }
        }
    }
    // Only the settled states may record anything.
    for (block, input) in inputs.into_iter().enumerate() {
        if let Some(mut state) = input {
            for line in body(block) {
                state.step(line, setup);
            }
        }
    }
}

/// Walks an instance method's ARM64 listing. `setup` collects across methods
/// of one class.
pub fn read_setup(listing: &str, noreturn: &BTreeSet<u64>, setup: &mut Setup) {
    walk(listing, noreturn, true, setup);
}

/// What a method reads and writes: static fields, and fields of `this` when it
/// is an `instance` method.
pub fn field_accesses(listing: &str, noreturn: &BTreeSet<u64>, instance: bool) -> Setup {
    let mut setup = Setup::default();
    walk(listing, noreturn, instance, &mut setup);
    setup
}

/// The panel a method reference opens: `ViewMgr.Show…View<T>` or `JumpToView<T>`.
pub fn opened_panel(method: &str) -> Option<String> {
    let (name, _) = method.split_once('<')?;
    let called = name.rsplit_once('.').is_some_and(|(class, called)| {
        class.rsplit('.').next() == Some("ViewMgr")
            && (called.starts_with("Show") && called.ends_with("View") || called == "JumpToView")
    });
    called.then(|| generic_argument(method)).flatten()
}

/// Panels a method's metadata references can open and the client messages
/// (`gs.….C<Name>`) it constructs.
pub fn read_references(listing: &str, opens: &mut BTreeSet<String>, sends: &mut BTreeSet<String>) {
    for line in instructions(listing) {
        if let Some(method) = line.comment.strip_prefix("method: ") {
            opens.extend(opened_panel(method));
        } else if let Some(name) = line
            .comment
            .strip_prefix("type: typeof(")
            .and_then(|rest| rest.strip_suffix(')'))
            .filter(|name| name.starts_with("gs."))
        {
            let mut short = name.rsplit('.').next().unwrap_or(name).chars();
            if short.next() == Some('C') && short.next().is_some_and(char::is_uppercase) {
                sends.insert(name.to_owned());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers the instructions from 0x1000, so branch offsets can be counted
    /// in lines: `$+0x8` is two lines down.
    fn listing(lines: &[&str]) -> String {
        lines
            .iter()
            .enumerate()
            .map(|(i, line)| format!("0x{:x}:  {line}\n", 0x1000 + 4 * i))
            .collect()
    }

    fn read(lines: &[&str]) -> Setup {
        let mut setup = Setup::default();
        // The one helper the tests call that does not return.
        read_setup(
            &listing(lines),
            &BTreeSet::from([0x1014 - 0x100]),
            &mut setup,
        );
        setup
    }

    fn at(root: Root, steps: &[Step]) -> Source {
        Source {
            root,
            steps: steps.to_vec(),
        }
    }

    fn method(name: &str) -> String {
        format!("SC.UI.MailPanel.{name}()")
    }

    /// `x22 = new delegate(this, <method>)`.
    fn delegate(name: &str) -> [String; 6] {
        [
            "BL $-0x10  // CALL → IL2CPP_Box".to_owned(),
            "MOV x22, x0".to_owned(),
            format!("LDR x2, [x9]  // method: {}", method(name)),
            "MOV x1, x19".to_owned(),
            "BL $+0x10  // CALL → VoidDelegate..ctor".to_owned(),
            "NOP".to_owned(),
        ]
    }

    #[test]
    fn slots_and_listeners_are_read_from_a_setup_listing() {
        let built = delegate("OnGetReward");
        let mut lines = vec![
            "STP x19, x30, [sp, #0x30]",
            "MOV x19, x0",
            "BL $+0x10  // CALL → Component.get_gameObject",
            "BL $+0x10  // CALL → GameObject.GetComponent<object>",
            "MOV x20, x0",
            "LDR x0, [x0, #0x18]",
            "MOV w1, wzr",
            "BL $+0x10  // CALL → List<object>.get_Item",
            "BL $+0x10  // CALL → GameObject.get_gameObject",
            "STR x0, [x19, #0x50]",
            "LDR x8, [x23, #0x4f8]  // method: UnityEngine.GameObject.GetComponent<Text>()",
            "LDR x1, [x8]",
            "BL $+0x10  // CALL → GameObject.GetComponent<object>",
            "STR x0, [x19, #0x58]",
            "LDR x0, [x20, #0x18]!",
            "LDR x0, [x20]",
            "MOV w1, #0x2",
            "BL $+0x10  // CALL → List<object>.get_Item",
            "STR x0, [x19, #0x60]",
            "LDR x0, [x19, #0x60]",
            "BL $+0x10  // CALL → ClickListener.Get",
            "MOV x20, x0",
        ];
        lines.extend(built.iter().map(String::as_str));
        lines.push("STR x22, [x20, #0x20]");
        let setup = read(&lines);
        assert_eq!(
            setup.slots.into_iter().collect::<Vec<_>>(),
            [
                ((0, 0x50), None),
                ((0, 0x58), Some("Text".to_owned())),
                ((2, 0x60), None),
            ]
        );
        assert_eq!(
            setup.handlers,
            [(
                at(Root::Field(0x60), &[]),
                Event::Listener("ClickListener".to_owned(), 0x20),
                method("OnGetReward")
            )]
        );
    }

    #[test]
    fn a_listener_on_a_member_names_the_member_not_its_holder() {
        let built = delegate("OnClean");
        let mut lines = vec![
            "MOV x19, x0",
            "LDR x8, [x19, #0x70]",
            "LDR x0, [x8, #0x28]",
            "BL $+0x10  // CALL → ClickListener.Get",
            "MOV x20, x0",
        ];
        lines.extend(built.iter().map(String::as_str));
        lines.extend([
            "STR x22, [x20, #0x18]",
            // `m_radio.GetComponent<Toggle>().onValueChanged.AddListener`
            "LDR x0, [x19, #0x78]",
            "LDR x1, [x9]  // method: UnityEngine.GameObject.GetComponent<Toggle>()",
            "BL $+0x10  // CALL → GameObject.GetComponent<object>",
            "BL $+0x10  // CALL → Toggle.get_onValueChanged",
            "MOV x1, x22",
            "BL $+0x10  // CALL → UnityEvent.AddListener",
        ]);
        // x22 is callee saved, so the delegate is still there for AddListener.
        let setup = read(&lines);
        assert_eq!(
            setup.handlers,
            [
                (
                    at(Root::Field(0x70), &[Step::Member(0x28)]),
                    Event::Listener("ClickListener".to_owned(), 0x18),
                    method("OnClean")
                ),
                (
                    at(
                        Root::Field(0x78),
                        &[
                            Step::Component("Toggle".to_owned()),
                            Step::Named("onValueChanged")
                        ]
                    ),
                    Event::AddListener,
                    method("OnClean")
                ),
            ]
        );
    }

    #[test]
    fn a_register_two_paths_disagree_on_names_no_target() {
        let built = delegate("OnDrag");
        let mut lines = vec![
            "MOV x19, x0",
            "LDR x23, [x19, #0x50]",
            "CBZ x8, $+0xc",
            // Only this side path reloads x23, and it leaves the method.
            "LDR x23, [x19, #0x58]",
            "B $+0x200  // TAIL CALL → Wrapper.Run",
            "MOV x0, x23",
            "BL $+0x10  // CALL → ClickListener.Get",
            "MOV x20, x0",
        ];
        lines.extend(built.iter().map(String::as_str));
        lines.push("STR x22, [x20, #0x18]");
        let setup = read(&lines);
        assert_eq!(setup.handlers.len(), 1);
        assert_eq!(setup.handlers[0].0, at(Root::Field(0x50), &[]));

        // Both paths reach the use with a different field: unknown, not a guess.
        lines[4] = "NOP";
        let setup = read(&lines);
        assert_eq!(setup.handlers[0].0, at(Root::Unknown, &[]));
    }

    #[test]
    fn a_lambda_read_from_its_static_cache_is_the_one_built_there() {
        let built = delegate("OnCached");
        let mut lines = vec![
            "MOV x19, x0",
            "LDR x20, [x19, #0x50]",
            "MOV x0, x20",
            "BL $+0x10  // CALL → ClickListener.Get",
            "MOV x20, x0",
            "LDR x23, [x23, #0xbf8]  // type: typeof(A.<>c)",
            "LDR x0, [x23]",
            "LDR x8, [x0, #0xb8]",
            "LDR x22, [x8, #0x10]",
            "CBNZ x22, $+0x2c",
        ];
        lines.extend(built.iter().map(String::as_str));
        lines.push("LDR x8, [x23]");
        lines.push("LDR x8, [x8, #0xb8]");
        lines.push("STR x22, [x8, #0x10]");
        lines.push("STR x22, [x20, #0x18]");
        // The same offset in some other object is not the cache.
        lines.push("LDR x9, [x9]");
        lines.push("LDR x1, [x9, #0x10]");
        lines.push("STR x1, [x19, #0x58]");
        lines.push("STR x1, [x20, #0x20]");
        let setup = read(&lines);
        assert_eq!(
            setup.handlers,
            [(
                at(Root::Field(0x50), &[]),
                Event::Listener("ClickListener".to_owned(), 0x18),
                method("OnCached")
            )]
        );
    }

    #[test]
    fn a_lambda_cached_in_a_closure_is_the_one_built_there() {
        let built = delegate("OnPick");
        let mut lines = vec![
            "MOV x19, x0",
            "BL $-0x10  // CALL → IL2CPP_ObjectNew",
            "MOV x21, x0",
            "LDR x0, [x19, #0x50]",
            "BL $+0x10  // CALL → ClickListener.Get",
            "MOV x20, x0",
            "LDR x22, [x21, #0x28]",
            "CBNZ x22, $+0x20",
        ];
        lines.extend(built.iter().map(String::as_str));
        lines.push("STR x22, [x21, #0x28]");
        lines.push("STR x22, [x20, #0x18]");
        let setup = read(&lines);
        assert_eq!(setup.handlers.len(), 1);
        assert_eq!(setup.handlers[0].2, method("OnPick"));
    }

    #[test]
    fn a_landing_pad_that_raises_does_not_flow_into_the_next_block() {
        let setup = read(&[
            "MOV x19, x0",
            "BL $+0x10  // CALL → Component.get_gameObject",
            "BL $+0x10  // CALL → GameObject.GetComponent<object>",
            "LDR x20, [x0, #0x18]!",
            "B $+0x8",
            // The landing pad: textually before the code that follows the jump.
            "BL $-0x100  // CALL → sub_D9C7DC",
            "MOV w1, wzr",
            "MOV x0, x20",
            "BL $+0x10  // CALL → List<object>.get_Item",
            "STR x0, [x19, #0x50]",
            "MOV x20, x8",
            "CBZ x0, $-0x18",
        ]);
        assert_eq!(setup.slots.len(), 1);
    }

    #[test]
    fn references_name_opened_panels_and_client_messages() {
        let (mut opens, mut sends) = (BTreeSet::new(), BTreeSet::new());
        read_references(
            &listing(&[
                "LDR x0, [x0]  // method: ViewMgr.ShowView<MailPanel>()",
                "LDR x0, [x0]  // method: ViewMgr.ShowView<object>()",
                "LDR x0, [x0]  // method: ViewMgr.IsShow<BagPanel>()",
                "LDR x0, [x0]  // method: SC.UI.ViewMgr.ShowSingleView<HelpPanel>()",
                "LDR x0, [x0]  // method: ViewMgr.JumpToView<TeamPanel>()",
                "LDR x0, [x0]  // method: ViewMgr.HideView<StorePanel>()",
                "LDR x0, [x0]  // type: typeof(gs.mail.CGetMail)",
                "LDR x0, [x0]  // type: typeof(gs.mail.SMailList)",
                "LDR x0, [x0]  // type: typeof(System.CLSCompliantAttribute)",
            ]),
            &mut opens,
            &mut sends,
        );
        assert_eq!(
            opens.into_iter().collect::<Vec<_>>(),
            ["HelpPanel", "MailPanel", "TeamPanel"]
        );
        assert_eq!(sends.into_iter().collect::<Vec<_>>(), ["gs.mail.CGetMail"]);
    }

    #[test]
    fn static_fields_are_read_and_written_through_the_class() {
        let read = read(&[
            "LDR x20, [x20, #0xa98]  // type: typeof(N.C)",
            "LDR x8, [x20]",
            "LDR x8, [x8, #0xb8]",
            "STR x19, [x8]",
            "LDR w9, [x8, #0x8]",
            "LDR s0, [x8, #0xc]",
            "STRB wzr, [x8, #0x10]",
            "STP w9, w10, [x8, #0x14]",
            "ADD x10, x8, #0x20",
            "LDRH w11, [x10]",
            "BL $+0x100  // CALL → A.B",
            // x8 does not survive a call.
            "STR x19, [x8, #0x28]",
            "LDR x8, [x20]",
            "LDR x21, [x8, #0xb8]",
            "CBZ x1, $+0x8",
            "MOV x21, x2",
            // Only one path still holds the statics.
            "STR x19, [x21, #0x30]",
            "RET",
        ]);
        let at = |offset, write| ("N.C".to_owned(), offset, write);
        assert_eq!(
            read.statics,
            BTreeSet::from([
                at(0, true),
                at(0x8, false),
                at(0xc, false),
                at(0x10, true),
                at(0x14, true),
                at(0x18, true),
                at(0x20, false),
            ])
        );
    }
}
