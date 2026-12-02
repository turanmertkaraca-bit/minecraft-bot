//! Survival reflexes: the things that must interrupt whatever the agent was
//! doing. First match wins, in the fixed priority order from `SPEC.md`.
//!
//! A reflex is not a plan. It is a pre-emption, evaluated at the top of every
//! [`crate::Brain::decide`] call, and it deliberately has no memory: if the
//! dangerous thing is gone on the next tick, work resumes.

use mc_belief::{Belief, BlockPos};

/// What the agent should do *right now* instead of continuing its work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reflex {
    /// Lava is underfoot or in contact: this is the most urgent thing in the game.
    EscapeLava,
    /// A creeper is within blast range.
    FleeCreeper { from: BlockPos },
    /// Drowning: get to air.
    Surface,
    /// Low health with a hostile nearby.
    Eat,
    /// A hostile is in melee range: fight if armed, otherwise run.
    FightOrFlee { entity_id: u32 },
    /// A ranged attacker at medium range: break line of sight.
    TakeCover { from: BlockPos },
    /// Starving.
    EatUrgent,
    /// Night is falling and the agent has no shelter yet.
    Nightfall,
}

/// Blast radius we treat as lethal-ish. Vanilla creepers kill at ~4 blocks.
pub const CREEPER_BLAST_RANGE: f64 = 4.5;
/// Ranged attackers start being a problem here.
pub const RANGED_THREAT_RANGE: f64 = 12.0;
/// Melee range for a hostile.
pub const MELEE_RANGE: f64 = 3.0;
/// Health below which "a hostile is visible" becomes urgent.
pub const LOW_HEALTH: f32 = 12.0;
/// Food below which the agent should eat.
pub const HUNGRY: f32 = 18.0;

/// Is it night, according to the adapter-supplied clock?
///
/// Night is `t % 24000 >= 13000`, matching vanilla. The adapter puts the time in
/// `notes["time_of_day"]`; absent that we assume day, because a false "night"
/// would stop work forever while a false "day" only costs a little safety.
pub fn is_night(b: &Belief) -> bool {
    b.notes
        .get("time_of_day")
        .and_then(|s| s.parse::<u64>().ok())
        .map(|t| t % 24_000 >= 13_000)
        .unwrap_or(false)
}

/// Evaluate every reflex, returning the highest-priority active one.
pub fn evaluate(b: &Belief) -> Option<Reflex> {
    // 1. Lava. In contact (the adapter reports this — a player feels it), or the
    // block underfoot is known lava.
    let feet_block = b.me.feet;
    if b.notes.get("in_lava").map(|v| v == "true").unwrap_or(false)
        || is_lava(b, &feet_block)
        || is_lava(b, &feet_block.below())
    {
        return Some(Reflex::EscapeLava);
    }

    // 2. Creeper in blast range.
    if let Some(c) = b.entities.nearest_creeper() {
        if c.distance <= CREEPER_BLAST_RANGE {
            return Some(Reflex::FleeCreeper {
                from: BlockPos::from_vec(c.pos),
            });
        }
    }

    // 3. Drowning.
    if b.notes
        .get("in_water")
        .map(|v| v == "true")
        .unwrap_or(false)
        && b.notes
            .get("air")
            .and_then(|a| a.parse::<u32>().ok())
            .unwrap_or(300)
            < 120
    {
        return Some(Reflex::Surface);
    }

    // 4. Low health with any hostile visible.
    if b.me.health < LOW_HEALTH {
        if let Some(h) = b.entities.nearest_hostile() {
            let armed = is_armed(b);
            if h.distance <= MELEE_RANGE && armed {
                return Some(Reflex::FightOrFlee { entity_id: h.id });
            }
            return Some(Reflex::FleeCreeper {
                from: BlockPos::from_vec(h.pos),
            });
        }
        if b.me.food < 6.0 {
            return Some(Reflex::EatUrgent);
        }
    }

    // 5. Hostile in melee range.
    if let Some(h) = b.entities.nearest_hostile() {
        if h.distance <= MELEE_RANGE {
            return Some(Reflex::FightOrFlee { entity_id: h.id });
        }
        // 6. Ranged attacker at medium range.
        if h.kind.is_ranged() && h.distance <= RANGED_THREAT_RANGE {
            return Some(Reflex::TakeCover {
                from: BlockPos::from_vec(h.pos),
            });
        }
    }

    // 7. Starvation.
    if b.me.food < HUNGRY && has_food(b) {
        return Some(Reflex::Eat);
    }

    // 8. Nightfall, only if not already sheltered.
    if is_night(b) && !is_sheltered(b) {
        return Some(Reflex::Nightfall);
    }

    None
}

fn is_lava(b: &Belief, pos: &BlockPos) -> bool {
    b.block_at(pos)
        .map(|id| id.path() == "lava")
        .unwrap_or(false)
}

/// Does the agent have a weapon or tool good enough to fight with?
pub fn is_armed(b: &Belief) -> bool {
    const WEAPONS: &[&str] = &[
        "wooden_sword",
        "stone_sword",
        "iron_sword",
        "diamond_sword",
        "wooden_axe",
        "stone_axe",
        "iron_axe",
        "diamond_axe",
    ];
    WEAPONS
        .iter()
        .any(|w| b.inventory.count(&mc_types::ItemId::new(*w)) > 0)
}

fn has_food(b: &Belief) -> bool {
    const FOOD: &[&str] = &[
        "bread",
        "cooked_beef",
        "cooked_porkchop",
        "cooked_chicken",
        "apple",
        "carrot",
    ];
    FOOD.iter()
        .any(|f| b.inventory.count(&mc_types::ItemId::new(*f)) > 0)
}

/// A crude shelter test: is there a solid block directly overhead?
fn is_sheltered(b: &Belief) -> bool {
    (1..=4).any(|dy| {
        b.block_at(&b.me.feet.offset(0, dy, 0))
            .map(|id| mc_knowledge::block_props(id).solid)
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_belief::{EntityKind, SeenEntity};
    use mc_types::{BlockId, ItemId, Vec3};

    fn belief() -> Belief {
        let mut b = Belief::new(20);
        b.me.pos = Vec3::new(0.5, 64.0, 0.5);
        b.me.feet = BlockPos::new(0, 64, 0);
        b.me.health = 20.0;
        b.me.food = 20.0;
        for x in -4..=4 {
            for z in -4..=4 {
                b.world
                    .see_block(BlockPos::new(x, 63, z), BlockId::new("stone"), 0, false);
                b.world
                    .see_block(BlockPos::new(x, 64, z), BlockId::new("air"), 0, true);
                b.world
                    .see_block(BlockPos::new(x, 65, z), BlockId::new("air"), 0, true);
            }
        }
        b
    }

    fn hostile(b: &mut Belief, kind: EntityKind, dist: f64) {
        b.entities.visible.push(SeenEntity {
            id: 7,
            kind,
            pos: Vec3::new(0.5 + dist, 64.0, 0.5),
            distance: dist,
            reachable: dist <= 3.0,
        });
    }

    #[test]
    fn calm_agent_has_no_reflex() {
        assert_eq!(evaluate(&belief()), None);
    }

    #[test]
    fn lava_underfoot_wins_over_everything() {
        let mut b = belief();
        b.world
            .see_block(BlockPos::new(0, 63, 0), BlockId::new("lava"), 0, false);
        hostile(&mut b, EntityKind::Creeper, 2.0);
        b.me.health = 4.0;
        assert_eq!(evaluate(&b), Some(Reflex::EscapeLava));
    }

    #[test]
    fn lava_in_the_feet_block_also_fires() {
        let mut b = belief();
        b.world
            .see_block(BlockPos::new(0, 64, 0), BlockId::new("lava"), 0, false);
        assert_eq!(evaluate(&b), Some(Reflex::EscapeLava));
    }

    #[test]
    fn lava_and_a_visible_log_means_flee_not_chop() {
        // The ordering test SPEC.md asks for explicitly.
        let mut b = belief();
        b.world
            .see_block(BlockPos::new(2, 64, 0), BlockId::new("oak_log"), 0, false);
        b.world
            .see_block(BlockPos::new(0, 63, 0), BlockId::new("lava"), 0, false);
        assert_eq!(evaluate(&b), Some(Reflex::EscapeLava));
    }

    #[test]
    fn creeper_in_blast_range_fires() {
        let mut b = belief();
        hostile(&mut b, EntityKind::Creeper, 4.0);
        assert_eq!(
            evaluate(&b),
            Some(Reflex::FleeCreeper {
                from: BlockPos::new(4, 64, 0)
            })
        );
    }

    #[test]
    fn creeper_outside_blast_range_does_not() {
        let mut b = belief();
        hostile(&mut b, EntityKind::Creeper, 6.0);
        assert_eq!(evaluate(&b), None);
    }

    #[test]
    fn drowning_surfaces() {
        let mut b = belief();
        b.notes.insert("in_water".into(), "true".into());
        b.notes.insert("air".into(), "60".into());
        assert_eq!(evaluate(&b), Some(Reflex::Surface));
    }

    #[test]
    fn full_air_underwater_does_not_surface() {
        let mut b = belief();
        b.notes.insert("in_water".into(), "true".into());
        b.notes.insert("air".into(), "300".into());
        assert_eq!(evaluate(&b), None);
    }

    #[test]
    fn low_health_and_armed_fights_at_melee() {
        let mut b = belief();
        b.me.health = 8.0;
        b.inventory.add(ItemId::new("iron_sword"), 1);
        hostile(&mut b, EntityKind::Zombie, 2.0);
        assert_eq!(evaluate(&b), Some(Reflex::FightOrFlee { entity_id: 7 }));
    }

    #[test]
    fn low_health_and_unarmed_flees() {
        let mut b = belief();
        b.me.health = 8.0;
        hostile(&mut b, EntityKind::Zombie, 2.0);
        assert!(matches!(evaluate(&b), Some(Reflex::FleeCreeper { .. })));
    }

    #[test]
    fn zombie_in_melee_range_fires_even_at_full_health() {
        let mut b = belief();
        hostile(&mut b, EntityKind::Zombie, 2.5);
        assert_eq!(evaluate(&b), Some(Reflex::FightOrFlee { entity_id: 7 }));
    }

    #[test]
    fn skeleton_at_range_makes_it_take_cover() {
        let mut b = belief();
        hostile(&mut b, EntityKind::Skeleton, 9.0);
        assert_eq!(
            evaluate(&b),
            Some(Reflex::TakeCover {
                from: BlockPos::new(9, 64, 0)
            })
        );
    }

    #[test]
    fn distant_hostile_beyond_ranged_range_is_ignored() {
        let mut b = belief();
        hostile(&mut b, EntityKind::Skeleton, 20.0);
        assert_eq!(evaluate(&b), None);
    }

    #[test]
    fn hunger_with_food_eats() {
        let mut b = belief();
        b.me.food = 10.0;
        b.inventory.add(ItemId::new("bread"), 3);
        assert_eq!(evaluate(&b), Some(Reflex::Eat));
    }

    #[test]
    fn hunger_without_food_is_not_a_reflex() {
        let mut b = belief();
        b.me.food = 10.0;
        assert_eq!(evaluate(&b), None);
    }

    #[test]
    fn nightfall_with_no_shelter_fires() {
        let mut b = belief();
        b.notes.insert("time_of_day".into(), "14000".into());
        assert_eq!(evaluate(&b), Some(Reflex::Nightfall));
    }

    #[test]
    fn nightfall_with_a_roof_does_not_fire() {
        let mut b = belief();
        b.notes.insert("time_of_day".into(), "14000".into());
        b.world
            .see_block(BlockPos::new(0, 66, 0), BlockId::new("stone"), 0, false);
        assert_eq!(evaluate(&b), None);
    }

    #[test]
    fn is_night_reads_the_vanilla_clock() {
        let mut b = belief();
        assert!(!is_night(&b), "absent a clock we assume day");
        for (t, night) in [
            (0u64, false),
            (12000, false),
            (12999, false),
            (13000, true),
            (18000, true),
            (23999, true),
            (24000, false),
            (25000, false),
            (37000, true),
        ] {
            b.notes.insert("time_of_day".into(), t.to_string());
            assert_eq!(is_night(&b), night, "t={t}");
        }
    }

    #[test]
    fn armed_detection_covers_swords_and_axes() {
        let mut b = belief();
        assert!(!is_armed(&b));
        b.inventory.add(ItemId::new("stone_axe"), 1);
        assert!(is_armed(&b));
        let mut c = belief();
        c.inventory.add(ItemId::new("diamond_sword"), 1);
        assert!(is_armed(&c));
        let mut d = belief();
        d.inventory.add(ItemId::new("stone_pickaxe"), 1);
        assert!(!is_armed(&d), "a pickaxe is not a weapon");
    }
}
