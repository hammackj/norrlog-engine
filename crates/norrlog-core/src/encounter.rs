//! Encounter segmentation and combat aggregation.
//!
//! EverQuest has no notion of a "fight" — the log is a flat stream. Encounters
//! are inferred: combat activity opens one, and a gap with no combat closes it.
//! Zone changes force a close, since you cannot still be fighting something in
//! a zone you have left.
//!
//! Aggregation is deliberately per-[`Actor`] rather than per-player: the log
//! shows mobs hitting each other and pets acting independently, and a DPS meter
//! that silently discarded those would misreport who did what. Classification
//! of friend vs. foe is left to the presentation layer, which has the context
//! to decide; this module records what is observable.

use crate::event::{Actor, DamageKind, Event, LogEntry};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Combat gap, in seconds, after which an encounter is considered over.
///
/// EverQuest fights contain natural lulls — medding, re-buffing, running
/// between pulls — so this is long enough to hold a fight together through a
/// pause but short enough to separate consecutive pulls.
pub const DEFAULT_IDLE_TIMEOUT: i64 = 12;

/// How long a fight stays open after the last thing in it died.
///
/// "You have slain a skeletal monk!" is the log stating outright that the
/// fight is over, and waiting [`DEFAULT_IDLE_TIMEOUT`] on top of it only ever
/// delayed the answer. What the wait is really for is the corpse: coin and
/// loot arrive a second or two after the kill and belong to the fight that
/// produced them. This is long enough for that and no longer.
///
/// Anything slower than this — a boss with six corpses to work through — still
/// lands, on the far longer [`LOOT_GRACE_SECONDS`] the daemon applies after a
/// fight has closed.
pub const KILL_SETTLE_SECONDS: i64 = 5;

/// How long before a fight opens a cast may still be counted as part of it.
///
/// A pull usually starts with a spell, and nothing has been damaged yet when
/// it goes off, so the cast arrives before the encounter exists. Six seconds
/// covers the slowest cast worth opening with plus the flight time of what it
/// throws — short enough that a buff applied while waiting is not swept into
/// the next fight.
pub const CAST_LEAD_WINDOW: i64 = 6;

/// How far back a death looks for the blows that caused it.
///
/// Long enough to cover a burst that began before the final hit, short enough
/// that ordinary chip damage from earlier in the fight does not crowd it out.
pub const DEATH_WINDOW: i64 = 15;

/// How many individual blows a death lists.
pub const DEATH_BLOWS_SHOWN: usize = 10;

mod stats;
pub use stats::{ability_group, AbilityStats, ActorStats};

/// A death that occurred during an encounter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeathRecord {
    pub timestamp: i64,
    pub victim: String,
    pub killer: Option<String>,
    /// What landed on you in the seconds before you died, newest first.
    ///
    /// The client names a killer but never says what actually did it, and the
    /// killing blow is rarely the interesting part — a death is usually the
    /// last few seconds, not the last hit. Only recorded for your own deaths.
    #[serde(default)]
    pub final_blows: Vec<IncomingHit>,
    /// Total damage you took in [`DEATH_WINDOW`] seconds before dying.
    #[serde(default)]
    pub damage_in_window: u64,
}

/// One hit that landed on you.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncomingHit {
    pub at: i64,
    pub source: String,
    pub ability: String,
    pub amount: u64,
}

/// An item looted during an encounter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LootRecord {
    pub timestamp: i64,
    pub item: String,
    pub quantity: u64,
    pub source: Option<String>,
    /// Sale proceeds in copper, when the item was auto-sold.
    pub sold_for_copper: Option<u64>,
    /// What became of it. Kept separately from `sold_for_copper` because a
    /// sale for nothing ("for free") and a plain keep are both zero-coin
    /// events but very different outcomes.
    #[serde(default)]
    pub fate: LootFate,
    /// Container it was routed into, or the item it was combined into.
    #[serde(default)]
    pub destination: Option<String>,
}

/// What happened to an item the moment it was looted.
///
/// A flattened form of [`crate::LootDisposition`] without the payload, so it
/// can be counted and displayed. The payload lives in
/// [`LootRecord::destination`] and [`LootRecord::sold_for_copper`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LootFate {
    /// Went into your inventory.
    #[default]
    Kept,
    /// Auto-sold on pickup.
    Sold,
    /// Auto-routed into a container.
    Stored,
    /// Combined into another item on pickup.
    Transmuted,
}

impl LootFate {
    /// Flatten a disposition into (fate, destination, sale proceeds).
    ///
    /// Shared by the encounter tracker and the daemon so the two can never
    /// disagree about what happened to an item.
    pub fn split(d: &crate::event::LootDisposition) -> (LootFate, Option<String>, Option<u64>) {
        use crate::event::LootDisposition as D;
        match d {
            D::Kept => (LootFate::Kept, None, None),
            D::Sold(c) => (LootFate::Sold, None, Some(c.as_copper())),
            D::Stored { destination } => (LootFate::Stored, Some(destination.clone()), None),
            D::Transmuted { into } => (LootFate::Transmuted, Some(into.clone()), None),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LootFate::Kept => "kept",
            LootFate::Sold => "sold",
            LootFate::Stored => "stored",
            LootFate::Transmuted => "transmuted",
        }
    }
}

/// A single inferred fight.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Encounter {
    pub id: u64,
    pub zone: Option<String>,
    pub start: i64,
    /// Timestamp of the last combat activity, not of the closing gap.
    pub end: i64,
    /// Stats keyed by [`Actor::key`].
    pub actors: HashMap<String, ActorStats>,
    pub deaths: Vec<DeathRecord>,
    pub loot: Vec<LootRecord>,
    pub coin_copper: u64,
    /// Spells of yours that were shrugged off: target -> spell -> times.
    ///
    /// Kept per target as well as per spell because the two answer different
    /// questions — whether a spell is worth casting at all, and whether one
    /// creature in particular is resistant to it.
    #[serde(default)]
    pub resists: HashMap<String, HashMap<String, u64>>,
    /// Your own actions in order, for the per-skill timeline.
    ///
    /// Totals answer "what did I do"; only a time axis answers "when". A burn
    /// window, a proc chain, a dot resisted halfway through a fight — all of
    /// them are invisible in a sum and obvious in a lane.
    ///
    /// Yours alone. A charmed pet's damage counts toward your total but it is
    /// not a skill you pressed, and mixing the two makes the lanes unreadable.
    #[serde(default)]
    pub timeline: Vec<TimelineEvent>,
    /// Stance and invocation changes made during the fight.
    #[serde(default)]
    pub marks: Vec<TimelineMark>,
    /// Duration effects you landed on something, as spans. Fed by the engine,
    /// which is where the spell database lives; the tracker cannot recognise
    /// a landing phrase on its own.
    #[serde(default)]
    pub effects: Vec<TimelineEffect>,
    /// Events that happened but were not recorded, because the fight ran past
    /// [`TIMELINE_MAX`]. Reported rather than hidden: a truncated timeline that
    /// looks complete would misread as a lull.
    #[serde(default)]
    pub timeline_dropped: u64,
    /// Whether `timeline` still holds this fight's events.
    ///
    /// False means "no longer kept", not "nothing happened" — the engine
    /// releases the per-event detail of older fights to bound memory.
    #[serde(default = "yes")]
    pub timeline_retained: bool,
    /// Damage dealt per second of the fight, per actor. Index 0 is `start`.
    ///
    /// Kept per actor and folded into sides later rather than bucketed into
    /// "yours" and "theirs" here, because at the moment a hit lands nobody
    /// knows yet which side its source is on. `damaged_by_you` is what makes
    /// a creature an enemy and it is set *by* hits like this one; a mob that
    /// spends the first ten seconds hitting another player and only then
    /// turns on you would be filed as an ally for those ten seconds and an
    /// enemy afterwards, and the chart would disagree with the meter beside
    /// it. Deciding once, at the end, from the same flags the meter reads
    /// makes that impossible.
    ///
    /// Per *second* rather than per event, which is why this survives where
    /// [`Encounter::timeline`] does not: it is bounded by how long the fight
    /// ran and not by how much happened in it, so a twenty-minute fight is
    /// 1,200 numbers however many swings it held — and a fight that ran long
    /// enough to have a shape is exactly the one whose shape is worth seeing.
    #[serde(default)]
    pub dealt_ticks: HashMap<String, Vec<u32>>,
    /// Damage *you* took per second, on the same axis.
    ///
    /// Separate from `dealt_ticks` rather than derived from it: what an enemy
    /// dealt includes what it dealt to everybody else, and "how hard was I
    /// being hit" is the question this line is on the chart to answer. The
    /// target being you is known the instant the line is read, so unlike the
    /// side of a source it needs no deciding later.
    #[serde(default)]
    pub taken_ticks: Vec<u32>,
    /// Whether the per-second buckets describe one continuous fight.
    ///
    /// False on a merged view. See [`Encounter::merge_from`]: a session's
    /// span includes the gaps between its pulls, so a rate drawn across it
    /// would show real damage as a lull and would not be a rate at all.
    #[serde(default = "yes")]
    pub ticks_retained: bool,
}

fn yes() -> bool {
    true
}

/// How many of your actions one fight retains.
///
/// A busy fight is a few actions a second, so this covers something like
/// twenty minutes of unbroken output — past any real encounter, and short of
/// letting an AFK autoattack session grow without bound.
pub const TIMELINE_MAX: usize = 4000;

/// How many seconds of a fight the per-second buckets cover.
///
/// Two hours. Not a display budget — a real fight never approaches it, and
/// the chart draws whatever it is given. It is a backstop against a "fight"
/// that is really an afternoon of unbroken autoattack, where the buckets
/// would otherwise grow one entry per second per actor forever.
pub const TICKS_MAX_SECONDS: usize = 7200;

/// How one of your actions turned out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Hit,
    Crit,
    /// A swing that missed, or one the defender avoided outright.
    Miss,
    /// A spell shrugged off.
    Resist,
}

/// One thing you did, and when.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineEvent {
    pub at: i64,
    /// The spell, or the melee verb for a swing.
    pub ability: String,
    pub outcome: Outcome,
    /// Zero for anything that did not land.
    pub amount: u64,
    /// The mechanism — "melee", "spell", "dot", "damage shield". Empty for a
    /// cast or a resist, which landed nothing to classify.
    ///
    /// Carried so a damage-over-time effect can be drawn as the span it
    /// occupied rather than as the moments it ticked: uptime is the question a
    /// dot raises, and a row of dots does not answer it.
    #[serde(default)]
    pub kind: String,
}

/// A moment worth marking on the timeline that is not damage.
///
/// Stance and invocation changes: both are deliberate acts mid-fight whose
/// effect is on everything after them, so they belong as a line across the
/// chart rather than as a lane of their own.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineMark {
    pub at: i64,
    /// "stance" or "invocation".
    pub kind: String,
    pub label: String,
}

/// A duration effect you put on something, as the stretch it was running.
///
/// A slow is the clearest case: nothing about it is damage, so nothing about
/// it reached the timeline at all, and the one question it raises — was it up
/// for this fight or not — had no answer anywhere in the app. A damage-over-
/// time effect had half an answer, inferred from the spacing of its ticks;
/// this is the measured one, and it also covers the stretch after the last
/// tick that inference cannot see.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineEffect {
    pub at: i64,
    /// When it was due to run out, from the spell's own duration at the level
    /// you cast it. An expectation, not an observation.
    pub until: i64,
    /// When it actually ended, when the log said so — a wear-off message, or
    /// the target dying with it still on. `None` means nothing ever said, and
    /// `until` is the best available guess.
    #[serde(default)]
    pub ended: Option<i64>,
    pub spell: String,
    pub target: String,
    /// The game's own categorisation: "detrimental", "damage", and so on.
    pub category: String,
}

impl TimelineEffect {
    /// When the bar stops, given where the fight does.
    ///
    /// An observed ending is preferred to a predicted one, and neither is
    /// allowed to run past the end of the fight being drawn.
    pub fn ends_by(&self, fight_end: i64) -> i64 {
        self.ended.unwrap_or(self.until).min(fight_end).max(self.at)
    }

    /// True when the log never said this ended — the bar is a prediction from
    /// here on, and the UI says so rather than drawing it as fact.
    pub fn is_predicted(&self) -> bool {
        self.ended.is_none()
    }
}

/// One creature's share of a fight.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MobBreakdown {
    pub name: String,
    /// What you and yours put into it.
    pub damage_done_to_it: u64,
    /// What it put out, at anyone.
    pub damage_it_did: u64,
    /// Times it died — more than one when the same name was pulled repeatedly.
    pub kills: u32,
    pub loot: usize,
    pub resists: u64,
}

/// One spell's resist record within a fight.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResistTally {
    pub spell: String,
    pub resisted: u64,
    /// Times the same spell did land here, when it ever did.
    pub landed: u64,
    /// Targets that resisted it, most resistant first.
    pub targets: Vec<(String, u64)>,
}

impl ResistTally {
    /// Share of attempts shrugged off. Only meaningful when the spell also
    /// landed at least once — a spell that never landed has no denominator
    /// beyond its own failures.
    pub fn rate(&self) -> f64 {
        let attempts = self.resisted + self.landed;
        if attempts == 0 {
            0.0
        } else {
            self.resisted as f64 / attempts as f64
        }
    }
}

impl Encounter {
    /// Fold another fight into this one, to build a wider view.
    ///
    /// The result is a real encounter in every respect except time: `start`
    /// and `end` come to span the whole run, gaps included, so its `duration`
    /// is wall-clock and **not** a denominator for damage per second. The
    /// caller knows how much of that span was actually spent fighting and
    /// should divide by that instead.
    ///
    /// The timeline is deliberately not merged: laid end to end across an
    /// evening's pulls it would be unreadable, and the per-fight view already
    /// answers the question it exists for.
    pub fn merge_from(&mut self, o: &Encounter) {
        self.start = if self.start == 0 {
            o.start
        } else {
            self.start.min(o.start)
        };
        self.end = self.end.max(o.end);
        self.coin_copper += o.coin_copper;
        self.deaths.extend(o.deaths.iter().cloned());
        self.loot.extend(o.loot.iter().cloned());
        for (key, stats) in &o.actors {
            match self.actors.get_mut(key) {
                Some(mine) => mine.merge_from(stats),
                None => {
                    self.actors.insert(key.clone(), stats.clone());
                }
            }
        }
        for (target, spells) in &o.resists {
            let into = self.resists.entry(target.clone()).or_default();
            for (spell, n) in spells {
                *into.entry(spell.clone()).or_default() += n;
            }
        }
        self.timeline_retained = false;
        // Same argument as the timeline's, and a stronger one. These are
        // indexed from `start`, which has just moved, and the span they now
        // cover includes every gap between the folded pulls -- so a curve
        // drawn from them would put the evening's best burn next to an hour
        // of zeroes and call it a lull.
        self.dealt_ticks.clear();
        self.taken_ticks.clear();
        self.ticks_retained = false;
    }

    /// Add `amount` to a per-second bucket, growing the run to reach it.
    ///
    /// Zero-filled rather than sparse: a gap in a DPS curve is a real reading
    /// -- you were doing nothing -- and a map of only the seconds something
    /// happened cannot tell that from a second nobody recorded.
    fn add_tick(run: &mut Vec<u32>, second: usize, amount: u64) {
        if second >= TICKS_MAX_SECONDS {
            return;
        }
        if run.len() <= second {
            run.resize(second + 1, 0);
        }
        run[second] = run[second].saturating_add(amount.min(u32::MAX as u64) as u32);
    }

    /// Bucket one hit onto the fight's time axis.
    fn note_ticks(&mut self, at: i64, source_key: &str, amount: u64, target_is_you: bool) {
        if amount == 0 {
            return;
        }
        // Clamped rather than trusted: `start` is the first line of the
        // fight, but a log whose clock steps backwards -- and they do, across
        // a zone -- would otherwise index a Vec from a negative number.
        let second = (at - self.start).max(0) as usize;
        let dealt = self.dealt_ticks.entry(source_key.to_string()).or_default();
        Self::add_tick(dealt, second, amount);
        if target_is_you {
            let mut taken = std::mem::take(&mut self.taken_ticks);
            Self::add_tick(&mut taken, second, amount);
            self.taken_ticks = taken;
        }
    }

    /// Record one of your actions on the timeline, if there is room.
    fn note_timeline(&mut self, at: i64, ability: &str, outcome: Outcome, amount: u64, kind: &str) {
        if self.timeline.len() >= TIMELINE_MAX {
            self.timeline_dropped += 1;
            return;
        }
        self.timeline.push(TimelineEvent {
            at,
            ability: ability.to_string(),
            outcome,
            amount,
            kind: kind.to_string(),
        });
    }

    /// Wall-clock length. Floored at one second so a burst fight that starts
    /// and ends within the same log second cannot divide by zero.
    pub fn duration(&self) -> i64 {
        (self.end - self.start).max(1)
    }

    pub fn stats(&self, actor: &Actor) -> Option<&ActorStats> {
        self.actors.get(&actor.key())
    }

    /// Damage per second for one actor.
    pub fn dps(&self, actor_key: &str) -> f64 {
        self.actors
            .get(actor_key)
            .map(|s| s.damage_done as f64 / self.duration() as f64)
            .unwrap_or(0.0)
    }

    /// Healing per second for one actor.
    pub fn hps(&self, actor_key: &str) -> f64 {
        self.actors
            .get(actor_key)
            .map(|s| s.healing_done as f64 / self.duration() as f64)
            .unwrap_or(0.0)
    }

    /// Every point of damage dealt in the fight, by both sides.
    ///
    /// This includes enemies hitting you, so it is **not** "damage done to the
    /// boss" — see [`Self::damage_to_enemies`] for that. Kept because it is the
    /// sum of the meter, but it is a poor headline figure on its own.
    pub fn total_damage(&self) -> u64 {
        self.actors.values().map(|s| s.damage_done).sum()
    }

    /// Damage absorbed by things you fought.
    ///
    /// This is the figure a damage meter is usually asked for: how much your
    /// side put into the enemy. Measured from what enemies *took* rather than
    /// what allies *dealt*, so damage from an unidentified ally still counts.
    ///
    /// What a creature absorbed while charmed by you is not part of it. A
    /// charmed mob was an enemy before the charm landed, and keeps
    /// `damaged_by_you` from then on, so counting everything it took meant the
    /// boss hitting your own pet was scored as damage into the enemy — leaving
    /// a headline larger than everything you and the pet dealt put together.
    /// Damage done to it *before* the charm still counts, because then it
    /// really was the enemy.
    pub fn damage_absorbed_by_enemies(&self) -> u64 {
        self.actors
            .values()
            .filter(|s| s.damaged_by_you)
            .map(|s| s.damage_taken - s.damage_taken_while_charmed)
            .sum()
    }

    /// What you and your pets put into the enemy.
    ///
    /// Measured from the output side — your damage plus your pets' — rather
    /// than from what enemies absorbed. The two differ whenever anything else
    /// is hitting the same target: another player, their pet, a mob feuding
    /// with yours. Absorbed damage is a fair account of the fight but a poor
    /// account of *you*, and this figure sits beside your own numbers, so it
    /// answers the question actually being asked of it.
    ///
    /// Self-inflicted damage comes back out. Cannibalization trades health for
    /// mana; it is output that was never aimed at anything, and leaving it in
    /// credited a mana tick as damage to the boss.
    pub fn damage_to_enemies(&self) -> u64 {
        self.your_damage_with_pets()
            .saturating_sub(self.actors.get("you").map(|s| s.self_damage).unwrap_or(0))
    }

    /// Damage absorbed by you and anything fighting alongside you.
    ///
    /// Includes what your charmed pets took while they were holding, which is
    /// the half [`Self::damage_to_enemies`] sets aside.
    pub fn damage_to_allies(&self) -> u64 {
        self.actors
            .values()
            .map(|s| {
                if s.damaged_by_you {
                    s.damage_taken_while_charmed
                } else {
                    s.damage_taken
                }
            })
            .sum()
    }

    /// Your damage plus everything your charmed pets dealt while under your
    /// control.
    ///
    /// Charm is a damage cooldown for the classes that have it, so judging a
    /// bard on personal damage alone understates the pull considerably. Both
    /// figures are exposed rather than one replacing the other.
    pub fn your_damage_with_pets(&self) -> u64 {
        let own = self.actors.get("you").map(|s| s.damage_done).unwrap_or(0);
        let pets: u64 = self
            .actors
            .values()
            .filter(|s| s.is_yours())
            .map(|s| s.credited_damage())
            .sum();
        own + pets
    }

    /// Every creature fighting for you this fight that put out damage —
    /// charmed or summoned.
    pub fn your_pets(&self) -> Vec<&ActorStats> {
        let mut v: Vec<&ActorStats> = self
            .actors
            .values()
            .filter(|s| s.is_yours() && s.credited_damage() > 0)
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.credited_damage()));
        v
    }

    /// Actors that were under your control during this fight.
    /// Share of the fight your charms held, 0.0–1.0.
    ///
    /// Summed across pets and capped at 1.0: charming two creatures at once is
    /// possible but does not make a fight more than fully charmed.
    pub fn charm_uptime(&self) -> f64 {
        let held: i64 = self
            .actors
            .values()
            .filter(|s| s.charmed_by_you)
            .map(|s| s.charmed_seconds)
            .sum();
        (held as f64 / self.duration() as f64).min(1.0)
    }

    /// Total times a charm broke during the fight.
    pub fn charm_breaks(&self) -> u32 {
        self.actors.values().map(|s| s.charm_breaks).sum()
    }

    /// Creatures actually seen to be charmed, for the charm-specific figures.
    ///
    /// Keyed on `charm_seen` rather than `charmed_by_you`: the looser flag is
    /// set by a pet announcing itself, which a summoned pet does too, and
    /// counting one of those here printed "charm held 0% of the fight" under a
    /// fight where no charm was ever cast.
    pub fn charmed_pets(&self) -> Vec<&ActorStats> {
        let mut v: Vec<&ActorStats> = self
            .actors
            .values()
            .filter(|s| s.charm_seen && s.damage_while_charmed > 0)
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.damage_while_charmed));
        v
    }

    /// Actors ranked by damage done, highest first. This is the DPS meter.
    pub fn damage_ranking(&self) -> Vec<(&str, &ActorStats)> {
        let mut v: Vec<(&str, &ActorStats)> = self
            .actors
            .iter()
            .filter(|(_, s)| s.damage_done > 0)
            .map(|(k, s)| (k.as_str(), s))
            .collect();
        v.sort_by_key(|(_, s)| std::cmp::Reverse(s.damage_done));
        v
    }

    /// Actors ranked by healing done, highest first.
    pub fn healing_ranking(&self) -> Vec<(&str, &ActorStats)> {
        let mut v: Vec<(&str, &ActorStats)> = self
            .actors
            .iter()
            .filter(|(_, s)| s.healing_done > 0)
            .map(|(k, s)| (k.as_str(), s))
            .collect();
        v.sort_by_key(|(_, s)| std::cmp::Reverse(s.healing_done));
        v
    }

    /// Actors ranked by damage absorbed, highest first — who was taking the
    /// beating.
    pub fn damage_taken_ranking(&self) -> Vec<(&str, &ActorStats)> {
        let mut v: Vec<(&str, &ActorStats)> = self
            .actors
            .iter()
            .filter(|(_, s)| s.damage_taken > 0)
            .map(|(k, s)| (k.as_str(), s))
            .collect();
        v.sort_by_key(|(_, s)| std::cmp::Reverse(s.damage_taken));
        v
    }

    /// Every actor that did anything, ranked by damage. Used to build meters
    /// that must not drop pure healers or pure damage sponges.
    pub fn active_actors(&self) -> Vec<(&str, &ActorStats)> {
        let mut v: Vec<(&str, &ActorStats)> = self
            .actors
            .iter()
            .filter(|(_, s)| s.is_active())
            .map(|(k, s)| (k.as_str(), s))
            .collect();
        // Ties by key: healers and tanks often deal nothing, and among them
        // the map's order, which differs from run to run, set the rows'.
        v.sort_by(|a, b| b.1.damage_done.cmp(&a.1.damage_done).then(a.0.cmp(b.0)));
        v
    }

    /// Total damage the logging character absorbed.
    pub fn your_damage_taken(&self) -> u64 {
        self.actors.get("you").map(|s| s.damage_taken).unwrap_or(0)
    }

    /// A human-readable name for the fight.
    ///
    /// Names the encounter after the toughest thing the logging character
    /// killed, measured by damage absorbed, rather than the first thing to die.
    /// A pull that clears six trash mobs and a named boss should read as the
    /// boss fight, and kill order rarely puts the boss first.
    pub fn title(&self) -> String {
        let mut killed: Vec<(&str, u64)> = self
            .deaths
            .iter()
            .filter_map(|d| {
                // The creature's own name, not the death line's: that line
                // usually starts with the victim, capitalising its article.
                let s = self.actors.get(&d.victim.to_lowercase())?;
                s.damaged_by_you
                    .then_some((s.name.as_str(), s.damage_taken))
            })
            .collect();
        // Deduplicate repeated names (several identical trash mobs) so the
        // "+N more" count reflects distinct opponents.
        killed.sort_by_key(|(_, dmg)| std::cmp::Reverse(*dmg));
        killed.dedup_by(|a, b| a.0 == b.0);

        // A scripted boss often never dies in the log: it flees, changes
        // form or is "defeated" by a task update. Scorn in Queen of Thorns
        // took three times what the one sentinel that died did, and the fight
        // was titled after the sentinel. What you hit hardest leads when it
        // outranks every kill; the kills are the "+N more".
        if let Some(top) = self
            .actors
            .values()
            .filter(|s| s.damaged_by_you)
            .max_by_key(|s| s.damage_taken)
        {
            let beats_kills = killed.first().is_none_or(|(_, d)| top.damage_taken > *d);
            if beats_kills && !killed.iter().any(|(n, _)| *n == top.name) {
                killed.insert(0, (top.name.as_str(), top.damage_taken));
            }
        }

        if let Some((name, _)) = killed.first() {
            return match killed.len() {
                1 => name.to_string(),
                n => format!("{name} (+{} more)", n - 1),
            };
        }
        // Nothing died: name it after whatever we hit hardest. Failing that,
        // what your pet fought, then what hit you: a fight of your pet's, or
        // one where you never swung, was still about a creature, and was
        // titled "Unknown encounter".
        let pets: Vec<&str> = self
            .actors
            .values()
            .filter(|s| s.is_yours())
            .map(|s| s.name.as_str())
            .collect();
        let pet_target = |s: &&ActorStats| {
            !s.is_yours()
                && pets
                    .iter()
                    .any(|p| s.damage_taken_by_source.get(*p).is_some_and(|d| *d > 0))
        };
        self.actors
            .values()
            .filter(|s| s.damaged_by_you)
            .max_by_key(|s| s.damage_taken)
            .or_else(|| {
                self.actors
                    .values()
                    .filter(pet_target)
                    .max_by_key(|s| s.damage_taken)
            })
            .or_else(|| {
                self.actors
                    .values()
                    .filter(|s| s.fought_you && !s.is_yours())
                    .max_by_key(|s| s.damage_done)
            })
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "Unknown encounter".to_string())
    }

    /// Everything you fought here, hardest-hit first, without duplicates.
    ///
    /// [`title`](Self::title) names one creature and counts the rest as
    /// "+N more", which is the right headline and a dead end for anyone
    /// looking for a particular fight: two thirds of these encounters have
    /// more than one opponent, so a mob is more often inside the "+N" than it
    /// is in the title. Searching by name found 32% of the fights that
    /// actually contained the named creature until this list backed it.
    ///
    /// Names only, and derived from `actors`, so it stays cheap enough to put
    /// on every row of a long list — unlike [`per_mob`](Self::per_mob), which
    /// carries a full breakdown per creature.
    pub fn opponents(&self) -> Vec<String> {
        let mut foes: Vec<(&str, u64)> = self
            .actors
            .values()
            .filter(|s| s.damaged_by_you)
            .map(|s| (s.name.as_str(), s.damage_taken))
            .collect();
        foes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        foes.dedup_by(|a, b| a.0 == b.0);
        foes.into_iter().map(|(n, _)| n.to_string()).collect()
    }

    /// Whether anything worth reporting happened. Used to discard encounters
    /// opened by a stray miss.
    /// What got shrugged off in this fight, most-resisted first.
    ///
    /// `landed` comes from your own ability breakdown, so a spell that
    /// sometimes worked carries a real rate rather than a bare failure count.
    pub fn resist_tallies(&self) -> Vec<ResistTally> {
        /// Times resisted, and by whom how often.
        type Tally = (u64, Vec<(String, u64)>);
        let mut by_spell: HashMap<&str, Tally> = HashMap::new();
        for (target, spells) in &self.resists {
            for (spell, n) in spells {
                let e = by_spell.entry(spell.as_str()).or_default();
                e.0 += n;
                e.1.push((target.clone(), *n));
            }
        }
        let yours = self.actors.get("you");
        let mut out: Vec<ResistTally> = by_spell
            .into_iter()
            .map(|(spell, (resisted, mut targets))| {
                targets.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                ResistTally {
                    landed: yours
                        .and_then(|s| s.by_ability.get(spell))
                        .map(|a| a.hits)
                        .unwrap_or(0),
                    spell: spell.to_string(),
                    resisted,
                    targets,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.resisted
                .cmp(&a.resisted)
                .then_with(|| a.spell.cmp(&b.spell))
        });
        out
    }

    /// Per-creature breakdown: what you fought inside this fight.
    ///
    /// A fight bounded by a lull can span a named and the trash that followed
    /// it, which is honest about the combat but lumps their damage and loot
    /// together. This splits it back out by creature without pretending they
    /// were separate fights.
    pub fn per_mob(&self) -> Vec<MobBreakdown> {
        let mut out: Vec<MobBreakdown> = self
            .actors
            .iter()
            .filter(|(key, s)| key.as_str() != "you" && s.damaged_by_you)
            .map(|(_, s)| MobBreakdown {
                name: s.name.clone(),
                damage_done_to_it: s.damage_taken,
                damage_it_did: s.damage_done,
                kills: self
                    .deaths
                    .iter()
                    .filter(|d| d.victim.eq_ignore_ascii_case(&s.name))
                    .count() as u32,
                loot: self
                    .loot
                    .iter()
                    .filter(|l| {
                        l.source
                            .as_deref()
                            .is_some_and(|src| src.eq_ignore_ascii_case(&s.name))
                    })
                    .count(),
                resists: self
                    .resists
                    .get(&s.name)
                    .map(|m| m.values().sum())
                    .unwrap_or(0),
            })
            .collect();
        out.sort_by_key(|m| std::cmp::Reverse(m.damage_done_to_it));
        out
    }

    pub fn is_significant(&self) -> bool {
        self.total_damage() > 0
    }

    /// Whether you took part: hit something, were hit, healed, or had a pet
    /// in it. Hitting yourself does not count.
    ///
    /// The log shows other people's damage as well as yours. In a crowded
    /// guild hall that opened fights of their Cannibalize and of DoTs ticking
    /// on them, with nothing in them of yours: "Unknown encounter", 0 DPS,
    /// one with ninety players in it.
    pub fn involves_you(&self) -> bool {
        self.actors
            .values()
            .any(|s| s.damaged_by_you || s.fought_you || (s.is_yours() && s.damage_done > 0))
            || self.actors.get("you").is_some_and(|y| y.healing_done > 0)
    }

    fn entry(&mut self, actor: &Actor, player: &str) -> &mut ActorStats {
        let key = actor.key();
        // A line that starts with a creature capitalises its article ("A
        // galasaur flarefin bites Brennagh"); mid-sentence it is "a galasaur
        // flarefin". The key already folds the two; the name shown takes the
        // mid-sentence spelling whenever one turns up, so a fight that opened
        // on a line starting with the creature is not titled differently from
        // the next one against the same kind.
        if let Some(stats) = self.actors.get_mut(&key) {
            if stats.name.starts_with(|c: char| c.is_uppercase()) {
                let name = actor.display(player);
                if name.starts_with(|c: char| c.is_lowercase())
                    && name.to_lowercase() == stats.name.to_lowercase()
                {
                    stats.name = name;
                }
            }
        }
        self.actors.entry(key).or_insert_with(|| {
            let name = actor.display(player);
            // "Brennagh`s warder" says whose it is without anyone having to
            // type a command, and it is the only attribution available for
            // another player's pet that never talks to you.
            let owner = crate::event::pet_owner_in_name(&name).map(str::to_string);
            ActorStats {
                summoned: owner.is_some(),
                owned_by_you: owner.as_deref() == Some(player),
                owner,
                name,
                ..Default::default()
            }
        })
    }

    /// Pets fighting for `owner`, whatever their kind.
    pub fn pets_of(&self, owner: &str) -> Vec<&ActorStats> {
        let mut v: Vec<&ActorStats> = self
            .actors
            .values()
            .filter(|s| s.owner.as_deref() == Some(owner))
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.credited_damage()));
        v
    }
}

mod tracker;
pub use tracker::{EncounterTracker, LOOT_GRACE_SECONDS};

#[cfg(test)]
mod tests;
