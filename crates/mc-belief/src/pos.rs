//! Block positions and world-space helpers.

use std::fmt;

use mc_types::Vec3;

/// A block coordinate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        BlockPos { x, y, z }
    }

    /// The block a world position is inside (floor, including negatives).
    pub fn from_vec(v: Vec3) -> Self {
        BlockPos::new(v.x.floor() as i32, v.y.floor() as i32, v.z.floor() as i32)
    }

    /// Centre of the block in world space.
    pub fn center(&self) -> Vec3 {
        Vec3::new(self.x as f64 + 0.5, self.y as f64 + 0.5, self.z as f64 + 0.5)
    }

    pub fn offset(&self, dx: i32, dy: i32, dz: i32) -> Self {
        BlockPos::new(self.x + dx, self.y + dy, self.z + dz)
    }

    pub fn above(&self) -> Self {
        self.offset(0, 1, 0)
    }

    pub fn below(&self) -> Self {
        self.offset(0, -1, 0)
    }

    /// The six axis-aligned face neighbours.
    pub fn neighbours6(&self) -> [BlockPos; 6] {
        [
            self.offset(1, 0, 0),
            self.offset(-1, 0, 0),
            self.offset(0, 1, 0),
            self.offset(0, -1, 0),
            self.offset(0, 0, 1),
            self.offset(0, 0, -1),
        ]
    }

    /// The 26 surrounding positions, excluding self.
    pub fn neighbours26(&self) -> Vec<BlockPos> {
        let mut v = Vec::with_capacity(26);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if dx == 0 && dy == 0 && dz == 0 {
                        continue;
                    }
                    v.push(self.offset(dx, dy, dz));
                }
            }
        }
        v
    }

    pub fn manhattan(&self, o: &BlockPos) -> i32 {
        (self.x - o.x).abs() + (self.y - o.y).abs() + (self.z - o.z).abs()
    }

    /// Euclidean distance between block centres.
    pub fn distance(&self, o: &BlockPos) -> f64 {
        self.center().distance_to(o.center())
    }

    pub fn chebyshev(&self, o: &BlockPos) -> i32 {
        (self.x - o.x).abs().max((self.y - o.y).abs()).max((self.z - o.z).abs())
    }
}

impl fmt::Display for BlockPos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {}, {})", self.x, self.y, self.z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_vec_floors_correctly() {
        assert_eq!(BlockPos::from_vec(Vec3::new(1.9, 63.1, -0.1)), BlockPos::new(1, 63, -1));
    }

    #[test]
    fn center_is_offset_by_half() {
        assert_eq!(BlockPos::new(3, 64, -2).center(), Vec3::new(3.5, 64.5, -1.5));
    }

    #[test]
    fn neighbour_counts_exclude_self() {
        let p = BlockPos::new(0, 0, 0);
        let n6 = p.neighbours6();
        assert_eq!(n6.len(), 6);
        assert!(!n6.contains(&p));
        let n26 = p.neighbours26();
        assert_eq!(n26.len(), 26);
        assert!(!n26.contains(&p));
    }

    #[test]
    fn distances() {
        let a = BlockPos::new(0, 0, 0);
        let b = BlockPos::new(3, 4, 0);
        assert_eq!(a.manhattan(&b), 7);
        assert!((a.distance(&b) - 5.0).abs() < 1e-9);
        assert_eq!(a.chebyshev(&b), 4);
    }
}
