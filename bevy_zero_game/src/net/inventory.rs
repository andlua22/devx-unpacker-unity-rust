//! Complete, paged inventory snapshots for the replacement UDP transport.

use std::collections::BTreeMap;

use super::protocol::NetInventoryItemDto;

/// Serial-number comparison remains valid across a wrapping 32-bit revision counter.
pub(super) fn revision_is_newer(candidate: u32, current: u32) -> bool {
    candidate != current && candidate.wrapping_sub(current) < (1 << 31)
}

/// The pages of the newest batch of a list that is sent in pages; it is given only whole.
#[derive(Debug)]
pub(super) struct PageAssembler<T> {
    newest: Option<u32>,
    pages: Vec<Option<Vec<T>>>,
}

impl<T> Default for PageAssembler<T> {
    fn default() -> Self {
        Self { newest: None, pages: Vec::new() }
    }
}

impl<T> PageAssembler<T> {
    pub fn receive(&mut self, batch: u32, page: u8, pages: u8, rows: Vec<T>) -> Option<Vec<T>> {
        if self.newest != Some(batch) {
            if self.newest.is_some_and(|newest| !revision_is_newer(batch, newest)) {
                return None;
            }
            self.newest = Some(batch);
            self.pages = (0..pages).map(|_| None).collect();
        }
        *self.pages.get_mut(usize::from(page))? = Some(rows);
        if self.pages.iter().any(Option::is_none) {
            return None;
        }
        // Drained, so that a page that comes twice gives nothing more.
        Some(self.pages.drain(..).flatten().flatten().collect())
    }
}

#[derive(Debug, Default)]
pub(super) struct InventoryAssembler {
    committed_revision: Option<u32>,
    pending: Option<PendingInventory>,
}

#[derive(Debug)]
struct PendingInventory {
    revision: u32,
    pages: Vec<Option<Vec<NetInventoryItemDto>>>,
}

impl InventoryAssembler {
    pub fn committed_revision(&self) -> Option<u32> {
        self.committed_revision
    }
    /// Publishes only a complete snapshot, so missing/reordered UDP pages cannot erase items.
    pub fn receive(
        &mut self,
        revision: u32,
        page_index: u16,
        page_count: u16,
        items: Vec<NetInventoryItemDto>,
    ) -> Option<BTreeMap<i32, i32>> {
        if page_count == 0 || page_index >= page_count || page_count > 256 {
            return None;
        }
        if self
            .committed_revision
            .is_some_and(|current| !revision_is_newer(revision, current))
        {
            return None;
        }
        if let Some(pending) = &self.pending {
            if revision != pending.revision && !revision_is_newer(revision, pending.revision) {
                return None;
            }
            if revision == pending.revision && pending.pages.len() != usize::from(page_count) {
                return None;
            }
        }
        if self
            .pending
            .as_ref()
            .is_none_or(|pending| pending.revision != revision)
        {
            self.pending = Some(PendingInventory {
                revision,
                pages: vec![None; usize::from(page_count)],
            });
        }
        let pending = self.pending.as_mut()?;
        let page = &mut pending.pages[usize::from(page_index)];
        if page.as_ref().is_some_and(|previous| previous != &items) {
            // A revision denotes one immutable inventory; conflicting duplicates invalidate it.
            self.pending = None;
            return None;
        }
        *page = Some(items);
        if pending.pages.iter().any(Option::is_none) {
            return None;
        }
        let mut counts = BTreeMap::new();
        for item in pending.pages.iter().filter_map(Option::as_ref).flatten() {
            if item.item_id <= 0 || item.num < 0 || counts.insert(item.item_id, item.num).is_some()
            {
                self.pending = None;
                return None;
            }
        }
        counts.retain(|_, num| *num > 0);
        self.committed_revision = Some(revision);
        self.pending = None;
        Some(counts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::protocol::{PacketEnvelope, PacketKind, decode_packet, encode_packet};

    fn item(id: i32) -> NetInventoryItemDto {
        NetInventoryItemDto {
            item_id: id,
            num: id,
        }
    }
    fn full_page(first: i32) -> Vec<NetInventoryItemDto> {
        (first..first + 128).map(item).collect()
    }
    fn wire_receive(
        assembler: &mut InventoryAssembler,
        revision: u32,
        page_index: u16,
        page_count: u16,
        items: Vec<NetInventoryItemDto>,
    ) -> Option<BTreeMap<i32, i32>> {
        let wire = encode_packet(&PacketEnvelope {
            seq: 1,
            kind: PacketKind::InventorySnapshot {
                revision,
                page_index,
                page_count,
                items,
            },
        });
        assert!(wire.len() < 1100);
        let PacketKind::InventorySnapshot {
            revision,
            page_index,
            page_count,
            items,
        } = decode_packet(&wire).unwrap().kind
        else {
            panic!("inventory snapshot");
        };
        assembler.receive(revision, page_index, page_count, items)
    }

    #[test]
    fn a_paged_list_is_given_only_whole_and_never_from_an_older_batch() {
        let mut assembler = PageAssembler::default();
        assert_eq!(assembler.receive(5, 1, 2, vec![3]), None);
        assert_eq!(assembler.receive(4, 0, 1, vec![9]), None);
        assert_eq!(assembler.receive(5, 0, 2, vec![1, 2]), Some(vec![1, 2, 3]));
        assert_eq!(assembler.receive(5, 0, 2, vec![1, 2]), None);
        // A page of the next batch is lost; the one after it is complete.
        assert_eq!(assembler.receive(6, 0, 2, vec![7]), None);
        assert_eq!(assembler.receive(7, 0, 1, Vec::new()), Some(Vec::new()));
    }

    #[test]
    fn reordered_pages_publish_together_and_old_revisions_never_erase_items() {
        let mut assembler = InventoryAssembler::default();
        assert!(wire_receive(&mut assembler, 10, 1, 2, vec![item(57100)]).is_none());
        assert!(wire_receive(&mut assembler, 9, 0, 1, vec![item(50001)]).is_none());
        let counts = wire_receive(&mut assembler, 10, 0, 2, full_page(50003)).unwrap();
        assert_eq!(counts.len(), 129);
        assert_eq!(counts[&57100], 57100);
        assert!(wire_receive(&mut assembler, 10, 0, 1, vec![]).is_none());
        assert!(wire_receive(&mut assembler, 9, 0, 1, vec![]).is_none());
        assert_eq!(
            wire_receive(&mut assembler, 11, 0, 1, vec![]).unwrap(),
            BTreeMap::new()
        );
    }

    #[test]
    fn duplicate_ids_and_conflicting_pages_do_not_publish_partial_inventory() {
        let mut assembler = InventoryAssembler::default();
        assert!(wire_receive(&mut assembler, 1, 0, 2, full_page(50001)).is_none());
        assert!(wire_receive(&mut assembler, 1, 1, 2, vec![item(50001)]).is_none());
        assert!(wire_receive(&mut assembler, 2, 0, 2, full_page(50001)).is_none());
        assert!(wire_receive(&mut assembler, 2, 0, 2, full_page(50003)).is_none());
        assert!(wire_receive(&mut assembler, 2, 1, 2, vec![item(50006)]).is_none());
        assert!(wire_receive(&mut assembler, 3, 256, 257, vec![item(50006)]).is_none());
    }

    #[test]
    fn zero_counts_from_valid_wire_pages_commit_as_absent_items() {
        let mut assembler = InventoryAssembler::default();
        let counts = wire_receive(
            &mut assembler,
            1,
            0,
            1,
            vec![
                NetInventoryItemDto {
                    item_id: 50001,
                    num: 0,
                },
                item(50003),
            ],
        )
        .unwrap();
        assert!(!counts.contains_key(&50001));
        assert_eq!(counts[&50003], 50003);
    }

    #[test]
    fn revision_order_crosses_u32_wrap() {
        let mut assembler = InventoryAssembler::default();
        assert!(wire_receive(&mut assembler, u32::MAX, 0, 1, vec![item(50001)]).is_some());
        assert!(wire_receive(&mut assembler, 0, 0, 1, vec![item(50003)]).is_some());
        assert!(wire_receive(&mut assembler, u32::MAX, 0, 1, vec![]).is_none());
    }
}
