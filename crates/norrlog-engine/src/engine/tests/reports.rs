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

#[test]
fn history_keeps_boss_kills_with_their_fight_and_every_fight_of_yours() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Fri Jul 31 12:00:00 2026] You have entered Nagafen's Lair - Solo 3 (Fused).",
            "[Fri Jul 31 12:00:10 2026] You slash Lord Nagafen for 400 points of damage.",
            "[Fri Jul 31 12:00:20 2026] You slash Lord Nagafen for 600 points of damage.",
            "[Fri Jul 31 12:00:30 2026] You have slain Lord Nagafen!",
            // A trash fight, and one you only watched.
            "[Fri Jul 31 12:10:00 2026] You slash a rat for 40 points of damage.",
            "[Fri Jul 31 12:10:02 2026] You have slain a rat!",
            "[Fri Jul 31 12:20:00 2026] A giant hits Reklar for 900 points of damage.",
        ],
    );
    let (kills, encs, levels, aa) = e.history_to_persist();

    assert_eq!(kills.len(), 1);
    let k = &kills[0];
    assert_eq!(k.boss, "Lord Nagafen");
    assert_eq!(k.difficulty, 3);
    assert!(k.solo);
    assert_eq!(k.zone, "Nagafen's Lair - Solo 3 (Fused)");
    assert_eq!(k.your_damage, 1000, "matched to the fight it ended");
    assert!(k.duration > 0);
    assert!((k.your_dps - 1000.0 / k.duration as f64).abs() < 1e-6);
    assert_eq!(k.build, "", "no build is known: none is made up");

    // The boss fight and the rat, not the fight you only watched.
    assert_eq!(encs.len(), 2, "{encs:?}");
    assert_eq!(encs[0].your_damage, 1000);
    assert_eq!(encs[0].kills, 1);
    assert_eq!(encs[0].zone, "Nagafen's Lair - Solo 3 (Fused)");
    assert_eq!(encs[1].your_damage, 40);
    assert!(levels.is_empty());
    assert!(aa.is_empty());
}

#[test]
fn history_keeps_only_completed_levels_and_the_client_rank_of_aa() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] Spell set WAR / BRD / DRU loaded.",
            "[Tue Jul 28 14:00:01 2026] You have gained a level! Welcome to level 20!",
            "[Tue Jul 28 14:30:00 2026] You have gained a level! Welcome to level 21!",
            "[Tue Jul 28 14:31:00 2026] You have improved Symphonic Aura: Enabled 2 at a cost of 3 ability points.",
            "[Tue Jul 28 14:32:00 2026] You have gained the ability \"Warriors Endurance\" at a cost of 2 ability points.",
        ],
    );
    let (kills, encs, levels, aa) = e.history_to_persist();
    assert!(kills.is_empty() && encs.is_empty());

    // Level 20 ran from one level-up to the next; level 21 is still going.
    assert_eq!(levels.len(), 1, "{levels:?}");
    let l = &levels[0];
    assert_eq!(l.level, 20);
    assert_eq!(l.ended - l.started, 30 * 60 - 1);
    assert_eq!(l.build, "WAR/DRU/BRD", "canonical order, not the set's");
    let zones: serde_json::Value = serde_json::from_str(&l.zones).expect("zones are JSON");
    assert!(zones.is_array());

    let aura = aa
        .iter()
        .find(|(name, ..)| name == "Symphonic Aura")
        .unwrap_or_else(|| panic!("{aa:?}"));
    assert_eq!(aura.1, 2, "the client's rung, not the real rank");
    assert_eq!(aura.2, 3);
}

/// The `/alt list` dump is matched against what was bought, under the
/// client's numbering and whatever the casing.
#[test]
fn the_aa_report_matches_the_dump_to_purchases() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have gained the ability \"Combat Fury\" at a cost of 2 ability points.",
            "[Tue Jul 28 14:01:00 2026] Ability #40: Combat Fury",
            "[Tue Jul 28 14:01:00 2026] Cost per Level: 2",
            "[Tue Jul 28 14:01:00 2026] Ability #40: Combat Fury",
            "[Tue Jul 28 14:01:00 2026] Cost per Level: 3",
            "[Tue Jul 28 14:01:00 2026] Ability #41: Never Bought",
            "[Tue Jul 28 14:01:00 2026] Cost per Level: 5",
            "[Tue Jul 28 14:01:01 2026] You slash a rat for 4 points of damage.",
        ],
    );
    let r = e.aa_report();
    let fury = r
        .abilities
        .iter()
        .find(|a| a.name == "Combat Fury")
        .unwrap();
    assert_eq!(fury.ranks.len(), 2);
    assert_eq!(fury.owned_rank, 1);
    assert_eq!(fury.spent, 2);
    assert_eq!(fury.cost_to_finish, Some(3));
    let other = r
        .abilities
        .iter()
        .find(|a| a.name == "Never Bought")
        .unwrap();
    assert_eq!((other.owned_rank, other.spent), (0, 0));
}

#[test]
fn considers_fold_by_name_and_count_each_level() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] A noxious spider scowls at you, ready to attack -- looks kind of dangerous. (Lvl: 24)",
            "[Tue Jul 28 14:00:05 2026] a noxious spider scowls at you, ready to attack -- looks kind of dangerous. (Lvl: 24)",
            "[Tue Jul 28 14:00:10 2026] A noxious spider - a rare creature - scowls at you, ready to attack -- looks kind of dangerous. (Lvl: 26)",
        ],
    );
    let seen = e.considers_seen();
    assert_eq!(seen.len(), 1, "one creature, whatever the casing: {seen:?}");
    let (levels, rare) = seen.values().next().unwrap();
    assert_eq!(levels.get(&24), Some(&2));
    assert_eq!(levels.get(&26), Some(&1));
    assert!(*rare, "one rare sighting marks it rare");
}

#[test]
fn considers_seen_is_empty_without_a_consider() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You slash a rat for 4 points of damage."],
    );
    assert!(e.considers_seen().is_empty());
}

/// What the log saw of an item -- bought, combined, consumed -- joins the
/// book's entry rather than making a second one.
#[test]
fn the_item_database_joins_observed_trade_to_the_book() {
    use norrlog_core::recipe::RecipeBook;
    let book = RecipeBook::parse(
        r#"{"recipes": [{"product": "Fizzwick Ale", "skill": "Brewing",
            "game": "everquest-legends",
            "components": [{"item": "Fenugreek"}, {"item": "Water Flask"}]}],
            "tools": ["Brew Barrel"]}"#,
    )
    .unwrap();
    let mut e = Engine::with_game("Tharn".into(), SpellDb::empty(), Game::EverQuestLegends);
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You purchased 4 Water Flask from Merchant Quillby for 8 copper.",
            "[Tue Jul 28 14:01:00 2026] Consumed 1 x Fenugreek (leaving 9) from your personal depot.",
            "[Tue Jul 28 14:01:00 2026] You have fashioned the items together to create something new: fizzwick ale.",
            "[Tue Jul 28 14:01:05 2026] You lacked the skills to fashion Fizzwick Ale.",
        ],
    );
    let db = e.item_database_from(&book, &book.for_game(Game::EverQuestLegends));
    assert_eq!(db.character, "Tharn");
    let item = |name: &str| {
        db.items
            .iter()
            .find(|i| i.item.eq_ignore_ascii_case(name))
            .unwrap_or_else(|| panic!("{name} missing from {:?}", db.items))
    };
    let names: Vec<_> = db.items.iter().map(|i| i.item.to_lowercase()).collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "sorted by name");
    assert_eq!(
        names.iter().filter(|n| *n == "fizzwick ale").count(),
        1,
        "the combine joined the book's entry"
    );

    let ale = item("Fizzwick Ale");
    assert_eq!(ale.combines, 2);
    assert_eq!(ale.combine_successes, 1);
    assert_eq!(ale.skill.as_deref(), Some("Brewing"));
    assert_eq!(ale.made_by.len(), 1);

    let flask = item("Water Flask");
    assert_eq!(flask.merchant_copper, Some(2));
    assert_eq!(flask.bought, 4);
    assert_eq!(flask.used_in, ["Fizzwick Ale"]);
    assert_eq!(item("Fenugreek").consumed, 1);
    assert!(item("Brew Barrel").tool);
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
    let replays = e.replay_report(e.now());
    assert!(replays.running.is_empty() && replays.ready.is_empty());
    let coin: u64 = e.coin().by_kind_since(0).values().sum();
    assert_eq!(coin, 3);
    // A death that nobody measured the health of gives no sample.
    assert!(e
        .bestiary_health_samples()
        .iter()
        .all(|s| s.name != "a rat"));
}

/// An item the book does not know still gets a row from what the log saw:
/// the skill its combine raised, and what dropped it. Two recipes for one
/// product list a shared component's use once.
#[test]
fn the_item_database_takes_what_the_book_lacks_from_the_log() {
    use norrlog_core::recipe::RecipeBook;
    let book = RecipeBook::parse(
        r#"{"recipes": [
            {"product": "Dusky Loaf", "skill": "Baking", "game": "everquest-legends",
             "components": [{"item": "Ash Flour"}]},
            {"product": "Dusky Loaf", "skill": "Baking", "game": "everquest-legends",
             "components": [{"item": "ash flour"}, {"item": "Salt Pinch"}]}]}"#,
    )
    .unwrap();
    let mut e = Engine::with_game("Tharn".into(), SpellDb::empty(), Game::EverQuestLegends);
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a mire toad for 40 points of damage.",
            "[Tue Jul 28 14:00:01 2026] You have slain a mire toad!",
            "[Tue Jul 28 14:00:02 2026] --You have looted a Toad Gizzard from a mire toad's corpse.--",
            "[Tue Jul 28 14:05:00 2026] You have fashioned the items together to create something new: Gizzard Pie.",
            "[Tue Jul 28 14:05:00 2026] You have become better at Baking! (31)",
        ],
    );
    let db = e.item_database_from(&book, &book.for_game(Game::EverQuestLegends));
    let item = |name: &str| {
        db.items
            .iter()
            .find(|i| i.item == name)
            .unwrap_or_else(|| panic!("{name} missing from {:?}", db.items))
    };
    let pie = item("Gizzard Pie");
    assert!(pie.made_by.is_empty(), "not in the book");
    assert_eq!(pie.skill.as_deref(), Some("Baking"), "from the skill-up");
    assert_eq!((pie.combines, pie.combine_successes), (1, 1));

    let gizzard = item("Toad Gizzard");
    assert_eq!(gizzard.dropped_by.len(), 1, "{:?}", gizzard.dropped_by);
    assert!(gizzard.skill.is_none());

    assert_eq!(item("Ash Flour").used_in, ["Dusky Loaf"], "listed once");
    assert_eq!(item("Dusky Loaf").made_by.len(), 2);
    assert!(
        db.kills
            .iter()
            .any(|(n, k)| n.eq_ignore_ascii_case("a mire toad") && *k == 1),
        "{:?}",
        db.kills
    );

    // The same, as the public wrappers give it.
    assert_eq!(e.tradeskill_report().crafts.len(), 1);
    let full = e.item_database();
    assert!(full.items.iter().any(|i| i.item == "Gizzard Pie"));
    assert_eq!(full.game, Game::EverQuestLegends);
}
