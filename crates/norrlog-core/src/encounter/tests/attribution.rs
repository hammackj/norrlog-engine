//! Whose damage, healing, casts and pets count, and toward whom.

use super::*;

#[test]
fn damage_split_by_kind_and_ability() {
    let encs = run(&[
        (100, "You slash a lesser mummy for 100 points of damage."),
        (
            101,
            "You hit a lesser mummy for 40 points of magic damage by Shallow Breath.",
        ),
        (
            102,
            "A lesser mummy has taken 30 damage from your Drifting Death IV.",
        ),
        (
            103,
            "A lesser mummy is pierced by YOUR thorns for 10 points of non-melee damage.",
        ),
        (104, "You have slain a lesser mummy!"),
    ]);
    let you = encs[0].actors.get("you").unwrap();
    assert_eq!(you.damage_done, 180);
    assert_eq!(you.damage_by_kind.get("melee"), Some(&100));
    assert_eq!(you.damage_by_kind.get("spell"), Some(&40));
    assert_eq!(you.damage_by_kind.get("dot"), Some(&30));
    assert_eq!(you.damage_by_kind.get("damage shield"), Some(&10));
    assert_eq!(you.by_ability.get("Shallow Breath").unwrap().total, 40);
}

/// Crit rate must be reported per mechanism. Damage shields never crit, so
/// folding them into one denominator drags the melee rate down.
#[test]
fn crit_rate_is_split_by_damage_kind() {
    let encs = run(&[
        // Melee: 2 hits, 1 crit => 50%.
        (100, "You slash a mob for 100 points of damage. (Critical)"),
        (101, "You slash a mob for 50 points of damage."),
        // Dot: 2 ticks, 1 crit => 50%.
        (
            102,
            "A mob has taken 30 damage from your Drifting Death IV. (Critical)",
        ),
        (
            103,
            "A mob has taken 20 damage from your Drifting Death IV.",
        ),
        // Damage shield: never crits.
        (
            104,
            "A mob is pierced by YOUR thorns for 10 points of non-melee damage.",
        ),
        (
            105,
            "A mob is pierced by YOUR thorns for 10 points of non-melee damage.",
        ),
        (106, "You have slain a mob!"),
    ]);
    let you = encs[0].actors.get("you").unwrap();

    assert!((you.crit_rate_for("melee") - 0.5).abs() < 1e-9);
    assert!((you.crit_rate_for("dot") - 0.5).abs() < 1e-9);
    assert_eq!(you.crit_rate_for("damage shield"), 0.0);

    // The combined figure is diluted by the uncrittable damage shield.
    assert!(
        you.crit_rate() < 0.4,
        "combined rate ({}) should be lower than either real rate",
        you.crit_rate()
    );

    let bd = you.crit_breakdown();
    assert_eq!(bd.len(), 3, "only mechanisms actually used appear");
    let melee = bd.iter().find(|(k, ..)| *k == "melee").unwrap();
    assert_eq!((melee.1, melee.2), (2, 1));
}

#[test]
fn crits_and_misses_feed_rates() {
    let encs = run(&[
        (
            100,
            "You slash a lesser mummy for 100 points of damage. (Critical)",
        ),
        (101, "You slash a lesser mummy for 50 points of damage."),
        (102, "You try to slash a lesser mummy, but miss!"),
        (103, "You have slain a lesser mummy!"),
    ]);
    let you = encs[0].actors.get("you").unwrap();
    assert_eq!(you.hits, 2);
    assert_eq!(you.misses, 1);
    assert_eq!(you.crits, 1);
    assert!((you.crit_rate() - 0.5).abs() < 1e-9);
    assert!((you.accuracy() - 2.0 / 3.0).abs() < 1e-9);
}

/// "Total damage" counts both sides, which is not what a damage meter is
/// usually asked for. The two must be reported distinctly.
#[test]
fn damage_to_enemies_excludes_what_the_enemy_dealt_to_you() {
    let encs = run(&[
        (100, "You slash Cazic-Thule for 300 points of damage."),
        (101, "Cazic-Thule hits YOU for 200 points of damage."),
        (102, "You have slain Cazic-Thule!"),
    ]);
    let e = &encs[0];
    assert_eq!(e.total_damage(), 500, "both sides combined");
    assert_eq!(e.damage_to_enemies(), 300, "only what the enemy absorbed");
    assert_eq!(e.damage_to_allies(), 200);
    assert_eq!(e.your_damage_taken(), 200);
}

/// A charmed pet fights for you, so what it deals counts toward the enemy,
/// and what it absorbs does not count as damage to your side.
#[test]
fn charmed_pet_damage_counts_toward_the_enemy() {
    let encs = run(&[
        (100, "You slash a fire giant for 100 points of damage."),
        (
            101,
            "An imp protector told you, 'Attacking a fire giant Master.'",
        ),
        (
            102,
            "An imp protector slashes a fire giant for 400 points of damage.",
        ),
        (103, "A fire giant hits YOU for 50 points of damage."),
    ]);
    let e = &encs[0];
    assert_eq!(
        e.damage_to_enemies(),
        500,
        "your 100 plus the charmed pet's 400"
    );
    assert_eq!(e.damage_to_allies(), 50);
}

/// The reported case: with a charmed pet, "damage to enemy" read higher
/// than everything the player and the pet had dealt.
///
/// A charmed mob keeps `damaged_by_you` from the pull that landed the
/// charm, so every hit the boss put into the pet was being scored as
/// damage into the enemy. Damage dealt to it *before* the charm is a
/// different matter and still counts — then it really was the enemy.
#[test]
fn a_boss_beating_on_your_charmed_pet_is_not_damage_to_the_enemy() {
    let mut t = EncounterTracker::new("Tharn");
    let imp = Actor::Named("An imp protector".into());
    let push = |t: &mut EncounterTracker, ts: i64, line: &str| {
        for e in &entries(&[(ts, line)]) {
            t.push(e);
        }
    };
    // You soften the imp up, then charm it.
    push(
        &mut t,
        100,
        "You slash An imp protector for 70 points of damage.",
    );
    t.set_charmed(101, &imp, true);
    // Now it fights for you, and the boss turns on it.
    push(
        &mut t,
        102,
        "You slash a fire giant for 100 points of damage.",
    );
    push(
        &mut t,
        103,
        "An imp protector slashes a fire giant for 400 points of damage.",
    );
    push(
        &mut t,
        104,
        "A fire giant hits An imp protector for 250 points of damage.",
    );
    push(
        &mut t,
        105,
        "A fire giant hits YOU for 50 points of damage.",
    );
    let enc = t.flush().expect("encounter");

    // The giant absorbed 500; the imp absorbed 70 while it was still an
    // enemy. The 250 it took as your pet is not damage into the enemy.
    assert_eq!(
        enc.damage_to_enemies(),
        570,
        "500 into the giant, 70 into the imp before it was charmed"
    );
    // And it is not more than your side actually dealt.
    assert!(
        enc.damage_to_enemies() <= enc.your_damage_with_pets() + 70,
        "to_enemies {} must not exceed what you and the pet dealt",
        enc.damage_to_enemies()
    );
    // Your side absorbed the rest: your 50 plus the pet's 250.
    assert_eq!(enc.damage_to_allies(), 300);
    // Nothing is lost between the two halves.
    assert_eq!(
        enc.damage_to_enemies() + enc.damage_to_allies(),
        enc.total_damage(),
        "every point lands on one side or the other"
    );
}

/// The headline is your side's output, not everything the boss absorbed.
/// Another player pounding the same target must not inflate your number.
#[test]
fn damage_to_enemies_is_your_side_only() {
    let encs = run(&[
        (100, "You slash a giant for 100 points of damage."),
        (101, "Kallous slashes a giant for 900 points of damage."),
        (110, "You have slain a giant!"),
    ]);
    let e = &encs[0];
    assert_eq!(e.damage_to_enemies(), 100, "yours, not Kallous's");
    assert_eq!(
        e.damage_absorbed_by_enemies(),
        1000,
        "the giant did absorb all of it, and that is still available"
    );
}

/// Cannibalization trades health for mana. It is damage, but it was never
/// aimed at anything, so it is neither damage to the enemy nor a spell in
/// the output breakdown.
#[test]
fn self_inflicted_damage_is_not_damage_to_the_enemy() {
    let encs = run(&[
        (100, "You slash a giant for 100 points of damage."),
        (
            101,
            "You hit yourself for 60 points of unresistable damage by Cannibalization I.",
        ),
        (110, "You have slain a giant!"),
    ]);
    let e = &encs[0];
    let you = e.actors.get("you").unwrap();
    assert_eq!(you.damage_done, 160, "it is still damage you dealt");
    assert_eq!(you.self_damage, 60);
    assert_eq!(e.damage_to_enemies(), 100, "but none of it reached a giant");

    let cann = you.by_ability.get("Cannibalization I").expect("recorded");
    assert!(cann.self_inflicted);
    assert_eq!(
        ability_group(&cann.kind, cann.self_inflicted),
        "Other",
        "a cost, not output"
    );
    let slash = you
        .by_ability
        .get("slash")
        .or_else(|| you.by_ability.get("melee"));
    if let Some(sl) = slash {
        assert!(!sl.self_inflicted);
        assert_eq!(ability_group(&sl.kind, sl.self_inflicted), "Melee");
    }
}

/// A proc is cast under its ranked name and lands under its base one, so
/// it was being reported as two abilities: one that was cast and never
/// hit, one that hit and was never cast.
#[test]
fn a_procs_casts_land_on_the_row_its_damage_did() {
    let encs = run(&[
        (100, "You begin casting Puma Maw II."),
        (
            101,
            "You hit a giant for 154 points of prismatic damage by Puma Maw.",
        ),
        (102, "You begin casting Puma Maw II."),
        (
            103,
            "You hit a giant for 154 points of prismatic damage by Puma Maw.",
        ),
        // A spell that lands under the name it was cast with must not be
        // folded — that would split one ability into two.
        (104, "You begin casting Envenomed Bolt X."),
        (
            105,
            "You hit a giant for 400 points of poison damage by Envenomed Bolt X.",
        ),
        (110, "You have slain a giant!"),
    ]);
    let you = encs[0].actors.get("you").unwrap();
    assert!(
        !you.by_ability.contains_key("Puma Maw II"),
        "no phantom row: {:?}",
        you.by_ability.keys().collect::<Vec<_>>()
    );
    let puma = you.by_ability.get("Puma Maw").expect("the proc");
    assert_eq!((puma.hits, puma.casts, puma.total), (2, 2, 308));

    let bolt = you.by_ability.get("Envenomed Bolt X").expect("unfolded");
    assert_eq!((bolt.hits, bolt.casts, bolt.total), (1, 1, 400));
    assert!(!you.by_ability.contains_key("Envenomed Bolt"));
}

/// A pet's procs are most of what it contributes, so its casts count too.
#[test]
fn a_pets_casts_are_recorded_like_your_own() {
    let encs = run(&[
        (100, "Venobtik says, 'My leader is Tharn.'"),
        (101, "Venobtik slashes a giant for 40 points of damage."),
        (102, "Venobtik begins casting Puma Maw II."),
        (
            103,
            "Venobtik hit a giant for 154 points of prismatic damage by Puma Maw.",
        ),
        (110, "You have slain a giant!"),
    ]);
    let pet = encs[0].actors.get("venobtik").expect("the pet");
    let puma = pet.by_ability.get("Puma Maw").expect("its proc");
    assert_eq!((puma.hits, puma.casts, puma.total), (1, 1, 154));

    // A creature that is not yours contributes nothing here.
    let encs = run(&[
        (100, "You slash a giant for 10 points of damage."),
        (101, "A wandering shaman begins casting Puma Maw II."),
        (110, "You have slain a giant!"),
    ]);
    assert!(
        !encs[0].actors.contains_key("a wandering shaman"),
        "a passing caster is not a combatant"
    );
}

/// Anyone already in the fight has their casts counted, the creature
/// included; a caster who is not in it still is not added by casting.
#[test]
fn casts_by_anyone_already_fighting_are_counted() {
    let encs = run(&[
        (100, "You slash a giant for 10 points of damage."),
        (101, "Orrin hits a giant for 40 points of damage."),
        (102, "Orrin begins casting Complete Heal."),
        (103, "Orrin begins casting Complete Heal."),
        (104, "A giant begins casting Fire Breath."),
        (105, "Mirela begins casting Complete Heal."),
        (110, "You have slain a giant!"),
    ]);
    let e = &encs[0];
    let heal = e.actors["orrin"]
        .by_ability
        .get("Complete Heal")
        .expect("counted");
    assert_eq!((heal.casts, heal.hits, heal.total), (2, 0, 0));
    assert_eq!(e.actors["a giant"].by_ability["Fire Breath"].casts, 1);
    assert!(
        !e.actors.contains_key("mirela"),
        "casting does not make a bystander a combatant"
    );
}

/// Two creatures with one name are one row, and nothing in the log can
/// separate them. What the log does say is that they were two.
#[test]
fn a_creature_fighting_its_own_name_marks_the_row_as_shared() {
    let encs = run(&[
        (
            100,
            "You slash a fire giant warrior for 100 points of damage.",
        ),
        // Your charmed one, fighting another of the same name. The log
        // writes both as the same actor.
        (
            101,
            "A fire giant warrior hits a fire giant warrior for 196 points of damage.",
        ),
        (110, "You have slain a fire giant warrior!"),
    ]);
    let giant = encs[0].actors.get("a fire giant warrior").unwrap();
    assert!(giant.name_shared, "the row pools at least two creatures");

    // A creature hitting something else is not evidence of anything.
    let encs = run(&[
        (100, "You slash a giant for 10 points of damage."),
        (101, "A giant hits a rat for 5 points of damage."),
        (110, "You have slain a giant!"),
    ]);
    assert!(!encs[0].actors.get("a giant").unwrap().name_shared);
    assert!(!encs[0].actors.get("a rat").unwrap().name_shared);
}

/// A short fight may produce no attack line naming both, but the kill line
/// still does.
#[test]
fn a_creature_slain_by_its_own_name_marks_the_row_as_shared() {
    let encs = run(&[
        (100, "You slash an imp protector for 10 points of damage."),
        (101, "An imp protector has been slain by an imp protector!"),
    ]);
    let imp = encs[0].actors.get("an imp protector").unwrap();
    assert!(imp.name_shared);

    // Your own killing blow says nothing about how many there were.
    let encs = run(&[
        (100, "You slash a rat for 10 points of damage."),
        (101, "A rat has been slain by Tharn!"),
    ]);
    assert!(!encs[0].actors.get("a rat").unwrap().name_shared);
}

/// "What is hitting me" has to be accumulated on the receiving actor: an
/// attacker's outgoing totals are spread across everything it fought.
#[test]
fn incoming_damage_is_broken_down_on_the_receiver() {
    let encs = run(&[
        (100, "You slash a giant for 10 points of damage."),
        (101, "A giant hits YOU for 200 points of damage."),
        (102, "A giant hits YOU for 100 points of damage."),
        (
            103,
            "a giant hit you for 60 points of fire damage by Draught of Fire.",
        ),
        (
            104,
            "You have taken 20 damage from Choking by a thunder spirit.",
        ),
        (105, "A thunder spirit hits YOU for 30 points of damage."),
        (106, "A giant tries to hit YOU, but misses!"),
    ]);
    let you = encs[0].actors.get("you").unwrap();

    assert_eq!(you.damage_taken, 410);
    assert_eq!(you.damage_taken_by_kind.get("melee"), Some(&330));
    assert_eq!(you.damage_taken_by_kind.get("spell"), Some(&60));
    assert_eq!(you.damage_taken_by_kind.get("dot"), Some(&20));

    // Which attack hurt most.
    let worst = you.incoming_by_ability();
    assert_eq!(worst[0].0, "hits");
    assert_eq!(worst[0].1.total, 330);
    assert_eq!(worst[0].1.max, 200, "biggest single hit");

    // Who hurt most.
    // The canonical name is whichever casing was seen first.
    let by_src = you.incoming_by_source();
    assert_eq!(by_src[0].0, "a giant");
    assert_eq!(by_src[0].1, 360);
    assert_eq!(by_src[1].1, 50);

    assert_eq!(you.attacks_missed, 1);
    assert!(you.avoidance_rate() > 0.0);
}

/// The log writes "A giant" and "a giant" for one creature; the incoming
/// source tally must not split it into two attackers.
#[test]
fn incoming_source_folds_name_casing() {
    let encs = run(&[
        (100, "You slash a giant for 10 points of damage."),
        (101, "A giant hits YOU for 100 points of damage."),
        (
            102,
            "a giant hit you for 50 points of fire damage by Draught of Fire.",
        ),
    ]);
    let you = encs[0].actors.get("you").unwrap();
    let by_src = you.incoming_by_source();
    assert_eq!(by_src.len(), 1, "one attacker, not two: {by_src:?}");
    assert_eq!(by_src[0].1, 150);
}

/// A mob splitting its attention must not have all its output counted as
/// incoming to one victim.
#[test]
fn incoming_excludes_damage_dealt_to_others() {
    let encs = run(&[
        (100, "You slash a giant for 10 points of damage."),
        (101, "A giant hits YOU for 100 points of damage."),
        (102, "A giant hits Reklar for 900 points of damage."),
    ]);
    let you = encs[0].actors.get("you").unwrap();
    assert_eq!(you.damage_taken, 100, "only what hit you");
    assert_eq!(you.damage_taken_by_source.get("a giant"), Some(&100));
    // The attacker's own outgoing total is the full 1000.
    assert_eq!(encs[0].actors.get("a giant").unwrap().damage_done, 1000);
}

#[test]
fn damage_taken_is_attributed_to_the_target() {
    let encs = run(&[
        (100, "A lesser mummy hits YOU for 30 points of damage."),
        (101, "You slash a lesser mummy for 10 points of damage."),
        (102, "You have slain a lesser mummy!"),
    ]);
    let you = encs[0].actors.get("you").unwrap();
    assert_eq!(you.damage_taken, 30);
    assert_eq!(you.damage_done, 10);
    let mummy = encs[0].actors.get("a lesser mummy").unwrap();
    assert_eq!(mummy.damage_done, 30);
    assert!(mummy.damaged_by_you);
}

/// The crit-heal line used to match no rule, so this is as much about the
/// 306 reaching `healing_done` as about the crit being counted.
#[test]
fn crit_heals_are_counted_and_kept_apart_from_melee_crits() {
    let encs = run(&[
        (100, "You slash a mob for 10 points of damage. (Critical)"),
        (
            101,
            "You healed Tharn over time for 306 hit points by Efflorescing Heal. (Critical)",
        ),
        (
            102,
            "You healed Tharn for 100 hit points by Efflorescing Heal.",
        ),
    ]);
    let you = encs[0].actors.get("you").unwrap();
    assert_eq!(you.healing_done, 406, "the flagged heal must still count");
    assert_eq!(you.heals, 2);
    assert_eq!(you.heal_crits, 1);
    assert!((you.heal_crit_rate() - 0.5).abs() < f64::EPSILON);
    // The melee crit is a separate mechanic and must not be mixed in.
    assert_eq!(you.crits, 1);
    let eh = you.healing_by_spell.get("Efflorescing Heal").unwrap();
    assert_eq!(eh.hits, 2);
    assert_eq!(eh.crits, 1);
}

/// Overhealing is only claimed for lines that stated both numbers.
#[test]
fn overhealing_is_measured_over_a_stated_denominator() {
    let encs = run(&[
        (100, "You slash a mob for 10 points of damage."),
        (
            101,
            "Jabarab healed himself for 47 (241) hit points by Lay on Hands.",
        ),
        (
            102,
            "Jabarab healed himself for 0 (6) hit points by Lifetap.",
        ),
        // No pre-cap figure: it must not be assumed to have wasted nothing.
        (
            103,
            "Jabarab healed himself for 90 hit points by Healing Water.",
        ),
    ]);
    let j = encs[0].actors.get("jabarab").unwrap();
    assert_eq!(j.healing_done, 137);
    assert_eq!(j.heals, 3);
    assert_eq!(j.healing_attempted, 247);
    assert_eq!(j.over_healing, 194 + 6);
    assert_eq!(
        j.heals_measured_for_overheal, 2,
        "the third heal said nothing, so it is not in the denominator"
    );
}

/// A slay is a crit, and it is separable from an ordinary critical.
#[test]
fn crits_are_tallied_by_mechanism() {
    let encs = run(&[
        (100, "You slash a mob for 10 points of damage. (Critical)"),
        (
            101,
            "You slash a mob for 900 points of damage. (Slay Undead)",
        ),
        (
            102,
            "You slash a mob for 800 points of damage. (Riposte Slay Undead)",
        ),
        (103, "You slash a mob for 5 points of damage."),
    ]);
    let you = encs[0].actors.get("you").unwrap();
    assert_eq!(you.hits, 4);
    assert_eq!(you.crits, 3, "both slay hits are criticals");
    assert_eq!(you.crits_by_kind.get("melee").copied(), Some(3));
    assert_eq!(
        you.crit_causes(),
        vec![("Slay Undead".to_string(), 2), ("Critical".to_string(), 1)]
    );
}

#[test]
fn healing_is_broken_down_by_spell() {
    let encs = run(&[
        (100, "You slash a mob for 10 points of damage."),
        (101, "You healed Tharn for 300 hit points by Healing Water."),
        (102, "You healed Tharn for 200 hit points by Healing Water."),
        (
            103,
            "You healed Tharn over time for 50 hit points by Blooming Heal.",
        ),
        (104, "You healed Tharn for 25 hit points."),
    ]);
    let you = encs[0].actors.get("you").unwrap();
    assert_eq!(you.healing_done, 575);
    let hw = you.healing_by_spell.get("Healing Water").unwrap();
    assert_eq!(hw.total, 500);
    assert_eq!(hw.hits, 2);
    assert_eq!(hw.max, 300);
    assert_eq!(you.healing_by_spell.get("Blooming Heal").unwrap().total, 50);
    // Unnamed heals must still land somewhere rather than vanishing.
    assert_eq!(you.healing_by_spell.get("heal").unwrap().total, 25);

    let ranked = you.spells_by_healing();
    assert_eq!(ranked[0].0, "Healing Water");
    // Heals must not pollute the damage breakdown.
    assert!(!you.by_ability.contains_key("Healing Water"));
}

#[test]
fn damage_taken_ranking_finds_who_took_the_beating() {
    let encs = run(&[
        (100, "A giant hits YOU for 500 points of damage."),
        (101, "A giant hits Reklar for 100 points of damage."),
        (102, "You slash a giant for 10 points of damage."),
    ]);
    let ranked = encs[0].damage_taken_ranking();
    assert_eq!(ranked[0].1.name, "Tharn");
    assert_eq!(ranked[0].1.damage_taken, 500);
    assert_eq!(ranked[1].1.damage_taken, 100);
    assert_eq!(encs[0].your_damage_taken(), 500);
}

/// A pure healer deals no damage; filtering meters on damage alone would
/// erase them from every view.
#[test]
fn pure_healer_still_counts_as_active() {
    let encs = run(&[
        (100, "You slash a mob for 10 points of damage."),
        (
            101,
            "Cleric healed Tharn for 400 hit points by Superior Healing.",
        ),
    ]);
    let cleric = encs[0].actors.get("cleric").unwrap();
    assert_eq!(cleric.damage_done, 0);
    assert!(
        cleric.is_active(),
        "a healer with no damage is still active"
    );
    assert!(
        encs[0]
            .active_actors()
            .iter()
            .any(|(_, s)| s.name == "Cleric"),
        "healer must appear among active actors"
    );
    assert!(
        !encs[0]
            .damage_ranking()
            .iter()
            .any(|(_, s)| s.name == "Cleric"),
        "but not in the damage meter"
    );
    assert_eq!(encs[0].healing_ranking()[0].1.name, "Cleric");
}

#[test]
fn healing_inside_a_fight_is_recorded() {
    let encs = run(&[
        (100, "You slash a lesser mummy for 10 points of damage."),
        (101, "You healed Tharn for 500 hit points by Healing Water."),
        (102, "You have slain a lesser mummy!"),
    ]);
    let you = encs[0].actors.get("you").unwrap();
    assert_eq!(you.healing_done, 500);
    assert_eq!(you.healing_received, 500);
    assert!(you.healed_by_you);
    assert!((encs[0].hps("you") - 250.0).abs() < 1e-9);
}

#[test]
fn damage_ranking_orders_by_output() {
    let encs = run(&[
        (100, "You slash a mob for 10 points of damage."),
        (101, "Reklar slashes a mob for 90 points of damage."),
        (102, "You have slain a mob!"),
    ]);
    let ranking = encs[0].damage_ranking();
    assert_eq!(ranking[0].1.name, "Reklar");
    assert_eq!(ranking[0].1.damage_done, 90);
    assert_eq!(ranking[1].1.damage_done, 10);
}

#[test]
fn deaths_are_recorded_with_killer() {
    let encs = run(&[
        (100, "A lesser mummy hits YOU for 30 points of damage."),
        (101, "You have been slain by a lesser mummy!"),
    ]);
    let e = &encs[0];
    assert_eq!(e.deaths.len(), 1);
    assert_eq!(e.deaths[0].victim, "Tharn");
    assert_eq!(e.deaths[0].killer.as_deref(), Some("a lesser mummy"));
    assert_eq!(e.actors.get("you").unwrap().deaths, 1);
    assert_eq!(e.actors.get("a lesser mummy").unwrap().killing_blows, 1);
}

#[test]
fn charmed_pet_damage_is_credited_to_you() {
    let encs = run(&[
        // It is an enemy first. That is what tells it apart from a pet you
        // summoned, which says the same words when ordered to attack.
        (99, "An imp protector hits YOU for 20 points of damage."),
        (
            100,
            "You slash a fire giant warrior for 100 points of damage.",
        ),
        (
            101,
            "An imp protector told you, 'Attacking a fire giant warrior Master.'",
        ),
        (
            102,
            "An imp protector slashes a fire giant warrior for 400 points of damage.",
        ),
        (103, "You have slain a fire giant warrior!"),
    ]);
    let e = &encs[0];
    let imp = e.actors.get("an imp protector").unwrap();
    assert!(imp.charmed_by_you);
    assert_eq!(imp.damage_while_charmed, 400);
    // Personal damage stays honest...
    assert_eq!(e.actors.get("you").unwrap().damage_done, 100);
    // ...but the pet-inclusive figure reflects the whole pull.
    assert_eq!(e.your_damage_with_pets(), 500);
    assert_eq!(e.your_pets().len(), 1);
    // A "Master" line alone would not prove a charm — a summoned pet says
    // the same thing. One from a creature that was hitting you moments
    // earlier does, so this fight belongs on the charm-specific list.
    assert_eq!(e.charmed_pets().len(), 1);
    assert!(e.actors.get("an imp protector").unwrap().charm_seen);
}

#[test]
fn damage_before_the_charm_is_not_credited() {
    let encs = run(&[
        // The imp is a hostile mob first.
        (100, "An imp protector hits YOU for 50 points of damage."),
        (101, "An imp protector told you, 'Attacking a rat Master.'"),
        (
            102,
            "An imp protector slashes a rat for 30 points of damage.",
        ),
        (103, "You slash a rat for 1 point of damage."),
    ]);
    let imp = encs[0].actors.get("an imp protector").unwrap();
    assert_eq!(imp.damage_done, 80, "all damage is still recorded");
    assert_eq!(
        imp.damage_while_charmed, 30,
        "only post-charm damage counts toward your total"
    );
    assert_eq!(encs[0].your_damage_with_pets(), 31);
}

#[test]
fn charm_break_stops_crediting_pet_damage() {
    // The tracker no longer reads charm from effects wearing off — which
    // spell it was decides that, and naming spells needs the database.
    // The caller reports the break through `set_charmed`.
    let mut t = EncounterTracker::new("Tharn");
    let before = entries(&[
        (99, "An imp protector hits YOU for 5 points of damage."),
        (100, "You slash a rat for 1 point of damage."),
        (101, "An imp protector told you, 'Attacking a rat Master.'"),
        (
            102,
            "An imp protector slashes a rat for 30 points of damage.",
        ),
    ]);
    for e in &before {
        t.push(e);
    }
    t.set_charmed(103, &Actor::Named("An imp protector".into()), false);
    for e in &entries(&[(104, "An imp protector hits YOU for 70 points of damage.")]) {
        t.push(e);
    }
    let enc = t.flush().expect("encounter");

    let imp = enc.actors.get("an imp protector").unwrap();
    assert_eq!(
        imp.damage_while_charmed, 30,
        "damage after the charm broke must not be credited"
    );
    assert_eq!(enc.your_damage_with_pets(), 31);
}

/// A creature you hold does not attack you. When one does, that is the
/// break — the only line saying so when no spell can be named.
#[test]
fn a_held_creature_hitting_you_is_the_break() {
    let encs = run(&[
        (99, "An imp protector hits YOU for 10 points of damage."),
        (100, "You slash a rat for 1 point of damage."),
        (101, "An imp protector told you, 'Attacking a rat Master.'"),
        (
            104,
            "An imp protector slashes a rat for 30 points of damage.",
        ),
        // The charm comes loose and it turns on you.
        (106, "An imp protector hits YOU for 50 points of damage."),
        (112, "You slash a rat for 1 point of damage."),
    ]);
    let st = encs[0].actors.get("an imp protector").expect("pet");
    assert_eq!(st.charm_breaks, 1);
    assert_eq!(st.charmed_seconds, 5, "101 to 106, and no longer");
    assert_eq!(
        st.damage_while_charmed, 30,
        "the blow that broke it is not your pet's work"
    );
    assert_eq!(st.damage_done, 90, "though it is still its own damage");
}

/// A summoned pet answers "Master" in the same words a charmed mob does,
/// and its generated name matches no convention. What it never does is
/// fight you — so it must not reach the charm overlay, which is where two
/// of these sat for weeks.
#[test]
fn a_summoned_pet_that_never_fought_you_is_not_a_charm() {
    let mut t = EncounterTracker::new("Tharn");
    for e in &entries(&[
        (100, "You slash a giant spider for 10 points of damage."),
        (101, "Janer told you, 'Attacking a giant spider Master.'"),
        (102, "Janer slashes a giant spider for 90 points of damage."),
    ]) {
        t.push(e);
    }
    assert!(
        t.charmed_now().is_empty(),
        "nothing here says this was ever an enemy: {:?}",
        t.charmed_now()
    );

    let enc = t.flush().expect("encounter");
    let janer = enc.actors.get("janer").expect("the pet");
    assert!(!janer.charm_seen, "and no charm may be claimed");
    assert!(janer.is_yours(), "though it plainly fights for you");
    assert_eq!(
        enc.your_damage_with_pets(),
        100,
        "so all of its damage counts, not the zero seconds it was charmed"
    );
}

/// `/pet leader` answers for a charmed mob too — the pet window lists it.
/// Reading that as proof of summoning stopped its charm being counted.
#[test]
fn pet_leader_on_a_charmed_mob_does_not_make_it_summoned() {
    let mut t = EncounterTracker::new("Tharn");
    for e in &entries(&[
        (99, "A fire giant warrior hits YOU for 10 points of damage."),
        (100, "You slash a rat for 1 point of damage."),
        (
            101,
            "A fire giant warrior told you, 'Attacking a rat Master.'",
        ),
        (102, "A fire giant warrior says, 'My leader is Tharn.'"),
    ]) {
        t.push(e);
    }
    assert_eq!(
        t.charmed_now(),
        vec!["A fire giant warrior".to_string()],
        "still held after the command"
    );
    let st = &t.current().unwrap().actors["a fire giant warrior"];
    assert!(!st.summoned, "the pet window does not make it summoned");
    assert!(st.charm_seen, "and the charm still reads as a charm");
    assert_eq!(st.owner.as_deref(), Some("Tharn"), "whose it is, though");
}

/// Asked in the moment a charm has lapsed, the command still answers —
/// and the creature is not held right then. It has hit you, though, and
/// nothing you summoned ever has. Branding it summoned stopped its charm
/// being counted for the rest of the session.
#[test]
fn pet_leader_in_a_lapsed_charm_does_not_make_it_summoned() {
    let mut t = EncounterTracker::new("Tharn");
    let giant = Actor::Named("A fire giant warrior".into());
    for e in &entries(&[
        (99, "A fire giant warrior hits YOU for 10 points of damage."),
        (100, "You slash a rat for 1 point of damage."),
        (
            101,
            "A fire giant warrior told you, 'Attacking a rat Master.'",
        ),
    ]) {
        t.push(e);
    }
    t.set_charmed(103, &giant, false);
    for e in &entries(&[
        (104, "A fire giant warrior says, 'My leader is Tharn.'"),
        (
            106,
            "A fire giant warrior told you, 'Attacking a rat Master.'",
        ),
        (110, "You slash a rat for 1 point of damage."),
    ]) {
        t.push(e);
    }
    let enc = t.flush().expect("fight");
    let st = &enc.actors["a fire giant warrior"];
    assert!(!st.summoned, "it has hit you; it was charmed");
    assert_eq!(st.charmed_seconds, 2 + 4, "both holds are timed");
}

/// A creature branded summoned before it ever hit you loses the brand
/// when a charm spell is seen to land on it.
#[test]
fn a_charm_landing_lifts_a_summoned_brand() {
    let mut t = EncounterTracker::new("Tharn");
    let bat = Actor::Named("A cave bat".into());
    for e in &entries(&[
        (100, "You slash a rat for 1 point of damage."),
        (101, "A cave bat says, 'My leader is Tharn.'"),
    ]) {
        t.push(e);
    }
    assert!(t.current().unwrap().actors["a cave bat"].summoned);
    t.set_charmed(102, &bat, true);
    for e in &entries(&[(108, "You slash a rat for 1 point of damage.")]) {
        t.push(e);
    }
    let enc = t.flush().expect("fight");
    let st = &enc.actors["a cave bat"];
    assert!(!st.summoned, "the charm landed; it is no summon");
    assert_eq!(st.charmed_seconds, 6);
}

/// A generated-name pet that never fought you is summoned, and the command
/// is the only thing that can say so.
#[test]
fn pet_leader_still_identifies_a_summoned_pet() {
    let mut t = EncounterTracker::new("Brennagh");
    for e in &entries(&[
        (100, "You slash a rat for 1 point of damage."),
        (101, "Lebekab says, 'My leader is Brennagh.'"),
    ]) {
        t.push(e);
    }
    let st = &t.current().unwrap().actors["lebekab"];
    assert!(st.summoned, "nothing suggests a charm, so it is a summon");
    assert_eq!(st.owner.as_deref(), Some("Brennagh"));
}

/// Casts are counted per spell, and a cast is not a hit: one cast of a
/// dot lands many ticks, and a resisted one lands none.
#[test]
fn casts_are_counted_separately_from_what_they_landed() {
    let encs = run(&[
        (100, "You begin casting Envenomed Bolt VI."),
        (
            101,
            "You hit a rat for 300 points of magic damage by Envenomed Bolt VI.",
        ),
        (104, "You begin casting Envenomed Bolt VI."),
        (
            105,
            "You hit a rat for 280 points of magic damage by Envenomed Bolt VI.",
        ),
        (
            106,
            "A rat has taken 40 damage from your Envenomed Bolt VI.",
        ),
        (
            108,
            "A rat has taken 40 damage from your Envenomed Bolt VI.",
        ),
    ]);
    let you = encs[0].actors.get("you").expect("you");
    let a = you.by_ability.get("Envenomed Bolt VI").expect("the spell");
    assert_eq!(a.casts, 2, "two casts");
    assert_eq!(a.hits, 4, "which landed twice and ticked twice");
}

/// A charmed mob is under a pile of your debuffs. The first of them to
/// lapse must not be read as the charm ending.
#[test]
fn an_unrelated_debuff_fading_does_not_end_a_charm() {
    let encs = run(&[
        (99, "An imp protector hits YOU for 10 points of damage."),
        (100, "You slash a rat for 1 point of damage."),
        (101, "An imp protector told you, 'Attacking a rat Master.'"),
        (
            102,
            "An imp protector slashes a rat for 30 points of damage.",
        ),
        (
            103,
            "Your Chords of Dissonance spell has worn off of an imp protector.",
        ),
        (
            104,
            "An imp protector slashes a rat for 70 points of damage.",
        ),
    ]);
    let imp = encs[0].actors.get("an imp protector").unwrap();
    assert_eq!(
        imp.damage_while_charmed, 100,
        "a debuff lapsing is not a charm break"
    );
}

/// A charm established on one pull can still hold when the next begins.
#[test]
fn charm_survives_across_encounters() {
    let encs = run(&[
        (100, "You slash a rat for 1 point of damage."),
        (101, "An imp protector told you, 'Attacking a rat Master.'"),
        // Long gap splits the encounter; the charm is still up.
        (500, "You slash a bat for 1 point of damage."),
        (
            501,
            "An imp protector slashes a bat for 200 points of damage.",
        ),
    ]);
    assert_eq!(encs.len(), 2);
    assert_eq!(
        encs[1].your_damage_with_pets(),
        201,
        "charm should persist into the next pull"
    );
}

/// Mob names appear both sentence-cased and lowercase; they must not split
/// into two actors or damage totals will be halved.
#[test]
fn actor_case_folding_keeps_one_entry() {
    let encs = run(&[
        (100, "You slash a lesser mummy for 10 points of damage."),
        (101, "A lesser mummy hits YOU for 5 points of damage."),
        (102, "You have slain a lesser mummy!"),
    ]);
    let mummy_entries: Vec<_> = encs[0]
        .actors
        .keys()
        .filter(|k| k.contains("mummy"))
        .collect();
    assert_eq!(
        mummy_entries.len(),
        1,
        "case variants must fold: {mummy_entries:?}"
    );
}

/// A summoned pet answers "Attacking … Master." exactly as a charmed mob
/// does. Before pets were told apart, that line marked a warder as charmed
/// — reporting a charm the character never cast.
#[test]
fn a_summoned_pet_is_not_charmed() {
    let encs = run(&[
        (100, "Tharn`s warder told you, 'Attacking a giant Master.'"),
        (
            101,
            "Tharn`s warder slashes a giant for 60 points of damage.",
        ),
        (102, "You slash a giant for 40 points of damage."),
        (110, "You have slain a giant!"),
    ]);
    let e = &encs[0];
    let pet = e.actors.get("tharn`s warder").expect("the warder");
    assert!(pet.summoned, "a warder is summoned");
    assert!(!pet.charmed_by_you, "and must not read as charmed");
    assert!(pet.owned_by_you);
    assert_eq!(pet.owner.as_deref(), Some("Tharn"));
    // All of a summoned pet's output is its owner's: it never was an enemy.
    assert_eq!(pet.credited_damage(), 60);
    assert_eq!(e.your_damage_with_pets(), 100);
    // ...and it is not counted as a charm anywhere.
    assert!(e.charmed_pets().is_empty());
    assert_eq!(e.charm_uptime(), 0.0);
}

/// A charm confirmed by the caller — which is how the daemon reports one,
/// having resolved the spell against the database — still reads as a
/// charm, and still counts only what was dealt while held.
#[test]
fn a_confirmed_charm_is_still_charmed() {
    let mut t = EncounterTracker::new("Tharn");
    let imp = Actor::parse("An imp protector");
    for e in entries(&[
        (100, "You slash a giant for 10 points of damage."),
        (
            101,
            "An imp protector slashes a giant for 5 points of damage.",
        ),
    ]) {
        t.push(&e);
    }
    // The resolver decides a charm of yours landed.
    t.set_charmed(102, &imp, true);
    for e in entries(&[
        (
            103,
            "An imp protector slashes a giant for 70 points of damage.",
        ),
        (110, "You have slain a giant!"),
    ]) {
        t.push(&e);
    }
    let e = t.flush().expect("a fight");
    let stats = e.actors.get("an imp protector").expect("the imp");
    assert!(stats.charm_seen, "a resolved charm is a charm");
    assert!(!stats.summoned);
    // Only the 70 dealt after the charm landed; the earlier 5 was an
    // enemy's damage and stays that way.
    assert_eq!(stats.credited_damage(), 70);
    assert_eq!(e.charmed_pets().len(), 1);
    assert_eq!(e.your_damage_with_pets(), 80);
}

/// `/pet leader` is the only line that attributes a pet whose name says
/// nothing — and it works for other people's pets too.
#[test]
fn pet_leader_attributes_someone_elses_pet() {
    let encs = run(&[
        (100, "Gabeker says, 'My leader is Brennagh.'"),
        (101, "Gabeker slashes a giant for 80 points of damage."),
        (102, "You slash a giant for 20 points of damage."),
        (110, "You have slain a giant!"),
    ]);
    let e = &encs[0];
    let pet = e.actors.get("gabeker").expect("the pet");
    assert_eq!(pet.owner.as_deref(), Some("Brennagh"));
    assert!(pet.summoned);
    assert!(!pet.owned_by_you, "it is not the logging character's");
    // Somebody else's pet must not inflate your damage.
    assert_eq!(e.your_damage_with_pets(), 20);
    assert_eq!(e.pets_of("Brennagh").len(), 1);
}

/// The attribution has to outlive the pull it was learned in: `/pet
/// leader` gets typed once an evening, if at all.
#[test]
fn pet_ownership_carries_into_later_fights() {
    let encs = run(&[
        (100, "Gabeker says, 'My leader is Tharn.'"),
        (101, "Gabeker slashes a giant for 10 points of damage."),
        (110, "You have slain a giant!"),
        // Well past the idle timeout: a separate fight.
        (400, "Gabeker slashes a rat for 90 points of damage."),
        (405, "You have slain a rat!"),
    ]);
    assert_eq!(encs.len(), 2);
    let later = encs[1].actors.get("gabeker").expect("the pet, later");
    assert_eq!(later.owner.as_deref(), Some("Tharn"));
    assert!(later.owned_by_you);
    assert_eq!(encs[1].your_damage_with_pets(), 90);
}

/// The reported case: a mob charmed weeks ago was still being credited as
/// your pet while it fought you.
///
/// Carrying pet attribution forward is right for a summoned pet, which is
/// yours until it dies. A charmed mob gets the same record and the charm
/// ends long before the log does — a flighty fiend charmed on 31 July was
/// still filed as the player's pet on 19 August, appearing as their pet in
/// a fight where it was hitting them, while the actual summoned pet went
/// unlisted.
#[test]
fn a_former_charm_that_turns_on_you_stops_being_your_pet() {
    let encs = run(&[
        // It announces itself while charmed, and fights for you.
        (100, "A flighty fiend told you, 'Attacking a giant Master.'"),
        (
            101,
            "A flighty fiend slashes a giant for 40 points of damage.",
        ),
        (110, "You have slain a giant!"),
        // A separate fight, weeks later in log time. The charm is long
        // gone and it is an enemy again.
        (9000, "You slash a flighty fiend for 30 points of damage."),
        (9001, "A flighty fiend hits YOU for 25 points of damage."),
        (
            9002,
            "A flighty fiend slashes Master Yael for 10 points of damage.",
        ),
        (9010, "You have slain a flighty fiend!"),
    ]);
    assert_eq!(encs.len(), 2);

    let then = encs[0].actors.get("a flighty fiend").expect("the pet");
    assert!(then.is_yours(), "it really was yours at the time");
    assert_eq!(encs[0].your_damage_with_pets(), 40);

    let now = encs[1].actors.get("a flighty fiend").expect("the enemy");
    assert!(!now.owned_by_you, "it turned on you; it is not your pet");
    assert_eq!(now.owner, None);
    assert!(
        !encs[1]
            .your_pets()
            .iter()
            .any(|p| p.name.to_lowercase() == "a flighty fiend"),
        "and it is not listed among your pets"
    );
    // Its swing at the boss is not your damage either.
    assert_eq!(encs[1].your_damage_with_pets(), 30, "only your own 30");
}

/// `/pet leader` answers for a charmed mob too, so the summoned verdict
/// it produces can be wrong — and being wrong used to be permanent.
///
/// The reported case: a fire giant warrior charmed on 12 August was asked
/// `/pet leader` just after its charm lapsed, so it was branded summoned
/// for good. A week later it was still listed as the player's pet, in a
/// Nagafen's Lair fight where it was hitting them.
#[test]
fn a_mistaken_summoned_brand_does_not_survive_being_attacked() {
    let encs = run(&[
        // Charmed, announced, then the charm lapses and `/pet leader` is
        // typed — which files it as summoned.
        (
            100,
            "A fire giant warrior told you, 'Attacking a giant Master.'",
        ),
        (
            101,
            "A fire giant warrior slashes a giant for 40 points of damage.",
        ),
        (
            150,
            "A fire giant warrior hits YOU for 10 points of damage.",
        ),
        (151, "A fire giant warrior says, 'My leader is Tharn.'"),
        (160, "You have slain a giant!"),
        // A later fight: it is an enemy, not a pet.
        (
            9000,
            "You slash a fire giant warrior for 30 points of damage.",
        ),
        (
            9001,
            "A fire giant warrior hits YOU for 25 points of damage.",
        ),
        (
            9002,
            "A fire giant warrior slashes Warlord Skarlon for 15 points of damage.",
        ),
        (9010, "You have slain a fire giant warrior!"),
    ]);
    // The idle gaps split this into three: the charmed pull, the one
    // where `/pet leader` was typed, and the fight a week later.
    let last = encs.last().expect("the later fight");
    let now = last.actors.get("a fire giant warrior").expect("the enemy");
    assert!(!now.owned_by_you, "it is fighting you, not for you");
    assert!(!now.summoned, "the brand was inferred, and it was wrong");
    assert_eq!(now.owner, None);
    assert!(
        !last
            .your_pets()
            .iter()
            .any(|p| p.name.to_lowercase().contains("fire giant")),
        "and it is not listed among your pets"
    );
    assert_eq!(last.your_damage_with_pets(), 30, "only your own 30");
}

/// Another player's pet hitting you says nothing about whose it is.
#[test]
fn being_hit_by_someone_elses_pet_does_not_disown_it() {
    let encs = run(&[
        (100, "Gabeker says, 'My leader is Kallous.'"),
        (101, "Gabeker slashes a giant for 10 points of damage."),
        (102, "Gabeker hits YOU for 5 points of damage."),
        (110, "You have slain a giant!"),
    ]);
    let g = encs[0].actors.get("gabeker").expect("their pet");
    assert_eq!(g.owner.as_deref(), Some("Kallous"), "still theirs");
    assert!(!g.owned_by_you);
}

/// A pet with a generated name that was never asked `/pet leader` is
/// simply "yours" — calling it charmed would invent a spell nobody cast,
/// and calling it summoned would be a guess in the other direction.
#[test]
fn a_pet_of_unknown_kind_claims_neither() {
    let encs = run(&[
        (100, "Xibektik told you, 'Attacking a giant Master.'"),
        (101, "Xibektik slashes a giant for 50 points of damage."),
        (110, "You have slain a giant!"),
    ]);
    let pet = encs[0].actors.get("xibektik").expect("the pet");
    assert!(pet.is_yours(), "it fights for you");
    assert!(!pet.summoned, "nothing said it was summoned");
    assert!(!pet.charm_seen, "and no charm was ever seen to land");
    // The damage still counts as yours; only the label is withheld.
    assert_eq!(encs[0].your_damage_with_pets(), 50);
}

/// A mob whose name merely looks possessive is not somebody's pet.
#[test]
fn a_possessive_mob_name_is_not_a_pet() {
    assert_eq!(crate::event::pet_owner_in_name("Innoruuk`s Chosen"), None);
    assert_eq!(
        crate::event::pet_owner_in_name("Brennagh`s warder"),
        Some("Brennagh")
    );
    assert_eq!(crate::event::pet_owner_in_name("a lesser mummy"), None);
}
