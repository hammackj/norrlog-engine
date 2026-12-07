use super::*;
use crate::parser::Parser;

/// Build entries from raw log bodies at given offsets from a base time.
fn entries(lines: &[(i64, &str)]) -> Vec<LogEntry> {
    let p = Parser::new("Tharn");
    lines
        .iter()
        .map(|(ts, body)| LogEntry {
            timestamp: *ts,
            event: p.parse_body(body),
            raw: body.to_string(),
        })
        .collect()
}

fn run(lines: &[(i64, &str)]) -> Vec<Encounter> {
    let mut t = EncounterTracker::new("Tharn");
    let mut out = Vec::new();
    for e in entries(lines) {
        if let Some(enc) = t.push(&e) {
            out.push(enc);
        }
    }
    if let Some(enc) = t.flush() {
        out.push(enc);
    }
    out
}

#[test]
fn single_fight_aggregates_damage_and_dps() {
    let encs = run(&[
        (100, "You slash a lesser mummy for 100 points of damage."),
        (105, "You slash a lesser mummy for 100 points of damage."),
        (110, "You have slain a lesser mummy!"),
    ]);
    assert_eq!(encs.len(), 1);
    let e = &encs[0];
    assert_eq!(e.total_damage(), 200);
    assert_eq!(e.duration(), 10);
    assert_eq!(e.dps("you"), 20.0);
    assert_eq!(e.title(), "a lesser mummy");
}

#[test]
fn idle_gap_splits_encounters() {
    let encs = run(&[
        (100, "You slash a lesser mummy for 50 points of damage."),
        (105, "You have slain a lesser mummy!"),
        // Well past the idle timeout.
        (400, "You slash a giant rat for 70 points of damage."),
        (405, "You have slain a giant rat!"),
    ]);
    assert_eq!(encs.len(), 2, "gap should split the fights");
    assert_eq!(encs[0].total_damage(), 50);
    assert_eq!(encs[1].total_damage(), 70);
}

/// A fight closed by the idle gap survives whatever line happened to
/// close it.
///
/// The idle check runs at the top of `push` and hands its verdict to
/// whichever arm the closing line falls into. The `CastStart` arm returned
/// `None` outright for a cast that was not yours or your pet's, throwing
/// the closed fight away. A dungeon is full of creatures casting at each
/// other, so the first line after a lull is very often one of theirs: on
/// a real log this lost 152 fights of 3388, kills and loot included, and
/// six in every ten through a caster-heavy stretch of Unrest. A gap in the
/// encounter ids was the only trace it left.
#[test]
fn a_stranger_casting_does_not_swallow_the_fight_it_closes() {
    let encs = run(&[
        (100, "You slash a lesser mummy for 50 points of damage."),
        (105, "You have slain a lesser mummy!"),
        // Well past the idle timeout, and cast by nothing of yours.
        (400, "A greater dark bone begins casting Healing."),
        (405, "You slash a giant rat for 70 points of damage."),
        (410, "You have slain a giant rat!"),
    ]);
    assert_eq!(encs.len(), 2, "the first fight must not be lost: {encs:?}");
    assert_eq!(encs[0].total_damage(), 50);
    assert_eq!(encs[1].total_damage(), 70);
}

/// The killing blow ends the fight, without waiting out the idle timeout.
///
/// "You have slain a skeletal monk!" is the log stating the fight is over.
/// It was ignored: the encounter stayed open for a further twelve seconds
/// of silence, and then only closed when some later line arrived to
/// prompt it. Live, that meant the fight you had just won was missing from
/// the history until something else happened.
#[test]
fn the_last_kill_ends_the_fight() {
    let mut t = EncounterTracker::new("Tharn");
    for e in entries(&[
        (100, "You slash a lesser mummy for 50 points of damage."),
        (105, "You have slain a lesser mummy!"),
    ]) {
        assert!(
            t.push(&e).is_none(),
            "nothing closes while it is being fought"
        );
    }
    // Inside the settle window the corpse is still being looted.
    assert!(
        t.close_if_idle(108).is_none(),
        "too soon: loot is still arriving"
    );
    let done = t
        .close_if_idle(111)
        .expect("the fight is over and should close");
    assert_eq!(done.total_damage(), 50);
}

/// Coin and loot off the corpse still land on the fight that produced it.
///
/// The whole point of waiting at all after the killing blow. Closing on
/// the death line itself dropped both.
#[test]
fn the_corpse_still_pays_out_after_the_killing_blow() {
    let encs = run(&[
        (100, "You slash Lord Nagafen for 10 points of damage."),
        (101, "You have slain Lord Nagafen!"),
        (
            103,
            "You receive 12 platinum, 3 silver and 4 copper from the corpse.",
        ),
        (
            104,
            "--You have looted a Cloak of Flames +3 from Lord Nagafen's corpse.--",
        ),
    ]);
    assert_eq!(encs.len(), 1);
    assert_eq!(encs[0].coin_copper, 12_034);
    assert_eq!(encs[0].loot.len(), 1);
}

/// Chain-pulling makes a chain of fights, not one enormous one.
///
/// The settle window after a kill is for the corpse, not for the next
/// pull. A creature arriving inside it used to join the fight that had
/// already been won, and since the next one always arrived inside it, a
/// Castle of Mistmoore chain came out as a single 400-second encounter
/// with nine unrelated creatures in it — invisible in the list until the
/// player finally stopped pulling.
#[test]
fn the_next_pull_is_a_new_fight_not_a_longer_one() {
    let encs = run(&[
        (100, "You slash a will pillager for 100 points of damage."),
        (102, "You have slain a will pillager!"),
        // Two seconds later, well inside the settle window.
        (104, "A jeering gargoyle hits YOU for 20 points of damage."),
        (105, "You slash a jeering gargoyle for 90 points of damage."),
        (107, "You have slain a jeering gargoyle!"),
    ]);
    assert_eq!(encs.len(), 2, "two pulls, two fights: {encs:?}");
    assert_eq!(encs[0].title(), "a will pillager");
    assert_eq!(encs[0].total_damage(), 100, "the gargoyle is not in it");
    assert_eq!(encs[1].title(), "a jeering gargoyle");
}

/// The corpse still pays out inside that window, which is what it is for.
#[test]
fn loot_in_the_settle_window_is_not_mistaken_for_a_new_fight() {
    let encs = run(&[
        (100, "You slash a will pillager for 100 points of damage."),
        (102, "You have slain a will pillager!"),
        (103, "You receive 2 gold and 5 copper from the corpse."),
        (
            104,
            "--You have looted a Rusty Dagger from a will pillager\'s corpse.--",
        ),
    ]);
    assert_eq!(encs.len(), 1, "loot and coin are not the next pull");
    assert_eq!(encs[0].coin_copper, 205, "2 gold and 5 copper");
    assert_eq!(encs[0].loot.len(), 1);
}

/// A duration effect is a span, and re-applying it extends the one span.
///
/// The game refreshes an effect rather than stacking a second copy, so two
/// overlapping bars would say something that never happened.
#[test]
fn a_duration_effect_is_one_span_however_often_it_is_refreshed() {
    let mut t = EncounterTracker::new("Tharn");
    for e in entries(&[(100, "You slash a will pillager for 10 points of damage.")]) {
        t.push(&e);
    }
    t.note_effect(100, 124, "Mesmerization", "a will pillager", "detrimental");
    t.note_effect(110, 134, "Mesmerization", "a will pillager", "detrimental");
    let enc = t.flush().expect("a fight");
    assert_eq!(
        enc.effects.len(),
        1,
        "refreshed, not stacked: {:?}",
        enc.effects
    );
    assert_eq!(enc.effects[0].at, 100, "still starts where it first landed");
    assert_eq!(enc.effects[0].until, 134, "and runs to the refreshed end");
}

/// The same effect on two creatures is two spans.
#[test]
fn one_spell_on_two_creatures_is_two_spans() {
    let mut t = EncounterTracker::new("Tharn");
    for e in entries(&[(100, "You slash a will pillager for 10 points of damage.")]) {
        t.push(&e);
    }
    t.note_effect(100, 124, "Mesmerization", "a will pillager", "detrimental");
    t.note_effect(
        100,
        124,
        "Mesmerization",
        "a jeering gargoyle",
        "detrimental",
    );
    assert_eq!(t.flush().expect("a fight").effects.len(), 2);
}

/// Nothing keeps running on a corpse.
///
/// Without this the bar is drawn to the spell file's expected end, well
/// past a kill that stopped it — an effect claimed to be up on something
/// that had been dead for twenty seconds.
#[test]
fn a_kill_ends_the_effects_on_what_it_killed() {
    let mut t = EncounterTracker::new("Tharn");
    for e in entries(&[
        (100, "You slash a will pillager for 10 points of damage."),
        (101, "A jeering gargoyle hits YOU for 5 points of damage."),
    ]) {
        t.push(&e);
    }
    t.note_effect(100, 400, "Mesmerization", "a will pillager", "detrimental");
    t.note_effect(
        100,
        400,
        "Mesmerization",
        "a jeering gargoyle",
        "detrimental",
    );
    for e in entries(&[(105, "You have slain a will pillager!")]) {
        t.push(&e);
    }
    let enc = t.flush().expect("a fight");
    let pillager = enc
        .effects
        .iter()
        .find(|e| e.target.contains("pillager"))
        .unwrap();
    let gargoyle = enc
        .effects
        .iter()
        .find(|e| e.target.contains("gargoyle"))
        .unwrap();
    assert_eq!(pillager.ended, Some(105), "the corpse stopped it");
    assert!(!pillager.is_predicted());
    assert_eq!(gargoyle.ended, None, "the one still standing is unaffected");
    assert!(
        gargoyle.is_predicted(),
        "and its end is still only expected"
    );
}

/// A bar never runs past the end of the fight it is drawn on.
#[test]
fn a_span_is_clipped_to_the_fight() {
    let fx = TimelineEffect {
        at: 100,
        until: 400,
        ended: None,
        spell: "Mesmerization".into(),
        target: "a will pillager".into(),
        category: "detrimental".into(),
    };
    assert_eq!(
        fx.ends_by(150),
        150,
        "clipped to the fight, not the spell file"
    );
    assert_eq!(fx.ends_by(999), 400, "otherwise the expected end");
}

/// A heal-over-time is cast once, however many times it ticks.
///
/// The healing table showed its landings in a column headed "Casts",
/// because casts were only ever counted into the damage breakdown and the
/// healing breakdown had none. One cast of a twelve-tick heal read as
/// twelve casts, and its average as an average per cast.
#[test]
fn a_heal_over_time_is_one_cast_and_many_ticks() {
    let encs = run(&[
        (100, "You slash a lesser mummy for 10 points of damage."),
        (101, "You begin casting Efflorescing Heal."),
        (
            102,
            "You healed Tharn over time for 150 hit points by Efflorescing Heal.",
        ),
        (
            108,
            "You healed Tharn over time for 150 hit points by Efflorescing Heal.",
        ),
        // Healing alone does not sustain a fight, by design, so the
        // fighting has to carry on for the third tick to fall inside it.
        (110, "You slash a lesser mummy for 10 points of damage."),
        (
            114,
            "You healed Tharn over time for 150 hit points by Efflorescing Heal.",
        ),
    ]);
    let you = encs[0].actors.get("you").expect("you");
    let hot = you
        .healing_by_spell
        .get("Efflorescing Heal")
        .expect("the heal is recorded");
    assert_eq!(hot.casts, 1, "cast once");
    assert_eq!(hot.hits, 3, "ticked three times");
    assert_eq!(hot.total, 450);
    assert_eq!(hot.kind, "hot", "and it knows it is a heal over time");
}

/// A direct heal reports one cast per landing, as it always did.
#[test]
fn a_direct_heal_is_one_cast_per_landing() {
    let encs = run(&[
        (100, "You slash a lesser mummy for 10 points of damage."),
        (101, "You begin casting Superior Healing."),
        (
            102,
            "You healed Tharn for 600 hit points by Superior Healing.",
        ),
    ]);
    let you = encs[0].actors.get("you").unwrap();
    let heal = you.healing_by_spell.get("Superior Healing").unwrap();
    assert_eq!(heal.casts, 1);
    assert_eq!(heal.hits, 1);
    assert_eq!(heal.kind, "heal");
}

/// Your healing reaches the timeline, so a heal-over-time can be drawn as
/// the stretch it ran rather than left off the chart entirely.
#[test]
fn your_healing_is_on_the_timeline() {
    let encs = run(&[
        (100, "You slash a lesser mummy for 10 points of damage."),
        (
            102,
            "You healed Tharn over time for 150 hit points by Efflorescing Heal.",
        ),
        (
            108,
            "You healed Tharn over time for 150 hit points by Efflorescing Heal.",
        ),
        // Somebody else's heal is not one of your actions.
        (
            109,
            "a priest of Nagafen healed Tharn for 630 hit points by Superior Healing.",
        ),
    ]);
    let hot: Vec<_> = encs[0]
        .timeline
        .iter()
        .filter(|t| t.kind == "hot")
        .collect();
    assert_eq!(hot.len(), 2, "both ticks: {:?}", encs[0].timeline);
    assert_eq!(hot[0].ability, "Efflorescing Heal");
    assert!(
        !encs[0]
            .timeline
            .iter()
            .any(|t| t.ability == "Superior Healing"),
        "the timeline is your own actions only"
    );
}

/// A fight that ends without a kill still waits out the full idle timeout.
///
/// Nothing died, so nothing said the fight was over — the mob fled, or you
/// did. Only silence proves it, and silence takes longer to be sure of
/// than a corpse does.
#[test]
fn a_fight_with_no_corpse_waits_out_the_idle_timeout() {
    let mut t = EncounterTracker::new("Tharn");
    for e in entries(&[(100, "You slash a lesser mummy for 50 points of damage.")]) {
        t.push(&e);
    }
    assert!(
        t.close_if_idle(108).is_none(),
        "no kill, so the short window must not apply"
    );
    assert!(
        t.close_if_idle(113).is_some(),
        "the idle timeout still closes it"
    );
}

/// A creature still on its feet holds the fight open, whoever else died.
///
/// A pull with adds is one fight. Closing on the first corpse would
/// shatter it into one encounter per mob and scatter the meter with it.
#[test]
fn an_add_still_standing_keeps_the_fight_open() {
    let mut t = EncounterTracker::new("Tharn");
    for e in entries(&[
        (100, "You slash a lesser mummy for 50 points of damage."),
        (101, "A giant rat hits YOU for 5 points of damage."),
        (102, "You have slain a lesser mummy!"),
    ]) {
        t.push(&e);
    }
    assert!(
        t.close_if_idle(108).is_none(),
        "the rat is still hitting you: the fight is not over"
    );
}

/// Your own death is not a win, and does not shorten anything.
#[test]
fn dying_does_not_end_the_fight_early() {
    let mut t = EncounterTracker::new("Tharn");
    for e in entries(&[
        (100, "You slash a lesser mummy for 50 points of damage."),
        (101, "A lesser mummy hits YOU for 500 points of damage."),
        (102, "You have been slain by a lesser mummy!"),
    ]) {
        t.push(&e);
    }
    assert!(
        t.close_if_idle(108).is_none(),
        "what killed you is still standing"
    );
}

#[test]
fn short_lull_does_not_split() {
    let encs = run(&[
        (100, "You slash a lesser mummy for 50 points of damage."),
        // Inside the 12s default timeout.
        (108, "You slash a lesser mummy for 50 points of damage."),
        (115, "You have slain a lesser mummy!"),
    ]);
    assert_eq!(encs.len(), 1, "a brief lull should not split a fight");
    assert_eq!(encs[0].total_damage(), 100);
}

#[test]
fn zone_change_closes_encounter() {
    let encs = run(&[
        (100, "You slash a lesser mummy for 50 points of damage."),
        (102, "You have entered West Commonlands."),
        (103, "You slash a giant rat for 10 points of damage."),
    ]);
    assert_eq!(encs.len(), 2);
    assert_eq!(encs[1].zone.as_deref(), Some("West Commonlands"));
}

/// A monk's stance is announced with the zone sentence, mid-fight, every
/// use. Read as a zone it ended the fight, and the creature carried on as
/// a second encounter titled from whichever line named it next ("A
/// galasaur flarefin", capitalised).
#[test]
fn a_stance_is_not_a_zone_change() {
    let encs = run(&[
        (100, "You have entered West Commonlands."),
        (
            101,
            "You strike a galasaur flarefin for 50 points of damage.",
        ),
        (
            102,
            "You have entered the Drunken Monkey stance adequately.",
        ),
        (
            103,
            "A galasaur flarefin bites YOU for 20 points of damage.",
        ),
        (104, "You kick a galasaur flarefin for 50 points of damage."),
        (105, "You have entered a safe area."),
        (106, "You have slain a galasaur flarefin!"),
    ]);
    assert_eq!(
        encs.len(),
        1,
        "{:?}",
        encs.iter().map(|e| e.title()).collect::<Vec<_>>()
    );
    assert_eq!(encs[0].title(), "a galasaur flarefin");
    assert_eq!(encs[0].zone.as_deref(), Some("West Commonlands"));
    assert_eq!(encs[0].actors.get("you").unwrap().damage_done, 100);
}

/// A fight that opens on a line starting with the creature still takes
/// the mid-sentence spelling once one turns up.
#[test]
fn a_capital_at_the_start_of_a_line_does_not_title_the_fight() {
    let encs = run(&[
        (
            100,
            "A galasaur flarefin bites YOU for 20 points of damage.",
        ),
        (
            101,
            "You strike a galasaur flarefin for 50 points of damage.",
        ),
        (102, "A galasaur flarefin has been slain by Brennagh!"),
    ]);
    assert_eq!(encs.len(), 1);
    assert_eq!(encs[0].title(), "a galasaur flarefin");
}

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

/// A creature's pet vanishes with it, unannounced. Once the owner is
/// dead the fight is won, and the next pull is a fight of its own.
#[test]
fn a_creatures_pet_does_not_hold_the_fight_open_after_its_owner_dies() {
    let encs = run(&[
        (100, "A greater mummy hits YOU for 20 points of damage."),
        (
            101,
            "A greater mummy pet bashes YOU for 2 points of damage.",
        ),
        (102, "You shoot a greater mummy for 500 points of damage."),
        (103, "You have slain a greater mummy!"),
        // Seven seconds on, the next pull.
        (110, "You shoot an elf skeleton for 200 points of damage."),
        (112, "You have slain an elf skeleton!"),
        (130, "You shoot a bat for 20 points of damage."),
    ]);
    assert!(
        !encs[0].actors.contains_key("an elf skeleton"),
        "the next pull folded into the last: {:?}",
        encs[0].actors.keys().collect::<Vec<_>>()
    );
    assert!(encs[1].actors.contains_key("an elf skeleton"));

    // While the owner lives, its pet is still part of the fight.
    let encs = run(&[
        (
            100,
            "A greater mummy pet bashes YOU for 2 points of damage.",
        ),
        (
            101,
            "You shoot a greater mummy pet for 50 points of damage.",
        ),
        (102, "A greater mummy hits YOU for 20 points of damage."),
        (103, "You have slain a greater mummy pet!"),
        (104, "You shoot a greater mummy for 500 points of damage."),
        (105, "You have slain a greater mummy!"),
    ]);
    assert_eq!(encs.len(), 1);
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

/// A charm held across the gap between two fights must not bill the gap to
/// the second one.
///
/// The clock used to be parked at the first fight's end and picked up
/// again by the second, so the lull counted as charmed time — 73 charmed
/// seconds inside a 42-second pull, capped on the way out to a flat 100%
/// and printed as "held 100% of the fight, breaking 1 time", which cannot
/// be true.
#[test]
fn a_charm_across_a_lull_does_not_bill_the_lull() {
    let mut t = EncounterTracker::new("Tharn");
    let imp = Actor::Named("An imp protector".into());
    let hit = |t: &mut EncounterTracker, ts: i64| {
        for e in &entries(&[(ts, "You slash a rat for 1 point of damage.")]) {
            t.push(e);
        }
    };
    // A short fight with the charm up throughout.
    hit(&mut t, 100);
    t.set_charmed(100, &imp, true);
    hit(&mut t, 110);
    let first = t.flush().expect("first fight");
    assert_eq!(first.duration(), 10);
    assert_eq!(
        first
            .actors
            .get("an imp protector")
            .unwrap()
            .charmed_seconds,
        10
    );

    // Five minutes of nothing, then another short fight with the same
    // charm still held and the pet swinging in it — a charmed pet that
    // does nothing gets no row, so it has to act for there to be anything
    // to bill.
    hit(&mut t, 410);
    for e in &entries(&[(
        415,
        "An imp protector slashes a rat for 5 points of damage.",
    )]) {
        t.push(e);
    }
    hit(&mut t, 420);
    let second = t.flush().expect("second fight");
    assert_eq!(second.duration(), 10);
    let held = second
        .actors
        .get("an imp protector")
        .unwrap()
        .charmed_seconds;
    assert_eq!(held, 10, "the five-minute lull is not charmed time");
    assert!(
        second.charm_uptime() <= 1.0,
        "and the uptime needs no cap to stay sane"
    );
}

/// Time stunned is time not attacking, and the client states the start and
/// the end as a pair, so the span is measurable rather than guessed.
#[test]
fn a_stun_is_counted_as_the_time_it_cost() {
    let encs = run(&[
        (100, "You slash a giant for 10 points of damage."),
        (102, "You are stunned!"),
        (108, "You are no longer stunned."),
        (109, "You avoid the stunning blow."),
        (110, "You slash a giant for 10 points of damage."),
        (112, "You have slain a giant!"),
    ]);
    let you = encs[0].actors.get("you").unwrap();
    assert_eq!(you.stunned_seconds, 6, "102 to 108");
    assert_eq!(you.stuns, 1);
    assert_eq!(you.stuns_avoided, 1);

    // Overcoming it early ends the span just the same.
    let encs = run(&[
        (100, "You slash a giant for 10 points of damage."),
        (101, "You are stunned!"),
        (103, "You overcome the stun!"),
        (110, "You have slain a giant!"),
    ]);
    assert_eq!(encs[0].actors.get("you").unwrap().stunned_seconds, 2);

    // A stun still on you when the fight ends counts up to that moment.
    let encs = run(&[
        (100, "You slash a giant for 10 points of damage."),
        (104, "You are stunned!"),
        (110, "A giant hits YOU for 10 points of damage."),
    ]);
    assert_eq!(
        encs[0].actors.get("you").unwrap().stunned_seconds,
        6,
        "104 to the fight's end at 110"
    );
}

/// A mob that died early in a long pull keeps its row, so a live meter
/// needs to know how long ago each actor last did anything.
#[test]
fn an_actor_records_when_it_last_did_something() {
    let encs = run(&[
        (100, "You slash a rat for 10 points of damage."),
        (101, "A rat hits YOU for 5 points of damage."),
        // The giant wades in before the rat is down, so the pull is still
        // one fight when the first corpse drops — otherwise the kill ends
        // it and the point, one fight with a row gone quiet, is lost.
        (102, "A giant hits YOU for 20 points of damage."),
        (103, "You have slain a rat!"),
        (110, "You slash a giant for 40 points of damage."),
        (118, "A giant hits YOU for 20 points of damage."),
        (120, "You have slain a giant!"),
    ]);
    let e = &encs[0];
    let rat = e.actors.get("a rat").unwrap();
    let giant = e.actors.get("a giant").unwrap();
    let you = e.actors.get("you").unwrap();

    assert_eq!(encs.len(), 1, "one fight, or the test proves nothing");
    assert_eq!(rat.last_action, 101, "its last blow, not the fight's end");
    assert_eq!(giant.last_action, 118);
    assert_eq!(you.last_action, 118, "both dealing and taking count");

    // Which is what a view fades against: the rat has been quiet for
    // nineteen of the fight's twenty seconds, the giant for two.
    assert_eq!(e.end - rat.last_action, 19);
    assert_eq!(e.end - giant.last_action, 2);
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

#[test]
fn healing_does_not_open_an_encounter() {
    let encs = run(&[
        (100, "You healed Tharn for 500 hit points by Healing Water."),
        (200, "You healed Tharn for 500 hit points by Healing Water."),
    ]);
    assert!(
        encs.is_empty(),
        "out-of-combat healing must not create fights"
    );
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
fn loot_and_coin_attach_to_the_fight() {
    let encs = run(&[
        (100, "You slash Lord Nagafen for 10 points of damage."),
        (101, "You have slain Lord Nagafen!"),
        (
            102,
            "You receive 12 platinum, 3 silver and 4 copper from the corpse.",
        ),
        (
            103,
            "--You have looted a Cloak of Flames +3 from Lord Nagafen's corpse.--",
        ),
    ]);
    assert_eq!(encs.len(), 1);
    assert_eq!(encs[0].coin_copper, 12_034);
    assert_eq!(encs[0].loot.len(), 1);
    assert_eq!(encs[0].loot[0].item, "Cloak of Flames +3");
    assert_eq!(encs[0].loot[0].source.as_deref(), Some("Lord Nagafen"));
}

#[test]
fn encounter_with_no_damage_is_discarded() {
    let encs = run(&[(100, "You try to slash a lesser mummy, but miss!")]);
    assert!(encs.is_empty(), "a whiff alone is not an encounter");
}

#[test]
fn title_prefers_what_you_killed() {
    let encs = run(&[
        (100, "You slash Lord Nagafen for 10 points of damage."),
        (101, "A rat hits a bystander for 5 points of damage."),
        (102, "A bystander has been slain by a rat!"),
        (103, "You have slain Lord Nagafen!"),
    ]);
    assert_eq!(encs[0].title(), "Lord Nagafen");
}

/// The boss rarely dies first. Titling by kill order would name this fight
/// after the trash mob.
#[test]
fn title_names_the_toughest_kill_not_the_first() {
    // Both engaged before either drops, which is what a raid looks like:
    // the adds die during the boss fight, not before it starts.
    let encs = run(&[
        (
            100,
            "You slash a fire giant warrior for 500 points of damage.",
        ),
        (101, "You slash Lord Nagafen for 9000 points of damage."),
        (102, "You have slain a fire giant warrior!"),
        (103, "You have slain Lord Nagafen!"),
    ]);
    assert_eq!(encs.len(), 1, "one fight: the boss was up throughout");
    assert_eq!(encs[0].title(), "Lord Nagafen (+1 more)");
}

/// A scripted phase change: the boss locks as a task step completes and an
/// add takes over the next second. Two fights, not one that runs on for
/// the add's minute with the boss already out of it.
#[test]
fn a_task_step_mid_fight_ends_the_phase_it_completes() {
    let encs = run(&[
        (100, "You pierce Scorn for 9000 points of damage."),
        (110, "You pierce Scorn for 9000 points of damage."),
        (110, "Your task 'Queen of Thorns' has been updated."),
        (110, "Scorn hits YOU for 500 points of damage."),
        (
            111,
            "You pierce a bramble sentinel for 3000 points of damage.",
        ),
        (
            120,
            "You pierce a bramble sentinel for 3000 points of damage.",
        ),
        (121, "You have slain a bramble sentinel!"),
    ]);
    assert_eq!(encs.len(), 2, "the boss phase and the add's");
    assert_eq!(encs[0].title(), "Scorn");
    assert_eq!((encs[0].start, encs[0].end), (100, 110));
    assert_eq!(encs[1].title(), "a bramble sentinel");
    assert_eq!(encs[1].start, 111);
}

/// A task step for one kill in a pull of several: the rest are fought on,
/// so the pull stays one fight even when another creature joins after.
#[test]
fn a_task_step_does_not_split_a_fight_that_goes_on() {
    let encs = run(&[
        (100, "You slash a rat for 10 points of damage."),
        (101, "You slash a dusty bat for 10 points of damage."),
        (102, "You have slain a rat!"),
        (102, "Your task 'Vermin' has been updated."),
        (103, "You slash a dusty bat for 10 points of damage."),
        (104, "You slash a giant snake for 10 points of damage."),
        (110, "You slash a dusty bat for 10 points of damage."),
    ]);
    assert_eq!(encs.len(), 1);
}

/// A task step as a boss falls, then its DoTs ticking on with no caster
/// named: still the one fight, not an "Unknown encounter" after it.
#[test]
fn a_task_step_then_an_unnamed_tick_is_not_a_new_fight() {
    let encs = run(&[
        (100, "You pierce Lucksworn Doubt for 9000 points of damage."),
        (110, "You pierce Lucksworn Doubt for 9000 points of damage."),
        (110, "Your task 'Test of Fate' has been updated."),
        (112, "Orrin has taken 500 damage by Stifling Grip."),
        (114, "Orrin has taken 500 damage by Stifling Grip."),
    ]);
    assert_eq!(encs.len(), 1);
    assert_eq!(encs[0].title(), "Lucksworn Doubt");
}

/// Without a task step a fresh creature joining is an add, as before.
#[test]
fn a_new_creature_without_a_task_step_is_an_add() {
    let encs = run(&[
        (100, "You pierce Scorn for 9000 points of damage."),
        (110, "You pierce Scorn for 9000 points of damage."),
        (
            111,
            "You pierce a bramble sentinel for 3000 points of damage.",
        ),
        (120, "You have slain a bramble sentinel!"),
    ]);
    assert_eq!(encs.len(), 1);
}

/// A scripted boss that never dies in the log still names the fight when
/// it took more than anything that did die.
#[test]
fn title_names_a_boss_that_never_died() {
    let encs = run(&[
        (100, "You pierce Scorn for 9000 points of damage."),
        (
            101,
            "You pierce a bramble sentinel for 3000 points of damage.",
        ),
        (102, "You have slain a bramble sentinel!"),
        (103, "You pierce Scorn for 9000 points of damage."),
    ]);
    assert_eq!(encs.len(), 1);
    assert_eq!(encs[0].title(), "Scorn (+1 more)");
}

/// Something that survived with less damage than the kill does not take
/// the title from it.
#[test]
fn a_kill_still_leads_over_a_weaker_survivor() {
    let encs = run(&[
        (100, "You slash Lord Nagafen for 9000 points of damage."),
        (101, "You slash a fire giant for 500 points of damage."),
        (102, "You have slain Lord Nagafen!"),
    ]);
    assert_eq!(encs[0].title(), "Lord Nagafen");
}

#[test]
fn title_counts_distinct_opponents() {
    // A bat nobody kills holds the fight open across both rats, so this
    // stays the one encounter the dedup is about. Two creatures of one
    // name are indistinguishable in the log and fold to a single actor
    // with two deaths.
    let encs = run(&[
        (100, "You slash a rat for 10 points of damage."),
        (101, "A dusty bat hits YOU for 2 points of damage."),
        (102, "You have slain a rat!"),
        (103, "You slash a rat for 10 points of damage."),
        (104, "You have slain a rat!"),
    ]);
    assert_eq!(encs.len(), 1, "the bat is still up, so it is all one fight");
    assert_eq!(
        encs[0].title(),
        "a rat",
        "identical mobs should not inflate the count"
    );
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

/// A death is the last few seconds, not the last hit — so the record has
/// to carry the run-up, and only for your own deaths.
#[test]
fn your_death_records_the_blows_that_caused_it() {
    let encs = run(&[
        (100, "A fire giant hits YOU for 300 points of damage."),
        (102, "A fire giant crushes YOU for 450 points of damage."),
        (104, "You have been slain by a fire giant!"),
    ]);
    let d = &encs[0].deaths[0];
    assert_eq!(d.victim.to_lowercase(), "tharn", "the player, by name");
    assert_eq!(d.damage_in_window, 750);
    assert_eq!(d.final_blows.len(), 2);
    // Newest first: the last thing to land leads.
    assert_eq!(d.final_blows[0].amount, 450);
    assert_eq!(d.final_blows[1].amount, 300);
    assert_eq!(d.final_blows[0].source.to_lowercase(), "a fire giant");
}

/// The buffer only holds damage aimed at you, so a mob dying must not be
/// handed your incoming hits.
#[test]
fn a_mob_death_carries_no_post_mortem() {
    let encs = run(&[
        (100, "A fire giant hits YOU for 300 points of damage."),
        (102, "You slash a fire giant for 900 points of damage."),
        (104, "You have slain a fire giant!"),
    ]);
    let d = encs[0].deaths.iter().find(|d| d.victim != "Tharn").unwrap();
    assert!(d.final_blows.is_empty());
    assert_eq!(d.damage_in_window, 0);
}

/// Damage from earlier in a long fight is not what killed you.
#[test]
fn blows_older_than_the_death_window_are_not_blamed() {
    let encs = run(&[
        (100, "A fire giant hits YOU for 999 points of damage."),
        (108, "A fire giant hits YOU for 10 points of damage."),
        (118, "A fire giant hits YOU for 20 points of damage."),
        (120, "You have been slain by a fire giant!"),
    ]);
    let d = &encs[0].deaths[0];
    // The 999 at t=100 is outside the 15s window ending at t=120.
    assert_eq!(d.damage_in_window, 30, "{:?}", d.final_blows);
    assert_eq!(d.final_blows.len(), 2);
}

/// Charm breaks and is resung constantly, so the number worth reporting is
/// how much of the fight it actually held.
///
/// Timestamps stay inside the idle timeout; spacing them further apart
/// would close the fight and start another.
#[test]
fn charm_uptime_measures_held_time_not_whether_it_ever_landed() {
    let mut t = EncounterTracker::new("Tharn");
    let imp = Actor::Named("An imp protector".into());
    let hit = |t: &mut EncounterTracker, ts: i64| {
        for e in &entries(&[(ts, "You slash a rat for 1 point of damage.")]) {
            t.push(e);
        }
    };
    hit(&mut t, 100);
    t.set_charmed(100, &imp, true);
    t.set_charmed(106, &imp, false); // 6s held, one break
    hit(&mut t, 106);
    t.set_charmed(108, &imp, true);
    hit(&mut t, 112); // still charmed when the fight ends
    let enc = t.flush().expect("encounter");

    let st = enc.actors.get("an imp protector").expect("pet recorded");
    assert_eq!(st.charmed_seconds, 10, "6s + 4s still held at the end");
    assert_eq!(st.charm_breaks, 1);
    // 10 of a 12-second fight.
    assert!(
        (enc.charm_uptime() - 10.0 / 12.0).abs() < 0.01,
        "{}",
        enc.charm_uptime()
    );
}

/// What the overlay reads must empty out when the charm goes, even though
/// the encounter's own flag is sticky and deliberately does not.
#[test]
fn breaking_a_charm_empties_the_live_set() {
    let mut t = EncounterTracker::new("Tharn");
    let imp = Actor::Named("An imp protector".into());
    for e in &entries(&[(100, "You slash a rat for 1 point of damage.")]) {
        t.push(e);
    }
    t.set_charmed(100, &imp, true);
    assert_eq!(t.charmed_now(), vec!["An imp protector".to_string()]);

    t.set_charmed(106, &imp, false);
    assert!(t.charmed_now().is_empty(), "the break clears the panel");
    assert!(
        t.current().unwrap().actors["an imp protector"].charmed_by_you,
        "while the sticky flag survives, so the damage stays credited"
    );
}

/// Charming three creatures over a fight and losing each one must not leave
/// three names on screen. This is the shape of the bug the live set exists
/// to fix: the sticky flag accumulated every one of them.
#[test]
fn successive_charms_do_not_pile_up_on_the_overlay() {
    let mut t = EncounterTracker::new("Tharn");
    for e in &entries(&[(100, "You slash a rat for 1 point of damage.")]) {
        t.push(e);
    }
    for (i, name) in ["An imp protector", "A cave bat", "A dark elf"]
        .iter()
        .enumerate()
    {
        let who = Actor::Named((*name).into());
        let at = 100 + i as i64 * 2;
        t.set_charmed(at, &who, true);
        t.set_charmed(at + 1, &who, false);
    }
    assert!(
        t.charmed_now().is_empty(),
        "three charms held one at a time, none of them still held: {:?}",
        t.charmed_now()
    );
}

/// A charmed pet that dies stops being a pet — and its death is not a charm
/// break. Nothing else clears the live set, which is kept across
/// encounters, so a corpse left in it stays for the session.
#[test]
fn a_charmed_pet_dying_ends_the_charm_without_counting_a_break() {
    let mut t = EncounterTracker::new("Tharn");
    let imp = Actor::Named("An imp protector".into());
    for e in &entries(&[(100, "You slash a rat for 1 point of damage.")]) {
        t.push(e);
    }
    t.set_charmed(100, &imp, true);
    for e in &entries(&[(106, "An imp protector has been slain by a rat!")]) {
        t.push(e);
    }
    assert!(t.charmed_now().is_empty(), "the corpse leaves the panel");

    for e in &entries(&[(108, "You slash a rat for 1 point of damage.")]) {
        t.push(e);
    }
    let enc = t.flush().expect("encounter");
    let st = enc.actors.get("an imp protector").expect("pet recorded");
    assert_eq!(st.charmed_seconds, 6, "the clock still closes at the death");
    assert_eq!(st.charm_breaks, 0, "dying is not the charm failing");
}

/// Zoning ends every charm. This is the only thing that ever clears one
/// known solely from a "Master" line — no spell was named, so no spell can
/// wear off — and without it such a charm is held for the whole session.
#[test]
fn zoning_lets_go_of_every_charm() {
    let mut t = EncounterTracker::new("Tharn");
    for e in &entries(&[
        (99, "An imp protector hits YOU for 10 points of damage."),
        (100, "You slash a rat for 1 point of damage."),
        (101, "An imp protector told you, 'Attacking a rat Master.'"),
    ]) {
        t.push(e);
    }
    t.set_charmed(102, &Actor::Named("A cave bat".into()), true);
    assert_eq!(t.charmed_now().len(), 2, "{:?}", t.charmed_now());

    for e in &entries(&[(400, "You have entered Lavastorm Mountains.")]) {
        t.push(e);
    }
    assert!(
        t.charmed_now().is_empty(),
        "nothing follows you across the line: {:?}",
        t.charmed_now()
    );
}

/// A charm known only from a "Master" line must still be timed. No spell
/// was named, so nothing can wear off — before the clock started here,
/// uptime and the break count read zero for a whole session of charming.
#[test]
fn a_master_line_charm_is_timed_like_any_other() {
    let encs = run(&[
        (100, "An imp protector hits YOU for 20 points of damage."),
        (101, "An imp protector told you, 'Attacking a rat Master.'"),
        (
            104,
            "An imp protector slashes a rat for 30 points of damage.",
        ),
        (112, "You slash a rat for 1 point of damage."),
    ]);
    let st = encs[0].actors.get("an imp protector").expect("pet");
    assert_eq!(st.charmed_seconds, 11, "101 to the end of the fight");
    assert!(encs[0].charm_uptime() > 0.9, "{}", encs[0].charm_uptime());
}

/// The pet repeats its attack order constantly. Each one must not restart
/// the clock, or a charm held all fight reports a couple of seconds.
#[test]
fn repeated_attack_orders_do_not_restart_the_clock() {
    let encs = run(&[
        (100, "An imp protector hits YOU for 20 points of damage."),
        (101, "An imp protector told you, 'Attacking a rat Master.'"),
        (105, "An imp protector told you, 'Attacking a rat Master.'"),
        (109, "An imp protector told you, 'Attacking a rat Master.'"),
        (112, "You slash a rat for 1 point of damage."),
    ]);
    let st = encs[0].actors.get("an imp protector").expect("pet");
    assert_eq!(
        st.charmed_seconds, 11,
        "held from the first order, not the last"
    );
}

/// A charm that wears off in the quiet after the last blow, before the
/// fight has timed out, ends the span at the fight's end. Counting to the
/// wear-off billed the lull as charmed time: Heart harpie read 56 charmed
/// seconds in a 49-second fight, the break landing seven seconds after
/// the last hit.
#[test]
fn a_charm_breaking_after_the_last_blow_stops_at_the_fight_end() {
    let mut t = EncounterTracker::new("Tharn");
    let pet = Actor::Named("An imp protector".into());
    for e in &entries(&[(100, "You slash a rat for 1 point of damage.")]) {
        t.push(e);
    }
    t.set_charmed(101, &pet, true);
    for e in &entries(&[(110, "You slash a rat for 1 point of damage.")]) {
        t.push(e);
    }
    t.set_charmed(117, &pet, false);
    let enc = t.flush().expect("fight");
    let st = enc.actors.get("an imp protector").expect("pet");
    assert_eq!(st.charm_breaks, 1, "it still broke");
    assert_eq!(st.charmed_seconds, 9, "101 to the last blow at 110");
    assert!(st.charmed_seconds <= enc.end - enc.start);
}

/// A shaman's Cannibalize hits the caster and nothing else. It is not a
/// fight, and it made one titled after the player, on live EverQuest.
#[test]
fn hitting_yourself_alone_is_not_a_fight() {
    let encs = run(&[
        (
            100,
            "You hit yourself for 1924 points of unresistable damage by Cannibalization I.",
        ),
        (
            130,
            "You hit yourself for 1924 points of unresistable damage by Cannibalization I.",
        ),
    ]);
    assert!(
        encs.is_empty(),
        "{:?}",
        encs.iter().map(|e| e.title()).collect::<Vec<_>>()
    );
}

/// Other players' damage you can see but took no part in: their own
/// Cannibalize, a DoT ticking on them from nobody named. In a guild hall
/// that made a stream of "Unknown encounter" rows with nothing in them.
#[test]
fn a_fight_you_took_no_part_in_is_not_kept() {
    let encs = run(&[
        (
            100,
            "Immacomin hit Immacomin for 150 points of unresistable damage by Cannibalize IV.",
        ),
        (104, "Elinee has taken 328 damage by Rotting Flesh."),
    ]);
    assert!(
        encs.is_empty(),
        "{:?}",
        encs.iter().map(|e| e.title()).collect::<Vec<_>>()
    );
}

/// Cannibalizing mid-fight keeps the fight, and it is named for the
/// creature, not for you.
#[test]
fn hitting_yourself_mid_fight_does_not_make_you_the_opponent() {
    let encs = run(&[
        (100, "You slash a rat for 10 points of damage."),
        (
            101,
            "You hit yourself for 1924 points of unresistable damage by Cannibalization I.",
        ),
        (102, "You slash a rat for 10 points of damage."),
    ]);
    assert_eq!(encs.len(), 1);
    assert_eq!(encs[0].title(), "a rat");
    assert_eq!(encs[0].opponents(), vec!["a rat".to_string()]);
}

/// Your pet fighting while you stand back is still your fight, and is
/// named for what it fought.
#[test]
fn your_pets_fight_is_kept() {
    let encs = run(&[
        (100, "Tharn`s warder slashes a rat for 30 points of damage."),
        (102, "Tharn`s warder slashes a rat for 30 points of damage."),
    ]);
    assert_eq!(encs.len(), 1);
    assert_eq!(encs[0].title(), "a rat");
}

/// Hit and never swinging back is a fight about what hit you.
#[test]
fn a_fight_you_only_took_is_named_for_the_attacker() {
    let encs = run(&[(100, "A goblin hits YOU for 12 points of damage.")]);
    assert_eq!(encs.len(), 1);
    assert_eq!(encs[0].title(), "A goblin");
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

/// The cast that opens a pull happens before anything has been damaged, so
/// there is no fight for it to belong to yet. It must not be lost.
#[test]
fn the_cast_that_opens_a_fight_is_counted_in_it() {
    let encs = run(&[
        (100, "You begin casting Drifting Death V."),
        (103, "A rat has taken 90 damage from your Drifting Death V."),
        (106, "You slash a rat for 10 points of damage."),
    ]);
    let a = encs[0].actors["you"].by_ability.get("Drifting Death V");
    assert_eq!(a.map(|a| a.casts), Some(1), "the opener counts");
}

/// Buffing between pulls is not a fight, and must not open one.
#[test]
fn a_cast_outside_combat_opens_no_encounter() {
    let mut t = EncounterTracker::new("Tharn");
    for e in &entries(&[
        (100, "You begin singing Chorus of Replenishment."),
        (140, "You begin singing Chorus of Replenishment."),
    ]) {
        t.push(e);
    }
    assert!(t.current().is_none(), "no fight was started by singing");
    assert!(t.flush().is_none(), "and none is produced at the end");
}

/// Refreshing a charm that never broke must not restart its clock.
#[test]
fn re_landing_an_unbroken_charm_does_not_reset_uptime() {
    let mut t = EncounterTracker::new("Tharn");
    let imp = Actor::Named("An imp protector".into());
    let hit = |t: &mut EncounterTracker, ts: i64| {
        for e in &entries(&[(ts, "You slash a rat for 1 point of damage.")]) {
            t.push(e);
        }
    };
    hit(&mut t, 100);
    t.set_charmed(100, &imp, true);
    t.set_charmed(104, &imp, true); // refresh, no break
    hit(&mut t, 106);
    t.set_charmed(108, &imp, true); // refresh, no break
    hit(&mut t, 112);
    let enc = t.flush().expect("encounter");

    let st = enc.actors.get("an imp protector").expect("pet recorded");
    assert_eq!(st.charmed_seconds, 12, "held the whole fight");
    assert_eq!(st.charm_breaks, 0);
    assert!((enc.charm_uptime() - 1.0).abs() < 0.01);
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

/// The timeline is what the totals cannot say: when each thing happened,
/// and how it turned out.
#[test]
fn timeline_records_your_actions_in_order() {
    let encs = run(&[
        (100, "You slash a lesser mummy for 100 points of damage."),
        (101, "You try to slash a lesser mummy, but miss!"),
        (
            102,
            "You crush a lesser mummy for 250 points of damage. (Critical)",
        ),
        (103, "Your target resisted the Shock of Frost spell."),
        (110, "You have slain a lesser mummy!"),
    ]);
    let t = &encs[0].timeline;
    let kinds: Vec<Outcome> = t.iter().map(|e| e.outcome).collect();
    assert_eq!(
        kinds,
        vec![Outcome::Hit, Outcome::Miss, Outcome::Crit, Outcome::Resist]
    );
    assert_eq!(t[0].at, 100);
    assert_eq!(t[0].amount, 100);
    assert_eq!(t[2].amount, 250);
    // Nothing landed, so nothing to report.
    assert_eq!(t[1].amount, 0);
    assert_eq!(t[3].ability, "Shock of Frost");
    assert!(encs[0].timeline_retained);
    assert_eq!(encs[0].timeline_dropped, 0);
}

/// A mob hitting you is not one of your skills, and would swamp the lanes.
#[test]
fn timeline_holds_only_your_own_actions() {
    let encs = run(&[
        (100, "You slash a lesser mummy for 100 points of damage."),
        (101, "A lesser mummy hits YOU for 40 points of damage."),
        (102, "A lesser mummy tries to hit YOU, but misses!"),
        // Its spell, which you shrugged off: not one of your actions,
        // and no resist of yours.
        (103, "You resist a lesser mummy's Root!"),
        (110, "You have slain a lesser mummy!"),
    ]);
    assert!(encs[0].resists.is_empty(), "{:?}", encs[0].resists);
    assert_eq!(encs[0].timeline.len(), 1);
    assert_eq!(encs[0].timeline[0].amount, 100);
}

/// A fight long enough to overflow must say so rather than present a
/// truncated timeline as the whole story.
#[test]
fn timeline_caps_and_counts_what_it_dropped() {
    let mut lines: Vec<(i64, &str)> = Vec::new();
    for i in 0..(TIMELINE_MAX + 50) {
        lines.push((
            100 + (i as i64 / 10),
            "You slash a giant for 10 points of damage.",
        ));
    }
    let mut t = EncounterTracker::new("Tharn");
    for e in entries(&lines) {
        t.push(&e);
    }
    let enc = t.flush().expect("a fight");
    assert_eq!(enc.timeline.len(), TIMELINE_MAX);
    assert_eq!(enc.timeline_dropped, 50);
}
