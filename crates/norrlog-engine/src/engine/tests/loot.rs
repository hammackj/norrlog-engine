//! Loot, coin, turn-ins and the bestiary's drop tables.

use super::*;

/// A melee line does not know what it is looking at. A groupmate caught
/// in your own area effect produces the same shape as something you are
/// killing, and the bestiary would file them as a creature and build a
/// health estimate out of them.
///
/// Two lines settle it, and nothing else in the log does: `/who`, and the
/// client naming what you targeted.
#[test]
fn a_person_does_not_become_a_creature() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            // The bestiary is keyed by zone, so it needs one.
            "[Tue Jul 28 13:59:59 2026] You have entered Befallen.",
            "[Tue Jul 28 14:00:00 2026] Targeted (Player): Gartik",
            "[Tue Jul 28 14:00:01 2026] [45 Cleric] Sinja (Human) ZONE: Befallen (befallen)",
            // All three take damage from you; only one is a creature.
            "[Tue Jul 28 14:00:02 2026] You hit Gartik for 40 points of fire damage by Rain.",
            "[Tue Jul 28 14:00:03 2026] You hit Sinja for 40 points of fire damage by Rain.",
            "[Tue Jul 28 14:00:04 2026] You hit a goblin for 40 points of fire damage by Rain.",
        ],
    );
    let names: Vec<String> = e
        .bestiary_report()
        .npcs
        .into_iter()
        .map(|n| n.name)
        .collect();
    // Displayed the way the client says it, article and all.
    assert!(
        names.iter().any(|n| n.eq_ignore_ascii_case("a goblin")),
        "the creature must still be filed: {names:?}"
    );
    assert!(
        !names.iter().any(|n| n.eq_ignore_ascii_case("Gartik")),
        "a targeted player is a person: {names:?}"
    );
    assert!(
        !names.iter().any(|n| n.eq_ignore_ascii_case("Sinja")),
        "a /who row names a person: {names:?}"
    );
}

/// The client says what you left as plainly as what you took. For a drop
/// table it is the same evidence, and it is the evidence a looted-only
/// count is blind to: nobody picks up rusty weapons.
#[test]
fn an_item_left_on_a_corpse_reaches_the_drop_table() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a snow orc trooper for 100 points of damage.",
            "[Tue Jul 28 14:00:01 2026] You have slain a snow orc trooper!",
            "[Tue Jul 28 14:00:02 2026] --You left a Rusty Two Handed Sword on a snow orc trooper.--",
        ],
    );
    let report = e.drop_report();
    let item = report
        .items
        .iter()
        .find(|i| i.item == "Rusty Two Handed Sword")
        .expect("the sword was seen");
    assert_eq!(item.left, 1);
    assert_eq!(item.looted, 0);
    assert_eq!(
        item.sources[0].npc, "a snow orc trooper",
        "named as the client names it"
    );
    assert_eq!(item.sources[0].kills, 1, "the kill is the denominator");
}

/// A creature you only ever walked away from still belongs in a table
/// headed "Dropped by" — and it still needs a denominator.
///
/// The trap is the client's article. A death line writes "a scaled wolf
/// tracker" and the drop tracker files it as "scaled wolf tracker", so
/// keying the kill count as written leaves the row with a drop and
/// nothing to divide it by.
#[test]
fn a_creature_you_never_looted_still_gets_a_denominator() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered The Field of Bone.",
            // One you loot from...
            "[Tue Jul 28 14:00:01 2026] You slash a scaled wolf for 100 points of damage.",
            "[Tue Jul 28 14:00:02 2026] You have slain a scaled wolf!",
            "[Tue Jul 28 14:00:03 2026] --You have looted a Loose Scale from a scaled wolf's corpse.--",
            // ...and one you do not.
            "[Tue Jul 28 14:00:10 2026] You slash a scaled wolf tracker for 100 points of damage.",
            "[Tue Jul 28 14:00:11 2026] You have slain a scaled wolf tracker!",
            "[Tue Jul 28 14:00:12 2026] --You left a Loose Scale on a scaled wolf tracker.--",
        ],
    );
    let d = e
        .loot_detail("Loose Scale")
        .expect("the scale was looted once");
    let tracker = d
        .sources
        .iter()
        .find(|s| s.mob.to_lowercase().contains("tracker"))
        .expect("the creature you walked away from is still a source");
    assert_eq!(tracker.drops, 0);
    assert_eq!(tracker.left, 1);
    assert_eq!(tracker.kills, 1, "the article must not hide the kill");
    assert_eq!(tracker.rate, Some(1.0), "seen once, killed once");

    let wolf = d
        .sources
        .iter()
        .find(|s| s.mob.eq_ignore_ascii_case("a scaled wolf"))
        .expect("the one you looted");
    assert_eq!(wolf.drops, 1);
    assert_eq!(wolf.left, 0);
}

/// One creature, one row: an item taken from a creature once and left on
/// it once is one source with both counts, not two rows that each claim
/// the left one. The loot log names it "a black wolf" and the drop
/// tracker "black wolf", and the rows used to be keyed on each.
#[test]
fn taken_and_left_from_one_creature_is_one_row() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a black wolf for 100 points of damage.",
            "[Tue Jul 28 14:00:01 2026] You have slain a black wolf!",
            "[Tue Jul 28 14:00:02 2026] --You have looted a Wolf Pelt from a black wolf's corpse.--",
            "[Tue Jul 28 14:01:00 2026] You slash a black wolf for 100 points of damage.",
            "[Tue Jul 28 14:01:01 2026] You have slain a black wolf!",
            "[Tue Jul 28 14:01:02 2026] --You left a Wolf Pelt on a black wolf.--",
        ],
    );
    let d = e.loot_detail("Wolf Pelt").expect("looted once");
    let rows: Vec<(&str, u64, u64, u64)> = d
        .sources
        .iter()
        .map(|s| (s.mob.as_str(), s.drops, s.left, s.kills))
        .collect();
    assert_eq!(rows, [("a black wolf", 1, 1, 2)]);
    assert_eq!(d.sources[0].rate, Some(1.0), "two sightings over two kills");
}

/// One creature at two tiers is two rows, each over its own kills. The
/// name is the same and the creature is not: pooling them gave one rate
/// that described neither tier.
#[test]
fn a_creature_at_two_tiers_is_two_rows() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered Nagafen's Lair - Solo 1 (Awakened).",
            "[Tue Jul 28 14:00:01 2026] You slash a fire goblin for 100 points of damage.",
            "[Tue Jul 28 14:00:02 2026] You have slain a fire goblin!",
            "[Tue Jul 28 14:00:03 2026] --You have looted a Goblin Ear from a fire goblin's corpse.--",
            "[Tue Jul 28 14:00:10 2026] You slash a fire goblin for 100 points of damage.",
            "[Tue Jul 28 14:00:11 2026] You have slain a fire goblin!",
            "[Tue Jul 28 15:00:00 2026] You have entered Nagafen's Lair - Solo 4 (Refined).",
            "[Tue Jul 28 15:00:01 2026] You slash a fire goblin for 100 points of damage.",
            "[Tue Jul 28 15:00:02 2026] You have slain a fire goblin!",
            "[Tue Jul 28 15:00:03 2026] --You have looted a Goblin Ear from a fire goblin's corpse.--",
        ],
    );
    let d = e.loot_detail("Goblin Ear").expect("looted twice");
    let mut rows: Vec<(String, u8, u64, u64)> = d
        .sources
        .iter()
        .map(|s| (s.mode.clone(), s.difficulty, s.drops, s.kills))
        .collect();
    rows.sort();
    assert_eq!(
        rows,
        [("solo".to_string(), 1, 1, 2), ("solo".to_string(), 4, 1, 1)]
    );
}

/// A creature's spells, in the three forms the log shows them, kept as
/// three counts. Lava Breath is never announced, Scourge only ever ticks,
/// and a spell seen all three ways keeps three distinct numbers.
#[test]
fn a_creatures_casts_are_counted_three_ways_and_never_summed() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered Nagafen's Lair.",
            // The breath lands and is never announced.
            "[Tue Jul 28 14:00:01 2026] Lord Nagafen hit you for 600 points of fire damage by Lava Breath.",
            "[Tue Jul 28 14:00:05 2026] Lord Nagafen hit you for 420 points of fire damage by Lava Breath.",
            // Scourge only ticks.
            "[Tue Jul 28 14:00:06 2026] You have taken 125 damage from Scourge by Lord Nagafen.",
            "[Tue Jul 28 14:00:12 2026] You have taken 125 damage from Scourge by Lord Nagafen.",
            // Announced, landed and ticking.
            "[Tue Jul 28 14:00:13 2026] Lord Nagafen begins casting Ignite Blood.",
            "[Tue Jul 28 14:00:16 2026] Lord Nagafen hit you for 300 points of fire damage by Ignite Blood.",
            "[Tue Jul 28 14:00:22 2026] You have taken 50 damage from Ignite Blood by Lord Nagafen.",
            // Somebody casting near you who never fought: not a creature.
            "[Tue Jul 28 14:00:23 2026] Soandso begins casting Superior Healing.",
            "[Tue Jul 28 14:00:24 2026] Lord Nagafen hits YOU for 200 points of damage.",
        ],
    );
    let npcs = e.bestiary_report().npcs;
    assert!(
        !npcs
            .iter()
            .any(|n| n.identity().eq_ignore_ascii_case("soandso")),
        "a cast alone does not make a creature"
    );
    let nag = npcs
        .iter()
        .find(|n| n.identity() == "Lord Nagafen")
        .expect("Nagafen fought");
    let get = |s: &str| nag.casts.iter().find(|c| c.spell == s).unwrap();
    let breath = get("Lava Breath");
    assert_eq!((breath.casts, breath.hits, breath.ticks), (0, 2, 0));
    assert_eq!((breath.damage_min, breath.damage_max), (420, 600));
    assert_eq!(breath.damage_total, 1020);
    assert_eq!(breath.element.as_deref(), Some("fire"));
    let scourge = get("Scourge");
    assert_eq!((scourge.casts, scourge.hits, scourge.ticks), (0, 0, 2));
    assert_eq!(scourge.tick_damage, 250);
    let ignite = get("Ignite Blood");
    assert_eq!((ignite.casts, ignite.hits, ignite.ticks), (1, 1, 1));
    // Spell damage is not a swing: melee holds the one melee hit only.
    let swings: u64 = nag.melee.iter().map(|m| m.swings).sum();
    assert_eq!(swings, 1);
    // A hit from it is still a hit from it.
    assert_eq!(nag.max_hit, 600);
}

/// A creature nobody saw cast has no cast rows: absence stays absence.
#[test]
fn a_creature_that_cast_nothing_has_no_cast_rows() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered Befallen.",
            "[Tue Jul 28 14:00:01 2026] A skeleton hits YOU for 20 points of damage.",
            "[Tue Jul 28 14:00:02 2026] You slash a skeleton for 100 points of damage.",
            "[Tue Jul 28 14:00:03 2026] You have slain a skeleton!",
        ],
    );
    let npcs = e.bestiary_report().npcs;
    assert!(npcs.iter().all(|n| n.casts.is_empty()));
}

/// Grouped with a mercenary, most kills are finished by somebody else on
/// a creature you never touched, and participation alone missed 13 of
/// Dorrak's 29 greater spurbones. The game pays experience on the line
/// before the death of every kill it credits you with, so that counts;
/// a death with no experience and no damage of yours still does not, and
/// one experience line credits one death, not every death after it.
#[test]
fn a_kill_the_game_paid_you_for_counts_without_your_damage() {
    let mut e = Engine::new("Dorrak".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Nov 10 14:27:10 2026] A greater spurbone hits YOU for 39 points of damage.",
            "[Tue Nov 10 14:27:11 2026] Valkyrie Warden slashes a greater spurbone for 119 points of damage.",
            "[Tue Nov 10 14:27:12 2026] You gain party experience (with a bonus)! (6.372%)",
            "[Tue Nov 10 14:27:12 2026] You receive 3 platinum as your split (with a bonus).",
            "[Tue Nov 10 14:27:12 2026] A greater spurbone was slain by Valkyrie Warden!",
            // Unpaid and untouched: somebody else's kill.
            "[Tue Nov 10 14:27:13 2026] A greater spurbone was slain by Valkyrie Warden!",
            // Paid, but stale: a quest reward, not this death.
            "[Tue Nov 10 14:30:00 2026] You gain party experience (with a bonus)! (1.000%)",
            "[Tue Nov 10 14:30:05 2026] A greater spurbone was slain by Valkyrie Warden!",
        ],
    );
    assert_eq!(e.combat.drop_tracker().kills_of("a greater spurbone"), 1);
}

/// EverQuest has no auto-sell, so most of what a corpse holds is walked
/// past. A loot list built only from pickups therefore describes what the
/// player fancied carrying, not what the creatures dropped — and an item
/// never picked up was missing from it altogether. From the eqparser fork
/// (fc4e21b).
#[test]
fn an_item_never_picked_up_is_still_in_the_loot_list() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered The Field of Bone.",
            "[Tue Jul 28 14:00:01 2026] You slash a goblin bloodtracer for 100 points of damage.",
            "[Tue Jul 28 14:00:02 2026] You have slain a goblin bloodtracer!",
            "[Tue Jul 28 14:00:03 2026] --You have looted a Bone Chips from a goblin bloodtracer's corpse.--",
            "[Tue Jul 28 14:00:04 2026] --You left a Tiny Glowing Skull on a goblin bloodtracer.--",
        ],
    );
    let tally = e.loot_tally_since(None);
    let skull = tally
        .iter()
        .find(|t| t.item == "Tiny Glowing Skull")
        .expect("an item never taken is still something the log saw drop");
    assert_eq!(skull.count, 0, "nothing was carried away");
    assert_eq!(skull.left, 1);
    assert_eq!(skull.sources, vec!["a goblin bloodtracer".to_string()]);

    // And it opens, rather than being a dead row in the list.
    let d = e.loot_detail("Tiny Glowing Skull").expect("it has a page");
    assert_eq!(d.drops, 0);
    assert_eq!(d.left, 1);
    assert!(
        d.first_seen > 0,
        "dated from the sighting, not from a pickup"
    );

    // The item you did take is unaffected.
    let chips = tally.iter().find(|t| t.item == "Bone Chips").unwrap();
    assert_eq!(chips.count, 1);
    assert_eq!(chips.left, 0);
}

/// The client writes one line per slot on the corpse, so a creature that
/// drops two of something says so twice. One kill then yields two
/// sightings, and the per-kill figure is 2.00 — which is what happened,
/// and the reason it is not presented as a probability.
#[test]
fn two_of_one_item_on_a_corpse_is_two_sightings() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered The Warsliks Woods.",
            "[Tue Jul 28 14:00:01 2026] You slash a goblin bloodtracer for 100 points of damage.",
            "[Tue Jul 28 14:00:02 2026] You have slain a goblin bloodtracer!",
            "[Tue Jul 28 14:00:03 2026] --You left a Tiny Glowing Skull on a goblin bloodtracer.--",
            "[Tue Jul 28 14:00:04 2026] --You left a Tiny Glowing Skull on a goblin bloodtracer.--",
        ],
    );
    let d = e.loot_detail("Tiny Glowing Skull").unwrap();
    assert_eq!(d.left, 2);
    let src = &d.sources[0];
    assert_eq!(src.kills, 1);
    assert_eq!(src.rate, Some(2.0), "two per kill, not a 200% chance");
}

/// Auto-sold loot is real income and was previously ignored entirely,
/// understating total platinum by more than half on a real log.
#[test]
fn sold_loot_counts_toward_coin_totals() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Fri Jul 31 10:00:00 2026] You slash a rat for 10 points of damage.",
            "[Fri Jul 31 10:00:01 2026] You have slain a rat!",
            "[Fri Jul 31 10:00:02 2026] You receive 2 platinum from the corpse.",
            "[Fri Jul 31 10:00:03 2026] You looted a Rat Ear from a rat's corpse and sold it for 3 platinum.",
        ],
    );
    let t = e.snapshot(5).totals;
    assert_eq!(t.coin_copper, 2_000, "corpse coin");
    assert_eq!(t.coin_from_sales_copper, 3_000, "sale proceeds");
    assert_eq!(t.coin_total_copper, 5_000, "both together");
}

/// Coin, like loot, can arrive after the fight has closed.
#[test]
fn coin_after_the_fight_closes_is_still_counted() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Fri Jul 31 10:00:00 2026] You slash a rat for 10 points of damage.",
            "[Fri Jul 31 10:00:01 2026] You have slain a rat!",
            // Well past the idle timeout.
            "[Fri Jul 31 10:05:00 2026] You receive 7 platinum from the corpse.",
        ],
    );
    assert_eq!(e.snapshot(5).totals.coin_copper, 7_000);
}

#[test]
fn loot_after_the_fight_closes_is_still_recorded() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Fri Jul 31 22:38:00 2026] You slash Innoruuk for 100 points of damage.",
            "[Fri Jul 31 22:38:05 2026] You have slain Innoruuk!",
            // Well past the 12s idle timeout, so no encounter is open.
            "[Fri Jul 31 22:38:32 2026] --You have looted a Bloodstar Pendant from Innoruuk's corpse.--",
        ],
    );
    let tally = e.loot_tally();
    let found = tally.iter().find(|t| t.item == "Bloodstar Pendant");
    assert!(found.is_some(), "late loot must not be discarded");
    assert_eq!(found.unwrap().sources, vec!["Innoruuk"]);

    // It should also be attached to the fight it came from.
    let enc = e.encounters().last().expect("the closed encounter");
    assert!(
        enc.loot.iter().any(|l| l.item == "Bloodstar Pendant"),
        "late loot should attach to the fight that produced it"
    );
}

/// Loot far removed from any fight is still tallied, just not attributed.
#[test]
fn loot_long_after_a_fight_is_tallied_but_unattached() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Fri Jul 31 10:00:00 2026] You slash a rat for 10 points of damage.",
            "[Fri Jul 31 10:00:01 2026] You have slain a rat!",
            // An hour later — nothing to do with that fight.
            "[Fri Jul 31 11:00:00 2026] --You have looted a Random Trinket from a chest.--",
        ],
    );
    assert!(e.loot_tally().iter().any(|t| t.item == "Random Trinket"));
    let enc = e.encounters().last().unwrap();
    assert!(
        !enc.loot.iter().any(|l| l.item == "Random Trinket"),
        "unrelated loot must not be attributed to an old fight"
    );
}

#[test]
fn recent_pickups_offer_only_what_you_could_still_photograph() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            // Long before the window: sold, banked or destroyed by now.
            "[Tue Jul 28 12:00:00 2026] --You have looted a Stale Bread from a rat's corpse.--",
            "[Tue Jul 28 14:00:00 2026] --You have looted a Rusty Dagger from a rat's corpse.--",
            // A roll of an item, not the item: its tooltip is its own.
            "[Tue Jul 28 14:00:05 2026] --You have looted a Woven Skull Cap +1 from a rat's corpse.--",
            // Auto-sold on pickup. Still offered: the client writes a
            // clickable item link into chat as it sells, and that link
            // opens the same tooltip.
            "[Tue Jul 28 14:00:10 2026] You looted a Fire Beetle Eye from a fire beetle's corpse and sold it for 2 silver.",
            // In a container, but still yours to inspect.
            "[Tue Jul 28 14:00:15 2026] --You have looted 2 Spider Silk from a spider's corpse.--",
            "[Tue Jul 28 14:30:00 2026] You slash a rat for 10 points of damage.",
        ],
    );
    let since = e.now() - 3600;
    let got = e.recent_pickups(since);
    let names: Vec<&str> = got.iter().map(|p| p.item.as_str()).collect();
    assert!(names.contains(&"Rusty Dagger"), "kept: {names:?}");
    assert!(names.contains(&"Spider Silk"), "stored: {names:?}");
    assert!(
        !names.contains(&"Stale Bread"),
        "outside the window: {names:?}"
    );
    assert!(!names.contains(&"Woven Skull Cap +1"), "graded: {names:?}");
    assert!(
        names.contains(&"Fire Beetle Eye"),
        "sold, not gone: {names:?}"
    );

    // Newest first, and the corpse it came off travels with it.
    assert_eq!(got.first().map(|p| p.item.as_str()), Some("Spider Silk"));
    let dagger = got.iter().find(|p| p.item == "Rusty Dagger").unwrap();
    assert_eq!(dagger.source.as_deref(), Some("a rat"));

    // Fate is a label, not a filter: it says where to point the camera.
    let held = |n: &str| got.iter().find(|p| p.item == n).unwrap().held;
    assert!(held("Rusty Dagger"), "kept, so it is in your bags");
    assert!(held("Spider Silk"), "stored, so it is still yours");
    assert!(
        !held("Fire Beetle Eye"),
        "sold, so the chat link is the way in"
    );
}

/// A pickup carries the place you were standing in, which is the half of
/// "is this a new drop location" the log has to supply.
#[test]
fn a_pickup_remembers_the_zone_it_came_from() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 13:00:00 2026] You have entered Befallen.",
            "[Tue Jul 28 13:30:00 2026] --You have looted a Rusty Dagger from a rat's corpse.--",
            // No fight anywhere near this one: a chest, a forage, a ground
            // spawn. The zone line is the only thing that can place it.
            "[Tue Jul 28 14:00:00 2026] You have entered The Permafrost Caverns - Solo.",
            "[Tue Jul 28 14:10:00 2026] --You have looted a Ice Shard from a chest.--",
        ],
    );
    let got = e.recent_pickups(0);
    let zone = |n: &str| {
        got.iter()
            .find(|p| p.item == n)
            .unwrap_or_else(|| panic!("{n} should be a pickup"))
            .zone
            .clone()
    };
    assert_eq!(zone("Rusty Dagger").as_deref(), Some("Befallen"));
    // The place, not the client's label: it is compared against lists of
    // zones written by people who never saw your instance.
    assert_eq!(
        zone("Ice Shard").as_deref(),
        Some("The Permafrost Caverns"),
        "the instance suffix is not part of the place"
    );
    // Before the log ever said where you were, nothing is claimed.
    assert_eq!(e.zone_at(0), None);
}

/// One of two dropped being auto-sold still leaves one to photograph.
#[test]
fn an_item_kept_once_counts_as_held_even_if_another_was_sold() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You looted a Rusty Dagger from a rat's corpse and sold it for 1 silver.",
            "[Tue Jul 28 14:00:05 2026] --You have looted a Rusty Dagger from a rat's corpse.--",
            "[Tue Jul 28 14:00:10 2026] You slash a rat for 1 points of damage.",
        ],
    );
    let got = e.recent_pickups(e.now() - 3600);
    let d = got
        .iter()
        .find(|p| p.item == "Rusty Dagger")
        .expect("dagger");
    assert_eq!(d.count, 2);
    assert!(d.held, "one of the two is still in your bags");
}

#[test]
fn loot_tally_aggregates_across_encounters() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage.",
            "[Tue Jul 28 14:00:01 2026] You have slain a rat!",
            "[Tue Jul 28 14:00:02 2026] --You have looted a Rat Ear from a rat's corpse.--",
            "[Tue Jul 28 15:00:00 2026] You slash a rat for 10 points of damage.",
            "[Tue Jul 28 15:00:01 2026] You have slain a rat!",
            "[Tue Jul 28 15:00:02 2026] --You have looted a Rat Ear from a rat's corpse.--",
            "[Tue Jul 28 16:00:00 2026] You slash a bat for 10 points of damage.",
        ],
    );
    let tally = e.loot_tally();
    let ear = tally.iter().find(|t| t.item == "Rat Ear").expect("Rat Ear");
    assert_eq!(ear.count, 2);
    assert_eq!(ear.sources, vec!["a rat"]);
}

#[test]
fn loot_tally_is_newest_first_and_a_same_second_tie_goes_by_name() {
    let mut e = engine();
    let mut lines = vec![
        "[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage.".to_string(),
        "[Tue Jul 28 14:00:01 2026] You have slain a rat!".to_string(),
    ];
    // A chest's worth in one second, in no particular order.
    for item in [
        "Silver Ring",
        "Bone Chips",
        "Rusty Dagger",
        "Ale",
        "Moss Snake Skin",
        "Cloth Cap",
    ] {
        lines.push(format!(
            "[Tue Jul 28 14:00:02 2026] --You have looted a {item} from a rat's corpse.--"
        ));
    }
    lines.push(
        "[Tue Jul 28 14:00:09 2026] --You have looted a Rat Ear from a rat's corpse.--".into(),
    );
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    feed(&mut e, &refs);
    let names: Vec<String> = e.loot_tally().into_iter().map(|t| t.item).collect();
    assert_eq!(
        names,
        [
            "Rat Ear",
            "Ale",
            "Bone Chips",
            "Cloth Cap",
            "Moss Snake Skin",
            "Rusty Dagger",
            "Silver Ring"
        ]
    );
}

/// An offer to one NPC that is never completed stays out of the next NPC's
/// turn-in: in the Sky tracker, the quest-line evidence and NPC history.
#[test]
fn an_abandoned_offer_is_not_part_of_the_next_npcs_turn_in() {
    let mut e = engine();
    for l in [
        "[Tue Jul 28 14:00:00 2026] You offered 1 Wind Rune Izah to Torgon Blademaster.",
        "[Tue Jul 28 14:00:10 2026] You offered 1 Storm Sky Opal to Strandar Pinemist.",
        "[Tue Jul 28 14:00:11 2026] You offered 1 Efreeti Scimitar to Strandar Pinemist.",
        "[Tue Jul 28 14:00:12 2026] You complete the trade with Strandar Pinemist.",
    ] {
        e.push_line(l);
    }
    let r = e.sky_report();
    let nature = r
        .quests
        .iter()
        .find(|q| q.name == "Druid Test of Nature")
        .unwrap();
    assert_eq!(nature.completed, 0, "the rune was never handed over");
    let rune = nature
        .items
        .iter()
        .find(|i| i.name == "Wind Rune Izah")
        .unwrap();
    assert_eq!(rune.turned_in, 0);
    let opal = nature
        .items
        .iter()
        .find(|i| i.name == "Storm Sky Opal")
        .unwrap();
    assert_eq!(opal.turned_in, 1);

    let n = e.npcs.report();
    let strandar = n
        .npcs
        .iter()
        .find(|n| n.npc == "Strandar Pinemist")
        .unwrap();
    assert_eq!(
        strandar.turn_ins[0].items,
        vec!["Storm Sky Opal".to_string(), "Efreeti Scimitar".to_string()]
    );
}

/// A zone change ends a trade window: an offer before it is not consumed by
/// a trade after it.
#[test]
fn a_zone_change_drops_pending_offers() {
    let mut e = engine();
    for l in [
        "[Tue Jul 28 14:00:00 2026] You offered 1 Wind Rune Izah to Strandar Pinemist.",
        "[Tue Jul 28 14:01:00 2026] You have entered Plane of Sky.",
        "[Tue Jul 28 14:05:00 2026] You offered 1 Storm Sky Opal to Strandar Pinemist.",
        "[Tue Jul 28 14:05:01 2026] You complete the trade with Strandar Pinemist.",
    ] {
        e.push_line(l);
    }
    let r = e.sky_report();
    let rune = r
        .quests
        .iter()
        .flat_map(|q| q.items.iter())
        .find(|i| i.name == "Wind Rune Izah")
        .unwrap();
    assert_eq!(rune.turned_in, 0);
    let n = e.npcs.report();
    assert_eq!(
        n.npcs[0].turn_ins[0].items,
        vec!["Storm Sky Opal".to_string()]
    );
}

/// What happened to a drop on pickup decides whether it is held: kept and
/// stored are, auto-sold is not, and a transmuted one is replaced by what it
/// became.
#[test]
fn a_drop_sold_or_transmuted_on_pickup_is_not_held() {
    let held = |lines: &[&str]| {
        let mut e = engine();
        for l in lines {
            e.push_line(l);
        }
        let r = e.sky_report();
        let item = |name: &str| {
            r.quests
                .iter()
                .flat_map(|q| q.items.iter())
                .find(|i| i.name == name)
                .map(|i| (i.looted, i.held))
                .unwrap()
        };
        (item("Storm Sky Opal"), item("Wind Rune Izah"))
    };
    assert_eq!(
        held(&["[Tue Jul 28 14:00:00 2026] --You have looted a Storm Sky Opal from a sky wyvern's corpse.--"]),
        ((1, 1), (0, 0)),
        "kept"
    );
    assert_eq!(
        held(&["[Tue Jul 28 14:00:00 2026] You looted a Storm Sky Opal from a sky wyvern's corpse and sold it for 2 silver."]),
        ((1, 0), (0, 0)),
        "sold"
    );
    assert_eq!(
        held(&["[Tue Jul 28 14:00:00 2026] You looted a Storm Sky Opal from a sky wyvern's corpse and stored it in your Dragon Hoard."]),
        ((1, 1), (0, 0)),
        "stored"
    );
    assert_eq!(
        held(&["[Tue Jul 28 14:00:00 2026] You looted a Storm Sky Opal from a sky wyvern's corpse to create a Wind Rune Izah"]),
        ((1, 0), (1, 1)),
        "transmuted"
    );
}

/// Two complete Sky turn-ins in one second reach history as two.
#[test]
fn sky_turn_ins_in_one_second_reach_history_as_two() {
    let mut e = engine();
    for _ in 0..2 {
        for i in ["Wind Rune Izah", "Storm Sky Opal", "Efreeti Scimitar"] {
            e.push_line(&format!(
                "[Tue Jul 28 14:00:00 2026] You offered 1 {i} to Strandar Pinemist."
            ));
        }
        e.push_line("[Tue Jul 28 14:00:00 2026] You complete the trade with Strandar Pinemist.");
    }
    let live = e.sky_turn_ins();
    assert_eq!(
        live.iter().map(|r| r.occurrence).collect::<Vec<_>>(),
        [0, 1],
        "{live:?}"
    );
    let r = e.sky_report();
    let nature = r
        .quests
        .iter()
        .find(|q| q.name == "Druid Test of Nature")
        .unwrap();
    assert_eq!(nature.completed, 2);
}

/// Stored history and the live log merge their counts and their newest
/// times separately: the higher count, and the later time.
#[test]
fn stored_sky_turn_ins_keep_the_newest_time() {
    let mut e = engine();
    for l in [
        "[Tue Jul 28 14:00:00 2026] You offered 1 Wind Rune Izah to Strandar Pinemist.",
        "[Tue Jul 28 14:00:00 2026] You offered 1 Storm Sky Opal to Strandar Pinemist.",
        "[Tue Jul 28 14:00:00 2026] You offered 1 Efreeti Scimitar to Strandar Pinemist.",
        "[Tue Jul 28 14:00:01 2026] You complete the trade with Strandar Pinemist.",
    ] {
        e.push_line(l);
    }
    let at = e.sky_turn_ins()[0].at;
    let merged = |count: u32, last: i64| {
        let mut r = e.sky_report();
        Engine::apply_stored_turn_ins(&mut r, &[("Druid Test of Nature".into(), count, last)]);
        let q = r
            .quests
            .into_iter()
            .find(|q| q.name == "Druid Test of Nature")
            .unwrap();
        (q.completed, q.last_completed)
    };
    // History knows more turn-ins, all older: its count, the live time.
    assert_eq!(merged(3, at - 1000), (3, Some(at)));
    // The same count, a newer stored time: the newer time.
    assert_eq!(merged(1, at + 1000), (1, Some(at + 1000)));
    // History knows less and older: the live count and time stand.
    assert_eq!(merged(0, at - 1000), (1, Some(at)));
}

/// A product made in Baking in one game and Brewing in the other: the
/// export took the first recipe's skill, so a Legends log was told Baking
/// whenever the classic recipe came first. Now it is the log's game's, in
/// either order, and every recipe is still listed with its own tag.
#[test]
fn the_item_database_takes_the_skill_from_this_games_recipes() {
    use norrlog_core::recipe::RecipeBook;
    let classic = r#"{"product": "Fizzwick Ale", "skill": "Baking", "game": "everquest"}"#;
    let legends = r#"{"product": "Fizzwick Ale", "skill": "Brewing", "game": "everquest-legends"}"#;
    // Legends' own recipes disagree on this one, so it has no single skill.
    let split = r#"{"product": "Odd Stew", "skill": "Baking", "game": "everquest-legends"},
        {"product": "Odd Stew", "skill": "Brewing", "game": "everquest-legends"}"#;
    for (first, second) in [(classic, legends), (legends, classic)] {
        let book =
            RecipeBook::parse(&format!(r#"{{"recipes": [{first}, {second}, {split}]}}"#)).unwrap();
        for (game, want) in [
            (Game::EverQuestLegends, Some("Brewing")),
            (Game::EverQuest, Some("Baking")),
            (Game::Unknown, None),
        ] {
            let e = Engine::with_game("Testchar".into(), SpellDb::empty(), game);
            let db = e.item_database_from(&book, &book.for_game(game));
            let item = |name: &str| {
                db.items
                    .iter()
                    .find(|i| i.item == name)
                    .unwrap_or_else(|| panic!("{name} missing"))
                    .clone()
            };
            let ale = item("Fizzwick Ale");
            assert_eq!(ale.skill.as_deref(), want, "{game:?}, {first}");
            assert_eq!(ale.made_by.len(), 2, "both games' recipes are kept");
            assert_eq!(item("Odd Stew").skill, None, "{game:?}");
        }
    }
}
