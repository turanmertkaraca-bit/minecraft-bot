//! `mc-brain` — the decision layer. Blind by construction.
//!
//! The only thing this crate may inspect is a [`Belief`]. Its dependency list is
//! `mc-types`, `mc-knowledge` and `mc-belief`; it cannot name `WorldView`, the
//! Azalea client, or the network. An omniscient planner is therefore a **compile
//! error**, not a code-review miss.
//!
//! # Shape of a decision
//!
//! `decide` runs three stages, in order:
//!
//! 1. **Reflexes** — pre-empt everything (see [`reflex`]).
//! 2. **In-flight intent** — finish what we started, unless it has clearly expired
//!    (the cheap half of the livelock guard).
//! 3. **Progression** — the next thing on the iron-armour chain.
//!
//! `decide` is a pure function of `Belief` apart from the in-flight record, which
//! is what the determinism and blindness tests rely on.
//!
//! # `approach_or_dig` is not optional
//!
//! The single most expensive bug in the first build: the brain picked the nearest
//! known log and issued a `Dig` regardless of distance. At 4.64 blocks the body's
//! reach check refused it, the brain re-chose the same log, and the run collected
//! **300+ identical "out of reach" violations** (FINDINGS #4). Every dig decision
//! therefore goes through [`Brain::approach_or_dig`]: dig if already in reach,
//! otherwise walk to a block adjacent to the target.

pub mod intent;
pub mod progression;
pub mod reflex;
pub mod situation;

use mc_belief::{Belief, BlockPos};
use mc_knowledge::Planner;
use mc_types::{BlockId, ItemId};

pub use intent::Intent;
pub use progression::{current_milestone, Holdings, Milestone, LOGS};
pub use reflex::Reflex;
pub use situation::{Situation, SituationRules, SituationWatch};

use crate::reflex::evaluate as evaluate_reflex;

/// Reach copy of `mc-conformance::REACH_SURVIVAL`.
///
/// Duplicated deliberately: `mc-brain` must not depend on `mc-conformance`
/// (which depends on knowledge about the *server's* rules, not the agent's
/// judgement), and 4.5 is a vanilla constant, not a policy knob. The two are
/// asserted equal by a test in `mc-body`, which sees both crates.
pub const REACH: f64 = 4.5;

/// The brain's answer for one tick.
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    pub intent: Intent,
    /// Why, in words. Goes into the trace; must be stable for determinism.
    pub reason: String,
    /// The milestone the agent believes it is on.
    pub milestone: Milestone,
}

impl Decision {
    fn new(intent: Intent, reason: impl Into<String>, milestone: Milestone) -> Self {
        Decision {
            intent,
            reason: reason.into(),
            milestone,
        }
    }
}

/// An intent the body is currently executing.
#[derive(Debug, Clone, PartialEq)]
struct InFlight {
    intent: Intent,
    started_tick: u64,
    /// Generous cap; expiry only exists to break a livelock.
    expire_at: u64,
    /// Count how many times this same intent has been re-issued without progress.
    attempts: u32,
}

/// The decision layer's memory. Everything else lives in `Belief`.
#[derive(Debug, Clone)]
pub struct Brain {
    planner: Planner,
    in_flight: Option<InFlight>,
    /// Consecutive refusals of the *same* intent; after a few, force a change.
    refusals: u32,
    last_failed: Option<Intent>,
    /// The server's Minecraft release, so mining depth matches its ore generation.
    /// Defaults to `Latest`.
    pub version: mc_knowledge::Version,
    /// Once the agent has stood in stone, it is in the ore band. From then on
    /// "descend" is never the right move for iron — coverage is. This is a latch:
    /// losing it mid-band is what made the agent sink to the world floor.
    reached_band: bool,
    /// Watches for "I am somewhere I cannot play" (lobby, adventure, void, stall).
    pub situation: SituationWatch,
}

impl Default for Brain {
    fn default() -> Self {
        Self::new()
    }
}

impl Brain {
    pub fn new() -> Self {
        Brain {
            planner: Planner::default(),
            in_flight: None,
            refusals: 0,
            version: mc_knowledge::Version::Latest,
            reached_band: false,
            situation: SituationWatch::default(),
            last_failed: None,
        }
    }

    /// Play as a specific release.
    pub fn with_version(mut self, version: mc_knowledge::Version) -> Self {
        self.version = version;
        self
    }

    pub fn planner(&self) -> &Planner {
        &self.planner
    }

    pub fn current_intent(&self) -> Option<&Intent> {
        self.in_flight.as_ref().map(|f| &f.intent)
    }

    /// Record that something was achieved, resetting the stall clock.
    pub fn note_progress(&mut self, tick: u64) {
        self.situation.note_progress(tick);
    }

    /// The body finished the current intent.
    pub fn on_intent_done(&mut self) {
        self.in_flight = None;
        self.refusals = 0;
        self.last_failed = None;
    }

    /// The body refused or failed the current intent.
    ///
    /// The refusal counter is the third line of defence against FINDINGS #4: if
    /// the same intent is refused repeatedly, stop retrying it and let the next
    /// decision change tactic.
    pub fn on_intent_failed(&mut self) {
        self.refusals += 1;
        if let Some(f) = &self.in_flight {
            self.last_failed = Some(f.intent.clone());
        }
        self.in_flight = None;
    }

    /// Decide what to do this tick.
    pub fn decide(&mut self, b: &Belief) -> Decision {
        let milestone = current_milestone(&Holdings::read(b));
        // Latch "we are in the ore band" the first time we stand on stone.
        if !self.reached_band
            && (-2..=0).any(|dy| {
                b.block_at(&b.me.feet.offset(0, dy, 0))
                    .map(|id| matches!(id.path(), "stone" | "iron_ore" | "coal_ore" | "deepslate"))
                    .unwrap_or(false)
            })
        {
            self.reached_band = true;
        }
        // After repeated failures, never re-issue the exact intent that failed.
        let banned = if self.refusals >= 3 {
            self.last_failed.clone()
        } else {
            None
        };

        // 0. Am I even able to play here? A lobby, adventure mode, the void, or a
        //    long stall all pre-empt everything: grinding against a world the agent
        //    cannot affect is useless and conspicuous. Ask instead.
        let situation = self.situation.evaluate(b);
        if situation.needs_help() {
            let reason = situation.request().unwrap_or("I need help").to_string();
            self.in_flight = None;
            return Decision::new(
                Intent::AwaitHuman { reason },
                format!("situation: {situation}"),
                milestone,
            );
        }

        // 1. Reflexes pre-empt everything.
        if let Some(r) = evaluate_reflex(b) {
            let (intent, reason) = self.reflex_intent(b, r);
            // Do **not** clear the in-flight intent unconditionally. A reflex action
            // that takes several ticks (Eat is 32) was being restarted every tick,
            // so it never completed and the agent chewed forever without gaining
            // food. Only a *change* of intent cancels what is running.
            if self.in_flight.as_ref().map(|f| &f.intent) != Some(&intent) {
                self.in_flight = None;
            }
            return Decision::new(intent, reason, milestone);
        }

        // 2. Keep doing what we are doing, unless it has plainly expired.
        if let Some(f) = &self.in_flight {
            let expired = b.tick > f.expire_at;
            // A refused intent that keeps being re-chosen is a livelock: force a
            // different decision once it has been refused a few times.
            let stuck_repeating = self.refusals >= 3;
            if !expired && !stuck_repeating {
                return Decision::new(f.intent.clone(), "continue", milestone);
            }
            self.in_flight = None;
        }

        // 3. Progress the chain.
        //
        // `refusals` is deliberately **not** reset here. The livelock guard is
        // "we have failed several times in a row", and resetting it on every fresh
        // decision (which is exactly what a refused intent causes) meant it never
        // accumulated and the agent retried the same impossible target forever.
        // Only `on_intent_done` clears it.
        let mut decision = self.progress(b, milestone);
        if banned.as_ref() == Some(&decision.intent) {
            // The same target keeps failing. Do something structurally different:
            // reposition, which changes reach and the visible faces.
            decision = Decision::new(
                Intent::GoTo {
                    target: b.me.feet.offset(1, 0, 1),
                },
                "repeated refusals: reposition",
                milestone,
            );
        }
        let expiry = b.tick + decision.intent.estimated_ticks(b.tick_rate.max(1)) as u64 * 3 + 40;
        self.in_flight = Some(InFlight {
            intent: decision.intent.clone(),
            started_tick: b.tick,
            expire_at: expiry,
            attempts: 1,
        });
        decision
    }

    // ---------------------------------------------------------------- reflexes

    fn reflex_intent(&self, b: &Belief, r: Reflex) -> (Intent, String) {
        match r {
            Reflex::EscapeLava => {
                // Move to the nearest known open cell that is not lava-adjacent.
                let safe = self
                    .find_escape_cell(b)
                    .unwrap_or(b.me.feet.offset(0, 1, 0));
                (
                    Intent::GoTo { target: safe },
                    "reflex: lava — get out".into(),
                )
            }
            Reflex::FleeCreeper { from } => (
                Intent::Flee { from },
                "reflex: creeper in blast range".into(),
            ),
            Reflex::Surface => (
                Intent::GoTo {
                    target: b.me.feet.offset(0, 1, 0),
                },
                "reflex: drowning — surface".into(),
            ),
            Reflex::Eat | Reflex::EatUrgent => (Intent::Eat, "reflex: hunger".into()),
            Reflex::FightOrFlee { entity_id } => {
                if reflex::is_armed(b) {
                    (
                        Intent::Attack { entity_id },
                        "reflex: hostile in melee — fight".into(),
                    )
                } else {
                    let from = b
                        .entities
                        .visible
                        .iter()
                        .find(|e| e.id == entity_id)
                        .map(|e| BlockPos::from_vec(e.pos))
                        .unwrap_or(b.me.feet);
                    (
                        Intent::Flee { from },
                        "reflex: hostile in melee — unarmed, flee".into(),
                    )
                }
            }
            Reflex::TakeCover { from } => (
                Intent::Flee { from },
                "reflex: ranged threat — take cover".into(),
            ),
            Reflex::Nightfall => (Intent::Retreat, "reflex: nightfall — get indoors".into()),
        }
    }

    /// Nearest known open cell that has solid ground beneath it.
    fn find_escape_cell(&self, b: &Belief) -> Option<BlockPos> {
        let from = b.me.feet;
        b.world
            .open_positions()
            .filter(|p| {
                let below = p.below();
                b.world
                    .get(&below)
                    .map(|k| mc_knowledge::block_props(&k.id).solid)
                    .unwrap_or(false)
                    && !b.block_at(p).map(|id| id.path() == "lava").unwrap_or(false)
            })
            .min_by_key(|p| p.manhattan(&from))
            .copied()
    }

    // ------------------------------------------------------------- progression

    fn progress(&mut self, b: &Belief, m: Milestone) -> Decision {
        if let Some(d) = self.progress_inner(b, m) {
            return d;
        }
        // Nothing achievable: explore, which is also what a player does.
        Decision::new(Intent::Explore, "nothing known to do — explore", m)
    }

    fn progress_inner(&mut self, b: &Belief, m: Milestone) -> Option<Decision> {
        let h = Holdings::read(b);
        match m {
            Milestone::GetWood => self
                .approach_or_dig(b, LOGS, "chop wood", m)
                .or_else(|| Some(Decision::new(Intent::Explore, "no wood known — explore", m))),

            Milestone::BasicCrafting => {
                // Craft in the order a player would: logs -> planks -> sticks ->
                // table. Each step has a *budget*, not "convert everything", or the
                // agent mills all its wood into planks and has no table.
                if h.logs > 0 {
                    return Some(Decision::new(
                        Intent::Craft {
                            recipe: "planks_from_log".into(),
                            times: h.logs,
                        },
                        "craft planks from logs",
                        m,
                    ));
                }
                // A table needs 4 planks; sticks need 2 planks for 4 sticks.
                if !h.has_table && !h.table_item && h.planks >= 4 {
                    return Some(Decision::new(
                        Intent::Craft {
                            recipe: "crafting_table".into(),
                            times: 1,
                        },
                        "craft table",
                        m,
                    ));
                }
                if h.planks >= 2 && h.sticks < 4 {
                    return Some(Decision::new(
                        Intent::Craft {
                            recipe: "stick_from_planks".into(),
                            times: 1,
                        },
                        "craft sticks",
                        m,
                    ));
                }
                if h.table_item && !h.table_placed {
                    return Some(self.place_station(b, "crafting_table", m));
                }
                if h.has_table {
                    // Nothing left to do in this milestone; fall through so the chain
                    // can advance. Handled by `current_milestone`, but be explicit.
                    return None;
                }
                // Not enough planks: get more wood.
                self.approach_or_dig(b, LOGS, "more wood for a table", m)
                    .or_else(|| self.climb_toward_surface(b, m))
                    .or_else(|| Some(Decision::new(Intent::Explore, "need wood — explore", m)))
            }

            Milestone::WoodenPickaxe => {
                if !h.table_placed && !h.table_item {
                    return Some(Decision::new(
                        Intent::Idle { ticks: 2 },
                        "need a table first",
                        m,
                    ));
                }
                if h.table_item && !h.table_placed {
                    return Some(self.place_station(b, "crafting_table", m));
                }
                if self.can_afford(b, "wooden_pickaxe", 1) {
                    return Some(Decision::new(
                        Intent::Craft {
                            recipe: "wooden_pickaxe".into(),
                            times: 1,
                        },
                        "craft wooden pickaxe",
                        m,
                    ));
                }
                self.or_gather(b, "wooden_pickaxe", "wooden pickaxe", m)
            }

            Milestone::GetStone => {
                // Bank wood before going underground: the iron tier needs sticks,
                // and climbing back up is far more expensive than cutting more wood.
                if self.needs_supplies(b) {
                    if let Some(d) = self.restock(b, m) {
                        return Some(d);
                    }
                }
                // Everything below goes through `gather_stone`, which knows how to
                // stop descending once it is in the band and how to find rock that
                // is actually in reach.
                if self.needs_supplies(b) {
                    if let Some(d) = self.restock(b, m) {
                        return Some(d);
                    }
                }
                if let Some(d) = self.gather_stone(b, 3, "mine stone", m) {
                    return Some(d);
                }
                Some(Decision::new(
                    Intent::Explore,
                    "no stone known — explore",
                    m,
                ))
            }

            Milestone::StoneTools => {
                let want = if !h.stone_pickaxe {
                    "stone_pickaxe"
                } else if !h.stone_axe {
                    "stone_axe"
                } else {
                    "stone_sword"
                };
                if self.can_afford(b, want, 1) {
                    return Some(Decision::new(
                        Intent::Craft {
                            recipe: want.into(),
                            times: 1,
                        },
                        format!("craft {want}"),
                        m,
                    ));
                }
                // Only gather while actually short of the recipe's needs. Without
                // this the agent mined cobble forever because "gather stone" always
                // looked like progress.
                let need = self.recipe_cobble_need(want);
                if h.cobblestone < need {
                    return self.gather_stone(b, need, "stone tools", m);
                }
                // We have the cobble but not the sticks/planks: craft those.
                if h.sticks < 2 && h.planks > 0 {
                    return Some(Decision::new(
                        Intent::Craft {
                            recipe: "stick_from_planks".into(),
                            times: 1,
                        },
                        "craft sticks for tools",
                        m,
                    ));
                }
                None
            }

            Milestone::Furnace => {
                if h.has_furnace && h.furnace_placed {
                    return None;
                }
                if !h.furnace_item && !h.furnace_placed {
                    if self.can_afford(b, "furnace", 1) {
                        return Some(Decision::new(
                            Intent::Craft {
                                recipe: "furnace".into(),
                                times: 1,
                            },
                            "craft furnace",
                            m,
                        ));
                    }
                    return self
                        .gather_stone(b, 8, "mine cobblestone for a furnace", m)
                        .or_else(|| Some(Decision::new(Intent::Explore, "need cobblestone", m)));
                }
                // Hold it: put it down. If nowhere is legal right here, dig a little
                // room rather than standing around.
                match self.find_place_spot(b) {
                    Some(target) => Some(Decision::new(
                        Intent::Place {
                            target,
                            item: ItemId::new("furnace"),
                        },
                        "place furnace",
                        m,
                    )),
                    None => self
                        .dig_for(b, &["stone"], 2, "clear room for a furnace", m)
                        .or_else(|| {
                            Some(Decision::new(Intent::Explore, "need room for a furnace", m))
                        }),
                }
            }

            Milestone::RawIron => {
                if self.needs_supplies(b) && !self.reached_band {
                    if let Some(d) = self.restock(b, m) {
                        return Some(d);
                    }
                }
                // 1. Anything already visible and in reach: take it.
                if let Some(d) =
                    self.approach_or_dig(b, &["iron_ore", "deepslate_iron_ore"], "mine iron", m)
                {
                    return Some(d);
                }
                // 2. Anything exposed around the shaft.
                if let Some(d) =
                    self.scan_exposed(b, &["iron_ore", "deepslate_iron_ore"], "exposed iron", m)
                {
                    return Some(d);
                }
                // Anywhere the agent already knows iron is: go to it. This is the
                // same `approach_or_dig` contract, and it beats blind tunnelling
                // whenever a vein has *already* been seen.
                if let Some(d) = self.approach_or_dig(
                    b,
                    &["iron_ore", "deepslate_iron_ore"],
                    "reach known iron",
                    m,
                ) {
                    return Some(d);
                }
                // 3. Branch-mine at the ore level. This is a small state machine:
                //    dig forward, step forward, and when the lane ends shift one
                //    block sideways and come back. That is what covers a level; a
                //    single heading only ever sees one line of blocks.
                // In stone we are in the band: sweep, never sink. `dig_down` is only
                // for reaching the band in the first place.
                // Standing on stone means we are in the band. `feet` itself is the
                // air cell the body occupies; the interesting cell is the one below.
                let in_stone = (-3..=0).any(|dy| {
                    b.block_at(&b.me.feet.offset(0, dy, 0))
                        .map(|id| {
                            matches!(id.path(), "stone" | "iron_ore" | "coal_ore" | "deepslate")
                        })
                        .unwrap_or(false)
                });
                if in_stone || self.reached_band {
                    // Sweep. If branch mining cannot find an unseen face to open,
                    // *walk* somewhere unseen rather than sinking: at this point the
                    // agent is in the ore band and depth is not the problem,
                    // coverage is. Digging here is what used to walk it to y=0.
                    self.branch_mine(b, m).or_else(|| {
                        Some(Decision::new(Intent::Explore, "sweep the band for iron", m))
                    })
                } else {
                    self.dig_down(b, "dig down to iron", m)
                        .or_else(|| self.branch_mine(b, m))
                }
            }

            Milestone::IronIngots => {
                if h.raw_iron > 0 && h.furnace_placed {
                    return Some(Decision::new(
                        Intent::Smelt {
                            recipe: "iron_ingot_from_raw".into(),
                            count: h.raw_iron,
                        },
                        "smelt raw iron",
                        m,
                    ));
                }
                if h.raw_iron > 0 {
                    // A furnace needs 8 cobblestone.
                    return self
                        .approach_or_dig(b, &["stone"], "mine cobblestone for a furnace", m)
                        .or_else(|| Some(Decision::new(Intent::Explore, "need a furnace", m)));
                }
                None
            }

            Milestone::IronPickaxe => {
                if self.can_afford(b, "iron_pickaxe", 1) {
                    return Some(Decision::new(
                        Intent::Craft {
                            recipe: "iron_pickaxe".into(),
                            times: 1,
                        },
                        "craft iron pickaxe",
                        m,
                    ));
                }
                self.or_gather(b, "iron_pickaxe", "iron pickaxe", m)
            }

            Milestone::IronArmor => {
                let missing = progression::missing_armor(&h, b);
                let next = missing.first()?;
                if self.can_afford(b, next, 1) {
                    return Some(Decision::new(
                        Intent::Craft {
                            recipe: next.to_string(),
                            times: 1,
                        },
                        format!("craft {next}"),
                        m,
                    ));
                }
                self.or_gather(b, next, "armour", m)
            }

            Milestone::Endless => self.endless(b, m),
        }
    }

    /// `Endless`: keep a surplus of essentials, spend the rest of the time
    /// collecting and expanding.
    fn endless(&mut self, b: &Belief, m: Milestone) -> Option<Decision> {
        let h = Holdings::read(b);
        // Keep coal and wood topped up first; they gate torches and charcoal.
        for (item, target) in progression::ENDLESS_TARGETS {
            let have = b.inventory.count(&ItemId::new(*item));
            if have >= *target {
                continue;
            }
            let ids: Vec<&str> = match *item {
                "oak_log" => LOGS.to_vec(),
                "cobblestone" => vec!["stone"],
                "coal" => vec!["coal_ore"],
                "iron_ingot" => {
                    return self.approach_or_dig(
                        b,
                        &["iron_ore", "deepslate_iron_ore"],
                        "endless: iron",
                        m,
                    )
                }
                _ => continue,
            };
            if let Some(d) = self.approach_or_dig(b, &ids, &format!("endless: top up {item}"), m) {
                return Some(d);
            }
        }
        let _ = h;
        Some(Decision::new(
            Intent::Explore,
            "endless: explore and expand",
            m,
        ))
    }

    /// Walk to a block adjacent to a station item, then place it.
    fn place_station(&self, b: &Belief, item: &str, m: Milestone) -> Decision {
        let spot = self.find_place_spot(b);
        match spot {
            Some(target) => Decision::new(
                Intent::Place {
                    target,
                    item: ItemId::new(item),
                },
                format!("place {item}"),
                m,
            ),
            None => Decision::new(
                Intent::GoTo {
                    target: b.me.feet.offset(2, 0, 0),
                },
                "no place spot — reposition",
                m,
            ),
        }
    }

    /// A cell where a block can legally go: in reach, known open, not inside the
    /// player, with a known solid neighbour to attach to.
    pub fn find_place_spot(&self, b: &Belief) -> Option<BlockPos> {
        let eye = b.me.eye_pos();
        b.world
            .open_positions()
            .filter(|p| eye.distance_to(p.center()) <= REACH)
            .filter(|p| !self.intersects_player(b, p))
            .filter(|p| self.has_support(b, p))
            .filter(|p| {
                // Prefer a spot the agent can stand next to, and that is not the
                // cell it is standing in.
                **p != b.me.feet
            })
            .min_by_key(|p| p.manhattan(&b.me.feet))
            .copied()
    }

    fn has_support(&self, b: &Belief, pos: &BlockPos) -> bool {
        pos.neighbours6().iter().any(|n| {
            b.world
                .get(n)
                .map(|k| !b.world.is_open(n) && mc_knowledge::block_props(&k.id).support)
                .unwrap_or(false)
        })
    }

    fn intersects_player(&self, b: &Belief, pos: &BlockPos) -> bool {
        let min = |p: f64| p;
        let (bx, by, bz) = (min(pos.x as f64), min(pos.y as f64), min(pos.z as f64));
        let (px, py, pz) = (b.me.pos.x, b.me.pos.y, b.me.pos.z);
        let half = 0.3;
        bx < px + half
            && bx + 1.0 > px - half
            && by < py + 1.8
            && by + 1.0 > py
            && bz < pz + half
            && bz + 1.0 > pz - half
    }

    /// Are we in the stone band yet?
    ///
    /// This is a question about *observation*, not a table: the agent is in the band
    /// when it is standing in or on stone it has seen. A static `preferred_mine_y`
    /// cannot answer it, because how much dirt is above the stone is a property of
    /// the world, not the version — and answering it from the table is what made the
    /// agent stop in dirt (nothing to mine) or sink past the ore (nothing left).
    fn at_mine_level(&self, b: &Belief) -> bool {
        if self.reached_band {
            return true;
        }
        // "In stone" means stone at the feet, immediately below, or within a couple
        // of blocks of the column — where a branch mine would be working.
        (-3..=1).any(|dy| {
            b.block_at(&b.me.feet.offset(0, dy, 0))
                .map(|id| matches!(id.path(), "stone" | "iron_ore" | "coal_ore" | "deepslate"))
                .unwrap_or(false)
        })
    }

    /// The deepest the agent is willing to go, from the version and the surface.
    ///
    /// A *safety limit*, not a target. Descending stops when stone is reached; this
    /// only stops the agent from tunnelling to bedrock if something goes wrong.
    fn max_depth(&self, b: &Belief) -> Option<i32> {
        let surface = b
            .notes
            .get("surface_y")
            .and_then(|s| s.parse::<i32>().ok())?;
        Some(self.version.preferred_mine_y(surface) - 12)
    }

    /// Break the block immediately beneath the feet, if it is known and breakable.
    ///
    /// This is the simplest reliable way down: the block underfoot is almost always
    /// observed (the agent stands on it) and removing it steps the agent one block
    /// deeper, exposing the next one.
    fn dig_the_floor(&self, b: &Belief, verb: &str, m: Milestone) -> Option<Decision> {
        if self.at_mine_level(b) {
            return None;
        }
        if let Some(floor) = self.max_depth(b) {
            if b.me.feet.y <= floor {
                return None;
            }
        }
        let below = b.me.feet.below();
        let id = b.block_at(&below)?;
        if b.world.is_open(&below) || mc_knowledge::block_props(id).unbreakable {
            return None;
        }
        if let Some(d) = self.ensure_tool(b, &below, m) {
            return Some(d);
        }
        Some(Decision::new(
            Intent::Dig { target: below },
            format!("{verb} at {below}"),
            m,
        ))
    }

    /// Gather cobblestone without descending past the mine level.
    ///
    /// Every "get more cobblestone" path funnels through here. Before this, the
    /// furnace step happily dug the agent from y=3 to y=1 and out of the ore band,
    /// which is why iron was never reachable.
    fn gather_stone(
        &mut self,
        b: &Belief,
        want: u32,
        verb: &str,
        m: Milestone,
    ) -> Option<Decision> {
        if b.inventory.count(&ItemId::new("cobblestone")) >= want {
            return None;
        }
        // 1. Stone already visible and reachable: just mine it.
        if let Some(d) = self.approach_or_dig(b, &["stone"], verb, m) {
            if matches!(d.intent, Intent::Dig { .. }) || !self.at_mine_level(b) {
                return Some(d);
            }
        }
        if let Some(d) = self.scan_exposed(b, &["stone"], verb, m) {
            return Some(d);
        }
        // Anything rock-like at the band will do, not just the block literally named
        // "stone": a vein-heavy layer is mostly ore, and refusing to touch it strands
        // the agent one cobble short of its pickaxe.
        if let Some(d) = self.scan_exposed(
            b,
            &[
                "stone",
                "iron_ore",
                "deepslate_iron_ore",
                "coal_ore",
                "deepslate",
            ],
            verb,
            m,
        ) {
            return Some(d);
        }
        // 2. At the mine level: open a face beside us instead of going deeper.
        if self.at_mine_level(b) {
            if let Some(d) = self.branch_mine(b, m) {
                return Some(d);
            }
        }
        // 3. Not deep enough yet: go down one.
        self.dig_the_floor(b, verb, m)
    }

    /// Get back to the surface when we need to (wood, shelter).
    ///
    /// The agent has no ladder, so the honest move is a staircase upward through
    /// stone it has already seen — which is also how a player gets out of a mine.
    /// Without this, needing wood underground strands it in the tunnel forever.
    fn climb_toward_surface(&self, b: &Belief, m: Milestone) -> Option<Decision> {
        let feet = b.me.feet;
        let surface = b
            .notes
            .get("surface_y")
            .and_then(|s| s.parse::<i32>().ok())?;
        if feet.y >= surface - 1 {
            return None;
        }
        // A cell one block up and one across: break the two cells above it, then
        // step up. Keep it to known or clearly solid rock so no x-ray happens.
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let up = feet.offset(dx, 1, dz);
            let head = up.above();
            let up_known = b.block_at(&up).is_some();
            let blocked = b
                .block_at(&up)
                .map(|id| !b.world.is_open(&up) && !mc_knowledge::block_props(id).unbreakable)
                .unwrap_or(false);
            if up_known && blocked {
                return Some(Decision::new(
                    Intent::Dig { target: up },
                    format!("climb: break {up} to head up"),
                    m,
                ));
            }
            if up_known
                && b.world.is_open(&up)
                && b.block_at(&head)
                    .map(|id| !b.world.is_open(&head) && !mc_knowledge::block_props(id).unbreakable)
                    .unwrap_or(false)
            {
                return Some(Decision::new(
                    Intent::Dig { target: head },
                    format!("climb: clear {head}"),
                    m,
                ));
            }
            if b.world.is_open(&up) && b.world.is_open(&head) {
                return Some(Decision::new(
                    Intent::GoTo { target: up },
                    format!("climb: step up to {up}"),
                    m,
                ));
            }
        }
        // No staircase available here: back the way we came.
        let back = feet.offset(0, 1, 0);
        Some(Decision::new(
            Intent::GoTo { target: back },
            "climb: head back up",
            m,
        ))
    }

    /// Mine `ids` until the agent holds at least `want` of the resulting item.
    ///
    /// `approach_or_dig` alone has no notion of "enough": it returns a dig every
    /// time a target is visible, so a caller that never checks a budget mines
    /// forever.
    fn dig_for(
        &self,
        b: &Belief,
        ids: &[&str],
        want: u32,
        verb: &str,
        m: Milestone,
    ) -> Option<Decision> {
        let held: u32 = ids
            .iter()
            .map(|i| b.inventory.count(&ItemId::new(*i)))
            .sum();
        // Stone drops cobblestone, so "stone" is budgeted against cobblestone.
        let budget_item = ids
            .iter()
            .find(|i| **i == "stone")
            .map(|_| "cobblestone")
            .unwrap_or_else(|| ids.first().copied().unwrap_or(""));
        let have = b.inventory.count(&ItemId::new(budget_item));
        if have >= want {
            return None;
        }
        let _ = held;
        self.approach_or_dig(b, ids, verb, m)
    }

    /// How much cobblestone a recipe wants, so gathering can stop.
    fn recipe_cobble_need(&self, recipe_id: &str) -> u32 {
        self.planner
            .recipe(recipe_id)
            .map(|r| {
                r.inputs
                    .iter()
                    .filter(|i| i.options().iter().any(|o| *o == "cobblestone"))
                    .map(|i| i.count())
                    .sum()
            })
            .unwrap_or(3)
    }

    /// Branch-mine by walking to *unexplored* cells at the current level.
    ///
    /// A fixed heading with periodic lane shifts only ever sweeps a thin strip; the
    /// agent kept circling the same few blocks. What actually covers a level is
    /// choosing the nearest cell the agent has never seen and driving toward it,
    /// digging whatever blocks the way. That is both simpler and closer to what a
    /// player does when they are looking for something.
    fn branch_mine(&mut self, b: &Belief, m: Milestone) -> Option<Decision> {
        let feet = b.me.feet;
        let eye = b.me.eye_pos();

        // 1. An unseen cell touching known-open space at our level: open it. This is
        //    the frontier of a tunnel.
        if let Some(target) = self.next_frontier_at_level(b) {
            if target.manhattan(&feet) <= 1 {
                if let Some(id) = b.block_at(&target) {
                    if !mc_knowledge::block_props(id).unbreakable
                        && eye.distance_to(target.center()) <= REACH
                        && target.neighbours6().iter().any(|n| b.world.is_open(n))
                    {
                        return Some(Decision::new(
                            Intent::Dig { target },
                            format!("prospect: break into unseen rock at {target}"),
                            m,
                        ));
                    }
                }
            }
        }

        // 2. No frontier here: walk to the nearest *known stone* and mine into it.
        //    This is what actually finds a distant vein: the agent must travel to the
        //    rock face, not stand in the tunnel it has already hollowed out.
        if let Some(target) = self.nearest_known_stone(b) {
            if eye.distance_to(target.center()) <= REACH {
                return Some(Decision::new(
                    Intent::Dig { target },
                    format!("prospect: mine into stone at {target}"),
                    m,
                ));
            }
            let goal = self.walk_toward(b, target);
            if goal != feet {
                return Some(Decision::new(
                    Intent::GoTo { target: goal },
                    format!("prospect: travel to stone at {target}"),
                    m,
                ));
            }
        }

        // 3. Nothing at this level at all: fall back to the old frontier walk.
        if let Some(target) = self.next_frontier_at_level(b) {
            if target.manhattan(&feet) <= 1 {
                // Adjacent unknown: dig straight into it.
                if let Some(id) = b.block_at(&target) {
                    if mc_knowledge::block_props(id).unbreakable {
                        return None;
                    }
                    if eye.distance_to(target.center()) <= REACH
                        && target.neighbours6().iter().any(|n| b.world.is_open(n))
                    {
                        return Some(Decision::new(
                            Intent::Dig { target },
                            format!("prospect: break into unseen rock at {target}"),
                            m,
                        ));
                    }
                }
            }
            let step = self.step_toward_level(b, feet, target);
            if step != feet {
                return Some(Decision::new(
                    Intent::GoTo { target: step },
                    format!("prospect: head for unseen rock {target}"),
                    m,
                ));
            }
        }
        None
    }

    /// The nearest known stone/ore block at roughly the agent's depth.
    fn nearest_known_stone(&self, b: &Belief) -> Option<BlockPos> {
        let feet = b.me.feet;
        let ids = ["stone", "iron_ore", "coal_ore", "deepslate"];
        let mut best: Option<(i32, BlockPos)> = None;
        for id in ids {
            for p in b.world.find_known(&mc_types::BlockId::new(id)) {
                if (p.y - feet.y).abs() > 2 {
                    continue;
                }
                let d = p.manhattan(&feet);
                if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                    best = Some((d, p));
                }
            }
        }
        best.map(|(_, p)| p)
    }

    /// One same-level step toward `goal`, preferring known-open cells.
    fn walk_toward(&self, b: &Belief, goal: BlockPos) -> BlockPos {
        let cur = b.me.feet;
        let dx = (goal.x - cur.x).signum();
        let dz = (goal.z - cur.z).signum();
        let candidates = [
            BlockPos::new(cur.x + dx, cur.y, cur.z),
            BlockPos::new(cur.x, cur.y, cur.z + dz),
            BlockPos::new(cur.x + dz, cur.y, cur.z + dx),
            BlockPos::new(cur.x - dz, cur.y, cur.z - dx),
        ];
        for c in candidates {
            if c != cur && b.world.is_open(&c) && b.world.is_open(&c.above()) {
                return c;
            }
        }
        cur
    }

    /// The nearest cell at the agent's own level that is *adjacent to known space
    /// but itself unknown* — i.e. the rock face worth breaking next.
    fn next_frontier_at_level(&self, b: &Belief) -> Option<BlockPos> {
        let feet = b.me.feet;
        let mut best: Option<(i32, BlockPos)> = None;
        for p in b.world.open_positions() {
            if p.y != feet.y {
                continue;
            }
            for n in p.neighbours6() {
                if n.y != feet.y || b.world.is_known(&n) {
                    continue;
                }
                let d = n.manhattan(&feet);
                if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                    best = Some((d, n));
                }
            }
        }
        best.map(|(_, p)| p)
    }

    /// One step from `cur` toward `goal` along a single axis on the same y.
    fn step_toward_level(&self, b: &Belief, cur: BlockPos, goal: BlockPos) -> BlockPos {
        let dx = (goal.x - cur.x).signum();
        let dz = (goal.z - cur.z).signum();
        let candidates = [
            BlockPos::new(cur.x + dx, cur.y, cur.z),
            BlockPos::new(cur.x, cur.y, cur.z + dz),
        ];
        for c in candidates {
            if c != cur && b.world.is_open(&c) && b.world.is_open(&c.above()) {
                return c;
            }
        }
        cur
    }

    /// Dig downward, staircase-style.
    ///
    /// A player needing cobble does not dig the block under their own feet — they
    /// break the block in *front* of them and step into the hole. That is safe, it
    /// exposes the six faces of what they broke, and each step reveals more stone
    /// below (dig reveals are the second legitimate source of terrain knowledge).
    ///
    /// The target is always a block the agent has actually observed, so this can
    /// never become "dig through the floor into an unseen cave".
    fn dig_down(&self, b: &Belief, verb: &str, m: Milestone) -> Option<Decision> {
        let feet = b.me.feet;
        // Look at the block in front and one level down, then the four sides. The
        // first observed, breakable, floor-backed candidate wins.
        let direction = self.facing_offset(b);
        let candidates = [
            feet.offset(direction.0, 0, direction.1),
            feet.offset(1, 0, 0),
            feet.offset(-1, 0, 0),
            feet.offset(0, 0, 1),
            feet.offset(0, 0, -1),
        ];
        for front in candidates {
            // Stop at the *version's* preferred mine level. This is where a player
            // levels off and starts branch mining, and it is why `mc-knowledge`
            // carries `preferred_mine_y` per release: y=12 on old worlds, y=15 on
            // 1.18+. Digging past it (to y=2, above bedrock) is what previously
            // skipped the entire ore band.
            if self.at_mine_level(b) {
                return None;
            }
            let Some(id) = b.block_at(&front) else {
                continue;
            };
            // C2: never propose a dig at a cell the agent has not observed. The block
            // *below* the front face is frequently unknown, and digging it blind is
            // exactly the x-ray-shaped behaviour the conformance gate refuses.
            if !b.world.is_known(&front.below()) {
                continue;
            }
            if b.world.is_open(&front) {
                // The front cell is already clear. Step down into it if there is a
                // floor worth breaking beneath, otherwise keep walking.
                let down = front.below();
                match b.block_at(&down) {
                    Some(did)
                        if !b.world.is_open(&down)
                            && !mc_knowledge::block_props(did).unbreakable =>
                    {
                        return Some(Decision::new(
                            Intent::Dig { target: down },
                            format!("{verb} at {down}"),
                            m,
                        ));
                    }
                    _ => continue,
                }
            }
            if mc_knowledge::block_props(id).unbreakable {
                continue;
            }
            // Break the cell in front at head height — the block a player actually
            // faces. Breaking it exposes its floor, which the next decision can dig,
            // so descent is a two-step staircase rather than a vertical mine shaft.
            return Some(Decision::new(
                Intent::Dig { target: front },
                format!("{verb} at {front}"),
                m,
            ));
        }
        None
    }

    /// Dig any already-observed block of the wanted kind within reach.
    ///
    /// A strict alternative to `approach_or_dig` that does not walk: it only
    /// considers what the agent can already see, which is what makes it safe to use
    /// as a "look around the shaft" step.
    fn scan_exposed(&self, b: &Belief, ids: &[&str], verb: &str, m: Milestone) -> Option<Decision> {
        let eye = b.me.eye_pos();
        for id in ids {
            for p in b.world.find_known(&mc_types::BlockId::new(*id)) {
                if eye.distance_to(p.center()) <= REACH {
                    return Some(Decision::new(
                        Intent::Dig { target: p },
                        format!("{verb} at {p}"),
                        m,
                    ));
                }
            }
        }
        None
    }

    /// Which way the agent is facing, as a unit (dx, dz) step.
    fn facing_offset(&self, b: &Belief) -> (i32, i32) {
        let yaw = (b.me.yaw as f64).to_radians();
        // Vanilla forward for yaw θ is (-sin θ, 0, cos θ).
        let (fx, fz) = (-yaw.sin(), yaw.cos());
        if fx.abs() > fz.abs() {
            (fx.signum() as i32, 0)
        } else {
            (0, fz.signum() as i32)
        }
    }

    /// Supplies to bank before going underground.
    ///
    /// The iron tier needs sticks for a pickaxe and gear, and planks as smelting
    /// fuel. Getting these *before* descending is what stops the agent reaching the
    /// surface-wood it cannot climb back to. A player cuts extra wood before a caving
    /// trip for exactly this reason.
    /// Sticks and planks actually needed by the toolchain before descending.
    ///
    /// These were 8 and 8, which is more than the tools consume — so the agent spent
    /// the mine phase re-gathering wood it had just chopped, and some seeds ran out
    /// of trees entirely. Derived from what the recipes need: stone pickaxe + axe +
    /// sword = 6 sticks, plus a furnace and a table's worth of planks.
    const STICKS_BEFORE_MINING: u32 = 6;
    const PLANKS_BEFORE_MINING: u32 = 4;

    /// Do we need to top up wood supplies before mining?
    fn needs_supplies(&self, b: &Belief) -> bool {
        b.inventory.count(&ItemId::new("stick")) < Self::STICKS_BEFORE_MINING
            || b.inventory.count(&ItemId::new("oak_planks")) < Self::PLANKS_BEFORE_MINING
    }

    /// Bank sticks and planks: logs -> planks -> sticks, in that order.
    fn restock(&mut self, b: &Belief, m: Milestone) -> Option<Decision> {
        let sticks = b.inventory.count(&ItemId::new("stick"));
        let planks = b.inventory.count(&ItemId::new("oak_planks"));
        let logs = b.inventory.count(&ItemId::new("oak_log"));
        if sticks < Self::STICKS_BEFORE_MINING && logs > 0 {
            return Some(Decision::new(
                Intent::Craft {
                    recipe: "planks_from_log".into(),
                    times: logs,
                },
                "restock: logs to planks",
                m,
            ));
        }
        // Only make sticks from planks we can spare: 2 planks -> 4 sticks, and we
        // still want planks banked for a table. Without this guard the agent eats its
        // own plank stock and then has to re-gather wood, forever.
        if sticks < Self::STICKS_BEFORE_MINING && planks >= 2 + Self::PLANKS_BEFORE_MINING {
            return Some(Decision::new(
                Intent::Craft {
                    recipe: "stick_from_planks".into(),
                    times: 1,
                },
                "restock: make sticks",
                m,
            ));
        }
        if (sticks < Self::STICKS_BEFORE_MINING || planks < Self::PLANKS_BEFORE_MINING)
            && self
                .approach_or_dig(b, LOGS, "restock: more wood", m)
                .is_some()
        {
            return self.approach_or_dig(b, LOGS, "restock: more wood", m);
        }
        None
    }

    /// The tool the agent should be holding for `block`, if it owns one and is not
    /// already holding it.
    ///
    /// This was missing entirely: the agent mined stone *by hand* (150 ticks) while
    /// carrying a stone pickaxe (23 ticks), which is 6x slower and looks absurd.
    /// Nothing in the brain ever issued `Equip`.
    fn tool_to_equip(&self, b: &Belief, block: &mc_types::BlockId) -> Option<ItemId> {
        let props = mc_knowledge::block_props(block);
        if props.tool == mc_knowledge::ToolKind::None {
            return None;
        }
        // Best tier first.
        let candidates: &[&str] = match props.tool {
            mc_knowledge::ToolKind::Pickaxe => &[
                "netherite_pickaxe",
                "diamond_pickaxe",
                "iron_pickaxe",
                "stone_pickaxe",
                "wooden_pickaxe",
            ],
            mc_knowledge::ToolKind::Axe => &[
                "netherite_axe",
                "diamond_axe",
                "iron_axe",
                "stone_axe",
                "wooden_axe",
            ],
            mc_knowledge::ToolKind::Shovel => &[
                "netherite_shovel",
                "diamond_shovel",
                "iron_shovel",
                "stone_shovel",
                "wooden_shovel",
            ],
            mc_knowledge::ToolKind::Sword => &[
                "netherite_sword",
                "diamond_sword",
                "iron_sword",
                "stone_sword",
                "wooden_sword",
            ],
            mc_knowledge::ToolKind::Shears => &["shears"],
            _ => &[],
        };
        let held = b.inventory.selected_item().map(|s| s.item.clone());
        for name in candidates {
            let item = ItemId::new(*name);
            if b.inventory.count(&item) == 0 {
                continue;
            }
            // Already holding the right kind at a good enough tier: nothing to do.
            if let Some(h) = &held {
                if let Some(hp) = mc_knowledge::tool_props(h) {
                    if hp.kind == props.tool && hp.tier >= props.min_tier {
                        return None;
                    }
                }
            }
            return Some(item);
        }
        None
    }

    /// Ensure the right tool is in hand before `target`. Returns an `Equip` decision
    /// when a better tool exists.
    fn ensure_tool(&self, b: &Belief, target: &BlockPos, m: Milestone) -> Option<Decision> {
        let id = b.block_at(target)?;
        let want = self.tool_to_equip(b, id)?;
        Some(Decision::new(
            Intent::Equip { item: want.clone() },
            format!("equip {} to mine {}", want.path(), id.path()),
            m,
        ))
    }

    /// Can the agent afford this recipe `times` over? Pure inventory arithmetic.
    pub fn can_afford(&self, b: &Belief, recipe_id: &str, times: u32) -> bool {
        let Some(r) = self.planner.recipe(recipe_id) else {
            return false;
        };
        let n = times.max(1);
        r.inputs.iter().all(|ing| {
            // `AnyOf` is satisfied if *any* listed species covers the need.
            ing.options()
                .iter()
                .any(|opt| b.inventory.count(&ItemId::new(*opt)) >= ing.count() * n)
        })
    }

    /// If a craft is unaffordable, say what to do instead: gather the missing raw
    /// material. Without this the agent issues a craft it cannot pay for, the
    /// transaction is a no-op, and the milestone never advances.
    fn or_gather(&self, b: &Belief, recipe_id: &str, verb: &str, m: Milestone) -> Option<Decision> {
        // Before giving up on a craft, check whether the only missing input is
        // something craftable from what we already hold. "Need iron" while holding
        // 24 ingots is exactly this: the pickaxe also needs sticks.
        if let Some(r) = self.planner.recipe(recipe_id) {
            let missing_sticks = r.inputs.iter().any(|i| i.options().contains(&"stick"))
                && b.inventory.count(&ItemId::new("stick")) < 2;
            if missing_sticks {
                // Affordability from the recipe itself, not a guessed threshold: the
                // stick recipe wants *two* planks, and asking with one is a silent
                // no-op that loops forever.
                if self.can_afford(b, "stick_from_planks", 1) {
                    return Some(Decision::new(
                        Intent::Craft {
                            recipe: "stick_from_planks".into(),
                            times: 1,
                        },
                        "craft sticks for the recipe",
                        m,
                    ));
                }
                if b.inventory.count(&ItemId::new("oak_log")) >= 1 {
                    return Some(Decision::new(
                        Intent::Craft {
                            recipe: "planks_from_log".into(),
                            times: 1,
                        },
                        "craft planks for sticks",
                        m,
                    ));
                }
                return self
                    .approach_or_dig(b, LOGS, "gather wood for sticks", m)
                    .or_else(|| self.climb_toward_surface(b, m))
                    .or_else(|| Some(Decision::new(Intent::Explore, "need wood for sticks", m)));
            }
        }
        let (ids, hint): (Vec<&str>, &str) = match recipe_id {
            "wooden_pickaxe" | "wooden_axe" | "wooden_shovel" | "wooden_sword"
            | "stick_from_planks" | "crafting_table" | "chest" => (LOGS.to_vec(), "wood"),
            "stone_pickaxe" | "stone_axe" | "stone_sword" | "stone_shovel" | "furnace" => {
                (vec!["stone"], "stone")
            }
            "iron_pickaxe" | "iron_helmet" | "iron_chestplate" | "iron_leggings" | "iron_boots" => {
                (vec!["iron_ore", "deepslate_iron_ore"], "iron")
            }
            "torch" => (vec!["coal_ore"], "coal"),
            _ => (LOGS.to_vec(), "wood"),
        };
        self.approach_or_dig(b, &ids, &format!("{verb}: gather {hint}"), m)
            .or_else(|| {
                Some(Decision::new(
                    Intent::Explore,
                    format!("need {hint} — explore"),
                    m,
                ))
            })
    }

    /// **The fix for FINDINGS #4.**
    ///
    /// If the nearest known instance of any of `ids` is already within reach of
    /// the eyes, dig it. Otherwise walk to a position adjacent to it. This is also
    /// simply what a person does: you walk to the tree before you chop it.
    ///
    /// `GoTo` targets are chosen *next to* the block, not on it, because the block
    /// is solid.
    pub fn approach_or_dig(
        &self,
        b: &Belief,
        ids: &[&str],
        verb: &str,
        m: Milestone,
    ) -> Option<Decision> {
        let eye = b.me.eye_pos();
        let mut best: Option<(BlockPos, f64)> = None;
        for id in ids {
            for p in b.world.find_known(&BlockId::new(*id)) {
                // Skip blocks we are not allowed to dig (own structure).
                let d = eye.distance_to(p.center());
                if best.map(|(_, bd)| d < bd).unwrap_or(true) {
                    best = Some((p, d));
                }
            }
        }
        let (target, distance) = best?;

        if distance <= REACH {
            // Hold the right tool first: mining stone bare-handed is six times
            // slower and is exactly the "bot that does not know how to play" tell.
            if let Some(d) = self.ensure_tool(b, &target, m) {
                return Some(d);
            }
            return Some(Decision::new(
                Intent::Dig { target },
                format!("{verb} at {target} ({distance:.2}m)"),
                m,
            ));
        }

        // Not in reach: go and stand beside it.
        let goto = self.stand_next_to(b, &target);
        Some(Decision::new(
            Intent::GoTo { target: goto },
            format!("{verb}: walk to {target} ({distance:.2}m, out of reach)"),
            m,
        ))
    }

    /// The nearest known-open, standable cell adjacent to `block`.
    fn stand_next_to(&self, b: &Belief, block: &BlockPos) -> BlockPos {
        let standable = |p: &BlockPos| {
            b.world.is_open(p)
                && b.world
                    .get(&p.below())
                    .map(|k| mc_knowledge::block_props(&k.id).solid)
                    .unwrap_or(false)
        };
        // Horizontal neighbours first — that is where a player stands to mine.
        let horiz = [
            block.offset(1, 0, 0),
            block.offset(-1, 0, 0),
            block.offset(0, 0, 1),
            block.offset(0, 0, -1),
            block.offset(1, 1, 0),
            block.offset(-1, 1, 0),
        ];
        if let Some(p) = horiz.iter().find(|p| standable(p)) {
            return *p;
        }
        // Otherwise the closest known open cell.
        b.world
            .open_positions()
            .min_by_key(|p| p.manhattan(block))
            .copied()
            .unwrap_or(*block)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_belief::EntityKind;
    use mc_types::Vec3;

    /// A world with a floor, a ring of known air, and a log at `log_at`.
    fn scene(log_at: Option<BlockPos>) -> Belief {
        let mut b = Belief::new(20);
        b.me.pos = Vec3::new(0.5, 64.0, 0.5);
        b.me.feet = BlockPos::new(0, 64, 0);
        for x in -8..=8 {
            for z in -8..=8 {
                b.world
                    .see_block(BlockPos::new(x, 63, z), BlockId::new("stone"), 0, false);
                for y in 64..=66 {
                    b.world
                        .see_block(BlockPos::new(x, y, z), BlockId::new("air"), 0, true);
                }
            }
        }
        if let Some(p) = log_at {
            for n in p.neighbours6() {
                b.world.see_block(n, BlockId::new("air"), 0, true);
            }
            b.world.see_block(p, BlockId::new("oak_log"), 0, false);
        }
        b
    }

    #[test]
    fn finds_a_log_with_no_holdings() {
        let log = BlockPos::new(2, 64, 0);
        let mut brain = Brain::new();
        let b = scene(Some(log));
        let d = brain.decide(&b);
        assert_eq!(d.milestone, Milestone::GetWood);
        assert_eq!(d.intent, Intent::Dig { target: log });
        assert!(d.reason.contains("chop wood"), "{}", d.reason);
    }

    #[test]
    fn approach_or_dig_walks_when_out_of_reach() {
        // FINDINGS #4: a log at 6 blocks must produce a GoTo, not a refused Dig.
        let far = BlockPos::new(6, 64, 0);
        let mut brain = Brain::new();
        let b = scene(Some(far));
        let d = brain.decide(&b);
        match d.intent {
            Intent::GoTo { target } => {
                assert_ne!(target, far, "must walk beside the log, not into it");
                assert!(target.manhattan(&far) <= 2);
            }
            other => panic!("expected GoTo, got {other:?}"),
        }
        assert!(d.reason.contains("out of reach"), "{}", d.reason);
    }

    #[test]
    fn approach_or_dig_digs_at_the_reach_boundary() {
        let log = BlockPos::new(4, 64, 0); // ~4.3 blocks from the eye
        let mut brain = Brain::new();
        let b = scene(Some(log));
        let eye = b.me.eye_pos();
        assert!(eye.distance_to(log.center()) <= REACH);
        assert_eq!(brain.decide(&b).intent, Intent::Dig { target: log });
    }

    #[test]
    fn approach_or_dig_is_deterministic_across_species() {
        // Two logs at different distances: the nearer must win, regardless of the
        // order the ids are listed in.
        let near = BlockPos::new(2, 64, 0);
        let far = BlockPos::new(5, 64, 0);
        let mut b = scene(Some(near));
        for n in far.neighbours6() {
            b.world.see_block(n, BlockId::new("air"), 0, true);
        }
        b.world.see_block(far, BlockId::new("birch_log"), 0, false);
        let brain = Brain::new();
        let d = brain
            .approach_or_dig(&b, LOGS, "chop", Milestone::GetWood)
            .unwrap();
        assert_eq!(d.intent, Intent::Dig { target: near });
    }

    #[test]
    fn no_known_wood_explores() {
        let mut brain = Brain::new();
        let b = scene(None);
        let d = brain.decide(&b);
        assert_eq!(d.intent, Intent::Explore);
        assert!(d.reason.contains("explore"), "{}", d.reason);
    }

    #[test]
    fn reflex_pre_empts_progression() {
        let log = BlockPos::new(2, 64, 0);
        let mut b = scene(Some(log));
        b.world
            .see_block(BlockPos::new(0, 63, 0), BlockId::new("lava"), 0, false);
        let mut brain = Brain::new();
        let d = brain.decide(&b);
        assert!(matches!(d.intent, Intent::GoTo { .. }), "{:?}", d.intent);
        assert!(d.reason.contains("lava"), "{}", d.reason);
    }

    #[test]
    fn in_flight_intent_is_continued() {
        let log = BlockPos::new(2, 64, 0);
        let b = scene(Some(log));
        let mut brain = Brain::new();
        let first = brain.decide(&b);
        assert_eq!(first.intent, Intent::Dig { target: log });
        // Same belief, one tick later: keep digging rather than re-deciding.
        let mut b2 = b.clone();
        b2.tick = b.tick + 1;
        let second = brain.decide(&b2);
        assert_eq!(second.intent, first.intent);
        assert_eq!(second.reason, "continue");
        assert_eq!(brain.current_intent(), Some(&first.intent));
    }

    #[test]
    fn done_clears_the_in_flight_intent() {
        let log = BlockPos::new(2, 64, 0);
        let b = scene(Some(log));
        let mut brain = Brain::new();
        brain.decide(&b);
        assert!(brain.current_intent().is_some());
        brain.on_intent_done();
        assert!(brain.current_intent().is_none());
    }

    #[test]
    fn repeated_refusals_force_a_different_intent() {
        // The livelock guard. Three refusals in a row must stop the agent asking
        // for the same intent; FINDINGS #4 is exactly this loop at 300+ iterations.
        let log = BlockPos::new(2, 64, 0);
        let b = scene(Some(log));
        let mut brain = Brain::new();
        let first = brain.decide(&b).intent;
        assert!(matches!(first, Intent::Dig { .. }));
        for _ in 0..3 {
            brain.on_intent_failed();
        }
        let after = brain.decide(&b);
        assert_ne!(
            after.intent, first,
            "re-issued the refused intent: livelock"
        );
        assert!(after.reason.contains("reposition"), "{}", after.reason);
        // The counter must survive a re-decision, or it can never reach the limit.
        assert_eq!(brain.refusals, 3);
        // A success is what clears it.
        brain.on_intent_done();
        assert_eq!(brain.refusals, 0);
        assert_eq!(brain.decide(&b).intent, first, "back to normal work");
    }

    #[test]
    fn expired_intent_is_reconsidered() {
        let log = BlockPos::new(2, 64, 0);
        let mut b = scene(Some(log));
        let mut brain = Brain::new();
        brain.decide(&b);
        b.tick = 100_000;
        let d = brain.decide(&b);
        assert_ne!(d.reason, "continue", "an expired intent must be re-decided");
    }

    #[test]
    fn progression_crafts_planks_when_logs_are_held() {
        let mut b = scene(None);
        b.inventory.add(ItemId::new("oak_log"), 3);
        let mut brain = Brain::new();
        let d = brain.decide(&b);
        assert_eq!(d.milestone, Milestone::BasicCrafting);
        assert_eq!(
            d.intent,
            Intent::Craft {
                recipe: "planks_from_log".into(),
                times: 3
            },
            "{}",
            d.reason
        );
    }

    #[test]
    fn progression_crafts_then_places_a_table() {
        let mut b = scene(None);
        b.inventory.add(ItemId::new("oak_planks"), 8);
        b.inventory.add(ItemId::new("stick"), 8);
        let mut brain = Brain::new();
        // No table yet: craft the item first.
        assert_eq!(
            brain.decide(&b).intent,
            Intent::Craft {
                recipe: "crafting_table".into(),
                times: 1
            }
        );
        // With the item in hand, place it.
        b.inventory.add(ItemId::new("crafting_table"), 1);
        let mut brain = Brain::new();
        match brain.decide(&b).intent {
            Intent::Place { item, .. } => assert_eq!(item, ItemId::new("crafting_table")),
            other => panic!("expected Place table, got {other:?}"),
        }
    }

    #[test]
    fn progression_crafts_a_wooden_pickaxe() {
        let mut b = scene(None);
        b.inventory.add(ItemId::new("oak_planks"), 8);
        b.inventory.add(ItemId::new("stick"), 8);
        // The table must be *placed*, not merely held: a 3x3 recipe needs it in the
        // world.
        b.base
            .record_built(BlockPos::new(2, 64, 0), BlockId::new("crafting_table"));
        let mut brain = Brain::new();
        let d = brain.decide(&b);
        assert_eq!(d.milestone, Milestone::WoodenPickaxe);
        assert_eq!(
            d.intent,
            Intent::Craft {
                recipe: "wooden_pickaxe".into(),
                times: 1
            }
        );
    }

    #[test]
    fn iron_milestone_walks_to_iron_then_digs() {
        let ore = BlockPos::new(7, 64, 0);
        let mut b = scene(None);
        b.inventory.add(ItemId::new("oak_planks"), 8);
        b.inventory.add(ItemId::new("stick"), 8);
        b.base
            .record_built(BlockPos::new(2, 64, 0), BlockId::new("crafting_table"));
        for t in [
            "wooden_pickaxe",
            "stone_pickaxe",
            "stone_axe",
            "stone_sword",
        ] {
            b.inventory.add(ItemId::new(t), 1);
        }
        b.base
            .record_built(BlockPos::new(3, 64, 0), BlockId::new("furnace"));
        b.inventory.add(ItemId::new("cobblestone"), 40);
        for n in ore.neighbours6() {
            b.world.see_block(n, BlockId::new("air"), 0, true);
        }
        b.world.see_block(ore, BlockId::new("iron_ore"), 0, false);
        let mut brain = Brain::new();
        let d = brain.decide(&b);
        assert_eq!(d.milestone, Milestone::RawIron);
        assert!(matches!(d.intent, Intent::GoTo { .. }), "{:?}", d.intent);
    }

    #[test]
    fn armour_is_crafted_cheapest_first() {
        let mut b = scene(None);
        for t in [
            "oak_planks",
            "stick",
            "wooden_pickaxe",
            "stone_pickaxe",
            "stone_axe",
            "stone_sword",
            "iron_pickaxe",
        ] {
            b.inventory.add(ItemId::new(t), 8);
        }
        b.base
            .record_built(BlockPos::new(2, 64, 0), BlockId::new("crafting_table"));
        b.base
            .record_built(BlockPos::new(3, 64, 0), BlockId::new("furnace"));
        b.inventory.add(ItemId::new("cobblestone"), 40);
        b.inventory.add(ItemId::new("iron_ingot"), 24);
        let mut brain = Brain::new();
        let d = brain.decide(&b);
        assert_eq!(d.milestone, Milestone::IronArmor);
        // Structural comparison of the recipe id, since Intent::Craft is a String map.
        assert_eq!(
            d.intent,
            Intent::Craft {
                recipe: "iron_boots".into(),
                times: 1
            }
        );
    }

    #[test]
    fn full_armour_reaches_endless() {
        let mut b = scene(None);
        for t in [
            "oak_planks",
            "stick",
            "wooden_pickaxe",
            "stone_pickaxe",
            "stone_axe",
            "stone_sword",
            "iron_pickaxe",
        ] {
            b.inventory.add(ItemId::new(t), 8);
        }
        b.base
            .record_built(BlockPos::new(2, 64, 0), BlockId::new("crafting_table"));
        b.base
            .record_built(BlockPos::new(3, 64, 0), BlockId::new("furnace"));
        b.inventory.add(ItemId::new("cobblestone"), 40);
        b.inventory.add(ItemId::new("iron_ingot"), 24);
        for p in mc_knowledge::IRON_ARMOR_PIECES {
            b.inventory.add(ItemId::new(p), 1);
        }
        let mut brain = Brain::new();
        let d = brain.decide(&b);
        assert_eq!(d.milestone, Milestone::Endless);
    }

    #[test]
    fn decision_is_deterministic_for_identical_beliefs() {
        let log = BlockPos::new(2, 64, 0);
        let b = scene(Some(log));
        let mut a = Brain::new();
        let mut c = Brain::new();
        assert_eq!(a.decide(&b), c.decide(&b));
    }

    #[test]
    fn unarmed_melee_flees_and_armed_melee_fights() {
        let mut b = scene(None);
        b.inventory.add(ItemId::new("oak_log"), 1);
        b.entities.visible.push(mc_belief::SeenEntity {
            id: 3,
            kind: EntityKind::Zombie,
            pos: Vec3::new(2.0, 64.0, 0.5),
            distance: 2.0,
            reachable: true,
        });
        let mut brain = Brain::new();
        assert!(matches!(brain.decide(&b).intent, Intent::Flee { .. }));

        b.inventory.add(ItemId::new("iron_sword"), 1);
        let mut brain = Brain::new();
        assert_eq!(brain.decide(&b).intent, Intent::Attack { entity_id: 3 });
    }

    #[test]
    fn place_spot_is_in_reach_and_supported() {
        let b = scene(None);
        let brain = Brain::new();
        let spot = brain.find_place_spot(&b).unwrap();
        assert!(b.me.eye_pos().distance_to(spot.center()) <= REACH);
        assert!(brain.has_support(&b, &spot));
        assert!(!brain.intersects_player(&b, &spot));
    }

    #[test]
    fn a_lobby_makes_the_agent_ask_for_help() {
        // A plinth of map-maker blocks and nothing natural: the brain must stop and
        // say so, not dig at quartz forever.
        let mut b = Belief::new(20);
        b.me.pos = Vec3::new(0.5, 64.0, 0.5);
        b.me.feet = BlockPos::new(0, 64, 0);
        // A quartz plinth and glass walls — nothing natural at all.
        for x in -4..=4 {
            for z in -4..=4 {
                b.world.see_block(
                    BlockPos::new(x, 63, z),
                    BlockId::new("smooth_quartz"),
                    0,
                    false,
                );
                b.world.see_block(
                    BlockPos::new(x, 64, z + 2),
                    BlockId::new("white_stained_glass"),
                    0,
                    true,
                );
            }
        }
        let mut brain = Brain::new();
        let d = brain.decide(&b);
        match &d.intent {
            Intent::AwaitHuman { reason } => {
                assert!(reason.contains("lobby"), "{reason}");
            }
            other => panic!("expected AwaitHuman in a lobby, got {other:?}"),
        }
        assert!(d.reason.starts_with("situation:"));
    }

    #[test]
    fn an_adventure_mode_server_makes_the_agent_ask_for_help() {
        let mut b = scene(Some(BlockPos::new(2, 64, 0)));
        b.notes.insert("can_dig".into(), "false".into());
        let mut brain = Brain::new();
        let d = brain.decide(&b);
        assert!(
            matches!(d.intent, Intent::AwaitHuman { .. }),
            "{:?}",
            d.intent
        );
    }

    #[test]
    fn normal_survival_still_plays() {
        // The counterpart: the situation check must not fire on ordinary play.
        let b = scene(Some(BlockPos::new(2, 64, 0)));
        let mut brain = Brain::new();
        let d = brain.decide(&b);
        assert!(matches!(d.intent, Intent::Dig { .. }), "{}", d.reason);
        assert!(!d.reason.starts_with("situation:"));
    }

    #[test]
    fn reach_constant_matches_vanilla() {
        assert_eq!(REACH, 4.5);
    }
}
