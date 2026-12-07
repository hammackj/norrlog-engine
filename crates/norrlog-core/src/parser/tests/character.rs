//! Experience, levels, abilities, spell sets and item procs.

use super::*;

/// A set is saved the moment a build is finished — often long before it is
/// first loaded. Both are the player naming their loadout.
#[test]
fn spell_set_saved_counts_as_much_as_loaded() {
    let p = Parser::new("Tharn");
    for (line, want) in [
        ("Spell set WAR / DRU / ZERK saved.", "WAR / DRU / ZERK"),
        (
            "Spell set WAR / BRD / DRU - Eye loaded.",
            "WAR / BRD / DRU - Eye",
        ),
    ] {
        let ev = p
            .parse_line(&format!("[Tue Aug 04 00:44:13 2026] {line}"))
            .expect("parsed");
        match ev.event {
            Event::SpellSetLoaded { name } => assert_eq!(name, want),
            other => panic!("expected a spell set, got {other:?}"),
        }
    }
}

#[test]
fn zone_and_cast_and_experience() {
    assert!(matches!(
        p().parse_body("You have entered West Commonlands."),
        Event::ZoneChange { .. }
    ));
    match p().parse_body("You begin singing Tuyen's Chant of Frost IV.") {
        Event::CastStart { singing, spell, .. } => {
            assert!(singing);
            assert_eq!(spell, "Tuyen's Chant of Frost IV");
        }
        other => panic!("expected cast, got {other:?}"),
    }
    match p().parse_body("You gain experience! (1.585%)") {
        Event::Experience { percent, bonus } => {
            assert!((percent - 1.585).abs() < 1e-9);
            assert!(!bonus);
        }
        other => panic!("expected experience, got {other:?}"),
    }
}

/// Every shape the two Freeport logs actually hold.
///
/// Counted rather than chosen: 11,809 plain with a figure, 4,324 plain
/// without, 2,061 bonused with a figure, 68 bonused without, 60 party.
/// The two bonused shapes -- 2,129 lines -- matched nothing at all until
/// the pattern learned `(with a bonus)`, and an unmatched line is not a
/// gain recorded badly, it is a gain not recorded.
#[test]
fn every_experience_line_the_logs_hold() {
    let cases: &[(&str, f64, bool)] = &[
        ("You gain experience! (1.585%)", 1.585, false),
        ("You gain experience!", 0.0, false),
        ("You gain experience (with a bonus)! (0.087%)", 0.087, true),
        ("You gain experience (with a bonus)!", 0.0, true),
        ("You gain party experience! (0.242%)", 0.242, false),
    ];
    for (line, want, marked) in cases {
        match p().parse_body(line) {
            Event::Experience { percent, bonus } => {
                assert!((percent - want).abs() < 1e-9, "{line}: got {percent}");
                assert_eq!(bonus, *marked, "{line}");
            }
            other => panic!("{line}: expected experience, got {other:?}"),
        }
    }
}

/// The bonus group is the client's phrase and not a wildcard.
///
/// Spelled out because the group sits inside an anchored pattern, where a
/// looser one would swallow whatever the client puts there next and report
/// it as a bonus rather than as a line nobody has looked at.
#[test]
fn an_unknown_parenthetical_is_not_a_bonus() {
    assert!(!matches!(
        p().parse_body("You gain experience (with a penalty)! (1.0%)"),
        Event::Experience { .. }
    ));
}

#[test]
fn ability_points_gained_both_wordings() {
    match p().parse_body("You have gained 2 ability point(s)!  You now have 5 ability point(s).") {
        Event::AbilityPointsGained { points, unspent } => {
            assert_eq!(points, 2);
            assert_eq!(unspent, 5);
        }
        other => panic!("expected AA gain, got {other:?}"),
    }
    // The singular form carries no number.
    match p().parse_body("You have gained an ability point!  You now have 6 ability points.") {
        Event::AbilityPointsGained { points, unspent } => {
            assert_eq!(points, 1);
            assert_eq!(unspent, 6);
        }
        other => panic!("expected AA gain, got {other:?}"),
    }
}

/// Rank 1 and later ranks use different wordings. Handling only the
/// "improved" form hid every first-rank purchase — 32 of 67 in a real log.
#[test]
fn ability_purchases_cover_first_and_later_ranks() {
    match p().parse_body(
        "You have gained the ability \"Symphonic Aura: Disabled\" at a cost of 3 ability points.",
    ) {
        Event::AbilityPointsSpent {
            ability,
            rank,
            cost,
        } => {
            assert_eq!(ability, "Symphonic Aura: Disabled");
            assert_eq!(rank, 1, "the quoted form is always rank 1");
            assert_eq!(cost, 3);
        }
        other => panic!("expected AA purchase, got {other:?}"),
    }
    match p()
        .parse_body("You have improved Symphonic Aura: Enabled 2 at a cost of 0 ability points.")
    {
        Event::AbilityPointsSpent {
            ability,
            rank,
            cost,
        } => {
            assert_eq!(ability, "Symphonic Aura: Enabled");
            assert_eq!(
                rank, 2,
                "trailing digits are the rank, not part of the name"
            );
            assert_eq!(cost, 0);
        }
        other => panic!("expected AA purchase, got {other:?}"),
    }
}

/// The two "You have gained ..." forms must not be confused with each other.
#[test]
fn ability_gain_and_purchase_are_distinguished() {
    assert!(matches!(
        p().parse_body("You have gained 2 ability point(s)!  You now have 5 ability point(s)."),
        Event::AbilityPointsGained { .. }
    ));
    assert!(matches!(
        p().parse_body("You have gained the ability \"Banestrike\" at a cost of 0 ability points."),
        Event::AbilityPointsSpent { .. }
    ));
}

#[test]
fn level_up_is_captured() {
    match p().parse_body("You have gained a level! Welcome to level 42!") {
        Event::LevelUp { level } => assert_eq!(level, 42),
        other => panic!("expected level up, got {other:?}"),
    }
}

#[test]
fn your_own_ability_is_an_activation_by_you() {
    match p().parse_body("You activate Drunken Monkey Style.") {
        Event::Activated { source, ability } => {
            assert!(source.is_you());
            assert_eq!(ability, "Drunken Monkey Style");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn ability_cooldown_converts_to_seconds() {
    match p().parse_body("You can use the ability Rampage again in 8 minute(s) 54 seconds.") {
        Event::AbilityCooldown { ability, remaining } => {
            assert_eq!(ability, "Rampage");
            assert_eq!(remaining, 8 * 60 + 54);
        }
        other => panic!("expected cooldown, got {other:?}"),
    }
}

/// A guildmate's achievement is the same shape as an item proc and is not
/// one. Read as one it invented an item and an effect, both from a
/// sentence about somebody else.
#[test]
fn a_guild_achievement_is_not_an_item_proc() {
    for line in [
        "Your guildmate Joseywales has completed Brewing (100) achievement.",
        "Your guildmate Ixthy has completed Race Unlock - Human (Qeynos) achievement.",
    ] {
        if let Event::ItemProc { item, effect } = p().parse_body(line) {
            panic!("read {line:?} as item {item:?} proccing {effect:?}")
        }
    }
}

#[test]
fn item_proc_captures_item_and_effect() {
    match p().parse_body("Your Djarn's Amethyst Ring (Exaltation) shimmers briefly.") {
        Event::ItemProc { item, effect } => {
            assert_eq!(item, "Djarn's Amethyst Ring");
            assert_eq!(effect, "Exaltation");
        }
        other => panic!("expected item proc, got {other:?}"),
    }
}
