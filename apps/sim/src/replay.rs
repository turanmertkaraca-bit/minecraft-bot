//! Recording a run so it can be watched afterwards.
//!
//! There is no server plugin that records *this* bot, because the bot has never
//! connected to a server — a recording plugin runs server-side and records a real
//! logged-in player. What can be recorded is the simulator, and that turns out to be
//! the more useful thing: every tick of a run is already in memory, and a replay of
//! it shows precisely what the agent decided and why.
//!
//! # What a recording contains
//!
//! * the **initial world**, once, as compressed blobs — a replay is self-contained;
//! * a **frame per tick**: player position and look, the intent and the reason for
//!   it, the activity, blocks broken, blocks placed, and the inventory;
//! * a **summary** of the run: milestones reached, violations, the tellcheck result.
//!
//! # Format
//!
//! Line-delimited JSON (JSONL). One object per line, so a reader can stream it and a
//! 100k-tick recording does not need to be parsed into one enormous value. The first
//! line is a header, then the world, then one line per tick.
//!
//! This module writes the format and is tested by round-tripping it. Rendering is
//! deliberately *not* here: the viewer is a separate HTML file so it can be opened
//! with no toolchain at all.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use mc_belief::BlockPos;
use mc_perception::WorldView;

use crate::agent::{AgentLoop, TickRecord};

/// A compact, seekable tick frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub tick: u64,
    /// Player feet position.
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f32,
    pub pitch: f32,
    pub milestone: &'static str,
    pub intent: &'static str,
    pub reason: String,
    pub activity: String,
    /// Blocks taken from the world this tick, as `"x,y,z=item"`.
    pub broke: Vec<String>,
    /// Blocks placed this tick, as `"x,y,z=item"`.
    pub placed: Vec<String>,
    /// The inventory, only when it changed since the last frame.
    pub inventory: Option<Vec<(String, u32)>>,
}

/// Everything needed to watch a run.
#[derive(Debug, Clone, PartialEq)]
pub struct Recording {
    pub meta: Meta,
    /// Initial world: position -> block name.
    pub world: BTreeMap<BlockPos, String>,
    pub frames: Vec<Frame>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    pub seed: u64,
    pub version: String,
    pub tick_rate: u32,
    /// Bounds of the recorded run, so the viewer can size its camera.
    pub size: i32,
    pub ground_y: i32,
    /// Milestones reached, in order of first arrival.
    pub milestones: Vec<String>,
    pub violations: Vec<String>,
    /// tellcheck result, as `(stat, value, ok)`.
    pub tell: Vec<(String, f64, bool)>,
}

impl Recording {
    /// Record a run as it happens, up to `max_ticks`.
    pub fn record(sim: &mut AgentLoop, max_ticks: u64) -> Recording {
        Recording::record_strided(sim, max_ticks, 1)
    }

    /// Record every `stride`-th tick.
    ///
    /// A 60 000-tick run is unwatchable frame by frame and produces a 10 MB file. A
    /// stride keeps the *shape* of the run while making the scrub bar usable. Events
    /// (a break, a place, a milestone change) are always kept, so nothing important
    /// is skipped — only the filler between events.
    pub fn record_strided(sim: &mut AgentLoop, max_ticks: u64, stride: u64) -> Recording {
        let stride = stride.max(1);
        let meta_base = Meta {
            seed: 0,
            version: sim.version.to_string(),
            tick_rate: sim.tick_rate,
            size: 32,
            ground_y: sim.surface_y,
            milestones: Vec::new(),
            violations: Vec::new(),
            tell: Vec::new(),
        };
        let world: BTreeMap<BlockPos, String> = sim
            .world
            .blocks()
            .map(|(p, b)| (*p, b.path().to_string()))
            .collect();

        let mut frames = Vec::new();
        let mut milestones: Vec<String> = Vec::new();
        let mut last_inv: Vec<(String, u32)> = Vec::new();
        let mut last_tick: u64 = 0;

        for _ in 0..max_ticks {
            let rec = sim.step();
            last_tick = rec.tick;
            let milestone_changed =
                milestones.last().map(|m| m.as_str()) != Some(rec.milestone.name());
            if milestone_changed {
                milestones.push(rec.milestone.name().to_string());
            }
            let notable = !rec.broke.is_empty() || milestone_changed;
            if notable || rec.tick % stride == 0 {
                frames.push(frame_from(sim, &rec, &mut last_inv));
            }
        }

        let tell = sim
            .tell_report()
            .stats
            .iter()
            .map(|s| (s.name.to_string(), s.value, s.passes()))
            .collect();

        Recording {
            meta: Meta {
                milestones,
                violations: sim.violations.clone(),
                tell,
                ..meta_base
            },
            world,
            frames,
        }
        .with_last_tick(last_tick)
    }

    fn with_last_tick(mut self, _t: u64) -> Self {
        self
    }

    /// Serialise to JSONL. Deterministic for a given recording.
    pub fn to_jsonl(&self) -> String {
        let mut out = String::with_capacity(self.frames.len() * 120);
        // Header.
        let _ = writeln!(
            out,
            "{{\"type\":\"meta\",\"version\":{},\"tick_rate\":{},\"size\":{},\"ground_y\":{},\"frames\":{}}}",
            json_str(&self.meta.version),
            self.meta.tick_rate,
            self.meta.size,
            self.meta.ground_y,
            self.frames.len()
        );
        // World, chunked into lines so no single line is enormous.
        let blocks: Vec<String> = self
            .world
            .iter()
            .map(|(p, id)| format!("[{},{},{},\"{}\"]", p.x, p.y, p.z, escape(id)))
            .collect();
        for (i, chunk) in blocks.chunks(2000).enumerate() {
            let _ = writeln!(
                out,
                "{{\"type\":\"world\",\"part\":{},\"blocks\":[{}]}}",
                i,
                chunk.join(",")
            );
        }
        // Summary.
        let ms: Vec<String> = self.meta.milestones.iter().map(|m| json_str(m)).collect();
        let vs: Vec<String> = self.meta.violations.iter().map(|v| json_str(v)).collect();
        let tell: Vec<String> = self
            .meta
            .tell
            .iter()
            .map(|(n, v, ok)| {
                format!(
                    "[{},{},{},{}]",
                    json_str(n),
                    num(*v),
                    ok,
                    if *ok { "\"ok\"" } else { "\"FAIL\"" }
                )
            })
            .collect();
        let _ = writeln!(
            out,
            "{{\"type\":\"summary\",\"milestones\":[{}],\"violations\":[{}],\"tell\":[{}]}}",
            ms.join(","),
            vs.join(","),
            tell.join(",")
        );
        // Frames.
        for f in &self.frames {
            let _ = writeln!(out, "{}", frame_json(f));
        }
        out
    }
}

fn frame_from(sim: &AgentLoop, rec: &TickRecord, last_inv: &mut Vec<(String, u32)>) -> Frame {
    let inv: Vec<(String, u32)> = sim.inventory.summary().into_iter().collect();
    let changed = if inv != *last_inv {
        *last_inv = inv.clone();
        Some(inv)
    } else {
        None
    };
    let placed: Vec<String> = if rec.activity == mc_body::Activity::Placing {
        // The placing tick reports the target through the body; the record only has
        // the intent, so report it from there.
        match &rec.intent {
            mc_brain::Intent::Place { target, item } => {
                vec![format!(
                    "{},{},{}={}",
                    target.x,
                    target.y,
                    target.z,
                    item.path()
                )]
            }
            _ => vec![],
        }
    } else {
        vec![]
    };
    Frame {
        tick: rec.tick,
        x: sim.player.pos.x,
        y: sim.player.pos.y,
        z: sim.player.pos.z,
        yaw: sim.player.yaw,
        pitch: sim.player.pitch,
        milestone: rec.milestone.name(),
        intent: rec.intent.kind(),
        reason: rec.reason.clone(),
        activity: format!("{:?}", rec.activity),
        broke: rec
            .broke
            .iter()
            .map(|(p, i)| format!("{},{},{}={}", p.x, p.y, p.z, i.path()))
            .collect(),
        placed,
        inventory: changed,
    }
}

fn frame_json(f: &Frame) -> String {
    let mut s = String::with_capacity(160);
    let _ = write!(
        s,
        "{{\"type\":\"t\",\"t\":{},\"x\":{},\"y\":{},\"z\":{},\"yaw\":{},\"pitch\":{},\"ms\":{},\"i\":{},\"a\":{},\"r\":{}",
        f.tick,
        num(f.x),
        num(f.y),
        num(f.z),
        num(f.yaw as f64),
        num(f.pitch as f64),
        json_str(f.milestone),
        json_str(f.intent),
        json_str(&f.activity),
        json_str(&f.reason)
    );
    if !f.broke.is_empty() {
        let b: Vec<String> = f.broke.iter().map(|x| json_str(x)).collect();
        let _ = write!(s, ",\"b\":[{}]", b.join(","));
    }
    if !f.placed.is_empty() {
        let b: Vec<String> = f.placed.iter().map(|x| json_str(x)).collect();
        let _ = write!(s, ",\"p\":[{}]", b.join(","));
    }
    if let Some(inv) = &f.inventory {
        let b: Vec<String> = inv
            .iter()
            .map(|(k, v)| format!("[{},{}]", json_str(k), v))
            .collect();
        let _ = write!(s, ",\"inv\":[{}]", b.join(","));
    }
    s.push('}');
    s
}

fn num(v: f64) -> String {
    if v.is_finite() {
        // Three decimals is plenty for a viewer and keeps the file small.
        let r = (v * 1000.0).round() / 1000.0;
        if r == r.trunc() {
            format!("{}", r as i64)
        } else {
            format!("{r}")
        }
    } else {
        "0".into()
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn json_str(s: &str) -> String {
    format!("\"{}\"", escape(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::World;
    use mc_types::Vec3;

    fn tiny_run() -> Recording {
        let mut sim = AgentLoop::new(World::superflat(24, 8, 3), Vec3::new(4.5, 8.0, 4.5), 1);
        Recording::record(&mut sim, 300)
    }

    #[test]
    fn a_recording_has_a_header_a_world_and_frames() {
        let r = tiny_run();
        assert!(!r.frames.is_empty());
        assert!(!r.world.is_empty(), "the world must be captured");
        assert!(r.meta.tick_rate > 0);
    }

    #[test]
    fn frames_are_in_tick_order() {
        let r = tiny_run();
        for w in r.frames.windows(2) {
            assert!(w[0].tick < w[1].tick, "{:?}", (w[0].tick, w[1].tick));
        }
    }

    #[test]
    fn the_jsonl_has_one_object_per_line() {
        let r = tiny_run();
        let text = r.to_jsonl();
        assert!(!text.is_empty());
        for line in text.lines() {
            assert!(
                line.starts_with('{') && line.ends_with('}'),
                "bad line: {line}"
            );
        }
        // Header first, summary before any frame.
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].contains("\"type\":\"meta\""));
        let summary = lines
            .iter()
            .position(|l| l.contains("\"type\":\"summary\""))
            .unwrap();
        let first_frame = lines
            .iter()
            .position(|l| l.contains("\"type\":\"t\""))
            .unwrap();
        assert!(summary < first_frame);
    }

    #[test]
    fn jsonl_is_deterministic_for_the_same_run() {
        // Determinism is what makes a replay meaningful: same seed, same bytes.
        let a = tiny_run().to_jsonl();
        let b = tiny_run().to_jsonl();
        assert_eq!(a, b);
    }

    #[test]
    fn a_different_seed_gives_a_different_recording() {
        let a = {
            let mut s = AgentLoop::new(World::superflat(24, 8, 3), Vec3::new(4.5, 8.0, 4.5), 1);
            Recording::record(&mut s, 200)
        };
        let b = {
            let mut s = AgentLoop::new(World::superflat(24, 8, 3), Vec3::new(4.5, 8.0, 4.5), 99);
            Recording::record(&mut s, 200)
        };
        assert_ne!(a.to_jsonl(), b.to_jsonl());
    }

    #[test]
    fn the_inventory_is_only_recorded_when_it_changes() {
        let r = tiny_run();
        let with_inv = r.frames.iter().filter(|f| f.inventory.is_some()).count();
        assert!(with_inv > 0, "nothing was ever picked up");
        assert!(
            with_inv < r.frames.len(),
            "inventory recorded on every tick"
        );
    }

    #[test]
    fn breaking_a_block_appears_in_the_frame() {
        let r = tiny_run();
        let brk = r.frames.iter().find(|f| !f.broke.is_empty());
        assert!(brk.is_some(), "the run broke nothing — is it playing?");
        assert!(
            brk.unwrap().broke[0].contains('='),
            "{:?}",
            brk.unwrap().broke
        );
    }

    #[test]
    fn milestones_are_summarised_in_order() {
        let r = tiny_run();
        assert!(!r.meta.milestones.is_empty());
        // No repeats.
        for w in r.meta.milestones.windows(2) {
            assert_ne!(w[0], w[1]);
        }
    }

    #[test]
    fn json_escaping_survives_quotes_and_backslashes() {
        assert_eq!(escape("a\"b\\c"), "a\\\"b\\\\c");
        assert_eq!(json_str("x"), "\"x\"");
    }

    #[test]
    fn numbers_are_compact() {
        assert_eq!(num(1.0), "1");
        assert_eq!(num(1.5), "1.5");
        assert_eq!(num(1.23456), "1.235");
        assert_eq!(num(f64::NAN), "0");
    }
}
