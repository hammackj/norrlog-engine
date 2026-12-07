//! Spans, charm uptime, death recaps and the action timeline.

use super::*;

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
