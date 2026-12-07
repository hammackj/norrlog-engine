use super::*;
use norrlog_core::bestiary::CreatureKind;

fn engine() -> Engine {
    Engine::new("Tharn".to_string(), SpellDb::empty())
}

/// A settings directory of its own for one test.
fn settings_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "norrlog-engine-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn a_tick_keeps_other_characters_and_an_unreadable_file_is_left_alone() {
    let d = settings_dir("ticks");
    let p = d.join("questline-ticks.json");
    std::fs::write(&p, r#"{"orrin": ["prize/one"]}"#).unwrap();
    let e = engine().with_settings_dir(Some(d.clone()));
    e.set_questline_tick("prize/two", true).unwrap();
    let all: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    assert_eq!(all["orrin"], serde_json::json!(["prize/one"]));
    assert_eq!(all["tharn"], serde_json::json!(["prize/two"]));

    std::fs::write(&p, "{ not json").unwrap();
    assert!(e.set_questline_tick("prize/three", true).is_err());
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "{ not json");
    std::fs::remove_dir_all(&d).unwrap();
}

/// Two engines open on one settings directory each saved their own copy of
/// a whole catalogue, so the second save discarded the first's edit.
#[test]
fn two_engines_on_one_settings_directory_keep_each_others_edits() {
    let d = settings_dir("two-engines");
    let mut a = engine().with_settings_dir(Some(d.clone()));
    let mut b = engine().with_settings_dir(Some(d.clone()));
    let player = || ActorMark {
        role: norrlog_core::roster::Role::Player,
        owner: None,
        merc_type: None,
    };
    let task = |name: &str| TaskDef {
        name: name.into(),
        steps: Vec::new(),
    };
    let sky = |name: &str| {
        let mut q = norrlog_core::skyquest::seed_quests().remove(0);
        q.name = name.into();
        q
    };
    use norrlog_core::class::Class;
    a.set_buff_mark("Shield of Words", Some(BuffMark::Aura))
        .unwrap();
    b.set_buff_mark("Spirit of Wolf", Some(BuffMark::Permanent))
        .unwrap();
    a.set_actor_mark("Orrin", Some(player())).unwrap();
    b.set_actor_mark("Mirela", Some(player())).unwrap();
    a.set_actor_class("Orrin", Some(Class::Cleric)).unwrap();
    b.set_actor_class("Mirela", Some(Class::Wizard)).unwrap();
    a.define_task(task("Gnoll Cull")).unwrap();
    b.define_task(task("Orc Cull")).unwrap();
    a.define_sky_quest(sky("Garrow's Errand")).unwrap();
    b.define_sky_quest(sky("Brennagh's Errand")).unwrap();
    assert!(a.set_class_module("Rogue", false).unwrap());
    assert!(b.set_class_module("Bard", false).unwrap());

    let check = |e: &Engine, who: &str| {
        let marks: Vec<String> = e.buff_marks().into_iter().map(|(n, _)| n).collect();
        assert_eq!(marks, ["shield of words", "spirit of wolf"], "{who}");
        let actors: Vec<String> = e.actor_marks().into_iter().map(|(n, _)| n).collect();
        assert_eq!(actors, ["mirela", "orrin"], "{who}");
        assert_eq!(e.actor_classes.get("orrin"), Some(&Class::Cleric), "{who}");
        assert_eq!(e.actor_classes.get("mirela"), Some(&Class::Wizard), "{who}");
        let tasks: Vec<String> = e
            .quests
            .task_tracker()
            .definitions()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert!(tasks.contains(&"Gnoll Cull".to_string()), "{who}");
        assert!(tasks.contains(&"Orc Cull".to_string()), "{who}");
        let quests = e.quests.sky_tracker().definitions();
        assert!(quests.iter().any(|q| q.name == "Garrow's Errand"), "{who}");
        assert!(
            quests.iter().any(|q| q.name == "Brennagh's Errand"),
            "{who}"
        );
        assert!(e.class_modules_off.contains("Rogue"), "{who}");
        assert!(e.class_modules_off.contains("Bard"), "{who}");
    };
    check(&engine().with_settings_dir(Some(d.clone())), "reloaded");
    check(&b, "the engine that saved last");
    std::fs::remove_dir_all(&d).unwrap();
}

/// Run by [`processes_ticking_for_different_characters_keep_each_others`]
/// in a process of its own: ticks lines for one character.
#[test]
#[ignore = "a child of another test"]
fn tick_writer_child() {
    let (Ok(dir), Ok(who)) = (
        std::env::var("NORRLOG_TEST_TICK_DIR"),
        std::env::var("NORRLOG_TEST_TICK_WHO"),
    ) else {
        return;
    };
    let e = Engine::new(who, SpellDb::empty()).with_settings_dir(Some(dir.into()));
    for i in 0..TICKS_EACH {
        e.set_questline_tick(&format!("line/{i}"), true).unwrap();
    }
}

const TICKS_EACH: usize = 25;

/// Engines in separate processes share `questline-ticks.json`: an update
/// from one must not be lost to another's read-modify-write.
#[test]
fn processes_ticking_for_different_characters_keep_each_others() {
    let d = settings_dir("tick-procs");
    let who = ["Tharn", "Orrin", "Brennagh", "Mirela"];
    let children: Vec<_> = who
        .iter()
        .map(|w| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "engine::tests::tick_writer_child",
                    "--ignored",
                    "--test-threads=1",
                ])
                .env("NORRLOG_TEST_TICK_DIR", &d)
                .env("NORRLOG_TEST_TICK_WHO", w)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut c in children {
        assert!(c.wait().unwrap().success());
    }
    let all: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> =
        serde_json::from_str(&std::fs::read_to_string(d.join("questline-ticks.json")).unwrap())
            .unwrap();
    for w in who {
        let n = all.get(&w.to_lowercase()).map_or(0, |t| t.len());
        assert_eq!(n, TICKS_EACH, "{w}'s ticks");
    }
    std::fs::remove_dir_all(&d).unwrap();
}

/// A settings file that could not be read was taken for an empty one, and
/// the next edit saved over it with only that edit.
#[test]
fn a_malformed_settings_file_is_reported_and_not_saved_over() {
    let d = settings_dir("malformed");
    let p = d.join("buff-marks.json");
    std::fs::write(&p, r#"{"shield of words": "aura", "#).unwrap();
    let mut e = engine().with_settings_dir(Some(d.clone()));
    let errors = e.settings_errors();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].0, "buff-marks.json");

    assert!(e
        .set_buff_mark("Spirit of Wolf", Some(BuffMark::Permanent))
        .is_err());
    assert_eq!(
        std::fs::read_to_string(&p).unwrap(),
        r#"{"shield of words": "aura", "#,
        "left as it was"
    );
    assert_eq!(e.settings_errors().len(), 1, "still reported");

    // Recovered: the player repairs (here, removes) the file.
    std::fs::remove_file(&p).unwrap();
    e.set_buff_mark("Spirit of Wolf", Some(BuffMark::Permanent))
        .unwrap();
    assert!(e.settings_errors().is_empty());
    std::fs::remove_dir_all(&d).unwrap();
}

#[cfg(unix)]
#[test]
fn an_unreadable_settings_file_is_reported_and_not_saved_over() {
    use std::os::unix::fs::PermissionsExt as _;
    let d = settings_dir("unreadable");
    let marks = d.join("actor-marks.json");
    let tasks = d.join("tasks.json");
    let held = r#"{"orrin": {"role": "player"}}"#;
    std::fs::write(&marks, held).unwrap();
    std::fs::write(&tasks, "[]").unwrap();
    for p in [&marks, &tasks] {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
    if std::fs::read(&marks).is_ok() {
        // Run with the power to read anything: nothing to test.
        std::fs::remove_dir_all(&d).unwrap();
        return;
    }
    let mut e = engine().with_settings_dir(Some(d.clone()));
    let named: Vec<String> = e.settings_errors().into_iter().map(|(n, _)| n).collect();
    assert_eq!(named, ["actor-marks.json", "tasks.json"]);

    let player = ActorMark {
        role: norrlog_core::roster::Role::Player,
        owner: None,
        merc_type: None,
    };
    assert!(e.set_actor_mark("Mirela", Some(player)).is_err());
    assert!(e
        .define_task(TaskDef {
            name: "Gnoll Cull".into(),
            steps: Vec::new(),
        })
        .is_err());
    for p in [&marks, &tasks] {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert_eq!(std::fs::read_to_string(&marks).unwrap(), held);
    assert_eq!(std::fs::read_to_string(&tasks).unwrap(), "[]");
    std::fs::remove_dir_all(&d).unwrap();
}

/// Every fight summed from scratch: what the totals were before the
/// settled sums, and what they must still equal.
fn walked(e: &Engine) -> FightSums {
    let mut sums = FightSums::default();
    for f in e.encounters.iter().chain(e.tracker.current()) {
        sums.add(f, &e.player);
    }
    sums
}

fn snapshot_sums(e: &Engine) -> FightSums {
    let t = e.snapshot(0).totals;
    FightSums {
        total_damage: t.total_damage,
        damage_to_enemies: t.damage_to_enemies,
        items_looted: t.items_looted,
        kills: t.kills,
        your_damage: t.your_damage,
        your_healing: t.your_healing,
        your_damage_taken: t.your_damage_taken,
        deaths: t.deaths,
    }
}

/// The totals match a full walk after every line: fights closing, loot
/// arriving after the fight it came from closed, and a restore.
#[test]
fn settled_totals_match_a_full_walk() {
    let mut lines = Vec::new();
    for (i, mob) in ["a rat", "a snake", "a bat", "a gnoll"].iter().enumerate() {
        let m = 10 * i;
        lines.push(format!(
            "[Tue Jul 28 14:{m:02}:00 2026] You slash {mob} for 40 points of damage."
        ));
        lines.push(format!(
            "[Tue Jul 28 14:{m:02}:01 2026] {} hits YOU for 7 points of damage.",
            capital(mob)
        ));
        lines.push(format!(
            "[Tue Jul 28 14:{m:02}:02 2026] You have slain {mob}!"
        ));
        // Late: after the fight has closed.
        lines.push(format!(
            "[Tue Jul 28 14:{m:02}:30 2026] --You have looted a Bone Chip from {mob}'s corpse.--"
        ));
    }
    let mut e = engine();
    for (i, l) in lines.iter().enumerate() {
        e.push_line(l);
        assert_eq!(snapshot_sums(&e), walked(&e), "after line {i}: {l}");
    }
    assert!(e.encounters.len() >= 3, "the test needs settled fights");
    assert_eq!(e.settled_count, e.encounters.len() - 1);
    let want = walked(&e);
    assert_eq!(want.items_looted, 4);

    // Restored through adopt: rebuilt. Read back without it: still right.
    let mut resumed = engine();
    resumed.adopt(round_trip(&e));
    assert_eq!(snapshot_sums(&resumed), want);
    let mut stale = round_trip(&e);
    stale.settled_count = 0;
    stale.settled = FightSums::default();
    assert_eq!(snapshot_sums(&stale), want);
}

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

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// Write `e` out and read it back, as a checkpoint does.
fn round_trip(e: &Engine) -> Engine {
    serde_json::from_str(&serde_json::to_string(e).unwrap()).unwrap()
}

#[test]
fn a_checkpoint_holds_no_tells_and_read_tells_brings_them_back() {
    let log =
        "[Mon Nov 16 12:00:00 2026] Orrin tells you, 'meet at the bank, password is hunter2'\n\
               [Mon Nov 16 12:00:01 2026] You told Orrin, 'on my way'\n\
               [Mon Nov 16 12:00:02 2026] You slash a gnoll for 120 points of damage.\n";
    let mut e = engine();
    e.push_reader(log.as_bytes()).unwrap();
    e.set_live(true);
    e.push_line("[Mon Nov 16 12:00:03 2026] Orrin tells you, 'live secret'");
    assert_eq!(e.tell_report().total_received, 2);
    let json = serde_json::to_string(&e).unwrap();
    assert!(!json.contains("hunter2") && !json.contains("live secret"));

    let mut resumed = engine();
    resumed.adopt(serde_json::from_str(&json).unwrap());
    assert_eq!(resumed.tell_report().total_received, 0);
    assert_eq!(resumed.read_tells(log.as_bytes()).unwrap(), 2);
    let r = resumed.tell_report();
    assert_eq!((r.total_received, r.total_sent), (1, 1));
}

#[test]
fn a_checkpoint_cannot_undo_a_settings_edit() {
    let d = settings_dir("adopt");
    let mut e = engine().with_settings_dir(Some(d.clone()));
    e.set_buff_mark("Shield of Words", Some(BuffMark::Aura))
        .unwrap();
    e.set_buff_mark("Spirit of Wolf", Some(BuffMark::Permanent))
        .unwrap();
    e.set_actor_mark(
        "Orrin",
        Some(ActorMark {
            role: norrlog_core::roster::Role::Player,
            owner: None,
            merc_type: None,
        }),
    )
    .unwrap();
    let step = |what: &str| norrlog_core::task::TaskStepDef {
        description: format!("Slay {what}"),
        kill_target: Some(what.to_string()),
    };
    e.define_task(TaskDef {
        name: "Gnoll Cull".into(),
        steps: vec![step("a gnoll pup")],
    })
    .unwrap();
    let checkpoint = round_trip(&e);
    e.define_task(TaskDef {
        name: "Gnoll Cull".into(),
        steps: vec![step("a gnoll scout")],
    })
    .unwrap();

    // After the checkpoint: one mark changed, one cleared, the actor
    // mark taken back.
    e.set_buff_mark("Shield of Words", Some(BuffMark::Permanent))
        .unwrap();
    e.set_buff_mark("Spirit of Wolf", None).unwrap();
    e.set_actor_mark("Orrin", None).unwrap();

    let mut resumed = engine().with_settings_dir(Some(d.clone()));
    resumed.adopt(checkpoint);
    let marks: std::collections::BTreeMap<_, _> = resumed.buff_marks().into_iter().collect();
    // Marks are kept by lowercased name.
    assert_eq!(marks.get("shield of words"), Some(&BuffMark::Permanent));
    assert_eq!(
        marks.get("spirit of wolf"),
        None,
        "a cleared mark stays cleared"
    );
    assert_eq!(marks.len(), 1);
    assert!(resumed.actor_marks().is_empty());
    let cull = resumed
        .quests
        .task_tracker()
        .definitions()
        .into_iter()
        .find(|d| d.name == "Gnoll Cull")
        .unwrap();
    assert_eq!(cull.steps[0].kill_target.as_deref(), Some("a gnoll scout"));
    std::fs::remove_dir_all(&d).unwrap();
}

/// A task or Sky definition deleted after a checkpoint came back when the
/// checkpoint was adopted: restoring only ever added and replaced.
#[test]
fn a_deleted_definition_stays_deleted_after_a_restore() {
    let lines = [
        "[Tue Jul 28 14:00:00 2026] You have been assigned the task 'Gnoll Cull'.",
        "[Tue Jul 28 14:00:10 2026] You slash a gnoll pup for 40 points of damage.",
        "[Tue Jul 28 14:00:11 2026] You have slain a gnoll pup!",
        "[Tue Jul 28 14:00:12 2026] Your task 'Gnoll Cull' has been updated.",
    ];
    let custom_sky = {
        let mut q = norrlog_core::skyquest::seed_quests().remove(0);
        q.name = "Garrow's Errand".into();
        q
    };
    let d = settings_dir("deleted-defs");
    let mut e = engine().with_settings_dir(Some(d.clone()));
    e.define_task(TaskDef {
        name: "Gnoll Cull".into(),
        steps: vec![norrlog_core::task::TaskStepDef {
            description: "Slay a gnoll pup".into(),
            kill_target: Some("a gnoll pup".into()),
        }],
    })
    .unwrap();
    e.define_sky_quest(custom_sky.clone()).unwrap();
    feed(&mut e, &lines);
    assert_eq!(
        e.task_report().tasks[0].step_states(),
        vec![true],
        "the test needs a placed step"
    );
    let json = serde_json::to_string(&e).unwrap();

    let seed_tasks = serde_json::to_string(&norrlog_core::task::seed_definitions()).unwrap();
    let seed_sky = serde_json::to_string(&norrlog_core::skyquest::seed_quests()).unwrap();
    // The custom definitions deleted from the files; then both emptied.
    for (tasks, sky) in [(seed_tasks.as_str(), seed_sky.as_str()), ("[]", "[]")] {
        std::fs::write(d.join("tasks.json"), tasks).unwrap();
        std::fs::write(d.join("sky-quests.json"), sky).unwrap();

        let mut reparsed = engine().with_settings_dir(Some(d.clone()));
        feed(&mut reparsed, &lines);
        let mut resumed = engine().with_settings_dir(Some(d.clone()));
        resumed.adopt(serde_json::from_str(&json).unwrap());

        let report = |e: &Engine| {
            let mut t = serde_json::to_value(e.task_report()).unwrap();
            // Dialogue and achievements are not in question here; tasks and
            // definitions are compared whole.
            t["achievements"] = serde_json::Value::Null;
            (t, serde_json::to_value(e.sky_report()).unwrap())
        };
        assert_eq!(
            report(&resumed),
            report(&reparsed),
            "restored as a full reparse reads, with {tasks}"
        );
        assert!(!resumed
            .quests
            .sky_tracker()
            .definitions()
            .iter()
            .any(|q| q.name == custom_sky.name));
        let cull = &resumed.task_report().tasks[0];
        assert!(cull.steps.is_empty());
        assert_eq!(cull.completions.len(), 1, "what was seen is kept");
    }
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_failed_save_says_so_and_keeps_the_last_file() {
    let d = settings_dir("marks");
    let mut e = engine().with_settings_dir(Some(d.clone()));
    let player = ActorMark {
        role: norrlog_core::roster::Role::Player,
        owner: None,
        merc_type: None,
    };
    e.set_actor_mark("Orrin", Some(player)).unwrap();
    let p = d.join("actor-marks.json");
    let saved = std::fs::read_to_string(&p).unwrap();
    // Where the file is, a directory now stands: the save cannot land.
    std::fs::remove_file(&p).unwrap();
    std::fs::create_dir(&p).unwrap();
    std::fs::write(p.join("x"), b"").unwrap();
    assert!(e.set_actor_mark("Brennagh", None).is_err());
    std::fs::remove_dir_all(&p).unwrap();
    // Without a settings directory there is nowhere to fail.
    let mut mem = engine();
    assert!(mem.set_actor_mark("Orrin", None).is_ok());
    assert!(saved.contains("orrin"));
    std::fs::remove_dir_all(&d).unwrap();
}

/// The task list judged a weekly task by the last task line it saw, so a
/// reset passed with only other lines since left it reading as to do.
#[test]
fn a_weekly_task_is_judged_at_the_engines_time() {
    let task = "Potential of the Void - Lord Nagafen - Weekly";
    let mut e = engine();
    let assigned = format!("[Mon Nov 30 20:00:00 2026] You have been assigned the task '{task}'.");
    feed(&mut e, &[&assigned]);
    let rec = |e: &Engine| {
        e.task_report()
            .tasks
            .into_iter()
            .find(|t| t.name == task)
            .unwrap()
    };
    assert!(rec(&e).still_to_do, "assigned this week, not done");

    // Wednesday, after Tuesday's reset: nothing about the task, only a cast.
    feed(
        &mut e,
        &["[Wed Dec 02 20:00:00 2026] You begin casting Spirit of Wolf."],
    );
    let r = rec(&e);
    assert_eq!(r.still_to_do, r.outstanding(e.now()));
    assert!(
        !r.still_to_do,
        "the reset has passed: last week's assignment is not this week's work"
    );
}

fn feed(e: &mut Engine, lines: &[&str]) {
    for l in lines {
        e.push_line(l);
    }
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

/// The log states the effect before the cause.
///
/// Three grants, then the line saying which level they came with. Filing
/// each grant as it is read would attribute all three to level 3 -- the
/// level the character was still on -- and be wrong by one everywhere.
#[test]
fn a_grant_is_filed_against_the_level_that_follows_it() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 15:03:13 2026] You have been granted the following spell: Gate.",
            "[Tue Jul 28 15:03:13 2026] You have been granted the following spell: Invisibility.",
            "[Tue Jul 28 15:03:13 2026] Your spellbook has been updated!",
            "[Tue Jul 28 15:03:13 2026] You have gained a level! Welcome to level 4!",
        ],
    );
    let grants = e.grants_to_persist();
    assert_eq!(grants.len(), 2);
    assert!(grants.iter().all(|g| g.level == 4), "{grants:?}");
    assert_eq!(grants[0].spell, "Gate");
}

/// A change of invocation hands over every spell the new classes already
/// qualify for -- two dozen at once, with no level gained. Those are
/// grants too, and the missing level is the answer rather than a gap:
/// they say the spell is given, and nothing about when.
#[test]
fn a_grant_with_no_level_up_keeps_no_level() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 20:32:07 2026] You have been granted the following spell: Snare.",
            "[Tue Jul 28 20:32:07 2026] You have been granted the following spell: Harmony.",
            "[Tue Jul 28 20:32:08 2026] Your spellbook has been updated!",
            // Far enough past for no level-up to be coming.
            "[Tue Jul 28 20:33:00 2026] You slash a giant spider for 10 points of damage.",
        ],
    );
    let grants = e.grants_to_persist();
    assert_eq!(grants.len(), 2);
    assert!(grants.iter().all(|g| g.level == 0), "{grants:?}");
}

/// Memorising a spell into a gem is not being given one.
#[test]
fn memorising_a_spell_is_not_a_grant() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 15:00:00 2026] You have finished memorizing Gate."],
    );
    assert!(e.grants_to_persist().is_empty());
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

/// Log lines tick the Artisan's Prize: a combine, a skill-up, a
/// tradeskill achievement and the Solstice achievement.
#[test]
fn the_artisans_prize_ticks_from_the_log() {
    use norrlog_core::questline::{evaluate, shipped, Extra, LineState};
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have entered Fungus Grove.",
            "[Tue Jul 28 14:00:01 2026] You have become better at Baking! (16)",
            "[Tue Jul 28 14:00:01 2026] You have fashioned the items together to create something new: Celestial Essence.",
            "[Tue Jul 28 14:00:05 2026] You have completed achievement: Brewing (250)",
            "[Tue Jul 28 14:00:09 2026] You have completed achievement: Earring of the Solstice",
            "[Tue Jul 28 14:01:00 2026] You have entered Plane of Disease.",
            "[Tue Jul 28 14:01:10 2026] You hit Grummus for 500 points of damage.",
            "[Tue Jul 28 14:01:12 2026] You have slain Grummus!",
            "[Tue Jul 28 14:02:00 2026] You caught a Nightmare Cichlid!",
        ],
    );
    let ev = e.questline_evidence();
    assert_eq!(ev.kills.get("grummus"), Some(&1));
    assert_eq!(ev.got.get("nightmare cichlid"), Some(&1));
    let all = shipped();
    let prize = all.iter().find(|q| q.id == "artisans-prize").unwrap();
    let r = evaluate(prize, all, &e.questline_evidence(), &Extra::default());
    fn find<'a>(s: &'a [LineState], label: &str) -> Option<&'a LineState> {
        s.iter().find_map(|l| {
            (l.label == label)
                .then_some(l)
                .or_else(|| find(&l.parts, label))
        })
    }
    assert_eq!(r.skills.get("Baking"), Some(&16));
    assert_eq!(r.skills.get("Brewing"), Some(&250));
    assert!(find(&r.parts, "3. Earring of the Solstice").unwrap().done);
    let skills = find(&r.parts, "7. Skills to 250").unwrap();
    assert!(find(&skills.parts, "Brewing 250").unwrap().done);
    assert!(!find(&skills.parts, "Baking 250").unwrap().done);
    // The essence is counted once, in the first line that wants one
    // outside the finished earring.
    let baking = find(&r.parts, "Baking Supplies").unwrap();
    assert!(!baking.done);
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

/// The client stamps every line it writes except the body of a long
/// alternate-advancement description, which it spills across as many
/// lines as it needs and stamps only the first.
///
/// Those continuations have no timestamp to split off and no rule that
/// would match the prose, so they were dropped and every description
/// longer than a line was truncated to its first. On the sample logs that
/// is 228 of 258 abilities.
#[test]
fn a_long_ability_description_is_not_truncated_to_its_first_line() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] Ability #1501: Companion's Discipline",
            "[Tue Jul 28 14:00:00 2026] Description: This ability moves your companion forward.",
            "As a passive effect it allows you to give your pet advanced commands.",
            "",
            "Hold and Greater Hold - /pet hold -or- /pet ghold",
            "[Tue Jul 28 14:00:00 2026] Cost per Level: 3",
            // A dump stays pending until a line that is not part of one
            // closes it.
            "[Tue Jul 28 14:00:10 2026] Auto attack is on.",
        ],
    );
    let ab = e
        .aa_report()
        .abilities
        .into_iter()
        .find(|a| a.name == "Companion's Discipline")
        .expect("the ability was listed");
    let desc = &ab.ranks[0].description;
    assert!(desc.starts_with("This ability moves your companion forward."));
    assert!(
        desc.contains("advanced commands"),
        "the continuation was dropped: {desc:?}"
    );
    assert!(
        desc.contains("/pet ghold"),
        "a paragraph break ended the description early: {desc:?}"
    );
    // The blank line is a paragraph break, kept as written.
    assert!(desc.contains("\n\n"), "{desc:?}");
}

/// Outside a description block there is nothing sensible to do with an
/// unstamped line, and one must not glue itself onto the last ability
/// that happened to be read.
#[test]
fn a_stray_unstamped_line_is_still_dropped() {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] Ability #1: Mend",
            "[Tue Jul 28 14:00:00 2026] Description: Heals you a little.",
            "[Tue Jul 28 14:00:00 2026] Cost per Level: 1",
            "a stray line from a corrupted write",
            "[Tue Jul 28 14:00:05 2026] Ability #2: Sneak",
            "[Tue Jul 28 14:00:05 2026] Description: Moves you quietly.",
            "[Tue Jul 28 14:00:05 2026] Cost per Level: 1",
            "[Tue Jul 28 14:00:10 2026] Auto attack is on.",
        ],
    );
    for a in e.aa_report().abilities {
        for r in a.ranks {
            assert!(
                !r.description.contains("corrupted write"),
                "{}: {:?}",
                a.name,
                r.description
            );
        }
    }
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

/// The client announces each logon, so a session boundary is stated
/// rather than inferred.
///
/// Asserted as offsets: the engine reads the log's naive local time, so a
/// hardcoded epoch would only be right in one timezone.
#[test]
fn a_logon_starts_a_session() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage."],
    );
    let opened = e.session_start();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:05 2026] Welcome to EverQuest Legends!"],
    );
    assert_eq!(e.session_start(), opened + 5, "the logon moves it");
}

/// A relog two minutes later is still a new session: the marker says so,
/// and a gap that short would never have been noticed.
#[test]
fn a_quick_relog_starts_a_new_session() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] Welcome to EverQuest Legends!"],
    );
    let first = e.session_start();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:10 2026] You slash a rat for 10 points of damage.",
            "[Tue Jul 28 14:02:00 2026] Welcome to EverQuest Legends!",
        ],
    );
    assert_eq!(e.session_start(), first + 120, "the later logon wins");
}

/// A log that begins part-way through a session has no marker behind it,
/// so a long silence still has to serve.
#[test]
fn without_a_logon_a_long_gap_still_starts_a_session() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage."],
    );
    let opened = e.session_start();
    feed(
        &mut e,
        &["[Tue Jul 28 16:00:00 2026] You slash a rat for 10 points of damage."],
    );
    assert_eq!(e.session_start(), opened + 7200, "the gap starts a session");
}

/// A quick relog is a boundary for everything at once: the start, the
/// count, and the session's motes. A first line that is itself a logon
/// starts one session, not two.
#[test]
fn a_relog_moves_start_count_and_motes_together() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] Welcome to EverQuest Legends!",
            "[Tue Jul 28 14:00:10 2026] --You have looted a Minor Mote of Potential from a rat's corpse.--",
        ],
    );
    assert_eq!(e.sessions(), 1);
    assert_eq!(e.snapshot(0).session_motes_total, 1);
    feed(
        &mut e,
        &["[Tue Jul 28 14:02:00 2026] Welcome to EverQuest Legends!"],
    );
    assert_eq!(e.sessions(), 2);
    assert_eq!(
        e.snapshot(0).session_motes_total,
        0,
        "a new session's tally"
    );
}

/// After a logon, two idle hours change nothing: not the start, not the
/// count, not the motes. Only time played leaves them out.
#[test]
fn idling_after_a_logon_keeps_the_session_whole() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] Welcome to EverQuest Legends!",
            "[Tue Jul 28 14:00:10 2026] --You have looted a Minor Mote of Potential from a rat's corpse.--",
            "[Tue Jul 28 16:00:00 2026] You slash a rat for 10 points of damage.",
        ],
    );
    assert_eq!(e.sessions(), 1);
    assert_eq!(e.snapshot(0).session_motes_total, 1);
    assert_eq!(e.played_seconds(), 10);
}

/// Corpse coin counts in the session whether a fight was open, had
/// closed, or was never tracked; coin from before the session does not.
#[test]
fn session_coin_counts_every_corpse_coin_line_in_the_session() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 13:00:00 2026] Welcome to EverQuest Legends!",
            "[Tue Jul 28 13:00:05 2026] You receive 9 platinum from the corpse.",
            "[Tue Jul 28 14:00:00 2026] Welcome to EverQuest Legends!",
            // No fight at all.
            "[Tue Jul 28 14:00:05 2026] You receive 7 copper as your split.",
            // While one is open.
            "[Tue Jul 28 14:01:00 2026] You slash a rat for 10 points of damage.",
            "[Tue Jul 28 14:01:01 2026] You receive 2 silver from the corpse.",
        ],
    );
    assert_eq!(e.session_coin(), 27);
    // And after it has closed.
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:01:02 2026] You have slain a rat!",
            "[Tue Jul 28 14:01:20 2026] You receive 1 gold from the corpse.",
        ],
    );
    assert_eq!(e.session_coin(), 127);
}

/// Once a logon has been seen, a quiet stretch must not invent a boundary
/// the client never announced — idling is not logging out.
#[test]
fn after_a_logon_a_quiet_stretch_does_not_split_the_session() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] Welcome to EverQuest Legends!"],
    );
    let logon = e.session_start();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:10 2026] You slash a rat for 10 points of damage.",
            "[Tue Jul 28 16:00:00 2026] You slash a rat for 10 points of damage.",
        ],
    );
    assert_eq!(e.session_start(), logon, "still the logon");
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

#[test]
fn zone_is_tracked() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You have entered West Commonlands."],
    );
    assert_eq!(e.snapshot(5).zone.as_deref(), Some("West Commonlands"));
}

#[test]
fn level_is_tracked() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You have gained a level! Welcome to level 42!"],
    );
    assert_eq!(e.snapshot(5).level, 42);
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

/// A rate needs a denominator, and the log's span is not it: it counts the
/// days the game was closed. These count only the stretches being written.
#[test]
fn sessions_and_played_time_skip_the_gaps() {
    let mut e = engine();
    // Ten minutes of play.
    e.push_line("[Tue Jul 28 12:00:00 2026] You slash a rat for 1 point of damage.");
    e.push_line("[Tue Jul 28 12:10:00 2026] You slash a rat for 1 point of damage.");
    assert_eq!(e.sessions(), 1);
    assert_eq!(e.played_seconds(), 600);

    // A short pause is the same session; the gap threshold is 30 minutes.
    e.push_line("[Tue Jul 28 12:25:00 2026] You slash a rat for 1 point of damage.");
    assert_eq!(e.sessions(), 1);
    assert_eq!(e.played_seconds(), 1_500);

    // Two days off, then five more minutes: a second session, and none of
    // the two days counted.
    e.push_line("[Thu Jul 30 09:00:00 2026] You slash a rat for 1 point of damage.");
    e.push_line("[Thu Jul 30 09:05:00 2026] You slash a rat for 1 point of damage.");
    assert_eq!(e.sessions(), 2);
    assert_eq!(e.played_seconds(), 1_500 + 300, "the gap is not play");

    // And a logon partway through does not stop the accounting: the
    // client stating its own boundary is about where a session starts,
    // not about what counts as time played.
    e.push_line("[Thu Jul 30 09:06:00 2026] Welcome to EverQuest!");
    e.push_line("[Fri Jul 31 20:00:00 2026] You slash a rat for 1 point of damage.");
    e.push_line("[Fri Jul 31 20:02:00 2026] You slash a rat for 1 point of damage.");
    assert_eq!(e.sessions(), 3, "a day and a half off is another sitting");
    assert_eq!(
        e.played_seconds(),
        1_500 + 300 + 60 + 120,
        "still only the short gaps"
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

/// The screenshot prompt is about what you could photograph right now,
/// which is a narrower question than the loot tally answers but a wider
/// one than "what is in your bags".
/// The bar reading is where the count goes on from, and it is carried
/// over level-ups rather than dropped.
#[test]
fn the_xp_bar_reading_carries_the_count_until_the_level_changes() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have gained a level! Welcome to level 42!",
            "[Tue Jul 28 14:01:00 2026] You gain experience! (1.500%)",
        ],
    );
    let pct = |e: &Engine| {
        let x = e.snapshot(1).exp;
        ((x.percent * 1000.).round() / 1000., x.calibrated)
    };
    assert_eq!(pct(&e), (1.5, false));

    let bar = e.set_xp_bar(Some(40.)).unwrap().unwrap();
    assert_eq!((bar.level, bar.counted), (42, 1.5));
    assert_eq!(pct(&e), (40., true));
    e.push_line("[Tue Jul 28 14:02:00 2026] You gain experience! (2.250%)");
    assert_eq!(pct(&e), (42.25, true), "the reading plus what came since");
    assert_eq!(e.snapshot(1).exp.counted_percent, 3.75);

    e.push_line("[Tue Jul 28 14:03:00 2026] You have gained a level! Welcome to level 43!");
    e.push_line("[Tue Jul 28 14:04:00 2026] You gain experience! (0.500%)");
    assert_eq!(pct(&e), (0.5, true), "a new level goes on from zero");

    e.set_xp_bar(Some(10.)).unwrap();
    e.set_xp_bar(None).unwrap();
    assert_eq!(pct(&e), (0.5, false), "cleared");
}

/// A NaN clamps to NaN, and was stored: the checkpoint then wrote it as
/// `null` and could not be read back. Both ways in refuse it now, and leave
/// the reading already there alone.
#[test]
fn a_non_finite_bar_reading_is_refused() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have gained a level! Welcome to level 42!",
            "[Tue Jul 28 14:01:00 2026] You gain experience! (1.500%)",
        ],
    );
    let good = e.set_xp_bar(Some(40.)).unwrap().unwrap();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(e.set_xp_bar(Some(bad)).is_err(), "{bad}");
        for bar in [
            XpBar {
                stated: bad,
                ..good
            },
            XpBar {
                counted: bad,
                ..good
            },
        ] {
            assert!(e.restore_xp_bar(bar).is_err(), "{bar:?}");
        }
    }
    let back = round_trip(&e);
    assert_eq!(back.snapshot(1).exp.percent, 40.);
    assert!(back.snapshot(1).exp.calibrated);

    // A finite reading out of range is clamped, as before, and survives.
    e.set_xp_bar(Some(250.)).unwrap();
    assert_eq!(round_trip(&e).snapshot(1).exp.percent, 100.);
}

/// The gain that causes a level-up comes the line after it. The bar
/// reading says how much of it the old level still needed, and only the
/// rest is the new level's: Garrow's 2.683% at 73 left 0.162% on the bar
/// where the log's own count put none.
#[test]
fn a_bar_reading_splits_the_gain_that_crosses_a_level() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have gained a level! Welcome to level 72!",
            "[Tue Jul 28 14:01:00 2026] You gain party experience (with a bonus)! (3.000%)",
        ],
    );
    e.set_xp_bar(Some(97.479)).unwrap();
    assert_eq!(
        e.take_moved_xp_bar(),
        None,
        "set by hand, saved by its caller"
    );
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:05:00 2026] You have gained a level! Welcome to level 73!",
            "[Tue Jul 28 14:05:00 2026] You gain party experience (with a bonus)! (2.683%)",
        ],
    );
    let x = e.snapshot(1).exp;
    assert!(x.calibrated);
    assert!((x.percent - 0.162).abs() < 1e-9, "{}", x.percent);
    e.push_line("[Tue Jul 28 14:06:00 2026] You gain party experience (with a bonus)! (2.225%)");
    assert!((e.snapshot(1).exp.percent - 2.387).abs() < 1e-9);
    let saved = e.take_moved_xp_bar().unwrap().unwrap();
    assert_eq!(saved.level, 73);
    assert!((saved.stated - 0.162).abs() < 1e-9);
    assert_eq!(e.take_moved_xp_bar(), None, "once");
}

/// A carried bar stays to be saved until its caller says the save went
/// through, and one that moved again meanwhile stays to be saved.
#[test]
fn a_carried_bar_is_kept_until_its_save_goes_through() {
    let mut e = engine();
    let ding = |e: &mut Engine, level: u32| {
        feed(
            e,
            &[
                &format!(
                    "[Tue Jul 28 14:0{}:00 2026] You have gained a level! Welcome to level {level}!",
                    level - 70
                ),
                &format!(
                    "[Tue Jul 28 14:0{}:00 2026] You gain party experience (with a bonus)! (2.000%)",
                    level - 70
                ),
            ],
        );
    };
    ding(&mut e, 72);
    e.set_xp_bar(Some(97.0)).unwrap();
    ding(&mut e, 73);
    let first = e.moved_xp_bar().expect("carried over the level");
    assert_eq!(
        e.moved_xp_bar(),
        Some(first),
        "looking does not mark it saved"
    );
    // The save failed: nothing is said, and it is still there to save.
    assert_eq!(e.moved_xp_bar(), Some(first));
    // It moved again before the save of the first went through.
    e.set_xp_bar(Some(99.0)).unwrap();
    ding(&mut e, 74);
    let second = e.moved_xp_bar().unwrap();
    assert_ne!(second, first);
    e.moved_xp_bar_saved(first);
    assert_eq!(
        e.moved_xp_bar(),
        Some(second),
        "the newer one is still unsaved"
    );
    e.moved_xp_bar_saved(second);
    assert_eq!(e.moved_xp_bar(), None);
}

/// Kills left goes by this level's experience per kill.
#[test]
fn kills_left_at_this_levels_rate() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] You have gained a level! Welcome to level 30!",
            "[Tue Jul 28 14:01:00 2026] You gain experience! (2.500%)",
            "[Tue Jul 28 14:01:00 2026] You have slain a rat!",
        ],
    );
    assert_eq!(e.snapshot(1).exp.kills_to_next_level, Some(39));
    e.set_xp_bar(Some(95.)).unwrap();
    assert_eq!(e.snapshot(1).exp.kills_to_next_level, Some(2));
}

/// Combat text is news, like events: the initial read adds none, and
/// what follows goes out in the snapshot with its sequence.
#[test]
fn only_live_hits_become_combat_text() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 12:00:00 2026] You slash a rat for 30 points of damage."],
    );
    e.set_live(true);
    let snap = e.snapshot(10);
    assert!(snap.combat_text.is_empty());
    assert_eq!(snap.combat_seq, 0);

    e.push_line("[Tue Jul 28 12:01:00 2026] You slash a rat for 45 points of damage.");
    e.push_line("[Tue Jul 28 12:01:01 2026] A rat bites YOU for 4 points of damage.");
    let snap = e.snapshot(10);
    let got: Vec<_> = snap.combat_text.iter().map(|c| (c.seq, c.amount)).collect();
    assert_eq!(got, [(1, 45), (2, 4)]);
    assert_eq!(snap.combat_seq, 2);
}

#[test]
fn only_live_lines_become_events() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 12:00:00 2026] You have entered West Commonlands.",
            "[Tue Jul 28 12:00:05 2026] --You have looted a Stale Bread from a rat's corpse.--",
            "[Tue Jul 28 12:00:06 2026] Taking a screenshot...",
        ],
    );
    e.set_live(true);
    assert!(
        e.take_events().is_empty(),
        "the backlog is history, not news"
    );

    for l in [
        "[Tue Jul 28 12:01:00 2026] You have entered East Commonlands.",
        "[Tue Jul 28 12:01:05 2026] --You have looted a Rusty Dagger from a rat's corpse.--",
        "[Tue Jul 28 12:01:06 2026] Taking a screenshot...",
    ] {
        e.push_line(l);
    }
    let got = e.take_events();
    use norrlog_api::Event;
    assert!(
        matches!(&got[0], Event::ZoneChanged { zone: Some(z), .. } if z == "East Commonlands"),
        "{got:?}"
    );
    match &got[1] {
        Event::Pickup(p) => {
            assert_eq!(p.item, "Rusty Dagger");
            assert!(p.held);
            assert_eq!(p.zone.as_deref(), Some("East Commonlands"));
        }
        other => panic!("expected a pickup, got {other:?}"),
    }
    assert!(matches!(got[2], Event::ScreenshotTaken { .. }), "{got:?}");
    assert_eq!(got.len(), 3);
    assert!(e.take_events().is_empty(), "taken once");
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

#[test]
fn now_uses_last_log_time_when_not_live() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage."],
    );
    assert_eq!(e.now(), e.snapshot(1).log_time);
    assert!(!e.snapshot(1).live);
}

/// Live, `now` is the newest line plus monotonic time since it came,
/// not the system clock; and when the log's clock steps back, it
/// follows the log.
#[test]
fn now_counts_from_the_newest_line_by_the_monotonic_clock() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Sun Nov 01 01:30:00 2026] You slash a rat for 10 points of damage."],
    );
    e.set_live(true);
    let t = e.last_timestamp();
    assert!((t..=t + 1).contains(&e.now()));
    // Pretend the line came a minute ago: the system clock is not read.
    e.newest_arrived = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(60));
    assert!((t + 60..=t + 61).contains(&e.now()));
    // Daylight saving ends: the next line is stamped an hour earlier.
    feed(
        &mut e,
        &["[Sun Nov 01 01:05:00 2026] You slash a rat for 10 points of damage."],
    );
    let back = e.last_timestamp();
    assert_eq!(back, t - 25 * 60);
    assert!((back..=back + 1).contains(&e.now()));
}

/// The live-session case: the app sits running for a while before play
/// starts, so the startup calibration is stale by that gap. Once new lines
/// arrive, `now()` must track them rather than staying pinned to the old
/// backlog — otherwise buff timers stop counting down between lines.
#[test]
fn clock_recalibrates_as_new_lines_arrive() {
    let mut e = engine();
    // Backlog ends well in the past relative to the eventual play session.
    feed(
        &mut e,
        &["[Tue Jul 28 10:00:00 2026] You slash a rat for 10 points of damage."],
    );
    e.set_live(true);
    let stale_offset = e.clock_offset.expect("calibrated at startup");

    // Play begins hours later; the game writes much newer timestamps.
    feed(
        &mut e,
        &["[Tue Jul 28 18:00:00 2026] You slash a giant for 10 points of damage."],
    );
    let fresh_offset = e.clock_offset.expect("recalibrated");
    assert_ne!(
        stale_offset, fresh_offset,
        "offset must follow the log's clock, not stay at the startup value"
    );

    // `now` should sit at the newest line, not behind it, and must never
    // resolve earlier than the last line seen.
    let now = e.now();
    assert!(
        now >= e.last_timestamp,
        "now ({now}) must not precede the newest line ({})",
        e.last_timestamp
    );
    assert!(
        now - e.last_timestamp < 5,
        "now should track the newest line closely, drifted {}s",
        now - e.last_timestamp
    );
}

/// `at` as the client stamps a line: "[Tue Jul 28 14:00:00 2026]".
fn log_stamp(at: i64) -> String {
    let days = at.div_euclid(86_400);
    let secs = at.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let wd = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize];
    let mon = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][(m - 1) as usize];
    format!(
        "[{wd} {mon} {d:02} {:02}:{:02}:{:02} {y}]",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

/// The time zone for resets comes from a line that arrives live, or from
/// the caller; never from the backlog. Going live on a log last written
/// twenty days ago used to install twenty days as the player's zone.
#[test]
fn the_time_zone_is_not_taken_from_an_idle_backlog() {
    const EASTERN: i64 = -5 * 3600;
    let now = system_now();
    let line = |at: i64| format!("{} You slash a rat for 10 points of damage.", log_stamp(at));

    let mut e = engine();
    e.push_line(&line(now + EASTERN - 20 * 86_400));
    e.set_live(true);
    assert!(e.clock_offset().is_some(), "the clock is still anchored");
    assert_eq!(e.utc_offset(), None, "a stale line is no time zone");

    // A line written now, by a player on Eastern time.
    e.push_line(&line(now + EASTERN));
    assert_eq!(e.utc_offset(), Some(EASTERN));

    // A live line that cannot be a time zone (a catch-up read of an old
    // line) leaves the measured zone alone.
    e.push_line(&line(now + EASTERN - 3 * 86_400));
    assert_eq!(e.utc_offset(), Some(EASTERN));
    e.push_line(&line(now + EASTERN + 7 * 60));
    assert_eq!(
        e.utc_offset(),
        Some(EASTERN),
        "7 minutes off a quarter hour"
    );

    // The caller's word wins, survives a checkpoint being adopted, and
    // must be a time zone.
    e.set_utc_offset(Some(3600)).unwrap();
    assert_eq!(e.utc_offset(), Some(3600));
    assert_eq!(
        e.set_utc_offset(Some(20 * 86_400)),
        Err(ImplausibleUtcOffset(20 * 86_400))
    );
    assert_eq!(e.utc_offset(), Some(3600));
    let saved = round_trip(&e);
    e.adopt(saved);
    assert_eq!(e.utc_offset(), Some(3600));
    e.set_utc_offset(None).unwrap();
    assert_eq!(e.utc_offset(), Some(EASTERN), "back to the measured zone");
}

#[test]
fn going_live_calibrates_the_clock_forward() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage."],
    );
    let before = e.now();
    e.set_live(true);
    // Once calibrated, `now` tracks the wall clock and never runs backwards.
    assert!(e.now() >= before);
    assert!(e.snapshot(1).live);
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

fn contains_rule(id: &str, text: &str) -> AlertRule {
    AlertRule {
        id: id.to_string(),
        name: id.to_string(),
        enabled: true,
        trigger: norrlog_core::alert::Trigger::Contains {
            text: text.to_string(),
        },
        sound: norrlog_core::alert::Sound::Chime,
        speak: false,
        say: None,
        cooldown: 0,
        timer: 0,
        group: Vec::new(),
        error: None,
    }
}

/// Reading the backlog must not set off every rule the player owns. This
/// is the difference between opening the app and being shouted at.
#[test]
fn the_backlog_fires_nothing_and_live_lines_do() {
    let mut e = engine();
    e.set_alert_rules(vec![contains_rule("r1", "hits YOU")]);
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] A giant hits YOU for 90 points of damage."],
    );
    assert!(e.snapshot(1).alerts.is_empty(), "backlog must be silent");

    e.set_live(true);
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:05 2026] A giant hits YOU for 95 points of damage."],
    );
    let s = e.snapshot(1);
    assert_eq!(s.alerts.len(), 1);
    assert_eq!(s.alerts[0].rule_id, "r1");
    assert_eq!(s.alert_seq, 1);
}

/// A charm break is a spell fading plus a creature the tracker knew was
/// yours. Neither half is enough, so this rides on a signal rather than on
/// text — and it must still reach the snapshot.
#[test]
fn charm_break_raises_its_signal() {
    let mut e = engine();
    e.set_alert_rules(vec![AlertRule {
        trigger: norrlog_core::alert::Trigger::Signal {
            kind: norrlog_core::alert::SignalKind::CharmResisted,
            name: None,
        },
        ..contains_rule("charm", "unused")
    }]);
    e.set_live(true);
    // Charm immunity names nobody; the engine supplies the target from the
    // charm it was last attempting.
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] This NPC cannot be charmed."],
    );
    let s = e.snapshot(1);
    assert_eq!(s.alerts.len(), 1, "charm failure should raise an alert");
    assert!(s.alerts[0].detail.contains("immune"));
}

/// The lines feed is what the "alert me about this" button reads, so it
/// must hold live lines only — and without the timestamp prefix.
#[test]
fn recent_lines_start_at_go_live() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage."],
    );
    assert!(e.lines_since(0).is_empty(), "backlog is not recent");
    e.set_live(true);
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:01 2026] You slash a rat for 12 points of damage."],
    );
    let lines = e.lines_since(0);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].text, "You slash a rat for 12 points of damage.");
    // Asking again with the sequence just seen returns nothing, so polling
    // a quiet log costs nothing.
    assert!(e.lines_since(lines[0].seq).is_empty());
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

/// `read_tells` counts what a full parse counts, two spaces after the
/// timestamp included, and a read that fails part-way keeps nothing, so
/// reading the interval again does not double what came before the failure.
#[test]
fn read_tells_agrees_with_a_full_parse_and_can_be_retried() {
    let log = "[Mon Nov 16 12:00:00 2026] Orrin tells you, 'one'\n\
               [Mon Nov 16 12:00:01 2026]  You told Orrin, 'two spaces'\n\
               [Mon Nov 16 12:00:02 2026]  Mirela tells you, 'three'\n";
    let mut full = engine();
    full.push_reader(log.as_bytes()).unwrap();
    let f = full.tell_report();
    assert_eq!((f.total_received, f.total_sent), (2, 1));

    let mut e = engine();
    assert_eq!(e.read_tells(log.as_bytes()).unwrap(), 3);
    let r = e.tell_report();
    assert_eq!((r.total_received, r.total_sent), (2, 1));

    /// The first two lines, then a read failure.
    struct Broken<'a>(&'a [u8]);
    impl std::io::Read for Broken<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() {
                return Err(std::io::Error::other("disk gone"));
            }
            let n = self.0.len().min(buf.len());
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }
    let cut = log.match_indices('\n').nth(1).unwrap().0 + 1;
    let mut e = engine();
    assert!(e
        .read_tells(std::io::BufReader::new(Broken(&log.as_bytes()[..cut])))
        .is_err());
    assert_eq!(e.tell_report().total_received, 0, "nothing kept");
    assert_eq!(e.read_tells(log.as_bytes()).unwrap(), 3);
    let r = e.tell_report();
    assert_eq!((r.total_received, r.total_sent), (2, 1));
}
