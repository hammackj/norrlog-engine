//! Loot, coin, motes and the Plane of Sky.

use super::*;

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

/// Coin is filed whenever it arrives, fight or no fight, and auto-sold loot
/// is income of its own kind.
#[test]
fn coin_of_every_kind_is_counted_for_the_session() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Fri Jul 31 10:00:00 2026] You slash a rat for 10 points of damage.",
            "[Fri Jul 31 10:00:01 2026] You have slain a rat!",
            "[Fri Jul 31 10:00:02 2026] You receive 2 platinum from the corpse.",
            "[Fri Jul 31 10:00:03 2026] You looted a Rat Ear from a rat's corpse and sold it for 3 platinum.",
            // Well past the idle timeout.
            "[Fri Jul 31 10:05:00 2026] You receive 7 platinum from the corpse.",
        ],
    );
    let by = e.coin().by_kind_since(0);
    assert_eq!(by[&norrlog_core::coin::CoinKind::Corpse], 9_000);
    assert_eq!(by[&norrlog_core::coin::CoinKind::AutoSold], 3_000);
    assert_eq!(e.session_coin(), 9_000);
}

/// Motes are this session's: a new logon starts the ladder again.
#[test]
fn motes_count_for_the_session_and_start_again_at_a_logon() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Fri Jul 31 10:00:00 2026] Welcome to EverQuest!",
            "[Fri Jul 31 10:00:02 2026] --You have looted a Minor Mote of Potential from a rat's corpse.--",
            "[Fri Jul 31 10:00:03 2026] --You have looted an Infinitesimal Mote of Potential from a rat's corpse.--",
            "[Fri Jul 31 10:00:04 2026] --You have looted a Minor Mote of Potential from a rat's corpse.--",
        ],
    );
    let (motes, total) = e.session_motes();
    assert_eq!(total, 3);
    assert_eq!(
        motes[0].0, "Infinitesimal Mote of Potential",
        "lowest tier first"
    );
    let snap = e.snapshot(5);
    assert_eq!(snap.session_motes_total, 3);
    feed(
        &mut e,
        &["[Fri Jul 31 12:00:00 2026] Welcome to EverQuest!"],
    );
    assert_eq!(e.session_motes().1, 0);
}

/// A Sky turn-in read off the log: the items looted, offered and the trade
/// completed, with the quest recorded as turned in.
#[test]
fn a_sky_turn_in_is_read_from_the_log() {
    let mut e = engine();
    let q = e
        .sky_report()
        .quests
        .into_iter()
        .next()
        .expect("the built-in table has quests");
    let mut lines = Vec::new();
    let needed: Vec<String> = q.items.iter().map(|i| i.name.clone()).collect();
    for item in &needed {
        lines.push(format!(
            "[Fri Jul 31 10:00:01 2026] --You have looted a {item} from a sky guard's corpse.--"
        ));
    }
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    feed(&mut e, &refs);
    let got = e.sky_report();
    let p = got.quests.iter().find(|p| p.name == q.name).unwrap();
    assert!(p.complete, "every item held: {:?}", p.items);

    let mut lines = Vec::new();
    for item in &needed {
        lines.push(format!(
            "[Fri Jul 31 10:01:00 2026] You offered 1 {item} to {}.",
            q.giver
        ));
    }
    lines.push(format!(
        "[Fri Jul 31 10:01:01 2026] You complete the trade with {}.",
        q.giver
    ));
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    feed(&mut e, &refs);
    let got = e.sky_report();
    let p = got.quests.iter().find(|p| p.name == q.name).unwrap();
    assert_eq!(p.completed, 1);
    assert!(!p.complete, "the items went with the turn-in");
    assert_eq!(e.sky_turn_ins().len(), 1);
}

/// A crawl is filed under the level the log stated last, and a log that
/// stated none leaves it unknown rather than reading the stored class
/// levels: an alias's log with no level line of its own once filed a
/// level-52 run at 10, from a loadout levelled the day after.
#[test]
fn a_crawl_takes_the_last_level_the_log_stated_or_none() {
    let run = |e: &mut Engine, h: u32| {
        feed(
            e,
            &[
                &format!("[Thu Dec 17 {h:02}:00:00 2026] Player Tharn creating instance The City of Mist 1."),
                &format!("[Thu Dec 17 {h:02}:00:10 2026] You have entered The City of Mist 4 (Refined)."),
                &format!("[Thu Dec 17 {h:02}:30:00 2026] You have completed the Dungeon Crawl and earned reward loot!"),
                &format!("[Thu Dec 17 {h:02}:30:01 2026] You looted a Mote of Major Potential from Reward Chest and stored it in your currency"),
                &format!("[Thu Dec 17 {h:02}:40:00 2026] You have entered The City of Mist."),
            ],
        )
    };
    let mut e = Engine::with_game(
        "Tharn".to_string(),
        SpellDb::empty(),
        Game::EverQuestLegends,
    );
    run(&mut e, 9);
    feed(
        &mut e,
        &["[Thu Dec 17 10:31:51 2026] You have gained a level! Welcome to level 52!"],
    );
    run(&mut e, 11);
    let levels: Vec<Option<u32>> = e.crawl_runs().iter().map(|r| r.level).collect();
    assert_eq!(levels, [None, Some(52)]);
    assert_eq!(e.crawl_runs()[1].total_motes(), 1);
}

/// The bestiary files a creature per place and tier, with what it did to you,
/// its kills, and what was seen on its corpse against those kills.
#[test]
fn the_bestiary_keeps_a_creature_per_tier_with_its_drops() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered The Plane of Hate - Solo 2 (Empowered).",
            "[Tue Jul 28 14:00:01 2026] You slash a hate fiend for 300 points of damage.",
            "[Tue Jul 28 14:00:02 2026] A hate fiend hits YOU for 120 points of damage.",
            "[Tue Jul 28 14:00:03 2026] A hate fiend tries to hit YOU, but misses!",
            "[Tue Jul 28 14:00:04 2026] You slash a hate fiend for 200 points of damage.",
            "[Tue Jul 28 14:00:05 2026] You have slain a hate fiend!",
            "[Tue Jul 28 14:00:06 2026] --You have looted a Hateful Ember from a hate fiend's corpse.--",
            "[Tue Jul 28 14:00:10 2026] You slash a hate fiend for 500 points of damage.",
            "[Tue Jul 28 14:00:11 2026] You have slain a hate fiend!",
            "[Tue Jul 28 14:00:12 2026] --You left a Hateful Ember on a hate fiend.--",
            "[Tue Jul 28 14:01:00 2026] You have entered The Plane of Hate - Solo 0 (Normal).",
            "[Tue Jul 28 14:01:01 2026] You slash a hate fiend for 300 points of damage.",
            "[Tue Jul 28 14:01:02 2026] You have slain a hate fiend!",
        ],
    );
    let mut npcs = e.bestiary_report().npcs;
    attach_drops(&mut npcs, &[&e.sightings()]);
    let fiends: Vec<_> = npcs
        .iter()
        .filter(|p| p.identity() == "hate fiend")
        .collect();
    assert_eq!(fiends.len(), 2, "one creature at two tiers is two entries");
    let hard = fiends.iter().find(|p| p.difficulty == 2).unwrap();
    assert_eq!(hard.kills, 2);
    assert_eq!(hard.max_hit, 120);
    assert_eq!(hard.health_median, 500);
    let ember = &hard.drops[0];
    assert_eq!(
        (ember.item.as_str(), ember.taken, ember.left),
        ("Hateful Ember", 1, 1)
    );
    assert_eq!(ember.rate, Some(1.0), "seen on both corpses");
    let easy = fiends.iter().find(|p| p.difficulty == 0).unwrap();
    assert_eq!(easy.kills, 1);
    assert!(
        easy.drops.is_empty(),
        "the ember was never seen at this tier"
    );
}
