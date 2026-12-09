//! Task and achievement tracking, with quest dialogue capture.
//!
//! # What the client tells us, and what it does not
//!
//! ```text
//! You have been assigned the task 'Renouncing Your Faith'.
//! Your task 'Renouncing Your Faith' has been updated.
//! ```
//!
//! That is all. No objective text, no "step 2 of 5", no completion message.
//! Each "has been updated" is exactly one step completed — verified against
//! independent data, since the weekly boss tasks tick at the same second as the
//! parsed kill.
//!
//! # Working out *which* step
//!
//! A bare step count cannot say which objective was met. But most steps are
//! "kill X", and kills are already parsed — so when a step definition names a
//! target, the update is matched against kills in the seconds before it. That
//! turns "1 step done" into "step 2 (kill Innoruuk) done, step 1 outstanding",
//! which is the difference between a counter and something you can write a
//! guide from.
//!
//! Step definitions cannot be derived from the log; they are seeded by hand
//! (see [`TaskTracker::define`]) and persisted by the caller.
//!
//! # Dialogue
//!
//! Quest text is ordinary say-channel chat, so it is captured in a rolling
//! buffer and attached to whichever task is assigned or advanced next. Only
//! the player's own conversation is kept: their lines, and the replies of
//! whoever they hailed. A town's say channel is mostly merchants greeting
//! other people, other players hailing the same giver and creatures
//! barking, and a task picked up there would otherwise carry all of it. NPC
//! prompts carry `[bracketed keywords]`, which are extracted separately as
//! they are the actual steps a guide would list.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// How far back to look for the kill that satisfied a step.
const STEP_KILL_WINDOW: i64 = 30;

/// How long quest dialogue stays eligible to attach to a task.
///
/// Generous: a hail-and-keyword conversation runs over a minute or two before
/// the task is finally handed out.
const DIALOGUE_WINDOW: i64 = 300;

/// How long after the player last spoke a reply from the one they hailed
/// still counts as part of the conversation. A turn-in is answered after the
/// player has walked up and opened the trade window, so it is not seconds.
const CONVERSATION_WINDOW: i64 = 120;

/// How soon after a bare "Hail" the first reply has to come for its speaker
/// to be taken as the one hailed. The client writes the reply at once; a
/// merchant greeting somebody else a few seconds on is not it.
const BARE_HAIL_REPLY: i64 = 3;

/// Who the player is talking to: the name they hailed, lower-cased, or `None`
/// until the first reply to a bare "Hail" says who, and when they last spoke.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
struct Conversation {
    with: Option<String>,
    last: i64,
}

/// Whether a line the player said is a marker for a mapping tool rather than
/// something said to anyone: `-- EQCartographer Start`, `--EQLCartographer--
/// Banker`, `-- EQLDB -- Mark NPC`, `EQCartographer MARK start`. Said to
/// stamp a spot in the log, they would otherwise land in a task's dialogue.
fn is_marker(text: &str) -> bool {
    text.trim_start().starts_with("--") || text.to_ascii_lowercase().contains("cartographer")
}

/// The name in a hail: `Some(Some(name))` for "Hail, Voidling",
/// `Some(None)` for a bare "Hail", `None` for anything that is not a hail.
fn hailed(text: &str) -> Option<Option<String>> {
    let head = text.get(..4)?;
    if !head.eq_ignore_ascii_case("hail") {
        return None;
    }
    let rest = &text[4..];
    if rest.starts_with(|c: char| c.is_alphanumeric()) {
        return None; // "Hailstones", not a hail.
    }
    let name = rest
        .trim_start_matches([',', ' '])
        .trim_end_matches(['.', '!', '?', ' ']);
    Some((!name.is_empty()).then(|| name.to_lowercase()))
}

/// Whether `later` is no earlier than `earlier` and at most `window`
/// seconds after it. Both ends are checked: when the log's clock goes back,
/// a line written earlier can carry the later time, and a one-sided
/// `later - earlier <= window` takes a whole hour backwards for "within".
fn within(earlier: i64, later: i64, window: i64) -> bool {
    later
        .checked_sub(earlier)
        .is_some_and(|d| (0..=window).contains(&d))
}

/// A defined objective within a task.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskStepDef {
    pub description: String,
    /// The creature whose death satisfies this step, when it is a kill step.
    /// Matched case-insensitively against the victim's name.
    #[serde(default)]
    pub kill_target: Option<String>,
}

/// A hand-seeded description of a task's objectives.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskDef {
    pub name: String,
    pub steps: Vec<TaskStepDef>,
}

/// One completed step, with whatever we could work out about which it was.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepCompletion {
    pub at: i64,
    /// Index into the task definition, when it could be identified.
    pub step_index: Option<usize>,
    /// What was killed at that moment, if anything.
    pub killed: Option<String>,
}

/// A line of quest dialogue.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogueLine {
    pub at: i64,
    pub speaker: String,
    pub text: String,
    /// `[bracketed keywords]` offered by an NPC — the prompts a guide lists.
    pub keywords: Vec<String>,
}

/// One task and its progress.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRecord {
    pub name: String,
    pub assigned: Option<i64>,
    pub completions: Vec<StepCompletion>,
    pub weekly: bool,
    /// Objectives, when the task has been defined.
    pub steps: Vec<TaskStepDef>,
    /// Quest text captured around assignment and progress.
    pub dialogue: Vec<DialogueLine>,
    /// Still to do, as of when the report was built; see [`Self::outstanding`].
    ///
    /// Carried on the record rather than left for the caller, because deciding
    /// it needs the weekly reset rule, and a second copy of that rule in a
    /// front end is one that will eventually disagree with this one.
    #[serde(default)]
    pub still_to_do: bool,
}

impl TaskRecord {
    pub fn steps_done(&self) -> usize {
        self.completions.len()
    }

    pub fn last_progress(&self) -> Option<i64> {
        self.completions.last().map(|c| c.at)
    }

    /// Whether this task is still outstanding as of `now`.
    ///
    /// "Active" was being read off the length of the task list, which counts
    /// every task ever assigned and so said six were active on an evening when
    /// all six had been handed in.
    ///
    /// A weekly task is outstanding again after its reset, however many times
    /// it has been done before, so what matters is whether it has been
    /// completed since the current week began — not whether it has ever been
    /// completed. A one-off with defined objectives is outstanding until every
    /// one of them is ticked; with none defined, any completion at all is the
    /// only evidence available that it is finished.
    pub fn outstanding(&self, now: i64) -> bool {
        self.outstanding_at(now, None)
    }

    /// [`Self::outstanding`] for a player whose clock is `utc_offset`
    /// seconds ahead of UTC, which places the weekly reset; see
    /// [`crate::lockout::day_start_at`].
    pub fn outstanding_at(&self, now: i64, utc_offset: Option<i64>) -> bool {
        if self.assigned.is_none() {
            return false;
        }
        if self.weekly {
            let since = crate::lockout::week_start_at(now, utc_offset);
            // A weekly task is only outstanding if you are actually holding
            // it. Zoning into the raid zone is what assigns one, so a task
            // taken and finished three weeks ago is not work in front of you —
            // it is a thing you did. Reading "not completed since the reset" on
            // its own listed every weekly ever assigned as to-do, for ever.
            if self.assigned.is_some_and(|a| a < since) {
                return false;
            }
            return !self.completions.iter().any(|c| c.at >= since);
        }
        if !self.steps.is_empty() {
            return !self.step_states().iter().all(|d| *d);
        }
        self.completions.is_empty()
    }

    /// Whether each defined step has been completed. Empty when undefined.
    pub fn step_states(&self) -> Vec<bool> {
        let mut done = vec![false; self.steps.len()];
        for c in &self.completions {
            if let Some(i) = c.step_index {
                if i < done.len() {
                    done[i] = true;
                }
            }
        }
        done
    }

    /// Completions that could not be tied to a specific step.
    pub fn unidentified(&self) -> usize {
        self.completions
            .iter()
            .filter(|c| c.step_index.is_none())
            .count()
    }
}

/// An achievement earned.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Achievement {
    pub name: String,
    pub at: i64,
}

/// Everything the tasks view shows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskReport {
    pub tasks: Vec<TaskRecord>,
    pub achievements: Vec<Achievement>,
    /// Definitions currently seeded, including for tasks not yet assigned.
    pub definitions: Vec<TaskDef>,
}

/// Task definitions known ahead of any player input.
///
/// The client never states objectives, so these are transcribed by hand. They
/// are only a starting point — anything the caller loads from disk replaces
/// them, and the player can define more.
pub fn seed_definitions() -> Vec<TaskDef> {
    vec![TaskDef {
        name: "Renouncing Your Faith".to_string(),
        steps: vec![
            TaskStepDef {
                description: "Kill Cazic-Thule".to_string(),
                kill_target: Some("Cazic-Thule".to_string()),
            },
            TaskStepDef {
                description: "Kill Innoruuk, the Prince of Hate".to_string(),
                kill_target: Some("Innoruuk".to_string()),
            },
        ],
    }]
}

/// Accumulates task activity, dialogue and achievements.
#[derive(serde::Serialize, serde::Deserialize, Debug, Default)]
pub struct TaskTracker {
    tasks: HashMap<String, TaskRecord>,
    achievements: Vec<Achievement>,
    defs: HashMap<String, TaskDef>,
    /// Recent kills, for identifying which step an update satisfied.
    recent_kills: Vec<(i64, String)>,
    /// Rolling say-channel buffer awaiting a task to attach to.
    recent_dialogue: Vec<DialogueLine>,
    /// The conversation the player is in, which decides whose lines are kept.
    #[serde(default)]
    talking_to: Option<Conversation>,
    /// The latest timestamp this tracker has been shown.
    ///
    /// The log's clock rather than the machine's: whether a weekly task has
    /// been done "this week" is a question about the week the log describes,
    /// and re-reading an old log must not answer it from today's date.
    last_at: i64,
    /// The player's clock against UTC, once measured, for the weekly reset.
    #[serde(skip)]
    utc_offset: Option<i64>,
}

impl TaskTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Seed a task's objectives. Applies to an already-assigned task too.
    ///
    /// Every completion is placed again against the new list, so reordering,
    /// editing or removing objectives cannot move one onto a different
    /// objective: one with a kill is matched by that kill; one known only
    /// by position follows the objective it was on, by its description and
    /// target, and is left unplaced if that objective is gone. The
    /// completions themselves are kept either way.
    pub fn define(&mut self, def: TaskDef) {
        let key = def.name.to_lowercase();
        if let Some(t) = self.tasks.get_mut(&key) {
            let old = std::mem::replace(&mut t.steps, def.steps.clone());
            for c in t.completions.iter_mut() {
                c.step_index = match &c.killed {
                    Some(killed) => match_step(&def.steps, killed),
                    None => c.step_index.and_then(|i| old.get(i)).and_then(|was| {
                        def.steps.iter().position(|s| {
                            s.description == was.description && s.kill_target == was.kill_target
                        })
                    }),
                };
            }
        }
        self.defs.insert(key, def);
    }

    /// Replace the catalogue: exactly `defs` are defined afterwards.
    ///
    /// What was seen is kept. A task whose definition is gone keeps its
    /// completions but no longer lists objectives, so none is placed on
    /// one, as if it had never been defined; one still defined is placed
    /// again against its definition as [`Self::define`] does.
    pub fn set_definitions(&mut self, defs: Vec<TaskDef>) {
        let keep: std::collections::HashSet<String> =
            defs.iter().map(|d| d.name.to_lowercase()).collect();
        let gone: Vec<String> = self
            .defs
            .iter()
            .filter(|(k, _)| !keep.contains(*k))
            .map(|(_, d)| d.name.clone())
            .collect();
        for name in gone {
            self.define(TaskDef {
                name: name.clone(),
                steps: Vec::new(),
            });
            self.defs.remove(&name.to_lowercase());
        }
        for d in defs {
            self.define(d);
        }
    }

    pub fn definitions(&self) -> Vec<TaskDef> {
        let mut v: Vec<TaskDef> = self.defs.values().cloned().collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }

    /// Note a kill, so a following step update can be identified.
    pub fn on_kill(&mut self, timestamp: i64, victim: &str) {
        self.last_at = self.last_at.max(timestamp);
        self.recent_kills.push((timestamp, victim.to_string()));
        let cutoff = timestamp - STEP_KILL_WINDOW;
        self.recent_kills.retain(|(t, _)| *t >= cutoff);

        // The server credits the task as it resolves the death, which it does
        // *before* writing the death message. Observed on Innoruuk:
        //   22:36:42  Your task 'Renouncing Your Faith' has been updated.
        //   22:36:43  Innoruuk, the Prince of Hate has been slain by ...
        // So a completion recorded moments ago may only now be explainable.
        // The same one-line inversion shows up in experience attribution.
        //
        // Every completion is looked at, not only the latest ones: a log whose
        // clock went back (a clock change, two logs joined) is not in time
        // order, so an update written before this kill can carry a later time.
        for rec in self.tasks.values_mut() {
            let steps = rec.steps.clone();
            for c in rec.completions.iter_mut().rev() {
                if c.step_index.is_some() || !within(c.at, timestamp, STEP_KILL_WINDOW) {
                    continue;
                }
                // Only claim it when the kill matches an objective this task
                // actually lists — otherwise any nearby death would be
                // credited to any unexplained step.
                if let Some(i) = match_step(&steps, victim) {
                    c.step_index = Some(i);
                    c.killed = Some(victim.to_string());
                }
            }
        }
    }

    /// Note a line of say-channel dialogue; `mine` when the player said it.
    ///
    /// Kept only when it is part of the player's conversation: their own
    /// lines, and those of whoever they hailed (or, after a bare "Hail",
    /// whoever answered at once), until they have been quiet for
    /// [`CONVERSATION_WINDOW`].
    pub fn on_dialogue(&mut self, timestamp: i64, speaker: &str, text: &str, mine: bool) {
        self.last_at = self.last_at.max(timestamp);
        if mine && is_marker(text) {
            return;
        }
        if mine {
            match (hailed(text), self.talking_to.as_mut()) {
                (Some(with), _) => {
                    self.talking_to = Some(Conversation {
                        with,
                        last: timestamp,
                    })
                }
                (None, Some(c)) => c.last = timestamp,
                (None, None) => {
                    self.talking_to = Some(Conversation {
                        with: None,
                        last: timestamp,
                    })
                }
            }
        } else {
            let Some(c) = self.talking_to.as_mut() else {
                return;
            };
            match &c.with {
                Some(w) if w.eq_ignore_ascii_case(speaker) => {
                    if !within(c.last, timestamp, CONVERSATION_WINDOW) {
                        return;
                    }
                }
                Some(_) => return,
                None => {
                    if !within(c.last, timestamp, BARE_HAIL_REPLY) {
                        return;
                    }
                    c.with = Some(speaker.to_lowercase());
                }
            }
        }
        self.recent_dialogue.push(DialogueLine {
            at: timestamp,
            speaker: speaker.to_string(),
            text: text.to_string(),
            keywords: crate::npc::bracketed_keywords(text),
        });
        let cutoff = timestamp - DIALOGUE_WINDOW;
        self.recent_dialogue.retain(|d| d.at >= cutoff);
    }

    /// Note that a task was assigned.
    ///
    /// Weekly tasks are handed out again each reset under the same name, so
    /// assignment clears prior progress rather than accumulating across weeks.
    /// Definitions and captured dialogue are deliberately kept: they describe
    /// the task itself, not one run of it.
    pub fn on_assigned(&mut self, timestamp: i64, name: &str) {
        self.last_at = self.last_at.max(timestamp);
        let key = name.to_lowercase();
        let weekly = key.contains("weekly");
        let steps = self
            .defs
            .get(&key)
            .map(|d| d.steps.clone())
            .unwrap_or_default();
        let kept_dialogue = self
            .tasks
            .get(&key)
            .map(|t| t.dialogue.clone())
            .unwrap_or_default();

        let mut rec = TaskRecord {
            name: name.to_string(),
            assigned: Some(timestamp),
            completions: Vec::new(),
            weekly,
            steps,
            dialogue: kept_dialogue,
            // Recomputed in `report`, which is the only place that knows when.
            still_to_do: false,
        };
        Self::absorb_dialogue(&mut rec, &self.recent_dialogue, timestamp);
        self.tasks.insert(key, rec);
    }

    /// Note that a task advanced by one step.
    pub fn on_updated(&mut self, timestamp: i64, name: &str) {
        self.last_at = self.last_at.max(timestamp);
        let key = name.to_lowercase();
        let weekly = key.contains("weekly");
        let defs = self
            .defs
            .get(&key)
            .map(|d| d.steps.clone())
            .unwrap_or_default();

        // Prefer a recent kill that matches a listed objective; fall back to
        // the most recent kill of any kind, which is still the best guess at
        // what the step was when the task is undefined.
        let in_window = |t: &i64| within(*t, timestamp, STEP_KILL_WINDOW);
        let matched = self
            .recent_kills
            .iter()
            .rev()
            .filter(|(t, _)| in_window(t))
            .find_map(|(_, v)| match_step(&defs, v).map(|i| (v.clone(), i)));
        let (killed, step_index) = match matched {
            Some((v, i)) => (Some(v), Some(i)),
            None => (
                self.recent_kills
                    .iter()
                    .rev()
                    .find(|(t, _)| in_window(t))
                    .map(|(_, v)| v.clone()),
                None,
            ),
        };

        let rec = self.tasks.entry(key).or_insert_with(|| TaskRecord {
            name: name.to_string(),
            // Assigned before logging began.
            assigned: None,
            completions: Vec::new(),
            weekly,
            steps: defs,
            dialogue: Vec::new(),
            // Recomputed in `report`, which is the only place that knows when.
            still_to_do: false,
        });
        rec.completions.push(StepCompletion {
            at: timestamp,
            step_index,
            killed,
        });
        Self::absorb_dialogue(rec, &self.recent_dialogue, timestamp);
    }

    /// Attach recent dialogue to a task, keeping it in order and unique.
    ///
    /// Unique by speaker and text, not time: a weekly task is picked up the
    /// same way every week, and the guide wants the conversation once.
    ///
    /// Filtered against the task event's own timestamp rather than trusting the
    /// buffer: the buffer is only pruned when new dialogue arrives, so after a
    /// long silence it still holds lines far too old to be related.
    fn absorb_dialogue(rec: &mut TaskRecord, recent: &[DialogueLine], now: i64) {
        for d in recent.iter().filter(|d| within(d.at, now, DIALOGUE_WINDOW)) {
            if !rec
                .dialogue
                .iter()
                .any(|x| x.speaker == d.speaker && x.text == d.text)
            {
                rec.dialogue.push(d.clone());
            }
        }
        rec.dialogue.sort_by_key(|d| d.at);
    }

    pub fn on_achievement(&mut self, timestamp: i64, name: &str) {
        self.last_at = self.last_at.max(timestamp);
        self.achievements.push(Achievement {
            name: name.to_string(),
            at: timestamp,
        });
    }

    /// The player's clock is `offset` seconds ahead of UTC; see
    /// [`crate::lockout::day_start_at`].
    pub fn set_utc_offset(&mut self, offset: Option<i64>) {
        self.utc_offset = offset;
    }

    /// Tasks with the most recent activity first, judged as of the last
    /// line this tracker was shown.
    ///
    /// Against the log's own clock, not the wall clock: a log being re-read
    /// from a week ago must be judged against the week it describes. A
    /// caller that knows the log's time better (the tracker only sees the
    /// lines about tasks) uses [`Self::report_at`].
    pub fn report(&self) -> TaskReport {
        self.report_at(self.last_at)
    }

    /// Tasks with the most recent activity first, with whether each is
    /// still to do judged at `now`, on the log's clock. A weekly task
    /// assigned before a reset `now` has passed is no longer to do, though
    /// nothing about tasks was written since.
    pub fn report_at(&self, now: i64) -> TaskReport {
        let mut tasks: Vec<TaskRecord> = self.tasks.values().cloned().collect();
        tasks.sort_by_key(|t| std::cmp::Reverse(t.last_progress().or(t.assigned).unwrap_or(0)));
        for t in tasks.iter_mut() {
            t.still_to_do = t.outstanding_at(now, self.utc_offset);
        }
        let mut achievements = self.achievements.clone();
        achievements.sort_by_key(|a| std::cmp::Reverse(a.at));
        TaskReport {
            tasks,
            achievements,
            definitions: self.definitions(),
        }
    }
}

/// Find the step a kill satisfies, by target name.
fn match_step(steps: &[TaskStepDef], killed: &str) -> Option<usize> {
    let k = killed.to_lowercase();
    steps.iter().position(|s| {
        s.kill_target.as_ref().is_some_and(|t| {
            let t = t.to_lowercase();
            k == t || k.contains(&t) || t.contains(&k)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The body the collector's task import posts to `/api/tasks`.
    ///
    /// That tool reads a task's objectives off a photograph of the Quest
    /// Journal, which is the only place they are stated -- see this module's
    /// header for why the log cannot supply them. It builds this JSON by
    /// hand in Python, so nothing but a test keeps the two shapes together,
    /// and a field renamed here would fail at the far end of a pipeline that
    /// starts with a screenshot.
    #[test]
    fn the_importer_s_json_is_a_task_definition() {
        let body = r#"{
            "name": "What Happened Here?",
            "steps": [
                {"description": "Ask Orator Zikorisy [what happened here].",
                 "kill_target": null},
                {"description": "Kill the Abomination of Ro.",
                 "kill_target": "Abomination of Ro"}
            ]
        }"#;
        let def: TaskDef = serde_json::from_str(body).expect("the importer's body");
        assert_eq!(def.name, "What Happened Here?");
        assert_eq!(def.steps.len(), 2);
        assert_eq!(def.steps[0].kill_target, None);
        assert_eq!(
            def.steps[1].kill_target.as_deref(),
            Some("Abomination of Ro"),
            "the target is what lets an update be attributed instead of counted"
        );

        // And the target does its job: a definition is only worth seeding if
        // the kill step can be recognised from it.
        let mut t = TaskTracker::default();
        t.define(def);
        assert_eq!(t.definitions().len(), 1);
    }

    /// "Active" counted every task ever assigned, so six weekly tasks all
    /// handed in this week still read as six things left to do.
    #[test]
    fn a_weekly_done_this_week_is_not_still_to_do() {
        let mut t = TaskTracker::new();
        t.on_assigned(
            1_786_527_029,
            "Potential of the Void - Lord Nagafen - Weekly",
        );
        t.on_updated(
            1_786_527_545,
            "Potential of the Void - Lord Nagafen - Weekly",
        );
        let r = t.report();
        let rec = &r.tasks[0];
        assert!(rec.weekly, "the boss tasks are weekly");
        assert_eq!(rec.completions.len(), 1);
        assert!(!rec.still_to_do, "handed in since the reset");

        // After the reset the boss is killable again, but the task is not
        // back in your log until you zone in and are given it. Availability is
        // the lockout grid's question; this list is what you are carrying.
        let next_week = 1_786_527_545 + 8 * 24 * 60 * 60;
        assert!(
            !rec.outstanding(next_week),
            "the reset makes the boss available, not the task assigned"
        );
        // Zoning in next week does put it back.
        t.on_assigned(next_week, "Potential of the Void - Lord Nagafen - Weekly");
        assert!(t.report().tasks[0].outstanding(next_week + 60));
    }

    /// `report` is a snapshot as of the last task line; `report_at` judges
    /// at the time the caller gives, which can be past a reset no task line
    /// has crossed.
    #[test]
    fn report_at_judges_the_week_at_the_time_given() {
        let task = "Potential of the Void - Lord Nagafen - Weekly";
        let mut t = TaskTracker::new();
        t.on_assigned(1_786_527_029, task);
        assert!(t.report().tasks[0].still_to_do);
        let next_week = 1_786_527_029 + 8 * 24 * 60 * 60;
        assert!(!t.report_at(next_week).tasks[0].still_to_do);
        assert!(t.report().tasks[0].still_to_do, "the snapshot is unchanged");
    }

    /// Setting the catalogue drops what it leaves out, and a task that loses
    /// its definition keeps what was seen of it without placing it on an
    /// objective that is no longer listed.
    #[test]
    fn set_definitions_replaces_the_catalogue() {
        let mut t = TaskTracker::new();
        t.define(renouncing());
        t.on_assigned(1_000, "Renouncing Your Faith");
        t.on_kill(2_000, "Cazic-Thule");
        t.on_updated(2_001, "Renouncing Your Faith");
        assert_eq!(t.report().tasks[0].step_states(), vec![true, false]);

        t.set_definitions(Vec::new());
        assert!(t.definitions().is_empty());
        let rec = &t.report().tasks[0];
        assert!(rec.steps.is_empty());
        assert_eq!(rec.completions.len(), 1, "what was seen is kept");
        assert_eq!(rec.completions[0].step_index, None);
        assert_eq!(rec.completions[0].killed.as_deref(), Some("Cazic-Thule"));

        t.set_definitions(vec![renouncing()]);
        assert_eq!(t.report().tasks[0].step_states(), vec![true, false]);
    }

    /// A one-off with objectives is outstanding until every one is ticked, not
    /// merely until something has happened.
    #[test]
    fn a_defined_task_is_still_to_do_until_every_step_is() {
        let mut t = TaskTracker::new();
        t.define(renouncing());
        t.on_assigned(1_000, "Renouncing Your Faith");
        t.on_kill(2_000, "Cazic-Thule");
        t.on_updated(2_001, "Renouncing Your Faith");
        let rec = &t.report().tasks[0];
        assert_eq!(rec.step_states(), vec![true, false]);
        assert!(rec.still_to_do, "one objective of two");

        t.on_kill(3_000, "Innoruuk, the Prince of Hate");
        t.on_updated(3_001, "Renouncing Your Faith");
        let rec = &t.report().tasks[0];
        assert_eq!(rec.step_states(), vec![true, true]);
        assert!(!rec.still_to_do, "both objectives met");
    }

    /// A kill credits a step within 30 seconds either side of the update,
    /// in whichever order the two lines come, and not a second more.
    #[test]
    fn a_kill_and_its_update_pair_up_to_the_window_in_either_order() {
        let step = |kill_first: bool, gap: i64| {
            let mut t = TaskTracker::new();
            t.define(renouncing());
            t.on_assigned(100, "Renouncing Your Faith");
            if kill_first {
                t.on_kill(1_000, "Cazic-Thule");
                t.on_updated(1_000 + gap, "Renouncing Your Faith");
            } else {
                t.on_updated(1_000, "Renouncing Your Faith");
                t.on_kill(1_000 + gap, "Cazic-Thule");
            }
            t.report().tasks[0].completions[0].step_index
        };
        for kill_first in [true, false] {
            assert_eq!(step(kill_first, 0), Some(0), "{kill_first}");
            assert_eq!(step(kill_first, STEP_KILL_WINDOW), Some(0), "{kill_first}");
            assert_eq!(step(kill_first, STEP_KILL_WINDOW + 1), None, "{kill_first}");
        }
    }

    /// The log's clock went back an hour between two lines. The kill is an
    /// hour before the update by the clock, and credited it, because only
    /// the upper end of the window was checked; the dialogue an hour after
    /// the assignment was taken into it the same way.
    #[test]
    fn a_clock_going_back_an_hour_pairs_nothing() {
        let mut t = TaskTracker::new();
        t.define(renouncing());
        t.on_updated(5_000, "Renouncing Your Faith");
        t.on_kill(1_400, "Cazic-Thule");
        let rec = &t.report().tasks[0];
        assert_eq!(rec.completions[0].step_index, None);
        assert_eq!(rec.completions[0].killed, None);

        let mut t = TaskTracker::new();
        t.define(renouncing());
        t.on_kill(5_000, "Cazic-Thule");
        t.on_updated(1_400, "Renouncing Your Faith");
        assert_eq!(t.report().tasks[0].completions[0].killed, None);

        let mut t = TaskTracker::new();
        t.on_dialogue(4_999, "You", "Hail, Priest of Doubt", true);
        t.on_dialogue(5_000, "Priest of Doubt", "Will you [renounce] them?", false);
        t.on_assigned(1_400, "Renouncing Your Faith");
        assert!(t.report().tasks[0].dialogue.is_empty());
        t.on_dialogue(1_499, "You", "Hail, Priest of Doubt", true);
        t.on_dialogue(1_500, "Priest of Doubt", "Go, then.", false);
        t.on_updated(1_501, "Renouncing Your Faith");
        let r = t.report();
        let said: Vec<&str> = r.tasks[0]
            .dialogue
            .iter()
            .map(|d| d.text.as_str())
            .collect();
        assert_eq!(
            said,
            ["Hail, Priest of Doubt", "Go, then."],
            "the lines in the window still are"
        );
    }

    fn renouncing() -> TaskDef {
        TaskDef {
            name: "Renouncing Your Faith".into(),
            steps: vec![
                TaskStepDef {
                    description: "Kill Cazic-Thule".into(),
                    kill_target: Some("Cazic-Thule".into()),
                },
                TaskStepDef {
                    description: "Kill Innoruuk, the Prince of Hate".into(),
                    kill_target: Some("Innoruuk, the Prince of Hate".into()),
                },
            ],
        }
    }

    #[test]
    fn each_update_is_one_step() {
        let mut t = TaskTracker::new();
        t.on_assigned(100, "Renouncing Your Faith");
        t.on_updated(200, "Renouncing Your Faith");
        let r = t.report();
        assert_eq!(r.tasks[0].steps_done(), 1);
        assert_eq!(r.tasks[0].assigned, Some(100));
    }

    /// The whole point of definitions: turn "1 step done" into which step.
    #[test]
    fn a_kill_identifies_which_step_completed() {
        let mut t = TaskTracker::new();
        t.define(renouncing());
        t.on_assigned(100, "Renouncing Your Faith");
        t.on_kill(200, "Innoruuk, the Prince of Hate");
        t.on_updated(201, "Renouncing Your Faith");

        let task = &t.report().tasks[0];
        assert_eq!(task.steps_done(), 1);
        assert_eq!(task.completions[0].step_index, Some(1), "the Innoruuk step");
        assert_eq!(
            task.step_states(),
            vec![false, true],
            "Cazic still outstanding"
        );
        assert_eq!(task.unidentified(), 0);
    }

    /// A kill *before* the task was assigned does not count toward it — which
    /// is exactly what happened on the real log, and is the kind of thing a
    /// guide needs to warn about.
    #[test]
    fn a_kill_before_assignment_leaves_its_step_outstanding() {
        let mut t = TaskTracker::new();
        t.define(renouncing());
        t.on_kill(50, "Cazic-Thule"); // killed before picking the task up
        t.on_assigned(100, "Renouncing Your Faith");
        t.on_kill(200, "Innoruuk, the Prince of Hate");
        t.on_updated(201, "Renouncing Your Faith");

        let task = &t.report().tasks[0];
        assert_eq!(task.step_states(), vec![false, true]);
    }

    /// Reordering a task's steps keeps each completion on its own objective,
    /// and removing one leaves its completion unplaced, not on another.
    #[test]
    fn redefining_steps_keeps_completions_on_their_objectives() {
        let mut t = TaskTracker::new();
        t.define(renouncing());
        t.on_assigned(100, "Renouncing Your Faith");
        t.on_kill(200, "Innoruuk, the Prince of Hate");
        t.on_updated(201, "Renouncing Your Faith");
        assert_eq!(t.report().tasks[0].step_states(), vec![false, true]);

        let mut flipped = renouncing();
        flipped.steps.reverse();
        t.define(flipped.clone());
        assert_eq!(t.report().tasks[0].step_states(), vec![true, false]);

        // A completion known only by position follows its objective's text.
        t.tasks.values_mut().next().unwrap().completions[0].killed = None;
        let mut moved = flipped.clone();
        moved.steps.reverse();
        t.define(moved);
        assert_eq!(t.report().tasks[0].step_states(), vec![false, true]);

        // Its objective removed: unplaced, and still counted as a completion.
        let mut gone = renouncing();
        gone.steps.truncate(1);
        t.define(gone);
        let task = &t.report().tasks[0];
        assert_eq!(task.step_states(), vec![false]);
        assert_eq!(task.unidentified(), 1);
    }

    /// Definitions seeded after the fact must re-identify past completions.
    #[test]
    fn defining_later_backfills_step_identity() {
        let mut t = TaskTracker::new();
        t.on_assigned(100, "Renouncing Your Faith");
        t.on_kill(200, "Innoruuk, the Prince of Hate");
        t.on_updated(201, "Renouncing Your Faith");
        assert_eq!(t.report().tasks[0].completions[0].step_index, None);

        t.define(renouncing());
        let task = &t.report().tasks[0];
        assert_eq!(task.completions[0].step_index, Some(1));
        assert_eq!(task.step_states(), vec![false, true]);
    }

    #[test]
    fn a_stale_kill_is_not_credited_to_a_step() {
        let mut t = TaskTracker::new();
        t.define(renouncing());
        t.on_kill(100, "Cazic-Thule");
        // Far later — unrelated.
        t.on_updated(9999, "Renouncing Your Faith");
        assert_eq!(t.report().tasks[0].completions[0].killed, None);
    }

    #[test]
    fn quest_dialogue_is_captured_with_keywords() {
        let mut t = TaskTracker::new();
        t.on_dialogue(90, "You", "Hail, Emissary of Zebuxoruk", true);
        t.on_dialogue(
            95,
            "Emissary of Zebuxoruk",
            "If you wish to [follow this path], you must face the [gods themselves].",
            false,
        );
        t.on_assigned(100, "Renouncing Your Faith");

        let task = &t.report().tasks[0];
        assert_eq!(task.dialogue.len(), 2);
        assert_eq!(task.dialogue[0].speaker, "You");
        assert_eq!(
            task.dialogue[1].keywords,
            vec!["follow this path", "gods themselves"]
        );
    }

    /// The server writes the task credit one second before the death message.
    #[test]
    fn a_kill_logged_just_after_the_update_still_identifies_the_step() {
        let mut t = TaskTracker::new();
        t.define(TaskDef {
            name: "Renouncing Your Faith".into(),
            steps: vec![
                TaskStepDef {
                    description: "Kill Cazic-Thule".into(),
                    kill_target: Some("Cazic-Thule".into()),
                },
                TaskStepDef {
                    description: "Kill Innoruuk, the Prince of Hate".into(),
                    kill_target: Some("Innoruuk".into()),
                },
            ],
        });
        t.on_assigned(1000, "Renouncing Your Faith");
        t.on_updated(2000, "Renouncing Your Faith");
        // Death message lands a second later.
        t.on_kill(2001, "Innoruuk, the Prince of Hate");

        let rec = &t.report().tasks[0];
        assert_eq!(rec.completions[0].step_index, Some(1), "step 2, not step 1");
        assert_eq!(rec.step_states(), vec![false, true]);
        assert_eq!(rec.unidentified(), 0);
    }

    /// A death that is not one of the task's objectives must not be claimed.
    #[test]
    fn an_unrelated_later_kill_does_not_claim_a_step() {
        let mut t = TaskTracker::new();
        t.define(TaskDef {
            name: "Renouncing Your Faith".into(),
            steps: vec![TaskStepDef {
                description: "Kill Cazic-Thule".into(),
                kill_target: Some("Cazic-Thule".into()),
            }],
        });
        t.on_updated(2000, "Renouncing Your Faith");
        t.on_kill(2001, "a decaying skeleton");
        assert_eq!(t.report().tasks[0].completions[0].step_index, None);
    }

    #[test]
    fn dialogue_far_from_a_task_is_not_attached() {
        let mut t = TaskTracker::new();
        t.on_dialogue(0, "You", "idle chatter", true);
        t.on_assigned(100_000, "Renouncing Your Faith");
        assert!(t.report().tasks[0].dialogue.is_empty());
    }

    /// Weekly reassignment resets progress but must keep the guide material.
    #[test]
    fn reassignment_resets_progress_but_keeps_dialogue_and_steps() {
        let mut t = TaskTracker::new();
        t.define(TaskDef {
            name: "Potential of the Void - Lady Vox - Weekly".into(),
            steps: vec![TaskStepDef {
                description: "Kill Lady Vox".into(),
                kill_target: Some("Lady Vox".into()),
            }],
        });
        t.on_dialogue(89, "You", "Hail", true);
        t.on_dialogue(90, "Someone", "Go [slay the dragon].", false);
        t.on_assigned(100, "Potential of the Void - Lady Vox - Weekly");
        t.on_kill(150, "Lady Vox");
        t.on_updated(151, "Potential of the Void - Lady Vox - Weekly");
        assert_eq!(t.report().tasks[0].steps_done(), 1);

        t.on_assigned(700_000, "Potential of the Void - Lady Vox - Weekly");
        let task = &t.report().tasks[0];
        assert_eq!(task.steps_done(), 0, "progress resets");
        assert_eq!(task.steps.len(), 1, "definition survives");
        assert_eq!(task.dialogue.len(), 2, "guide material survives");
    }

    /// A town's say channel around a task: only the player's conversation
    /// with the one they hailed is the task's, and a weekly picked up the
    /// same way again adds nothing.
    #[test]
    fn only_the_players_conversation_is_attached() {
        let task = "Potential of the Void - Master Yael - Weekly";
        let mut t = TaskTracker::new();
        let week = |t: &mut TaskTracker, at: i64| {
            t.on_dialogue(
                at,
                "Klok Koglin",
                "Greetings, Anybody. You look like you could use a Ale.",
                false,
            );
            t.on_dialogue(
                at + 1,
                "A kobold scout",
                "Grrrrr.  Bark.  Bark.  Grrrrr.",
                false,
            );
            t.on_dialogue(at + 2, "Passerby", "Hail, voidling", false);
            t.on_dialogue(
                at + 3,
                "Voidling",
                "Ah, another who thinks themselves a Legend.",
                false,
            );
            t.on_dialogue(at + 10, "Tester", "Hail, voidling", true);
            t.on_dialogue(
                at + 10,
                "Voidling",
                "Ah, another who thinks themselves a Legend.",
                false,
            );
            t.on_dialogue(
                at + 11,
                "Klok Koglin",
                "Hi there, Tester. Just browsing?",
                false,
            );
            t.on_dialogue(at + 12, "Tester", "danger", true);
            t.on_dialogue(
                at + 12,
                "Voidling",
                "Your hubris risks our very reality itself.",
                false,
            );
            t.on_dialogue(at + 13, "Passerby", "danger", false);
            t.on_assigned(at + 40, task);
            t.on_dialogue(
                at + 300,
                "Voidling",
                "Your hubris risks our very reality itself.",
                false,
            );
            t.on_updated(at + 301, task);
        };
        week(&mut t, 1_000);
        week(&mut t, 700_000);
        let r = t.report();
        let said: Vec<(&str, &str)> = r.tasks[0]
            .dialogue
            .iter()
            .map(|d| (d.speaker.as_str(), d.text.as_str()))
            .collect();
        assert_eq!(
            said,
            [
                ("Tester", "Hail, voidling"),
                ("Voidling", "Ah, another who thinks themselves a Legend."),
                ("Tester", "danger"),
                ("Voidling", "Your hubris risks our very reality itself."),
            ]
        );
    }

    #[test]
    fn map_markers_are_not_dialogue() {
        let mut t = TaskTracker::new();
        t.on_dialogue(100, "Tester", "Hail, Voidling", true);
        t.on_dialogue(
            100,
            "Voidling",
            "Ah, another who thinks themselves a Legend.",
            false,
        );
        for m in [
            "-- EQCartographer Start",
            "--EQLCartographer-- Banker",
            "-- EQLDB -- Mark NPC",
            "EQCartographer MARK start",
        ] {
            t.on_dialogue(101, "Tester", m, true);
        }
        t.on_assigned(110, "Marked");
        let r = t.report();
        let said: Vec<&str> = r.tasks[0]
            .dialogue
            .iter()
            .map(|d| d.text.as_str())
            .collect();
        assert_eq!(
            said,
            [
                "Hail, Voidling",
                "Ah, another who thinks themselves a Legend."
            ]
        );
    }

    #[test]
    fn a_bare_hail_takes_the_first_reply_as_the_one_hailed() {
        assert_eq!(
            hailed("Hail, a goblin taskmaster"),
            Some(Some("a goblin taskmaster".into()))
        );
        assert_eq!(hailed("hail!"), Some(None));
        assert_eq!(hailed("Hailstones are falling"), None);
        let mut t = TaskTracker::new();
        t.on_dialogue(100, "Tester", "Hail", true);
        t.on_dialogue(101, "Guard Bob", "Move along.", false);
        t.on_dialogue(102, "Klok Esrek", "Welcome to my shop, Anybody.", false);
        t.on_dialogue(110, "Guard Bob", "I said move [along].", false);
        t.on_assigned(120, "Along");
        let r = t.report();
        let n: Vec<&str> = r.tasks[0]
            .dialogue
            .iter()
            .map(|d| d.speaker.as_str())
            .collect();
        assert_eq!(n, ["Tester", "Guard Bob", "Guard Bob"]);
    }

    #[test]
    fn achievements_are_recorded_newest_first() {
        let mut t = TaskTracker::new();
        t.on_achievement(100, "Level 49");
        t.on_achievement(200, "Level 50");
        assert_eq!(t.report().achievements[0].name, "Level 50");
    }

    /// A weekly task you have not taken this week is not work in front of you.
    ///
    /// These are assigned by zoning into the raid zone, so one finished in an
    /// earlier week and not picked up since is done, not pending. Judging on
    /// "no completion since the reset" alone left every weekly ever assigned
    /// sitting on the dashboard as to-do.
    #[test]
    fn a_weekly_not_taken_this_week_is_not_outstanding() {
        use crate::lockout::week_start;
        let mut t = TaskTracker::new();
        let old = 1_785_300_000; // some earlier week
        let now = old + 21 * 86_400;
        t.on_assigned(old, "Potential of the Void - Lady Vox - Weekly");
        t.on_updated(old + 60, "Potential of the Void - Lady Vox - Weekly");

        // Taken and finished this week.
        let this_week = week_start(now) + 3600;
        t.on_assigned(this_week, "Potential of the Void - Innoruuk - Weekly");
        t.on_updated(this_week + 60, "Potential of the Void - Innoruuk - Weekly");

        // Taken this week, boss still standing.
        t.on_assigned(
            this_week + 100,
            "Potential of the Void - Master Yael - Weekly",
        );

        let by = |r: &TaskReport, n: &str| {
            r.tasks
                .iter()
                .find(|t| t.name.contains(n))
                .unwrap()
                .still_to_do
        };
        let r = t.report();
        assert!(
            !by(&r, "Lady Vox"),
            "an old week's task is done, not pending"
        );
        assert!(!by(&r, "Innoruuk"), "finished this week");
        assert!(by(&r, "Master Yael"), "taken this week and unfinished");
    }
}
