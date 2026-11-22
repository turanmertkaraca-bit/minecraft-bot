//! Voxel ray casting for line of sight.
//!
//! Uses Amanatides–Woo fast voxel traversal rather than sampling points at fixed
//! steps. Sampling misses thin geometry and can slip through diagonal gaps; exact
//! traversal visits every voxel the ray actually crosses, which is what makes the
//! blindness invariant hold on real geometry.
//!
//! [`trace_ray`] returns both the surface it hit **and every empty cell it passed
//! through**. The empty cells matter: a player looking across a field knows the
//! field is clear, and that knowledge is what makes it legal to walk into and to
//! answer "does this block have an open face". An earlier version of this module
//! returned only the hit, and the consequence was severe — the agent could see a
//! tree but could never establish that any space around it was free, so every dig
//! was refused as "mining through a wall".

use mc_belief::BlockPos;
use mc_types::{BlockId, Vec3};

use crate::WorldView;

/// The first block a ray hit.
#[derive(Debug, Clone, PartialEq)]
pub struct RayHit {
    pub pos: BlockPos,
    pub id: BlockId,
    /// Distance from the ray origin to the hit point, in blocks.
    pub distance: f64,
}

/// Full traversal result.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RayTrace {
    pub hit: Option<RayHit>,
    /// Every empty cell the ray passed through, in order.
    pub air: Vec<BlockPos>,
}

/// Is this block id one of the air variants?
pub fn is_air_like(b: &BlockId) -> bool {
    matches!(b.path(), "air" | "cave_air" | "void_air")
}

/// Walk a ray from `origin` in direction `dir` up to `max_dist`.
pub fn trace_ray(origin: Vec3, dir: Vec3, max_dist: f64, world: &dyn WorldView) -> RayTrace {
    let mut trace = RayTrace::default();
    let dir = dir.normalized();
    if dir.length_squared() < 1e-12 {
        return trace;
    }

    let mut x = origin.x.floor() as i32;
    let mut y = origin.y.floor() as i32;
    let mut z = origin.z.floor() as i32;

    let step_x = if dir.x > 0.0 { 1 } else if dir.x < 0.0 { -1 } else { 0 };
    let step_y = if dir.y > 0.0 { 1 } else if dir.y < 0.0 { -1 } else { 0 };
    let step_z = if dir.z > 0.0 { 1 } else if dir.z < 0.0 { -1 } else { 0 };

    let t_delta_x = if step_x == 0 { f64::INFINITY } else { (1.0 / dir.x).abs() };
    let t_delta_y = if step_y == 0 { f64::INFINITY } else { (1.0 / dir.y).abs() };
    let t_delta_z = if step_z == 0 { f64::INFINITY } else { (1.0 / dir.z).abs() };

    let frac = |v: f64| v - v.floor();
    let mut t_max_x = if step_x == 0 {
        f64::INFINITY
    } else if step_x > 0 {
        (1.0 - frac(origin.x)) * t_delta_x
    } else {
        frac(origin.x) * t_delta_x
    };
    let mut t_max_y = if step_y == 0 {
        f64::INFINITY
    } else if step_y > 0 {
        (1.0 - frac(origin.y)) * t_delta_y
    } else {
        frac(origin.y) * t_delta_y
    };
    let mut t_max_z = if step_z == 0 {
        f64::INFINITY
    } else if step_z > 0 {
        (1.0 - frac(origin.z)) * t_delta_z
    } else {
        frac(origin.z) * t_delta_z
    };

    let mut t = 0.0f64;
    // Bounded so pathological geometry can never hang the tick loop.
    let max_steps = ((max_dist.abs() * 3.0) as usize) + 8;

    for _ in 0..max_steps {
        let pos = BlockPos::new(x, y, z);
        match world.block(&pos) {
            Some(id) => {
                if is_air_like(&id) {
                    trace.air.push(pos);
                } else {
                    trace.hit = Some(RayHit { pos, id, distance: t });
                    return trace;
                }
            }
            // Unloaded chunk: the ray stops. We cannot see into unloaded space.
            None => return trace,
        }

        if t_max_x < t_max_y {
            if t_max_x < t_max_z {
                x += step_x;
                t = t_max_x;
                t_max_x += t_delta_x;
            } else {
                z += step_z;
                t = t_max_z;
                t_max_z += t_delta_z;
            }
        } else if t_max_y < t_max_z {
            y += step_y;
            t = t_max_y;
            t_max_y += t_delta_y;
        } else {
            z += step_z;
            t = t_max_z;
            t_max_z += t_delta_z;
        }

        if t > max_dist {
            return trace;
        }
    }
    trace
}

/// Convenience: just the first block a ray hits.
pub fn cast_ray(origin: Vec3, dir: Vec3, max_dist: f64, world: &dyn WorldView) -> Option<RayHit> {
    trace_ray(origin, dir, max_dist, world).hit
}

/// Is there an unobstructed straight line between two points?
pub fn has_line_of_sight(from: Vec3, to: Vec3, world: &dyn WorldView) -> bool {
    let d = to - from;
    let dist = d.length();
    if dist < 1e-6 {
        return true;
    }
    match cast_ray(from, d, dist - 1e-3, world) {
        None => true,
        Some(hit) => hit.distance >= dist - 1e-3,
    }
}

/// Blocks that hide `to` from `from`: everything solid along the ray.
pub fn occlusion_blocks(from: Vec3, to: Vec3, world: &dyn WorldView) -> Vec<BlockPos> {
    let d = to - from;
    let dist = d.length();
    let mut out = Vec::new();
    let steps = ((dist * 2.0).ceil() as usize).max(1);
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let bp = BlockPos::from_vec(from + d * scale(t));
        if !out.contains(&bp) && world.is_solid(&bp) {
            out.push(bp);
        }
    }
    out
}

fn scale(t: f64) -> f64 {
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EntityKind;
    use std::collections::BTreeMap;

    struct W(BTreeMap<BlockPos, BlockId>);

    impl W {
        fn new() -> Self {
            W(BTreeMap::new())
        }
        fn set(&mut self, x: i32, y: i32, z: i32, id: &str) {
            self.0.insert(BlockPos::new(x, y, z), BlockId::new(id));
        }
    }

    impl WorldView for W {
        fn block(&self, pos: &BlockPos) -> Option<BlockId> {
            Some(self.0.get(pos).cloned().unwrap_or_else(|| BlockId::new("air")))
        }
        fn entities_near(&self, _: Vec3, _: f64) -> Vec<(u32, EntityKind, Vec3)> {
            vec![]
        }
    }

    #[test]
    fn ray_hits_the_nearest_block() {
        let mut w = W::new();
        w.set(5, 0, 0, "stone");
        w.set(3, 0, 0, "dirt");
        let hit = cast_ray(Vec3::new(0.5, 0.5, 0.5), Vec3::new(1.0, 0.0, 0.0), 20.0, &w).unwrap();
        assert_eq!(hit.pos, BlockPos::new(3, 0, 0));
    }

    #[test]
    fn ray_records_the_air_it_passed_through() {
        // The critical behaviour: open space must be learned, not just the hit.
        let mut w = W::new();
        w.set(5, 0, 0, "stone");
        let trace = trace_ray(Vec3::new(0.5, 0.5, 0.5), Vec3::new(1.0, 0.0, 0.0), 20.0, &w);
        assert!(trace.hit.is_some());
        assert!(!trace.air.is_empty(), "empty cells must be recorded");
        assert!(trace.air.contains(&BlockPos::new(1, 0, 0)));
        assert!(trace.air.contains(&BlockPos::new(4, 0, 0)));
        assert!(!trace.air.contains(&BlockPos::new(5, 0, 0)), "the hit is not air");
    }

    #[test]
    fn ray_respects_max_distance() {
        let mut w = W::new();
        w.set(50, 0, 0, "stone");
        assert!(cast_ray(Vec3::new(0.5, 0.5, 0.5), Vec3::new(1.0, 0.0, 0.0), 10.0, &w).is_none());
    }

    #[test]
    fn negative_direction_rays_work() {
        let mut w = W::new();
        w.set(-5, 0, 0, "stone");
        let hit = cast_ray(Vec3::new(0.5, 0.5, 0.5), Vec3::new(-1.0, 0.0, 0.0), 20.0, &w).unwrap();
        assert_eq!(hit.pos, BlockPos::new(-5, 0, 0));
    }

    #[test]
    fn diagonal_rays_do_not_tunnel_through_walls() {
        let mut w = W::new();
        for y in 0..3 {
            for z in -3..3 {
                w.set(6, y, z, "stone");
            }
        }
        let hit = cast_ray(Vec3::new(0.5, 1.5, 0.5), Vec3::new(1.0, 0.0, 0.35), 30.0, &w);
        assert_eq!(hit.expect("should hit").pos.x, 6, "ray tunnelled through the wall");
    }

    #[test]
    fn unloaded_chunk_stops_the_ray() {
        struct Partial;
        impl WorldView for Partial {
            fn block(&self, pos: &BlockPos) -> Option<BlockId> {
                if pos.x > 3 {
                    None
                } else {
                    Some(BlockId::new("air"))
                }
            }
            fn entities_near(&self, _: Vec3, _: f64) -> Vec<(u32, EntityKind, Vec3)> {
                vec![]
            }
        }
        let trace = trace_ray(Vec3::new(0.5, 0.5, 0.5), Vec3::new(1.0, 0.0, 0.0), 20.0, &Partial);
        assert!(trace.hit.is_none());
        assert!(!trace.air.is_empty(), "cells up to the unloaded boundary are known");
    }

    #[test]
    fn line_of_sight_through_open_space() {
        let w = W::new();
        assert!(has_line_of_sight(Vec3::new(0.5, 0.5, 0.5), Vec3::new(5.5, 0.5, 0.5), &w));
    }

    #[test]
    fn line_of_sight_blocked_by_a_wall() {
        let mut w = W::new();
        w.set(3, 0, 0, "stone");
        assert!(!has_line_of_sight(Vec3::new(0.5, 0.5, 0.5), Vec3::new(6.5, 0.5, 0.5), &w));
    }

    #[test]
    fn occlusion_lists_the_blocking_wall() {
        let mut w = W::new();
        w.set(3, 0, 0, "stone");
        let occ = occlusion_blocks(Vec3::new(0.5, 0.5, 0.5), Vec3::new(6.5, 0.5, 0.5), &w);
        assert!(occ.contains(&BlockPos::new(3, 0, 0)), "{occ:?}");
    }

    #[test]
    fn zero_direction_is_empty() {
        let w = W::new();
        assert!(cast_ray(Vec3::ZERO, Vec3::ZERO, 10.0, &w).is_none());
    }
}
