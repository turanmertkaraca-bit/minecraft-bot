//! Perception: turning a real world into the agent's beliefs.
//!
//! # Why this is a separate crate
//!
//! [`WorldView`] is the *only* trait in the project that can see the true world.
//! It is implemented by the simulator and by the live client adapter, and it is
//! consumed only here. `mc-brain` never names it, so no refactor can accidentally
//! hand the planner omniscience.
//!
//! # What "seeing" means
//!
//! [`Perceiver::update`] casts a fan of rays from the player's eyes across the
//! field of view. For each ray it learns **every empty cell traversed** and the
//! **first solid block hit**. Nothing outside the cone is learned, nothing behind
//! a surface is learned, and nothing in an unloaded chunk is learned.

pub mod los;
pub mod reveal;

use mc_belief::{BlockPos, EntityKind, Perception, SeenEntity, SelfState};
use mc_types::{BlockId, Vec3};

pub use los::{cast_ray, occlusion_blocks, trace_ray, RayHit, RayTrace};
pub use reveal::{light_reveal, observable_after_dig};

/// The one capability that sees the true world.
///
/// Implementations are queried dozens of times per tick, so they must be cheap.
pub trait WorldView {
    /// The true block at a position, or `None` if that chunk is not loaded.
    fn block(&self, pos: &BlockPos) -> Option<BlockId>;

    /// Entities within `radius` of `center`.
    fn entities_near(&self, center: Vec3, radius: f64) -> Vec<(u32, EntityKind, Vec3)>;

    fn is_solid(&self, pos: &BlockPos) -> bool {
        self.block(pos).map(|b| !los::is_air_like(&b)).unwrap_or(false)
    }
}

/// How much of the world is perceived in one update.
#[derive(Debug, Clone, Copy)]
pub struct ViewCone {
    /// Vanilla's FOV setting is *vertical* FOV (default 70); on a 16:9 screen
    /// that corresponds to roughly 102 degrees horizontally. Using the vertical
    /// number for the horizontal cone makes the agent effectively half-blind at
    /// the edges of the screen, which showed up as "cannot see a tree 45 degrees
    /// to the side".
    pub fov_deg: f64,
    /// Maximum sight distance in blocks.
    pub range: f64,
    /// Vertical extent of the ray fan.
    pub pitch_span_deg: f64,
    /// Rays across the horizontal, per row.
    pub rays_x: usize,
    /// Rows vertically.
    pub rays_y: usize,
}

impl Default for ViewCone {
    fn default() -> Self {
        ViewCone {
            fov_deg: 102.0,
            range: 24.0,
            pitch_span_deg: 70.0,
            rays_x: 15,
            rays_y: 7,
        }
    }
}

impl ViewCone {
    pub fn ray_count(&self) -> usize {
        self.rays_x * self.rays_y
    }
}

/// Percepts collected from one perception step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Percepts {
    pub cells_learned: usize,
    pub entities_seen: usize,
    pub rays_cast: usize,
}

/// Owns the belief and updates it from the world.
#[derive(Debug, Clone, Default)]
pub struct Perceiver {
    pub belief_perception: Perception,
    pub cone: ViewCone,
    pending_entities: Vec<SeenEntity>,
}

impl Perceiver {
    pub fn new(cone: ViewCone) -> Self {
        Perceiver { belief_perception: Perception::new(), cone, pending_entities: Vec::new() }
    }

    /// Update beliefs from the world.
    pub fn update(&mut self, world: &dyn WorldView, me: &SelfState, tick: u64) -> Percepts {
        let eye = me.eye_pos();
        let mut percepts = Percepts::default();
        self.pending_entities.clear();

        let yaw_rad = (me.yaw as f64).to_radians();
        let pitch_rad = (me.pitch as f64).to_radians();

        for iy in 0..self.cone.rays_y {
            let pitch_t = if self.cone.rays_y <= 1 {
                0.5
            } else {
                iy as f64 / (self.cone.rays_y - 1) as f64
            };
            let pitch_off = (pitch_t - 0.5) * self.cone.pitch_span_deg.to_radians();

            for ix in 0..self.cone.rays_x {
                let yaw_t = if self.cone.rays_x <= 1 {
                    0.5
                } else {
                    ix as f64 / (self.cone.rays_x - 1) as f64
                };
                let yaw_off = (yaw_t - 0.5) * self.cone.fov_deg.to_radians();

                // Clamp so no fan row points past vertical, which would flip the
                // ray and make the agent "see" the sky behind it.
                let p = (pitch_rad + pitch_off).clamp(
                    -std::f64::consts::FRAC_PI_2,
                    std::f64::consts::FRAC_PI_2,
                );
                let y = yaw_rad + yaw_off;
                let dir = Vec3::new(-y.sin() * p.cos(), -p.sin(), y.cos() * p.cos());

                percepts.rays_cast += 1;
                let trace = los::trace_ray(eye, dir, self.cone.range, world);

                for air in &trace.air {
                    self.belief_perception
                        .see_block(*air, BlockId::new("air"), tick, true);
                    percepts.cells_learned += 1;
                }
                if let Some(hit) = trace.hit {
                    self.belief_perception.see_block(hit.pos, hit.id, tick, false);
                    percepts.cells_learned += 1;
                }
            }
        }

        // Entities, requiring line of sight and presence in the view cone.
        let cy = yaw_rad;
        let flat_look = Vec3::new(-cy.sin(), 0.0, cy.cos());
        for (id, kind, pos) in world.entities_near(eye, self.cone.range) {
            let to = pos - eye;
            let dist = to.length();
            if dist > self.cone.range || dist < 0.01 {
                continue;
            }
            if !los::has_line_of_sight(eye, pos, world) {
                continue;
            }
            // Horizontal cone, with a separate vertical span, as a real FOV is.
            let horiz = Vec3::new(to.x, 0.0, to.z);
            let within = if horiz.horizontal_length() < 1e-6 {
                true
            } else {
                let cos_h = flat_look.normalized().dot(horiz.normalized());
                cos_h.clamp(-1.0, 1.0).acos().to_degrees() <= self.cone.fov_deg / 2.0
            };
            let ang_v = (-to.normalized().y).asin().to_degrees() - me.pitch as f64;
            let within_v = ang_v.abs() <= self.cone.pitch_span_deg / 2.0;

            if within && within_v {
                percepts.entities_seen += 1;
                self.pending_entities.push(SeenEntity {
                    id,
                    kind,
                    pos,
                    distance: dist,
                    reachable: dist <= 3.0,
                });
            }
        }
        self.pending_entities.sort_by_key(|e| e.id);
        percepts
    }

    /// Entities observed during the last `update`.
    pub fn entities(&self) -> &[SeenEntity] {
        &self.pending_entities
    }

    pub fn take_entities(&mut self) -> Vec<SeenEntity> {
        std::mem::take(&mut self.pending_entities)
    }

    /// Learn what a completed dig exposed. The only other legitimate source of
    /// terrain knowledge besides sight.
    pub fn on_dug(&mut self, dug: BlockPos, tick: u64, world: &dyn WorldView) {
        self.belief_perception.reveal_from_dig(dug, tick, |n| {
            world.block(n).map(|id| {
                let open = los::is_air_like(&id);
                (id, open)
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct TestWorld {
        blocks: BTreeMap<BlockPos, BlockId>,
        entities: Vec<(u32, EntityKind, Vec3)>,
    }

    impl TestWorld {
        fn flat(radius: i32, floor_y: i32) -> Self {
            let mut w = TestWorld::default();
            for x in -radius..=radius {
                for z in -radius..=radius {
                    w.blocks.insert(BlockPos::new(x, floor_y, z), BlockId::new("stone"));
                }
            }
            w
        }
        fn set(&mut self, x: i32, y: i32, z: i32, id: &str) {
            self.blocks.insert(BlockPos::new(x, y, z), BlockId::new(id));
        }
    }

    impl WorldView for TestWorld {
        fn block(&self, pos: &BlockPos) -> Option<BlockId> {
            Some(self.blocks.get(pos).cloned().unwrap_or_else(|| BlockId::new("air")))
        }
        fn entities_near(&self, center: Vec3, radius: f64) -> Vec<(u32, EntityKind, Vec3)> {
            self.entities
                .iter()
                .filter(|(_, _, p)| p.distance_to(center) <= radius)
                .cloned()
                .collect()
        }
    }

    fn standing(x: f64, z: f64, yaw: f32) -> SelfState {
        SelfState {
            pos: Vec3::new(x, 64.0, z),
            yaw,
            pitch: 0.0,
            feet: BlockPos::new(x.floor() as i32, 64, z.floor() as i32),
            ..Default::default()
        }
    }

    #[test]
    fn looking_down_sees_the_floor() {
        let w = TestWorld::flat(8, 63);
        let me = SelfState { pitch: 90.0, ..standing(0.5, 0.5, 0.0) };
        let mut p = Perceiver::new(ViewCone::default());
        let r = p.update(&w, &me, 1);
        assert!(r.cells_learned > 0);
        assert!(p.belief_perception.is_known(&BlockPos::new(0, 63, 0)));
    }

    #[test]
    fn open_air_in_front_is_learned() {
        // The regression that mattered most: the agent must know the space in
        // front of it is empty, or it can never legally mine anything.
        let w = TestWorld::flat(8, 63);
        let me = standing(0.5, 0.5, 0.0); // facing +Z at eye height
        let mut p = Perceiver::new(ViewCone::default());
        p.update(&w, &me, 1);
        assert!(
            p.belief_perception.is_open(&BlockPos::new(0, 64, 1)),
            "the cell directly in front should be known open"
        );
    }

    #[test]
    fn a_wall_blocks_sight_behind_it() {
        let mut w = TestWorld::flat(8, 63);
        for y in 64..68 {
            for x in -3..=3 {
                w.set(x, y, 3, "stone");
            }
        }
        let mut p = Perceiver::new(ViewCone::default());
        p.update(&w, &standing(0.5, 0.5, 0.0), 1);
        assert!(p.belief_perception.is_known(&BlockPos::new(0, 64, 3)));
        assert!(
            !p.belief_perception.is_known(&BlockPos::new(0, 63, 6)),
            "perception leaked behind a wall"
        );
    }

    #[test]
    fn hidden_ore_is_never_learned() {
        // Two worlds identical in every visible way; one hides diamond deep
        // underground. Beliefs must be identical.
        let plain = TestWorld::flat(8, 63);
        let mut rich = TestWorld::flat(8, 63);
        rich.set(0, 40, 0, "diamond_ore");
        rich.set(3, 20, -2, "diamond_ore");
        rich.set(-5, 30, 5, "diamond_ore");

        let me = standing(0.5, 0.5, 0.0);
        let mut p1 = Perceiver::new(ViewCone::default());
        let mut p2 = Perceiver::new(ViewCone::default());
        p1.update(&plain, &me, 1);
        p2.update(&rich, &me, 1);

        let ore = BlockId::new("diamond_ore");
        assert!(p1.belief_perception.find_known(&ore).is_empty());
        assert!(
            p2.belief_perception.find_known(&ore).is_empty(),
            "perception revealed hidden ore — blindness invariant violated"
        );
        assert_eq!(p1.belief_perception.len(), p2.belief_perception.len());
    }

    #[test]
    fn digging_reveals_only_adjacent_blocks() {
        let mut w = TestWorld::flat(8, 63);
        for y in 55..63 {
            for x in -3..=3 {
                for z in -3..=3 {
                    w.set(x, y, z, "stone");
                }
            }
        }
        w.set(0, 62, 0, "diamond_ore");
        w.set(0, 50, 0, "diamond_ore");

        let mut p = Perceiver::new(ViewCone::default());
        p.on_dug(BlockPos::new(0, 63, 0), 1, &w);

        assert!(p.belief_perception.is_known(&BlockPos::new(0, 62, 0)));
        assert!(!p.belief_perception.is_known(&BlockPos::new(0, 50, 0)));
        assert!(p.belief_perception.len() <= 7, "too much revealed");
    }

    #[test]
    fn entity_visibility_requires_line_of_sight() {
        let mut w = TestWorld::flat(8, 63);
        for y in 64..67 {
            for x in -2..=2 {
                w.set(x, y, 3, "stone");
            }
        }
        w.entities.push((1, EntityKind::Zombie, Vec3::new(0.5, 65.0, 5.0))); // behind wall
        w.entities.push((2, EntityKind::Cow, Vec3::new(2.0, 65.62, 2.0))); // open, 45 deg right

        let mut p = Perceiver::new(ViewCone::default());
        p.update(&w, &standing(0.5, 0.5, 0.0), 1);
        let ids: Vec<u32> = p.entities().iter().map(|e| e.id).collect();
        assert!(!ids.contains(&1), "saw through a wall: {ids:?}");
        assert!(ids.contains(&2), "should see the cow in the open: {ids:?}");
    }

    #[test]
    fn out_of_range_entities_are_not_seen() {
        let mut w = TestWorld::flat(20, 63);
        w.entities.push((9, EntityKind::Zombie, Vec3::new(0.5, 64.0, 60.0)));
        let mut p = Perceiver::new(ViewCone::default());
        p.update(&w, &standing(0.5, 0.5, 0.0), 1);
        assert!(p.entities().is_empty());
    }

    #[test]
    fn perception_is_deterministic() {
        let w = TestWorld::flat(8, 63);
        let me = standing(0.5, 0.5, 33.0);
        let mut a = Perceiver::new(ViewCone::default());
        let mut b = Perceiver::new(ViewCone::default());
        a.update(&w, &me, 1);
        b.update(&w, &me, 1);
        assert_eq!(a.belief_perception.len(), b.belief_perception.len());
    }

    #[test]
    fn unloaded_world_reveals_nothing() {
        struct Empty;
        impl WorldView for Empty {
            fn block(&self, _: &BlockPos) -> Option<BlockId> {
                None
            }
            fn entities_near(&self, _: Vec3, _: f64) -> Vec<(u32, EntityKind, Vec3)> {
                vec![]
            }
        }
        let mut p = Perceiver::new(ViewCone::default());
        let r = p.update(&Empty, &standing(0.0, 0.0, 0.0), 1);
        assert_eq!(r.cells_learned, 0);
        assert_eq!(p.belief_perception.len(), 0);
    }

    #[test]
    fn ray_count_matches_configuration() {
        assert_eq!(ViewCone::default().ray_count(), 105);
    }
}
