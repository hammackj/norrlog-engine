//! Replay timers: when each mission, or any other task with a replay timer,
//! can be requested again.
//!
//! The game says so twice. When a timer starts:
//!
//! ```text
//! You have received a replay timer for 'Final Fugue': 0d:5h:59m:58s remaining.
//! ```
//!
//! and, later, when it restates one that is still running:
//!
//! ```text
//! 'Final Fugue' replay timer:  0d:1h:54m:3s remaining.
//! ```
//!
//! Each gives the time left, so the moment it runs out is the line's time
//! plus that. The latest line about a task wins.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// How long a timer that has run out stays listed, as ready to do again.
pub const READY_FOR: i64 = 24 * 3_600;

/// One task's replay timer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplayTimer {
    pub task: String,
    /// When the timer started, if this log saw it start.
    pub set_at: Option<i64>,
    /// When the task can be requested again.
    pub ready_at: i64,
    /// The last line that stated it.
    pub seen_at: i64,
}

/// The replay timers, as of `now`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplayReport {
    pub now: i64,
    /// Still running, the soonest ready first.
    pub running: Vec<ReplayTimer>,
    /// Run out within [`READY_FOR`], the most recent first.
    pub ready: Vec<ReplayTimer>,
}

/// Every replay timer the log has stated, by task.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReplayTracker {
    timers: HashMap<String, ReplayTimer>,
}

impl ReplayTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// A line stating `task`'s timer at `timestamp`, `remaining` seconds left.
    pub fn on_timer(&mut self, timestamp: i64, task: &str, remaining: i64, set: bool) {
        let t = self
            .timers
            .entry(task.to_string())
            .or_insert_with(|| ReplayTimer {
                task: task.to_string(),
                ..ReplayTimer::default()
            });
        if set {
            t.set_at = Some(timestamp);
        }
        t.ready_at = timestamp + remaining.max(0);
        t.seen_at = timestamp;
    }

    pub fn report(&self, now: i64) -> ReplayReport {
        let mut running: Vec<ReplayTimer> = Vec::new();
        let mut ready: Vec<ReplayTimer> = Vec::new();
        for t in self.timers.values() {
            if t.ready_at > now {
                running.push(t.clone());
            } else if now - t.ready_at <= READY_FOR {
                ready.push(t.clone());
            }
        }
        running.sort_by(|a, b| a.ready_at.cmp(&b.ready_at).then(a.task.cmp(&b.task)));
        ready.sort_by(|a, b| b.ready_at.cmp(&a.ready_at).then(a.task.cmp(&b.task)));
        ReplayReport {
            now,
            running,
            ready,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Event, Parser};

    fn timer(line: &str) -> (String, i64, bool) {
        match Parser::new("Tharn").parse_line(line).unwrap().event {
            Event::ReplayTimer {
                task,
                remaining,
                set,
            } => (task, remaining, set),
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn both_lines_read_with_the_time_left() {
        assert_eq!(
            timer("[Sat Dec 05 20:00:00 2026] You have received a replay timer for 'Shar'Drahn': 0d:5h:59m:58s remaining."),
            ("Shar'Drahn".to_string(), 5 * 3_600 + 59 * 60 + 58, true)
        );
        assert_eq!(
            timer("[Sat Dec 05 20:00:00 2026] 'Scrykin Make 'Em Crykin' replay timer:  1d:0h:2m:3s remaining."),
            ("Scrykin Make 'Em Crykin".to_string(), 86_400 + 123, false)
        );
    }

    #[test]
    fn running_soonest_first_then_ready_for_a_day() {
        let mut t = ReplayTracker::new();
        t.on_timer(1_000, "Final Fugue", 6 * 3_600, true);
        t.on_timer(2_000, "Queen of Thorns", 600, true);
        t.on_timer(0, "Colossus", 100, true);
        let r = t.report(2_100);
        let names = |v: &[ReplayTimer]| v.iter().map(|t| t.task.clone()).collect::<Vec<_>>();
        assert_eq!(names(&r.running), ["Queen of Thorns", "Final Fugue"]);
        assert_eq!(names(&r.ready), ["Colossus"]);
        assert_eq!(r.running[1].ready_at, 1_000 + 6 * 3_600);
        // A day after it ran out, it is no longer listed.
        assert!(t
            .report(100 + READY_FOR + 1)
            .ready
            .iter()
            .all(|t| t.task != "Colossus"));
    }

    #[test]
    fn a_restatement_moves_the_time_and_keeps_when_it_started() {
        let mut t = ReplayTracker::new();
        t.on_timer(1_000, "Final Fugue", 6 * 3_600, true);
        t.on_timer(5_000, "Final Fugue", 3_600, false);
        let r = t.report(5_000);
        assert_eq!(r.running[0].set_at, Some(1_000));
        assert_eq!(r.running[0].ready_at, 8_600);
        // Seen only restated: when it started is not known.
        t.on_timer(5_000, "Colossus", 60, false);
        assert_eq!(t.report(5_000).running[0].set_at, None);
    }
}
