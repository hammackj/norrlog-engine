//! Experience, levels, spell grants, abilities and quest lines.

use super::*;

/// The log states the effect before the cause.
///
/// Three grants, then the line saying which level they came with. Filing
/// each grant as it is read would attribute all three to level 3 -- the
/// level the character was still on -- and be wrong by one everywhere.
#[test]
fn a_grant_is_filed_against_the_level_that_follows_it() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 15:03:13 2026] You have been granted the following spell: Gate.",
            "[Tue Jul 28 15:03:13 2026] You have been granted the following spell: Invisibility.",
            "[Tue Jul 28 15:03:13 2026] Your spellbook has been updated!",
            "[Tue Jul 28 15:03:13 2026] You have gained a level! Welcome to level 4!",
        ],
    );
    let grants = e.grants_to_persist();
    assert_eq!(grants.len(), 2);
    assert!(grants.iter().all(|g| g.level == 4), "{grants:?}");
    assert_eq!(grants[0].spell, "Gate");
}

/// A change of invocation hands over every spell the new classes already
/// qualify for -- two dozen at once, with no level gained. Those are
/// grants too, and the missing level is the answer rather than a gap:
/// they say the spell is given, and nothing about when.
#[test]
fn a_grant_with_no_level_up_keeps_no_level() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 20:32:07 2026] You have been granted the following spell: Snare.",
            "[Tue Jul 28 20:32:07 2026] You have been granted the following spell: Harmony.",
            "[Tue Jul 28 20:32:08 2026] Your spellbook has been updated!",
            // Far enough past for no level-up to be coming.
            "[Tue Jul 28 20:33:00 2026] You slash a giant spider for 10 points of damage.",
        ],
    );
    let grants = e.grants_to_persist();
    assert_eq!(grants.len(), 2);
    assert!(grants.iter().all(|g| g.level == 0), "{grants:?}");
}

/// Memorising a spell into a gem is not being given one.
#[test]
fn memorising_a_spell_is_not_a_grant() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 15:00:00 2026] You have finished memorizing Gate."],
    );
    assert!(e.grants_to_persist().is_empty());
}

/// Log lines tick the Artisan's Prize: a combine, a skill-up, a
/// tradeskill achievement and the Solstice achievement.
#[test]
fn the_artisans_prize_ticks_from_the_log() {
    use norrlog_core::questline::{evaluate, shipped, Extra, LineState};
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered Fungus Grove.",
            "[Tue Jul 28 14:00:01 2026] You have become better at Baking! (16)",
            "[Tue Jul 28 14:00:01 2026] You have fashioned the items together to create something new: Celestial Essence.",
            "[Tue Jul 28 14:00:05 2026] You have completed achievement: Brewing (250)",
            "[Tue Jul 28 14:00:09 2026] You have completed achievement: Earring of the Solstice",
            "[Tue Jul 28 14:01:00 2026] You have entered Plane of Disease.",
            "[Tue Jul 28 14:01:10 2026] You hit Grummus for 500 points of damage.",
            "[Tue Jul 28 14:01:12 2026] You have slain Grummus!",
            "[Tue Jul 28 14:02:00 2026] You caught a Nightmare Cichlid!",
        ],
    );
    let ev = e.questline_evidence();
    assert_eq!(ev.kills.get("grummus"), Some(&1));
    assert_eq!(ev.got.get("nightmare cichlid"), Some(&1));
    let all = shipped();
    let prize = all.iter().find(|q| q.id == "artisans-prize").unwrap();
    let r = evaluate(prize, all, &e.questline_evidence(), &Extra::default());
    fn find<'a>(s: &'a [LineState], label: &str) -> Option<&'a LineState> {
        s.iter().find_map(|l| {
            (l.label == label)
                .then_some(l)
                .or_else(|| find(&l.parts, label))
        })
    }
    assert_eq!(r.skills.get("Baking"), Some(&16));
    assert_eq!(r.skills.get("Brewing"), Some(&250));
    assert!(find(&r.parts, "3. Earring of the Solstice").unwrap().done);
    let skills = find(&r.parts, "7. Skills to 250").unwrap();
    assert!(find(&skills.parts, "Brewing 250").unwrap().done);
    assert!(!find(&skills.parts, "Baking 250").unwrap().done);
    // The essence is counted once, in the first line that wants one
    // outside the finished earring.
    let baking = find(&r.parts, "Baking Supplies").unwrap();
    assert!(!baking.done);
}

/// The client stamps every line it writes except the body of a long
/// alternate-advancement description, which it spills across as many
/// lines as it needs and stamps only the first.
///
/// Those continuations have no timestamp to split off and no rule that
/// would match the prose, so they were dropped and every description
/// longer than a line was truncated to its first. On the sample logs that
/// is 228 of 258 abilities.
#[test]
fn a_long_ability_description_is_not_truncated_to_its_first_line() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] Ability #1501: Companion's Discipline",
            "[Tue Jul 28 14:00:00 2026] Description: This ability moves your companion forward.",
            "As a passive effect it allows you to give your pet advanced commands.",
            "",
            "Hold and Greater Hold - /pet hold -or- /pet ghold",
            "[Tue Jul 28 14:00:00 2026] Cost per Level: 3",
            // A dump stays pending until a line that is not part of one
            // closes it.
            "[Tue Jul 28 14:00:10 2026] Auto attack is on.",
        ],
    );
    let ab = e
        .aa_report()
        .abilities
        .into_iter()
        .find(|a| a.name == "Companion's Discipline")
        .expect("the ability was listed");
    let desc = &ab.ranks[0].description;
    assert!(desc.starts_with("This ability moves your companion forward."));
    assert!(
        desc.contains("advanced commands"),
        "the continuation was dropped: {desc:?}"
    );
    assert!(
        desc.contains("/pet ghold"),
        "a paragraph break ended the description early: {desc:?}"
    );
    // The blank line is a paragraph break, kept as written.
    assert!(desc.contains("\n\n"), "{desc:?}");
}

/// Outside a description block there is nothing sensible to do with an
/// unstamped line, and one must not glue itself onto the last ability
/// that happened to be read.
#[test]
fn a_stray_unstamped_line_is_still_dropped() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] Ability #1: Mend",
            "[Tue Jul 28 14:00:00 2026] Description: Heals you a little.",
            "[Tue Jul 28 14:00:00 2026] Cost per Level: 1",
            "a stray line from a corrupted write",
            "[Tue Jul 28 14:00:05 2026] Ability #2: Sneak",
            "[Tue Jul 28 14:00:05 2026] Description: Moves you quietly.",
            "[Tue Jul 28 14:00:05 2026] Cost per Level: 1",
            "[Tue Jul 28 14:00:10 2026] Auto attack is on.",
        ],
    );
    for a in e.aa_report().abilities {
        for r in a.ranks {
            assert!(
                !r.description.contains("corrupted write"),
                "{}: {:?}",
                a.name,
                r.description
            );
        }
    }
}

#[test]
fn zone_is_tracked() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You have entered West Commonlands."],
    );
    assert_eq!(e.snapshot(5).zone.as_deref(), Some("West Commonlands"));
}

#[test]
fn level_is_tracked() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You have gained a level! Welcome to level 42!"],
    );
    assert_eq!(e.snapshot(5).level, 42);
}

/// The screenshot prompt is about what you could photograph right now,
/// which is a narrower question than the loot tally answers but a wider
/// one than "what is in your bags".
/// The bar reading is where the count goes on from, and it is carried
/// over level-ups rather than dropped.
#[test]
fn the_xp_bar_reading_carries_the_count_until_the_level_changes() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have gained a level! Welcome to level 42!",
            "[Tue Jul 28 14:01:00 2026] You gain experience! (1.500%)",
        ],
    );
    let pct = |e: &Engine| {
        let x = e.snapshot(1).exp;
        ((x.percent * 1000.).round() / 1000., x.calibrated)
    };
    assert_eq!(pct(&e), (1.5, false));

    let bar = e.set_xp_bar(Some(40.)).unwrap().unwrap();
    assert_eq!((bar.level, bar.counted), (42, 1.5));
    assert_eq!(pct(&e), (40., true));
    e.push_line("[Tue Jul 28 14:02:00 2026] You gain experience! (2.250%)");
    assert_eq!(pct(&e), (42.25, true), "the reading plus what came since");
    assert_eq!(e.snapshot(1).exp.counted_percent, 3.75);

    e.push_line("[Tue Jul 28 14:03:00 2026] You have gained a level! Welcome to level 43!");
    e.push_line("[Tue Jul 28 14:04:00 2026] You gain experience! (0.500%)");
    assert_eq!(pct(&e), (0.5, true), "a new level goes on from zero");

    e.set_xp_bar(Some(10.)).unwrap();
    e.set_xp_bar(None).unwrap();
    assert_eq!(pct(&e), (0.5, false), "cleared");
}

/// A NaN clamps to NaN, and was stored: the checkpoint then wrote it as
/// `null` and could not be read back. Both ways in refuse it now, and leave
/// the reading already there alone.
#[test]
fn a_non_finite_bar_reading_is_refused() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have gained a level! Welcome to level 42!",
            "[Tue Jul 28 14:01:00 2026] You gain experience! (1.500%)",
        ],
    );
    let good = e.set_xp_bar(Some(40.)).unwrap().unwrap();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(e.set_xp_bar(Some(bad)).is_err(), "{bad}");
        for bar in [
            XpBar {
                stated: bad,
                ..good
            },
            XpBar {
                counted: bad,
                ..good
            },
        ] {
            assert!(e.restore_xp_bar(bar).is_err(), "{bar:?}");
        }
    }
    let back = round_trip(&e);
    assert_eq!(back.snapshot(1).exp.percent, 40.);
    assert!(back.snapshot(1).exp.calibrated);

    // A finite reading out of range is clamped, as before, and survives.
    e.set_xp_bar(Some(250.)).unwrap();
    assert_eq!(round_trip(&e).snapshot(1).exp.percent, 100.);
}

/// The gain that causes a level-up comes the line after it. The bar
/// reading says how much of it the old level still needed, and only the
/// rest is the new level's: Garrow's 2.683% at 73 left 0.162% on the bar
/// where the log's own count put none.
#[test]
fn a_bar_reading_splits_the_gain_that_crosses_a_level() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have gained a level! Welcome to level 72!",
            "[Tue Jul 28 14:01:00 2026] You gain party experience (with a bonus)! (3.000%)",
        ],
    );
    e.set_xp_bar(Some(97.479)).unwrap();
    assert_eq!(
        e.take_moved_xp_bar(),
        None,
        "set by hand, saved by its caller"
    );
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:05:00 2026] You have gained a level! Welcome to level 73!",
            "[Tue Jul 28 14:05:00 2026] You gain party experience (with a bonus)! (2.683%)",
        ],
    );
    let x = e.snapshot(1).exp;
    assert!(x.calibrated);
    assert!((x.percent - 0.162).abs() < 1e-9, "{}", x.percent);
    e.push_line("[Tue Jul 28 14:06:00 2026] You gain party experience (with a bonus)! (2.225%)");
    assert!((e.snapshot(1).exp.percent - 2.387).abs() < 1e-9);
    let saved = e.take_moved_xp_bar().unwrap().unwrap();
    assert_eq!(saved.level, 73);
    assert!((saved.stated - 0.162).abs() < 1e-9);
    assert_eq!(e.take_moved_xp_bar(), None, "once");
}

/// A carried bar stays to be saved until its caller says the save went
/// through, and one that moved again meanwhile stays to be saved.
#[test]
fn a_carried_bar_is_kept_until_its_save_goes_through() {
    let mut e = engine();
    let ding = |e: &mut Engine, level: u32| {
        feed(
            e,
            &[
                &format!(
                    "[Tue Jul 28 14:0{}:00 2026] You have gained a level! Welcome to level {level}!",
                    level - 70
                ),
                &format!(
                    "[Tue Jul 28 14:0{}:00 2026] You gain party experience (with a bonus)! (2.000%)",
                    level - 70
                ),
            ],
        );
    };
    ding(&mut e, 72);
    e.set_xp_bar(Some(97.0)).unwrap();
    ding(&mut e, 73);
    let first = e.moved_xp_bar().expect("carried over the level");
    assert_eq!(
        e.moved_xp_bar(),
        Some(first),
        "looking does not mark it saved"
    );
    // The save failed: nothing is said, and it is still there to save.
    assert_eq!(e.moved_xp_bar(), Some(first));
    // It moved again before the save of the first went through.
    e.set_xp_bar(Some(99.0)).unwrap();
    ding(&mut e, 74);
    let second = e.moved_xp_bar().unwrap();
    assert_ne!(second, first);
    e.moved_xp_bar_saved(first);
    assert_eq!(
        e.moved_xp_bar(),
        Some(second),
        "the newer one is still unsaved"
    );
    e.moved_xp_bar_saved(second);
    assert_eq!(e.moved_xp_bar(), None);
}

/// Kills left goes by this level's experience per kill.
#[test]
fn kills_left_at_this_levels_rate() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have gained a level! Welcome to level 30!",
            "[Tue Jul 28 14:01:00 2026] You gain experience! (2.500%)",
            "[Tue Jul 28 14:01:00 2026] You have slain a rat!",
        ],
    );
    assert_eq!(e.snapshot(1).exp.kills_to_next_level, Some(39));
    e.set_xp_bar(Some(95.)).unwrap();
    assert_eq!(e.snapshot(1).exp.kills_to_next_level, Some(2));
}

/// A garbled gain is not a gain: "1.2.3%" counted as a 0% one, and a figure
/// too long for an `f64` put infinity into the count, which a checkpoint
/// wrote as `null` and could not read back.
#[test]
fn a_malformed_gain_changes_nothing_and_the_checkpoint_reads_back() {
    let mut e = engine();
    let huge = format!(
        "[Tue Jul 28 14:02:00 2026] You gain experience! ({}%)",
        "9".repeat(400)
    );
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have gained a level! Welcome to level 42!",
            "[Tue Jul 28 14:01:00 2026] You gain experience! (1.500%)",
            "[Tue Jul 28 14:02:00 2026] You gain experience! (1.2.3%)",
            &huge,
            "[Tue Jul 28 14:03:00 2026] You gain experience!",
        ],
    );
    let x = e.exp.current_record().clone();
    assert_eq!(
        (x.percent, x.events),
        (1.5, 2),
        "the bare gain still counts"
    );
    let back = round_trip(&e);
    assert_eq!(back.snapshot(1).exp.percent, 1.5);
}

/// A class with evidence in the log that was never declared and is not in
/// the loadout is left out of the class-level report, but the engine still
/// holds its level, and a caller deciding whether a stored level is older
/// than the log needs it (#61).
#[test]
fn a_class_outside_the_report_still_has_its_level_and_evidence_time() {
    use norrlog_core::class::Class;
    use norrlog_core::classlevel::LevelSource;
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 15:00:00 2026] [30 WAR/BRD/SHM] Tharn (Ogre)",
            "[Tue Jul 28 15:05:00 2026] You have completed achievement: Druid's Combat Proficiency, Level 40",
            "[Tue Jul 28 15:06:00 2026] You slash a giant spider for 10 points of damage.",
        ],
    );
    let report = e.class_level_report();
    assert!(
        report.classes.iter().all(|c| c.class != Class::Druid),
        "the report leaves the undeclared class out: {:?}",
        report.classes
    );
    let druid = e.class_level(Class::Druid).expect("the druid has evidence");
    assert_eq!(druid.level, 40);
    assert_eq!(druid.source, LevelSource::Achievement);
    // A declared class reads the same as it does in the report.
    let war = e.class_level(Class::Warrior).unwrap();
    assert_eq!(war.source, LevelSource::Who);
    // The achievement came five minutes after the `/who`.
    assert_eq!(druid.at - war.at, 300, "the time of the achievement line");
    let in_report = report.classes.iter().find(|c| c.class == Class::Warrior);
    assert_eq!(war.level, in_report.unwrap().level);
    assert_eq!(war.at, in_report.unwrap().at);
    // An unplayed class holds the baseline, with no evidence time.
    let wiz = e.class_level(Class::Wizard).unwrap();
    assert_eq!((wiz.source, wiz.at), (LevelSource::Baseline, 0));
}

/// Legends' reincarnation sets a race and three classes back to level 1,
/// and says so as a rank in the Reincarnation AA line for each. Highest-wins
/// would hold the fifties; the reset is the one way down. The classes need
/// not be the ones played: those keep their level.
#[test]
fn a_reincarnation_sets_its_three_classes_back_to_one() {
    use norrlog_core::class::Class;
    use norrlog_core::classlevel::LevelSource;
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Wed Nov 11 16:04:46 2026] [50 SHD/MNK/SHM] Tharn (Iksar)",
            "[Wed Nov 11 16:05:00 2026] [40 WAR/CLR/BRD] Tharn (Iksar)",
            "[Wed Nov 11 16:06:00 2026] [50 SHD/MNK/SHM] Tharn (Iksar)",
            // The AA window listing the line is not a reincarnation.
            "[Wed Nov 11 16:07:00 2026] Ability #26016: Class Reincarnation: Shadow Knight",
        ],
    );
    assert_eq!(e.class_level(Class::ShadowKnight).unwrap().level, 50);
    feed(
        &mut e,
        &[
            "[Mon Nov 16 13:20:00 2026] [50 SHD/MNK/SHM] Tharn (Iksar)",
            "[Mon Nov 16 13:25:03 2026] You have gained the ability \"Race Reincarnation: Iksar\" at a cost of 0 ability points.",
            "[Mon Nov 16 13:25:03 2026] You have gained the ability \"Class Reincarnation: Shadow Knight\" at a cost of 0 ability points.",
            "[Mon Nov 16 13:25:03 2026] You have gained the ability \"Class Reincarnation: Monk\" at a cost of 0 ability points.",
            // A second reincarnation of a class is a rank improved.
            "[Mon Nov 16 13:25:03 2026] You have improved Class Reincarnation: Shaman 2 at a cost of 0 ability points.",
        ],
    );
    for c in [Class::ShadowKnight, Class::Monk, Class::Shaman] {
        let l = e.class_level(c).unwrap();
        assert_eq!((l.level, l.source), (1, LevelSource::Reincarnated), "{c:?}");
    }
    assert_eq!(e.snapshot(5).level, 1, "the trio played was reset");
    assert_eq!(
        e.class_level(Class::Warrior).unwrap().level,
        40,
        "not reset"
    );
    feed(
        &mut e,
        &["[Mon Nov 16 13:28:58 2026] You have gained a level! Welcome to level 2!"],
    );
    assert_eq!(e.snapshot(5).level, 2);

    // Another trio, not the one being played: its classes go to 1, the
    // character's level does not.
    feed(
        &mut e,
        &[
            "[Tue Dec 01 12:03:51 2026] You have gained the ability \"Race Reincarnation: Erudite\" at a cost of 0 ability points.",
            "[Tue Dec 01 12:03:51 2026] You have gained the ability \"Class Reincarnation: Warrior\" at a cost of 0 ability points.",
        ],
    );
    assert_eq!(e.class_level(Class::Warrior).unwrap().level, 1);
    assert_eq!(e.snapshot(5).level, 2);
}

/// EverQuest has no reincarnation; an ability that happened to be named so
/// changes nothing there.
#[test]
fn everquest_has_no_reincarnation() {
    use norrlog_core::class::Class;
    let mut e = Engine::with_game(
        "Tharn".into(),
        SpellDb::empty(),
        norrlog_core::Game::EverQuest,
    );
    feed(
        &mut e,
        &[
            "[Wed Nov 11 16:04:46 2026] [100 Shadow Knight] Tharn (Iksar)",
            "[Mon Nov 16 13:25:03 2026] You have gained the ability \"Class Reincarnation: Shadow Knight\" at a cost of 0 ability points.",
        ],
    );
    assert_ne!(e.class_level(Class::ShadowKnight).map(|l| l.level), Some(1));
}

/// Guide files in the settings folder are read when the engine is given
/// it: a hand-placed file wins over the site's copy, and one that does not
/// parse is reported, not fatal.
#[test]
fn guides_are_read_from_the_settings_folder() {
    let dir = std::env::temp_dir().join(format!("norrlog-guides-{}", std::process::id()));
    let legends = dir.join("guides").join("everquest-legends");
    std::fs::create_dir_all(legends.join("site")).unwrap();
    let guide = |name: &str| {
        format!(
            r#"{{"name": "{name}", "parts": [{{"steps": [{{"kind": "kill", "kill": ["a rat"]}}]}}]}}"#
        )
    };
    std::fs::write(
        legends.join("site").join("epic-a.json"),
        guide("From the site"),
    )
    .unwrap();
    std::fs::write(legends.join("site").join("epic-b.json"), guide("B")).unwrap();
    std::fs::write(legends.join("epic-a.json"), guide("By hand")).unwrap();
    std::fs::write(legends.join("epic-c.json"), "not json").unwrap();
    let e = Engine::with_game(
        "Tester".into(),
        SpellDb::empty(),
        norrlog_core::Game::EverQuestLegends,
    )
    .with_settings_dir(Some(dir.clone()));
    let r = e.guides();
    let names: Vec<(&str, &str)> = r
        .guides
        .iter()
        .map(|g| (g.slug.as_str(), g.name.as_str()))
        .collect();
    assert_eq!(names, [("epic-a", "By hand"), ("epic-b", "B")]);
    assert!(e
        .settings_errors()
        .iter()
        .any(|(f, _)| f == "guides/everquest-legends/epic-c.json"));
    std::fs::remove_dir_all(&dir).unwrap();
}
