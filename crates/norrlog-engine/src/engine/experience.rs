//! Levels, the experience bar, builds and class levels.

use super::*;

impl Engine {
    /// The class trio in effect at `now`, as "WAR/DRU/BRD".
    ///
    /// Empty until the detector has three classes' worth of evidence, so early
    /// kills stay honestly unattributed rather than being credited to whatever
    /// build the character later became.
    /// A day either side, matching the window the live class panel uses.
    ///
    /// Narrower windows read as more precise but are not: a build changes
    /// every few days at most, while the evidence for a class that casts
    /// nothing — Warrior, whose skills are long since capped and therefore
    /// silent — arrives only every few hours. Too tight a window simply loses
    /// it, and a shared-spell class takes the slot instead.
    pub fn build_label(&self, at: i64) -> String {
        let trio = self.current_loadout(at);
        if trio.len() < 3 {
            return String::new();
        }
        trio.iter()
            .map(|c| c.abbrev())
            .collect::<Vec<_>>()
            .join("/")
    }

    /// The classes believed active at a moment, in canonical order.
    ///
    /// Canonical order, not the order the evidence happened to arrive in. The
    /// label built from this is a grouping key: a spell set named
    /// "WAR / BRD / DRU" and another named "WAR / DRU / BRD - Buffs" describe
    /// the same build, and ordering by whichever was loaded last split one
    /// build into two in the kill history.
    ///
    /// A declared spell set answers first. `trio_around` reaches the same
    /// verdict when one exists — it consults the same table — but gets there
    /// by tallying every piece of class evidence ever recorded, cloning a
    /// reason string per entry, to attach scores and reasons that neither
    /// caller here ever reads. On this character that is a full scan of tens
    /// of thousands of observations, and `summarise` runs it once per row: a
    /// 300-fight page cost two seconds, a build-filtered query forty-five,
    /// all of it under the engine lock that the live tail also wants.
    pub(super) fn current_loadout(&self, at: i64) -> Vec<norrlog_core::class::Class> {
        let mut trio = self
            .classes
            .declared_trio(at, 24 * 3600)
            .unwrap_or_else(|| {
                // Nothing declared near this moment: fall back to weighing the
                // evidence, which is what the scores exist for.
                self.classes
                    .trio_around(at, 24 * 3600)
                    .into_iter()
                    .map(|c| c.class)
                    .collect()
            });
        trio.sort_by_key(|c| c.index());
        trio
    }

    /// Apply levels the player entered, from the history database.
    pub fn set_stated_level(&mut self, class: norrlog_core::class::Class, level: u32, at: i64) {
        self.class_levels.set_stated(class, level, at);
    }

    /// Tell the bestiary what level the character was before this log opened.
    ///
    /// Nothing in a log states your level; it is only ever learned from a
    /// level-up line. So the first log the daemon reads is fine, and every log
    /// after a roll is not — the client opens a new file mid-session and the
    /// character will not level again for hours, during which every swing
    /// would be filed against level 0.
    ///
    /// That matters more now that these rows persist. Filed at 0 they do not
    /// merely read wrong, they key wrong: `(character, level, stance)` is the
    /// pairing, so the same fights split into an "unknown level" row that no
    /// later log will ever join up with. Seeding from what the store already
    /// knows keeps one pairing one row across a roll.
    /// Set what the experience bar shows now, or clear it with `None`.
    /// Returns what was recorded, for the caller to save.
    ///
    /// A NaN or infinite reading is refused and nothing changes.
    pub fn set_xp_bar(&mut self, stated: Option<f64>) -> Result<Option<XpBar>, NonFiniteXpBar> {
        if let Some(bad) = stated.filter(|s| !s.is_finite()) {
            return Err(NonFiniteXpBar(bad));
        }
        self.xp_ding = None;
        self.xp_bar_moved = false;
        self.xp_bar = stated.map(|stated| XpBar {
            level: self.exp.current_record().level.unwrap_or(0),
            stated: stated.clamp(0., 100.),
            counted: self.exp.current_percent(),
        });
        Ok(self.xp_bar)
    }

    /// Move the bar reading on to `level`, standing at `stated` with the
    /// log's count as it is now. A reading made once then holds level after
    /// level: the log's own count starts every level at the gain that
    /// crossed it, which it can only split by guessing where the old level
    /// stood, and came out 0.162% short on live EQ.
    pub(super) fn carry_xp_bar(&mut self, level: u32, stated: f64) {
        self.xp_bar = Some(XpBar {
            level,
            stated: stated.clamp(0., 100.),
            counted: self.exp.current_percent(),
        });
        self.xp_bar_moved = true;
    }

    /// The bar reading, when it has moved on by itself since this was last
    /// asked, for the caller to save.
    pub fn take_moved_xp_bar(&mut self) -> Option<Option<XpBar>> {
        std::mem::take(&mut self.xp_bar_moved).then_some(self.xp_bar)
    }

    /// The bar reading when it has moved on by itself and not been saved
    /// since, without marking it saved: for a caller that marks it with
    /// [`Engine::moved_xp_bar_saved`] only once the save has gone through,
    /// so a failed save is tried again.
    pub fn moved_xp_bar(&self) -> Option<Option<XpBar>> {
        self.xp_bar_moved.then_some(self.xp_bar)
    }

    /// `saved` (from [`Engine::moved_xp_bar`]) is saved. The reading stays
    /// to be saved if it has moved again since.
    pub fn moved_xp_bar_saved(&mut self, saved: Option<XpBar>) {
        if self.xp_bar == saved {
            self.xp_bar_moved = false;
        }
    }

    /// Kills to the next level at this level's experience per kill.
    pub(super) fn kills_to_next_level(&self) -> Option<u32> {
        let r = self.exp.current_record();
        let per_kill = r.percent_per_kill();
        (per_kill > 0.).then(|| ((100. - self.xp_percent()).max(0.) / per_kill).ceil() as u32)
    }

    /// A bar reading saved earlier, as [`Engine::set_xp_bar`] recorded it.
    ///
    /// A reading with a NaN or infinite percentage is refused and nothing
    /// changes.
    pub fn restore_xp_bar(&mut self, bar: XpBar) -> Result<(), NonFiniteXpBar> {
        if !bar.stated.is_finite() {
            return Err(NonFiniteXpBar(bar.stated));
        }
        if !bar.counted.is_finite() {
            return Err(NonFiniteXpBar(bar.counted));
        }
        self.xp_bar = Some(bar);
        Ok(())
    }

    /// Whether the bar reading is about the level now in progress. A level
    /// gained since starts from zero, where the log's own count is right.
    pub(super) fn xp_bar_applies(&self) -> bool {
        self.xp_bar
            .is_some_and(|b| b.level == self.exp.current_record().level.unwrap_or(0))
    }

    /// Progress through the level, from the bar reading when it applies.
    pub(super) fn xp_percent(&self) -> f64 {
        let counted = self.exp.current_percent();
        match self.xp_bar {
            Some(b) if self.xp_bar_applies() => (b.stated + counted - b.counted).clamp(0., 100.),
            _ => counted,
        }
    }

    /// Time to the next level at the current rate, from the bar reading
    /// when it applies: the log's own count would promise a level too late.
    pub(super) fn seconds_to_next_level(&self, now: i64) -> Option<i64> {
        if !self.xp_bar_applies() {
            return self.exp.seconds_to_next_level(now);
        }
        let rate = self.exp.current_rate_per_hour(now);
        (rate > 0.).then(|| ((100. - self.xp_percent()).max(0.) / rate * 3600.) as i64)
    }

    pub fn set_known_level(&mut self, level: u32) {
        if level > 0 {
            self.combat.bestiary_mut().on_level(level);
        }
    }

    /// Per-class levels, and whether a `/who` would settle anything.
    /// This game's level cap.
    pub fn level_cap(&self) -> u32 {
        self.class_levels.cap()
    }

    pub fn class_level_report(&self) -> norrlog_core::classlevel::ClassLevelReport {
        self.class_levels.report(
            &self.current_loadout(self.now()),
            &self.classes.classes_ever_declared(),
        )
    }

    /// The level the engine holds for `class` and the log time of its
    /// evidence, declared or in the loadout or not.
    ///
    /// [`Self::class_level_report`] lists only classes the character has
    /// declared or has loaded now, so a class with evidence in the log
    /// outside both is missing from it. Use this to compare a level from
    /// elsewhere (a stored manual level, say) against what the log has
    /// established for that class. See
    /// [`norrlog_core::classlevel::ClassLevelTracker::class_level`] for what
    /// an unplayed class reads as.
    pub fn class_level(
        &self,
        class: norrlog_core::class::Class,
    ) -> Option<norrlog_core::classlevel::ClassLevel> {
        self.class_levels.class_level(class)
    }

    /// Every class with evidence in the last day, ranked, including the ones
    /// the trio selection rejected.
    pub fn class_ranking(&self) -> Vec<norrlog_core::class::ClassScore> {
        let now = self.now();
        self.classes.ranked_in_window(now - 24 * 3600, now)
    }

    /// Completed levels, each labelled with the build that earned it.
    ///
    /// The label is derived here rather than stamped at level-up so it can use
    /// evidence from the whole log, including after the level ended. Taken
    /// from the level's midpoint, which is more representative than either
    /// edge — a level that straddles a respec is reported as whichever build
    /// it mostly was, and the neighbouring levels show the change.
    pub(super) fn levels_with_build(&self) -> Vec<LevelRecord> {
        self.exp
            .completed_levels()
            .iter()
            .cloned()
            .map(|mut r| {
                let mid = r
                    .ended
                    .map_or(r.started, |e| r.started + (e - r.started) / 2);
                r.build = self.build_label(mid);
                r
            })
            .collect()
    }

    /// Full experience report: per-level history plus the best zones and mobs.
    pub fn experience_report(&self, now: i64) -> ExperienceReport {
        let rate = self.exp.current_rate_per_hour(now);
        let cur = self.exp.current_record();
        ExperienceReport {
            current_level: self.exp.current_level(),
            current_percent: self.xp_percent(),
            counted_percent: cur.percent,
            calibrated: self.xp_bar_applies(),
            current_kills: cur.kills,
            current_seconds: cur.seconds,
            rate_per_hour: rate,
            seconds_to_next_level: self.seconds_to_next_level(now),
            average_seconds_per_level: self.exp.average_seconds_per_level(),
            average_kills_per_level: self.exp.average_kills_per_level(),
            levels: self.levels_with_build(),
            // A zone visited only briefly yields a rate built on noise.
            best_zones: self.exp.zones_by_rate(10 * 60),
            best_mobs: self.exp.mobs_by_exp_per_kill(5),
            aa_earned: self.exp.aa_earned(),
            aa_unspent: self.exp.aa_unspent(),
            aa_spent: self.exp.aa_spent_total(),
            aa_unlogged: self.exp.aa_unlogged().0,
            aa_unlogged_cost_max: self.exp.aa_unlogged().1,
            aa_per_hour: self.exp.aa_per_hour(now, AA_RATE_WINDOW),
            aa_window_seconds: AA_RATE_WINDOW,
            aa_lifetime_per_hour: self.exp.aa_lifetime_per_hour(),
            aa_zones: self.exp.zones_by_aa_rate(10 * 60),
            aa_purchases: self.exp.aa_purchases(),
            aa_potions_used: self.exp.aa_potions_used(),
            aa_potion_charges: self.exp.aa_potion_charges(),
            aa_potion_active: self.exp.aa_potion_likely_active(),
            aa_gains_doubled: self.exp.aa_gains_doubled(),
            aa_gains_normal: self.exp.aa_gains_normal(),
            aa_doubled_share: self.exp.aa_doubled_share(),
            aa_effective_multiplier: self.exp.aa_effective_multiplier(),
            aa_doubled_unaccounted: self.exp.aa_doubled_unaccounted(),
        }
    }
}
