//! Hits, misses, spells, damage over time, heals and deaths.

use super::*;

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

/// The generic third-person melee rule is the most dangerous pattern in the
/// table; verify a non-combat sentence of the same shape is rejected.
#[test]
fn non_combat_verb_rejected_by_melee_rule() {
    let e = p().parse_body("Someone waits patiently for 5 points of damage.");
    assert!(matches!(e, Event::Unknown), "got {e:?}");
}
