use super::*;

fn p() -> Parser {
    Parser::new("Tharn")
}

/// The client conjugates for the second person, and only the third-person
/// form was ever matched — so every swing of yours that was dodged,
/// parried or blocked parsed as Unknown.
#[test]
fn your_own_swings_can_be_avoided_too() {
    let both = |body: &str| p().parse_body(body);
    match both("You try to slash Maestro of Rancor, but Maestro of Rancor parries!") {
        Event::Avoided {
            source,
            target,
            how,
            ..
        } => {
            assert!(source.is_you());
            assert_eq!(target.display("Tharn"), "Maestro of Rancor");
            assert_eq!(how, "parry");
        }
        other => panic!("expected Avoided, got {other:?}"),
    }
    // The third-person form still works, and still names its defender.
    match both("A giant tries to hit YOU, but YOU parry!") {
        Event::Avoided { source, how, .. } => {
            assert_eq!(source.display("Tharn"), "A giant");
            assert_eq!(how, "parry");
        }
        other => panic!("expected Avoided, got {other:?}"),
    }
    // A flurry that gets parried still flurried.
    match both("You try to slash a giant, but a giant dodges! (Flurry)") {
        Event::Avoided { how, flags, .. } => {
            assert_eq!(how, "dodge");
            assert!(flags.has("Flurry"));
        }
        other => panic!("expected Avoided, got {other:?}"),
    }
    // And a plain miss is still a miss, not an avoidance.
    assert!(matches!(
        both("You try to slash a giant, but miss!"),
        Event::Miss { .. }
    ));
}

#[test]
fn timestamp_splits_and_converts() {
    let (ts, body) = split_timestamp("[Tue Jul 28 14:54:10 2026] Auto attack is on.").unwrap();
    assert_eq!(body, "Auto attack is on.");
    // 2026-07-28T14:54:10Z
    assert_eq!(ts, 1_785_250_450);
}

#[test]
fn a_number_too_big_to_hold_is_never_a_wrong_amount() {
    // A real raid mechanic: well past u32.
    match p().parse_body("You slash Lord Nagafen for 5309999698 points of damage.") {
        Event::Damage { amount, .. } => assert_eq!(amount, 5_309_999_698),
        other => panic!("{other:?}"),
    }
    match p().parse_body(&format!(
        "You slash Lord Nagafen for {MAX_AMOUNT} points of damage."
    )) {
        Event::Damage { amount, .. } => assert_eq!(amount, MAX_AMOUNT),
        other => panic!("{other:?}"),
    }
    for line in [
        &format!(
            "You slash Lord Nagafen for {} points of damage.",
            MAX_AMOUNT + 1
        )[..],
        "You slash Lord Nagafen for 99999999999999999999999 points of damage.",
    ] {
        assert!(
            !matches!(p().parse_body(line), Event::Damage { .. }),
            "{line}"
        );
    }
}

#[test]
fn both_duration_grammars_parse_and_overflow_is_refused() {
    let replay = |d: &str| {
        p().parse_body(&format!(
            "You have received a replay timer for 'Shar Vahl': {d} remaining."
        ))
    };
    match replay("1d:2h:3m:4s") {
        Event::ReplayTimer { remaining, .. } => {
            assert_eq!(remaining, 86_400 + 2 * 3_600 + 3 * 60 + 4)
        }
        other => panic!("{other:?}"),
    }
    // The largest part allowed; the sum in seconds still fits an i64.
    match replay(&format!("{MAX_AMOUNT}d:0h:0m:0s")) {
        Event::ReplayTimer { remaining, .. } => {
            assert_eq!(remaining as u64, MAX_AMOUNT * 86_400)
        }
        other => panic!("{other:?}"),
    }
    assert!(!matches!(
        replay(&format!("{}d:0h:0m:0s", MAX_AMOUNT + 1)),
        Event::ReplayTimer { .. }
    ));
}

#[test]
fn coin_totals_cannot_overflow() {
    let c = Coin::parse(&format!(
        "{MAX_AMOUNT} platinum, {MAX_AMOUNT} gold, {MAX_AMOUNT} copper"
    ));
    assert_eq!(c.as_copper(), MAX_AMOUNT * 1_101);
    assert_eq!(Coin::parse("99999999999999 platinum").platinum, 0);
    let huge = Coin {
        platinum: u64::MAX,
        ..Coin::default()
    };
    assert_eq!(huge.as_copper(), u64::MAX);
}

#[test]
fn impossible_dates_and_clocks_are_not_timestamps() {
    assert!(split_timestamp("[Sat Feb 29 12:00:00 2028] x").is_some());
    for bad in [
        "[Fri Feb 29 12:00:00 2027] x",
        "[Mon Apr 31 12:00:00 2026] x",
        "[Mon Nov 00 12:00:00 2026] x",
        "[Mon Nov 16 24:00:00 2026] x",
        "[Mon Nov 16 12:60:00 2026] x",
        "[Mon Nov 16 12:00:60 2026] x",
        "[Mon Nov 16 12:00:00:00 2026] x",
        "[Mon Nov 16 99999999999999999999:00:00 2026] x",
        "[Mon Nov 16 12:00:00 99999] x",
    ] {
        assert_eq!(split_timestamp(bad), None, "{bad}");
    }
}

#[test]
fn days_from_civil_matches_epoch() {
    assert_eq!(days_from_civil(1970, 1, 1), 0);
    assert_eq!(days_from_civil(2000, 3, 1), 11_017);
}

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
fn player_inferred_from_filename() {
    assert_eq!(
        Parser::player_from_filename("/logs/eqlog_Tharn_freeport.txt").as_deref(),
        Some("Tharn")
    );
    assert_eq!(Parser::player_from_filename("notalog.txt"), None);

    // Character and server both, since history is keyed on the pair.
    assert_eq!(
        Parser::identity_from_filename("/logs/eqlog_Tharn_freeport.txt"),
        Some(("Tharn".to_string(), "freeport".to_string()))
    );
    // A server name containing an underscore stays whole.
    assert_eq!(
        Parser::identity_from_filename("eqlog_Alt_test_server.txt"),
        Some(("Alt".to_string(), "test_server".to_string()))
    );
    assert_eq!(Parser::identity_from_filename("eqlog_NoServer.txt"), None);

    // A rotated copy is the same server, not a new one.
    assert_eq!(
        Parser::identity_from_filename("eqlog_Faul_rivervale-260808.txt"),
        Some(("Faul".to_string(), "rivervale".to_string()))
    );
    // Only a dash followed by digits alone is a rotation.
    assert_eq!(
        Parser::server_without_rotation("rivervale-2b"),
        "rivervale-2b"
    );
    assert_eq!(Parser::server_without_rotation("-260808"), "-260808");
    assert_eq!(Parser::server_without_rotation("rivervale-"), "rivervale-");
}

#[test]
fn melee_by_you_with_crit() {
    let e = p().parse_body("You slash Lord Nagafen for 160 points of damage. (Critical)");
    match e {
        Event::Damage {
            source,
            target,
            amount,
            kind,
            ability,
            flags,
            ..
        } => {
            assert_eq!(source, Actor::You);
            assert_eq!(target, Actor::Named("Lord Nagafen".into()));
            assert_eq!(amount, 160);
            assert_eq!(kind, DamageKind::Melee);
            assert_eq!(ability.as_deref(), Some("slash"));
            assert!(flags.is_crit());
        }
        other => panic!("expected melee damage, got {other:?}"),
    }
}

/// Frenzy is the one melee verb that takes a preposition. Left in the
/// target, it invents a creature per victim: a log with 484 frenzy lines
/// produced 37 of them, "on YOU" among the names.
#[test]
fn frenzy_takes_a_preposition_and_the_target_does_not_keep_it() {
    // Third person, damage.
    match p().parse_body("Morgok frenzies on a cracked skeleton for 12 points of damage.") {
        Event::Damage {
            source,
            target,
            amount,
            kind,
            ability,
            ..
        } => {
            assert_eq!(source, Actor::Named("Morgok".into()));
            assert_eq!(target, Actor::Named("a cracked skeleton".into()));
            assert_eq!(amount, 12);
            assert_eq!(kind, DamageKind::Melee);
            assert_eq!(ability.as_deref(), Some("frenzies"));
        }
        other => panic!("expected melee damage, got {other:?}"),
    }
    // Second person, damage.
    match p().parse_body("You frenzy on a fire giant warrior for 40 points of damage.") {
        Event::Damage { source, target, .. } => {
            assert_eq!(source, Actor::You);
            assert_eq!(target, Actor::Named("a fire giant warrior".into()));
        }
        other => panic!("expected melee damage, got {other:?}"),
    }
    // Misses, both persons. "on YOU" was the most common invented name.
    match p().parse_body("Lord of Ire tries to frenzy on YOU, but misses! (Flurry)") {
        Event::Miss { source, target, .. } => {
            assert_eq!(source, Actor::Named("Lord of Ire".into()));
            assert_eq!(target, Actor::You);
        }
        other => panic!("expected a miss, got {other:?}"),
    }
    match p().parse_body("You try to frenzy on a lesser mummy, but miss!") {
        Event::Miss { source, target, .. } => {
            assert_eq!(source, Actor::You);
            assert_eq!(target, Actor::Named("a lesser mummy".into()));
        }
        other => panic!("expected a miss, got {other:?}"),
    }
    // A verb that does NOT take one is unaffected: "on" here would be
    // part of a name, and the optional group must not eat it.
    match p().parse_body("Jaranab pierces a lesser mummy for 1 point of damage.") {
        Event::Damage { target, .. } => {
            assert_eq!(target, Actor::Named("a lesser mummy".into()));
        }
        other => panic!("expected melee damage, got {other:?}"),
    }
}

/// The unattributed non-melee line, in both persons. The second person
/// drops "points of", which is why none of these were parsed at all.
#[test]
fn an_unattributed_non_melee_hit_is_counted_and_its_attacker_named_unknown() {
    // Damage to a creature with nobody named is a nuke of yours the client
    // did not name, and stays credited to you.
    match p().parse_body("Lord Nagafen was hit by non-melee for 500 points of damage.") {
        Event::Damage {
            source,
            target,
            amount,
            ..
        } => {
            assert_eq!(source, Actor::You);
            assert_eq!(target, Actor::Named("Lord Nagafen".into()));
            assert_eq!(amount, 500);
        }
        other => panic!("expected damage, got {other:?}"),
    }
    // Damage to you is not something you did to yourself. Nothing names
    // the attacker, so the attacker is named as unknown.
    match p().parse_body("You were hit by non-melee for 118 damage.") {
        Event::Damage {
            source,
            target,
            amount,
            ..
        } => {
            assert_eq!(source, Actor::Named(UNSEEN_ATTACKER.into()));
            assert_eq!(target, Actor::You);
            assert_eq!(amount, 118);
        }
        other => panic!("expected damage, got {other:?}"),
    }
}

#[test]
fn melee_singular_point_is_handled() {
    let e = p().parse_body("Jaranab pierces a lesser mummy for 1 point of damage.");
    assert!(matches!(
        e,
        Event::Damage {
            amount: 1,
            kind: DamageKind::Melee,
            ..
        }
    ));
}

#[test]
fn melee_against_you_with_riposte() {
    let e = p().parse_body("A giant fire beetle bites YOU for 2 points of damage. (Riposte)");
    match e {
        Event::Damage {
            source,
            target,
            flags,
            ..
        } => {
            assert_eq!(source, Actor::Named("A giant fire beetle".into()));
            assert_eq!(target, Actor::You);
            assert!(flags.has("Riposte"));
            assert!(!flags.is_crit());
        }
        other => panic!("expected melee damage, got {other:?}"),
    }
}

#[test]
fn spell_damage_beats_melee_rule() {
    let e =
        p().parse_body("You hit a lesser mummy for 4 points of magic damage by Shallow Breath.");
    match e {
        Event::Damage {
            kind,
            ability,
            damage_type,
            amount,
            ..
        } => {
            assert_eq!(kind, DamageKind::DirectSpell);
            assert_eq!(ability.as_deref(), Some("Shallow Breath"));
            assert_eq!(damage_type.as_deref(), Some("magic"));
            assert_eq!(amount, 4);
        }
        other => panic!("expected spell damage, got {other:?}"),
    }
}

/// Damage-over-time and direct spells carry the same `(Critical)` suffix
/// as melee. Anchoring those rules on `\.$` made such lines fail to match
/// outright, so the damage was dropped, not merely unflagged — 3,062 lines
/// in a real log.
#[test]
fn spells_and_dots_can_crit() {
    match p().parse_body(
        "An imp protector has taken 98 damage from your Denon's Disruptive Discord III. (Critical)",
    ) {
        Event::Damage {
            amount,
            kind,
            ability,
            flags,
            ..
        } => {
            assert_eq!(amount, 98);
            assert_eq!(kind, DamageKind::DamageOverTime);
            assert_eq!(ability.as_deref(), Some("Denon's Disruptive Discord III"));
            assert!(flags.is_crit(), "the crit must be recorded");
        }
        other => panic!("expected a critical dot tick, got {other:?}"),
    }

    match p()
        .parse_body("You hit a mummy for 40 points of magic damage by Shallow Breath. (Critical)")
    {
        Event::Damage {
            amount,
            kind,
            flags,
            ..
        } => {
            assert_eq!(amount, 40);
            assert_eq!(kind, DamageKind::DirectSpell);
            assert!(flags.is_crit());
        }
        other => panic!("expected a critical spell hit, got {other:?}"),
    }

    // A dot cast by someone else, also critting.
    match p().parse_body("A rat has taken 8 damage from Clinging Darkness by Sticky. (Critical)") {
        Event::Damage { source, flags, .. } => {
            assert_eq!(source, Actor::Named("Sticky".into()));
            assert!(flags.is_crit());
        }
        other => panic!("expected a dot tick, got {other:?}"),
    }
}

#[test]
fn dot_tick_yours_attributes_to_you() {
    let e =
        p().parse_body("An imp protector has taken 37 damage from your Chords of Dissonance III.");
    match e {
        Event::Damage {
            source,
            kind,
            ability,
            ..
        } => {
            assert_eq!(source, Actor::You);
            assert_eq!(kind, DamageKind::DamageOverTime);
            assert_eq!(ability.as_deref(), Some("Chords of Dissonance III"));
        }
        other => panic!("expected dot tick, got {other:?}"),
    }
}

#[test]
fn dot_tick_by_other_caster() {
    let e = p().parse_body("A young kodiak has taken 8 damage from Clinging Darkness by Sticky.");
    match e {
        Event::Damage {
            source,
            target,
            ability,
            ..
        } => {
            assert_eq!(source, Actor::Named("Sticky".into()));
            assert_eq!(target, Actor::Named("A young kodiak".into()));
            assert_eq!(ability.as_deref(), Some("Clinging Darkness"));
        }
        other => panic!("expected dot tick, got {other:?}"),
    }
}

#[test]
fn dot_tick_on_you_uses_have_taken() {
    let e = p().parse_body("You have taken 1 damage from Rabies by a lesser mummy.");
    match e {
        Event::Damage { source, target, .. } => {
            assert_eq!(target, Actor::You);
            assert_eq!(source, Actor::Named("a lesser mummy".into()));
        }
        other => panic!("expected dot tick, got {other:?}"),
    }
}

#[test]
fn damage_shield_yours() {
    let e = p().parse_body(
        "A wan ghoul knight is pierced by YOUR thorns for 27 points of non-melee damage.",
    );
    match e {
        Event::Damage {
            source,
            kind,
            amount,
            ..
        } => {
            assert_eq!(source, Actor::You);
            assert_eq!(kind, DamageKind::DamageShield);
            assert_eq!(amount, 27);
        }
        other => panic!("expected damage shield, got {other:?}"),
    }
}

#[test]
fn damage_shield_against_you() {
    let e = p().parse_body(
        "YOU are burned by a lava guardian's flames for 48 points of non-melee damage!",
    );
    match e {
        Event::Damage {
            source,
            target,
            kind,
            ..
        } => {
            assert_eq!(target, Actor::You);
            assert_eq!(source, Actor::Named("a lava guardian".into()));
            assert_eq!(kind, DamageKind::DamageShield);
        }
        other => panic!("expected damage shield, got {other:?}"),
    }
}

#[test]
fn miss_forms() {
    assert!(matches!(
        p().parse_body("You try to slash an imp protector, but miss!"),
        Event::Miss {
            source: Actor::You,
            ..
        }
    ));
    match p().parse_body("A giant fire beetle tries to bite Jabarab, but misses! (Riposte)") {
        Event::Miss { flags, target, .. } => {
            assert!(flags.has("Riposte"));
            assert_eq!(target, Actor::Named("Jabarab".into()));
        }
        other => panic!("expected miss, got {other:?}"),
    }
}

#[test]
fn heal_reflexive_targets_the_healer() {
    let e = p().parse_body("Persephone healed herself for 4 hit points by Blessing of the Knight.");
    match e {
        Event::Heal {
            source,
            target,
            amount,
            spell,
            over_time,
            ..
        } => {
            assert_eq!(source, Actor::Named("Persephone".into()));
            assert_eq!(target, Actor::Named("Persephone".into()));
            assert_eq!(amount, 4);
            assert_eq!(spell.as_deref(), Some("Blessing of the Knight"));
            assert!(!over_time);
        }
        other => panic!("expected heal, got {other:?}"),
    }
}

/// The shape that used to match no rule at all, so the healing went
/// missing rather than merely losing its crit marker.
#[test]
fn heal_can_crit() {
    let e = p().parse_body(
        "You healed Tharn over time for 306 hit points by Efflorescing Heal. (Critical)",
    );
    match e {
        Event::Heal {
            amount,
            spell,
            over_time,
            flags,
            ..
        } => {
            assert_eq!(amount, 306);
            assert_eq!(spell.as_deref(), Some("Efflorescing Heal"));
            assert!(over_time);
            assert!(flags.is_crit());
        }
        other => panic!("expected heal, got {other:?}"),
    }
}

/// "for 47 (241) hit points": the first number landed, the second is what
/// the heal was worth before the target's missing health capped it.
#[test]
fn heal_reports_the_pre_cap_amount() {
    match p().parse_body("Jabarab healed himself for 47 (241) hit points by Lay on Hands.") {
        Event::Heal {
            amount,
            attempted,
            spell,
            ..
        } => {
            assert_eq!(amount, 47, "only what actually landed counts as healing");
            assert_eq!(attempted, Some(241));
            assert_eq!(spell.as_deref(), Some("Lay on Hands"));
        }
        other => panic!("expected heal, got {other:?}"),
    }

    // Both extras at once, and a heal that landed nothing at all.
    match p().parse_body(
        "You healed Brennagh for 2405 (12600) hit points by Promised Renewal Trigger I. (Critical)",
    ) {
        Event::Heal {
            amount,
            attempted,
            flags,
            ..
        } => {
            assert_eq!(amount, 2405);
            assert_eq!(attempted, Some(12600));
            assert!(flags.is_crit());
        }
        other => panic!("expected heal, got {other:?}"),
    }

    match p().parse_body("Jobeker healed itself for 0 (6) hit points by Lifetap.") {
        Event::Heal {
            amount, attempted, ..
        } => {
            assert_eq!(amount, 0);
            assert_eq!(attempted, Some(6));
        }
        other => panic!("expected heal, got {other:?}"),
    }
}

/// A plain heal must still report no pre-cap figure, rather than repeating
/// the amount and implying nothing was wasted.
#[test]
fn heal_without_a_cap_figure_states_nothing() {
    match p().parse_body("You healed Tharn for 250 hit points by Healing Water.") {
        Event::Heal {
            amount, attempted, ..
        } => {
            assert_eq!(amount, 250);
            assert_eq!(attempted, None);
        }
        other => panic!("expected heal, got {other:?}"),
    }
}

/// A dot tick that names the spell but no caster. It must not be credited
/// to anyone — the same sentence covers your dots and a mob's.
#[test]
fn dot_tick_without_a_caster_is_unattributed() {
    match p().parse_body("A glare lord has taken 100 damage by Rotting Flesh.") {
        Event::Damage {
            source,
            target,
            amount,
            kind,
            ability,
            ..
        } => {
            assert_eq!(source, Actor::Named(UNSEEN_ATTACKER.into()));
            assert_eq!(target, Actor::Named("A glare lord".into()));
            assert_eq!(amount, 100);
            assert_eq!(kind, DamageKind::DamageOverTime);
            assert_eq!(ability.as_deref(), Some("Rotting Flesh"));
        }
        other => panic!("expected damage, got {other:?}"),
    }
}

/// The form that names a caster still wins: `by` means the caster there and
/// the spell in the rule above, and only `from` tells them apart.
#[test]
fn dot_tick_with_a_caster_still_wins() {
    match p().parse_body("A young kodiak has taken 8 damage from Clinging Darkness by Sticky.") {
        Event::Damage {
            source, ability, ..
        } => {
            assert_eq!(source, Actor::Named("Sticky".into()));
            assert_eq!(ability.as_deref(), Some("Clinging Darkness"));
        }
        other => panic!("expected damage, got {other:?}"),
    }
}

/// A paladin's slay is a critical, and the compound flag must still read as
/// a riposte.
#[test]
fn slay_undead_counts_as_a_crit() {
    match p().parse_body("You slash Lord Nagafen for 900 points of damage. (Slay Undead)") {
        Event::Damage { flags, amount, .. } => {
            assert_eq!(amount, 900);
            assert!(flags.is_crit(), "a slay is a critical hit");
            assert_eq!(flags.crit_kinds(), vec!["Slay Undead"]);
        }
        other => panic!("expected damage, got {other:?}"),
    }

    match p().parse_body("You slash Lord Nagafen for 900 points of damage. (Riposte Slay Undead)") {
        Event::Damage { flags, .. } => {
            assert!(flags.has("Riposte"), "the riposte must register too");
            assert!(flags.is_crit());
        }
        other => panic!("expected damage, got {other:?}"),
    }
}

// ---- Live EverQuest wordings ------------------------------------------
//
// Every line below was taken verbatim from a real log. They are grouped
// because they share one cause: EverQuest and EverQuest Legends word the
// same happening differently, and each of these was silently unknown
// until it was read against the live client rather than assumed from the
// other one.

/// "was slain by" is the wording for a kill you were not grouped for —
/// which includes every kill your own pet makes. Without it a pet class
/// parsed as though it had killed nothing all night.
#[test]
fn a_pet_kill_is_a_death() {
    match p().parse_body("A forest giant greenwood was slain by Tharn`s warder!") {
        Event::Death { victim, killer } => {
            assert_eq!(victim, Actor::Named("A forest giant greenwood".into()));
            assert_eq!(killer, Some(Actor::Named("Tharn`s warder".into())));
        }
        other => panic!("expected a death, got {other:?}"),
    }
    // The grouped wording still parses; both forms mean the same thing.
    match p().parse_body("Orc pawn has been slain by Reklar!") {
        Event::Death { killer, .. } => {
            assert_eq!(killer, Some(Actor::Named("Reklar".into())));
        }
        other => panic!("expected a death, got {other:?}"),
    }
}

/// The server-wide boast is one word away from a death line and names a
/// creature nobody here fought. It must not become a kill.
#[test]
fn a_server_announcement_is_not_a_kill() {
    let e = p().parse_body(
        "Lord Yelinak has been defeated by a group of hardy adventurers! \
         Please join us in congratulating Draken along with everyone else \
         who participated in this achievement!",
    );
    match e {
        Event::ServerVictory { target, credited } => {
            assert_eq!(target, "Lord Yelinak");
            assert_eq!(credited, "Draken");
        }
        other => panic!("expected a server victory, got {other:?}"),
    }
}

/// An item on the corpse you chose not to take. It is a drop sighting,
/// not a piece of loot, and the two are kept apart deliberately.
#[test]
fn an_item_left_behind_is_not_looted() {
    match p().parse_body("--You left a Rusty Two Handed Sword on a snow orc trooper.--") {
        Event::LootLeft {
            item,
            quantity,
            source,
        } => {
            assert_eq!(item, "Rusty Two Handed Sword");
            assert_eq!(quantity, 1);
            assert_eq!(source, Some(Actor::Named("a snow orc trooper".into())));
        }
        other => panic!("expected an item left behind, got {other:?}"),
    }
}

/// Grouped coin arrives already divided, and the bonus clause is part of
/// what arrived rather than a separate payment.
#[test]
fn a_coin_split_is_coin() {
    match p().parse_body("You receive 2 gold, 1 silver and 9 copper as your split (with a bonus).")
    {
        Event::CoinLoot { coin } => assert_eq!(coin.as_copper(), 219),
        other => panic!("expected coin, got {other:?}"),
    }
    match p().parse_body("You receive 3 silver as your split.") {
        Event::CoinLoot { coin } => assert_eq!(coin.as_copper(), 30),
        other => panic!("expected coin, got {other:?}"),
    }
}

/// The live client appends who holds the encounter. The consider is the
/// same consider, and the level still has to come out of it.
#[test]
fn an_encounter_lock_does_not_hide_the_consider() {
    match p().parse_body(
        "A large heartsting scorpion scowls at you, ready to attack -- \
         You could probably win this fight. (Lvl: 17) (Encounter Lock: Tharn)",
    ) {
        Event::Consider { name, level, .. } => {
            assert_eq!(name, "A large heartsting scorpion");
            assert_eq!(level, 17);
        }
        other => panic!("expected a consider, got {other:?}"),
    }
}

/// The only line that says outright whether a name is a person. The kind
/// is carried verbatim because the client writes more than two of them.
#[test]
fn targeting_says_what_kind_of_thing_it_is() {
    match p().parse_body("Targeted (Player): Dorrak") {
        Event::Targeted { name, kind } => {
            assert_eq!(name, Actor::Named("Dorrak".into()));
            assert_eq!(kind, "Player");
        }
        other => panic!("expected a target, got {other:?}"),
    }
    match p().parse_body("Targeted (Banker): Dogle Pitt") {
        Event::Targeted { kind, .. } => assert_eq!(kind, "Banker"),
        other => panic!("expected a target, got {other:?}"),
    }
}

/// A fizzle and an interruption both end a cast, and the live client
/// names the spell in each. The bare wordings are swept up as system
/// noise, so a named one that fell through was a lost cast.
#[test]
fn a_named_fizzle_ends_the_cast() {
    for line in [
        "Your Herikol's Soothing spell fizzles!",
        "Your Touch of Night spell is interrupted.",
    ] {
        match p().parse_body(line) {
            Event::CastInterrupted { source } => assert_eq!(source, Actor::You),
            other => panic!("expected an interrupted cast for {line:?}, got {other:?}"),
        }
    }
    match p().parse_body("a goblin soothsayer's Root spell is interrupted.") {
        Event::CastInterrupted { source } => {
            assert_eq!(source, Actor::Named("a goblin soothsayer".into()));
        }
        other => panic!("expected an interrupted cast, got {other:?}"),
    }
}

/// Resisting something aimed at you, rather than something you cast
/// being resisted. Only the spell survives: the event has nowhere to
/// record the caster.
#[test]
fn a_resist_you_made_names_the_spell() {
    match p().parse_body("You resist a goblin soothsayer's Root!") {
        Event::Resisted { target, spell } => {
            assert_eq!(target, Actor::You);
            assert_eq!(spell, "Root");
        }
        other => panic!("expected a resist, got {other:?}"),
    }
}

/// A buff expiring on a pet the client will not name.
#[test]
fn a_pet_buff_expiry_lands_on_the_pet() {
    match p().parse_body("Your pet's Sicken spell has worn off.") {
        Event::EffectWoreOffTarget { spell, target } => {
            assert_eq!(spell, "Sicken");
            assert_eq!(target, Actor::Named("your pet".into()));
        }
        other => panic!("expected a buff expiry, got {other:?}"),
    }
}

/// Four rules read "X told you, '...'". Precedence is the only thing
/// keeping them apart, and getting it wrong is silent: the pet rules feed
/// charm tracking and the quote rule feeds every price on file, so a
/// catch-all placed first would empty all three without failing anything.
#[test]
fn the_catch_all_tell_yields_to_every_specific_one() {
    match p().parse_body("An imp protector told you, 'Attacking a fire beetle Master.'") {
        Event::PetAttack { pet, .. } => {
            assert_eq!(pet, Actor::Named("An imp protector".into()));
        }
        other => panic!("expected a pet announcement, got {other:?}"),
    }
    match p().parse_body("Blackeye told you, 'That'll be 7 copper per Muffin.'") {
        Event::ItemQuoted { .. } => {}
        other => panic!("expected a price quote, got {other:?}"),
    }
    // What is left over really is just an NPC talking: chat, not a tell.
    match p().parse_body("a personal banker told you, 'Welcome to my bank!'") {
        Event::Chat {
            speaker,
            channel,
            message,
        } => {
            assert_eq!(speaker, Actor::Named("a personal banker".into()));
            assert_eq!(channel, "told you");
            assert_eq!(message, "Welcome to my bank!");
        }
        other => panic!("expected NPC chat, got {other:?}"),
    }
}

/// A pet's or a groupmate's spell resisting is its own event, with the
/// caster, so nothing that counts your resists counts theirs. The wider
/// pattern subsumes the "your" one, so the narrower has to come first.
#[test]
fn a_spell_your_pet_cast_can_be_resisted() {
    match p()
        .parse_body("A forest giant greenwood resisted Tharn`s warder's Spirit of Inferno Strike!")
    {
        Event::ResistedOther {
            target,
            caster,
            spell,
        } => {
            assert_eq!(target, Actor::Named("A forest giant greenwood".into()));
            assert_eq!(
                caster,
                Actor::Named("Tharn`s warder".into()),
                "greedy: the pet, not Tharn"
            );
            assert_eq!(spell, "Spirit of Inferno Strike");
        }
        other => panic!("expected another's resist, got {other:?}"),
    }
    // A spell whose own name carries a possessive splits at the last one,
    // which is the documented trade for getting pet casters right.
    match p().parse_body("Innoruuk resisted Gartik's Solon's Bewitching Bravura!") {
        Event::ResistedOther { spell, .. } => assert_eq!(spell, "Bewitching Bravura"),
        other => panic!("expected another's resist, got {other:?}"),
    }
    // Still yours when it is yours.
    match p().parse_body("Innoruuk resisted your Solon's Bewitching Bravura!") {
        Event::Resisted { target, spell } => {
            assert_eq!(target, Actor::Named("Innoruuk".into()));
            assert_eq!(spell, "Solon's Bewitching Bravura");
        }
        other => panic!("expected a resist, got {other:?}"),
    }
}

/// A corpse rotting is not a death. Counting it as one would double every
/// kill in the log, and the wordings are per creature, so it is matched
/// on shape rather than enumerated.
#[test]
fn a_rotting_corpse_is_not_a_second_death() {
    for line in [
        "A leaf drake's corpse collapses into a gory heap.",
        "A grove snake's corpse sinks to the ground, its scales dripping with rivulets of blood.",
    ] {
        match p().parse_body(line) {
            Event::CorpseDecayed { .. } => {}
            other => panic!("expected a decayed corpse for {line:?}, got {other:?}"),
        }
    }
    // The loot line names a corpse too, and must not be caught by it.
    match p().parse_body("--You have looted a Fire Beetle Eye from a fire beetle's corpse.--") {
        Event::Loot { .. } => {}
        other => panic!("expected loot, got {other:?}"),
    }
}

#[test]
fn heal_over_time_flagged() {
    let e = p().parse_body("You healed Tharn over time for 153 hit points by Efflorescing Heal.");
    match e {
        Event::Heal {
            over_time,
            amount,
            spell,
            ..
        } => {
            assert!(over_time);
            assert_eq!(amount, 153);
            assert_eq!(spell.as_deref(), Some("Efflorescing Heal"));
        }
        other => panic!("expected heal, got {other:?}"),
    }
}

#[test]
fn heal_without_spell_name() {
    let e = p().parse_body("You healed Tharn for 28 hit points.");
    match e {
        Event::Heal { spell, amount, .. } => {
            assert_eq!(spell, None);
            assert_eq!(amount, 28);
        }
        other => panic!("expected heal, got {other:?}"),
    }
}

#[test]
fn deaths_all_three_forms() {
    assert!(matches!(
        p().parse_body("You have slain a decaying skeleton!"),
        Event::Death {
            killer: Some(Actor::You),
            ..
        }
    ));
    match p().parse_body("Orc pawn has been slain by Reklar!") {
        Event::Death { victim, killer } => {
            assert_eq!(victim, Actor::Named("Orc pawn".into()));
            assert_eq!(killer, Some(Actor::Named("Reklar".into())));
        }
        other => panic!("expected death, got {other:?}"),
    }
    match p().parse_body("You have been slain by a lesser mummy!") {
        Event::Death { victim, killer } => {
            assert_eq!(victim, Actor::You);
            assert_eq!(killer, Some(Actor::Named("a lesser mummy".into())));
        }
        other => panic!("expected death, got {other:?}"),
    }
}

/// Clicking an item in a merchant's window, which prices a whole shop
/// without buying anything. Both wordings give the price of one item.
#[test]
fn a_merchant_quote_is_a_price_without_a_sale() {
    match p().parse_body("Blackeye told you, 'That'll be 7 copper per Muffin.'") {
        Event::ItemQuoted {
            item,
            merchant,
            coin,
        } => {
            assert_eq!(item, "Muffin");
            assert_eq!(merchant, "Blackeye");
            assert_eq!(coin.as_copper(), 7);
        }
        other => panic!("expected a quote, got {other:?}"),
    }
    // The other wording, and a merchant whose name is several lowercase
    // words rather than a proper noun.
    match p().parse_body(
        "a clockwork jeweler told you, 'That'll be 1 platinum 4 silver 9 copper \
         for the Jeweler's Kit.'",
    ) {
        Event::ItemQuoted {
            item,
            merchant,
            coin,
        } => {
            assert_eq!(item, "Jeweler's Kit");
            assert_eq!(merchant, "a clockwork jeweler");
            assert_eq!(coin.as_copper(), 1049);
        }
        other => panic!("expected a quote, got {other:?}"),
    }
}

/// A merchant offering to buy is quoting a different number, and must not
/// be read as what they sell for.
#[test]
fn an_offer_to_buy_is_not_an_asking_price() {
    let e = p().parse_body("Blackeye told you, 'I'll give you 1 copper for the Blackburrow Cask.'");
    assert!(
        !matches!(e, Event::ItemQuoted { .. }),
        "an offer to buy was read as an asking price: {e:?}"
    );
}

/// The only line that says what anything costs. Note the two spaces after
/// "for", which the client writes every time.
#[test]
fn purchase_captures_quantity_and_price() {
    match p().parse_body("You purchased 20 Water Flask from Lheron Drast for  4 platinum.") {
        Event::ItemPurchased {
            item,
            quantity,
            merchant,
            coin,
        } => {
            assert_eq!(item, "Water Flask");
            assert_eq!(quantity, 20);
            assert_eq!(merchant, "Lheron Drast");
            assert_eq!(coin.as_copper(), 4000);
        }
        other => panic!("expected a purchase, got {other:?}"),
    }
}

/// A merchant whose name is several words, and a price in every
/// denomination — the shape most purchases actually take.
#[test]
fn purchase_handles_multi_word_merchant_and_mixed_coin() {
    match p().parse_body(
        "You purchased 1 Backpack from a clockwork merchant for  9 gold 5 silver 2 copper.",
    ) {
        Event::ItemPurchased {
            item,
            quantity,
            merchant,
            coin,
        } => {
            assert_eq!(item, "Backpack");
            assert_eq!(quantity, 1);
            assert_eq!(merchant, "a clockwork merchant");
            assert_eq!(coin.as_copper(), 952);
        }
        other => panic!("expected a purchase, got {other:?}"),
    }
}

#[test]
fn loot_sold_captures_proceeds() {
    let e = p().parse_body(
        "You looted a Fire Beetle Eye from a fire beetle's corpse and sold it for 2 silver.",
    );
    match e {
        Event::Loot {
            item,
            quantity,
            source,
            disposition,
        } => {
            assert_eq!(item, "Fire Beetle Eye");
            assert_eq!(quantity, 1);
            assert_eq!(source, Some(Actor::Named("a fire beetle".into())));
            assert_eq!(disposition, LootDisposition::Sold(Coin::parse("2 silver")));
        }
        other => panic!("expected loot, got {other:?}"),
    }
}

#[test]
fn loot_depot_with_quantity() {
    let e = p().parse_body(
        "You looted 2 Spider Silk from a large spider's corpse and stored it in your tradeskill depot",
    );
    match e {
        Event::Loot {
            item,
            quantity,
            disposition,
            ..
        } => {
            assert_eq!(item, "Spider Silk");
            assert_eq!(quantity, 2);
            assert_eq!(
                disposition,
                LootDisposition::Stored {
                    destination: "tradeskill depot".into()
                }
            );
        }
        other => panic!("expected loot, got {other:?}"),
    }
}

/// Regression: an unhandled "stored it in …" destination used to fall
/// through to the plain rule, which swallowed the whole trailing clause
/// into the corpse name — so drop sources read
/// "a wan ghoul knight's corpse and stored it in your currency".
#[test]
fn stored_destinations_do_not_leak_into_the_corpse_name() {
    for (line, item, corpse, dest) in [
        (
            "You looted a Mote of Potential from a wan ghoul knight's corpse and stored it in your currency",
            "Mote of Potential",
            "a wan ghoul knight",
            "currency",
        ),
        (
            "You looted a Bracelet of Exertion +2 from Protector of Sky's corpse and stored it in your Dragon Hoard",
            "Bracelet of Exertion +2",
            "Protector of Sky",
            "Dragon Hoard",
        ),
    ] {
        match p().parse_body(line) {
            Event::Loot {
                item: got_item,
                source,
                disposition,
                ..
            } => {
                assert_eq!(got_item, item);
                assert_eq!(
                    source,
                    Some(Actor::Named(corpse.into())),
                    "corpse name must not absorb the trailing clause"
                );
                assert_eq!(
                    disposition,
                    LootDisposition::Stored {
                        destination: dest.into()
                    }
                );
            }
            other => panic!("expected loot for {line:?}, got {other:?}"),
        }
    }
}

/// The client reports zero-value auto-sales as "for free".
#[test]
fn sold_for_free_parses_as_zero_coin() {
    match p().parse_body("You looted a Rusty Dagger from a rat's corpse and sold it for free.") {
        Event::Loot {
            disposition,
            source,
            ..
        } => {
            assert_eq!(disposition, LootDisposition::Sold(Coin::default()));
            assert_eq!(source, Some(Actor::Named("a rat".into())));
        }
        other => panic!("expected loot, got {other:?}"),
    }
}

#[test]
fn loot_marked_form() {
    let e = p().parse_body(
        "--You have looted a Selo`s Drums of the March +3 from Lord Nagafen's corpse.--",
    );
    match e {
        Event::Loot { item, source, .. } => {
            assert_eq!(item, "Selo`s Drums of the March +3");
            assert_eq!(source, Some(Actor::Named("Lord Nagafen".into())));
        }
        other => panic!("expected loot, got {other:?}"),
    }
}

#[test]
fn loot_transmute_form() {
    let e = p().parse_body(
        "You looted a Cloak of Flames +3 from Lord Nagafen's corpse to create a Cloak of Flames +3",
    );
    match e {
        Event::Loot { disposition, .. } => {
            assert_eq!(
                disposition,
                LootDisposition::Transmuted {
                    into: "Cloak of Flames +3".into()
                }
            );
        }
        other => panic!("expected loot, got {other:?}"),
    }
}

#[test]
fn coin_from_corpse() {
    let e = p().parse_body("You receive 12 platinum, 3 silver and 4 copper from the corpse.");
    match e {
        Event::CoinLoot { coin } => assert_eq!(coin.as_copper(), 12_034),
        other => panic!("expected coin, got {other:?}"),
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
fn chat_channel_form() {
    match p().parse_body("Seizure tells NewPlayers:1, 'none'") {
        Event::Chat {
            speaker,
            channel,
            message,
        } => {
            assert_eq!(speaker, Actor::Named("Seizure".into()));
            assert_eq!(channel, "NewPlayers:1");
            assert_eq!(message, "none");
        }
        other => panic!("expected chat, got {other:?}"),
    }
}

/// Cosmetic and system lines must never be scored as combat. They may be
/// classified as Emote/System/Faction, or left Unknown for the spell
/// database to resolve, but must not become damage, misses or heals.
#[test]
fn flavour_text_never_becomes_combat() {
    for line in [
        "You feel replenished.",
        "Your wounds begin to heal.",
        "an imp protector winces.",
        "Auto attack is on.",
        "Your faction standing with Nagafen could not possibly get any worse.",
        "You whistle an ancient warsong.",
        "The jig sends energy zinging through your body.",
        "Your voice booms.",
    ] {
        let e = p().parse_body(line);
        assert!(
            !matches!(
                e,
                Event::Damage { .. }
                    | Event::Miss { .. }
                    | Event::Heal { .. }
                    | Event::Death { .. }
            ),
            "line {line:?} must not be scored as combat, got {e:?}"
        );
    }
}

/// Effect flavour text the spell database will resolve must be left as
/// Unknown by the parser, not swallowed by a broad cosmetic rule.
#[test]
fn spell_flavour_text_left_for_the_spell_database() {
    for line in [
        "You feel replenished.",
        "Your feet move faster.",
        "Your wounds begin to heal.",
    ] {
        assert!(
            matches!(p().parse_body(line), Event::Unknown),
            "line {line:?} should be left Unknown for spell resolution"
        );
    }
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

/// `/pet leader` is a say line, so it has to beat the generic chat rule to
/// the match or it arrives as ordinary conversation.
#[test]
fn pet_leader_beats_the_chat_rule() {
    match p().parse_body("Xabarn says, 'My leader is Brennagh.'") {
        Event::PetLeader { pet, leader } => {
            assert_eq!(pet.display("Tharn"), "Xabarn");
            assert_eq!(leader.display("Tharn"), "Brennagh");
        }
        other => panic!("expected a pet leader line, got {other:?}"),
    }
}

/// An ordinary say that merely mentions a leader is still conversation.
#[test]
fn ordinary_say_is_not_a_pet_leader_line() {
    match p().parse_body("Trux says, 'need to be in a town no to guild leader'") {
        Event::Chat { .. } => {}
        other => panic!("expected chat, got {other:?}"),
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

/// The generic third-person melee rule is the most dangerous pattern in the
/// table; verify a non-combat sentence of the same shape is rejected.
#[test]
fn non_combat_verb_rejected_by_melee_rule() {
    let e = p().parse_body("Someone waits patiently for 5 points of damage.");
    assert!(matches!(e, Event::Unknown), "got {e:?}");
}

#[test]
fn parse_tell_matches_parse_line() {
    let p = Parser::new("Tharn");
    for line in [
        "[Mon Nov 16 12:00:00 2026] Orrin tells you, 'one'",
        "[Mon Nov 16 12:00:01 2026]  You told Orrin, 'two spaces'",
        "[Mon Nov 16 12:00:02 2026] You told Garrow, 'four'",
        "[Mon Nov 16 12:00:03 2026] You slash a gnoll for 120 points of damage.",
    ] {
        let full = p
            .parse_line(line)
            .filter(|e| matches!(e.event, Event::Tell { .. }))
            .map(|e| format!("{} {:?}", e.timestamp, e.event));
        let tell = p
            .parse_tell(line)
            .map(|e| format!("{} {:?}", e.timestamp, e.event));
        assert_eq!(tell, full, "{line}");
    }
}

/// A loot quantity is checked like any other amount: one when the line has
/// none, the number up to `MAX_AMOUNT`, and past it not a loot at all rather
/// than a loot of one.
#[test]
fn a_loot_quantity_past_the_cap_is_not_a_loot_of_one() {
    let qty = |line: &str| match p().parse_body(line) {
        Event::Loot { quantity, .. } | Event::LootLeft { quantity, .. } => Some(quantity),
        _ => None,
    };
    let forms = [
        "--You have looted {} Bone Chip from a gnoll's corpse.--",
        "--You left {} Bone Chip on a gnoll.--",
        "You looted {} Bone Chip from a gnoll's corpse and sold it for 2 silver.",
        "You looted {} Bone Chip from a gnoll's corpse and stored it in your tradeskill depot.",
        "You looted {} Bone Chip from a gnoll's corpse to create a Bone Charm",
        "You looted {} Bone Chip from a gnoll's corpse.",
    ];
    for f in forms {
        assert_eq!(qty(&f.replace("{} ", "a ")), Some(1), "{f}");
        assert_eq!(
            qty(&f.replace("{}", &MAX_AMOUNT.to_string())),
            Some(MAX_AMOUNT),
            "{f}"
        );
        for big in [
            (MAX_AMOUNT + 1).to_string(),
            "99999999999999999999999".to_string(),
        ] {
            assert_eq!(qty(&f.replace("{}", &big)), None, "{f} {big}");
        }
    }
}

/// A coordinate that is not a number is not a location at the origin.
#[test]
fn a_location_that_is_not_a_number_is_not_the_origin() {
    match p().parse_body("Your Location is -120.50, 3.25, 0.00") {
        Event::Location { x, y, z } => assert_eq!((x, y, z), (-120.5, 3.25, 0.0)),
        other => panic!("{other:?}"),
    }
    let huge = "9".repeat(400);
    for line in [
        "Your Location is 1.2.3, 4.00, 5.00".to_string(),
        "Your Location is ., 4.00, 5.00".to_string(),
        format!("Your Location is {huge}, 4.00, 5.00"),
    ] {
        assert!(
            !matches!(p().parse_body(&line), Event::Location { .. }),
            "{line}"
        );
    }
}
