# Conformance matrix

Every vanilla and anticheat rule we intend to satisfy, and where it is verified.
This file is the actual claim that the bot "complies with the rules" — without a
table like this, that is just an assertion.

Legend: **auto** = asserted by unit/integration test; **planned** = designed,
test to be written with the crate; **live** = needs the real server harness.

Tests are named as `crate::module::test` where a module is needed to disambiguate.
`mc-conformance` is the crate whose whole job is this table; `lib.rs` holds the hard
rules and `tellcheck.rs` the distribution audit, with `tests/api.rs` exercising the
documented surface from outside (including `the_crate_cannot_see_the_world`, which
pins that every verdict is a pure function of the `Belief` handed in).

## A. Vanilla mechanics the server enforces

| # | Rule | Where | Status |
|---|---|---|---|
| A1 | Reach ≤ 4.5 blocks (eye to block centre) | `mc-conformance` | **auto** — `reach_is_four_and_a_half_blocks_eye_to_centre`, `exactly_at_reach_is_allowed`, `just_past_reach_is_refused_with_distance_in_cm` |
| A2 | Break time = vanilla formula, never faster | `mc-knowledge::breaktime` | **auto** — `breaktime::tests` (5 pinned rows) |
| A3 | `can_harvest` selects the divisor (30 vs 100), not breakability | `breaktime` | **auto** — `iron_ore_gates_on_stone_tier`, `stone_requires_a_tool_to_drop` |
| A4 | Bedrock-class blocks are unbreakable | `breaktime` + `mc-conformance` | **auto** — `unbreakable_and_instant_blocks`, `bedrock_cannot_be_dug`, `water_cannot_be_dug` |
| A5 | Zero-hardness blocks break instantly | `breaktime` + `mc-conformance` | **auto** — `unbreakable_and_instant_blocks`, `torch_is_diggable_even_though_it_breaks_instantly`, `air_is_not_a_dig_target` |
| A6 | Mining mid-air divides speed by 5 | `breaktime` + `mc-conformance` | **auto** — `midair_penalty_divides_speed_by_five`, `airborne_mining_is_five_times_slower` |
| A7 | Mining underwater divides speed by 5; Aqua Affinity cancels it | `breaktime` | **auto** — `water_penalty_is_cancelled_by_aqua_affinity` |
| A8 | Haste multiplies speed by `1 + (amp+1)*0.2` | `breaktime` | **auto** — `haste_helps_and_fatigue_hurts` |
| A9 | Mining Fatigue amp 0 = ×0.3 (not "no effect") | `breaktime` | **auto** — `haste_helps_and_fatigue_hurts` |
| A10 | Efficiency applies only with the correct tool kind | `breaktime` | **auto** — `efficiency_only_applies_to_the_right_tool_kind` |
| A11 | Placement requires an adjacent **supported** neighbour | `mc-conformance` | **auto** — `placement_needs_a_known_solid_neighbour`, `unknown_neighbour_is_not_support`, `open_neighbour_is_not_support`, `water_does_not_support`, `torch_does_not_support` |
| A12 | Placement may not occupy an existing block | `mc-conformance` | **auto** — `cannot_place_into_a_known_block`, `cannot_place_into_unobserved_space` |
| A13 | Placement may not intersect the player's AABB | `mc-conformance` | **auto** — `cannot_place_inside_own_body`, `head_height_cell_is_refused`, `block_above_the_head_is_allowed`, `aabb_touching_but_not_overlapping_is_allowed` |
| A14 | Yaw wrapped to `[-180,180)`, pitch clamped to `[-90,90]` | `mc-types::angle` | **auto** — `wrap_matches_vanilla_semantics`, `pitch_is_clamped` |
| A15 | Rotation values are `f32`-representable | `mc-types::angle` | **auto** — `looking_at_roundtrips`, `direction_axis_alignments` |
| A16 | Entity reach ≤ 3.0 blocks | `mc-conformance` | **auto** — `entity_reach_is_three_blocks`, `entity_reach_uses_eye_position` |
| A17 | Shaped recipes need exact slot placement | `mc-knowledge::recipe` | **auto** — `recipe::tests` |
| A18 | Armour costs 5/8/7/4 ingots | `mc-knowledge::recipe` | **auto** — `recipe::tests` |

Order is part of the contract, because `mc-body` reports the first refusal to
`mc-brain` and the brain replans on the reason. Pinned by
`dig_check_order_reach_first`, `dig_check_order_unobserved_before_wall`,
`dig_check_order_unbreakable_before_wall`, `dig_check_order_own_before_wall`,
`place_check_order_reach_first`, `place_check_order_occupied_before_support`,
`place_check_order_self_before_support`.

## B. Anticheat-observable tells

Checked by `mc-conformance::tellcheck` over the action log
(`ActionLog` → `analyse` → `TellReport`). The nine bands are pinned literally by
`stat_bands_match_the_documented_table`, so a "fix" that widens a band to make a
run pass breaks a test.

| # | Tell | Detection | Status |
|---|---|---|---|
| B1 | Rotation not on the mouse lattice | `off_lattice_rotation_ratio ∈ [0, 1e-6]` | **auto** — `legal_human_trace_has_zero_off_lattice_rotation`, `off_lattice_floats_are_detected`, `yaw_wrap_does_not_create_a_false_off_lattice_reading`, `half_pixel_offsets_are_detected_but_f32_noise_is_not`, `f32_recovery_error_exceeds_the_naive_lattice_tolerance` |
| B2 | Sub-pixel rotation (physically impossible) | `sub_pixel_rotation_ratio ∈ [0, 1e-6]` | **auto** — `sub_pixel_rotation_is_detected`, `one_pixel_rotation_is_not_sub_pixel`, `zero_rotation_is_not_sub_pixel` |
| B3 | Constant turn step (servo) | `turn_coefficient_of_variation ≥ 0.05`, `turn_std_dev_deg ≥ 0.05` | **auto** — `servo_turns_have_no_variance_and_fail`, `human_turn_sizes_vary` |
| B4 | Instant snap | `max_turn_deg_per_tick ≤ 110` **and** hard rule `check_turn` | **auto** — `a_snap_turn_fails_the_max_turn_stat`, `max_turn_stat_accepts_a_legal_trace`, `turn_over_the_cap_is_refused`, `yaw_wrap_is_not_a_fast_turn` |
| B5 | No idle frames | `idle_tick_ratio ∈ [0.02, 0.95]` | **auto** — `never_idling_fails`, `almost_always_idle_fails`, `a_human_idle_ratio_passes` |
| B6 | Nuker (block rate) | `digs_per_100_ticks ≤ 40` | **auto** — `nuker_rate_fails`, `human_dig_rate_passes` |
| B7 | Timer / perfect cadence | `action_interval_coefficient_of_variation ≥ 0.02` | **auto** — `perfectly_periodic_intervals_fail`, `jittered_intervals_pass`, `interval_stat_is_in_the_documented_band` |
| B7b | Metronome combat | `attack_interval_coefficient_of_variation ≥ 0.02` | **auto** — `a_metronome_attack_cadence_is_caught`, `a_human_attack_cadence_passes`, `no_attacks_is_not_a_failure` |
| B7c | Item teleporting to hand | `mean_ticks_between_hotbar_switches ≥ 0.5` | **auto** — `instant_hotbar_switching_is_caught`, `a_human_hotbar_cadence_passes` |
| B8 | Zero reaction time | first action after a sampled delay ≥ 120 ms | **planned** — belongs to `mc-body::ReactionModel` (the floor is a property of the profile, not the audit). `tellcheck` can confirm it from a timestamped log once `mc-body` emits one |
| B9 | Perfectly straight paths | lateral wobble present; no zero-variance heading | **planned** — belongs to `mc-body::walk` (`WalkProfile::wobble`, waypoint slack). `turn_std_dev_deg` gives a coarse proxy today |
| B10 | Grim: reach, fastbreak, rotation, timer, NoFall, scaffold | run real Grim | **live** |

**Known blind spot, stated on purpose.** Pitch is *clamped*, not wrapped, so the
one tick that ends exactly on ±90° has had its mouse delta truncated: the
information needed to audit its lattice membership does not exist in the absolute
angles. `pitch_on_lattice` therefore excuses exactly that tick
(`the_clamp_allowance_is_exactly_one_boundary_tick`), while yaw never gets the
excuse (`yaw_is_never_excused_by_the_clamp_allowance`). B4 still bounds it, and in
the simulator the hole never opens because `mc-body` quantises before clamping.

## C. Self-imposed roleplay rules (ours, not vanilla's)

| # | Rule | Rationale | Status |
|---|---|---|---|
| C1 | Never dig a block with no known-open face | "don't mine through walls" — the mechanical version | **auto** — `dig_without_an_open_face_is_refused`, `one_known_open_face_is_enough`, `open_faces_counts_only_known_open_neighbours`, `open_face_rule_is_ours_and_can_be_lifted`, FINDINGS #3 regression `perception_recording_empty_space_is_what_makes_digging_legal` |
| C2 | Never dig a block never observed | no x-ray, no blind digging | **auto** — `digging_an_unobserved_block_is_refused`, `buried_ore_within_reach_is_still_unobserved` |
| C3 | Never mine own structure without intent | keeps the base intact | **auto** — `own_structure_is_protected`, `placed_provenance_alone_protects_a_block`, `demolition_intent_allows_own_structure`, `protection_can_be_disabled_by_rule` |
| C4 | Explore to find materials rather than path straight to known ore | plays like a new player | **planned** — `mc-brain` policy, not a check |
| C5 | Reach iron armour, not the endgame | "it doesn't try to win" | **planned** — `mc-brain::progression` |
| C6 | Expand the base indefinitely | the forever loop | **planned** — `mc-brain` + `apps/sim` |

C1/C2 are stricter than vanilla *and* stricter than anticheat. They are enforced
by the same check that satisfies A1, which means the "no cheating" and "no flags"
requirements pull in the same direction rather than conflicting. C2 is not even
switchable: `Belief` has no other source of block positions, so an unobserved dig
target cannot be *named*, let alone approved.

`Rules::vanilla_only()` exists so tests can demonstrate the split: it turns C1 and
C3 off and leaves A1/A11–A13/A16/B4 untouched
(`open_face_rule_is_ours_and_can_be_lifted`).

## D. Version matrix

The same rules apply on every supported release, but three things genuinely differ
and are pinned by `mc-knowledge::version` and `apps/sim/tests/versions.rs`.

| # | Rule | 1.8 / 1.12.2 / 1.16.5 | 1.17+ | Where |
|---|---|---|---|---|
| V1 | Iron ore drops | the ore **block** | `raw_iron` | `drops_for`, `iron_drops_the_right_item_on_each_era` |
| V2 | Attack cooldown | **none** (1.8) / ~13 ticks (1.9+) | ~13 ticks for a sword | `attack_cooldown_ticks`, `a_1_8_attack_does_not_wait_for_a_cooldown` |
| V3 | Iron ore band | y 5–60 | y −24–56 | `iron_band`, `preferred_mine_y_is_sane_per_era` |
| V4 | Block names | `grass`, `grass_path` pre-flattening | `grass_block`, `dirt_path` | `block_name_for`, `block_renames_track_the_flattening` |
| V5 | Blocks that must not be used | `deepslate*`, `cave_air` absent before their release | present | `no_version_assumes_blocks_from_the_future` |
| V6 | Entity reach | 3.0 | 3.0 | `reach_is_unchanged_across_the_versions_we_support` |

Nothing in the loop assumes a block or item from a later release; asking for one
returns `None` rather than silently aliasing to stone.

## E. Session behaviour (ours, not vanilla's)

When the agent cannot play — a lobby, adventure mode, the void, a stall — it stops and
asks a human rather than grinding. That is not a conformance rule, it is the
difference between a bot that is useful on a strange server and one that is noise.

| Behaviour | Where | Status |
|---|---|---|
| Notice a lobby / build terrain | `mc-brain::situation` | **auto** — `a_lobby_makes_the_agent_ask_for_help`, `the_agent_asks_for_help_in_a_lobby_instead_of_mining_it` |
| Notice adventure mode | `situation` + adapter `can_dig` | **auto** — `an_adventure_mode_server_makes_the_agent_ask_for_help` |
| Notice the void / repeated warps / a stall | `situation` | **auto** — `falling_for_three_seconds_is_the_void`, `repeated_teleports_are_detected`, `a_long_stall_is_detected_and_progress_clears_it` |
| Ask once, then wait, then give up | `apps/bot::session` | **auto** — `a_lobby_makes_the_session_ask_exactly_once_then_wait`, `asking_for_help_never_spams_chat` |
| Back off and retry a dropped connection | `session` | **auto** — `a_dropped_connection_is_retried_with_backoff_not_a_hot_loop` |
| Do not ask during normal survival | `situation` | **auto** — `the_agent_does_not_ask_for_help_in_normal_survival` |
| Behave correctly on a real server | `apps/bot` live transport | **live** — never executed |

## F. Known deviations and deliberate choices

| Item | Choice | Why |
|---|---|---|
| Sprint usage | probabilistic, ~35% | constant sprinting is unusual |
| Jumping | probabilistic, low rate | but players do hop a lot |
| Rotation cap | 110°/tick self-imposed | vanilla allows more; a human cannot |
| Break time | exact vanilla, no bonus | the server would reject faster |
| Attack timing | cooldown + random lateness | a player is never exactly on the cooldown tick |
| Versions | 1.8, 1.12.2, 1.16.5, 1.17, 1.18+ | reach and break times are unchanged; drops, cooldown and mine depth are not |
| View cone | 102° horizontal | matches a 16:9 screen at default FOV |
| Lattice tolerance | scales with `|angle|` (`4·ε·max`) | a fixed `1e-5` rejects 0.9% of *legal* turns recovered from `f32` absolutes — see FINDINGS #1a |
| Idle cadence | measured from idle-tick gaps | the documented log carries no per-action timestamps; `mc-body` will and can call `interval_variance_is_human` directly |

## How to run

```sh
cargo test --workspace                      # A + B + C + D
cargo test -p mcbot-sim --test armour       # full iron armour, end to end
cargo test -p mcbot-sim --test versions     # the multi-version matrix
cargo test -p mcbot-sim --test lobby        # notices a lobby and asks for help
cargo test -p mc-conformance                # the rules and tellcheck in isolation
(cd apps/bot && cargo test)                 # the session layer (no network needed)

# live, once a networked host is available (see STATUS.md):
#   nightly toolchain; cd apps/bot && cargo build --features live
#   seed a vanilla 26.1 server + Grim v2.3.74, run 1x, assert zero flags
```

Zero is the passing score, not "low": `ActionLog::is_clean()` and
`TellReport::is_clean()` are all-or-nothing, and `ActionLog::worst_repeat()` exists
to name the livelock behind a repeated refusal (FINDINGS #4).
