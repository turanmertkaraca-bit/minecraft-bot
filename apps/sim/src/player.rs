//! Vanilla-ish player physics.
//!
//! Not a bit-exact port of Minecraft's movement, and it does not need to be: its
//! job is to respond to [`MotorOutput`] plausibly enough that the agent's decisions
//! are exercised honestly. Two properties *do* matter:
//!
//! 1. **Per-axis movement resolution.** Moving into a wall must slide along it, not
//!    stop dead. Stopping dead makes path-following look broken and hides the
//!    "stuck" logic's real behaviour.
//! 2. **A severe air-control penalty.** Otherwise bunny-hopping is a free speed
//!    boost, and the agent would learn a movement pattern no server accepts.

use mc_belief::BlockPos;
use mc_body::{Input, Key};
use mc_perception::WorldView;
use mc_types::Vec3;

use crate::world::World;

/// Vanilla walk speed per tick, in blocks.
pub const WALK_SPEED: f64 = 0.2158;
/// Vanilla sprint multiplier.
pub const SPRINT_MULTIPLIER: f64 = 1.3;
/// Vanilla gravity per tick.
pub const GRAVITY: f64 = 0.08;
/// Eye height above the feet.
pub const EYE_HEIGHT: f64 = 1.62;
/// Player width.
pub const WIDTH: f64 = 0.6;
/// Player standing height.
pub const HEIGHT: f64 = 1.8;
/// Vanilla jump velocity.
pub const JUMP_VELOCITY: f64 = 0.42;
/// Terminal fall speed.
pub const TERMINAL_VELOCITY: f64 = -3.92;
/// Air control is a fraction of ground control.
pub const AIR_CONTROL: f64 = 0.2;
/// Step-up height: a player can walk up a single block.
pub const STEP_HEIGHT: f64 = 0.6;

/// The physical player.
#[derive(Debug, Clone)]
pub struct PlayerSim {
    pub pos: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    pub health: f32,
    pub food: f32,
    /// Accumulated exhaustion toward the next half-drumstick.
    pub food_exhaustion: f64,
    regen_accum: u32,
    starve_accum: u32,
    lava_accum: u32,
    drown_accum: u32,
    /// Breath, in ticks. Vanilla gives 300.
    pub air: u32,
    /// Whether the eyes are currently in water.
    pub in_water: bool,
}

impl PlayerSim {
    pub fn spawn(pos: Vec3) -> Self {
        PlayerSim {
            pos,
            velocity: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            on_ground: true,
            health: 20.0,
            food: 20.0,
            food_exhaustion: 0.0,
            regen_accum: 0,
            starve_accum: 0,
            lava_accum: 0,
            drown_accum: 0,
            air: 300,
            in_water: false,
        }
    }

    pub fn eye_pos(&self) -> Vec3 {
        Vec3::new(self.pos.x, self.pos.y + EYE_HEIGHT, self.pos.z)
    }

    pub fn feet_block(&self) -> BlockPos {
        BlockPos::from_vec(self.pos)
    }

    /// Advance one tick of physics, including the hunger/health loop.
    ///
    /// The simulator must be able to *hurt* the player, or none of the survival
    /// reflexes (eat, flee, retreat at night) can ever be exercised end-to-end — they
    /// would only exist in unit tests of the reflex table.
    pub fn step(&mut self, world: &World, input: &Input, angle: (f32, f32)) {
        self.yaw = angle.0;
        self.pitch = angle.1;

        // Hunger: drains slowly with movement, faster when sprinting.
        let moving = !input.keys.is_empty();
        let sprinting = input.keys.contains(&Key::Sprint);
        // Vanilla exhaustion: ~0.01 per block walked, 0.1 per sprint-jump, 0.005/tick
        // idle regen cost. 4.0 exhaustion = 1 hunger point, so a walking player loses
        // a drumstick roughly every 400 ticks — not every 200, which starved the agent
        // to death mid-expedition.
        self.food_exhaustion += if sprinting {
            0.02
        } else if moving {
            0.01
        } else {
            0.001
        };
        while self.food_exhaustion >= 4.0 {
            self.food_exhaustion -= 4.0;
            self.food = (self.food - 1.0).max(0.0);
        }
        // Fed players regenerate; starving players take damage.
        if self.food >= 18.0 && self.health < 20.0 {
            self.regen_accum += 1;
            if self.regen_accum >= 80 {
                self.regen_accum = 0;
                self.health = (self.health + 1.0).min(20.0);
            }
        } else if self.food <= 0.0 {
            self.starve_accum += 1;
            if self.starve_accum >= 80 {
                self.starve_accum = 0;
                self.health = (self.health - 1.0).max(0.0);
            }
        }

        // Desired horizontal direction from the look yaw, as in vanilla.
        let yaw = (self.yaw as f64).to_radians();
        let forward = Vec3::new(-yaw.sin(), 0.0, yaw.cos());
        let right = Vec3::new(yaw.cos(), 0.0, yaw.sin());
        let mut wish = Vec3::ZERO;
        if input.keys.contains(&Key::Forward) {
            wish += forward;
        }
        if input.keys.contains(&Key::Back) {
            wish -= forward;
        }
        if input.keys.contains(&Key::Left) {
            wish -= right;
        }
        if input.keys.contains(&Key::Right) {
            wish += right;
        }
        let wish = if wish.horizontal_length() > 1e-9 {
            wish.normalized()
        } else {
            Vec3::ZERO
        };

        let mut speed = WALK_SPEED;
        if input.keys.contains(&Key::Sprint) {
            speed *= SPRINT_MULTIPLIER;
        }
        if input.keys.contains(&Key::Sneak) {
            speed *= 0.3;
        }
        let control = if self.on_ground { 1.0 } else { AIR_CONTROL };

        // Accelerate toward the wish velocity, then clamp horizontal speed to what
        // the current control regime allows. That clamp is the real air-control
        // penalty: without it, holding forward in the air reaches ground speed and
        // bunny-hopping is a free boost.
        let target = wish.scale(speed);
        self.velocity.x = approach(self.velocity.x, target.x, control * 0.6);
        self.velocity.z = approach(self.velocity.z, target.z, control * 0.6);
        let max_h = speed * if self.on_ground { 1.0 } else { AIR_CONTROL };
        let horiz = Vec3::new(self.velocity.x, 0.0, self.velocity.z);
        if horiz.horizontal_length() > max_h {
            let k = max_h / horiz.horizontal_length();
            self.velocity.x *= k;
            self.velocity.z *= k;
        }

        // Jumping.
        if input.keys.contains(&Key::Jump) && self.on_ground {
            self.velocity.y = JUMP_VELOCITY;
            self.on_ground = false;
        }

        // Gravity.
        self.velocity.y = (self.velocity.y - GRAVITY).max(TERMINAL_VELOCITY);

        // **Resolve movement per axis** so the player slides along walls.
        self.move_axis(world, 0, self.velocity.x);
        self.move_axis(world, 1, self.velocity.y);
        self.move_axis(world, 2, self.velocity.z);

        // Environmental damage: lava burns, deep water drowns. Both are things the
        // reflexes are supposed to rescue the agent from, so the sim has to apply them.
        if self.in_lava(world) {
            self.lava_accum += 1;
            if self.lava_accum >= 10 {
                self.lava_accum = 0;
                self.health = (self.health - 4.0).max(0.0);
            }
        } else {
            self.lava_accum = 0;
        }
        let eye = BlockPos::new(
            self.pos.x.floor() as i32,
            (self.pos.y + EYE_HEIGHT).floor() as i32,
            self.pos.z.floor() as i32,
        );
        let in_water = world
            .block(&eye)
            .map(|b| b.path() == "water")
            .unwrap_or(false);
        if in_water {
            self.air = self.air.saturating_sub(1);
            if self.air == 0 {
                self.drown_accum += 1;
                if self.drown_accum >= 20 {
                    self.drown_accum = 0;
                    self.health = (self.health - 2.0).max(0.0);
                }
            }
        } else {
            self.air = 300;
            self.drown_accum = 0;
        }
        self.in_water = in_water;

        // Ground check: is *anything* under the player's box solid, and are we not
        // moving upward? Two things were wrong before: it looked only at
        // `feet_block().below()`, which misses a player whose feet are a fraction
        // above the block after a step-up (floor() still reads the cell *above* the
        // ground); and the "rest exactly on top" snap pushed the player into the
        // block when they were already flush. This checks the whole footprint.
        let half = WIDTH / 2.0;
        let mut support_top: Option<f64> = None;
        // Check the cells under the footprint, and a couple below, so a fast fall
        // (velocity is up to -3.92 blocks/tick) still finds the ground it is about
        // to hit rather than tunnelling through it.
        for gx in [
            (self.pos.x - half).floor() as i32,
            (self.pos.x + half - 1e-9).floor() as i32,
        ] {
            for gz in [
                (self.pos.z - half).floor() as i32,
                (self.pos.z + half - 1e-9).floor() as i32,
            ] {
                for dy in 0..=4 {
                    let cell = BlockPos::new(gx, (self.pos.y).floor() as i32 - dy, gz);
                    if !world.is_solid(&cell) {
                        continue;
                    }
                    let top = (cell.y + 1) as f64;
                    if top <= self.pos.y + 1e-6 {
                        support_top = Some(support_top.map_or(top, |t| t.max(top)));
                    }
                    break; // the first solid below the footprint is the ground
                }
            }
        }
        if let Some(top) = support_top {
            if self.velocity.y <= 0.0 {
                self.on_ground = true;
                self.velocity.y = 0.0;
                self.pos.y = top;
            } else {
                self.on_ground = false;
            }
        } else {
            self.on_ground = false;
        }
    }

    /// Move along one axis, stopping at the first solid block.
    fn move_axis(&mut self, world: &World, axis: usize, delta: f64) {
        if delta.abs() < 1e-12 {
            return;
        }
        // A player's collision box is 0.6 wide, 1.8 tall, centred on x/z.
        let half = WIDTH / 2.0;
        let mut next = self.pos;
        match axis {
            0 => next.x += delta,
            1 => next.y += delta,
            _ => next.z += delta,
        }

        // Step up a single block if that unblocks the move horizontally. The player
        // must be *on the ground or rising*: a jump lifts them, and this is what
        // turns that jump into a step onto the ledge.
        if axis != 1 && block_at_player(world, next).is_some() {
            let up = Vec3::new(next.x, next.y + 1.0, next.z);
            if block_at_player(world, up).is_none() {
                next.y += 1.0;
                // Land on the ledge rather than continuing the arc downward.
                self.velocity.y = 0.0;
            }
        }

        if block_at_player(world, next).is_none() {
            self.pos = next;
            if axis != 1 {
                self.on_ground = false;
                // The next vertical resolve will re-establish ground contact.
            }
        } else {
            // Blocked: kill velocity on this axis so we slide along the other.
            match axis {
                0 => self.velocity.x = 0.0,
                1 => self.velocity.y = 0.0,
                _ => self.velocity.z = 0.0,
            }
        }
        let _ = half;
    }

    /// Is the player currently in contact with lava?
    pub fn in_lava(&self, world: &World) -> bool {
        [self.feet_block(), self.feet_block().above()]
            .iter()
            .any(|p| world.block(p).map(|b| b.path() == "lava").unwrap_or(false))
    }
}

/// The first solid cell intersecting the player's AABB at `feet`.
fn block_at_player(world: &World, feet: Vec3) -> Option<BlockPos> {
    let half = WIDTH / 2.0;
    let min_x = (feet.x - half).floor() as i32;
    let max_x = (feet.x + half).floor() as i32;
    let min_y = feet.y.floor() as i32;
    let max_y = (feet.y + HEIGHT - 1e-9).floor() as i32;
    let min_z = (feet.z - half).floor() as i32;
    let max_z = (feet.z + half).floor() as i32;
    for x in min_x..=max_x {
        for y in min_y..=max_y {
            for z in min_z..=max_z {
                let p = BlockPos::new(x, y, z);
                if world.is_solid(&p) {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// Move `current` toward `target` by at most `max_delta`.
fn approach(current: f64, target: f64, max_delta: f64) -> f64 {
    let d = target - current;
    if d.abs() <= max_delta {
        target
    } else {
        current + d.signum() * max_delta
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat() -> World {
        World::superflat(16, 8, 0)
    }

    fn walking() -> Input {
        Input {
            keys: vec![Key::Forward],
            use_item: false,
            attack: false,
        }
    }

    #[test]
    fn spawns_on_the_surface() {
        let p = PlayerSim::spawn(Vec3::new(5.5, 8.0, 5.5));
        assert!(flat().is_standable(&p.feet_block()));
        assert!((p.eye_pos().y - 9.62).abs() < 1e-9);
    }

    #[test]
    fn walking_forward_moves_in_the_facing_direction() {
        let w = flat();
        let mut p = PlayerSim::spawn(Vec3::new(8.5, 8.0, 5.5));
        let start = p.pos;
        for _ in 0..20 {
            p.step(&w, &walking(), (0.0, 0.0)); // yaw 0 faces +Z
        }
        assert!(p.pos.z > start.z + 0.5, "moved {:?} -> {:?}", start, p.pos);
        assert!((p.pos.x - start.x).abs() < 0.2, "drifted sideways");
    }

    #[test]
    fn gravity_pulls_a_player_back_down() {
        let w = flat();
        let mut p = PlayerSim::spawn(Vec3::new(8.5, 12.0, 8.5));
        p.on_ground = false;
        for _ in 0..100 {
            p.step(&w, &Input::default(), (0.0, 0.0));
        }
        assert!(p.on_ground, "never landed");
        assert!((p.pos.y - 8.0).abs() < 1e-6, "landed at y={}", p.pos.y);
    }

    #[test]
    fn jumping_leaves_the_ground_and_returns() {
        let w = flat();
        let mut p = PlayerSim::spawn(Vec3::new(8.5, 8.0, 8.5));
        p.step(
            &w,
            &Input {
                keys: vec![Key::Jump],
                ..Default::default()
            },
            (0.0, 0.0),
        );
        assert!(!p.on_ground);
        for _ in 0..100 {
            p.step(&w, &Input::default(), (0.0, 0.0));
        }
        assert!(p.on_ground);
        assert!((p.pos.y - 8.0).abs() < 0.01);
    }

    #[test]
    fn sliding_along_a_wall_instead_of_stopping() {
        // A wall at x=10. Walking diagonally into it must keep the z component.
        let mut w = flat();
        for z in 0..16 {
            for y in 8..10 {
                w.set(BlockPos::new(10, y, z), "stone");
            }
        }
        let mut p = PlayerSim::spawn(Vec3::new(9.5, 8.0, 8.5));
        // Face +X and +Z: yaw -45 faces (+X, +Z) in vanilla coordinates.
        let yaw = -45.0f32;
        let start = p.pos;
        for _ in 0..40 {
            p.step(&w, &walking(), (yaw, 0.0));
        }
        assert!(p.pos.x < 10.0, "walked into the wall: {:?}", p.pos);
        assert!(
            p.pos.z > start.z + 0.5,
            "did not slide along the wall: {:?}",
            p.pos
        );
    }

    #[test]
    fn cannot_walk_through_solid_blocks() {
        let mut w = flat();
        // A wall four blocks tall, well above step height, across the path.
        for x in 0..16 {
            for z in [10] {
                for y in 8..14 {
                    w.set(BlockPos::new(x, y, z), "stone");
                }
            }
        }
        let mut p = PlayerSim::spawn(Vec3::new(8.5, 8.0, 5.5));
        let start = p.pos;
        for _ in 0..100 {
            p.step(&w, &walking(), (0.0, 0.0));
        }
        assert!(p.pos.z < 10.0, "tunnelled through a wall to {:?}", p.pos);
        assert!(p.pos.z > start.z, "did not move at all");
    }

    #[test]
    fn sprinting_is_faster_than_walking() {
        let w = flat();
        let distance = |sprint: bool| {
            let mut p = PlayerSim::spawn(Vec3::new(8.5, 8.0, 1.5));
            let keys = if sprint {
                vec![Key::Forward, Key::Sprint]
            } else {
                vec![Key::Forward]
            };
            for _ in 0..20 {
                p.step(
                    &w,
                    &Input {
                        keys: keys.clone(),
                        ..Default::default()
                    },
                    (0.0, 0.0),
                );
            }
            p.pos.z - 1.5
        };
        assert!(distance(true) > distance(false));
    }

    #[test]
    fn air_control_is_weak() {
        // Bunny-hopping must not be a free speed boost.
        let w = flat();
        // High above the ground so the player is genuinely airborne for the test.
        let mut p = PlayerSim::spawn(Vec3::new(8.5, 20.0, 8.5));
        p.on_ground = false;
        p.velocity = Vec3::ZERO;
        for _ in 0..5 {
            p.step(&w, &walking(), (0.0, 0.0));
            assert!(!p.on_ground, "should still be airborne");
        }
        // In the air, horizontal speed must stay well below walk speed.
        let horiz = Vec3::new(p.velocity.x, 0.0, p.velocity.z).length();
        assert!(horiz < WALK_SPEED, "air control gave {horiz} blocks/tick");
    }

    #[test]
    fn lava_contact_is_detected() {
        let mut w = flat();
        w.set(BlockPos::new(8, 8, 8), "lava");
        let p = PlayerSim::spawn(Vec3::new(8.5, 8.0, 8.5));
        assert!(p.in_lava(&w));
        let q = PlayerSim::spawn(Vec3::new(2.5, 8.0, 2.5));
        assert!(!q.in_lava(&w));
    }

    #[test]
    fn physics_is_deterministic() {
        let w = flat();
        let run = || {
            let mut p = PlayerSim::spawn(Vec3::new(8.5, 8.0, 8.5));
            let mut trace = Vec::new();
            for i in 0..50 {
                p.step(&w, &walking(), (i as f32 * 3.0, 0.0));
                trace.push((p.pos.x.to_bits(), p.pos.y.to_bits(), p.pos.z.to_bits()));
            }
            trace
        };
        assert_eq!(run(), run());
    }
}
