//! Record a simulator run to a file you can watch.
//!
//! ```sh
//! cargo run -p mcbot-sim --bin record -- out/session.jsonl
//! cargo run -p mcbot-sim --bin record -- out/session.jsonl --scenario armour --ticks 60000
//! ```
//!
//! Scenarios are the interesting behaviours, so the replay shows something worth
//! watching rather than 300 idle ticks:
//!
//! | scenario | what you see |
//! |---|---|
//! | `wood` | finds a tree, chops it, makes a table and a pickaxe |
//! | `armour` | the whole chain to full iron armour |
//! | `versions` | 1.16.5 vs 1.17 side by side (iron ore drops differently) |
//! | `lobby` | lands in a hub, notices, and asks for help |
//!
//! Recording is deterministic: the same scenario and seed produce the same file.

use std::process::ExitCode;

use mc_knowledge::Version;
use mc_types::Vec3;
use mcbot_sim::{AgentLoop, Recording, World};

struct Args {
    out: String,
    scenario: String,
    ticks: Option<u64>,
    seed: u64,
    version: Version,
    stride: u64,
}

fn parse_args() -> Result<Args, String> {
    let mut out = "out/session.jsonl".to_string();
    let mut scenario = "wood".to_string();
    let mut ticks = None;
    let mut seed = 1u64;
    let mut version = Version::Latest;
    let mut stride = 1u64;

    let mut args = std::env::args().skip(1);
    let mut first = true;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--scenario" | "-s" => {
                scenario = args.next().ok_or("--scenario needs a value")?;
            }
            "--ticks" | "-t" => {
                ticks = Some(
                    args.next()
                        .ok_or("--ticks needs a value")?
                        .parse()
                        .map_err(|_| "--ticks must be a number")?,
                );
            }
            "--seed" => {
                seed = args
                    .next()
                    .ok_or("--seed needs a value")?
                    .parse()
                    .map_err(|_| "--seed must be a number")?;
            }
            "--version" | "-v" => {
                let v = args.next().ok_or("--version needs a value")?;
                version = Version::parse(&v).ok_or_else(|| format!("unknown version {v}"))?;
            }
            "--stride" => {
                stride = args
                    .next()
                    .ok_or("--stride needs a value")?
                    .parse()
                    .map_err(|_| "--stride must be a number")?;
            }
            "--help" | "-h" => {
                println!(
                    "usage: record [OUT.jsonl] [--scenario wood|armour|versions|lobby] \
                     [--ticks N] [--seed N] [--version 1.16.5] [--stride N]"
                );
                std::process::exit(0);
            }
            other if first => {
                out = other.to_string();
            }
            other => return Err(format!("unexpected argument {other}")),
        }
        first = false;
    }
    Ok(Args {
        out,
        scenario,
        ticks,
        seed,
        version,
        stride,
    })
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("record: {e}");
            return ExitCode::from(2);
        }
    };

    let mut sim = match args.scenario.as_str() {
        "wood" => AgentLoop::new(
            World::superflat(32, 8, 6),
            Vec3::new(4.5, 8.0, 4.5),
            args.seed,
        ),
        "armour" => AgentLoop::new(
            World::rich_world(24, 8),
            Vec3::new(4.5, 8.0, 4.5),
            args.seed,
        ),
        "lobby" => AgentLoop::new(lobby_world(), Vec3::new(12.5, 8.0, 12.5), args.seed),
        "versions" => {
            // Same world, the version picked on the command line.
            let mut w = World::superflat(24, 8, 2);
            for x in 1..23 {
                for z in 1..23 {
                    for y in 2..4 {
                        let p = mcbot_sim::BlockPos::new(x, y, z);
                        if (x + z + y) % 2 == 0 {
                            w.set(p, "iron_ore");
                        }
                    }
                }
            }
            AgentLoop::new(w, Vec3::new(5.5, 8.0, 5.5), args.seed)
        }
        other => {
            eprintln!("record: unknown scenario {other} (wood, armour, versions, lobby)");
            return ExitCode::from(2);
        }
    }
    .with_version(args.version);

    let ticks = args.ticks.unwrap_or(match args.scenario.as_str() {
        "armour" => 60_000,
        "lobby" => 600,
        _ => 2_000,
    });

    eprintln!(
        "recording scenario={} version={} seed={} ticks<={ticks}",
        args.scenario, args.version, args.seed
    );
    let t0 = std::time::Instant::now();
    let rec = Recording::record_strided(&mut sim, ticks, args.stride);

    let jsonl = rec.to_jsonl();
    if let Some(dir) = std::path::Path::new(&args.out).parent() {
        if !dir.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    if let Err(e) = std::fs::write(&args.out, &jsonl) {
        eprintln!("record: cannot write {}: {e}", args.out);
        return ExitCode::FAILURE;
    }

    eprintln!(
        "wrote {} ({} frames, {:.1} KiB) in {:?}",
        args.out,
        rec.frames.len(),
        jsonl.len() as f64 / 1024.0,
        t0.elapsed()
    );
    eprintln!("milestones: {}", rec.meta.milestones.join(" -> "));
    eprintln!("violations: {}", rec.meta.violations.len());
    eprintln!(
        "\nopen the viewer:  tools/viewer/index.html  (drag {} onto it)",
        args.out
    );
    ExitCode::SUCCESS
}

/// A quartz-and-glass hub: the viewer should show the agent stopping and asking.
fn lobby_world() -> World {
    let mut w = World::new(7);
    for x in 0..24 {
        for z in 0..24 {
            w.set(mcbot_sim::BlockPos::new(x, 7, z), "smooth_quartz");
            w.set(mcbot_sim::BlockPos::new(x, 6, z), "smooth_stone");
            for y in 8..11 {
                if x == 0 || z == 0 || x == 23 || z == 23 {
                    w.set(mcbot_sim::BlockPos::new(x, y, z), "white_stained_glass");
                }
            }
        }
    }
    w
}
