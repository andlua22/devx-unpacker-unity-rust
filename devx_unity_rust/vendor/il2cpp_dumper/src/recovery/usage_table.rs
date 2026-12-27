//! Names for the metadata-usage slots that a memory dump no longer holds as
//! tokens.
//!
//! The usage table is one run of pointer-sized slots. A slot that the runtime
//! has not reached still holds its token; one that it has holds a pointer. Only
//! sources that leave one possible answer name a pointer slot here.

use crate::il2cpp::base::Il2Cpp;
use crate::il2cpp::enums::Il2CppTypeEnum;
use crate::il2cpp::metadata::Metadata;
use std::collections::{BTreeMap, HashMap};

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

/// `(position, kind, index)` of every pointer slot with one possible answer, in
/// position order.
pub fn infer_exact(slots: &[Slot], sources: &Sources) -> Vec<(usize, u8, u32)> {
    let pointer = |at: usize| match slots.get(at) {
        Some(&Slot::Word(value)) if value >= LOWEST_POINTER => Some(value),
        _ => None,
    };
    let mut found = BTreeMap::new();

    // A pointer to a `types[]` entry, or to a class that a generic class holds.
    for (at, slot) in slots.iter().enumerate() {
        let &Slot::Word(value) = slot else { continue };
        if let Some(index) = (sources.type_at)(value).filter(|_| value != 0) {
            found.insert(at, (IL2CPP_TYPE, index));
        } else if let Some(&index) = pointer(at).and_then(|v| sources.class_types.get(&v)) {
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
            if pointer(block + index as usize).is_some() {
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
        if fits && (from..to).all(|at| pointer(at).is_some() && !found.contains_key(&at)) {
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

/// `(rva, kind, index)` of the pointer slots of this image's usage table that
/// can be named, given the tokens found in it. Nothing on a 32-bit image: a
/// pointer there cannot be told from a number.
pub fn name_live_slots(
    il2cpp: &Il2Cpp,
    metadata: &Metadata,
    tokens: &[(u64, u8, u32)],
) -> Vec<(u64, u8, u32)> {
    if il2cpp.is_32bit {
        return Vec::new();
    }
    let Some((start, end)) = table_range(tokens) else {
        return Vec::new();
    };
    let held: HashMap<u64, (u8, u32)> = tokens.iter().map(|t| (t.0, (t.1, t.2))).collect();
    let slots: Vec<Slot> = (start..end)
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

    // The lowest type index of each class, so that the choice does not change
    // from run to run.
    let mut class_types: HashMap<u64, u32> = HashMap::new();
    for (index, t) in il2cpp.types.iter().enumerate() {
        if Il2CppTypeEnum::from_u8(t.type_enum) != Some(Il2CppTypeEnum::GenericInst)
            || t.byref != 0
        {
            continue;
        }
        if let Ok(class) = il2cpp.peek_generic_class(t.generic_class()) {
            if class.cached_class >= LOWEST_POINTER {
                class_types.entry(class.cached_class).or_insert(index as u32);
            }
        }
    }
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
    infer_exact(&slots, &sources)
        .into_iter()
        .map(|(at, kind, index)| (start + 8 * at as u64, kind, index))
        .collect()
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
