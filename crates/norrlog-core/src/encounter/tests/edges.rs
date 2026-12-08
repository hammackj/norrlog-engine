//! Stuns, avoided swings, unnamed damage, marks and effects outside a
//! fight, and charms held across fights.

use super::*;

fn push_all(t: &mut EncounterTracker, lines: &[(i64, &str)]) -> Vec<Encounter> {
    entries(lines).iter().filter_map(|e| t.push(e)).collect()
}

/// A stun inside a fight counts its seconds, from the stun to the line that
/// lifts it; one outside a fight is no gap in anyone's damage.
#[test]
fn stuns_count_inside_a_fight_only() {
    let mut t = EncounterTracker::new("Tharn");
    // Before any fight: nothing to charge it to, and the end that follows
    // must not invent a span either.
    push_all(&mut t, &[(90, "You are stunned!")]);
    assert!(t.current().is_none(), "a stun opens no fight");
    push_all(
        &mut t,
        &[
            (91, "You are no longer stunned."),
            (100, "A cave troll hits YOU for 20 points of damage."),
            (101, "You are stunned!"),
            (104, "You are no longer stunned."),
            (105, "You avoid the stunning blow."),
            (106, "You slash a cave troll for 30 points of damage."),
        ],
    );
    let enc = t.flush().expect("a fight");
    let you = &enc.actors["you"];
    assert_eq!(you.stuns, 1, "the stun before the fight is not counted");
    assert_eq!(you.stunned_seconds, 3);
    assert_eq!(you.stuns_avoided, 1);
}

/// Dying stunned is the common case: a stun still on when the fight closes
/// counts up to the fight's end, not to nothing.
#[test]
fn a_stun_still_on_at_the_close_counts_to_the_end() {
    let mut t = EncounterTracker::new("Tharn");
    push_all(
        &mut t,
        &[
            (100, "A cave troll hits YOU for 20 points of damage."),
            (102, "You are stunned!"),
            (107, "A cave troll hits YOU for 20 points of damage."),
        ],
    );
    let enc = t.flush().expect("a fight");
    assert_eq!(enc.actors["you"].stunned_seconds, 5, "102 to the last blow");
}

/// Being on the wrong end of a swing you avoided still opens a fight, and
/// the creature swinging is marked as having fought you.
#[test]
fn an_avoided_swing_opens_a_fight_and_is_counted_on_both_sides() {
    let encs = run(&[
        (100, "A cave troll tries to hit YOU, but YOU block!"),
        (
            101,
            "A cave troll tries to hit YOU, but YOU parry! (Flurry)",
        ),
        (
            102,
            "You try to slash a cave troll, but a cave troll dodges!",
        ),
        // A fight with no damage in it is dropped as noise.
        (103, "A cave troll hits YOU for 5 points of damage."),
    ]);
    assert_eq!(encs.len(), 1);
    let e = &encs[0];
    let you = &e.actors["you"];
    assert_eq!(you.avoided, 2);
    assert_eq!(you.avoided_by["block"], 1);
    assert_eq!(you.avoided_by["parry"], 1);
    // Your own avoided swing is a miss on your side of the meter.
    assert_eq!(you.misses, 1);

    let troll = &e.actors["a cave troll"];
    assert!(troll.fought_you);
    assert_eq!(troll.misses, 2);
    assert_eq!(troll.swings_stopped_by["block"], 1);
    assert_eq!(
        troll.swings_by_flag["Flurry"], 1,
        "a parried flurry flurried"
    );
    assert_eq!(troll.avoided_by.get("dodge"), Some(&1));

    // Only your swing reaches your timeline, as a miss.
    assert_eq!(e.timeline.len(), 1, "{:?}", e.timeline);
    assert!(matches!(e.timeline[0].outcome, Outcome::Miss));
    assert_eq!(e.timeline[0].ability, "melee");
}

/// A miss that carries a flag still counts that flag.
#[test]
fn a_flagged_miss_counts_its_flag() {
    let encs = run(&[
        (100, "You try to slash a cave troll, but miss! (Flurry)"),
        (101, "You slash a cave troll for 5 points of damage."),
    ]);
    let you = &encs[0].actors["you"];
    assert_eq!(you.misses, 1);
    assert_eq!(you.swings_by_flag["Flurry"], 1);
    assert_eq!(encs[0].actors["a cave troll"].attacks_missed, 1);
}

/// "Was hit by non-melee" names no spell. Yours lands under the kind's
/// label; one aimed at you comes from an unseen attacker, never you.
#[test]
fn unnamed_spell_damage_is_filed_under_its_kind() {
    let encs = run(&[
        (100, "You slash a cave troll for 10 points of damage."),
        (
            101,
            "A cave troll was hit by non-melee for 40 points of damage.",
        ),
        (102, "You were hit by non-melee for 25 points of damage."),
    ]);
    let e = &encs[0];
    let you = &e.actors["you"];
    assert_eq!(you.by_ability["spell"].total, 40);
    assert_eq!(you.damage_done, 50, "your own 25 is not your output");
    assert_eq!(you.damage_taken, 25);
    assert_eq!(you.damage_taken_by_ability["spell"].total, 25);
    assert_eq!(
        you.damage_taken_by_source[crate::event::UNSEEN_ATTACKER],
        25,
        "{:?}",
        you.damage_taken_by_source
    );
}

/// Marks and effects belong to a fight; outside one they are dropped, and
/// an end placed before the effect began is clamped to its start.
#[test]
fn marks_and_effects_need_an_open_fight() {
    let mut t = EncounterTracker::new("Tharn");
    t.note_mark(90, "stance", "defensive");
    t.note_effect(90, 120, "Slowing Hex", "a cave troll", "detrimental");
    t.end_effect(91, "a cave troll", None);
    push_all(
        &mut t,
        &[(100, "You slash a cave troll for 10 points of damage.")],
    );
    t.note_mark(101, "stance", "aggressive");
    t.note_effect(102, 130, "Slowing Hex", "a cave troll", "detrimental");
    // Out of order: the end is stamped before the landing.
    t.end_effect(101, "A Cave Troll", Some("Slowing Hex"));
    let enc = t.flush().expect("a fight");

    assert_eq!(enc.marks.len(), 1, "{:?}", enc.marks);
    assert_eq!(enc.marks[0].label, "aggressive");
    assert_eq!(enc.marks[0].at, 101);
    assert_eq!(enc.effects.len(), 1, "{:?}", enc.effects);
    assert_eq!(enc.effects[0].at, 102);
    assert_eq!(
        enc.effects[0].ended,
        Some(102),
        "an end never precedes the start"
    );
}

/// A shorter idle timeout splits what the default would keep together,
/// and `close_if_idle` closes on the clock alone.
#[test]
fn the_idle_timeout_is_configurable() {
    let lines = [
        (100, "You slash a cave troll for 10 points of damage."),
        (106, "You slash a cave troll for 10 points of damage."),
    ];
    let mut t = EncounterTracker::new("Tharn");
    assert!(
        push_all(&mut t, &lines).is_empty(),
        "6s is one fight by default"
    );

    let mut t = EncounterTracker::new("Tharn").with_idle_timeout(5);
    let closed = push_all(&mut t, &lines);
    assert_eq!(closed.len(), 1, "6s of quiet is past a 5s timeout");
    assert!(t.close_if_idle(111).is_none(), "5s is not past 5s");
    let last = t.close_if_idle(112).expect("closed by the clock");
    assert_eq!(last.start, 106);
    assert!(t.current().is_none());
    assert!(t.close_if_idle(500).is_none(), "nothing left to close");
}

/// A charm landed between fights, on a pet that sits the next fight out,
/// puts no row for the pet in that fight — and is still held after it.
#[test]
fn a_charm_held_through_a_fight_it_took_no_part_in() {
    let mut t = EncounterTracker::new("Tharn");
    let pet = Actor::Named("A forest wolf".into());
    t.set_charmed(90, &pet, true);
    assert!(t.current().is_none());
    push_all(
        &mut t,
        &[
            (100, "You slash a cave troll for 10 points of damage."),
            (104, "You slash a cave troll for 10 points of damage."),
        ],
    );
    let enc = t.flush().expect("a fight");
    assert!(
        !enc.actors.contains_key("a forest wolf"),
        "{:?}",
        enc.actors.keys()
    );
    assert_eq!(t.charmed_now(), vec!["A forest wolf".to_string()]);
}

/// A charm that wears off in the quiet after the last blow is held only to
/// the last blow — unless the fight then goes on, when the held time runs
/// to the break.
#[test]
fn a_break_after_the_last_blow_counts_only_if_the_fight_goes_on() {
    let mut t = EncounterTracker::new("Tharn");
    let pet = Actor::Named("A forest wolf".into());
    push_all(
        &mut t,
        &[(100, "You slash a cave troll for 10 points of damage.")],
    );
    t.set_charmed(100, &pet, true);
    push_all(
        &mut t,
        &[(
            105,
            "A forest wolf bites a cave troll for 10 points of damage.",
        )],
    );
    // Wears off at 110, with nothing written since 105.
    t.set_charmed(110, &pet, false);
    push_all(
        &mut t,
        &[(115, "You slash a cave troll for 10 points of damage.")],
    );
    let enc = t.flush().expect("a fight");
    let wolf = &enc.actors["a forest wolf"];
    assert_eq!(wolf.charm_breaks, 1);
    assert_eq!(wolf.charmed_seconds, 10, "100 to the break at 110");

    // The same break with the fight over by then: held to 105 only.
    let mut t = EncounterTracker::new("Tharn");
    push_all(
        &mut t,
        &[(100, "You slash a cave troll for 10 points of damage.")],
    );
    t.set_charmed(100, &pet, true);
    push_all(
        &mut t,
        &[(
            105,
            "A forest wolf bites a cave troll for 10 points of damage.",
        )],
    );
    t.set_charmed(110, &pet, false);
    let enc = t.flush().expect("a fight");
    assert_eq!(enc.actors["a forest wolf"].charmed_seconds, 5);
}
