//! Plane of Sky, quest lines and tasks, with their saved definitions.

use super::*;

impl Engine {
    /// The step-by-step guides to tick. Only the names they use are kept as
    /// the log is read, so set them before reading it; guides changed
    /// afterwards see only what is read from then on.
    pub fn set_guides(&mut self, guides: Vec<norrlog_core::guide::Guide>) {
        self.quests.set_guides(guides);
    }

    /// Progress on the guides set.
    pub fn guides(&self) -> norrlog_core::guide::GuideReport {
        self.quests.guides()
    }

    /// Where a tick on a guide's step belongs; see
    /// [`norrlog_core::guide::GuideTracker::tick_target`].
    pub fn guide_tick_target(&self, slug: &str, id: &str) -> norrlog_core::guide::StepRef {
        self.quests.guide_tracker().tick_target(slug, id)
    }

    /// Progress on the guides with the player's ticks, step ids by slug.
    pub fn guides_ticked(
        &self,
        ticks: &std::collections::HashMap<String, std::collections::HashSet<String>>,
    ) -> norrlog_core::guide::GuideReport {
        self.quests.guides_ticked(ticks)
    }

    /// The guide files for `game` in the settings directory, slug order:
    /// `guides/<game>/site/*.json`, as fetched from the item site, and
    /// `guides/<game>/*.json`, put there by hand, which win over the site's
    /// file of the same name. The files themselves, for the caller to key a
    /// checkpoint on.
    pub fn guide_files(settings: &std::path::Path, game: Game) -> Vec<std::path::PathBuf> {
        let dir = settings.join("guides").join(game.slug());
        let list = |d: &std::path::Path| -> Vec<std::path::PathBuf> {
            std::fs::read_dir(d)
                .map(|r| {
                    r.flatten()
                        .map(|e| e.path())
                        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "json"))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut by_slug = std::collections::BTreeMap::new();
        for p in list(&dir.join("site")).into_iter().chain(list(&dir)) {
            if let Some(slug) = p.file_stem().map(|s| s.to_string_lossy().into_owned()) {
                by_slug.insert(slug, p);
            }
        }
        by_slug.into_values().collect()
    }

    /// Read the guides for this game from the settings directory; see
    /// [`Engine::guide_files`]. A file that does not parse is skipped, and
    /// listed in [`Engine::settings_errors`].
    pub(super) fn load_guides(&mut self) {
        let Some(dir) = self.settings_dir.clone() else {
            return;
        };
        let mut guides = Vec::new();
        for p in Self::guide_files(&dir, self.game()) {
            let slug = p
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            match std::fs::read_to_string(&p)
                .map_err(|e| e.to_string())
                .and_then(|t| {
                    norrlog_core::guide::Guide::parse(&slug, &t).map_err(|e| e.to_string())
                }) {
                Ok(g) => guides.push(g),
                Err(e) => {
                    self.settings_errors
                        .insert(format!("guides/{}/{slug}.json", self.game().slug()), e);
                }
            }
        }
        self.quests.set_guides(guides);
    }

    /// Sky turn-ins seen in this log, for the history database.
    ///
    /// Each is identified by quest, time and
    /// [`occurrence`](norrlog_core::skyquest::SkyTurnIn::occurrence): turn-ins
    /// of one quest in the same second are told apart, and the same log
    /// parsed again gives the same records.
    pub fn sky_turn_ins(&self) -> Vec<norrlog_core::skyquest::SkyTurnIn> {
        self.quests.sky_tracker().turn_in_log()
    }

    /// Fold stored turn-in counts into a report.
    ///
    /// `stored` is (quest, count, most recent) per quest. The tracker only
    /// knows the log in front of it. Counts kept in history span every log
    /// ever parsed, so where history knows more it wins — a quest turned in
    /// five times last week should not read as new because the log rotated.
    ///
    /// The count and the most recent time are merged separately: the higher
    /// count, and the later time, whichever side each comes from.
    pub fn apply_stored_turn_ins(report: &mut SkyReport, stored: &[(String, u32, i64)]) {
        for q in report.quests.iter_mut() {
            if let Some((_, count, last)) = stored.iter().find(|(n, _, _)| n == &q.name) {
                q.completed = q.completed.max(*count);
                if *count > 0 {
                    q.last_completed = q.last_completed.max(Some(*last));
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

    /// Add or replace a Sky quest definition, and persist the catalogue.
    ///
    /// The change applies at once. An error means it could not be saved: it
    /// stays in effect, and is saved with the next edit of the same file
    /// that saves (see "Saving" on [`Engine::with_settings_dir`]); the file
    /// keeps what it last held until then.
    pub fn define_sky_quest(&mut self, def: SkyQuestDef) -> anyhow::Result<()> {
        self.quests.sky_tracker_mut().define(def.clone());
        // No file yet means the built-in table, as loading reads it.
        let saved = self.save_edit(
            "sky-quests.json",
            |u| &mut u.sky_quests,
            norrlog_core::skyquest::seed_quests,
            def.name.clone(),
            def,
            |defs: &mut Vec<SkyQuestDef>, name, def| match defs.iter_mut().find(|d| d.name == name)
            {
                Some(d) => *d = def,
                None => defs.push(def),
            },
        )?;
        if let Some(defs) = saved {
            self.quests.sky_tracker_mut().set_definitions(defs);
        }
        Ok(())
    }

    pub(super) fn load_sky_quests(&mut self) {
        // No file yet, or one that cannot be read: the seeded table.
        let defs = match self.load_settings::<Vec<SkyQuestDef>>("sky-quests.json") {
            Loaded::Read(defs) => defs,
            Loaded::Absent | Loaded::Failed => norrlog_core::skyquest::seed_quests(),
        };
        self.quests.sky_tracker_mut().set_definitions(defs);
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
        // Every character's ticks share the file: read, change and write it
        // as one step, and never over a file that could not be read.
        let Some(path) = self.questline_ticks_path() else {
            anyhow::bail!("no config directory to keep ticks in");
        };
        crate::settings::update(
            &path,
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

    /// Seed a task's objectives, and persist them.
    ///
    /// The change applies at once. An error means it could not be saved: it
    /// stays in effect, and is saved with the next edit of the same file
    /// that saves (see "Saving" on [`Engine::with_settings_dir`]); the file
    /// keeps what it last held until then.
    pub fn define_task(&mut self, def: TaskDef) -> anyhow::Result<()> {
        self.quests.task_tracker_mut().define(def.clone());
        // No file yet means the seeded table, as loading reads it.
        let saved = self.save_edit(
            "tasks.json",
            |u| &mut u.tasks,
            norrlog_core::task::seed_definitions,
            def.name.to_lowercase(),
            def,
            |defs: &mut Vec<TaskDef>, key, def| {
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

    /// Hand-seeded task definitions, from `tasks.json`. Separate from the
    /// log entirely: the client never states a task's objectives, so this
    /// is knowledge the player supplies and must not be lost on restart.
    ///
    /// The catalogue is replaced, not added to, so an engine moved to
    /// another settings directory keeps none of the last one's.
    pub(super) fn load_task_defs(&mut self) {
        let defs = if self.settings_dir.is_none() {
            // Kept in memory only: none until one is defined.
            Vec::new()
        } else {
            match self.load_settings::<Vec<TaskDef>>("tasks.json") {
                Loaded::Read(defs) => defs,
                // No file yet: ship the known task so a fresh install is
                // useful. One that cannot be read is not in effect, and the
                // same table stands in for it until it is repaired.
                Loaded::Absent | Loaded::Failed => norrlog_core::task::seed_definitions(),
            }
        };
        self.quests.task_tracker_mut().set_definitions(defs);
    }
}
