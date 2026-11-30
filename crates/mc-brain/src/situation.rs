//! Noticing that the agent is somewhere it cannot play, and asking for help.
//!
//! The bot is built to survive and progress in **normal survival**. Servers
//! frequently put you somewhere else first: a lobby, a hub, a tutorial, a
//! skyblock island with no stone, or a creative plot. In each of those the normal
//! progression logic will grind forever against a world it cannot affect — and a
//! bot that grinds forever against a lobby is both useless and conspicuous.
//!
//! This module is the honest alternative: **notice, stop, and ask.** A `Situation`
//! is a pure judgement from [`Belief`] plus the brain's own history, so it obeys the
//! same blindness rules as everything else — it cannot peek at server internals, only
//! at what a player in that spot could see and feel.
//!
//! # What "a player could notice" means here
//!
//! Every signal below is something a human would immediately perceive:
//!
//! | Signal | Human equivalent |
//! |---|---|
//! | can't break blocks | "it says adventure mode" |
//! | no natural stone/dirt/wood anywhere seen | "this is all quartz and glass" |
//! | a wall of player-built blocks around spawn | "I'm in a box" |
//! | falling with no ground | "I'm in the void" |
//! | teleported back to the same spot | "it keeps warping me" |
//! | nothing achievable for N seconds | "I've been stuck here for a minute" |
//!
//! None of these require knowing *why*, and that matters: the bot does not need to
//! understand the server's plugin to know that it should stop and say something.

use std::fmt;

use mc_belief::{Belief, BlockPos};

/// Why the agent thinks it cannot make progress, if it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Situation {
    /// Nothing unusual: play normally.
    Normal,
    /// The agent cannot break blocks — adventure/spectator mode, or no permission.
    NoBuildPermission,
    /// Almost nothing the agent has seen is natural terrain. A hub, a creative
    /// plot, a minigame arena.
    ArtificialTerrain,
    /// The agent is falling and has not landed for long enough to be a jump.
    Void,
    /// The agent was moved somewhere else without walking there.
    Teleported,
    /// It has tried and failed to make any progress for a long time.
    Stalled,
}

impl Situation {
    /// Is this something a human should be told about?
    pub fn needs_help(&self) -> bool {
        !matches!(self, Situation::Normal)
    }

    /// A short line the adapter can put in chat or a log, phrased the way a player
    /// would ask.
    pub fn request(&self) -> Option<&'static str> {
        Some(match self {
            Situation::Normal => return None,
            Situation::NoBuildPermission => {
                "I can't break blocks here - is this adventure mode? Can someone help me get to survival?"
            }
            Situation::ArtificialTerrain => {
                "This doesn't look like normal terrain. Am I in a lobby? How do I get to the survival world?"
            }
            Situation::Void => "I'm falling into the void - can someone help?",
            Situation::Teleported => "Something keeps moving me. Where should I be?",
            Situation::Stalled => "I've been stuck for a while and can't make progress. Any tips?",
        })
    }

    /// Stable code for logs and tests.
    pub fn code(&self) -> &'static str {
        match self {
            Situation::Normal => "normal",
            Situation::NoBuildPermission => "no_build_permission",
            Situation::ArtificialTerrain => "artificial_terrain",
            Situation::Void => "void",
            Situation::Teleported => "teleported",
            Situation::Stalled => "stalled",
        }
    }
}

impl fmt::Display for Situation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

/// Thresholds. Named and public so the adapter and the tests agree on them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SituationRules {
    /// Ticks without landing before "void" is declared. 3 seconds at 20 TPS is
    /// unmistakably a fall, not a jump.
    pub void_ticks: u64,
    /// Ticks without reaching a new milestone before "stalled" is declared.
    pub stall_ticks: u64,
    /// Fraction of observed solid blocks that must be natural for the world to
    /// count as terrain rather than a build.
    pub natural_fraction: f64,
    /// How many solid blocks must be seen before the artificial test is meaningful.
    pub natural_min_samples: usize,
    /// How far a teleport must move the agent to count, in blocks.
    pub teleport_distance: f64,
}

impl Default for SituationRules {
    fn default() -> Self {
        SituationRules {
            void_ticks: 60,
            // 60 seconds at 20 TPS. A human would have asked for help long before.
            stall_ticks: 1200,
            natural_fraction: 0.35,
            natural_min_samples: 12,
            teleport_distance: 8.0,
        }
    }
}

/// Blocks that only ever come from a player or a map-maker. Seeing these is fine;
/// seeing *only* these is a lobby.
const ARTIFICIAL: &[&str] = &[
    "quartz_block",
    "smooth_quartz",
    "chiseled_quartz_block",
    "white_concrete",
    "black_concrete",
    "gray_concrete",
    "glass",
    "white_stained_glass",
    "light_blue_stained_glass",
    "barrier",
    "structure_block",
    "command_block",
    "oak_sign",
    "oak_wall_sign",
    "red_bed",
    "bookshelf",
    "sea_lantern",
    "glowstone",
    "stone_bricks",
    "smooth_stone",
    "polished_andesite",
    "end_stone",
];

/// Blocks that are natural terrain. Everything else is not evidence of terrain.
const NATURAL: &[&str] = &[
    "stone",
    "deepslate",
    "dirt",
    "grass_block",
    "sand",
    "gravel",
    "water",
    "lava",
    "bedrock",
    "coal_ore",
    "iron_ore",
    "deepslate_iron_ore",
    "diamond_ore",
    "copper_ore",
    "granite",
    "diorite",
    "andesite",
    "tuff",
    "clay",
    "oak_log",
    "birch_log",
    "spruce_log",
    "oak_leaves",
];

/// Is this block a natural-terrain block?
pub fn is_natural(path: &str) -> bool {
    NATURAL.contains(&path)
}

/// Is this block a player/map-maker block?
pub fn is_artificial(path: &str) -> bool {
    ARTIFICIAL.contains(&path)
}

/// What the brain remembers between ticks in order to judge a situation.
///
/// Deliberately tiny: a position, a tick, and two counters. It is enough to notice
/// "I haven't landed", "I keep being moved", and "I haven't achieved anything".
#[derive(Debug, Clone, PartialEq)]
pub struct SituationWatch {
    rules: SituationRules,
    last_pos: Option<BlockPos>,
    /// Tick at which the agent last had ground under it.
    airborne_since: Option<u64>,
    /// Tick of the last tick that made real progress.
    last_progress_tick: u64,
    /// Teleport count, for the "keeps moving me" case.
    teleports: u32,
}

impl Default for SituationWatch {
    fn default() -> Self {
        SituationWatch {
            rules: SituationRules::default(),
            last_pos: None,
            airborne_since: None,
            last_progress_tick: 0,
            teleports: 0,
        }
    }
}

impl SituationWatch {
    pub fn new(rules: SituationRules) -> Self {
        SituationWatch {
            rules,
            ..Default::default()
        }
    }

    pub fn rules(&self) -> &SituationRules {
        &self.rules
    }

    pub fn teleports(&self) -> u32 {
        self.teleports
    }

    /// Record that the agent achieved something (a milestone, a useful item). Resets
    /// the stall clock.
    pub fn note_progress(&mut self, tick: u64) {
        self.last_progress_tick = tick;
    }

    /// Judge the current situation. Cheap; intended to run every tick.
    pub fn evaluate(&mut self, b: &Belief) -> Situation {
        let pos = b.me.feet;

        // Player-build detection from what we have actually seen. This is a
        // perception question, so it obeys blindness: only observed blocks count.
        if let Some(s) = self.judge_terrain(b) {
            return s;
        }

        // Falling for too long.
        if b.me.on_ground {
            self.airborne_since = None;
        } else {
            let since = *self.airborne_since.get_or_insert(b.tick);
            if b.tick.saturating_sub(since) >= self.rules.void_ticks
                || (since == 0 && b.tick >= self.rules.void_ticks)
            {
                return Situation::Void;
            }
        }

        // Teleport: a large jump with no velocity to explain it. A walk cannot cross
        // eight blocks in one tick, so this is unambiguous.
        if let Some(last) = self.last_pos {
            let jumped = last.distance(&pos);
            let walked = Vec3Len(&b.me.velocity).len() + 1.0;
            if jumped > self.rules.teleport_distance && jumped > walked * 2.0 {
                self.teleports += 1;
                // One teleport is a warp into the world; repeated ones mean the server
                // keeps moving us, which is a lobby/hub behaviour.
                if self.teleports >= 2 {
                    self.last_pos = Some(pos);
                    return Situation::Teleported;
                }
            }
        }
        self.last_pos = Some(pos);

        // Permissions: the adapter can *see* that block breaking is refused.
        if b.notes
            .get("can_dig")
            .map(|v| v == "false")
            .unwrap_or(false)
        {
            return Situation::NoBuildPermission;
        }

        // Nothing achieved for a long time.
        if b.tick.saturating_sub(self.last_progress_tick) >= self.rules.stall_ticks {
            return Situation::Stalled;
        }

        Situation::Normal
    }

    /// Is the world we have seen mostly a build rather than terrain?
    fn judge_terrain(&self, b: &Belief) -> Option<Situation> {
        let mut natural = 0usize;
        let mut artificial = 0usize;
        for (_, k) in b.world.solid_positions() {
            let p = k.id.path();
            if is_natural(p) {
                natural += 1;
            } else if is_artificial(p) {
                artificial += 1;
            }
        }
        let samples = natural + artificial;
        if samples < self.rules.natural_min_samples {
            return None;
        }
        let frac = natural as f64 / samples as f64;
        if frac < self.rules.natural_fraction && artificial >= self.rules.natural_min_samples {
            return Some(Situation::ArtificialTerrain);
        }
        None
    }
}

/// Small local length helper, so this module does not depend on `mc_types` beyond
/// what `Belief` already carries.
struct Vec3Len<'a>(&'a mc_types::Vec3);

impl Vec3Len<'_> {
    fn len(&self) -> f64 {
        self.0.horizontal_length()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_types::{BlockId, Vec3};

    fn belief() -> Belief {
        let mut b = Belief::new(20);
        b.me.pos = Vec3::new(0.5, 64.0, 0.5);
        b.me.feet = BlockPos::new(0, 64, 0);
        b.me.on_ground = true;
        b
    }

    fn watch() -> SituationWatch {
        let mut w = SituationWatch::default();
        w.note_progress(0);
        w
    }

    #[test]
    fn ordinary_survival_is_normal() {
        let mut b = belief();
        for x in -4..=4 {
            for z in -4..=4 {
                b.world
                    .see_block(BlockPos::new(x, 63, z), BlockId::new("stone"), 0, false);
            }
        }
        let mut w = watch();
        assert_eq!(w.evaluate(&b), Situation::Normal);
    }

    #[test]
    fn a_quartz_and_glass_box_is_a_lobby() {
        let mut b = belief();
        // A small plinth of lobby blocks around the agent.
        for x in -3..=3 {
            for z in -3..=3 {
                b.world.see_block(
                    BlockPos::new(x, 63, z),
                    BlockId::new("smooth_quartz"),
                    0,
                    false,
                );
                b.world.see_block(
                    BlockPos::new(x, 64, z + 3),
                    BlockId::new("white_stained_glass"),
                    0,
                    true,
                );
            }
        }
        let mut w = watch();
        assert_eq!(w.evaluate(&b), Situation::ArtificialTerrain);
        assert!(w.evaluate(&b).needs_help());
    }

    #[test]
    fn a_stone_world_with_a_few_glass_accents_is_not_a_lobby() {
        let mut b = belief();
        for x in -5..=5 {
            for z in -5..=5 {
                b.world
                    .see_block(BlockPos::new(x, 63, z), BlockId::new("stone"), 0, false);
            }
        }
        b.world
            .see_block(BlockPos::new(0, 64, 0), BlockId::new("glass"), 0, false);
        let mut w = watch();
        assert_eq!(w.evaluate(&b), Situation::Normal);
    }

    #[test]
    fn adventure_mode_is_detected_from_the_note() {
        let mut b = belief();
        b.notes.insert("can_dig".into(), "false".into());
        let mut w = watch();
        assert_eq!(w.evaluate(&b), Situation::NoBuildPermission);
        assert!(w.evaluate(&b).request().unwrap().contains("adventure mode"));
    }

    #[test]
    fn falling_for_three_seconds_is_the_void() {
        let mut b = belief();
        b.me.on_ground = false;
        let mut w = watch();
        for t in 0..80 {
            b.tick = t;
            let s = w.evaluate(&b);
            if t < 60 {
                assert_ne!(s, Situation::Void, "too early at {t}");
            } else {
                assert_eq!(s, Situation::Void, "should be void by {t}");
                return;
            }
        }
        panic!("never detected the void");
    }

    #[test]
    fn a_normal_jump_is_not_the_void() {
        let mut b = belief();
        b.me.on_ground = false;
        let mut w = watch();
        for t in 0..20 {
            b.tick = t;
            assert_eq!(w.evaluate(&b), Situation::Normal);
        }
        b.me.on_ground = true;
        b.tick = 21;
        assert_eq!(w.evaluate(&b), Situation::Normal);
    }

    #[test]
    fn repeated_teleports_are_detected() {
        let mut b = belief();
        let mut w = watch();
        w.evaluate(&b);
        // Two big jumps in a row, not explained by velocity.
        b.me.feet = BlockPos::new(40, 64, 40);
        b.me.pos = Vec3::new(40.5, 64.0, 40.5);
        b.tick = 1;
        assert_eq!(w.evaluate(&b), Situation::Normal, "one warp is fine");
        b.me.feet = BlockPos::new(-40, 64, -40);
        b.me.pos = Vec3::new(-40.5, 64.0, -40.5);
        b.tick = 2;
        assert_eq!(w.evaluate(&b), Situation::Teleported);
    }

    #[test]
    fn walking_quickly_is_not_a_teleport() {
        let mut b = belief();
        b.me.velocity = Vec3::new(0.2, 0.0, 0.2);
        let mut w = watch();
        for i in 0..20 {
            b.tick = i;
            b.me.feet = BlockPos::new(i as i32 / 5, 64, 0);
            b.me.pos = Vec3::new((i as f64 / 5.0) + 0.5, 64.0, 0.5);
            assert_eq!(w.evaluate(&b), Situation::Normal, "at {i}");
        }
    }

    #[test]
    fn a_long_stall_is_detected_and_progress_clears_it() {
        let mut b = belief();
        let mut w = watch();
        b.tick = 10;
        assert_eq!(w.evaluate(&b), Situation::Normal);
        b.tick = 1210;
        assert_eq!(w.evaluate(&b), Situation::Stalled);
        // Achieving something resets the clock.
        w.note_progress(b.tick);
        assert_eq!(w.evaluate(&b), Situation::Normal);
    }

    #[test]
    fn stall_threshold_is_a_minute_at_vanilla_speed() {
        let r = SituationRules::default();
        assert_eq!(r.stall_ticks, 1200);
        assert_eq!(r.stall_ticks / 20, 60, "one minute at 20 TPS");
        assert_eq!(r.void_ticks / 20, 3, "three seconds");
    }

    #[test]
    fn too_few_samples_is_never_a_lobby() {
        // A newly spawned agent has seen almost nothing; calling that a lobby would
        // make every join ask for help.
        let mut b = belief();
        b.world.see_block(
            BlockPos::new(0, 63, 0),
            BlockId::new("smooth_quartz"),
            0,
            false,
        );
        let mut w = watch();
        assert_eq!(w.evaluate(&b), Situation::Normal);
    }

    #[test]
    fn every_help_request_is_a_sentence_not_a_code() {
        for s in [
            Situation::NoBuildPermission,
            Situation::ArtificialTerrain,
            Situation::Void,
            Situation::Teleported,
            Situation::Stalled,
        ] {
            let req = s.request().expect("needs help");
            assert!(req.len() > 20, "{s}: {req}");
            assert!(req.contains(' ') && !req.contains('_'), "{s}: {req}");
            assert!(s.needs_help());
        }
        assert!(Situation::Normal.request().is_none());
        assert!(!Situation::Normal.needs_help());
    }

    #[test]
    fn situation_codes_are_distinct() {
        let all = [
            Situation::Normal,
            Situation::NoBuildPermission,
            Situation::ArtificialTerrain,
            Situation::Void,
            Situation::Teleported,
            Situation::Stalled,
        ];
        let mut codes: Vec<&str> = all.iter().map(|s| s.code()).collect();
        let n = codes.len();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), n);
    }
}
