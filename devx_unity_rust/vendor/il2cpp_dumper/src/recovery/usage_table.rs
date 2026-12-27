//! Names for the metadata-usage slots that a memory dump no longer holds as
//! tokens.
//!
//! The usage table is one run of pointer-sized slots. A slot that the runtime
//! has not reached still holds its token; one that it has holds a pointer. A
//! pointer slot is named where a source leaves one possible answer, and, marked
//! apart, where the tokens around it do.

use crate::il2cpp::base::Il2Cpp;
use crate::il2cpp::enums::Il2CppTypeEnum;
use crate::il2cpp::metadata::Metadata;
use std::collections::{BTreeMap, HashMap, HashSet};

/// One slot of the usage table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Token { kind: u8, index: u32 },
    Word(u64),
}

/// What the image says about the pointers in the table.
pub struct Sources<'a> {
    /// The `MetadataRegistration.types[]` entry at an address.
    pub type_at: &'a dyn Fn(u64) -> Option<u32>,
    /// `Il2CppGenericClass.cached_class` to a type of that class. Several types
    /// share a class; they differ in qualifiers only, so only the name of the
    /// one given here is meant.
    pub class_types: &'a HashMap<u64, u32>,
    pub field_refs: u32,
}

const TYPE_INFO: u8 = 1;
const IL2CPP_TYPE: u8 = 2;
const FIELD_INFO: u8 = 4;
const STRING: u8 = 5;
const METHOD_REF: u8 = 6;

/// Tokens further apart than this are not in one table: the longest run of
/// slots without a token is a few hundred.
const TABLE_GAP: u64 = 0x2000;

/// Below this a word of a 64-bit dump is not a pointer.
const LOWEST_POINTER: u64 = 1 << 32;

/// The first address and the end of the usage table among all tokens found:
/// the largest run of tokens, up to its last string token.
pub fn table_range(tokens: &[(u64, u8, u32)]) -> Option<(u64, u64)> {
    let mut sorted: Vec<(u64, u8)> = tokens.iter().map(|t| (t.0, t.1)).collect();
    sorted.sort_unstable();
    let table = sorted
        .chunk_by(|a, b| b.0 - a.0 <= TABLE_GAP)
        .max_by_key(|run| run.len())?;
    let last = table.iter().rev().find(|t| t.1 == STRING)?;
    Some((table.first()?.0, last.0 + 8))
}

fn pointer(slots: &[Slot], at: usize) -> Option<u64> {
    match slots.get(at) {
        Some(&Slot::Word(value)) if value >= LOWEST_POINTER => Some(value),
        _ => None,
    }
}

/// `(position, kind, index)` of every pointer slot with one possible answer, in
/// position order.
pub fn infer_exact(slots: &[Slot], sources: &Sources) -> Vec<(usize, u8, u32)> {
    let mut found = BTreeMap::new();

    // A pointer to a `types[]` entry, or to a class that a generic class holds.
    for (at, slot) in slots.iter().enumerate() {
        let &Slot::Word(value) = slot else { continue };
        if let Some(index) = (sources.type_at)(value).filter(|_| value != 0) {
            found.insert(at, (IL2CPP_TYPE, index));
        } else if let Some(&index) = pointer(slots, at).and_then(|v| sources.class_types.get(&v)) {
            found.insert(at, (TYPE_INFO, index));
        }
    }

    // The FieldInfo slots are one block, in field-reference order. Every token
    // of that kind has to agree on where it starts.
    let mut starts = slots.iter().enumerate().filter_map(|(at, slot)| match *slot {
        Slot::Token {
            kind: FIELD_INFO,
            index,
        } => Some(at.checked_sub(index as usize)),
        _ => None,
    });
    let block = starts
        .next()
        .flatten()
        .filter(|&first| starts.all(|other| other == Some(first)));
    if let Some(block) = block {
        for index in 0..sources.field_refs {
            if pointer(slots, block + index as usize).is_some() {
                found.entry(block + index as usize).or_insert((FIELD_INFO, index));
            }
        }
    }

    // The string slots are in literal order, but not every literal has one. A
    // run of pointers is named where it holds exactly the literals between its
    // neighbours.
    let strings: Vec<(usize, u32)> = slots
        .iter()
        .enumerate()
        .filter_map(|(at, slot)| match *slot {
            Slot::Token {
                kind: STRING,
                index,
            } => Some((at, index)),
            _ => None,
        })
        .collect();
    // Before the first string token the neighbour is the end of the FieldInfo
    // block, where literal 0 would come next.
    let head = block.zip(strings.first()).and_then(|(block, &first)| {
        Some((block + sources.field_refs as usize, 0, first))
    });
    let runs = strings.windows(2).filter_map(|pair| {
        let ((at, index), next) = (pair[0], pair[1]);
        Some((at + 1, index.checked_add(1)?, next))
    });
    for (from, literal, (to, end)) in head.into_iter().chain(runs) {
        let fits = from < to && end >= literal && (end - literal) as usize == to - from;
        if fits && (from..to).all(|at| pointer(slots, at).is_some() && !found.contains_key(&at)) {
            for (offset, at) in (from..to).enumerate() {
                found.insert(at, (STRING, literal + offset as u32));
            }
        }
    }

    found
        .into_iter()
        .map(|(at, (kind, index))| (at, kind, index))
        .collect()
}

/// `(position, kind, index)` of the pointer slots that lie between two tokens
/// of one kind whose indices leave exactly as many as there are slots, where
/// the tokens around those two increase as well. This is an inference and not a
/// reading: the table is not strictly in index order. Only tokens anchor a run,
/// never a slot another rule named. A slot in `exact` is left to that answer,
/// and a run where it says another kind is refused.
pub fn infer_gaps(slots: &[Slot], exact: &[(usize, u8, u32)]) -> Vec<(usize, u8, u32)> {
    let tokens: Vec<(usize, u8, u32)> = slots
        .iter()
        .enumerate()
        .filter_map(|(at, slot)| match *slot {
            Slot::Token { kind, index } => Some((at, kind, index)),
            Slot::Word(_) => None,
        })
        .collect();
    let used: HashSet<(u8, u32)> = tokens.iter().map(|t| (t.1, t.2)).collect();
    let exact: HashMap<usize, u8> = exact.iter().map(|e| (e.0, e.1)).collect();

    let mut found = Vec::new();
    for around in tokens.windows(4) {
        let &[before, left, right, after] = around else {
            continue;
        };
        let kind = left.1;
        if !matches!(kind, TYPE_INFO | METHOD_REF)
            || [before.1, right.1, after.1] != [kind; 3]
            || before.2 >= left.2
            || after.2 <= right.2
        {
            continue;
        }
        let run = left.0 + 1..right.0;
        if right.2.checked_sub(left.2).map(|d| d as usize) != Some(run.len() + 1) {
            continue;
        }
        let index = |at: usize| left.2 + (at - left.0) as u32;
        let fits = |at: usize| {
            pointer(slots, at).is_some()
                && !used.contains(&(kind, index(at)))
                && exact.get(&at).is_none_or(|&other| other == kind)
        };
        if run.clone().all(fits) {
            found.extend(
                run.filter(|at| !exact.contains_key(at))
                    .map(|at| (at, kind, index(at))),
            );
        }
    }
    found
}

/// The address of the usage table of this image and its slots, given the tokens
/// found in the image. Nothing on a 32-bit image: a pointer there cannot be told
/// from a number.
pub fn table_slots(il2cpp: &Il2Cpp, tokens: &[(u64, u8, u32)]) -> Option<(u64, Vec<Slot>)> {
    if il2cpp.is_32bit {
        return None;
    }
    let (start, end) = table_range(tokens)?;
    let held: HashMap<u64, (u8, u32)> = tokens.iter().map(|t| (t.0, (t.1, t.2))).collect();
    let slots = (start..end)
        .step_by(8)
        .map(|rva| match held.get(&rva) {
            Some(&(kind, index)) => Slot::Token { kind, index },
            None => Slot::Word(
                il2cpp
                    .map_vatr(rva.wrapping_add(il2cpp.image_base))
                    .ok()
                    .and_then(|offset| il2cpp.stream.peek_u64_at(offset).ok())
                    .unwrap_or(0),
            ),
        })
        .collect();
    Some((start, slots))
}

/// See [`Sources::class_types`].
pub fn class_types(il2cpp: &Il2Cpp) -> HashMap<u64, u32> {
    // The lowest type index of each class, so that the choice does not change
    // from run to run.
    let mut found: HashMap<u64, u32> = HashMap::new();
    for (index, t) in il2cpp.types.iter().enumerate() {
        if Il2CppTypeEnum::from_u8(t.type_enum) != Some(Il2CppTypeEnum::GenericInst)
            || t.byref != 0
        {
            continue;
        }
        if let Ok(class) = il2cpp.peek_generic_class(t.generic_class()) {
            if class.cached_class >= LOWEST_POINTER {
                found.entry(class.cached_class).or_insert(index as u32);
            }
        }
    }
    found
}

/// The pointer slots that got a name, each as `(rva, kind, index)`.
#[derive(Debug, Default)]
pub struct LiveSlots {
    /// One answer is possible.
    pub exact: Vec<(u64, u8, u32)>,
    /// From the neighbours of the slot, see [`infer_gaps`].
    pub inferred: Vec<(u64, u8, u32)>,
}

/// Names what can be named of the pointer slots of this image's usage table,
/// given the tokens found in the image.
pub fn name_live_slots(
    il2cpp: &Il2Cpp,
    metadata: &Metadata,
    tokens: &[(u64, u8, u32)],
) -> LiveSlots {
    let Some((start, slots)) = table_slots(il2cpp, tokens) else {
        return LiveSlots::default();
    };
    let class_types = class_types(il2cpp);
    // A slot of a dump points where the image was loaded; no relocation brought
    // it back.
    let type_at = |address: u64| {
        il2cpp
            .type_index_of(address)
            .or_else(|| il2cpp.type_index_of(address.checked_sub(il2cpp.dump_base?)?))
            .map(|i| i as u32)
    };
    let sources = Sources {
        type_at: &type_at,
        class_types: &class_types,
        field_refs: metadata.field_refs.len() as u32,
    };
    let exact = infer_exact(&slots, &sources);
    let inferred = infer_gaps(&slots, &exact);
    let at_rva = |found: Vec<(usize, u8, u32)>| {
        found
            .into_iter()
            .map(|(at, kind, index)| (start + 8 * at as u64, kind, index))
            .collect()
    };
    LiveSlots {
        exact: at_rva(exact),
        inferred: at_rva(inferred),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAP: u64 = 0x7f00_0000_0000;
    // The loader rebases the image pointers of a dump, so this one is small.
    const IMAGE_TYPE: u64 = 0x047f_9bb8;
    const CLASS: u64 = 0x7f00_0000_2000;

    fn token(kind: u8, index: u32) -> Slot {
        Slot::Token { kind, index }
    }

    #[test]
    fn a_live_slot_is_named_only_where_one_answer_is_possible() {
        let slots = [
            token(1, 5),
            Slot::Word(IMAGE_TYPE),
            Slot::Word(CLASS),
            // Three field references; the block starts here.
            token(4, 0),
            Slot::Word(HEAP),
            token(4, 2),
            // Literal 0 sits between the block and the first string token.
            Slot::Word(HEAP + 8),
            token(5, 1),
            Slot::Word(HEAP + 16),
            token(5, 3),
            // One slot for the literals 4 and 5: which one is unknown.
            Slot::Word(HEAP + 24),
            token(5, 6),
        ];
        let classes = HashMap::from([(CLASS, 9)]);
        let sources = Sources {
            type_at: &|address| (address == IMAGE_TYPE).then_some(7),
            class_types: &classes,
            field_refs: 3,
        };

        assert_eq!(
            infer_exact(&slots, &sources),
            vec![(1, 2, 7), (2, 1, 9), (4, 4, 1), (6, 5, 0), (8, 5, 2)]
        );
    }

    #[test]
    fn a_run_is_filled_only_where_its_neighbours_leave_one_answer() {
        let h = Slot::Word(HEAP);
        let m = |index| token(6, index);
        let filled = [m(10), m(11), h, h, m(14), m(15)];
        assert_eq!(infer_gaps(&filled, &[]), vec![(2, 6, 12), (3, 6, 13)]);
        assert_eq!(infer_gaps(&filled, &[(2, 6, 99)]), vec![(3, 6, 13)]);

        let refused: [&[Slot]; 6] = [
            // Two indices for one slot.
            &[m(10), m(11), h, m(14), m(15)],
            // MethodDef slots are never filled.
            &[token(3, 10), token(3, 11), h, token(3, 13), token(3, 14)],
            // Another slot holds the index.
            &[m(10), m(11), h, m(13), m(14), m(12)],
            // The tokens around the run do not increase.
            &[m(50), m(11), h, m(13), m(14)],
            // Another kind next to the run.
            &[token(1, 10), m(11), h, m(13), m(14)],
            // A word that is no pointer.
            &[m(10), m(11), Slot::Word(3), m(13), m(14)],
        ];
        for slots in refused {
            assert_eq!(infer_gaps(slots, &[]), vec![], "{slots:?}");
        }
        assert_eq!(infer_gaps(&filled, &[(2, 2, 7)]), vec![]);
    }

    #[test]
    fn the_table_ends_at_its_last_string_token() {
        let tokens = [
            (0x1000, 1, 0),
            (0x1010, 5, 0),
            (0x1020, 5, 1),
            (0x1028, 6, 3),
            // A token of its own far away is not part of the table.
            (0x90000, 5, 2),
        ];
        assert_eq!(table_range(&tokens), Some((0x1000, 0x1028)));
    }
}
