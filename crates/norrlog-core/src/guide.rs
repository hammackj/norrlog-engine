//! Step-by-step quest guides, ticked off from the log: the class epics and
//! the like.
//!
//! # Where the guides come from
//!
//! Not from here. A guide is a JSON file written for eqldb's quest pages,
//! one per quest line: parts, each a list of small steps, each one action
//! ("hail X and say [Y]", "give X the Z", "kill W"). The engine ships none of
//! them and reads them as the caller hands them over, so a new guide or a
//! corrected name needs no engine release. The format is eqldb's; only the
//! fields a log can check are read here, and anything else is ignored.
//!
//! # What ticks a step
//!
//! - **give**: a completed trade with the step's NPC carrying every item the
//!   step lists, or the step's reward arriving within a minute of a trade
//!   with that NPC.
//! - **loot, forage, ground, buy, craft**: an item the step gets entering the
//!   bags by any road (looted, foraged, bought, made, handed over).
//! - **kill**: each creature the step names dying in the player's fight, or
//!   the step's items looted (a guide may name the drop, not the creature).
//! - **talk**: the player saying one of the step's keywords to its NPC (or,
//!   when it lists none, hailing it), or the step's item arriving.
//! - **travel, camp, spawn, wait**: nothing in the log says so. These are
//!   marked [`StepProgress::by_hand`].
//!
//! # Order
//!
//! A guide is a sequence, and the log is not: the item a late step wants may
//! have been looted for some other reason months before. So a step only
//! counts what happened after the last conversation, hand-in or kill before
//! it that was seen. Collecting steps do not move that point: the four
//! pieces a hand-in wants are got in whatever order they drop.
//!
//! Nor is anything past the guide's first conversation or hand-in counted
//! before one of its NPCs has been met in the log: a kill or a drop alone
//! is no sign of being on the quest, when the creature is a raid boss that
//! dies every week.
//!
//! A step not seen, with a later one seen, is reported as implied: done
//! before the log began, or gone round. The log cannot say which, so an
//! implied step is not counted as done; the player ticks it if it was.
//!
//! # Names
//!
//! The guides are written from wikis and are not all walked in the game they
//! describe, so a name may be wrong. Where a step is implied and a name on
//! it never appeared in the log at all, the report lists it in
//! [`GuideProgress::unseen`], with the closest name the log did show.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::event::LootDisposition;
use crate::questline::{item_key, kill_key};

/// How long a trade with a step's NPC can come before the item the step
/// gets for it.
const REWARD_AFTER_TRADE: i64 = 60;

/// Trades with the same NPC this close together are one hand-in: a quest
/// wanting six items takes two trade windows of four.
const HAND_IN_SPAN: i64 = 300;

/// How soon after a bare "Hail" the first reply names who was hailed.
const BARE_HAIL_REPLY: i64 = 3;

/// A guide as eqldb writes it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Guide {
    /// The file's name without `.json`: `epic-shaman`. Not in the file;
    /// set by [`Guide::parse`].
    #[serde(default)]
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub series: String,
    /// Three-letter class codes.
    #[serde(default)]
    pub classes: Vec<String>,
    #[serde(default)]
    pub parts: Vec<GuidePart>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuidePart {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub steps: Vec<GuideStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuideStep {
    pub kind: String,
    #[serde(default, rename = "do")]
    pub action: String,
    /// Where; left out when it is the previous step's.
    #[serde(default)]
    pub zone: Option<String>,
    #[serde(default)]
    pub npc: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub say: Vec<String>,
    #[serde(default)]
    pub give: Vec<String>,
    #[serde(default)]
    pub get: Vec<String>,
    #[serde(default)]
    pub kill: Vec<String>,
    /// The step of another guide this one copies: a route through several
    /// guides at once ("All The Epics At Once") is made of them.
    #[serde(default)]
    pub from: Option<StepRef>,
}

/// A step of a guide, by slug and id.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepRef {
    pub guide: String,
    pub step: String,
}

impl Guide {
    pub fn parse(slug: &str, json: &str) -> Result<Guide, serde_json::Error> {
        let mut g: Guide = serde_json::from_str(json)?;
        g.slug = slug.to_string();
        Ok(g)
    }

    /// Every step with its id, `<part>.<step>` counted from 1.
    fn steps(&self) -> impl Iterator<Item = (String, &GuideStep)> {
        self.parts.iter().enumerate().flat_map(|(p, part)| {
            part.steps
                .iter()
                .enumerate()
                .map(move |(s, step)| (format!("{}.{}", p + 1, s + 1), step))
        })
    }
}

/// A name and how many: "Name x2". A count written any other way is one.
pub fn counted(entry: &str) -> (&str, u64) {
    let e = entry.trim();
    if let Some((name, n)) = e.rsplit_once(" x") {
        if let Ok(n) = n.trim().parse::<u64>() {
            return (name.trim(), n.max(1));
        }
    }
    (e, 1)
}

/// The names the loaded guides use, as matched.
#[derive(Debug, Default)]
struct Watch {
    items: HashSet<String>,
    npcs: HashSet<String>,
    kills: HashSet<String>,
    /// Lowercased.
    keywords: Vec<String>,
}

/// An item into the bags.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Got {
    at: i64,
    n: u64,
    how: String,
}

/// A completed trade with an NPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Trade {
    at: i64,
    /// By [`kill_key`].
    npc: String,
    /// By [`item_key`], with counts.
    items: Vec<(String, u64)>,
}

/// Something the player said in a conversation.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Said {
    at: i64,
    /// Who to, by [`kill_key`].
    to: String,
    /// Lowercased.
    text: String,
}

/// What the log has said that the guides can use.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct GuideTracker {
    /// The guides, as the caller last set them. Not part of the state: they
    /// are the caller's, and set again after a restore.
    #[serde(skip)]
    guides: Vec<Guide>,
    #[serde(skip)]
    watch: Watch,
    got: HashMap<String, Vec<Got>>,
    trades: Vec<Trade>,
    kills: HashMap<String, Vec<i64>>,
    said: Vec<Said>,
    /// Every name the log showed, by key, as it was written: for the
    /// closest match to a guide's name that never appeared.
    seen_items: HashMap<String, String>,
    seen_npcs: HashMap<String, String>,
    seen_kills: HashMap<String, String>,
    #[serde(skip)]
    offered: Vec<(String, u64)>,
    #[serde(skip)]
    offered_to: Option<String>,
    /// Who the player is talking to, by key (`None` after a bare "Hail"
    /// until someone answers), and when they last spoke.
    #[serde(skip)]
    talking: Option<(Option<String>, i64)>,
    /// A bare hail awaiting the reply that says who it was to.
    #[serde(skip)]
    bare: Vec<Said>,
}

impl GuideTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// The guides to watch for. What was seen before stays: the log is not
    /// read again, so a name a new guide uses is only noticed from here on.
    pub fn set_guides(&mut self, guides: Vec<Guide>) {
        let mut w = Watch::default();
        for g in &guides {
            for (_, s) in g.steps() {
                if let Some(n) = &s.npc {
                    w.npcs.insert(kill_key(n));
                }
                for i in s.give.iter().chain(&s.get) {
                    w.items.insert(item_key(counted(i).0));
                }
                for k in &s.kill {
                    w.kills.insert(kill_key(counted(k).0));
                    // Some guides list the drop a kill is for, not the
                    // creature: "Sarnak Whelp Head x4".
                    w.items.insert(item_key(counted(k).0));
                }
                for k in &s.say {
                    let k = k.trim().to_lowercase();
                    if !k.is_empty() && !w.keywords.contains(&k) {
                        w.keywords.push(k);
                    }
                }
            }
        }
        self.watch = w;
        self.guides = guides;
    }

    pub fn guides(&self) -> &[Guide] {
        &self.guides
    }

    /// An item into the bags. `how` is what the report says: "looted".
    pub fn on_got(&mut self, at: i64, item: &str, n: u64, how: &str) {
        let k = item_key(item);
        self.seen_items
            .entry(k.clone())
            .or_insert_with(|| item.to_string());
        if self.watch.items.contains(&k) {
            self.got.entry(k).or_default().push(Got {
                at,
                n: n.max(1),
                how: how.to_string(),
            });
        }
    }

    pub fn on_looted(&mut self, at: i64, item: &str, n: u64, disposition: &LootDisposition) {
        self.on_got(at, item, n, "looted");
        if let LootDisposition::Transmuted { into } = disposition {
            if item_key(into) != item_key(item) {
                self.on_got(at, into, 1, "looted");
            }
        }
    }

    pub fn on_kill(&mut self, at: i64, victim: &str) {
        let k = kill_key(victim);
        self.seen_kills
            .entry(k.clone())
            .or_insert_with(|| victim.to_string());
        if self.watch.kills.contains(&k) {
            self.kills.entry(k).or_default().push(at);
        }
    }

    pub fn on_offer(&mut self, npc: &str, item: &str, n: u64) {
        let to = kill_key(npc);
        if self.offered_to.as_deref() != Some(to.as_str()) {
            self.offered.clear();
            self.offered_to = Some(to);
        }
        self.seen_items
            .entry(item_key(item))
            .or_insert_with(|| item.to_string());
        self.offered.push((item_key(item), n.max(1)));
    }

    pub fn clear_offers(&mut self) {
        self.offered.clear();
        self.offered_to = None;
    }

    pub fn on_trade_complete(&mut self, at: i64, npc: &str) {
        let k = kill_key(npc);
        self.seen_npcs
            .entry(k.clone())
            .or_insert_with(|| npc.to_string());
        let items = if self.offered_to.as_deref() == Some(k.as_str()) {
            std::mem::take(&mut self.offered)
        } else {
            Vec::new()
        };
        self.offered_to = None;
        let watched =
            self.watch.npcs.contains(&k) || items.iter().any(|(i, _)| self.watch.items.contains(i));
        if watched {
            self.trades.push(Trade { at, npc: k, items });
        }
    }

    /// A line on the say channel; `mine` when the player said it.
    pub fn on_say(&mut self, at: i64, speaker: &str, text: &str, mine: bool) {
        if !mine {
            let k = kill_key(speaker);
            self.seen_npcs
                .entry(k.clone())
                .or_insert_with(|| speaker.to_string());
            if let Some((who @ None, last)) = &mut self.talking {
                if (0..=BARE_HAIL_REPLY).contains(&(at - *last)) {
                    *who = Some(k.clone());
                    for mut s in std::mem::take(&mut self.bare) {
                        if self.watch.npcs.contains(&k) {
                            s.to = k.clone();
                            self.said.push(s);
                        }
                    }
                }
            }
            return;
        }
        let lower = text.trim().to_lowercase();
        if let Some(rest) = lower.strip_prefix("hail") {
            if !rest.starts_with(|c: char| c.is_alphanumeric()) {
                let name = rest
                    .trim_start_matches([',', ' '])
                    .trim_end_matches(['.', '!', '?', ' ']);
                let to = (!name.is_empty()).then(|| kill_key(name));
                if let Some(t) = &to {
                    self.seen_npcs
                        .entry(t.clone())
                        .or_insert_with(|| name.to_string());
                }
                self.talking = Some((to, at));
                self.bare.clear();
            }
        }
        let Some((to, last)) = &mut self.talking else {
            return;
        };
        *last = at;
        let line = Said {
            at,
            to: to.clone().unwrap_or_default(),
            text: lower,
        };
        match to {
            Some(t) if self.watch.npcs.contains(t) => self.said.push(line),
            Some(_) => {}
            None => self.bare.push(line),
        }
    }

    /// Where a tick on `slug`'s step `id` belongs: the step it copies, for
    /// a route's step, whose own id changes whenever the route is rebuilt;
    /// otherwise the step itself.
    pub fn tick_target(&self, slug: &str, id: &str) -> StepRef {
        self.guides
            .iter()
            .find(|g| g.slug == slug)
            .and_then(|g| g.steps().find(|(i, _)| i == id))
            .and_then(|(_, s)| s.from.clone())
            .unwrap_or_else(|| StepRef {
                guide: slug.to_string(),
                step: id.to_string(),
            })
    }

    /// Progress on every guide set.
    pub fn report(&self) -> GuideReport {
        self.report_ticked(&HashMap::new())
    }

    /// Progress, with the steps the player ticked by hand: step ids by
    /// slug. A tick counts as a step done for what comes before it and for
    /// where the player is, but says nothing about when.
    ///
    /// A step copied from another guide (`from`) is that guide's step: it
    /// is evaluated there, in that guide's order, and shown here as it
    /// stands there. A tick on the copy is a tick on the original, so one
    /// hand-in or one click shows in both. The route's order is not a
    /// quest's: its "current" is simply its first step not yet done.
    pub fn report_ticked(&self, ticks: &HashMap<String, HashSet<String>>) -> GuideReport {
        let none = HashSet::new();
        let mut ticks = ticks.clone();
        for g in &self.guides {
            for (id, s) in g.steps() {
                if let Some(f) = &s.from {
                    if ticks.get(&g.slug).is_some_and(|t| t.contains(&id)) {
                        ticks
                            .entry(f.guide.clone())
                            .or_default()
                            .insert(f.step.clone());
                    }
                }
            }
        }
        let mut guides: Vec<GuideProgress> = self
            .guides
            .iter()
            .map(|g| self.evaluate(g, ticks.get(&g.slug).unwrap_or(&none)))
            .collect();
        let copied: Vec<(usize, Vec<Option<StepProgress>>)> = self
            .guides
            .iter()
            .enumerate()
            .filter(|(_, g)| g.steps().any(|(_, s)| s.from.is_some()))
            .map(|(i, g)| {
                let from = g
                    .steps()
                    .map(|(_, s)| {
                        let f = s.from.as_ref()?;
                        guides
                            .iter()
                            .find(|o| o.slug == f.guide)?
                            .steps
                            .iter()
                            .find(|o| o.id == f.step)
                            .cloned()
                    })
                    .collect();
                (i, from)
            })
            .collect();
        for (i, from) in copied {
            let g = &mut guides[i];
            for (step, src) in g.steps.iter_mut().zip(from) {
                if let Some(src) = src {
                    step.state = src.state;
                    step.at = src.at;
                    step.how = src.how;
                    step.by_hand = src.by_hand;
                }
            }
            g.current = g
                .steps
                .iter()
                .find(|s| s.state == StepState::Todo)
                .map(|s| s.id.clone())
                .filter(|_| g.steps.iter().any(|s| s.state != StepState::Todo));
            g.done = g.steps.iter().filter(|s| s.state.is_done()).count();
            g.started_at = g.steps.iter().filter_map(|s| s.at).min();
            // Names are checked in the guides they come from.
            g.unseen.clear();
        }
        GuideReport { guides }
    }

    fn evaluate(&self, g: &Guide, ticked: &HashSet<String>) -> GuideProgress {
        let mut anchor = i64::MIN;
        let mut steps: Vec<StepProgress> = Vec::new();
        let mut names: Vec<Vec<(&'static str, String)>> = Vec::new();
        let opening = g
            .steps()
            .position(|(_, s)| matches!(s.kind.as_str(), "give" | "talk"));
        let mut met = false;
        let mut zone: Option<String> = None;
        for (i, (id, s)) in g.steps().enumerate() {
            if s.zone.is_some() {
                zone.clone_from(&s.zone);
            }
            let (mut seen, by_hand) = self.seen(s, anchor);
            // Lord Nagafen dies for a lot of reasons. Past the guide's first
            // conversation or hand-in, nothing counts until one of its NPCs
            // has been met.
            let talks = matches!(s.kind.as_str(), "give" | "talk");
            if !met && !talks && opening.is_some_and(|o| i > o) {
                seen = None;
            }
            if talks && seen.is_some() {
                met = true;
            }
            if let Some((at, _)) = &seen {
                if matches!(s.kind.as_str(), "give" | "talk" | "kill") {
                    anchor = anchor.max(*at);
                }
            }
            names.push(step_names(s));
            let part = id
                .split('.')
                .next()
                .and_then(|p| p.parse::<usize>().ok())
                .and_then(|p| g.parts.get(p - 1))
                .map(|p| p.title.clone())
                .unwrap_or_default();
            let state = if seen.is_some() {
                StepState::Seen
            } else if ticked.contains(&id) {
                StepState::Ticked
            } else {
                StepState::Todo
            };
            steps.push(StepProgress {
                id,
                part,
                kind: s.kind.clone(),
                action: s.action.clone(),
                zone: zone.clone(),
                npc: s.npc.clone(),
                note: s.note.clone(),
                state,
                at: seen.as_ref().map(|(at, _)| *at),
                how: seen.map(|(_, how)| how),
                by_hand,
            });
        }
        let last = steps
            .iter()
            .rposition(|s| matches!(s.state, StepState::Seen | StepState::Ticked));
        if let Some(last) = last {
            for s in &mut steps[..last] {
                if s.state == StepState::Todo {
                    s.state = StepState::Implied;
                }
            }
        }
        let current = steps
            .get(last.map_or(0, |l| l + 1))
            .map(|s| s.id.clone())
            .filter(|_| last.is_some());
        // Names are checked only where the log saw a later step: before a
        // hand tick alone, the log never said the player was on the quest.
        let last_seen = steps.iter().rposition(|s| s.state == StepState::Seen);
        let mut unseen = Vec::new();
        for (i, (s, names)) in steps.iter().zip(&names).enumerate() {
            if s.state != StepState::Implied || last_seen.is_none_or(|l| i > l) {
                continue;
            }
            for (what, name) in names {
                if let Some(u) = self.unseen(&s.id, what, name) {
                    unseen.push(u);
                }
            }
        }
        GuideProgress {
            slug: g.slug.clone(),
            name: g.name.clone(),
            series: g.series.clone(),
            classes: g.classes.clone(),
            started_at: steps.iter().filter_map(|s| s.at).min(),
            current,
            done: steps.iter().filter(|s| s.state.is_done()).count(),
            total: steps.len(),
            steps,
            unseen,
        }
    }

    /// When and how a step was seen done after `anchor`, and whether it is
    /// one only the player can tick.
    fn seen(&self, s: &GuideStep, anchor: i64) -> (Option<(i64, String)>, bool) {
        let npc = s.npc.as_deref().map(kill_key);
        let seen = match s.kind.as_str() {
            "give" => self.gave(s.npc.as_deref(), &s.give, anchor).or_else(|| {
                let n = npc.as_deref()?;
                let (at, item) = self.first_got(&s.get, anchor)?;
                self.trades
                    .iter()
                    .any(|t| t.npc == n && (0..=REWARD_AFTER_TRADE).contains(&(at - t.at)))
                    .then(|| {
                        (
                            at,
                            format!(
                                "got {item} for a trade with {}",
                                s.npc.as_deref().unwrap_or(n)
                            ),
                        )
                    })
            }),
            "loot" | "forage" | "ground" | "buy" | "craft" => {
                if s.get.is_empty() {
                    return (self.killed(&s.kill, anchor), s.kill.is_empty());
                }
                self.all_got(&s.get, anchor)
            }
            "kill" => self
                .killed(&s.kill, anchor)
                .or_else(|| self.all_got(&s.kill, anchor))
                .or_else(|| self.all_got(&s.get, anchor).filter(|_| !s.get.is_empty())),
            "talk" => self.talked(s.npc.as_deref(), &s.say, anchor).or_else(|| {
                self.first_got(&s.get, anchor)
                    .map(|(at, i)| (at, format!("got {i}")))
            }),
            _ => return (None, true),
        };
        let by_hand = match s.kind.as_str() {
            "give" => npc.is_none() && s.get.is_empty(),
            "talk" => npc.is_none() && s.get.is_empty(),
            "kill" => s.kill.is_empty(),
            _ => false,
        };
        (seen, by_hand)
    }

    fn gave(&self, shown: Option<&str>, give: &[String], anchor: i64) -> Option<(i64, String)> {
        let shown = shown?;
        let key = kill_key(shown);
        let npc = key.as_str();
        let want: Vec<(String, u64)> = give
            .iter()
            .map(|g| {
                let (n, c) = counted(g);
                (item_key(n), c)
            })
            .collect();
        let to: Vec<&Trade> = self
            .trades
            .iter()
            .filter(|t| t.npc == npc && t.at >= anchor)
            .collect();
        for (i, first) in to.iter().enumerate() {
            let mut have: HashMap<&str, u64> = HashMap::new();
            for t in to[i..]
                .iter()
                .take_while(|t| t.at - first.at <= HAND_IN_SPAN)
            {
                for (item, n) in &t.items {
                    *have.entry(item.as_str()).or_default() += n;
                }
                if want
                    .iter()
                    .all(|(w, c)| have.get(w.as_str()).copied().unwrap_or(0) >= *c)
                {
                    let what = if give.is_empty() {
                        format!("traded with {shown}")
                    } else {
                        format!("gave {} to {shown}", give.join(", "))
                    };
                    return Some((t.at, what));
                }
            }
        }
        None
    }

    /// The first of `items` got after `anchor`.
    fn first_got(&self, items: &[String], anchor: i64) -> Option<(i64, String)> {
        items
            .iter()
            .filter_map(|i| {
                let name = counted(i).0;
                let g = self
                    .got
                    .get(&item_key(name))?
                    .iter()
                    .find(|g| g.at >= anchor)?;
                Some((g.at, name.to_string()))
            })
            .min_by_key(|(at, _)| *at)
    }

    /// Every one of `items`, as many as each says, got after `anchor`; when
    /// the last of them came.
    fn all_got(&self, items: &[String], anchor: i64) -> Option<(i64, String)> {
        let mut when = i64::MIN;
        let mut how = Vec::new();
        for i in items {
            let (name, want) = counted(i);
            let mut have = 0;
            let g = self
                .got
                .get(&item_key(name))?
                .iter()
                .filter(|g| g.at >= anchor)
                .find(|g| {
                    have += g.n;
                    have >= want
                })?;
            when = when.max(g.at);
            how.push(format!("{} {name}", g.how));
        }
        Some((when, how.join(", ")))
    }

    fn killed(&self, kill: &[String], anchor: i64) -> Option<(i64, String)> {
        if kill.is_empty() {
            return None;
        }
        let mut when = i64::MIN;
        for k in kill {
            let (name, want) = counted(k);
            let at = *self
                .kills
                .get(&kill_key(name))?
                .iter()
                .filter(|&&t| t >= anchor)
                .nth(usize::try_from(want - 1).unwrap_or(usize::MAX))?;
            when = when.max(at);
        }
        Some((when, format!("killed {}", kill.join(", "))))
    }

    fn talked(&self, shown: Option<&str>, say: &[String], anchor: i64) -> Option<(i64, String)> {
        let shown = shown?;
        let key = kill_key(shown);
        let npc = key.as_str();
        let words: Vec<String> = say.iter().map(|w| w.trim().to_lowercase()).collect();
        self.said
            .iter()
            .filter(|s| s.to == npc && s.at >= anchor)
            .find_map(|s| {
                if words.is_empty() {
                    return Some((s.at, format!("hailed {shown}")));
                }
                let w = words.iter().find(|w| s.text.contains(w.as_str()))?;
                Some((s.at, format!("said [{w}] to {shown}")))
            })
    }

    fn unseen(&self, id: &str, what: &'static str, name: &str) -> Option<Unseen> {
        let (key, pool): (String, Vec<&HashMap<String, String>>) = match what {
            "item" => (item_key(name), vec![&self.seen_items]),
            "npc" => (kill_key(name), vec![&self.seen_npcs, &self.seen_kills]),
            _ => (kill_key(name), vec![&self.seen_kills, &self.seen_npcs]),
        };
        if pool.iter().any(|p| p.contains_key(&key)) {
            return None;
        }
        let log_says = pool
            .iter()
            .flat_map(|p| p.iter())
            .filter_map(|(k, shown)| near(&key, k).map(|d| (d, shown)))
            .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)))
            .map(|(_, shown)| shown.clone());
        Some(Unseen {
            id: id.to_string(),
            what: what.to_string(),
            name: name.to_string(),
            log_says,
        })
    }
}

/// The names on a step the log could show, with what each is.
fn step_names(s: &GuideStep) -> Vec<(&'static str, String)> {
    let mut v = Vec::new();
    if let Some(n) = &s.npc {
        v.push(("npc", n.clone()));
    }
    for i in s.give.iter().chain(&s.get) {
        v.push(("item", counted(i).0.to_string()));
    }
    for k in &s.kill {
        v.push(("creature", counted(k).0.to_string()));
    }
    v
}

/// How far apart two keys are, when close enough to be the same name
/// written another way: a plural, a title around it, a letter or two.
fn near(want: &str, got: &str) -> Option<usize> {
    let plain = |s: &str| s.replace(['\'', '-', ','], "");
    let (a, b) = (plain(want), plain(got));
    if a == b || a.trim_end_matches('s') == b.trim_end_matches('s') {
        return Some(0);
    }
    if a.len() >= 5 && b.len() >= 5 {
        let words = |s: &str| format!(" {s} ");
        if words(&b).contains(&words(&a)) || words(&a).contains(&words(&b)) {
            return Some(1);
        }
        // Every word the start of its fellow: "Capt" for "Captain".
        let (wa, wb): (Vec<&str>, Vec<&str>) = (
            a.split_whitespace().collect(),
            b.split_whitespace().collect(),
        );
        if wa.len() == wb.len()
            && wa
                .iter()
                .zip(&wb)
                .all(|(x, y)| x.starts_with(y) || y.starts_with(x))
        {
            return Some(1);
        }
        let d = edit_distance(&a, &b);
        if d <= 2 {
            return Some(1 + d);
        }
    }
    None
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 2 {
        return 3;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push(
                (prev[j] + usize::from(ca != cb))
                    .min(prev[j + 1] + 1)
                    .min(cur[j] + 1),
            );
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Progress on every guide.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GuideReport {
    pub guides: Vec<GuideProgress>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuideProgress {
    pub slug: String,
    pub name: String,
    pub series: String,
    pub classes: Vec<String>,
    /// The first step seen.
    pub started_at: Option<i64>,
    /// The step after the last one seen or ticked; `None` before any is,
    /// and once the last step is.
    pub current: Option<String>,
    /// Seen or ticked. Implied steps are not counted: see
    /// [`StepState::Implied`].
    pub done: usize,
    pub total: usize,
    pub steps: Vec<StepProgress>,
    /// Names on implied steps the log never showed.
    pub unseen: Vec<Unseen>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    /// The log shows it done.
    Seen,
    /// Ticked by the player.
    Ticked,
    /// Not shown, but a later step is.
    ///
    /// Not done, only unexplained: a step the log missed is as often one
    /// the player went round as one done before the log began. On
    /// 2026-12-10 the monk epic's Balatin hand-in and part 4 were seen, and
    /// part 3 came up implied for a player who never got its book. So it
    /// is not counted in [`GuideProgress::done`], and the player ticks it if
    /// it was done.
    Implied,
    Todo,
}

impl StepState {
    /// Whether the step counts as done: seen in the log or ticked.
    pub fn is_done(self) -> bool {
        matches!(self, StepState::Seen | StepState::Ticked)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepProgress {
    /// `<part>.<step>`, counted from 1.
    pub id: String,
    /// The title of the part it is in.
    #[serde(default)]
    pub part: String,
    pub kind: String,
    /// What to do, as the guide says it.
    #[serde(default, rename = "do")]
    pub action: String,
    /// Where: the step's own, or the last one a step before it named.
    #[serde(default)]
    pub zone: Option<String>,
    #[serde(default)]
    pub npc: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    pub state: StepState,
    pub at: Option<i64>,
    /// What the log showed: "gave Tiny Gem to bondl felligan".
    pub how: Option<String>,
    /// Nothing in a log can show it: travel, camp, spawn, wait.
    pub by_hand: bool,
}

/// A name on an implied step that never appeared in the log.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Unseen {
    pub id: String,
    /// item, npc or creature.
    pub what: String,
    pub name: String,
    /// The closest name the log did show, when one is close.
    pub log_says: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHAMAN: &str = r#"{
     "name": "Spear of Fate", "series": "Shaman Epic", "classes": ["SHM"],
     "parts": [
      {"title": "A Lesser Spirit", "steps": [
       {"kind": "kill", "do": "Kill Capt Surestout.", "kill": ["Capt Surestout"]},
       {"kind": "talk", "do": "Hail a lesser spirit.", "npc": "a lesser spirit",
        "say": ["Yes", "He threatened my life"], "get": ["Tiny Gem"]}
      ]},
      {"title": "The Drunken Shaman", "steps": [
       {"kind": "give", "do": "Give Bondl the gem.", "npc": "Bondl Felligan", "give": ["Tiny Gem"]},
       {"kind": "travel", "do": "Follow Bondl."},
       {"kind": "loot", "do": "Loot two pelts.", "get": ["Wolf Pelt x2"]},
       {"kind": "give", "do": "Give the pelts.", "npc": "Bondl Felligan", "give": ["Wolf Pelt x2"], "get": ["Black Fur Boots"]}
      ]}
     ]
    }"#;

    fn tracker() -> GuideTracker {
        let mut t = GuideTracker::new();
        t.set_guides(vec![Guide::parse("epic-shaman", SHAMAN).unwrap()]);
        t
    }

    fn states(t: &GuideTracker) -> Vec<(String, StepState)> {
        t.report().guides[0]
            .steps
            .iter()
            .map(|s| (s.id.clone(), s.state))
            .collect()
    }

    #[test]
    fn a_kill_step_naming_the_drop_ticks_on_the_loot() {
        const DROP: &str = r#"{"name": "N", "parts": [{"steps": [
         {"kind": "kill", "kill": ["Sarnak Whelp Head x2"]}
        ]}]}"#;
        let mut t = GuideTracker::new();
        t.set_guides(vec![Guide::parse("drop", DROP).unwrap()]);
        t.on_looted(10, "Sarnak Whelp Head", 1, &LootDisposition::Kept);
        assert_eq!(t.report().guides[0].done, 0);
        t.on_looted(20, "Sarnak Whelp Head", 1, &LootDisposition::Kept);
        assert_eq!(t.report().guides[0].steps[0].at, Some(20));
    }

    #[test]
    fn a_ticked_step_moves_the_player_on_and_implies_the_ones_before() {
        let t = tracker();
        let ticks = HashMap::from([(
            "epic-shaman".to_string(),
            HashSet::from(["2.2".to_string()]),
        )]);
        let r = t.report_ticked(&ticks);
        let g = &r.guides[0];
        assert_eq!(g.steps[3].state, StepState::Ticked);
        assert_eq!(g.steps[0].state, StepState::Implied);
        assert_eq!(g.current.as_deref(), Some("2.3"));
        assert_eq!(g.done, 1, "the steps before are implied, not done");
        assert_eq!(g.steps[3].part, "The Drunken Shaman");
        assert_eq!(g.steps[3].action, "Follow Bondl.");
        assert!(g.unseen.is_empty(), "a hand tick vouches for nothing");
    }

    /// A route through several guides shows each step as it stands in its
    /// own guide, and a tick on the route is a tick there too.
    #[test]
    fn a_route_step_is_the_step_it_copies() {
        const ROUTE: &str = r#"{"name": "All", "parts": [{"steps": [
         {"kind": "travel", "do": "Follow Bondl.", "from": {"guide": "epic-shaman", "step": "2.2"}},
         {"kind": "give", "npc": "Bondl Felligan", "give": ["Tiny Gem"], "from": {"guide": "epic-shaman", "step": "2.1"}},
         {"kind": "kill", "kill": ["Capt Surestout"], "from": {"guide": "epic-shaman", "step": "1.1"}}
        ]}]}"#;
        let mut t = GuideTracker::new();
        t.set_guides(vec![
            Guide::parse("epic-shaman", SHAMAN).unwrap(),
            Guide::parse("all-epics", ROUTE).unwrap(),
        ]);
        t.on_offer("Bondl Felligan", "Tiny Gem", 1);
        t.on_trade_complete(100, "Bondl Felligan");
        let ticks = HashMap::from([("all-epics".to_string(), HashSet::from(["1.1".to_string()]))]);
        let r = t.report_ticked(&ticks);
        let route = r.guides.iter().find(|g| g.slug == "all-epics").unwrap();
        let states: Vec<StepState> = route.steps.iter().map(|s| s.state).collect();
        // The route's first step is ticked in the epic itself; its second
        // is the hand-in the log saw; its third, earlier in the epic, is
        // implied there.
        assert_eq!(
            states,
            [StepState::Ticked, StepState::Seen, StepState::Implied]
        );
        assert_eq!(route.done, 2, "the implied one is not counted");
        assert_eq!(route.current, None);
        let epic = r.guides.iter().find(|g| g.slug == "epic-shaman").unwrap();
        assert_eq!(epic.steps[3].state, StepState::Ticked);
        assert_eq!(epic.current.as_deref(), Some("2.3"));
        let to = t.tick_target("all-epics", "1.1");
        assert_eq!(
            (to.guide.as_str(), to.step.as_str()),
            ("epic-shaman", "2.2")
        );
        let to = t.tick_target("epic-shaman", "1.2");
        assert_eq!(
            (to.guide.as_str(), to.step.as_str()),
            ("epic-shaman", "1.2")
        );
    }

    #[test]
    fn counts_are_read_from_the_name() {
        assert_eq!(counted("Wolf Pelt x2"), ("Wolf Pelt", 2));
        assert_eq!(counted("Tiny Gem"), ("Tiny Gem", 1));
        assert_eq!(counted("Box x2 of Things"), ("Box x2 of Things", 1));
    }

    #[test]
    fn steps_tick_in_order_and_an_earlier_one_is_implied() {
        let mut t = tracker();
        // The log begins after the spirit was spoken to.
        t.on_offer("Bondl Felligan", "Tiny Gem", 1);
        t.on_trade_complete(100, "Bondl Felligan");
        t.on_looted(200, "Wolf Pelt", 1, &LootDisposition::Kept);
        let r = t.report();
        let g = &r.guides[0];
        assert_eq!(g.current.as_deref(), Some("2.2"));
        assert_eq!(g.steps[0].state, StepState::Implied);
        assert_eq!(g.steps[2].state, StepState::Seen);
        assert_eq!(
            g.steps[2].how.as_deref(),
            Some("gave Tiny Gem to Bondl Felligan")
        );
        assert!(g.steps[3].by_hand);
        assert_eq!(g.steps[4].state, StepState::Todo, "one pelt of two");

        t.on_looted(300, "Wolf Pelt", 1, &LootDisposition::Kept);
        t.on_offer("Bondl Felligan", "Wolf Pelt", 2);
        t.on_trade_complete(310, "Bondl Felligan");
        let s = states(&t);
        assert_eq!(s[3].1, StepState::Implied, "the walk, by hand");
        assert_eq!(s[4].1, StepState::Seen);
        assert_eq!(s[5].1, StepState::Seen);
        assert_eq!(t.report().guides[0].current, None, "finished");
    }

    #[test]
    fn what_happened_before_the_last_hand_in_does_not_tick_a_later_step() {
        let mut t = tracker();
        t.on_looted(50, "Wolf Pelt", 2, &LootDisposition::Kept);
        t.on_offer("Bondl Felligan", "Tiny Gem", 1);
        t.on_trade_complete(100, "Bondl Felligan");
        assert_eq!(states(&t)[4].1, StepState::Todo);
    }

    #[test]
    fn a_keyword_said_to_the_npc_ticks_a_talk_step() {
        let mut t = tracker();
        t.on_kill(10, "Capt Surestout");
        t.on_say(20, "Tester", "Hail, a lesser spirit", true);
        t.on_say(21, "A lesser spirit", "Do you seek [knowledge]?", false);
        t.on_say(22, "Tester", "He threatened my life", true);
        let r = t.report();
        let g = &r.guides[0];
        assert_eq!(g.steps[1].state, StepState::Seen);
        assert_eq!(
            g.steps[1].how.as_deref(),
            Some("said [he threatened my life] to a lesser spirit")
        );
        assert_eq!(g.current.as_deref(), Some("2.1"));
    }

    #[test]
    fn a_bare_hail_is_to_whoever_answers() {
        let mut t = tracker();
        t.on_say(20, "Tester", "Hail", true);
        t.on_say(21, "a lesser spirit", "Well met.", false);
        t.on_say(25, "Tester", "yes", true);
        assert_eq!(states(&t)[1].1, StepState::Seen);
    }

    /// A raid boss on a late step dies every week: alone it says nothing
    /// about the quest.
    #[test]
    fn a_late_kill_counts_only_once_the_quest_has_been_met() {
        const LATE: &str = r#"{"name": "N", "parts": [{"steps": [
         {"kind": "talk", "npc": "Sage", "say": ["path"]},
         {"kind": "kill", "kill": ["Lord Nagafen"]}
        ]}]}"#;
        let mut t = GuideTracker::new();
        t.set_guides(vec![Guide::parse("late", LATE).unwrap()]);
        t.on_kill(10, "Lord Nagafen");
        let r = t.report();
        assert_eq!(r.guides[0].done, 0);
        assert_eq!(r.guides[0].started_at, None);
        t.on_say(20, "Tester", "Hail, Sage", true);
        t.on_say(21, "Tester", "path", true);
        t.on_kill(30, "Lord Nagafen");
        assert_eq!(t.report().guides[0].done, 2);
    }

    #[test]
    fn a_name_the_log_never_showed_is_listed_with_the_closest_it_did() {
        let mut t = tracker();
        // The guide says "Capt Surestout"; the game says "Captain Surestout".
        t.on_kill(10, "Captain Surestout");
        t.on_say(20, "Tester", "Hail, a lesser spirit", true);
        t.on_say(21, "Tester", "yes", true);
        let r = t.report();
        let u = &r.guides[0].unseen;
        assert_eq!(u.len(), 1, "{u:?}");
        assert_eq!(u[0].id, "1.1");
        assert_eq!(u[0].name, "Capt Surestout");
        assert_eq!(u[0].log_says.as_deref(), Some("Captain Surestout"));
    }
}
