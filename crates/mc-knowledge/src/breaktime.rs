//! Vanilla-accurate block breaking time.
//!
//! This must be exact for two reasons:
//!
//! 1. **Anticheat.** FastBreak/Nuker checks compare the client's break duration
//!    with the server's own computation. Mining even one tick faster than
//!    vanilla allows is a flag.
//! 2. **Plausibility.** A bot that mines *slower* than possible is equally
//!    obvious.
//!
//! The pipeline:
//!
//! ```text
//! speed  = tool_speed (+efficiency) * haste * fatigue / water / airborne
//! f      = speed / hardness / (can_harvest ? 30 : 100)   // progress per tick
//! ticks  = ceil(1 / f)
//! ```
//!
//! `can_harvest` is *not* about breakability — any block except bedrock breaks
//! eventually — it only selects the divisor. Getting that wrong makes stone
//! appear to take 150 ticks with a wooden pickaxe when vanilla says 23.

use crate::registry::{BlockProps, ToolKind, ToolProps};

/// Result of a break-time computation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakTime {
    /// Block breaks after this many ticks of continuous mining.
    Ticks(u32),
    /// Breaks on the first tick (zero hardness: plants, torches).
    Instant,
    /// Bedrock, barriers, end portal frames.
    Unbreakable,
}

impl BreakTime {
    pub fn ticks(self) -> Option<u32> {
        match self {
            BreakTime::Instant => Some(1),
            BreakTime::Ticks(t) => Some(t),
            BreakTime::Unbreakable => None,
        }
    }

    /// Duration the dig button must be held, in milliseconds.
    pub fn millis(self, tick_rate: u32) -> Option<f64> {
        self.ticks().map(|t| t as f64 * 1000.0 / tick_rate as f64)
    }
}

/// Environment factors that change mining speed, matching vanilla.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MiningConditions {
    /// Standing on ground. Mining mid-air divides speed by 5.
    pub on_ground: bool,
    /// Eyes in water. Without Aqua Affinity divides speed by 5.
    pub in_water: bool,
    /// `haste` effect amplifier (0 == Haste I).
    pub haste: Option<u8>,
    /// `mining_fatigue` amplifier (0 == Mining Fatigue I).
    pub mining_fatigue: Option<u8>,
    /// Efficiency enchantment level.
    pub efficiency: u8,
    pub aqua_affinity: bool,
}

impl MiningConditions {
    /// Normal conditions: a player standing on solid ground.
    pub fn grounded() -> Self {
        MiningConditions {
            on_ground: true,
            ..Default::default()
        }
    }
}

/// Base destroy speed contributed by the held tool.
fn tool_speed_for(tool: Option<&ToolProps>, block: &BlockProps) -> f32 {
    match tool {
        Some(t) if t.kind == block.tool && block.tool != ToolKind::None => t.speed,
        _ => 1.0,
    }
}

/// Whether the tool satisfies `requires_correct_tool_for_drops`.
pub fn can_harvest(block: &BlockProps, tool: Option<&ToolProps>) -> bool {
    if !block.requires_tool {
        return true;
    }
    match tool {
        Some(t) => t.kind == block.tool && t.tier >= block.min_tier,
        None => false,
    }
}

/// Vanilla `Player.getDestroySpeed`.
pub fn destroy_speed(block: &BlockProps, tool: Option<&ToolProps>, cond: &MiningConditions) -> f32 {
    let mut speed = tool_speed_for(tool, block);

    // Efficiency only applies when using the correct tool kind, which the
    // `speed > 1.0` test encodes.
    if cond.efficiency > 0 && speed > 1.0 {
        let e = cond.efficiency as f32;
        speed += e * e + 1.0;
    }

    if let Some(amp) = cond.haste {
        speed *= 1.0 + (amp as f32 + 1.0) * 0.2;
    }

    if let Some(amp) = cond.mining_fatigue {
        // Amplifier 0 is "Mining Fatigue I" and multiplies speed by 0.3.
        speed *= 0.3_f32.powi((amp as i32 + 1).min(5));
    }

    if cond.in_water && !cond.aqua_affinity {
        speed /= 5.0;
    }

    if !cond.on_ground {
        speed /= 5.0;
    }

    speed
}

/// How long a block takes to break.
pub fn break_time(
    block: &BlockProps,
    tool: Option<&ToolProps>,
    cond: &MiningConditions,
) -> BreakTime {
    if block.unbreakable || block.hardness < 0.0 {
        return BreakTime::Unbreakable;
    }
    if block.hardness == 0.0 {
        return BreakTime::Instant;
    }

    let speed = destroy_speed(block, tool, cond) as f64;
    if speed <= 0.0 {
        return BreakTime::Unbreakable;
    }
    let divisor = if can_harvest(block, tool) {
        30.0
    } else {
        100.0
    };
    let per_tick = speed / block.hardness as f64 / divisor;

    if per_tick >= 1.0 {
        return BreakTime::Instant;
    }

    let ticks = (1.0 / per_tick).ceil();
    if !ticks.is_finite() || ticks > 60_000.0 {
        return BreakTime::Unbreakable;
    }
    BreakTime::Ticks(ticks as u32)
}

/// Convenience: ticks to break, or `None` if unbreakable.
pub fn break_ticks(
    block: &BlockProps,
    tool: Option<&ToolProps>,
    cond: &MiningConditions,
) -> Option<u32> {
    break_time(block, tool, cond).ticks()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{blocks, tool_props, Tier};
    use mc_types::ItemId;

    fn pick(tier: Tier, speed: f32) -> ToolProps {
        ToolProps {
            kind: ToolKind::Pickaxe,
            tier,
            speed,
        }
    }

    fn t(name: &str) -> ToolProps {
        tool_props(&ItemId::new(name)).unwrap()
    }

    // ---- These five pin the published vanilla break-time table exactly. ----

    #[test]
    fn stone_by_hand_is_7_5_seconds() {
        // 1.5 * 100 / 1 = 150 ticks
        assert_eq!(
            break_ticks(&blocks::stone(), None, &MiningConditions::grounded()),
            Some(150)
        );
    }

    #[test]
    fn stone_with_wooden_pickaxe_is_1_15_seconds() {
        // 1.5 * 30 / 2 = 22.5 -> 23 ticks
        assert_eq!(
            break_ticks(
                &blocks::stone(),
                Some(&t("wooden_pickaxe")),
                &MiningConditions::grounded()
            ),
            Some(23)
        );
    }

    #[test]
    fn stone_with_stone_pickaxe_is_0_6_seconds() {
        // 1.5 * 30 / 4 = 11.25 -> 12 ticks
        assert_eq!(
            break_ticks(
                &blocks::stone(),
                Some(&t("stone_pickaxe")),
                &MiningConditions::grounded()
            ),
            Some(12)
        );
    }

    #[test]
    fn stone_with_iron_pickaxe_is_0_4_seconds() {
        // 1.5 * 30 / 6 = 7.5 -> 8 ticks
        assert_eq!(
            break_ticks(
                &blocks::stone(),
                Some(&t("iron_pickaxe")),
                &MiningConditions::grounded()
            ),
            Some(8)
        );
    }

    #[test]
    fn stone_with_diamond_pickaxe_is_0_3_seconds() {
        // 1.5 * 30 / 8 = 5.625 -> 6 ticks
        assert_eq!(
            break_ticks(
                &blocks::stone(),
                Some(&t("diamond_pickaxe")),
                &MiningConditions::grounded()
            ),
            Some(6)
        );
    }

    #[test]
    fn iron_ore_gates_on_stone_tier() {
        let ore = blocks::iron_ore();
        // Wrong tool: 3.0 * 100 / 2 = 150 ticks. Right tool: 3.0 * 30 / 4 = 23.
        assert_eq!(
            break_ticks(
                &ore,
                Some(&t("wooden_pickaxe")),
                &MiningConditions::grounded()
            ),
            Some(150)
        );
        assert_eq!(
            break_ticks(
                &ore,
                Some(&t("stone_pickaxe")),
                &MiningConditions::grounded()
            ),
            Some(23)
        );
        assert!(!can_harvest(&ore, Some(&t("wooden_pickaxe"))));
        assert!(can_harvest(&ore, Some(&t("stone_pickaxe"))));
    }

    #[test]
    fn diamond_ore_needs_iron_tier() {
        let ore = blocks::diamond_ore();
        assert!(!can_harvest(&ore, Some(&t("stone_pickaxe"))));
        assert!(can_harvest(&ore, Some(&t("iron_pickaxe"))));
    }

    #[test]
    fn stone_requires_a_tool_to_drop() {
        // Stone does not drop by hand, but it *is* breakable (slowly).
        assert!(!can_harvest(&blocks::stone(), None));
        assert!(can_harvest(&blocks::stone(), Some(&pick(Tier::Wood, 2.0))));
    }

    #[test]
    fn tiers_are_strictly_faster_on_the_same_block() {
        let s = blocks::stone();
        let w = break_ticks(
            &s,
            Some(&t("wooden_pickaxe")),
            &MiningConditions::grounded(),
        )
        .unwrap();
        let st = break_ticks(&s, Some(&t("stone_pickaxe")), &MiningConditions::grounded()).unwrap();
        let i = break_ticks(&s, Some(&t("iron_pickaxe")), &MiningConditions::grounded()).unwrap();
        let d = break_ticks(
            &s,
            Some(&t("diamond_pickaxe")),
            &MiningConditions::grounded(),
        )
        .unwrap();
        assert!(w > st && st > i && i > d, "{w} {st} {i} {d}");
    }

    #[test]
    fn logs_take_3_seconds_by_hand() {
        // oak_log hardness 2.0, not tool-gated: 2.0 * 30 / 1 = 60 ticks
        assert_eq!(
            break_ticks(&blocks::oak_log(), None, &MiningConditions::grounded()),
            Some(60)
        );
        // and 1.5s with a wooden axe: 2.0 * 30 / 2 = 30
        let axe = ToolProps {
            kind: ToolKind::Axe,
            tier: Tier::Wood,
            speed: 2.0,
        };
        assert_eq!(
            break_ticks(
                &blocks::oak_log(),
                Some(&axe),
                &MiningConditions::grounded()
            ),
            Some(30)
        );
    }

    #[test]
    fn midair_penalty_divides_speed_by_five() {
        let d = blocks::dirt();
        assert_eq!(
            break_ticks(&d, None, &MiningConditions::grounded()),
            Some(15)
        );
        assert_eq!(
            break_ticks(
                &d,
                None,
                &MiningConditions {
                    on_ground: false,
                    ..Default::default()
                }
            ),
            Some(75)
        );
    }

    #[test]
    fn water_penalty_is_cancelled_by_aqua_affinity() {
        let s = blocks::stone();
        let p = t("stone_pickaxe");
        let dry = break_ticks(&s, Some(&p), &MiningConditions::grounded()).unwrap();
        let wet = break_ticks(
            &s,
            Some(&p),
            &MiningConditions {
                in_water: true,
                ..MiningConditions::grounded()
            },
        )
        .unwrap();
        let aqua = break_ticks(
            &s,
            Some(&p),
            &MiningConditions {
                in_water: true,
                aqua_affinity: true,
                ..MiningConditions::grounded()
            },
        )
        .unwrap();
        assert!(wet > dry, "wet {wet} vs dry {dry}");
        assert_eq!(aqua, dry);
    }

    #[test]
    fn haste_helps_and_fatigue_hurts() {
        let s = blocks::stone();
        let p = t("stone_pickaxe");
        let base = break_ticks(&s, Some(&p), &MiningConditions::grounded()).unwrap();
        let haste = break_ticks(
            &s,
            Some(&p),
            &MiningConditions {
                haste: Some(1),
                ..MiningConditions::grounded()
            },
        )
        .unwrap();
        // Mining Fatigue I (amplifier 0) must be slower, not equal.
        let fatigue = break_ticks(
            &s,
            Some(&p),
            &MiningConditions {
                mining_fatigue: Some(0),
                ..MiningConditions::grounded()
            },
        )
        .unwrap();
        assert!(haste < base, "haste {haste} vs base {base}");
        assert!(fatigue > base, "fatigue {fatigue} vs base {base}");
    }

    #[test]
    fn efficiency_only_applies_to_the_right_tool_kind() {
        let s = blocks::stone();
        let eff5 = |tool: &ToolProps| {
            break_ticks(
                &s,
                Some(tool),
                &MiningConditions {
                    efficiency: 5,
                    ..MiningConditions::grounded()
                },
            )
            .unwrap()
        };
        let plain =
            |tool: &ToolProps| break_ticks(&s, Some(tool), &MiningConditions::grounded()).unwrap();

        let pick = t("iron_pickaxe");
        assert!(eff5(&pick) < plain(&pick));

        let axe = ToolProps {
            kind: ToolKind::Axe,
            tier: Tier::Iron,
            speed: 6.0,
        };
        assert_eq!(
            eff5(&axe),
            plain(&axe),
            "efficiency must not help the wrong tool"
        );
    }

    #[test]
    fn unbreakable_and_instant_blocks() {
        assert_eq!(
            break_ticks(
                &blocks::bedrock(),
                Some(&t("diamond_pickaxe")),
                &MiningConditions::grounded()
            ),
            None
        );
        assert_eq!(
            break_time(&blocks::torch(), None, &MiningConditions::grounded()),
            BreakTime::Instant
        );
    }

    #[test]
    fn monotonic_in_hardness_for_the_same_tool_affinity() {
        let p = t("iron_pickaxe");
        let stone = break_ticks(&blocks::stone(), Some(&p), &MiningConditions::grounded()).unwrap();
        let cobble = break_ticks(
            &blocks::cobblestone(),
            Some(&p),
            &MiningConditions::grounded(),
        )
        .unwrap();
        assert!(stone < cobble, "stone {stone} should beat cobble {cobble}");
    }

    #[test]
    fn millis_converts_at_any_tick_rate() {
        assert_eq!(BreakTime::Ticks(20).millis(20), Some(1000.0));
        assert_eq!(BreakTime::Ticks(20).millis(80), Some(250.0));
    }
}
