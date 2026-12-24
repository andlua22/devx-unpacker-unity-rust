//! Reads what a controller method wires up, from its ARM64 listing: which
//! `GameObjectData` slot each field is filled from, and which method each
//! button listener calls. A linear walk: setup methods are straight-line code
//! whose branches only skip to a common exit.

use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Where a listened-to object came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Instance field of the controller, by offset.
    Field(u64),
    /// Root `GameObjectData` slot that no field holds.
    Slot(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Assigned to the member at this offset of the named listener class
    /// (`onClick` of `ClickListener`, `onDown` of `DownUpListener`...).
    Member(String, u64),
    /// Passed to `AddListener`.
    AddListener,
}

#[derive(Debug, Default)]
pub struct Setup {
    /// slot -> (field offset, component type when one was taken from the slot).
    pub slots: BTreeMap<(usize, u64), Option<String>>,
    /// (source, event, callback as its `MethodInfo` label names it).
    pub handlers: Vec<(Source, Event, String)>,
}

#[derive(Clone, Debug)]
enum Value {
    This,
    SelfObject,
    /// The controller's own `GameObjectData`.
    Data,
    Imm(u64),
    Slot(usize, Option<String>),
    Field(u64),
    /// A member read from the object a field holds, or from `Data`.
    Member(Box<Value>),
    Method(String),
    /// What `<class>Listener.Get` returned for a source.
    Listener(String, Source),
    /// Any other call result, told apart by number.
    Result(u32),
    /// A value plus a constant, left by `ADD` or a writeback address.
    Offset(Box<Value>, u64),
}

#[derive(Default)]
struct State {
    registers: HashMap<u8, Value>,
    stack: HashMap<u64, Value>,
    /// Field offset -> what this method last stored there.
    fields: HashMap<u64, Value>,
    delegates: HashMap<u32, String>,
    results: u32,
    /// Offsets of `this` read (`false`) or written (`true`).
    accesses: BTreeSet<(u64, bool)>,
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

impl State {
    fn get(&self, register: u8) -> Option<&Value> {
        self.registers.get(&register)
    }

    fn set(&mut self, register: u8, value: Option<Value>) {
        match value {
            Some(value) => self.registers.insert(register, value),
            None => self.registers.remove(&register),
        };
    }

    /// An epilogue pops callee-saved registers this walk never saw pushed with
    /// a known value. The code after it is another path, where they still hold.
    fn restore(&mut self, register: u8, value: Option<Value>, from: &str) {
        if value.is_some() || register < 19 || !from.starts_with("[sp") {
            self.set(register, value);
        }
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

    fn load(&mut self, base: u8, offset: u64) -> Option<Value> {
        if base == SP {
            return self.stack.get(&offset).cloned();
        }
        let (value, offset) = self.pointer(base, offset)?;
        match &value {
            Value::This => {
                self.accesses.insert((offset, false));
                Some(Value::Field(offset))
            }
            // `*method_info_cell` is still that method.
            Value::Method(label) if offset == 0 => Some(Value::Method(label.clone())),
            Value::Data | Value::Slot(..) | Value::Field(_) | Value::Member(_) => {
                Some(Value::Member(Box::new(match self.held(&value) {
                    Value::Data => Value::Data,
                    _ => value.clone(),
                })))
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
        let Some((target, offset)) = self.pointer(base, offset) else {
            return;
        };
        match (Some(target), value) {
            (Some(Value::This), value) => {
                self.accesses.insert((offset, true));
                let Some(value) = value.map(|v| self.held(&v)) else {
                    self.fields.remove(&offset);
                    return;
                };
                if let Value::Slot(slot, component) = &value {
                    setup.slots.insert((*slot, offset), component.clone());
                }
                self.fields.insert(offset, value);
            }
            (Some(Value::Listener(class, source)), Some(Value::Result(id))) => {
                if let Some(callback) = self.delegates.get(&id) {
                    let event = Event::Member(class, offset);
                    setup.handlers.push((source, event, callback.clone()));
                }
            }
            _ => {}
        }
    }

    /// The field or slot an object was reached from.
    fn source(&self, value: &Value) -> Option<Source> {
        match value {
            Value::Field(offset) => Some(Source::Field(*offset)),
            Value::Member(of) => self.source(of),
            Value::Listener(_, source) => Some(source.clone()),
            Value::Slot(slot, _) => Some(
                self.fields
                    .iter()
                    .filter(|(_, held)| matches!(held, Value::Slot(other, None) if other == slot))
                    .map(|(offset, _)| *offset)
                    .min()
                    .map_or(Source::Slot(*slot), Source::Field),
            ),
            _ => None,
        }
    }

    fn call(&mut self, callee: &str, setup: &mut Setup) {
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
            result = match first.map(|v| self.held(&v)) {
                Some(Value::This | Value::SelfObject)
                    if component.as_deref().is_none_or(|c| c == "GameObjectData") =>
                {
                    Some(Value::Data)
                }
                Some(Value::Slot(slot, _)) => Some(Value::Slot(slot, component)),
                _ => None,
            };
        } else if name == "get_Item" {
            if let (Some(Value::Member(of)), Some(Value::Imm(index))) = (&first, &arguments[1])
                && matches!(self.held(of), Value::Data)
            {
                result = Some(Value::Slot(*index as usize, None));
            }
        } else if let Some(class) = callee
            .strip_suffix(".Get")
            .filter(|class| class.ends_with("Listener"))
        {
            result = first
                .and_then(|v| self.source(&v))
                .map(|source| Value::Listener(class.to_owned(), source));
        } else if matches!(name, "get_onClick" | "get_onValueChanged" | "get_onEndEdit") {
            result = first;
        } else if callee == "Delegate.Combine" {
            result = arguments[1].clone();
        } else if callee.ends_with("..ctor") {
            if let (Some(Value::Result(id)), Some(Value::Method(label))) = (first, &arguments[2]) {
                self.delegates.insert(id, label.clone());
            }
        } else if name == "AddListener"
            && let Some(Value::Result(id)) = arguments[1]
            && let Some(callback) = self.delegates.get(&id).cloned()
            && let Some(source) = first.and_then(|v| self.source(&v))
        {
            setup.handlers.push((source, Event::AddListener, callback));
        }
        self.clobber();
        let result = result.unwrap_or_else(|| {
            self.results += 1;
            Value::Result(self.results)
        });
        self.registers.insert(0, result);
    }

    /// Drops what a call or a jump does not preserve.
    fn clobber(&mut self) {
        self.registers.retain(|register, _| *register >= 19);
    }

    fn step(&mut self, instruction: &str, comment: &str, setup: &mut Setup) {
        let (mnemonic, rest) = instruction.split_once(' ').unwrap_or((instruction, ""));
        let parts = operands(rest);
        let callee = comment
            .strip_prefix("CALL → ")
            .or_else(|| comment.strip_prefix("TAIL CALL → "));
        match mnemonic {
            "BL" | "BLR" => self.call(callee.unwrap_or(""), setup),
            "B" | "BR" | "RET" => {
                if let Some(callee) = callee {
                    self.call(callee, setup);
                }
                self.clobber();
            }
            "STR" | "STUR" => {
                if let [source, target] = parts[..]
                    && let Some((base, offset)) = address(target)
                {
                    let value = register(source).and_then(|r| self.get(r).cloned());
                    self.store(value, base, offset, setup);
                    self.write_back(target);
                }
            }
            "STP" => {
                if let [a, b, target] = parts[..]
                    && let Some((base, offset)) = address(target)
                {
                    for (source, offset) in [(a, offset), (b, offset + 8)] {
                        let value = register(source).and_then(|r| self.get(r).cloned());
                        self.store(value, base, offset, setup);
                    }
                    self.write_back(target);
                }
            }
            "CMP" | "CMN" | "TST" | "CBZ" | "CBNZ" | "TBZ" | "TBNZ" => {}
            m if m.starts_with("B.") || m.starts_with("ST") => {}
            "LDP" => {
                if let [a, b, from, ..] = parts[..] {
                    let at = address(from);
                    for (dest, step) in [(a, 0), (b, 8)] {
                        if let Some(dest) = register(dest) {
                            let value =
                                at.and_then(|(base, offset)| self.load(base, offset + step));
                            self.restore(dest, value, from);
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
                    ("LDR" | "LDUR", [from]) => match comment.strip_prefix("method: ") {
                        Some(label) => Some(Value::Method(label.to_owned())),
                        None => address(from).and_then(|(base, offset)| self.load(base, offset)),
                    },
                    ("ADD", [source, by]) => register(source)
                        .zip(immediate(by))
                        .filter(|(r, _)| *r != SP)
                        .and_then(|(r, by)| self.pointer(r, by))
                        .map(|(value, by)| Value::Offset(Box::new(value), by)),
                    _ => None,
                };
                match parts.get(1) {
                    Some(from) if mnemonic.starts_with("LD") => {
                        self.restore(dest, value, from);
                        self.write_back(from);
                    }
                    _ => self.set(dest, value),
                }
            }
        }
    }
}

/// The instruction lines of a listing: address, instruction, comment.
pub(crate) fn instructions(listing: &str) -> impl Iterator<Item = (u64, &str, &str)> {
    listing.lines().filter_map(|line| {
        let (head, body) = line.split_once(": ")?;
        let address = u64::from_str_radix(head.trim_start().strip_prefix("0x")?, 16).ok()?;
        let (instruction, comment) = body.split_once("//").unwrap_or((body, ""));
        Some((address, instruction.trim(), comment.trim()))
    })
}

fn walk(listing: &str, instance: bool, setup: &mut Setup) -> State {
    let mut state = State::default();
    if instance {
        state.registers.insert(0, Value::This);
    }
    for (_, instruction, comment) in instructions(listing) {
        state.step(instruction, comment, setup);
    }
    state
}

/// Walks an instance method's ARM64 listing (`0x…:  MNEMONIC ops  // note`).
/// `setup` collects across methods of one class.
pub fn read_setup(listing: &str, setup: &mut Setup) {
    walk(listing, true, setup);
}

/// Offsets an instance method reads (`false`) and writes (`true`) on `this`.
pub fn field_accesses(listing: &str) -> BTreeSet<(u64, bool)> {
    walk(listing, true, &mut Setup::default()).accesses
}

/// Panels a method's metadata references can open (`ViewMgr.Show*View<T>`) and
/// the client messages (`gs.….C<Name>`) it constructs.
pub fn read_references(listing: &str, opens: &mut BTreeSet<String>, sends: &mut BTreeSet<String>) {
    for line in listing.lines() {
        let Some((_, comment)) = line.split_once("// ") else {
            continue;
        };
        let comment = comment.trim();
        if let Some(method) = comment.strip_prefix("method: ") {
            let shows = ["ViewMgr.ShowView<", "ViewMgr.ShowTopView<"]
                .iter()
                .any(|prefix| method.starts_with(prefix) || method.contains(&format!(".{prefix}")));
            if let Some(panel) = shows.then(|| generic_argument(method)).flatten() {
                opens.insert(panel);
            }
        } else if let Some(name) = comment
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

    const AWAKE: &str = "\
0x1000:  MOV x19, x0
0x1004:  TBZ w0, #0x0, $+0x8
0x1004:  LDP x19, x30, [sp, #0x30]
0x1004:  B $+0x40  // TAIL CALL → Wrapper.Run
0x1004:  MOV x0, x19
0x1004:  BL $+0x10  // CALL → Component.get_gameObject
0x1008:  BL $+0x10  // CALL → GameObject.GetComponent<object>
0x100c:  MOV x20, x0
0x1010:  LDR x0, [x0, #0x18]
0x1014:  MOV w1, wzr
0x1018:  BL $+0x10  // CALL → List<object>.get_Item
0x101c:  BL $+0x10  // CALL → GameObject.get_gameObject
0x1020:  STR x0, [x19, #0x50]
0x1024:  LDR x8, [x23, #0x4f8]  // method: UnityEngine.GameObject.GetComponent<Text>()
0x1028:  LDR x1, [x8]
0x102c:  BL $+0x10  // CALL → GameObject.GetComponent<object>
0x1030:  STR x0, [x19, #0x58]
0x1034:  LDR x0, [x20, #0x18]!
0x1038:  LDR x0, [x20]
0x1038:  MOV w1, #0x2
0x103c:  BL $+0x10  // CALL → List<object>.get_Item
0x1040:  STR x0, [x19, #0x60]
0x1044:  LDR x0, [x19, #0x60]
0x1048:  LDR x1, [x21]
0x104c:  BL $+0x10  // CALL → UIEventListener.Get
0x1050:  MOV x20, x0
0x1054:  BL $-0x10  // CALL → IL2CPP_Box
0x1058:  LDR x8, [x8, #0x4b0]  // method: SC.UI.MailPanel.OnGetReward()
0x105c:  MOV x1, x19
0x1060:  MOV x21, x0
0x1064:  LDR x2, [x8]
0x1068:  BL $+0x10  // CALL → VoidDelegate..ctor
0x106c:  STR x21, [x20, #0x20]
0x1070:  LDR x0, [x19, #0x78]
0x1074:  BL $-0x10  // CALL → IL2CPP_Box
0x1078:  MOV x22, x0
0x107c:  LDR x2, [x9]  // method: SC.UI.MailPanel.OnChanged()
0x1080:  BL $+0x10  // CALL → UnityAction<string>..ctor
0x1084:  LDR x0, [x19, #0x58]
0x1088:  LDR x0, [x0, #0x100]
0x108c:  MOV x1, x22
0x1090:  BL $+0x10  // CALL → UnityEvent.AddListener
";

    #[test]
    fn references_name_opened_panels_and_client_messages() {
        let (mut opens, mut sends) = (BTreeSet::new(), BTreeSet::new());
        read_references(
            "0x1:  LDR x0, [x0]  // method: ViewMgr.ShowView<MailPanel>()
0x2:  LDR x0, [x0]  // method: ViewMgr.ShowView<object>()
0x3:  LDR x0, [x0]  // method: ViewMgr.IsShow<BagPanel>()
0x4:  LDR x0, [x0]  // type: typeof(gs.mail.CGetMail)
0x5:  LDR x0, [x0]  // type: typeof(gs.mail.SMailList)
0x6:  LDR x0, [x0]  // type: typeof(System.CLSCompliantAttribute)",
            &mut opens,
            &mut sends,
        );
        assert_eq!(opens.into_iter().collect::<Vec<_>>(), ["MailPanel"]);
        assert_eq!(sends.into_iter().collect::<Vec<_>>(), ["gs.mail.CGetMail"]);
    }

    #[test]
    fn slots_and_listeners_are_read_from_a_setup_listing() {
        let mut setup = Setup::default();
        read_setup(AWAKE, &mut setup);
        assert_eq!(
            setup.slots.into_iter().collect::<Vec<_>>(),
            [
                ((0, 0x50), None),
                ((0, 0x58), Some("Text".to_owned())),
                ((2, 0x60), None),
            ]
        );
        let method = |name: &str| format!("SC.UI.MailPanel.{name}()");
        assert_eq!(
            setup.handlers,
            [
                (
                    Source::Field(0x60),
                    Event::Member("UIEventListener".to_owned(), 0x20),
                    method("OnGetReward")
                ),
                (Source::Field(0x58), Event::AddListener, method("OnChanged")),
            ]
        );
    }
}
