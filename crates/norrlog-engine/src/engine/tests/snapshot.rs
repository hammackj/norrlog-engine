//! The snapshot's smaller panels, the tick, and the engine's odds and ends:
//! errors, the event queue, tells read on their own.

use super::*;

/// An engine whose spell file has one self buff, "Glimmerhide".
fn buff_engine() -> Engine {
    use norrlog_core::class::{CLASS_CANNOT_CAST, CLASS_COUNT};
    use norrlog_core::spell::Spell;
    let buff = Spell {
        id: 9001,
        name: "Glimmerhide".into(),
        cast_time_ms: 0,
        recovery_ms: 0,
        recast_ms: 0,
        duration_formula: 3,
        duration_cap: 100,
        mana: 0,
        landed_on_you: Some("Your skin glimmers faintly.".into()),
        landed_on_other: None,
        fades: Some("Your skin stops glimmering.".into()),
        class_levels: [CLASS_CANNOT_CAST; CLASS_COUNT],
        good_effect: 1,
        category_id: 1,
        timer: 0,
        is_charm: false,
        linked: Vec::new(),
        procs: Vec::new(),
    };
    let mut m = std::collections::HashMap::new();
    m.insert(buff.id, buff);
    Engine::new("Tharn".to_string(), SpellDb::from_spells(m))
}

#[test]
fn a_buff_reaches_the_snapshot_with_its_mark() {
    let mut e = buff_engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] Your skin glimmers faintly."],
    );
    let s = e.snapshot(1);
    assert_eq!(s.buffs.len(), 1, "{:?}", s.buffs);
    let b = &s.buffs[0];
    assert_eq!(b.name, "Glimmerhide");
    assert_eq!(b.spell_id, 9001);
    assert_eq!(b.mark, None);
    assert!(b.beneficial);
    assert_eq!(b.total, b.remaining, "nothing has elapsed yet");
    assert!(b.total.is_some_and(|t| t > 0));

    // Marked permanent, with no settings directory: in effect at once,
    // and saved nowhere.
    e.set_buff_mark("Glimmerhide", Some(BuffMark::Permanent))
        .unwrap();
    let s = e.snapshot(1);
    let b = &s.buffs[0];
    assert_eq!(b.mark.as_deref(), Some("permanent"));
    assert!(b.permanent);

    e.set_buff_mark("Glimmerhide", Some(BuffMark::Aura))
        .unwrap();
    let s = e.snapshot(1);
    let marked = s
        .buffs
        .iter()
        .chain(&s.auras)
        .find(|b| b.name == "Glimmerhide");
    assert_eq!(
        marked.and_then(|b| b.mark.as_deref()),
        Some("aura"),
        "{s:?}"
    );

    // Faded: gone from the snapshot.
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:30 2026] Your skin stops glimmering."],
    );
    let s = e.snapshot(1);
    assert!(s
        .buffs
        .iter()
        .chain(&s.auras)
        .all(|b| b.name != "Glimmerhide"));
}

/// A fight that ends in silence is closed by the tick while live, and
/// left alone while the backlog is still being read.
#[test]
fn the_tick_closes_a_quiet_fight_only_when_live() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage."],
    );
    e.tick();
    assert!(e.current_encounter().is_some(), "the backlog has no clock");
    assert!(e.encounters().is_empty());

    e.set_live(true);
    e.tick();
    assert!(e.current_encounter().is_some(), "not quiet for long yet");

    // A minute of silence since the line arrived.
    e.newest_arrived = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(60));
    e.tick();
    assert!(e.current_encounter().is_none());
    assert_eq!(e.encounters().len(), 1);
    assert_eq!(e.snapshot(5).recent.len(), 1);
    // A second tick has nothing left to close.
    e.tick();
    assert_eq!(e.encounters().len(), 1);
}

/// The event queue drops the oldest once a client stops reading.
#[test]
fn the_event_queue_keeps_only_the_newest() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage."],
    );
    e.set_live(true);
    let n = Engine::MOST_PENDING_EVENTS + 10;
    for i in 0..n {
        e.push_line(&format!(
            "[Tue Jul 28 14:00:{:02} 2026] You have entered Zone {i}.",
            i % 60
        ));
    }
    let got = e.take_events();
    assert_eq!(got.len(), Engine::MOST_PENDING_EVENTS);
    assert!(e.take_events().is_empty());
}

/// A checkpoint's charm failure reads back only with a kind it knows.
#[test]
fn a_charm_failure_reads_back_with_a_known_kind_only() {
    let ok: CharmFailure = serde_json::from_str(
        r#"{"at": 5, "target": "a gnoll", "kind": "immune", "spell": "Beguile"}"#,
    )
    .unwrap();
    assert_eq!(ok.kind, "immune");
    assert_eq!(ok.target, "a gnoll");
    let round: CharmFailure = serde_json::from_str(&serde_json::to_string(&ok).unwrap()).unwrap();
    assert_eq!(round.kind, ok.kind);

    let bad = serde_json::from_str::<CharmFailure>(
        r#"{"at": 5, "target": "a gnoll", "kind": "bored", "spell": "Beguile"}"#,
    );
    assert!(bad.is_err());
    let missing = serde_json::from_str::<CharmFailure>(r#"{"at": 5, "kind": "immune"}"#);
    assert!(missing.is_err());
}

#[test]
fn no_game_directory_means_no_spells() {
    assert_eq!(Engine::load_spell_db(None).len(), 0);
    let dir = settings_dir("no-spells");
    assert_eq!(
        Engine::load_spell_db(Some(&dir)).len(),
        0,
        "a directory without the spell file"
    );
    std::fs::remove_dir_all(dir).ok();
    assert_eq!(engine().spell_db().len(), 0);
}

#[test]
fn the_zone_place_drops_the_instance_suffix() {
    let mut e = engine();
    assert_eq!(e.zone_place(), None);
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You have entered Nagafen's Lair - Solo 3 (Fused)."],
    );
    let place = e.zone_place().expect("a place");
    assert_eq!(place, e.snapshot(1).zone_place.unwrap());
    assert!(!place.contains("Solo"), "{place}");
}

#[test]
fn alert_rules_are_put_replaced_and_removed_by_id() {
    let rule = |id: &str, text: &str| AlertRule {
        id: id.to_string(),
        name: id.to_string(),
        enabled: true,
        trigger: norrlog_core::alert::Trigger::Contains {
            text: text.to_string(),
        },
        sound: norrlog_core::alert::Sound::Chime,
        speak: false,
        say: None,
        cooldown: 0,
        timer: 0,
        group: Vec::new(),
        error: None,
    };
    let mut e = engine();
    e.put_alert_rule(rule("a", "hits YOU"));
    e.put_alert_rule(rule("b", "tells you"));
    e.put_alert_rule(rule("a", "slain"));
    let ids: Vec<_> = e.alert_rules().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids.len(), 2, "the same id replaces: {ids:?}");
    let a = e.alert_rules().iter().find(|r| r.id == "a").unwrap();
    assert!(
        matches!(&a.trigger, norrlog_core::alert::Trigger::Contains { text } if text == "slain")
    );
    e.remove_alert_rule("a");
    e.remove_alert_rule("nobody");
    let ids: Vec<_> = e.alert_rules().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["b"]);
}

/// Dying is counted in the snapshot's totals, closed fights and open.
#[test]
fn deaths_reach_the_totals() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a giant for 10 points of damage.",
            "[Tue Jul 28 14:00:01 2026] A giant hits YOU for 900 points of damage.",
            "[Tue Jul 28 14:00:02 2026] You have been slain by a giant!",
        ],
    );
    let t = e.snapshot(1).totals;
    let v = serde_json::to_value(&t).unwrap();
    assert_eq!(v["deaths"].as_u64(), Some(1), "{v}");
    assert_eq!(e.incoming_report(None).deaths, 1);
}

/// A rare a consider named dies in your own instance: the snapshot times
/// its respawn while you are there, Kunark's longer than classic's. A
/// creature never called rare, or one dying in the open zone, is not timed.
#[test]
fn a_rare_killed_in_your_instance_is_timed_on_the_snapshot() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Mon Dec 28 10:00:00 2026] You have entered Karnor's Castle - Solo.",
            "[Mon Dec 28 10:00:05 2026] A drolvarg captain - a rare creature - scowls at you, ready to attack -- looks kind of dangerous. (Lvl: 52)",
            "[Mon Dec 28 10:00:10 2026] You slash a drolvarg captain for 100 points of damage.",
            "[Mon Dec 28 10:00:20 2026] You have slain a drolvarg captain!",
            "[Mon Dec 28 10:00:30 2026] You slash a drolvarg warrior for 100 points of damage.",
            "[Mon Dec 28 10:00:40 2026] You have slain a drolvarg warrior!",
        ],
    );
    let s = e.snapshot(5);
    assert_eq!(s.rare_timers.len(), 1, "{:?}", s.rare_timers);
    let t = &s.rare_timers[0];
    assert_eq!(t.name.to_lowercase(), "a drolvarg captain");
    assert_eq!(t.respawn - t.killed, 22 * 60);

    feed(
        &mut e,
        &["[Mon Dec 28 10:02:00 2026] You have entered Karnor's Castle."],
    );
    assert!(e.snapshot(5).rare_timers.is_empty(), "not shown outside");
}

/// A crawl run counts the rares killed in it, yours or not, and only rares.
#[test]
fn a_crawl_run_counts_its_rare_kills() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Mon Dec 28 10:00:00 2026] You have entered Karnor's Castle - Solo (Difficulty 2).",
            "[Mon Dec 28 10:00:05 2026] A drolvarg captain - a rare creature - scowls at you, ready to attack -- looks kind of dangerous. (Lvl: 52)",
            "[Mon Dec 28 10:00:20 2026] You have slain a drolvarg captain!",
            "[Mon Dec 28 10:00:40 2026] You have slain a drolvarg warrior!",
            "[Mon Dec 28 10:01:00 2026] A drolvarg captain has been slain by Ossk!",
            "[Mon Dec 28 10:05:00 2026] You have completed the Dungeon Crawl and earned reward loot!",
        ],
    );
    let runs = e.crawl_runs();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!((runs[0].kills, runs[0].rare_kills), (2, 2));
}
