//! When a fight opens and closes, what is kept, and what it is named.

use super::*;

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
