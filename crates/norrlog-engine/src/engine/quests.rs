//! Plane of Sky, quest lines and tasks, with their saved definitions.

use super::*;

impl Engine {
    /// Plane of Sky quest progress, flagged against the character's classes.
    /// Sky turn-ins seen in this log, for the history database.
    pub fn sky_turn_ins(&self) -> Vec<(String, i64)> {
        self.quests.sky_tracker().turn_in_log()
    }

    /// Fold stored turn-in counts into a report.
    ///
    /// The tracker only knows the log in front of it. Counts kept in history
    /// span every log ever parsed, so where history knows more it wins — a
    /// quest turned in five times last week should not read as new because
    /// the log rotated.
    pub fn apply_stored_turn_ins(report: &mut SkyReport, stored: &[(String, u32, i64)]) {
        for q in report.quests.iter_mut() {
            if let Some((_, count, last)) = stored.iter().find(|(n, _, _)| n == &q.name) {
                if *count > q.completed {
                    q.completed = *count;
                    q.last_completed = Some(*last);
                }
            }
        }
    }

    pub fn sky_report(&self) -> SkyReport {
        let now = self.current_class_names();
        // Every class ever put in a loadout, so a respec does not hide the
        // sets you were part-way through collecting for the old one.
        let mut played: Vec<String> = self
            .classes
            .classes_ever_declared()
            .into_iter()
            .map(|c| c.name().to_string())
            .collect();
        for c in &now {
            if !played.contains(c) {
                played.push(c.clone());
            }
        }
        self.quests.sky_tracker().report_for(&now, &played)
    }

    /// The character's current classes by full name, for matching against
    /// data keyed on class ("Warrior", not "WAR").
    pub(super) fn current_class_names(&self) -> Vec<String> {
        self.classes
            .current_trio(self.now(), 24 * 3600)
            .into_iter()
            .map(|c| c.class.name().to_string())
            .collect()
    }

    /// Add or replace a Sky quest definition, and persist the catalogue.    ///
    /// The change applies at once. An error means it could not be saved: it
    /// holds until the engine is dropped, and the file keeps what it last
    /// held.
    pub fn define_sky_quest(&mut self, def: SkyQuestDef) -> anyhow::Result<()> {
        self.quests.sky_tracker_mut().define(def.clone());
        // No file yet means the built-in table, as loading reads it.
        let saved = self.update_settings(
            "sky-quests.json",
            norrlog_core::skyquest::seed_quests,
            |defs: &mut Vec<SkyQuestDef>| match defs.iter_mut().find(|d| d.name == def.name) {
                Some(d) => *d = def,
                None => defs.push(def),
            },
        )?;
        if let Some(defs) = saved {
            self.quests.sky_tracker_mut().set_definitions(defs);
        }
        Ok(())
    }

    pub(super) fn sky_path(&self) -> Option<std::path::PathBuf> {
        // Hand-made state, not derived: this is a correction nothing can
        // regenerate, so it goes to the config directory rather than beside
        // the rebuildable database. See [`Engine::with_settings_dir`].
        self.settings_file("sky-quests.json")
    }

    pub(super) fn load_sky_quests(&mut self) {
        let Some(path) = self.sky_path() else { return };
        let Ok(text) = std::fs::read_to_string(&path) else {
            // No file yet: keep the seeded table.
            return;
        };
        match serde_json::from_str::<Vec<SkyQuestDef>>(&text) {
            Ok(defs) => self.quests.sky_tracker_mut().set_definitions(defs),
            Err(_) => {
                eprintln!("[norrlogd] sky-quests.json is unreadable; using the built-in table")
            }
        }
    }

    /// What the log has said that the quest lines can use.
    /// Everything the log shows dying at or after `since`, in your fights,
    /// as [`norrlog_core::questline::kill_key`]s.
    pub fn killed_since(&self, since: i64) -> std::collections::HashSet<String> {
        self.encounters
            .iter()
            .chain(self.tracker.current())
            .filter(|e| e.end >= since)
            .flat_map(|e| &e.deaths)
            .filter(|d| d.timestamp >= since)
            .map(|d| norrlog_core::questline::kill_key(&d.victim))
            .collect()
    }

    pub fn questline_evidence(&self) -> norrlog_core::questline::Evidence {
        self.quests.questline_evidence().clone()
    }

    /// Quest-line lines ticked by hand, by character then line id. A tick is
    /// the player's word and nothing can regenerate it, so it goes to the
    /// config directory. See [`Engine::with_settings_dir`].
    pub(super) fn questline_ticks_path(&self) -> Option<std::path::PathBuf> {
        self.settings_file("questline-ticks.json")
    }

    /// Every character's ticks: none when there is no file yet, an error
    /// when there is one that cannot be read, so it is never written over.
    pub(super) fn read_questline_ticks(
        &self,
    ) -> anyhow::Result<std::collections::BTreeMap<String, std::collections::BTreeSet<String>>>
    {
        let Some(path) = self.questline_ticks_path() else {
            return Ok(Default::default());
        };
        match crate::settings::read_optional(&path)? {
            None => Ok(Default::default()),
            Some(t) => serde_json::from_str(&t).map_err(|e| {
                anyhow::anyhow!("{} is not valid ({e}); it is left as it is", path.display())
            }),
        }
    }

    /// This character's hand ticks; none if the file cannot be read.
    pub fn questline_ticks(&self) -> std::collections::BTreeSet<String> {
        self.read_questline_ticks()
            .unwrap_or_default()
            .remove(&self.player.to_lowercase())
            .unwrap_or_default()
    }

    /// Tick or untick a line for this character.
    pub fn set_questline_tick(&self, line: &str, on: bool) -> anyhow::Result<()> {
        if self.questline_ticks_path().is_none() {
            anyhow::bail!("no config directory to keep ticks in");
        }
        // Every character's ticks share the file: read, change and write it
        // as one step, and never over a file that could not be read.
        self.update_settings(
            "questline-ticks.json",
            Default::default,
            |all: &mut std::collections::BTreeMap<String, std::collections::BTreeSet<String>>| {
                let mine = all.entry(self.player.to_lowercase()).or_default();
                if on {
                    mine.insert(line.to_string());
                } else {
                    mine.remove(line);
                }
            },
        )?;
        Ok(())
    }

    /// Tasks and achievements, with what is still to do judged at
    /// [`Engine::now`]: the newest line of any kind, and the time since it
    /// while following live, so a weekly reset passes without a task line.
    pub fn task_report(&self) -> TaskReport {
        self.quests.task_tracker().report_at(self.now())
    }

    /// Seed a task's objectives, and persist them.    ///
    /// The change applies at once. An error means it could not be saved: it
    /// holds until the engine is dropped, and the file keeps what it last
    /// held.
    pub fn define_task(&mut self, def: TaskDef) -> anyhow::Result<()> {
        self.quests.task_tracker_mut().define(def.clone());
        // No file yet means the seeded table, as loading reads it.
        let saved = self.update_settings(
            "tasks.json",
            norrlog_core::task::seed_definitions,
            |defs: &mut Vec<TaskDef>| {
                let key = def.name.to_lowercase();
                match defs.iter_mut().find(|d| d.name.to_lowercase() == key) {
                    Some(d) => *d = def,
                    None => defs.push(def),
                }
                defs.sort_by(|a, b| a.name.cmp(&b.name));
            },
        )?;
        if let Some(defs) = saved {
            self.quests.task_tracker_mut().set_definitions(defs);
        }
        Ok(())
    }

    /// Where hand-seeded task definitions live between runs.
    ///
    /// Separate from the log entirely: the client never states a task's
    /// objectives, so this is knowledge the player supplies and we must not
    /// lose on restart.
    pub(super) fn task_defs_path(&self) -> Option<std::path::PathBuf> {
        // Hand-made state, not derived: this is a correction nothing can
        // regenerate, so it goes to the config directory rather than beside
        // the rebuildable database. See [`Engine::with_settings_dir`].
        self.settings_file("tasks.json")
    }

    pub(super) fn load_task_defs(&mut self) {
        let Some(path) = self.task_defs_path() else {
            return;
        };
        let defs: Vec<TaskDef> = match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(d) => d,
                Err(_) => {
                    eprintln!("[norrlogd] tasks.json is unreadable; using defaults");
                    Vec::new()
                }
            },
            // No file yet: ship the known task so a fresh install is useful.
            Err(_) => norrlog_core::task::seed_definitions(),
        };
        for d in defs {
            self.quests.task_tracker_mut().define(d);
        }
    }
}
