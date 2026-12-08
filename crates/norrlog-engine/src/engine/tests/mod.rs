//! Engine tests, one module for each part of what the engine reports.

use super::*;
use norrlog_core::bestiary::CreatureKind;

mod combat_reports;
mod live_clock;
mod loot;
mod persistence;
mod progress;
mod reports;
mod snapshot;

fn engine() -> Engine {
    Engine::new("Tharn".to_string(), SpellDb::empty())
}

/// A settings directory of its own for one test.
fn settings_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "norrlog-engine-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Every fight summed from scratch: what the totals were before the
/// settled sums, and what they must still equal.
fn walked(e: &Engine) -> FightSums {
    let mut sums = FightSums::default();
    for f in e.encounters.iter().chain(e.tracker.current()) {
        sums.add(f, &e.player);
    }
    sums
}

/// Write `e` out and read it back, as a checkpoint does.
fn round_trip(e: &Engine) -> Engine {
    serde_json::from_str(&serde_json::to_string(e).unwrap()).unwrap()
}

fn feed(e: &mut Engine, lines: &[&str]) {
    for l in lines {
        e.push_line(l);
    }
}
