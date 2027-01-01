//! Monsters and world bosses: damage, death, respawn and AI.

use bevy::prelude::*;

use crate::monster_controller::MonsterSpec;
use crate::net::transport::ServerWorld;
use crate::sim::ids::MonsterRef;
use crate::sim::{DamageKind, DamageSource};
use crate::world_physics::{EnemyKind, MONSTER_STEP_UP, ReplicatedStructure, TerrainColliderGrid, hand_origin};

/// Radius (m) and turn rate (rad/s) of the circle an idle monster walks round its home.
pub(crate) fn patrol_circle(kind: EnemyKind, spec: &MonsterSpec) -> (f32, f32) {
    match kind {
        EnemyKind::BossHelicopter => (76.0, 0.24),
        EnemyKind::BossTank => (18.0, 0.22),
        _ => (spec.free_move_range.min(6.0), 0.45),
    }
}

/// [designed] A monster's eyes, as a share of its height.
const EYE_SHARE: f32 = 0.8;
/// [designed] The farthest a monster goes between two looks for what is in its way, less than
/// its radius.
const MAX_MONSTER_STEP: f32 = 0.2;

/// [designed] Whether the monster's eyes at `eye` see `at`: neither terrain, a map building nor
/// a placed part is between them. It notices and attacks only what it sees.
fn sees(terrain: &TerrainColliderGrid, structures: &[ReplicatedStructure], eye: Vec3, at: Vec3) -> bool {
    let reach = eye.distance(at);
    terrain.raycast(eye, at - eye, reach - 0.1).is_none() && !structures.iter().any(|part| part.screens(eye, at, reach))
}

/// Where a walking monster at `from` gets on its way to `to` (x, z). Map buildings and rocks
/// push it aside, and [designed] along a placed part in its way it goes on in x or z alone,
/// or stands. It walks up steps onto a foundation.
fn walk(
    terrain: &TerrainColliderGrid,
    structures: &[ReplicatedStructure],
    from: Vec3,
    to: Vec2,
    kind: EnemyKind,
) -> Vec3 {
    let (radius, height) = (kind.collider_radius(), kind.collider_height());
    let parts = (from.xz().distance(to) / MAX_MONSTER_STEP).ceil().max(1.0);
    let step = (to - from.xz()) / parts;
    let mut at = from;
    for _ in 0..parts as u32 {
        let mut next = at.xz() + step;
        terrain.resolve_static_circle_xz(&mut next.x, &mut next.y, radius, at.y + 0.35, at.y + height);
        let ways = [next, Vec2::new(next.x, at.z), Vec2::new(at.x, next.y)];
        let Some(open) = ways.into_iter().find(|way| {
            let to = Vec3::new(way.x, at.y, way.y);
            !structures.iter().any(|part| part.bars_monster(at, to, radius, height))
        }) else {
            break;
        };
        let reach = at.y + MONSTER_STEP_UP;
        let floor = structures
            .iter()
            .filter_map(|part| part.top_walkable_y(open.x, open.y))
            .filter(|&top| top <= reach)
            .fold(terrain.ground_y(open.x, open.y), f32::max);
        at = Vec3::new(open.x, floor, open.y);
    }
    at
}

impl ServerWorld {
    pub(crate) fn damage_enemy(
        &mut self,
        _source: DamageSource,
        enemy_id: u16,
        dmg: u16,
    ) -> Option<(EnemyKind, Vec3)> {
        let enemy = self
            .enemies
            .iter_mut()
            .find(|e| e.id == enemy_id && e.hp > 0)?;
        enemy.hp = enemy.hp.saturating_sub(u32::from(dmg));
        if enemy.kind.is_world_boss() {
            let max_hp = enemy.max_hp.max(1);
            enemy.smoke = enemy.hp <= (max_hp * 2) / 5;
            enemy.burning = enemy.hp <= max_hp / 10;
        }
        if enemy.hp == 0 {
            enemy.is_moving = false;
            enemy.is_attacking = false;
            enemy.rocket_salvo = false;
            enemy.machine_gun_salvo = false;
            enemy.attack_flash = 0.0;
            enemy.bazooka_flash = 0.0;
            enemy.crashed = enemy.kind.damaged_glb_stem().is_some();
            enemy.respawn_secs = if enemy.kind.is_world_boss() {
                90.0
            } else {
                35.0
            };
            Some((enemy.kind, enemy.pos))
        } else {
            None
        }
    }

    pub(crate) fn step_enemies(&mut self, dt: f32, t: f32) {
        // With each player, the point of his body that a monster looks for.
        let human_targets: Vec<(u16, Vec3, Vec3)> = self
            .players
            .values()
            // Monsters leave the downed alone.
            .filter(|p| !p.is_bot && p.hp > 0 && p.downed.is_none())
            .map(|p| (p.player_id, p.pos, hand_origin(p.pos, p.prone, p.crouch)))
            .collect();
        let mut player_damage: Vec<(u16, u16, MonsterRef)> = Vec::new();

        let (min_b, max_b) = self.terrain.playable_bounds_xz(240.0);
        let sea_y = self.terrain.sea_level_y;
        let combat_catalog = self.vehicle_combat.clone();
        for enemy in &mut self.enemies {
            if enemy.hp == 0 {
                if enemy.crashed && enemy.kind.is_airborne() {
                    let floor_y = self
                        .terrain
                        .ground_y(enemy.pos.x, enemy.pos.z)
                        .max(sea_y);
                    enemy.pos.y = (enemy.pos.y - 12.0 * dt).max(floor_y);
                }
                if enemy.respawn_secs > 0.0 {
                    enemy.respawn_secs = (enemy.respawn_secs - dt).max(0.0);
                    // [designed] It does not come back into a part of a base that was built
                    // over its home, and waits.
                    let (radius, height) = (enemy.kind.collider_radius(), enemy.kind.collider_height());
                    let home = enemy.home_pos;
                    if enemy.respawn_secs <= 0.0
                        && !enemy.kind.is_airborne()
                        && self.structures.iter().any(|part| part.in_monsters_way(home, radius, height))
                    {
                        enemy.respawn_secs = 1.0;
                    }
                    if enemy.respawn_secs <= 0.0 {
                        enemy.hp = enemy.max_hp;
                        enemy.pos = enemy.home_pos;
                        enemy.smoke = false;
                        enemy.burning = false;
                        enemy.crashed = false;
                        enemy.rocket_salvo = false;
                        enemy.machine_gun_salvo = false;
                        enemy.attack_cooldown = 0.0;
                        enemy.bazooka_cooldown = 0.0;
                        enemy.attack_flash = 0.0;
                        enemy.bazooka_flash = 0.0;
                        self.world_rev = self.world_rev.wrapping_add(1);
                    }
                }
                continue;
            }
            enemy.attack_cooldown = (enemy.attack_cooldown - dt).max(0.0);
            enemy.bazooka_cooldown = (enemy.bazooka_cooldown - dt).max(0.0);
            enemy.attack_flash = (enemy.attack_flash - dt).max(0.0);
            enemy.bazooka_flash = (enemy.bazooka_flash - dt).max(0.0);
            enemy.machine_gun_salvo =
                enemy.attack_flash > 0.0 && enemy.kind.is_world_boss();
            enemy.rocket_salvo = enemy.bazooka_flash > 0.0;
            let swinging = enemy.kind.attack_clip_secs().is_some() && enemy.attack_flash > 0.0;
            enemy.is_attacking = swinging || enemy.machine_gun_salvo || enemy.rocket_salvo;

            let max_hp = enemy.max_hp.max(1);
            if enemy.kind.is_world_boss() {
                enemy.smoke = enemy.hp <= (max_hp * 2) / 5;
                enemy.burning = enemy.hp <= max_hp / 10;
            }

            // Unity `SystemTankController::Update` step-on-tank hazard check (width=4m, length=7m).
            if enemy.kind == EnemyKind::BossTank {
                let eye = enemy.pos + Vec3::Y * (enemy.kind.collider_height() * EYE_SHARE);
                for &(pid, ppos, aim) in &human_targets {
                    let dx = (ppos.x - enemy.pos.x).abs();
                    let dz = (ppos.z - enemy.pos.z).abs();
                    let dy = ppos.y - enemy.pos.y;
                    if dx < 2.2 && dz < 3.6 && (-0.5..=3.2).contains(&dy) && self.tick.is_multiple_of(12)
                        && sees(&self.terrain, &self.structures, eye, aim)
                    {
                        player_damage.push((pid, 8, enemy.cfg));
                    }
                }
            }

            // [designed] A monster stands where it is until its swing is over.
            if swinging {
                enemy.is_moving = false;
                continue;
            }

            let Some(spec) = self.monster_specs.spec(enemy.cfg) else {
                continue;
            };
            let boss_spec = combat_catalog.boss(enemy.cfg);
            let aggro_r = spec.defence_range;
            let eye = enemy.pos + Vec3::Y * (enemy.kind.collider_height() * EYE_SHARE);
            let mut near: Vec<_> = human_targets
                .iter()
                .filter_map(|&(pid, ppos, aim)| {
                    let d = ppos.distance(enemy.pos);
                    (d <= aggro_r).then_some((pid, ppos, d, aim))
                })
                .collect();
            near.sort_by(|a, b| a.2.total_cmp(&b.2));
            // Looking costs more than measuring: the nearest that is seen is taken.
            let nearest = near
                .into_iter()
                .find(|&(.., aim)| sees(&self.terrain, &self.structures, eye, aim))
                .map(|(pid, ppos, d, _)| (pid, ppos, d));

            let home_dist = enemy.pos.distance(enemy.home_pos);
            let ai_state = spec.evaluate_state(
                enemy.hp,
                enemy.max_hp,
                nearest.map(|n| n.2),
                home_dist,
                true,
            );
            use crate::monster_controller::MonsterAiState;

            if matches!(ai_state, MonsterAiState::Chase | MonsterAiState::Attack)
                && let Some((pid, ppos, dist)) = nearest
            {
                let to_p = Vec2::new(ppos.x - enemy.pos.x, ppos.z - enemy.pos.z);
                if to_p.length_squared() > 1e-4 {
                    enemy.yaw = to_p.x.atan2(to_p.y);
                }
                let atk_r = boss_spec.map_or(spec.attack_range, |boss| {
                    boss.attack_range().max(spec.attack_range)
                });
                if enemy.kind == EnemyKind::BossHelicopter {
                    let stand_r = 26.0;
                    let orbit_ang = t * 0.55;
                    let target_x = ppos.x + orbit_ang.cos() * stand_r;
                    let target_z = ppos.z + orbit_ang.sin() * stand_r;
                    let to_t = Vec2::new(target_x - enemy.pos.x, target_z - enemy.pos.z);
                    let dir = to_t.normalize_or_zero();
                    let spd = spec.run_speed;
                    enemy.pos.x = (enemy.pos.x + dir.x * spd * dt)
                        .clamp(min_b.x, max_b.x);
                    enemy.pos.z = (enemy.pos.z + dir.y * spd * dt)
                        .clamp(min_b.y, max_b.y);
                    enemy.pos.y = self
                        .terrain
                        .ground_y(enemy.pos.x, enemy.pos.z)
                        .max(sea_y)
                        + 24.0;
                    enemy.is_moving = true;
                } else if dist > atk_r * 0.82 && spec.can_move {
                    let dir = to_p.normalize_or_zero();
                    let spd = spec.run_speed;
                    let to = (enemy.pos.xz() + dir * spd * dt).clamp(min_b, max_b);
                    let stood = enemy.pos;
                    enemy.pos = walk(&self.terrain, &self.structures, stood, to, enemy.kind);
                    enemy.is_moving = enemy.pos != stood;
                } else {
                    enemy.is_moving = false;
                }
                if dist <= atk_r {
                    if let Some(boss) = boss_spec {
                        // `SystemTankController`/`SystemHelicopterMgr` keep the MG
                        // and bazooka mounts on separate native cooldowns. Firing
                        // them from one timer made the MG stop for the whole rocket
                        // reload (and vice versa); drive both independently.
                        if enemy.attack_cooldown <= 0.0 && boss.machine_gun.is_some() {
                            enemy.attack_cooldown = boss.machine_gun_cooldown().max(0.03);
                            enemy.attack_flash = 0.30;
                            enemy.machine_gun_salvo = true;
                            enemy.is_attacking = true;
                            player_damage.push((pid, boss.machine_gun_damage().max(1), enemy.cfg));
                        }
                        if enemy.bazooka_cooldown <= 0.0 && boss.bazooka.is_some() {
                            enemy.bazooka_cooldown = boss.bazooka_cooldown().max(0.05);
                            enemy.bazooka_flash = 0.30;
                            enemy.rocket_salvo = true;
                            enemy.is_attacking = true;
                            player_damage.push((pid, boss.bazooka_damage().max(1), enemy.cfg));
                        }
                    } else if enemy.attack_cooldown <= 0.0 {
                        enemy.is_attacking = true;
                        enemy.attack_flash = enemy.kind.attack_clip_secs().unwrap_or(0.30);
                        enemy.attack_cooldown = spec.attack_cooldown_secs;
                        player_damage.push((pid, spec.damage, enemy.cfg));
                    }
                }
            } else if matches!(ai_state, MonsterAiState::Escape | MonsterAiState::ReturnHome)
                && spec.can_move
            {
                let target_pt = if ai_state == MonsterAiState::Escape
                    && let Some((_, ppos, _)) = nearest
                {
                    let away = (enemy.pos - ppos).normalize_or_zero();
                    enemy.pos + away * 12.0
                } else {
                    enemy.home_pos
                };
                let to_h = Vec2::new(target_pt.x - enemy.pos.x, target_pt.z - enemy.pos.z);
                let dist_h = to_h.length();
                if dist_h > 0.4 {
                    let dir = to_h / dist_h;
                    let spd = if ai_state == MonsterAiState::Escape {
                        spec.run_speed
                    } else {
                        spec.walk_speed.max(spec.run_speed * 0.65)
                    };
                    let to = (enemy.pos.xz() + dir * spd * dt).clamp(min_b, max_b);
                    let stood = enemy.pos;
                    enemy.pos = if enemy.kind.is_airborne() {
                        Vec3::new(to.x, self.terrain.ground_y(to.x, to.y).max(sea_y) + 24.0, to.y)
                    } else {
                        walk(&self.terrain, &self.structures, stood, to, enemy.kind)
                    };
                    enemy.yaw = dir.x.atan2(dir.y);
                    enemy.is_moving = enemy.pos != stood;
                }
            } else {
                let (orbit_r, rate) = patrol_circle(enemy.kind, spec);
                let phase = t * rate + f32::from(enemy.id) * 1.3;
                let target_x = enemy.home_pos.x + phase.cos() * orbit_r;
                let target_z = enemy.home_pos.z + phase.sin() * orbit_r;
                let to_t = Vec2::new(target_x - enemy.pos.x, target_z - enemy.pos.z);
                let dist_t = to_t.length();
                if dist_t > 0.25 && spec.can_move {
                    let dir = to_t / dist_t;
                    let spd = spec.patrol_speed;
                    let to = (enemy.pos.xz() + dir * spd * dt).clamp(min_b, max_b);
                    let stood = enemy.pos;
                    enemy.pos = if enemy.kind.is_airborne() {
                        Vec3::new(to.x, self.terrain.ground_y(to.x, to.y).max(sea_y) + 24.0, to.y)
                    } else {
                        walk(&self.terrain, &self.structures, stood, to, enemy.kind)
                    };
                    enemy.yaw = dir.x.atan2(dir.y);
                    enemy.is_moving = enemy.pos != stood;
                } else {
                    enemy.is_moving = false;
                }
            }
        }

        for (pid, dmg, monster) in player_damage {
            let source = DamageSource { monster: Some(monster), ..DamageSource::new(DamageKind::Monster, 0) };
            self.damage_player(source, pid, dmg);
        }
    }
}
