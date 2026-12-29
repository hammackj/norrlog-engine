//! EverQuest Legends dungeon crawls: each run, the motes it gave, and the
//! level it was run at.
//!
//! The client writes no line when a crawl begins, only when one is done:
//!
//! ```text
//! Player Tharn creating instance The City of Mist 315.
//! You have entered The City of Mist 4 (Refined).
//! ...
//! You have completed the Dungeon Crawl and earned reward loot!
//! You looted a Mote of Major Potential from Reward Chest and stored it in your currency
//! ```
//!
//! So a run is a stay in one instance, counted from the first time you enter
//! it: leaving and coming back (a death, a trip to the bank) is the same run,
//! and creating a new instance of the place starts another. A run is kept
//! once the completion line is seen, and closes when you next leave its zone,
//! so the reward chest's motes count. Motes looted outside the instance do
//! not. A stay that never completes is not a crawl as far as the log can
//! tell (instances are also made just to farm), and is not reported.

use crate::event::{Actor, Event, LogEntry};
use crate::zone::Zone;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const COMPLETED: &str = "You have completed the Dungeon Crawl";

/// The reward chest's experience: the line gives no amount.
const CHEST_XP: &str = "You gained reward experience from the Dungeon Crawl";

/// A stay left unfinished this long is forgotten rather than resumed.
const STALE_SECONDS: i64 = 6 * 3600;

/// One completed dungeon crawl.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrawlRun {
    /// The place, with the mode and tier taken off.
    pub zone: String,
    /// What the client called the instance, tier and all.
    pub label: String,
    /// The tier: 0 for an instance with no tier marker.
    pub difficulty: u8,
    pub modifier: Option<String>,
    /// When you first entered the instance.
    pub started: i64,
    /// When the completion line came.
    pub completed: i64,
    /// Your level when it completed, where it was known.
    pub level: Option<u32>,
    /// Motes looted in the instance, by name.
    pub motes: BTreeMap<String, u64>,
    /// Creatures you landed the killing blow on.
    #[serde(default)]
    pub kills: u32,
    /// Times you died in it.
    #[serde(default)]
    pub deaths: u32,
    /// Experience lines from kills, and the share of a level they stated,
    /// in thousandths of a percent (the client writes three decimals). A
    /// line with no percentage (the client's setting) is counted in
    /// `xp_unstated` and adds nothing to `xp_milli`.
    #[serde(default)]
    pub xp_gains: u32,
    #[serde(default)]
    pub xp_milli: u64,
    #[serde(default)]
    pub xp_unstated: u32,
    /// Whether the reward chest gave experience. The line has no amount.
    #[serde(default)]
    pub chest_xp: bool,
    /// Ability points earned in it.
    #[serde(default)]
    pub ability_points: u32,
    /// Coin it gave, in copper: from corpses, and loot auto-sold on
    /// pickup.
    #[serde(default)]
    pub coin: u64,
    /// The part of `coin` from auto-sold loot.
    #[serde(default)]
    pub sold_coin: u64,
    /// Items looted in it other than motes, counting stacks.
    #[serde(default)]
    pub items: u64,
    /// Rare creatures killed in it, by anyone: a crawl's completion asks
    /// for some. A rare is one your /con called so.
    #[serde(default)]
    pub rare_kills: u32,
}

impl CrawlRun {
    pub fn total_motes(&self) -> u64 {
        self.motes.values().sum()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stay {
    run: CrawlRun,
    /// The last time anything happened in it, to forget an abandoned one.
    seen: i64,
    done: bool,
    /// Whether this is an instance being run rather than the open zone: a
    /// tiered label, or the place's "creating instance" line came just
    /// before entering. A tier 0 crawl's label is the bare place name.
    #[serde(default)]
    instanced: bool,
}

/// The crawl you are in now: its totals so far, and whether the
/// completion line has come (the reward chest is still being looted).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveCrawl {
    pub run: CrawlRun,
    pub done: bool,
    /// You stepped out of it (a death, a trip to the bank) and have not
    /// been removed: going back in is the same run.
    #[serde(default)]
    pub away: bool,
}

/// Follows instance stays and keeps the completed crawls.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CrawlTracker {
    /// Stays not yet done, by the client's label.
    open: BTreeMap<String, Stay>,
    /// The label you are in now, if it is a stay being followed.
    inside: Option<String>,
    runs: Vec<CrawlRun>,
    /// The place of the last "creating instance" line, until you enter it.
    #[serde(default)]
    creating: Option<String>,
    /// Your name, for the client's "`<name> has been removed from <place>.`"
    /// A groupmate's removal leaves the instance to you.
    #[serde(skip)]
    you: String,
    /// The newest line's time, to leave out a stay gone stale.
    #[serde(default)]
    last: i64,
}

impl CrawlTracker {
    pub fn new() -> CrawlTracker {
        CrawlTracker::default()
    }

    /// Every completed run, oldest first. One still taking its reward is
    /// included.
    pub fn runs(&self) -> Vec<CrawlRun> {
        let mut out = self.runs.clone();
        if let Some(s) = self.inside.as_ref().and_then(|l| self.open.get(l)) {
            if s.done {
                out.push(s.run.clone());
            }
        }
        out
    }

    /// The crawl you are in now, done or not, if this is one. An open zone
    /// is followed as a stay too (instances of it are made later) but is
    /// not a crawl.
    ///
    /// Outside every instance, the newest unfinished one you have not been
    /// removed from is still yours to go back to, and is given as `away`.
    pub fn current(&self) -> Option<LiveCrawl> {
        if let Some(s) = self.inside.as_ref().and_then(|l| self.open.get(l)) {
            if s.instanced || s.done {
                return Some(LiveCrawl {
                    run: s.run.clone(),
                    done: s.done,
                    away: false,
                });
            }
        }
        self.open
            .iter()
            .filter(|(l, s)| {
                s.instanced
                    && self.inside.as_ref() != Some(*l)
                    && self.last - s.seen < STALE_SECONDS
            })
            .max_by_key(|(_, s)| s.seen)
            .map(|(_, s)| LiveCrawl {
                run: s.run.clone(),
                done: s.done,
                away: true,
            })
    }

    /// Your name, so your removal from an instance ends its run.
    pub fn set_you(&mut self, name: &str) {
        if self.you != name {
            self.you = name.to_string();
        }
    }

    /// One line. `level` is asked only when a crawl completes.
    pub fn on_entry(&mut self, entry: &LogEntry, level: impl FnOnce() -> Option<u32>) {
        let at = entry.timestamp;
        self.last = self.last.max(at);
        match &entry.event {
            Event::ZoneChange { zone } => self.on_zone(at, zone),
            Event::Loot {
                item,
                quantity,
                disposition,
                ..
            } => {
                if let Some(s) = self.stay() {
                    if is_mote(item) {
                        *s.run.motes.entry(item.clone()).or_default() += *quantity;
                    } else {
                        s.run.items += *quantity;
                    }
                    if let crate::event::LootDisposition::Sold(c) = disposition {
                        s.run.coin += c.as_copper();
                        s.run.sold_coin += c.as_copper();
                    }
                    s.seen = at;
                }
            }
            Event::Death { victim, killer } => {
                if let Some(s) = self.stay() {
                    if victim.is_you() {
                        s.run.deaths += 1;
                    } else if killer.as_ref().is_some_and(Actor::is_you) {
                        s.run.kills += 1;
                    }
                    s.seen = at;
                }
            }
            Event::Experience { percent, .. } => {
                if let Some(s) = self.stay() {
                    s.run.xp_gains += 1;
                    if *percent > 0.0 {
                        s.run.xp_milli += (percent * 1000.0).round() as u64;
                    } else {
                        s.run.xp_unstated += 1;
                    }
                    s.seen = at;
                }
            }
            Event::AbilityPointsGained { points, .. } => {
                if let Some(s) = self.stay() {
                    s.run.ability_points += *points;
                    s.seen = at;
                }
            }
            Event::CoinLoot { coin } => {
                if let Some(s) = self.stay() {
                    s.run.coin += coin.as_copper();
                    s.seen = at;
                }
            }
            _ => {
                let text = crate::alert::strip_timestamp(&entry.raw);
                if text.starts_with(CHEST_XP) {
                    if let Some(s) = self.stay() {
                        s.run.chest_xp = true;
                        s.seen = at;
                    }
                } else if text.starts_with(COMPLETED) {
                    if let Some(s) = self.inside.as_ref().and_then(|l| self.open.get_mut(l)) {
                        if !s.done {
                            s.done = true;
                            s.run.completed = at;
                            s.run.level = level();
                        }
                        s.seen = at;
                    }
                } else if let Some(place) = self.removed(text) {
                    // The instance is gone: its run ends here, kept if it
                    // completed.
                    let name = Zone::parse(&place).name;
                    let gone: Vec<String> = self
                        .open
                        .iter()
                        .filter(|(_, s)| s.instanced && s.run.zone.eq_ignore_ascii_case(&name))
                        .map(|(l, _)| l.clone())
                        .collect();
                    for l in gone {
                        self.close(&l);
                    }
                } else if let Some(place) = created_instance(text) {
                    // A new instance of the place: an unfinished stay there
                    // was abandoned.
                    let name = Zone::parse(&place).name;
                    let gone: Vec<String> = self
                        .open
                        .iter()
                        .filter(|(_, s)| s.run.zone.eq_ignore_ascii_case(&name))
                        .map(|(l, _)| l.clone())
                        .collect();
                    for l in gone {
                        self.close(&l);
                    }
                    self.creating = Some(name);
                }
            }
        }
    }

    /// The stay you are in now.
    /// A rare creature died: counted to the stay you are in.
    pub fn on_rare_kill(&mut self, at: i64) {
        if let Some(s) = self.stay() {
            s.run.rare_kills += 1;
            s.seen = at;
        }
    }

    fn stay(&mut self) -> Option<&mut Stay> {
        self.inside.as_ref().and_then(|l| self.open.get_mut(l))
    }

    fn on_zone(&mut self, at: i64, label: &str) {
        if self.inside.as_deref() == Some(label) {
            return;
        }
        // Leaving a completed run closes it.
        if let Some(l) = self.inside.take() {
            if self.open.get(&l).is_some_and(|s| s.done) {
                self.close(&l);
            }
        }
        self.open.retain(|_, s| at - s.seen < STALE_SECONDS);
        let z = Zone::parse(label);
        let made = self
            .creating
            .as_ref()
            .is_some_and(|p| p.eq_ignore_ascii_case(&z.name));
        let tiered = z.modifier.is_some();
        self.open.entry(label.to_string()).or_insert_with(|| Stay {
            run: CrawlRun {
                zone: z.name,
                label: label.to_string(),
                difficulty: z.difficulty,
                modifier: z.modifier,
                started: at,
                completed: 0,
                level: None,
                motes: BTreeMap::new(),
                ..Default::default()
            },
            seen: at,
            done: false,
            instanced: false,
        });
        if made {
            self.creating = None;
        }
        if let Some(s) = self.open.get_mut(label) {
            s.seen = at;
            s.instanced |= made || tiered;
        }
        self.inside = Some(label.to_string());
    }

    fn close(&mut self, label: &str) {
        if let Some(s) = self.open.remove(label) {
            if s.done {
                self.runs.push(s.run);
            }
        }
        if self.inside.as_deref() == Some(label) {
            self.inside = None;
        }
    }
}

impl CrawlTracker {
    /// The place in "<you> has been removed from <place>.", when it is
    /// you (or your name is not known yet).
    fn removed(&self, text: &str) -> Option<String> {
        let (who, place) = text.split_once(" has been removed from ")?;
        if !self.you.is_empty() && !who.eq_ignore_ascii_case(&self.you) {
            return None;
        }
        Some(place.trim().trim_end_matches('.').to_string())
    }
}

/// The place in "Player X creating instance <place> <n>.".
fn created_instance(text: &str) -> Option<String> {
    let rest = text.strip_prefix("Player ")?;
    let (_, place) = rest.split_once(" creating instance ")?;
    let place = place.trim().trim_end_matches('.');
    let place = match place.rsplit_once(' ') {
        Some((p, n)) if n.chars().all(|c| c.is_ascii_digit()) => p,
        _ => place,
    };
    Some(place.to_string())
}

/// The classic dungeons whose crawls count toward the weekly dungeon crawl
/// reincarnation token ([`crate::lockout::DUNGEON_REINCARNATION_TOKEN`]), as
/// the players name them, and the words of the zone names that are them.
pub const REINCARNATION_DUNGEONS: &[(&str, &[&str])] = &[
    ("Guk", &["guk"]),
    ("Sol B", &["nagafen's lair"]),
    ("Permafrost", &["permafrost"]),
    ("Kedge Keep", &["kedge keep"]),
    ("Fear", &["plane of fear"]),
    ("Hate", &["plane of hate"]),
    ("The Hole", &["the hole"]),
    ("Nektropos Castle", &["nektropos", "nektrops"]),
];

/// Which reincarnation dungeon a crawl's zone is, if any.
pub fn reincarnation_dungeon(zone: &str) -> Option<&'static str> {
    let lower = zone.to_lowercase();
    REINCARNATION_DUNGEONS
        .iter()
        .find(|(_, words)| words.iter().any(|w| lower.contains(w)))
        .map(|(name, _)| *name)
}

/// This week's dungeon crawls toward the reincarnation token: each
/// reincarnation dungeon crawled since `week_start`, once, at its first
/// completion and that run's tier. The token wants different dungeons, so
/// Fear twice is one.
pub fn reincarnation_steps(
    runs: &[CrawlRun],
    week_start: i64,
) -> Vec<crate::lockout::ReincarnationStep> {
    let mut first: BTreeMap<&'static str, &CrawlRun> = BTreeMap::new();
    for r in runs.iter().filter(|r| r.completed >= week_start) {
        if let Some(d) = reincarnation_dungeon(&r.zone) {
            first
                .entry(d)
                .and_modify(|f| {
                    if r.completed < f.completed {
                        *f = r;
                    }
                })
                .or_insert(r);
        }
    }
    first
        .into_iter()
        .map(|(d, r)| crate::lockout::ReincarnationStep {
            what: d.to_string(),
            difficulty: r.difficulty,
            at: r.completed,
        })
        .collect()
}

/// Whether a looted item is a Mote of Potential, or a Fragment of one
/// ("Fragment of Major Potential", from reward chests and raid bosses),
/// matched on the words so a new tier is still counted.
pub fn is_mote(item: &str) -> bool {
    let lower = item.trim().to_lowercase();
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| w == "mote")
        || (lower.starts_with("fragment of ") && lower.ends_with(" potential"))
}

/// Whether a mote is a Fragment rather than a whole Mote.
pub fn is_fragment(item: &str) -> bool {
    item.trim().to_lowercase().starts_with("fragment of ")
}

/// Order two motes for a list: by tier, a tier's fragments after its
/// motes, then by name.
pub fn mote_order(a: &str, b: &str) -> std::cmp::Ordering {
    mote_tier(a)
        .cmp(&mote_tier(b))
        .then(is_fragment(a).cmp(&is_fragment(b)))
        .then(a.cmp(b))
}

/// Rank a mote tier, so lists read in the order they are earned. The plain
/// Mote of Potential sits after Lesser. Unknown adjectives sort last: a new
/// tier is likelier high than low.
pub fn mote_tier(name: &str) -> u8 {
    let n = name.to_lowercase();
    // "infinitesimal" before "infinite", which it contains.
    const TIERS: [&str; 10] = [
        "infinitesimal",
        "minor",
        "lesser",
        "intermediate",
        "greater",
        "major",
        "superior",
        "grand",
        "infinite",
        "ascendant",
    ];
    for (i, tier) in TIERS.iter().enumerate() {
        if n.contains(tier) {
            return i as u8;
        }
    }
    if n.contains("mote of potential") || n.contains("fragment of potential") {
        return 3;
    }
    u8::MAX
}

/// The level stated last at or before `at`, in a timeline sorted by time.
pub fn level_at(timeline: &[(i64, u32)], at: i64) -> Option<u32> {
    let i = timeline.partition_point(|(t, _)| *t <= at);
    i.checked_sub(1).map(|i| timeline[i].1)
}

/// File each run under the level stated last before it completed, in
/// `timeline` (every level the character's logs stated, in any order).
/// A run with no level before it keeps what it had.
pub fn level_runs(runs: &mut [CrawlRun], timeline: &mut [(i64, u32)]) {
    timeline.sort_unstable();
    for r in runs {
        if let Some(l) = level_at(timeline, r.completed) {
            r.level = Some(l);
        }
    }
}

/// The level band a level falls in, of ten levels: 1–10, 11–20, …
pub fn level_band(level: u32) -> (u32, u32) {
    let low = level.saturating_sub(1) / 10 * 10 + 1;
    (low, low + 9)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Parser;

    fn feed(t: &mut CrawlTracker, lines: &[&str], level: u32) {
        let p = Parser::new("Tharn");
        for l in lines {
            if let Some(e) = p.parse_line(l) {
                t.on_entry(&e, || Some(level));
            }
        }
    }

    const RUN: &[&str] = &[
        "[Thu Dec 17 07:16:48 2026] Player Tharn creating instance The City of Mist 314.",
        "[Thu Dec 17 07:17:07 2026] You have entered The City of Mist 4 (Refined).",
        "[Thu Dec 17 07:17:30 2026] You looted a Mote of Minor Potential from a skeleton's corpse and stored it in your currency",
        // Abandoned: a new instance of the place.
        "[Thu Dec 17 07:17:58 2026] You have entered The City of Mist.",
        "[Thu Dec 17 07:18:05 2026] Player Tharn creating instance The City of Mist 315.",
        "[Thu Dec 17 07:18:24 2026] You have entered The City of Mist 4 (Refined).",
        "[Thu Dec 17 07:30:00 2026] You looted a Mote of Major Potential from a skeleton's corpse and stored it in your currency",
        // Out to bind and back: the same run.
        "[Thu Dec 17 07:40:00 2026] You have entered The City of Mist.",
        "[Thu Dec 17 07:41:00 2026] You looted a Mote of Minor Potential from a skeleton's corpse and stored it in your currency",
        "[Thu Dec 17 07:45:00 2026] You have entered The City of Mist 4 (Refined).",
        "[Thu Dec 17 08:12:38 2026] You have completed the Dungeon Crawl and earned reward loot!",
        "[Thu Dec 17 08:12:39 2026] You looted a Mote of Major Potential from Reward Chest and stored it in your currency",
        "[Thu Dec 17 08:12:39 2026] --You have looted 3 Mote of Lesser Potential from Reward Chest.--",
        "[Thu Dec 17 08:19:34 2026] You have entered The City of Mist.",
        "[Thu Dec 17 08:20:00 2026] You looted a Mote of Major Potential from a skeleton's corpse and stored it in your currency",
    ];

    /// The crawl you are in is followed as it goes: a tiered instance from
    /// the first step in, a tier 0 one (the bare place name) only when its
    /// instance was made; the open zone never. A completed run ends when
    /// you leave it.
    #[test]
    fn the_crawl_in_progress_is_followed_until_you_leave() {
        let mut t = CrawlTracker::new();
        feed(&mut t, &RUN[..3], 30);
        let c = t.current().expect("in a tiered instance");
        assert_eq!(
            (c.run.difficulty, c.run.total_motes(), c.done),
            (4, 1, false)
        );
        feed(&mut t, &RUN[3..4], 30);
        assert!(
            t.current().is_some_and(|c| c.away),
            "stepped out to the open zone, the run waits"
        );
        feed(&mut t, &RUN[4..13], 30);
        let c = t.current().expect("taking the reward");
        assert!(c.done);
        assert_eq!(
            c.run.total_motes(),
            5,
            "the abandoned instance's mote is not"
        );
        feed(&mut t, &RUN[13..], 30);
        assert_eq!(t.current(), None);

        let mut t = CrawlTracker::new();
        feed(
            &mut t,
            &[
                "[Fri Dec 25 10:00:00 2026] You have entered The Plane of Sky.",
                "[Fri Dec 25 10:00:05 2026] You have slain a sky guard!",
            ],
            30,
        );
        assert_eq!(t.current(), None, "the open Plane of Sky");
        feed(
            &mut t,
            &[
                "[Fri Dec 25 10:01:00 2026] Player Tharn creating instance The Plane of Sky 12.",
                "[Fri Dec 25 10:01:20 2026] You have entered The Plane of Sky.",
                "[Fri Dec 25 10:02:00 2026] You have slain a sky guard!",
            ],
            30,
        );
        let c = t.current().expect("a tier 0 instance");
        assert_eq!(
            (c.run.difficulty, c.run.kills),
            (0, 1),
            "the kill outside is not counted"
        );
    }

    /// Stepping out keeps the run yours to go back to; being removed from
    /// the instance ends it, unfinished runs dropped, completed ones kept.
    /// A groupmate's removal changes nothing.
    #[test]
    fn leaving_a_crawl_and_being_removed_from_it() {
        let mut t = CrawlTracker::new();
        t.set_you("Tharn");
        let start = [
            "[Mon Dec 28 08:10:03 2026] You have entered The Plane of Hate.",
            "[Mon Dec 28 08:10:16 2026] Player Tharn creating instance The Plane of Hate 8254.",
            "[Mon Dec 28 08:10:36 2026] You have entered The Plane of Hate 4 (Refined).",
            "[Mon Dec 28 08:20:00 2026] You have slain a spite golem!",
        ];
        feed(&mut t, &start, 48);
        feed(
            &mut t,
            &[
                "[Mon Dec 28 08:30:00 2026] Ossk has been removed from The Plane of Hate.",
                "[Mon Dec 28 08:31:00 2026] You have entered The Plane of Hate.",
            ],
            48,
        );
        let c = t.current().expect("out, but not removed");
        assert!(c.away && !c.done);
        assert_eq!(c.run.kills, 1);
        feed(
            &mut t,
            &[
                "[Mon Dec 28 08:35:00 2026] You have entered The Plane of Hate 4 (Refined).",
                "[Mon Dec 28 08:36:00 2026] You have slain a spite golem!",
            ],
            48,
        );
        let c = t.current().expect("back in");
        assert!(!c.away);
        assert_eq!(c.run.kills, 2, "the same run");
        feed(
            &mut t,
            &[
                "[Mon Dec 28 09:27:31 2026] Tharn has been removed from The Plane of Hate.",
                "[Mon Dec 28 09:27:45 2026] You have entered The Plane of Hate.",
                "[Mon Dec 28 09:30:00 2026] You have entered The Plane of Hate 4 (Refined).",
            ],
            48,
        );
        assert_eq!(
            t.current().map(|c| c.run.kills),
            Some(0),
            "a fresh stay, not the removed run"
        );
        assert!(t.runs().is_empty(), "an unfinished run is not kept");

        let mut t = CrawlTracker::new();
        t.set_you("Tharn");
        feed(&mut t, &start, 48);
        feed(
            &mut t,
            &[
                "[Mon Dec 28 08:40:00 2026] You have completed the Dungeon Crawl and earned reward loot!",
                "[Mon Dec 28 08:41:00 2026] Tharn has been removed from The Plane of Hate.",
            ],
            48,
        );
        assert_eq!(t.current(), None);
        assert_eq!(t.runs().len(), 1, "a completed run is kept");
    }

    #[test]
    fn each_reincarnation_dungeon_counts_once_this_week_at_any_tier() {
        let run = |zone: &str, difficulty: u8, completed: i64| CrawlRun {
            zone: zone.into(),
            label: zone.into(),
            difficulty,
            modifier: None,
            started: completed - 600,
            completed,
            level: None,
            motes: BTreeMap::new(),
            ..Default::default()
        };
        let runs = [
            run("The Ruins of Old Guk", 1, 1_000),
            run("Nagafen's Lair", 4, 2_000),
            run("The Permafrost Caverns", 2, 3_000),
            run("The Plane of Hate", 4, 4_000),
            run("Befallen", 4, 5_000),
            run("Kedge Keep", 3, 100),
            run("The Plane of Hate", 1, 6_000),
            run("Nagafen's Lair", 2, 1_500),
        ];
        let r = crate::lockout::Reincarnation::new("dungeon", reincarnation_steps(&runs, 500));
        assert_eq!(
            (r.done, r.goal),
            (4, 5),
            "Befallen does not count, last week's Kedge neither, a second \
             Hate or Sol B neither"
        );
        let names: Vec<&str> = r.steps.iter().map(|s| s.what.as_str()).collect();
        assert_eq!(names, ["Guk", "Sol B", "Permafrost", "Hate"]);
        let sol_b = &r.steps[1];
        assert_eq!((sol_b.difficulty, sol_b.at), (2, 1_500), "its first run");
        assert_eq!(reincarnation_dungeon("The Plane of Fear"), Some("Fear"));
        assert_eq!(reincarnation_dungeon("The Hole"), Some("The Hole"));
        assert_eq!(
            reincarnation_dungeon("Nektropos Castle"),
            Some("Nektropos Castle")
        );
        assert_eq!(reincarnation_dungeon("Solusek's Eye"), None);
    }

    /// A run keeps its kills, experience, the chest's experience, ability
    /// points, coin (auto-sold loot's too) and items beside its motes; what happens outside it
    /// does not count.
    #[test]
    fn a_run_keeps_its_experience_kills_coin_and_items() {
        let mut t = CrawlTracker::new();
        feed(
            &mut t,
            &[
                "[Fri Dec 25 10:00:00 2026] You gain experience! (0.500%)",
                "[Fri Dec 25 10:00:10 2026] You have entered The Ruins of Old Guk 2 (Adaptive).",
                "[Fri Dec 25 10:01:00 2026] You have slain a froglok krup knight!",
                "[Fri Dec 25 10:01:00 2026] You gain experience! (0.269%)",
                "[Fri Dec 25 10:01:01 2026] You receive 5 platinum, 8 gold, 1 silver and 5 copper from the corpse.",
                "[Fri Dec 25 10:02:00 2026] a froglok krup knight has been slain by Arela!",
                "[Fri Dec 25 10:02:00 2026] You gain experience (with a bonus)! (0.031%)",
                "[Fri Dec 25 10:03:00 2026] You have slain a froglok shin knight!",
                "[Fri Dec 25 10:03:00 2026] You gain experience!",
                "[Fri Dec 25 10:03:05 2026] --You have looted 2 Phosphorous Powder from a froglok shin knight's corpse.--",
                "[Fri Dec 25 10:03:06 2026] You looted a Froglok Tongue from a froglok shin knight's corpse and sold it for 3 platinum.",
                "[Fri Dec 25 10:04:00 2026] You have been slain by a froglok shin knight!",
                "[Fri Dec 25 10:20:00 2026] You have completed the Dungeon Crawl and earned reward loot!",
                "[Fri Dec 25 10:20:00 2026] You gained reward experience from the Dungeon Crawl!",
                "[Fri Dec 25 10:20:00 2026] You have gained an ability point!  You now have 4 ability points.",
                "[Fri Dec 25 10:20:01 2026] You looted a Mote of Minor Potential from Reward Chest and stored it in your currency",
                "[Fri Dec 25 10:21:00 2026] You have entered The Ruins of Old Guk.",
                "[Fri Dec 25 10:22:00 2026] You gain experience! (1.000%)",
            ],
            20,
        );
        let runs = t.runs();
        assert_eq!(runs.len(), 1, "{runs:#?}");
        let r = &runs[0];
        assert_eq!((r.kills, r.deaths), (2, 1), "Arela's kill is not yours");
        assert_eq!((r.xp_gains, r.xp_milli, r.xp_unstated), (3, 300, 1));
        assert!(r.chest_xp);
        assert_eq!(r.ability_points, 1);
        assert_eq!(
            (r.coin, r.sold_coin),
            (8815, 3000),
            "the corpse's coin and the auto-sold tongue"
        );
        assert_eq!(r.items, 3);
        assert_eq!(r.total_motes(), 1);
    }

    #[test]
    fn a_run_is_one_instance_from_entry_to_leaving_after_completion() {
        let mut t = CrawlTracker::new();
        feed(&mut t, RUN, 57);
        let runs = t.runs();
        assert_eq!(runs.len(), 1, "{runs:#?}");
        let r = &runs[0];
        assert_eq!(r.zone, "The City of Mist");
        assert_eq!(r.difficulty, 4);
        assert_eq!(r.level, Some(57));
        assert_eq!(r.motes.get("Mote of Major Potential"), Some(&2));
        assert_eq!(
            r.motes.get("Mote of Minor Potential"),
            None,
            "the abandoned run's, and one outside"
        );
        assert_eq!(
            r.total_motes(),
            2 + r
                .motes
                .get("Mote of Lesser Potential")
                .copied()
                .unwrap_or(0)
        );
        assert_eq!(
            r.completed - r.started,
            (8 * 60 + 12) * 60 + 38 - ((7 * 60 + 18) * 60 + 24)
        );
    }

    #[test]
    fn a_run_still_taking_its_reward_is_shown_and_a_stay_never_completed_is_not() {
        let mut t = CrawlTracker::new();
        feed(&mut t, &RUN[..12], 57);
        assert_eq!(t.runs().len(), 1);
        let mut t = CrawlTracker::new();
        feed(&mut t, &RUN[..7], 57);
        assert!(t.runs().is_empty());
    }

    #[test]
    fn tiers_and_bands() {
        assert!(
            mote_tier("Mote of Infinitesimal Potential") < mote_tier("Mote of Minor Potential")
        );
        assert!(mote_tier("Mote of Lesser Potential") < mote_tier("Mote of Potential"));
        assert!(mote_tier("Mote of Potential") < mote_tier("Mote of Greater Potential"));
        assert!(mote_tier("Mote of Grand Potential") < mote_tier("Mote of Infinite Potential"));
        assert!(is_mote("Fragment of Major Potential"));
        assert!(!is_mote("Pearlescent Fragment"));
        assert!(!is_mote("Fragment of the Void"));
        assert_eq!(
            mote_order("Fragment of Major Potential", "Mote of Major Potential"),
            std::cmp::Ordering::Greater
        );
        assert!(mote_tier("Fragment of Potential") == mote_tier("Mote of Potential"));
        assert_eq!(level_band(1), (1, 10));
        assert_eq!(level_band(10), (1, 10));
        assert_eq!(level_band(57), (51, 60));
        let line = [(100, 50), (200, 52), (300, 2)];
        assert_eq!(level_at(&line, 99), None);
        assert_eq!(level_at(&line, 200), Some(52));
        assert_eq!(level_at(&line, 250), Some(52));
        assert_eq!(level_at(&line, 301), Some(2));
        assert_eq!(
            created_instance("Player Tharn creating instance Veeshan's Peak."),
            Some("Veeshan's Peak".into())
        );
    }
}

/// Completed runs of one dungeon, at one tier, in one level band.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrawlGroup {
    pub zone: String,
    pub difficulty: u8,
    pub modifier: Option<String>,
    /// The lowest and highest level the runs were done at; both 0 when
    /// none was known. Runs are not split by level.
    pub level_low: u32,
    pub level_high: u32,
    pub runs: u32,
    /// Motes per run, all tiers.
    pub avg_motes: f64,
    /// Motes per run by name, lowest tier first.
    pub avg_by_tier: Vec<(String, f64)>,
    /// The most and fewest motes one run gave.
    pub best: u64,
    pub worst: u64,
    /// Minutes from entering to completing, per run.
    pub avg_minutes: f64,
    /// When the latest of them completed.
    pub last: i64,
}

/// Group runs by dungeon and tier: busiest dungeon first, then the
/// highest tier.
pub fn summarize(runs: &[CrawlRun]) -> Vec<CrawlGroup> {
    let mut groups: BTreeMap<(String, u8), Vec<&CrawlRun>> = BTreeMap::new();
    for r in runs {
        groups
            .entry((r.zone.clone(), r.difficulty))
            .or_default()
            .push(r);
    }
    let mut per_zone: BTreeMap<String, u32> = BTreeMap::new();
    for r in runs {
        *per_zone.entry(r.zone.clone()).or_default() += 1;
    }
    let mut out: Vec<CrawlGroup> = groups
        .into_iter()
        .map(|((zone, difficulty), rs)| {
            let n = rs.len() as f64;
            let mut tiers: BTreeMap<String, u64> = BTreeMap::new();
            for r in &rs {
                for (m, c) in &r.motes {
                    *tiers.entry(m.clone()).or_default() += c;
                }
            }
            let mut avg_by_tier: Vec<(String, f64)> =
                tiers.into_iter().map(|(m, c)| (m, c as f64 / n)).collect();
            avg_by_tier.sort_by(|a, b| mote_order(&a.0, &b.0));
            let totals: Vec<u64> = rs.iter().map(|r| r.total_motes()).collect();
            CrawlGroup {
                modifier: rs.iter().rev().find_map(|r| r.modifier.clone()),
                zone,
                difficulty,
                level_low: rs.iter().filter_map(|r| r.level).min().unwrap_or(0),
                level_high: rs.iter().filter_map(|r| r.level).max().unwrap_or(0),
                runs: rs.len() as u32,
                avg_motes: totals.iter().sum::<u64>() as f64 / n,
                avg_by_tier,
                best: totals.iter().copied().max().unwrap_or(0),
                worst: totals.iter().copied().min().unwrap_or(0),
                avg_minutes: rs
                    .iter()
                    .map(|r| (r.completed - r.started).max(0) as f64 / 60.0)
                    .sum::<f64>()
                    / n,
                last: rs.iter().map(|r| r.completed).max().unwrap_or(0),
            }
        })
        .collect();
    out.sort_by(|a, b| {
        per_zone[&b.zone]
            .cmp(&per_zone[&a.zone])
            .then(a.zone.cmp(&b.zone))
            .then(b.difficulty.cmp(&a.difficulty))
    });
    out
}

#[cfg(test)]
mod summary_tests {
    use super::*;

    fn run(zone: &str, d: u8, level: Option<u32>, motes: u64, minutes: i64) -> CrawlRun {
        CrawlRun {
            zone: zone.into(),
            label: zone.into(),
            difficulty: d,
            modifier: None,
            started: 0,
            completed: minutes * 60,
            level,
            motes: [("Mote of Major Potential".to_string(), motes)].into(),
            ..Default::default()
        }
    }

    #[test]
    fn runs_group_by_dungeon_and_tier_whatever_the_level() {
        let g = summarize(&[
            run("Befallen", 4, Some(55), 4, 30),
            run("Befallen", 4, Some(58), 2, 50),
            run("Befallen", 4, Some(41), 9, 10),
            run("Befallen", 2, Some(55), 1, 10),
            run("Sebilis", 4, None, 3, 40),
        ]);
        let key: Vec<_> = g
            .iter()
            .map(|g| {
                (
                    g.zone.as_str(),
                    g.difficulty,
                    g.level_low,
                    g.level_high,
                    g.runs,
                )
            })
            .collect();
        assert_eq!(
            key,
            [
                ("Befallen", 4, 41, 58, 3),
                ("Befallen", 2, 55, 55, 1),
                ("Sebilis", 4, 0, 0, 1)
            ]
        );
        let b = &g[0];
        assert_eq!(
            (b.avg_motes, b.best, b.worst, b.avg_minutes),
            (5.0, 9, 2, 30.0)
        );
        assert_eq!(
            b.avg_by_tier,
            [("Mote of Major Potential".to_string(), 5.0)]
        );
    }
}
