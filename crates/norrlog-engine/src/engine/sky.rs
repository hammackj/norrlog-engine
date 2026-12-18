//! The Plane of Sky quests (EverQuest Legends), with their saved definitions.

use super::*;
use norrlog_core::skyquest::{SkyQuestDef, SkyReport};

impl Engine {
    /// Sky turn-ins seen in this log, for the history database.
    ///
    /// Each is identified by quest, time and
    /// [`occurrence`](norrlog_core::skyquest::SkyTurnIn::occurrence): turn-ins
    /// of one quest in the same second are told apart, and the same log
    /// parsed again gives the same records.
    pub fn sky_turn_ins(&self) -> Vec<norrlog_core::skyquest::SkyTurnIn> {
        self.sky.turn_in_log()
    }

    /// Per Sky item: how many reached your bags and how many were handed
    /// in, in this log. See [`norrlog_core::skyquest::SkyTracker::balances`].
    pub fn sky_balances(&self) -> Vec<(String, u32, u32)> {
        self.sky.balances()
    }

    /// Fold stored turn-in counts into a report.
    ///
    /// `stored` is (quest, count, most recent) per quest. The tracker only
    /// knows the log in front of it; counts kept in history span every log
    /// ever read, so where history knows more it wins. The count and the most
    /// recent time are merged separately.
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

    /// Progress on every Sky quest, for the classes played now and before.
    pub fn sky_report(&self) -> SkyReport {
        let now: Vec<String> = self
            .classes
            .current_trio(self.now(), 24 * 3600)
            .into_iter()
            .map(|c| c.class.name().to_string())
            .collect();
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
        self.sky.report_for(&now, &played)
    }

    /// The quest table: `sky-quests.json` in the settings directory when
    /// there is one that reads, else the built-in table.
    pub(super) fn load_sky_quests(&mut self) {
        let defs = match self.load_settings::<Vec<SkyQuestDef>>("sky-quests.json") {
            Loaded::Read(defs) => defs,
            Loaded::Absent | Loaded::Failed => norrlog_core::skyquest::seed_quests(),
        };
        self.sky.set_definitions(defs);
    }
}
