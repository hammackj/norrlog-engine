//! The reports gathered in `engine/reports.rs`: what hit you, what is kept
//! between sessions, the item database, the session roll-up and the smaller
//! lookups beside them.

use super::*;

/// Two fights ten minutes apart, the second still open: a giant in the
/// first, a spirit and a giant in the second.
fn two_fights() -> Engine {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a giant for 10 points of damage.",
            "[Tue Jul 28 14:00:01 2026] A giant hits YOU for 200 points of damage.",
            "[Tue Jul 28 14:00:02 2026] A giant tries to hit YOU, but misses!",
            "[Tue Jul 28 14:00:03 2026] A giant tries to hit YOU, but YOU dodge!",
            "[Tue Jul 28 14:00:04 2026] You have slain a giant!",
            "[Tue Jul 28 14:10:00 2026] You slash a thunder spirit for 10 points of damage.",
            "[Tue Jul 28 14:10:01 2026] A thunder spirit hits YOU for 30 points of damage.",
            "[Tue Jul 28 14:10:02 2026] You have taken 20 damage from Choking by a thunder spirit.",
            "[Tue Jul 28 14:10:03 2026] A giant hits YOU for 50 points of damage.",
        ],
    );
    e
}

#[test]
fn incoming_adds_every_fight_including_the_open_one() {
    let e = two_fights();
    assert_eq!(e.encounters().len(), 1);
    assert!(e.current_encounter().is_some(), "the second fight is open");

    let r = e.incoming_report(None);
    assert_eq!(r.encounter_id, None);
    assert_eq!(r.total, 300);
    assert_eq!(r.hits_taken, 4);
    assert_eq!(r.attacks_missed, 1);
    assert_eq!(r.attacks_avoided, 1);
    assert!((r.avoidance_rate - 2.0 / 6.0).abs() < 1e-9);
    assert_eq!(r.biggest_hit, 200);
    assert_eq!(r.biggest_hit_from.as_deref(), Some("hits"));

    // Largest first; the giant's two fights are one row (see
    // `incoming_sources_fold_casing_across_fights`).
    assert_eq!(r.by_source[0].name, "a giant");
    assert_eq!(r.by_source[0].total, 250);
    let spirit = r
        .by_source
        .iter()
        .find(|s| s.name == "a thunder spirit")
        .expect("the spirit");
    assert_eq!(spirit.total, 50, "its melee and its DoT");
    assert_eq!(spirit.hits, 0, "a source row carries a total only");
    let shares: f64 = r.by_source.iter().map(|s| s.share).sum();
    assert!((shares - 1.0).abs() < 1e-9, "shares add up: {shares}");

    // Melee across both fights merges; the max is the largest single hit.
    let hits = r.by_ability.iter().find(|a| a.name == "hits").unwrap();
    assert_eq!((hits.total, hits.hits, hits.max), (280, 3, 200));
    assert!((hits.avg - 280.0 / 3.0).abs() < 1e-9);
    let kinds: Vec<_> = r
        .by_kind
        .iter()
        .map(|k| (k.name.as_str(), k.total))
        .collect();
    assert_eq!(kinds, [("melee", 280), ("dot", 20)]);
}

/// A fight folds "A giant" and "a giant" into one attacker under the
/// spelling it saw first, so one creature can be either across fights
/// ("You slash a giant" opens one, "A giant hits YOU" another); the report
/// folds them again.
#[test]
fn incoming_sources_fold_casing_across_fights() {
    let e = two_fights();
    let r = e.incoming_report(None);
    let giants: Vec<_> = r
        .by_source
        .iter()
        .filter(|s| s.name.eq_ignore_ascii_case("a giant"))
        .map(|s| (s.name.as_str(), s.total))
        .collect();
    assert_eq!(giants.len(), 1, "one attacker, not two: {giants:?}");
    assert_eq!(giants[0].1, 250);
}

#[test]
fn incoming_for_one_fight_finds_it_closed_or_open() {
    let e = two_fights();
    let closed = e.encounters()[0].id;
    let r = e.incoming_report(Some(closed));
    assert_eq!(r.encounter_id, Some(closed));
    assert_eq!(r.total, 200);
    assert_eq!(r.by_source.len(), 1);

    let open = e.current_encounter().unwrap().id;
    assert_ne!(open, closed);
    let r = e.incoming_report(Some(open));
    assert_eq!(r.total, 100, "the fight still going is answered too");
    assert_eq!(r.biggest_hit, 50);
    assert_eq!(r.attacks_missed, 0);

    // A fight nobody had: nothing, and no division by zero.
    let r = e.incoming_report(Some(9_999));
    assert_eq!(r.total, 0);
    assert!(r.by_ability.is_empty() && r.by_kind.is_empty() && r.by_source.is_empty());
    assert_eq!(r.avoidance_rate, 0.0);
    assert_eq!(r.biggest_hit_from, None);
}

/// A fight with nothing of yours in it has no "you" to read from.
#[test]
fn incoming_skips_fights_you_were_not_in() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] A giant hits Reklar for 900 points of damage."],
    );
    let r = e.incoming_report(None);
    assert_eq!(r.total, 0);
    assert_eq!(r.hits_taken, 0);
    assert!(r.avoidance_rate.is_finite());
}

/// The session roll-up divides by time in combat, not by the evening.
#[test]
fn the_session_rate_is_per_second_of_combat() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered West Commonlands.",
            "[Tue Jul 28 14:00:00 2026] You slash a rat for 100 points of damage.",
            "[Tue Jul 28 14:00:10 2026] You slash a rat for 100 points of damage.",
            "[Tue Jul 28 14:00:10 2026] You have slain a rat!",
            "[Tue Jul 28 14:20:00 2026] You slash a bat for 100 points of damage.",
            "[Tue Jul 28 14:20:10 2026] You slash a bat for 100 points of damage.",
        ],
    );
    let (summary, fights, combat) = e.session_summary(false);
    assert_eq!(fights, 2);
    let expected: i64 = e
        .encounters()
        .iter()
        .chain(e.current_encounter())
        .map(|f| f.duration())
        .sum();
    assert_eq!(combat, expected.max(1));
    assert_eq!(summary.duration, combat);
    assert!(
        (summary.your_dps - 400.0 / combat as f64).abs() < 1e-6,
        "{} over {combat}s",
        summary.your_dps
    );
    assert_eq!(summary.title, "This session");
    // The meter rows are re-based the same way.
    let you = summary
        .meter
        .iter()
        .find(|r| r.name == "Tharn")
        .unwrap_or_else(|| panic!("{:?}", summary.meter));
    assert!((you.dps - summary.your_dps).abs() < 1e-6);

    let (zoned, _, _) = e.session_summary(true);
    assert_eq!(zoned.title, "West Commonlands");
}

#[test]
fn a_session_with_no_zone_is_titled_this_zone() {
    let mut e = engine();
    let (s, fights, combat) = e.session_summary(true);
    assert_eq!(s.title, "this zone");
    assert_eq!((fights, combat), (0, 1), "never a zero denominator");
    assert_eq!(s.your_dps, 0.0);

    // Fights in another zone than the current one are left out.
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered West Commonlands.",
            "[Tue Jul 28 14:00:00 2026] You slash a rat for 100 points of damage.",
            "[Tue Jul 28 14:00:01 2026] You have slain a rat!",
            "[Tue Jul 28 14:01:00 2026] You have entered East Commonlands.",
        ],
    );
    let (_, here, _) = e.session_summary(true);
    let (_, all, _) = e.session_summary(false);
    assert_eq!((here, all), (0, 1));
}

#[test]
fn closed_fights_are_found_by_id_and_open_ones_are_not() {
    let e = two_fights();
    let closed = e.encounters()[0].id;
    assert_eq!(e.encounter(closed).map(|f| f.id), Some(closed));
    let open = e.current_encounter().unwrap().id;
    assert!(e.encounter(open).is_none(), "only completed fights");
}

/// The procs report rates a proc against the classes you declared, at the
/// level each was last seen at.
#[test]
fn the_proc_report_counts_combat_time_with_a_declared_loadout() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] Spell set WAR / BRD / DRU loaded.",
            "[Tue Jul 28 14:00:01 2026] You slash a rat for 10 points of damage.",
            "[Tue Jul 28 14:00:11 2026] You slash a rat for 10 points of damage.",
            "[Tue Jul 28 14:00:11 2026] You have slain a rat!",
            "[Tue Jul 28 14:05:00 2026] You slash a bat for 10 points of damage.",
            "[Tue Jul 28 14:05:05 2026] You slash a bat for 10 points of damage.",
        ],
    );
    let r = e.proc_report();
    let combat: i64 = e
        .encounters()
        .iter()
        .chain(e.current_encounter())
        .map(|f| f.duration())
        .sum();
    assert_eq!(
        r.combat_seconds, combat,
        "both fights, the open one included"
    );
    assert!(combat > 0);
}

#[test]
fn small_lookups_answer_from_the_log() {
    let mut e = Engine::with_game("Tharn".into(), SpellDb::empty(), Game::EverQuestLegends);
    assert_eq!(e.game(), Game::EverQuestLegends);
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage.",
            "[Tue Jul 28 14:00:01 2026] You have slain a rat!",
            "[Tue Jul 28 14:00:02 2026] You receive 3 copper from the corpse.",
        ],
    );
    assert_eq!(e.snapshot(0).totals.kills, 1);
}
