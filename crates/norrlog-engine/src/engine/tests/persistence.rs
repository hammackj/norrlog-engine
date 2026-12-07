//! Settings files, checkpoints and restoring from them.

use super::*;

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
                    "engine::tests::persistence::tick_writer_child",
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

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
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

/// An edit whose save failed was dropped from memory by the next edit of
/// the same file that saved: the engine took up the file's merge, which
/// never had it. Unsaved edits, removals included, are now kept and saved
/// with the next edit of that file, over what the file then holds.
#[test]
fn an_edit_that_failed_to_save_is_saved_with_the_next_one() {
    use norrlog_core::class::Class;
    let d = settings_dir("retry");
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
    let mut e = engine().with_settings_dir(Some(d.clone()));
    // Saved while the files were good: these are taken back below.
    e.set_buff_mark("Gone", Some(BuffMark::Aura)).unwrap();
    e.set_actor_mark("Gone", Some(player())).unwrap();
    e.set_actor_class("Gone", Some(Class::Bard)).unwrap();
    assert!(e.set_class_module("Rogue", false).unwrap());

    let files = [
        "buff-marks.json",
        "actor-marks.json",
        "actor-classes.json",
        "class-modules.json",
        "tasks.json",
        "sky-quests.json",
    ];
    for f in files {
        std::fs::write(d.join(f), "{ not json").unwrap();
    }
    // Every one of these applies, and fails to save.
    assert!(e.set_buff_mark("Gone", None).is_err());
    assert!(e.set_buff_mark("First", Some(BuffMark::Aura)).is_err());
    assert!(e.set_actor_mark("Gone", None).is_err());
    assert!(e.set_actor_mark("First", Some(player())).is_err());
    assert!(e.set_actor_class("Gone", None).is_err());
    assert!(e.set_actor_class("First", Some(Class::Cleric)).is_err());
    assert!(e.set_class_module("Rogue", true).is_err());
    assert!(e.set_class_module("Bard", false).is_err());
    assert!(e.define_task(task("First Cull")).is_err());
    assert!(e.define_sky_quest(sky("First Errand")).is_err());

    // Repaired: the files as another engine left them, with an edit of its
    // own, and still holding what this one took back.
    let write = |f: &str, v: serde_json::Value| {
        std::fs::write(d.join(f), serde_json::to_string(&v).unwrap()).unwrap()
    };
    write(
        "buff-marks.json",
        serde_json::json!({"gone": "aura", "theirs": "permanent"}),
    );
    write(
        "actor-marks.json",
        serde_json::json!({"gone": {"role": "player"}, "theirs": {"role": "player"}}),
    );
    write(
        "actor-classes.json",
        serde_json::json!({"gone": "Bard", "theirs": "Wizard"}),
    );
    write(
        "class-modules.json",
        serde_json::json!({"off": ["Rogue", "Monk"]}),
    );
    write(
        "tasks.json",
        serde_json::to_value([task("Their Cull")]).unwrap(),
    );
    write(
        "sky-quests.json",
        serde_json::to_value([sky("Their Errand")]).unwrap(),
    );

    // An unrelated edit of each file, which saves.
    e.set_buff_mark("Second", Some(BuffMark::Permanent))
        .unwrap();
    e.set_actor_mark("Second", Some(player())).unwrap();
    e.set_actor_class("Second", Some(Class::Rogue)).unwrap();
    assert!(e.set_class_module("Shaman", false).unwrap());
    e.define_task(task("Second Cull")).unwrap();
    e.define_sky_quest(sky("Second Errand")).unwrap();

    let check = |e: &Engine, who: &str| {
        let marks: Vec<String> = e.buff_marks().into_iter().map(|(n, _)| n).collect();
        assert_eq!(marks, ["first", "second", "theirs"], "{who}");
        let actors: Vec<String> = e.actor_marks().into_iter().map(|(n, _)| n).collect();
        assert_eq!(actors, ["first", "second", "theirs"], "{who}");
        let classes: Vec<(&str, Class)> = e
            .actor_classes
            .iter()
            .map(|(k, c)| (k.as_str(), *c))
            .collect();
        assert_eq!(
            classes,
            [
                ("first", Class::Cleric),
                ("second", Class::Rogue),
                ("theirs", Class::Wizard)
            ],
            "{who}"
        );
        let off: Vec<&str> = e.class_modules_off.iter().map(|s| s.as_str()).collect();
        assert_eq!(off, ["Bard", "Monk", "Shaman"], "{who}");
        let tasks: Vec<String> = e
            .quests
            .task_tracker()
            .definitions()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(tasks, ["First Cull", "Second Cull", "Their Cull"], "{who}");
        let quests: Vec<&str> = e
            .quests
            .sky_tracker()
            .definitions()
            .iter()
            .map(|q| q.name.as_str())
            .collect();
        assert_eq!(
            quests,
            ["Their Errand", "First Errand", "Second Errand"],
            "{who}"
        );
    };
    check(&e, "the engine that edited");
    check(&engine().with_settings_dir(Some(d.clone())), "reloaded");
    assert!(e.settings_errors().is_empty());
    std::fs::remove_dir_all(&d).unwrap();
}

/// Everything a settings directory decides, for comparing engines.
fn settings_state(e: &Engine) -> serde_json::Value {
    serde_json::json!({
        "buff_marks": e.buff_marks(),
        "actor_marks": e.actor_marks(),
        "actor_classes": e.actor_classes,
        "class_modules": e.class_modules(),
        "tasks": e.quests.task_tracker().definitions(),
        "sky_quests": e.quests.sky_tracker().definitions(),
        "settings_errors": e.settings_errors(),
    })
}

/// An engine moved to another settings directory kept the first one's
/// marks, classes, modules and definitions wherever the second had no file
/// of its own, its errors, and its unsaved edits.
#[test]
fn an_engine_moved_to_another_settings_directory_is_a_fresh_one_there() {
    use norrlog_core::class::Class;
    let player = || ActorMark {
        role: norrlog_core::roster::Role::Player,
        owner: None,
        merc_type: None,
    };
    let a = settings_dir("rebind-from");
    let mut e = engine().with_settings_dir(Some(a.clone()));
    e.set_buff_mark("Shield of Words", Some(BuffMark::Aura))
        .unwrap();
    e.set_actor_mark("Orrin", Some(player())).unwrap();
    e.set_actor_class("Orrin", Some(Class::Cleric)).unwrap();
    assert!(e.set_class_module("Rogue", false).unwrap());
    e.define_task(TaskDef {
        name: "Gnoll Cull".into(),
        steps: Vec::new(),
    })
    .unwrap();
    let mut q = norrlog_core::skyquest::seed_quests().remove(0);
    q.name = "Garrow's Errand".into();
    e.define_sky_quest(q).unwrap();
    // Errors in the first directory, read by moving to it again.
    std::fs::write(a.join("buff-marks.json"), "{ not json").unwrap();
    std::fs::write(a.join("actor-marks.json"), "{ not json").unwrap();
    e = e.with_settings_dir(Some(a.clone()));
    assert_eq!(e.settings_errors().len(), 2);

    // An empty directory, then one with files of its own and an error.
    let empty = settings_dir("rebind-empty");
    let full = settings_dir("rebind-full");
    std::fs::write(
        full.join("actor-marks.json"),
        r#"{"mirela": {"role": "player"}}"#,
    )
    .unwrap();
    std::fs::write(full.join("tasks.json"), "[]").unwrap();
    std::fs::write(full.join("class-modules.json"), "{ not json").unwrap();
    for (to, what) in [(&empty, "an empty directory"), (&full, "one with files")] {
        // An edit waiting to be saved in the first directory.
        assert!(e.set_buff_mark("Unsaved", Some(BuffMark::Aura)).is_err());
        let mut moved = e.with_settings_dir(Some(to.clone()));
        let fresh = engine().with_settings_dir(Some(to.clone()));
        assert_eq!(settings_state(&moved), settings_state(&fresh), "{what}");
        // The unsaved edit belonged to the first directory.
        moved
            .set_buff_mark("Spirit of Wolf", Some(BuffMark::Permanent))
            .unwrap();
        let marks: Vec<String> = moved.buff_marks().into_iter().map(|(n, _)| n).collect();
        assert_eq!(marks, ["spirit of wolf"], "{what}");
        std::fs::remove_file(to.join("buff-marks.json")).unwrap();
        // And back: as fresh on the first directory, too.
        e = moved.with_settings_dir(Some(a.clone()));
        let fresh = engine().with_settings_dir(Some(a.clone()));
        assert_eq!(
            settings_state(&e),
            settings_state(&fresh),
            "back from {what}"
        );
    }
    // Without a directory at all.
    let e = e.with_settings_dir(None);
    assert_eq!(
        settings_state(&e),
        settings_state(&engine()),
        "no directory"
    );
    for d in [a, empty, full] {
        std::fs::remove_dir_all(&d).unwrap();
    }
}
