//! Learning from excavation.
//!
//! Digging is the second legitimate source of terrain knowledge, after sight.
//! Removing a block exposes its six faces and nothing else.

use mc_belief::BlockPos;

use crate::WorldView;

/// Blocks that become observable when `dug` is removed: the six face neighbours.
///
/// Diagonals are deliberately excluded. Vanilla lets you see into a corner, but
/// including diagonals would let a player standing in one tunnel learn the four
/// corner blocks for free, which is more generous than reality and weakens the
/// no-x-ray guarantee.
pub fn observable_after_dig(dug: &BlockPos) -> Vec<BlockPos> {
    dug.neighbours6().to_vec()
}

/// Blocks a light source at `origin` would reveal, with occlusion.
///
/// Models the genuine ability of a player to light a space and see further in it.
/// Light needs a path, so this cannot bypass the blindness rule.
pub fn light_reveal(origin: BlockPos, radius: u32, world: &dyn WorldView) -> Vec<BlockPos> {
    let mut out = Vec::new();
    if !world.is_solid(&origin) {
        flood_light(origin, radius as i32, world, &mut out);
    }
    out
}

fn flood_light(start: BlockPos, budget: i32, world: &dyn WorldView, out: &mut Vec<BlockPos>) {
    use std::collections::{BTreeSet, VecDeque};

    let mut seen: BTreeSet<BlockPos> = BTreeSet::new();
    let mut queue: VecDeque<(BlockPos, i32)> = VecDeque::new();
    queue.push_back((start, 0));
    seen.insert(start);

    while let Some((pos, d)) = queue.pop_front() {
        if d >= budget {
            continue;
        }
        for n in pos.neighbours6() {
            if !seen.insert(n) {
                continue;
            }
            if world.is_solid(&n) {
                // A wall is visible, but light does not pass through it.
                out.push(n);
                continue;
            }
            out.push(n);
            queue.push_back((n, d + 1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EntityKind;
    use mc_types::{BlockId, Vec3};
    use std::collections::BTreeMap;

    struct W(BTreeMap<BlockPos, BlockId>);

    impl W {
        fn air() -> Self {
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
    fn dig_exposes_exactly_six_faces() {
        let d = BlockPos::new(4, 60, -2);
        let obs = observable_after_dig(&d);
        assert_eq!(obs.len(), 6);
        for o in &obs {
            assert_eq!(o.manhattan(&d), 1);
        }
    }

    #[test]
    fn dig_does_not_expose_diagonals() {
        let obs = observable_after_dig(&BlockPos::new(0, 0, 0));
        assert!(!obs.contains(&BlockPos::new(1, 1, 0)));
        assert!(!obs.contains(&BlockPos::new(1, 1, 1)));
    }

    #[test]
    fn light_does_not_pass_through_walls() {
        let mut w = W::air();
        for n in BlockPos::new(0, 0, 0).neighbours6() {
            w.set(n.x, n.y, n.z, "stone");
        }
        let revealed = light_reveal(BlockPos::new(0, 0, 0), 8, &w);
        for p in &revealed {
            assert!(p.manhattan(&BlockPos::new(0, 0, 0)) <= 1, "light leaked to {p}");
        }
    }

    #[test]
    fn light_reveals_open_space_up_to_radius() {
        let w = W::air();
        let revealed = light_reveal(BlockPos::new(0, 0, 0), 3, &w);
        assert!(revealed.contains(&BlockPos::new(2, 0, 0)));
        for p in &revealed {
            assert!(p.manhattan(&BlockPos::new(0, 0, 0)) <= 3, "beyond radius: {p}");
        }
    }

    #[test]
    fn light_inside_solid_reveals_nothing() {
        let mut w = W::air();
        w.set(0, 0, 0, "stone");
        assert!(light_reveal(BlockPos::new(0, 0, 0), 5, &w).is_empty());
    }

    #[test]
    fn light_is_deterministic() {
        let w = W::air();
        assert_eq!(
            light_reveal(BlockPos::new(0, 0, 0), 4, &w),
            light_reveal(BlockPos::new(0, 0, 0), 4, &w)
        );
    }
}
