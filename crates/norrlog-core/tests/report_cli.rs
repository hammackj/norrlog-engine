//! `norrlog-report` run on small logs: whole-log loot and coin totals.

use std::path::PathBuf;
use std::process::Command;

/// Write `lines` to a log of its own and run the report on it.
fn report(tag: &str, lines: &[&str]) -> String {
    let dir = std::env::temp_dir().join(format!(
        "norrlog-report-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let log: PathBuf = dir.join("eqlog_Testchar_test.txt");
    std::fs::write(&log, lines.join("\n") + "\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_norrlog-report"))
        .arg(&log)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).ok();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// The value printed against a totals label.
fn total<'a>(out: &'a str, label: &str) -> &'a str {
    out.lines()
        .find(|l| l.starts_with(label))
        .unwrap_or_else(|| panic!("no {label} in\n{out}"))
        .split_once(':')
        .unwrap()
        .1
        .trim()
}

/// Loot and coin with no fight open: there is no encounter to carry them,
/// and the totals summed only encounters, so they read 0.
#[test]
fn loot_and_coin_outside_a_fight_are_counted() {
    let out = report(
        "alone",
        &[
            "[Tue Jul 28 14:00:00 2026] --You have looted a Fire Beetle Eye from a fire beetle's corpse.--",
            "[Tue Jul 28 14:00:01 2026] You receive 12 platinum, 3 silver and 4 copper from the corpse.",
        ],
    );
    assert_eq!(total(&out, "encounters"), "0");
    assert_eq!(total(&out, "items looted"), "1");
    assert_eq!(total(&out, "coin"), "12.03 platinum");
}

/// Loot during a fight and loot after it has closed: each counted once.
#[test]
fn loot_in_and_after_a_fight_is_counted_once() {
    let out = report(
        "after",
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a fire beetle for 20 points of damage.",
            "[Tue Jul 28 14:00:01 2026] You have slain a fire beetle!",
            "[Tue Jul 28 14:00:02 2026] --You have looted a Fire Beetle Eye from a fire beetle's corpse.--",
            "[Tue Jul 28 14:00:02 2026] You receive 1 platinum from the corpse.",
            // Long enough after that the fight has closed.
            "[Tue Jul 28 14:30:00 2026] --You have looted a Fire Beetle Leg from a fire beetle's corpse.--",
            "[Tue Jul 28 14:30:01 2026] You receive 2 platinum from the corpse.",
        ],
    );
    assert_eq!(total(&out, "encounters"), "1");
    assert_eq!(total(&out, "items looted"), "2");
    assert_eq!(total(&out, "coin"), "3.00 platinum");
}
