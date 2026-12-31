//! The buildings of a map in pages. A piece keeps its page while it stands, so a change
//! resends one page and not the whole base. A client replaces what it knows page by page.

use std::collections::{BTreeMap, HashMap, HashSet};

use bevy::math::Vec3;

use super::inventory::revision_is_newer;
use super::protocol::{MAX_SYNC_STRUCTURES, MAX_VIEWER_STRUCTURES, NetStructureDto, PacketKind};
use crate::sim::ids::{hp_from_u32, part_from_id, part_id, rot_steps, yaw_deg};
use crate::world_physics::ReplicatedStructure;

/// [designed] Every page is sent again within this many ticks, a few at a time.
const REFRESH_TICKS: u32 = 60;
/// How often the server sends without a change.
const SYNC_TICKS: u32 = 3;
/// [designed] How often an emptied page is sent before it is forgotten.
const EMPTY_SENDS: u8 = 5;

pub(super) type Pages = BTreeMap<u16, Vec<NetStructureDto>>;

#[derive(Debug, Default)]
pub(super) struct StructureSender {
    /// The page each standing piece is on.
    page_of: HashMap<u32, u16>,
    /// Each viewer's pages as last sent, with the sends left to a page that has emptied.
    sent: HashMap<u16, BTreeMap<u16, (Vec<NetStructureDto>, u8)>>,
}

impl StructureSender {
    pub fn forget(&mut self, viewer: u16) {
        self.sent.remove(&viewer);
    }

    /// The pages of all the standing pieces.
    pub fn pages(&mut self, structures: &[ReplicatedStructure]) -> Pages {
        let mut pages = Pages::new();
        let mut fresh = Vec::new();
        for s in structures {
            let row = NetStructureDto {
                id: s.id,
                owner_id: s.owner_id,
                part_id: part_id(s.kind, s.tier),
                yaw_deg: yaw_deg(s.rot_steps),
                // Nothing has a lock yet, so anyone may use anything.
                flags: NetStructureDto::FLAG_MAY_USE
                    | if s.is_open { NetStructureDto::FLAG_OPEN } else { 0 },
                pos: s.pos.to_array(),
                hp: u32::from(s.hp),
                max_hp: u32::from(s.max_hp),
                store: 0,
            };
            match self.page_of.get(&s.id) {
                Some(&page) => pages.entry(page).or_default().push(row),
                None => fresh.push(row),
            }
        }
        // The new pieces fill the gaps that the gone ones left.
        let mut page = 0_u16;
        for row in fresh {
            while pages.get(&page).is_some_and(|rows| rows.len() >= MAX_SYNC_STRUCTURES) {
                page = page.saturating_add(1);
            }
            pages.entry(page).or_default().push(row);
        }
        self.page_of.clear();
        for (&page, rows) in &mut pages {
            // The server's list changes its order when a piece goes.
            rows.sort_unstable_by_key(|row| row.id);
            self.page_of.extend(rows.iter().map(|row| (row.id, page)));
        }
        pages
    }

    /// What `viewer` has to be sent now: the pages that changed, those whose turn it is on
    /// this `tick`, and, of more than [`MAX_VIEWER_STRUCTURES`] pieces, only the nearest.
    /// With `raid` the viewer may demolish what others built.
    pub fn packets(&mut self, viewer: u16, viewer_pos: Vec3, pages: &Pages, tick: u32, raid: bool) -> Vec<PacketKind> {
        let near = nearest(pages, viewer_pos, MAX_VIEWER_STRUCTURES);
        let due = |page: u16| {
            tick.is_multiple_of(SYNC_TICKS)
                && u32::from(page) % (REFRESH_TICKS / SYNC_TICKS) == (tick / SYNC_TICKS) % (REFRESH_TICKS / SYNC_TICKS)
        };
        let sent = self.sent.entry(viewer).or_default();
        let mut out = Vec::new();
        for (&page, rows) in pages {
            let rows: Vec<NetStructureDto> = rows
                .iter()
                .filter(|row| near.as_ref().is_none_or(|near| near.contains(&row.id)))
                .map(|&row| {
                    let kept = !raid && row.owner_id != viewer;
                    NetStructureDto { flags: row.flags | if kept { NetStructureDto::FLAG_NO_DEMOLISH } else { 0 }, ..row }
                })
                .collect();
            if rows.is_empty() || !due(page) && sent.get(&page).is_some_and(|(old, _)| *old == rows) {
                continue;
            }
            out.push(PacketKind::StructureSync { page, structures: rows.clone() });
            sent.insert(page, (rows, EMPTY_SENDS));
        }
        sent.retain(|&page, (old, left)| {
            let stands = pages.get(&page).is_some_and(|rows| {
                near.as_ref().is_none_or(|near| rows.iter().any(|row| near.contains(&row.id)))
            });
            if stands {
                return true;
            }
            if !old.is_empty() || due(page) {
                out.push(PacketKind::StructureSync { page, structures: Vec::new() });
                old.clear();
                *left -= 1;
            }
            *left > 0
        });
        out
    }
}

/// The ids of the `cap` pieces nearest to `from`, or `None` when there are no more than that.
fn nearest(pages: &Pages, from: Vec3, cap: usize) -> Option<HashSet<u32>> {
    if pages.values().map(Vec::len).sum::<usize>() <= cap {
        return None;
    }
    let mut by_distance: Vec<(f32, u32)> = pages
        .values()
        .flatten()
        .map(|row| (Vec3::from_array(row.pos).distance_squared(from), row.id))
        .collect();
    by_distance.select_nth_unstable_by(cap, |a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    Some(by_distance[..cap].iter().map(|&(_, id)| id).collect())
}

/// What a client knows of each page: the sequence of its last packet and the pieces on it.
#[derive(Debug, Default)]
pub(super) struct StructurePages(HashMap<u16, (u32, Vec<u32>)>, HashSet<u32>);

impl StructurePages {
    pub fn may_demolish(&self, id: u32) -> bool {
        !self.1.contains(&id)
    }

    /// Puts the pieces of one page into `structures` in place of those it had. Returns true if
    /// a piece came, went, moved or changed its shape.
    pub fn receive(
        &mut self,
        seq: u32,
        page: u16,
        rows: Vec<NetStructureDto>,
        structures: &mut HashMap<u32, ReplicatedStructure>,
    ) -> bool {
        if self.0.get(&page).is_some_and(|&(last, _)| !revision_is_newer(seq, last)) {
            return false;
        }
        let mut old: HashMap<u32, ReplicatedStructure> = self
            .0
            .get(&page)
            .into_iter()
            .flat_map(|(_, ids)| ids)
            .filter_map(|id| structures.remove(id).map(|piece| (*id, piece)))
            .collect();
        let mut changed = false;
        let mut ids = Vec::with_capacity(rows.len());
        for dto in rows {
            let Some((kind, tier)) = part_from_id(dto.part_id) else {
                continue;
            };
            let piece = ReplicatedStructure {
                id: dto.id,
                owner_id: dto.owner_id,
                kind,
                tier,
                pos: Vec3::from_array(dto.pos),
                rot_steps: rot_steps(dto.yaw_deg),
                hp: hp_from_u32(dto.hp),
                max_hp: hp_from_u32(dto.max_hp),
                is_open: dto.is_open(),
            };
            changed |= old.remove(&dto.id).is_none_or(|was| {
                (was.kind, was.tier, was.pos, was.rot_steps) != (piece.kind, piece.tier, piece.pos, piece.rot_steps)
            });
            ids.push(dto.id);
            if dto.flags & NetStructureDto::FLAG_NO_DEMOLISH != 0 {
                self.1.insert(dto.id);
            } else {
                self.1.remove(&dto.id);
            }
            structures.insert(dto.id, piece);
        }
        changed |= !old.is_empty();
        self.0.insert(page, (seq, ids));
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::protocol::{PacketEnvelope, decode_packet, encode_packet};
    use crate::world_physics::BuildPieceKind;

    fn row_of_walls(count: u32) -> Vec<ReplicatedStructure> {
        (1..=count)
            .map(|id| ReplicatedStructure {
                id,
                owner_id: 1,
                kind: BuildPieceKind::Wall,
                tier: 1,
                pos: Vec3::X * id as f32,
                rot_steps: 0,
                hp: 100,
                max_hp: 100,
                is_open: false,
            })
            .collect()
    }

    /// Sends one tick through the wire and returns the pages that went, with their row counts.
    fn sync(
        server: &mut StructureSender,
        client: &mut (StructurePages, HashMap<u32, ReplicatedStructure>, u32),
        base: &[ReplicatedStructure],
        from: Vec3,
        tick: u32,
    ) -> Vec<(u16, usize)> {
        let pages = server.pages(base);
        let mut went = Vec::new();
        for kind in server.packets(7, from, &pages, tick, false) {
            client.2 += 1;
            let wire = encode_packet(&PacketEnvelope { seq: client.2, kind });
            assert!(wire.len() < 1100);
            let PacketKind::StructureSync { page, structures } = decode_packet(&wire).unwrap().kind else {
                panic!("a structure page");
            };
            went.push((page, structures.len()));
            client.0.receive(client.2, page, structures, &mut client.1);
        }
        went
    }

    #[test]
    fn a_big_base_arrives_whole_and_a_change_resends_one_page() {
        let (mut server, mut client) = (StructureSender::default(), Default::default());
        let mut base = row_of_walls(500);
        // 500 pieces are 17 full pages and 7 more.
        let first = sync(&mut server, &mut client, &base, Vec3::ZERO, 1);
        assert_eq!((first.len(), first.iter().map(|page| page.1).sum::<usize>()), (18, 500));
        assert_eq!(client.1.len(), 500);
        assert_eq!(sync(&mut server, &mut client, &base, Vec3::ZERO, 1), []);

        base[400].hp = 40;
        assert_eq!(sync(&mut server, &mut client, &base, Vec3::ZERO, 1), [(13, 29)]);
        assert_eq!(client.1[&401].hp, 40);

        // The last piece of the list takes the place of the removed one in the server's list,
        // which moves no piece to another page.
        base.swap_remove(10);
        assert_eq!(sync(&mut server, &mut client, &base, Vec3::ZERO, 1), [(0, 28)]);
        assert!(client.1.len() == 499 && !client.1.contains_key(&11));
        // A new piece takes the free place.
        base.push(ReplicatedStructure { id: 900, ..base[0].clone() });
        assert_eq!(sync(&mut server, &mut client, &base, Vec3::ZERO, 1), [(0, 29)]);
        assert!(client.1.contains_key(&900));
    }

    #[test]
    fn a_page_that_was_lost_comes_again_within_two_seconds() {
        let (mut server, mut client) = (StructureSender::default(), Default::default());
        let base = row_of_walls(100);
        let pages = server.pages(&base);
        // All of the first send is lost.
        assert_eq!(server.packets(7, Vec3::ZERO, &pages, 1, false).len(), 4);
        let again: usize = (2..=61).map(|tick| sync(&mut server, &mut client, &base, Vec3::ZERO, tick).len()).sum();
        assert_eq!((again, client.1.len()), (4, 100));
        // An emptied page is sent a few times and then forgotten.
        let went: Vec<_> = (62..=600).flat_map(|tick| sync(&mut server, &mut client, &[], Vec3::ZERO, tick)).collect();
        assert_eq!(went.len(), 4 * usize::from(EMPTY_SENDS));
        assert!(went.iter().all(|&(_, rows)| rows == 0) && client.1.is_empty());
    }

    #[test]
    fn another_players_piece_is_kept_from_the_viewer_without_raiding() {
        let (mut server, mut client) = (StructureSender::default(), StructurePages::default());
        let pages = server.pages(&row_of_walls(1));
        let mut structures = HashMap::new();
        // Its owner is player 1.
        for (seq, viewer, raid, may) in [(1, 7, false, false), (2, 7, true, true), (3, 7, false, false), (4, 1, false, true)] {
            server.forget(viewer);
            for kind in server.packets(viewer, Vec3::ZERO, &pages, 1, raid) {
                let PacketKind::StructureSync { page, structures: rows } = kind else {
                    panic!("a structure page");
                };
                client.receive(seq, page, rows, &mut structures);
            }
            assert_eq!(client.may_demolish(1), may, "viewer {viewer}, raid {raid}");
        }
    }

    #[test]
    fn past_the_cap_a_viewer_is_told_of_the_nearest_pieces() {
        let (mut server, mut client) = (StructureSender::default(), Default::default());
        let count = MAX_VIEWER_STRUCTURES as u32 + 100;
        let base = row_of_walls(count);
        sync(&mut server, &mut client, &base, Vec3::ZERO, 1);
        assert_eq!(client.1.len(), MAX_VIEWER_STRUCTURES);
        assert!(client.1.contains_key(&1) && !client.1.contains_key(&count));
        sync(&mut server, &mut client, &base, Vec3::X * count as f32, 1);
        assert_eq!(client.1.len(), MAX_VIEWER_STRUCTURES);
        assert!(!client.1.contains_key(&1) && client.1.contains_key(&count));
    }
}
