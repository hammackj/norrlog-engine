//! Fights, meters, procs, kills, charm, buffs and class panels.

use super::*;

/// Each fight gives up its timeline once, as it leaves the most recent
/// 25. Every push used to walk the whole older prefix again: 10,000 fights
/// cost about fifty million visits.
#[test]
fn only_the_fight_leaving_the_window_is_trimmed() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a rat for 40 points of damage.",
            "[Tue Jul 28 14:00:02 2026] You have slain a rat!",
            "[Tue Jul 28 14:10:00 2026] You slash a bat for 40 points of damage.",
        ],
    );
    let fight = e.encounters.first().cloned().expect("a closed fight");
    assert!(fight.timeline_retained && !fight.timeline.is_empty());

    let mut e = engine();
    let n = 2_000;
    super::dispatch::TIMELINE_VISITS.with(|v| v.set(0));
    for _ in 0..n {
        e.push_encounter(fight.clone());
    }
    let visits = super::dispatch::TIMELINE_VISITS.with(|v| v.get());
    assert_eq!(
        visits,
        n - TIMELINE_ENCOUNTERS,
        "one visit per fight leaving"
    );

    let check = |e: &Engine| {
        let (old, recent) = e.encounters.split_at(n - TIMELINE_ENCOUNTERS);
        assert!(old
            .iter()
            .all(|f| !f.timeline_retained && f.timeline.is_empty()));
        assert!(recent
            .iter()
            .all(|f| f.timeline_retained && f.timeline.len() == fight.timeline.len()));
    };
    check(&e);

    // A checkpoint that kept more (a longer window when written) is swept
    // once when adopted.
    let mut wide = round_trip(&e);
    for f in &mut wide.encounters {
        *f = fight.clone();
    }
    let mut resumed = engine();
    resumed.adopt(wide);
    check(&resumed);
}

/// An engine whose spell file says Spirit of the Puma grants Puma Maw,
/// which is the whole basis on which a proc is told from a cast.
fn proc_engine() -> Engine {
    use norrlog_core::class::{CLASS_CANNOT_CAST, CLASS_COUNT};
    use norrlog_core::spell::Spell;
    let mut proc = Spell {
        id: 6908,
        name: "Puma Maw".into(),
        cast_time_ms: 0,
        recovery_ms: 0,
        recast_ms: 0,
        duration_formula: 0,
        duration_cap: 0,
        mana: 0,
        landed_on_you: None,
        landed_on_other: None,
        fades: None,
        class_levels: [CLASS_CANNOT_CAST; CLASS_COUNT],
        good_effect: 0,
        category_id: 3,
        timer: 0,
        is_charm: false,
        restricted_to: None,
        linked: Vec::new(),
        procs: Vec::new(),
    };
    let mut buff = proc.clone();
    buff.id = 6906;
    buff.name = "Spirit of the Puma".into();
    buff.procs = vec![norrlog_core::spell::ProcGrant {
        spell: 6908,
        on_melee: true,
    }];
    proc.procs = Vec::new();
    let mut m = std::collections::HashMap::new();
    m.insert(buff.id, buff);
    m.insert(proc.id, proc);
    Engine::new("Tharn".to_string(), SpellDb::from_spells(m))
}

/// Dump one fight from a real log as JSON, so the chart can be looked at
/// against data nobody invented.
///
/// The fixtures above prove the axis and the sides; only a real fight
/// shows whether the thing is *readable* — and the two cases look nothing
/// alike, which is why `NORRLOG_PICK` exists. Solo, "you + pet + group" is
/// you, and the first version drew that line exactly underneath your own
/// where it could not be seen. Grouped, four lines have to stay apart.
///
///     NORRLOG_SLICE=/path/to/slice.log cargo test -p norrlogd \
///         dump_a_real_fight -- --ignored --nocapture
///
/// `NORRLOG_PICK=group` picks the fight with the most damage from somebody
/// else instead of the one where you did the most.
#[test]
#[ignore]
fn dump_a_real_fight() {
    let path = std::env::var("NORRLOG_SLICE")
        .expect("NORRLOG_SLICE=/path/to/slice.log — a slice of a real log to read");
    let text = std::fs::read_to_string(&path).expect("the slice");
    let mut e = engine();
    for l in text.lines() {
        e.push_line(l);
    }
    let best = e
        .encounters()
        .iter()
        .chain(e.tracker.current())
        .max_by_key(|x| {
            if std::env::var("NORRLOG_PICK").as_deref() == Ok("group") {
                x.actors
                    .iter()
                    .filter(|(k, st)| {
                        k.as_str() != "you" && !st.is_yours() && !st.summoned && !st.damaged_by_you
                    })
                    .map(|(_, st)| st.damage_done)
                    .sum::<u64>()
            } else {
                x.actors.get("you").map(|s| s.damage_done).unwrap_or(0)
            }
        })
        .expect("a fight");
    let s = e.summarise(best, true);
    println!(
        "@@{}@@",
        serde_json::json!({
            "summary": s,
            "marks": best.marks,
            "start": best.start,
            "end": best.end,
        })
    );
}

/// The DPS-over-time series: one number per second, on the fight's axis,
/// with each side on its own line.
///
/// The two properties worth pinning are the axis and the sides. A curve
/// whose index does not mean "seconds since the fight started" cannot be
/// read against the timeline under it, and a second nobody acted in has
/// to be a zero rather than a missing entry -- otherwise a lull is drawn
/// as a straight line between the peaks either side of it, which is the
/// opposite of what happened.
#[test]
fn the_tick_series_puts_each_side_on_the_fights_own_seconds() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a giant for 300 points of damage.",
            // Second 1 is deliberately empty: nothing at 14:00:01.
            "[Tue Jul 28 14:00:02 2026] A giant hits YOU for 90 points of damage.",
            "[Tue Jul 28 14:00:03 2026] Grix slashes a giant for 40 points of damage.",
            "[Tue Jul 28 14:00:04 2026] You slash a giant for 100 points of damage.",
        ],
    );
    let enc = e.tracker.current().expect("a fight");
    let t = e.summarise(enc, true).tick_series;
    assert!(t.retained);

    // Five seconds, 0 through 4, and every line is that long.
    assert_eq!(t.you.len(), 5, "the axis is the fight, not the last swing");
    assert_eq!(t.you.len(), t.incoming.len());
    assert_eq!(t.you.len(), t.allies.len());
    assert_eq!(t.you.len(), t.pets.len());

    assert_eq!(
        t.you,
        vec![300, 0, 0, 0, 100],
        "your damage is not on the fight's seconds"
    );
    // The empty second is a zero, not a hole.
    assert_eq!(t.you[1], 0);
    assert_eq!(
        t.incoming,
        vec![0, 0, 90, 0, 0],
        "what landed on you is misplaced"
    );
    assert_eq!(
        t.allies,
        vec![0, 0, 0, 40, 0],
        "another player is not on the ally line"
    );
    // The giant is an enemy -- you hit it -- so its output is on the
    // incoming line only for the part that reached you, and nowhere else.
    assert_eq!(t.pets.iter().sum::<u32>(), 0, "no pets in this fight");
    assert_eq!(
        t.allies.iter().sum::<u32>(),
        40,
        "the giant's damage leaked onto the ally line"
    );

    // And the axis agrees with the totals the card shows.
    let s = e.summarise(enc, true);
    assert_eq!(t.you.iter().map(|v| *v as u64).sum::<u64>(), s.your_damage);
}

/// A session roll-up draws no curve, and says so rather than drawing a
/// flat one.
///
/// `merge_from` spans the gaps between pulls, so an evening's best burn
/// and an hour of standing in the bank share one axis. The buckets are
/// indexed from `start`, which the merge moves.
#[test]
fn a_merged_view_keeps_no_tick_series() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a giant for 300 points of damage.",
            "[Tue Jul 28 14:00:04 2026] You slash a giant for 100 points of damage.",
        ],
    );
    let (s, _fights, _combat) = e.session_summary(false);
    assert!(
        !s.tick_series.retained,
        "a session drew a curve across its own gaps"
    );
    assert!(s.tick_series.you.is_empty());
}

/// The outgoing breakdown's DPS, at both levels, against the one figure
/// it has to agree with.
///
/// The property is not "the arithmetic is right" -- it is that the parts
/// reconcile with the whole. `your_dps` is already on the card, and a
/// breakdown whose groups sum to something else is worse than no
/// breakdown: it makes the reader distrust both numbers and gives them
/// no way to tell which one is lying. It holds because both sides divide
/// by `enc.duration()`, and this is what stops somebody "improving" the
/// denominator to time-on-target for one of them.
#[test]
fn the_outgoing_groups_dps_adds_up_to_your_dps() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            // Ten seconds, so the division is a number that can be read.
            "[Tue Jul 28 14:00:00 2026] You slash a giant for 300 points of damage.",
            "[Tue Jul 28 14:00:05 2026] You kick a giant for 200 points of damage.",
            "[Tue Jul 28 14:00:05 2026] You hit a giant for 500 points of prismatic damage by Inferno Shock.",
            "[Tue Jul 28 14:00:10 2026] You slash a giant for 300 points of damage.",
        ],
    );
    // The live fight: nothing has ended it, and a breakdown is read
    // mid-pull as often as after one.
    let enc = e.tracker.current().expect("a fight");
    let s = e.summarise(enc, true);
    assert_eq!(s.duration, 10, "the fixture's length is the denominator");
    assert_eq!(s.your_damage, 1300);

    let melee = s
        .outgoing_groups
        .iter()
        .find(|g| g.group == "Melee")
        .expect("melee");
    let spell = s
        .outgoing_groups
        .iter()
        .find(|g| g.group == "Spell")
        .expect("spell");
    assert_eq!(melee.damage, 800);
    assert_eq!(spell.damage, 500);
    assert!(
        (melee.dps - 80.0).abs() < 1e-9,
        "melee dps was {}",
        melee.dps
    );
    assert!(
        (spell.dps - 50.0).abs() < 1e-9,
        "spell dps was {}",
        spell.dps
    );

    // The whole point: the groups reconcile with the headline.
    let summed: f64 = s.outgoing_groups.iter().map(|g| g.dps).sum();
    assert!(
        (summed - s.your_dps).abs() < 1e-9,
        "the groups sum to {summed} and the card says {}",
        s.your_dps
    );

    // And each group's abilities reconcile with their group -- which is
    // what makes "per melee type" a breakdown rather than a second,
    // differently-scaled list. Slash was swung twice and kick once, so
    // the two rows are distinguishable.
    for g in &s.outgoing_groups {
        let inner: f64 = g.abilities.iter().map(|a| a.dps).sum();
        assert!(
            (inner - g.dps).abs() < 1e-9,
            "{} splits into {inner}, not {}",
            g.group,
            g.dps
        );
    }
    let slash = melee
        .abilities
        .iter()
        .find(|a| a.name.contains("lash"))
        .expect("slash");
    let kick = melee
        .abilities
        .iter()
        .find(|a| a.name.contains("ick"))
        .expect("kick");
    assert!(
        (slash.dps - 60.0).abs() < 1e-9,
        "slash dps was {}",
        slash.dps
    );
    assert!((kick.dps - 20.0).abs() < 1e-9, "kick dps was {}", kick.dps);
}

/// The whole pipeline: a proc's cast line counts, an ordinary cast does
/// not, an area proc's damage lines add damage without adding procs, and a
/// worn item's own line needs no spell data at all.
#[test]
fn procs_are_counted_from_cast_lines_and_rated_by_combat_time() {
    let mut e = proc_engine();
    feed(
        &mut e,
        &[
            // One unbroken twenty-second fight: swings closer together
            // than the idle timeout, so combat time is a known quantity.
            "[Tue Jul 28 14:00:00 2026] You slash a giant for 500 points of damage.",
            "[Tue Jul 28 14:00:00 2026] You begin casting Puma Maw II.",
            // One proc, two creatures caught by it.
            "[Tue Jul 28 14:00:00 2026] You hit a giant for 154 points of prismatic damage by Puma Maw.",
            "[Tue Jul 28 14:00:00 2026] You hit a rat for 154 points of prismatic damage by Puma Maw.",
            "[Tue Jul 28 14:00:05 2026] You begin casting Puma Maw II.",
            // Not a proc: nothing in the spell file grants it.
            "[Tue Jul 28 14:00:08 2026] You begin casting Inferno Shock VI.",
            "[Tue Jul 28 14:00:10 2026] You slash a giant for 500 points of damage.",
            "[Tue Jul 28 14:00:15 2026] Your Platinum Armband (Exaltation) flickers with a pale light.",
            "[Tue Jul 28 14:00:20 2026] You slash a giant for 500 points of damage.",
        ],
    );

    let r = e.proc_report();
    assert!(r.have_spell_data);
    let puma = r
        .rows
        .iter()
        .find(|p| p.name == "Puma Maw")
        .expect("the proc");
    assert_eq!(puma.count, 2, "two cast lines, two procs");
    assert_eq!(puma.hits, 2, "both creatures the first one caught");
    assert_eq!(puma.damage, 308);
    assert_eq!(puma.sources, vec!["Spirit of the Puma"]);

    let band = r
        .rows
        .iter()
        .find(|p| p.sources == vec!["Platinum Armband"])
        .expect("the item proc");
    assert_eq!(band.name, "Exaltation");
    assert_eq!(band.count, 1);

    assert!(
        !r.rows.iter().any(|p| p.name.contains("Inferno")),
        "a spell you cast is not a proc"
    );
    assert_eq!(r.total, 3);
    // Twenty seconds of fighting: three procs is nine a minute.
    assert_eq!(r.combat_seconds, 20);
    assert!((r.per_minute - 9.0).abs() < 0.01, "got {}", r.per_minute);
}

/// With no spell file the weapon procs simply cannot be identified, and
/// the report has to say so rather than let item procs read as the total.
#[test]
fn without_a_spell_file_only_item_procs_are_claimed() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You begin casting Puma Maw II.",
            "[Tue Jul 28 14:00:50 2026] Your Platinum Armband (Exaltation) flickers with a pale light.",
        ],
    );
    let r = e.proc_report();
    assert!(!r.have_spell_data, "and the UI warns on this");
    assert_eq!(r.rows.len(), 1);
    assert_eq!(r.rows[0].name, "Exaltation");
}

#[test]
fn snapshot_reports_live_encounter_and_meter() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a lesser mummy for 100 points of damage.",
            "[Tue Jul 28 14:00:10 2026] A lesser mummy hits YOU for 20 points of damage.",
        ],
    );
    let s = e.snapshot(10);
    assert_eq!(s.player, "Tharn");
    let cur = s.current.expect("an encounter should be open");
    assert_eq!(cur.total_damage, 120);
    assert_eq!(cur.your_damage, 100);
    assert_eq!(cur.meter.len(), 2);
    assert_eq!(cur.meter[0].name, "Tharn");
    assert!(cur.meter[0].is_you);
    assert!((cur.meter[0].share - 100.0 / 120.0).abs() < 1e-9);
    // The mummy is an enemy because we damaged it.
    assert!(cur.meter.iter().any(|r| r.is_enemy && !r.is_you));
}

/// Headline totals must move during a fight, not only once it closes.
#[test]
fn totals_include_the_fight_in_progress() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a giant for 500 points of damage.",
            "[Tue Jul 28 14:00:01 2026] A giant hits YOU for 90 points of damage.",
            "[Tue Jul 28 14:00:02 2026] You healed Tharn for 40 hit points by Healing Water.",
        ],
    );
    let s = e.snapshot(5);
    assert!(s.current.is_some(), "fight should still be open");
    assert_eq!(s.totals.your_damage, 500, "in-progress damage must count");
    assert_eq!(s.totals.your_damage_taken, 90);
    assert_eq!(s.totals.your_healing, 40);
    assert_eq!(s.totals.encounters, 1, "the open fight counts as one");
}

/// ...and must not be double counted once it closes.
#[test]
fn in_progress_totals_are_not_double_counted_on_close() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a giant for 500 points of damage.",
            // Long gap closes the fight and opens a new one.
            "[Tue Jul 28 15:00:00 2026] You slash a rat for 7 points of damage.",
        ],
    );
    let s = e.snapshot(5);
    assert_eq!(
        s.totals.your_damage, 507,
        "closed 500 + open 7, counted once each"
    );
    assert_eq!(s.totals.encounters, 2);
}

#[test]
fn completed_encounters_feed_totals() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a lesser mummy for 100 points of damage.",
            "[Tue Jul 28 14:00:01 2026] You have slain a lesser mummy!",
            "[Tue Jul 28 14:00:02 2026] You receive 1 platinum from the corpse.",
            // Long gap closes the encounter.
            "[Tue Jul 28 14:30:00 2026] You slash a rat for 5 points of damage.",
        ],
    );
    let s = e.snapshot(10);
    // One closed fight plus the one still open.
    assert_eq!(s.totals.encounters, 2);
    assert_eq!(s.totals.your_damage, 105, "100 closed + 5 in progress");
    assert_eq!(s.totals.kills, 1);
    assert_eq!(s.totals.coin_copper, 1000);
    // `recent` lists only completed fights; the open one is `current`.
    assert_eq!(s.recent.len(), 1);
    assert_eq!(s.recent[0].title, "a lesser mummy");
    assert!(s.current.is_some());
}

/// A database with one charm song and one mez song that share a landing
/// phrase — the exact ambiguity the real data contains — plus a pair of
/// body-restricted spells for the bestiary.
fn charm_db() -> SpellDb {
    use norrlog_core::class::{CLASS_CANNOT_CAST, CLASS_COUNT};
    use norrlog_core::spell::Spell;
    let mk = |id: u32, name: &str, is_charm: bool| Spell {
        id,
        name: name.into(),
        cast_time_ms: 0,
        recovery_ms: 0,
        recast_ms: 0,
        duration_formula: 0,
        duration_cap: 0,
        mana: 0,
        landed_on_you: None,
        landed_on_other: Some("'s eyes glaze over.".into()),
        fades: None,
        class_levels: [CLASS_CANNOT_CAST; CLASS_COUNT],
        good_effect: 0,
        category_id: 0,
        timer: 0,
        is_charm,
        restricted_to: None,
        linked: Vec::new(),
        procs: Vec::new(),
    };
    let restricted = |id: u32, name: &str, to: CreatureKind| Spell {
        restricted_to: Some(to),
        ..mk(id, name, false)
    };
    let mut m = std::collections::HashMap::new();
    m.insert(1, mk(1, "Solon's Bewitching Bravura", true));
    m.insert(2, mk(2, "Crission's Pixie Strike", false));
    m.insert(3, restricted(3, "Expel Undead", CreatureKind::Undead));
    // Two ranks of one spell, as the real file holds them: the log names
    // neither rank, so both have to agree before anything is claimed.
    m.insert(4, restricted(4, "Dismiss Summoned", CreatureKind::Summoned));
    m.insert(
        5,
        restricted(5, "Dismiss Summoned Rk. II", CreatureKind::Summoned),
    );
    // A name shared by a restricted spell and an unrestricted one, which
    // must therefore prove nothing.
    m.insert(6, restricted(6, "Ambiguous Word", CreatureKind::Undead));
    m.insert(7, mk(7, "Ambiguous Word", false));
    SpellDb::from_spells(m)
}

/// A Warrior's stance lasts days by the spell file. When the character
/// switches to Shaman (the class channel says so) it must go, and a
/// camp must not count down what a buff has left.
#[test]
fn a_class_switch_clears_buffs_and_a_camp_pauses_them() {
    use norrlog_core::class::{CLASS_CANNOT_CAST, CLASS_COUNT};
    use norrlog_core::spell::Spell;
    let mk = |id: u32, name: &str, lands: &str, cap: u32| Spell {
        id,
        name: name.into(),
        cast_time_ms: 0,
        recovery_ms: 0,
        recast_ms: 0,
        duration_formula: 3,
        duration_cap: cap,
        mana: 0,
        landed_on_you: Some(lands.into()),
        landed_on_other: None,
        fades: None,
        class_levels: [CLASS_CANNOT_CAST; CLASS_COUNT],
        good_effect: 1,
        category_id: 0,
        timer: 0,
        is_charm: false,
        restricted_to: None,
        linked: Vec::new(),
        procs: Vec::new(),
    };
    let mut m = std::collections::HashMap::new();
    // Formula 50, as the real stance has: the spell file calls it
    // permanent.
    m.insert(
        1,
        Spell {
            duration_formula: 50,
            ..mk(
                1,
                "Defensive Proficiency I",
                "You stand ready for incoming attacks.",
                0,
            )
        },
    );
    m.insert(
        2,
        mk(
            2,
            "Granitebark Blessing",
            "Your skin takes on a granitebark blessing.",
            1000,
        ),
    );
    let mut e = Engine::with_game("Garrow".into(), SpellDb::from_spells(m), Game::EverQuest);
    let names = |e: &Engine| -> Vec<String> {
        e.snapshot(5).buffs.iter().map(|b| b.name.clone()).collect()
    };
    feed(
        &mut e,
        &[
            "[Tue Nov 10 17:00:00 2026] Welcome to EverQuest!",
            "[Tue Nov 10 17:00:01 2026] Channels: 1=General(378), 2=Warrior(23)",
            "[Tue Nov 10 17:05:38 2026] You stand ready for incoming attacks.",
        ],
    );
    assert_eq!(names(&e), ["Defensive Proficiency I"]);

    // Camped for two days; back as a Shaman, as the channel says.
    feed(
        &mut e,
        &[
            "[Tue Nov 10 17:10:00 2026] You slash a rat for 1 point of damage.",
            "[Thu Nov 12 17:54:30 2026] Welcome to EverQuest!",
        ],
    );
    assert_eq!(
        names(&e),
        ["Defensive Proficiency I"],
        "a camp keeps buffs, so the switch is what removes it"
    );
    feed(
        &mut e,
        &["[Thu Nov 12 17:54:31 2026] Channels: 1=General(378), 2=Shaman(42)"],
    );
    assert!(
        names(&e).is_empty(),
        "another class's buffs: {:?}",
        names(&e)
    );

    // A buff with time left keeps it across a night logged out.
    feed(
        &mut e,
        &[
            "[Thu Nov 12 18:00:00 2026] Your skin takes on a granitebark blessing.",
            "[Thu Nov 12 18:01:00 2026] You slash a rat for 1 point of damage.",
        ],
    );
    let left = |e: &Engine| e.snapshot(5).buffs[0].remaining.unwrap();
    let before = left(&e);
    feed(
        &mut e,
        &[
            "[Fri Nov 13 09:00:00 2026] Welcome to EverQuest!",
            "[Fri Nov 13 09:00:01 2026] Channels: 1=General(378), 2=Shaman(42)",
        ],
    );
    assert!(
        (left(&e) - before).abs() <= 1,
        "{} left before the camp, {} after",
        before,
        left(&e)
    );
}

/// Two ranks under one landing phrase, as the real file has them: VI is
/// instant, XII a 36 s dot. Casting VI once drew a 36 s bar named after
/// a rank never cast, and which one depended on HashMap order.
fn harm_touch_db() -> SpellDb {
    use norrlog_core::class::{CLASS_CANNOT_CAST, CLASS_COUNT};
    use norrlog_core::spell::Spell;
    let mk = |id: u32, name: &str, formula: u32, cap: u32| Spell {
        id,
        name: name.into(),
        cast_time_ms: 0,
        recovery_ms: 0,
        recast_ms: 0,
        duration_formula: formula,
        duration_cap: cap,
        mana: 0,
        landed_on_you: None,
        landed_on_other: Some(" writhes in the grip of agony.".into()),
        fades: None,
        class_levels: [CLASS_CANNOT_CAST; CLASS_COUNT],
        good_effect: 0,
        category_id: 0,
        timer: 0,
        is_charm: false,
        restricted_to: None,
        linked: Vec::new(),
        procs: Vec::new(),
    };
    let mut m = std::collections::HashMap::new();
    m.insert(10, mk(10, "Harm Touch VI", 0, 0));
    m.insert(20, mk(20, "Harm Touch XII", 3, 6));
    m.insert(30, mk(30, "Harm Touch XXXIII", 3, 6));
    SpellDb::from_spells(m)
}

/// Three rogue AAs that land with one line. Yours is named by "You
/// activate", another rogue's by "Xeker activates", which is what blocks
/// yours when theirs is the higher rank.
fn thief_db() -> SpellDb {
    use norrlog_core::class::{CLASS_CANNOT_CAST, CLASS_COUNT};
    use norrlog_core::spell::Spell;
    let mk = |id: u32, name: &str| Spell {
        id,
        name: name.into(),
        cast_time_ms: 0,
        recovery_ms: 0,
        recast_ms: 0,
        duration_formula: 3,
        duration_cap: 10,
        mana: 0,
        landed_on_you: Some("You begin to see the weaknesses in your opponents.".into()),
        landed_on_other: Some("'s eyes gleam.".into()),
        fades: Some("Your battle sense falters.".into()),
        class_levels: [CLASS_CANNOT_CAST; CLASS_COUNT],
        good_effect: 1,
        category_id: 0,
        timer: 0,
        is_charm: false,
        restricted_to: None,
        linked: Vec::new(),
        procs: Vec::new(),
    };
    let mut m = std::collections::HashMap::new();
    for (id, name) in [
        (8001, "Thief's Eyes"),
        (40294, "Thief's Vision"),
        (65359, "Thief's Sight Rk. III"),
    ] {
        m.insert(id, mk(id, name));
    }
    SpellDb::from_spells(m)
}

/// A backstab that assassinates is counted with its damage, on the rogue
/// panel and on the meter, and is not listed as an extra attack.
#[test]
fn assassinates_are_counted_with_their_damage() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Dec 01 17:20:00 2026] You have entered The Plane of Knowledge.",
            "[Tue Dec 01 17:20:01 2026] [130 Rogue] Tharn (Wood Elf)",
            "[Tue Dec 01 17:20:10 2026] You backstab a chance consortium member for 1000 points of damage.",
            "[Tue Dec 01 17:20:11 2026] You backstab a chance consortium member for 5000 points of damage. (Lucky Critical Assassinate)",
            "[Tue Dec 01 17:20:12 2026] You backstab a chance consortium member for 3000 points of damage. (Assassinate)",
            "[Tue Dec 01 17:20:13 2026] You pierce a chance consortium member for 500 points of damage. (Flurry)",
        ],
    );
    let panel = e.snapshot(5).class_panel.expect("the rogue panel");
    let b = panel.backstab.expect("backstab's share");
    assert_eq!(b.hits, 3);
    assert_eq!(b.finishers, vec![("Assassinate".to_string(), 2, 8000)]);
    let enc = e.tracker.current().expect("the fight");
    let row = e
        .summarise(enc, true)
        .meter
        .into_iter()
        .find(|r| r.is_you)
        .unwrap();
    assert_eq!(row.finishers, vec![("Assassinate".to_string(), 2, 8000)]);
    assert!(
        row.swings_by_flag.iter().all(|(f, _)| f != "Assassinate"),
        "{:?}",
        row.swings_by_flag
    );
    assert!(row.swings_by_flag.iter().any(|(f, _)| f == "Flurry"));
}

/// The bard epic, as the spell file has it.
fn epic_db() -> SpellDb {
    use norrlog_core::class::{CLASS_CANNOT_CAST, CLASS_COUNT};
    use norrlog_core::spell::Spell;
    let vesagran = Spell {
        id: 6271,
        name: "Spirit of Vesagran".into(),
        cast_time_ms: 0,
        recovery_ms: 0,
        recast_ms: 0,
        duration_formula: 8,
        duration_cap: 10,
        mana: 0,
        landed_on_you: Some("You are filled with the spirit of Vesagran.".into()),
        landed_on_other: Some(" is filled with the spirit of Vesagran.".into()),
        fades: Some("The draconic spirit fades.".into()),
        class_levels: [CLASS_CANNOT_CAST; CLASS_COUNT],
        good_effect: 1,
        category_id: 0,
        timer: 0,
        is_charm: false,
        restricted_to: None,
        linked: Vec::new(),
        procs: Vec::new(),
    };
    SpellDb::from_spells([(6271, vesagran)].into())
}

/// A bard's epic on you is timed on every class panel, and when it has
/// worn off the panel says when that bard can click it again.
#[test]
fn the_bard_epic_is_timed_and_its_next_click_foreseen() {
    let mut e = Engine::new("Tharn".to_string(), epic_db());
    feed(
        &mut e,
        &[
            "[Thu Nov 26 18:27:00 2026] You have entered The Plane of Knowledge.",
            "[Thu Nov 26 18:27:01 2026] [130 Rogue] Tharn (Wood Elf)",
            "[Thu Nov 26 18:27:48 2026] Orrin begins casting Spirit of Vesagran.",
            "[Thu Nov 26 18:27:50 2026] You are filled with the spirit of Vesagran.",
        ],
    );
    let panel = e.snapshot(5).class_panel.expect("the rogue panel");
    let bard = &panel.external[0];
    assert_eq!(bard.label, "Bard epic");
    assert!(bard.up);
    assert_eq!(bard.caster.as_deref(), Some("Orrin"));
    assert_eq!(bard.next_in, Some(178));
    assert!(!panel.external[1].up, "no shaman");
    assert_eq!(panel.external[1].next_in, None);

    feed(
        &mut e,
        &[
            "[Thu Nov 26 18:29:53 2026] The draconic spirit fades.",
            "[Thu Nov 26 18:30:00 2026] You have entered The Plane of Knowledge.",
        ],
    );
    let bard = &e.snapshot(5).class_panel.unwrap().external[0];
    assert!(!bard.up);
    assert_eq!(bard.next_in, Some(48), "180 s after the cast");
}

/// An AA's recast from eqdb times its first use on the panel, for the
/// class it was given for, from before or after that class is known.
#[test]
fn an_aa_recast_from_outside_times_its_first_use() {
    use norrlog_core::class::Class;
    let mut e = Engine::new("Tharn".to_string(), epic_db());
    e.set_aa_recasts(Class::Rogue, [("Twisted Shank".to_string(), 90)].into());
    e.set_aa_recasts(Class::Monk, [("Twisted Shank".to_string(), 5)].into());
    feed(
        &mut e,
        &[
            "[Thu Nov 26 18:27:00 2026] You have entered The Plane of Knowledge.",
            "[Thu Nov 26 18:27:01 2026] [130 Rogue] Tharn (Wood Elf)",
            "[Thu Nov 26 18:27:10 2026] You activate Twisted Shank.",
        ],
    );
    assert_eq!(e.played_class(), Some(Class::Rogue));
    let panel = e.snapshot(5).class_panel.expect("the rogue panel");
    let shank = panel
        .cooldowns
        .iter()
        .find(|c| c.state.name.starts_with("Twisted Shank"))
        .expect("a Twisted Shank row");
    assert_eq!(shank.state.recast, Some(90), "the rogue's, not the monk's");
    // Given while the class is played: the next use takes it.
    e.set_aa_recasts(Class::Rogue, [("Twisted Shank".to_string(), 60)].into());
    feed(
        &mut e,
        &["[Thu Nov 26 18:30:00 2026] You activate Twisted Shank."],
    );
    let panel = e.snapshot(5).class_panel.unwrap();
    let shank = panel
        .cooldowns
        .iter()
        .find(|c| c.state.name.starts_with("Twisted Shank"))
        .unwrap();
    assert_eq!(shank.state.recast, Some(60));
}

/// A class with no module of its own still gets the epics, once one has
/// been seen; until then there is no panel at all.
#[test]
fn a_class_without_a_module_gets_the_epics_alone() {
    let mut e = Engine::new("Tharn".to_string(), epic_db());
    feed(
        &mut e,
        &[
            "[Thu Nov 26 18:27:00 2026] You have entered The Plane of Knowledge.",
            "[Thu Nov 26 18:27:01 2026] [130 Warrior] Tharn (Ogre)",
        ],
    );
    assert!(e.snapshot(5).class_panel.is_none());
    feed(
        &mut e,
        &["[Thu Nov 26 18:27:50 2026] You are filled with the spirit of Vesagran."],
    );
    let panel = e.snapshot(5).class_panel.expect("the epics alone");
    assert_eq!(panel.class, "Warrior");
    assert!(panel.cooldowns.is_empty());
    assert!(panel.external[0].up);
    assert_eq!(panel.external[0].caster, None);
    assert_eq!(panel.external[0].next_in, Some(180));
}

fn thief_buffs(who: &str, ability: &str) -> Vec<String> {
    let mut e = Engine::new("Tharn".to_string(), thief_db());
    feed(
        &mut e,
        &[
            "[Sat Nov 28 20:21:30 2026] You have entered The Plane of Knowledge.",
            &format!("[Sat Nov 28 20:21:37 2026] {who} {ability}."),
            "[Sat Nov 28 20:21:37 2026] You begin to see the weaknesses in your opponents.",
        ],
    );
    e.resolver
        .active_buffs(e.now())
        .into_iter()
        .map(|b| b.name)
        .collect()
}

/// A marked class reaches the meter row, in any case of the name, and
/// nobody else's row picks it up.
#[test]
fn a_marked_class_is_on_the_meter() {
    let mut e = engine();
    e.actor_classes
        .insert("xeker".into(), norrlog_core::class::Class::Rogue);
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered West Commonlands.",
            "[Tue Jul 28 14:00:01 2026] Xeker hits a giant spider for 40 points of damage.",
            "[Tue Jul 28 14:00:02 2026] Orrin hits a giant spider for 30 points of damage.",
        ],
    );
    let enc = e.tracker.current().expect("a fight");
    let meter = e.meter_for(enc);
    let class = |n: &str| {
        meter
            .iter()
            .find(|r| r.name == n)
            .unwrap_or_else(|| panic!("{n} on the meter"))
            .class
            .clone()
    };
    assert_eq!(class("Xeker").as_deref(), Some("Rogue"));
    assert_eq!(class("Orrin"), None);
}

#[test]
fn your_thiefs_vision_is_named_by_your_activation() {
    assert_eq!(
        thief_buffs("You", "activate Thief's Vision"),
        ["Thief's Vision"]
    );
}

/// What died in your fights since a time: what a Hunter objective is
/// ticked from between achievement dumps.
#[test]
fn killed_since_names_what_died_after_the_dump() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered The Eastern Wastes.",
            "[Tue Jul 28 14:00:10 2026] You hit Bolman for 500 points of damage.",
            "[Tue Jul 28 14:00:12 2026] You have slain Bolman!",
            "[Tue Jul 28 15:00:10 2026] You hit Sofia the Quiet for 500 points of damage.",
            "[Tue Jul 28 15:00:12 2026] You have slain Sofia the Quiet!",
            "[Tue Jul 28 15:00:20 2026] You hit a snow orc for 5 points of damage.",
        ],
    );
    let at = |line: &str| {
        norrlog_core::parser::Parser::new("Tharn")
            .parse_line(line)
            .unwrap()
            .timestamp
    };
    let since = e.killed_since(at("[Tue Jul 28 14:30:00 2026] x"));
    assert!(since.contains("sofia the quiet"), "{since:?}");
    assert!(!since.contains("bolman"), "before the dump");
}

/// Thief's Sight is the same line as Thief's Vision: one chip, named
/// by whichever is up.
#[test]
fn the_thiefs_vision_chip_shows_another_rogues_sight() {
    let mut e = Engine::new("Tharn".to_string(), thief_db());
    feed(
        &mut e,
        &[
            "[Sat Nov 28 20:21:30 2026] You have entered The Plane of Knowledge.",
            "[Sat Nov 28 20:21:31 2026] [130 Rogue] Tharn (Wood Elf)",
            "[Sat Nov 28 20:21:37 2026] Xeker activates Thief's Sight Rk. III.",
            "[Sat Nov 28 20:21:37 2026] You begin to see the weaknesses in your opponents.",
        ],
    );
    let panel = e.snapshot(5).class_panel.expect("the rogue panel");
    let thief: Vec<_> = panel
        .buffs
        .iter()
        .filter(|b| b.name.starts_with("Thief's"))
        .collect();
    assert_eq!(thief.len(), 1, "{thief:?}");
    assert_eq!(thief[0].name, "Thief's Sight");
    assert_eq!(thief[0].buff.as_deref(), Some("Thief's Sight Rk. III"));
    assert!(panel.slots.is_empty(), "the timers show the discs running");
}

#[test]
fn another_rogues_thiefs_sight_is_named_by_theirs() {
    assert_eq!(
        thief_buffs("Xeker", "activates Thief's Sight Rk. III"),
        ["Thief's Sight Rk. III"]
    );
}

fn harm_touch_effects(cast: &str) -> Vec<String> {
    let mut e = Engine::new("Mirela".to_string(), harm_touch_db());
    feed(
        &mut e,
        &[
            "[Sun Sep 13 14:59:40 2026] You have entered The Estate of Unrest.",
            &format!("[Sun Sep 13 14:59:52 2026] You begin casting {cast}."),
            &format!("[Sun Sep 13 14:59:52 2026] You hit reclusive ghoul magus for 443 points of unresistable damage by {cast}."),
            "[Sun Sep 13 14:59:52 2026] Reclusive ghoul magus writhes in the grip of agony.",
        ],
    );
    e.tracker
        .current()
        .map(|enc| enc.effects.iter().map(|f| f.spell.clone()).collect())
        .unwrap_or_default()
}

#[test]
fn an_instant_rank_draws_no_span_however_long_its_siblings_last() {
    assert!(harm_touch_effects("Harm Touch VI").is_empty());
}

#[test]
fn a_timed_rank_is_named_as_the_rank_cast() {
    for _ in 0..4 {
        assert_eq!(harm_touch_effects("Harm Touch XII"), ["Harm Touch XII"]);
    }
}

/// The body type of the 43 creatures this finds in the shipped logs comes
/// entirely from lines like these: the game refuses to cast Expel Undead at
/// anything that is not undead, so one landing is its own proof.
#[test]
fn a_body_restricted_spell_names_what_it_hit() {
    let mut e = Engine::new("Tharn".to_string(), charm_db());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered West Commonlands.",
            "[Tue Jul 28 14:00:01 2026] You hit a wan ghoul knight for 319 points of magic damage by Expel Undead.",
            // An ordinary sword swing says nothing about a body.
            "[Tue Jul 28 14:00:02 2026] You slash a giant spider for 10 points of damage.",
        ],
    );
    let npcs = e.bestiary_report().npcs;
    let ghoul = npcs
        .iter()
        .find(|n| n.identity().eq_ignore_ascii_case("wan ghoul knight"))
        .expect("the ghoul was damaged, so it is in the bestiary");
    assert_eq!(ghoul.kind, Some(CreatureKind::Undead));
    let spider = npcs
        .iter()
        .find(|n| n.identity().eq_ignore_ascii_case("giant spider"))
        .expect("the spider too");
    assert_eq!(spider.kind, None, "nothing here proved anything about it");
}

/// Someone else's cast is the game's verdict just as much as your own, and
/// a log carries a group's spells as well as yours.
#[test]
fn another_caster_proves_it_just_as_well() {
    let mut e = Engine::new("Tharn".to_string(), charm_db());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered West Commonlands.",
            "[Tue Jul 28 14:00:01 2026] Xeker hit a dar ghoul knight for 40 points of magic damage by Expel Undead.",
        ],
    );
    let npcs = e.bestiary_report().npcs;
    let ghoul = npcs
        .iter()
        .find(|n| n.identity().eq_ignore_ascii_case("dar ghoul knight"))
        .expect("in the bestiary");
    assert_eq!(ghoul.kind, Some(CreatureKind::Undead));
}

/// A log names a spell without its rank, and ranks are separate rows. Every
/// candidate must agree, or the line proves nothing about which was cast.
#[test]
fn a_name_shared_with_an_unrestricted_spell_proves_nothing() {
    let mut e = Engine::new("Tharn".to_string(), charm_db());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered West Commonlands.",
            // Every rank of this one is summoned-only, so it counts.
            "[Tue Jul 28 14:00:01 2026] You hit an air elemental for 30 points of magic damage by Dismiss Summoned.",
            // This name belongs to both a restricted spell and a plain one.
            "[Tue Jul 28 14:00:02 2026] You hit a hill giant for 30 points of magic damage by Ambiguous Word.",
        ],
    );
    let npcs = e.bestiary_report().npcs;
    let elemental = npcs
        .iter()
        .find(|n| n.identity().eq_ignore_ascii_case("air elemental"))
        .expect("in the bestiary");
    assert_eq!(elemental.kind, Some(CreatureKind::Summoned));
    let giant = npcs
        .iter()
        .find(|n| n.identity().eq_ignore_ascii_case("hill giant"))
        .expect("in the bestiary");
    assert_eq!(giant.kind, None, "the cast spell cannot be identified");
}

/// A charmed pet only says "Attacking X Master" when ordered to, which on
/// a real boss fight routinely never happens — 29.5k of pet damage went
/// uncredited on an Innoruuk kill because of it. The charm landing itself
/// has to be enough.
#[test]
fn a_charm_landing_credits_pet_damage_without_an_attack_order() {
    let mut e = Engine::new("Tharn".to_string(), charm_db());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash Innoruuk for 100 points of damage.",
            "[Tue Jul 28 14:00:01 2026] You begin singing Solon's Bewitching Bravura.",
            "[Tue Jul 28 14:00:03 2026] Innoruuk`s Chosen's eyes glaze over.",
            "[Tue Jul 28 14:00:05 2026] Innoruuk`s Chosen slashes Innoruuk for 500 points of damage.",
        ],
    );
    let cur = e.snapshot(5).current.expect("open encounter");
    let pet = cur
        .meter
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case("innoruuk`s chosen"))
        .expect("charmed pet should be in the meter");
    assert!(pet.is_pet, "charm landing alone must mark the pet");
    assert_eq!(pet.pet_damage, 500, "damage dealt while charmed");
}

/// The same phrase is used by mez songs. Reading one as a charm would hand
/// an enemy's damage to you the moment it broke.
#[test]
fn a_mez_sharing_the_charm_phrase_does_not_create_a_pet() {
    let mut e = Engine::new("Tharn".to_string(), charm_db());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash Innoruuk for 100 points of damage.",
            "[Tue Jul 28 14:00:01 2026] You begin singing Crission's Pixie Strike.",
            "[Tue Jul 28 14:00:03 2026] Innoruuk`s Chosen's eyes glaze over.",
            "[Tue Jul 28 14:00:05 2026] Innoruuk`s Chosen slashes YOU for 500 points of damage.",
        ],
    );
    let cur = e.snapshot(5).current.expect("open encounter");
    let mobs = cur
        .meter
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case("innoruuk`s chosen"))
        .expect("row exists");
    assert!(!mobs.is_pet, "a mez must not be read as a charm");
    assert_eq!(mobs.pet_damage, 0);
}

/// A resist that is not a charm must never reach the charm overlay, and a
/// charm resist must age out on its own rather than sitting there.
#[test]
fn the_charm_overlay_shows_only_charm_failures_and_forgets_them() {
    let mut e = Engine::new("Tharn".to_string(), charm_db());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash Innoruuk for 100 points of damage.",
            // A mez resisting is not a charm failure.
            "[Tue Jul 28 14:00:02 2026] Innoruuk resisted your Crission's Pixie Strike!",
            // A charm resisting is, and the rank suffix must not hide it.
            "[Tue Jul 28 14:00:04 2026] Innoruuk resisted your Solon's Bewitching Bravura V!",
        ],
    );
    let r = e.charm_report();
    assert_eq!(r.failures.len(), 1, "only the charm: {:?}", r.failures);
    assert_eq!(r.failures[0].kind, "resisted");
    assert_eq!(r.failures[0].target, "Innoruuk");

    // Long after the fight, the panel must be empty rather than showing a
    // stale resist as though it had just happened.
    feed(
        &mut e,
        &["[Tue Jul 28 16:00:00 2026] You slash a rat for 1 point of damage."],
    );
    assert!(
        e.charm_report().failures.is_empty(),
        "failures must age out"
    );
}

/// The UIs style charmed pets from `is_pet`; if the meter stops carrying
/// it, charm tracking silently vanishes from the display even though the
/// numbers underneath are still right.
#[test]
fn meter_marks_charmed_pets() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a fire giant for 100 points of damage.",
            "[Tue Jul 28 14:00:01 2026] An imp protector told you, 'Attacking a fire giant Master.'",
            "[Tue Jul 28 14:00:02 2026] An imp protector slashes a fire giant for 500 points of damage.",
        ],
    );
    let cur = e.snapshot(5).current.expect("open encounter");
    // Display names take the casing of whichever line first mentioned the
    // actor, so match case-insensitively.
    let imp = cur
        .meter
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case("an imp protector"))
        .expect("pet should appear in the meter");
    assert!(imp.is_pet, "charmed pet must be flagged for the UI");
    assert_eq!(imp.pet_damage, 500);
    assert!(!imp.is_you);

    // The fire giant dealt no damage but absorbed plenty, so it belongs in
    // the row set (the damage panel filters it out client-side, while the
    // damage-taken panel needs it).
    let giant = cur
        .meter
        .iter()
        .find(|r| r.name.to_lowercase().contains("fire giant"))
        .expect("a damage sponge still needs a row");
    assert_eq!(giant.damage, 0);
    assert_eq!(giant.damage_taken, 600);
    assert!(giant.is_enemy);
}

/// A charmed creature is an enemy by origin, but while charmed it must not
/// be styled as one — otherwise it reads as a hostile row on the meter.
#[test]
fn charmed_pet_is_not_also_marked_enemy() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            // The imp is hostile first, so `damaged_by_you` gets set.
            "[Tue Jul 28 14:00:00 2026] You slash an imp protector for 10 points of damage.",
            "[Tue Jul 28 14:00:01 2026] An imp protector told you, 'Attacking a rat Master.'",
            "[Tue Jul 28 14:00:02 2026] An imp protector slashes a rat for 50 points of damage.",
        ],
    );
    let cur = e.snapshot(5).current.expect("open encounter");
    let imp = cur
        .meter
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case("an imp protector"))
        .expect("pet row");
    assert!(imp.is_pet);
    assert!(
        !imp.is_enemy,
        "charm should override the enemy classification"
    );
}

#[test]
fn meter_carries_healing_and_damage_taken() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a giant for 100 points of damage.",
            "[Tue Jul 28 14:00:01 2026] A giant hits YOU for 400 points of damage.",
            "[Tue Jul 28 14:00:02 2026] You healed Tharn for 250 hit points by Healing Water.",
            "[Tue Jul 28 14:00:10 2026] You healed Tharn for 250 hit points by Healing Water.",
        ],
    );
    let cur = e.snapshot(5).current.expect("open encounter");
    assert_eq!(cur.your_damage_taken, 400);
    assert_eq!(cur.your_healing, 500);
    assert!(cur.your_hps > 0.0);

    let you = cur.meter.iter().find(|r| r.is_you).expect("your row");
    assert_eq!(you.healing, 500);
    assert_eq!(you.damage_taken, 400);
    assert_eq!(you.healing_received, 500);
    // Shares are per-metric, so each panel's bars are scaled correctly.
    assert!(
        (you.heal_share - 1.0).abs() < 1e-9,
        "you did all the healing"
    );
    // 500 damage was absorbed in total: 400 by you, 100 by the giant.
    assert!(
        (you.taken_share - 0.8).abs() < 1e-9,
        "expected 400/500, got {}",
        you.taken_share
    );

    let giant = cur
        .meter
        .iter()
        .find(|r| !r.is_you)
        .expect("the giant should have a row");
    assert_eq!(giant.damage_taken, 100);
    assert!((giant.taken_share - 0.2).abs() < 1e-9);
}

#[test]
fn totals_include_damage_taken() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage.",
            "[Tue Jul 28 14:00:01 2026] A rat hits YOU for 70 points of damage.",
            "[Tue Jul 28 15:00:00 2026] You slash a bat for 1 point of damage.",
        ],
    );
    assert_eq!(e.snapshot(5).totals.your_damage_taken, 70);
}

/// Corpses are looted after the fight ends. On a boss the gap can exceed
/// the encounter idle timeout, and such loot used to be dropped entirely —
/// a real Innoruuk kill lost an item picked up 22 seconds late.
/// A charmed pet or ally often lands the killing blow on a boss. Credit
/// must follow participation, or those kills vanish from lockouts and
/// experience attribution alike.
#[test]
fn a_kill_by_your_charmed_pet_still_counts() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Fri Jul 31 22:00:00 2026] You have entered The Plane of Hate - Solo.",
            "[Fri Jul 31 22:30:00 2026] You slash Innoruuk, the Prince of Hate for 500 points of damage.",
            // The game credits the pet, not you.
            "[Fri Jul 31 22:36:43 2026] Innoruuk, the Prince of Hate has been slain by Innoruuk`s Chosen!",
        ],
    );
    let r = e.lockout_report(1_785_280_000);
    let cell = r
        .cells
        .iter()
        .find(|c| c.boss == "Innoruuk" && c.difficulty == 0)
        .expect("Innoruuk row");
    assert!(
        cell.last_kill.is_some(),
        "a boss you fought counts even when the pet lands the blow"
    );
}

/// Dying is not killing something. A damage shield or thorns marks you as
/// damaged by you, which used to be enough for your own death to pass the
/// participation check and record you as a creature you had killed —
/// reaching npc_kills, the bestiary, and experience attribution.
#[test]
fn your_own_death_is_not_a_kill() {
    let mut e = engine();
    for line in [
        // The bestiary is keyed per zone, so it records nothing until one
        // is known.
        "[Tue Jul 28 11:59:59 2026] You have entered Nagafen's Lair.",
        "[Tue Jul 28 12:00:00 2026] A fire giant hits YOU for 100 points of damage.",
        "[Tue Jul 28 12:00:01 2026] A fire giant is pierced by YOUR thorns for 12 points of non-melee damage.",
        "[Tue Jul 28 12:00:02 2026] You have been slain by a fire giant!",
    ] {
        e.push_line(line);
    }
    assert!(
        !e.bestiary_report().npcs.iter().any(|c| c.name == "Tharn"),
        "the player is not a creature you killed: {:?}",
        e.bestiary_report()
            .npcs
            .iter()
            .map(|c| &c.name)
            .collect::<Vec<_>>()
    );
    // What killed you is still recorded, under both names it has: the
    // identity the article is folded out of, and the name the client
    // actually wrote.
    let npcs = e.bestiary_report().npcs;
    assert_eq!(
        npcs.iter().map(|c| c.identity()).collect::<Vec<_>>(),
        vec!["fire giant"],
        "the giant, and only the giant"
    );
    assert_eq!(npcs[0].name, "a fire giant", "as the death line spelt it");
    assert_eq!(npcs[0].deaths_to_it, 1);
    assert_eq!(npcs[0].kills, 0, "you did not kill it; it killed you");
}

/// A boss dying with no involvement from you must not clear your lockout.
#[test]
fn a_kill_you_had_no_part_in_does_not_count() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Fri Jul 31 22:00:00 2026] You have entered The Plane of Hate - Solo.",
            "[Fri Jul 31 22:30:00 2026] You slash a rat for 10 points of damage.",
            "[Fri Jul 31 22:30:05 2026] Lady Vox has been slain by a priest of Nagafen!",
        ],
    );
    let r = e.lockout_report(1_785_280_000);
    let cell = r.cells.iter().find(|c| c.boss == "Lady Vox").unwrap();
    assert!(cell.last_kill.is_none(), "you never touched it");
}

/// The list a client reads (`norrlog_api::EncounterBrief`) is a subset
/// of what the daemon sends; this is what keeps it one.
#[test]
fn an_encounter_summary_reads_as_the_api_list_row() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage.",
            "[Tue Jul 28 14:00:03 2026] You slash a rat for 12 points of damage.",
            "[Tue Jul 28 14:00:04 2026] You have slain a rat!",
            "[Tue Jul 28 14:00:05 2026] --You have looted a Rat Ear from a rat's corpse.--",
            "[Tue Jul 28 15:00:00 2026] You slash a bat for 10 points of damage.",
        ],
    );
    let enc = e.encounters().first().expect("a fight");
    let wire = serde_json::to_value(e.summarise(enc, false)).unwrap();
    let brief: norrlog_api::EncounterBrief =
        serde_json::from_value(wire).expect("decodes as the API type");
    assert_eq!(brief.title, "a rat");
    assert_eq!(brief.your_damage, 22);
    assert_eq!(brief.kills, 1);
    assert_eq!(brief.loot_count, 1);
}

/// The whole point of the session view: rates over time actually spent
/// fighting, not over an evening that was mostly walking.
#[test]
fn session_meter_rates_by_combat_time_not_wall_clock() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            // Two ten-second fights, five minutes apart.
            "[Tue Jul 28 14:00:00 2026] You slash a giant for 500 points of damage.",
            "[Tue Jul 28 14:00:10 2026] You slash a giant for 500 points of damage.",
            "[Tue Jul 28 14:00:11 2026] You have slain a giant!",
            "[Tue Jul 28 14:05:00 2026] You slash a rat for 500 points of damage.",
            "[Tue Jul 28 14:05:10 2026] You slash a rat for 500 points of damage.",
            "[Tue Jul 28 14:05:11 2026] You have slain a rat!",
            // A third line closes the second fight.
            "[Tue Jul 28 14:20:00 2026] You have entered Freeport.",
        ],
    );
    let (summary, fights, combat) = e.session_summary(false);
    assert_eq!(fights, 2);
    assert_eq!(summary.your_damage, 2000);
    // Roughly 11 seconds of fighting each, not the five minutes between.
    assert!(
        (20..=30).contains(&combat),
        "combat seconds should cover the fights only, got {combat}"
    );
    assert_eq!(summary.duration, combat);
    let expected = 2000.0 / combat as f64;
    assert!(
        (summary.your_dps - expected).abs() < 1.0,
        "dps {} should be near {expected}",
        summary.your_dps
    );
    // The meter rows must agree with the headline.
    let you = summary.meter.iter().find(|r| r.is_you).expect("your row");
    assert!((you.dps - summary.your_dps).abs() < 1.0);
}

/// Merging must add fights together rather than let the last one win.
#[test]
fn session_meter_sums_every_fight() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You slash a giant for 100 points of damage.",
            "[Tue Jul 28 14:00:01 2026] A giant hits YOU for 30 points of damage.",
            "[Tue Jul 28 14:00:02 2026] You have slain a giant!",
            "[Tue Jul 28 14:10:00 2026] You slash a giant for 400 points of damage.",
            "[Tue Jul 28 14:10:01 2026] A giant hits YOU for 70 points of damage.",
        ],
    );
    let (summary, fights, _) = e.session_summary(false);
    // One closed fight plus the one still open.
    assert_eq!(fights, 2);
    assert_eq!(summary.your_damage, 500);
    assert_eq!(summary.your_damage_taken, 100);
    // The giant is one actor across both fights, not two rows.
    let giants = summary
        .meter
        .iter()
        .filter(|r| r.name.contains("giant"))
        .count();
    assert_eq!(giants, 1);
}
