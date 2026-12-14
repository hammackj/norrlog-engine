//! Builds and class levels: what the class panels and the meter's
//! build labels need of a character's classes.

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
}
