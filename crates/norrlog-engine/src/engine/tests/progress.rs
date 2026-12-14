//! Experience, levels, spell grants and abilities.

use super::*;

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
