//! Plane of Sky quest tracking.
//!
//! # Why this is a catalogue and not a parser
//!
//! The Sky quests are repeatable turn-ins: you hail a class-specific NPC, say
//! a trigger phrase, and hand over a Wind Rune plus a set of drops from
//! specific islands. The client logs none of that structure — no objective
//! text, no "you need N more", and turn-ins are not distinguishable from any
//! other item leaving your inventory.
//!
//! What the log *does* tell us reliably is what you looted and what you said.
//! So the quest definitions are a hand-transcribed table, and progress is
//! derived by matching looted item names against it. That yields the question
//! actually worth answering mid-raid — *which quest can I turn in right now*
//! — without pretending to know more than the log supports.
//!
//! # Counting
//!
//! Counts are what you have looted minus what you have handed in, kept as
//! a running balance in log order that never goes below zero: a log that
//! begins mid-session can hand in what it never saw looted. Turn-ins *are*
//! logged, as a run of offers closed by a trade:
//!
//! ```text
//! You offered 1 Efreeti Scimitar to Strandar Pinemist.
//! You offered 1 Storm Sky Opal to Strandar Pinemist.
//! You offered 1 Wind Rune Izah to Strandar Pinemist.
//! You complete the trade with Strandar Pinemist.
//! ```
//!
//! Offers only count once the trade closes — an offer with no completion is a
//! trade backed out of, and consuming those items would report you as poorer
//! than you are. A completed trade whose items satisfy one of the giver's
//! quests also records that quest as turned in.
//!
//! # What cannot be known
//!
//! The reward is not one of them. It arrives on the cursor with nothing
//! written to the log at all — the turn-in above produced only
//! `You gain experience!` and the trade closing. So a quest is reported as
//! *turned in*, never as *rewarded*: the completion count is the honest
//! measure, and a "rewards received" tally could only ever read zero and imply
//! the reward never came.

use crate::event::LootDisposition;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// One item a quest requires.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkyItem {
    pub name: String,
    /// Where it drops, as written on the quest table ("3-Gorga", "7-Trash").
    /// Free text: it is a note for the player, not something we match on.
    #[serde(default)]
    pub source: Option<String>,
}

/// One repeatable Plane of Sky quest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkyQuestDef {
    pub name: String,
    /// The class the quest belongs to, e.g. "Warrior".
    pub class: String,
    pub giver: String,
    /// The word said to the giver to start it.
    pub phrase: String,
    /// The Wind Rune it consumes. Required alongside `items`.
    pub rune: String,
    pub items: Vec<SkyItem>,
    pub reward: String,
}

impl SkyQuestDef {
    /// Everything the turn-in consumes: the rune plus the drops. An item
    /// can be listed more than once, and is then wanted that many times.
    fn required(&self) -> Vec<SkyItem> {
        let mut v = vec![SkyItem {
            name: self.rune.clone(),
            source: Some("rune".into()),
        }];
        v.extend(self.items.iter().cloned());
        v
    }

    /// How many of each item (by [`item_key`]) the turn-in consumes.
    fn required_counts(&self) -> HashMap<String, u64> {
        let mut n = HashMap::new();
        for i in self.required() {
            *n.entry(item_key(&i.name)).or_insert(0u64) += 1;
        }
        n
    }
}

/// Progress against one required item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkyItemProgress {
    pub name: String,
    pub source: Option<String>,
    /// The island the `source` note resolves to, as an island code.
    ///
    /// Resolved here rather than left to the caller so every view tallies the
    /// islands the same way — the note is free text and does not always spell
    /// the code out.
    pub island: Option<String>,
    /// Times this item has been looted in the log, whatever became of it.
    pub looted: u32,
    /// Times it has been handed to an NPC.
    pub turned_in: u32,
    /// What you should actually be holding: what was looted and kept, less
    /// what has been handed in since, as a running balance in log order
    /// that never drops below zero.
    ///
    /// Not `looted - turned_in`: a log that starts mid-session can show a
    /// hand-in of something looted before it began, and that must not
    /// cancel a copy looted afterwards.
    pub held: u32,
    /// One of what you hold is there for this row. An item the quest lists
    /// twice needs two held for both rows to have it: the rows share
    /// [`Self::held`], taking one each in order.
    pub have: bool,
}

/// A quest with its progress filled in.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkyQuestProgress {
    pub name: String,
    pub class: String,
    pub giver: String,
    pub phrase: String,
    pub reward: String,
    pub items: Vec<SkyItemProgress>,
    pub have_count: usize,
    pub need_count: usize,
    /// Every required item has been looted at least once.
    pub complete: bool,
    /// Last time the trigger phrase was said, if ever.
    ///
    /// Phrases are shared between classes, so this can be true for a quest you
    /// have never taken. Only meaningful alongside `relevant`.
    pub last_started: Option<i64>,
    /// Shown by default: either a class you play, or one you have progress on.
    pub relevant: bool,
    /// Belongs to a class you are playing right now.
    pub current_class: bool,
    /// Times this quest's requirements have been handed to its giver.
    pub completed: u32,
    pub last_completed: Option<i64>,
    /// What the giver has said, for writing the quest up later.
    pub giver_text: Vec<GiverLine>,
}

/// Everything the Sky view shows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkyReport {
    pub quests: Vec<SkyQuestProgress>,
    /// Quests whose every requirement is met, counting only relevant ones.
    pub ready: usize,
    /// How many quests belong to the character's own classes.
    pub relevant_count: usize,
    /// The islands, with what has been killed on each.
    pub islands: Vec<IslandProgress>,
    /// Sky items looted that no defined quest asks for. Surfaced rather than
    /// dropped: an unrecognised drop usually means a quest we have not
    /// transcribed yet.
    pub unmatched_runes: Vec<String>,
}

/// The islands of the Plane of Sky and the nameds that hold them.
///
/// The island codes are the shorthand the quest tables use — `3-Gorga` is
/// Gorgalosk's island — so counting these kills says directly which quest
/// items you are in a position to farm.
///
/// Layout is from the wiki, which is reliable about where things are even
/// though its quest pages describe a different server's requirements. Names
/// are the exact ones the log writes.
///
/// Bee Island carries several nameds rather than one, so they are listed and
/// counted separately: merging them would invent a single boss that does not
/// exist. Trash sharing a boss's root name is deliberately excluded —
/// `a gorgalask` is not `Gorgalosk`, and only the latter drops the island's
/// quest item.
pub const SKY_ISLANDS: &[(&str, &str, &[&str])] = &[
    ("1", "Fairy Island", &["Thunder Spirit Princess"]),
    ("1.5", "Noble Island", &["Noble Dojorn", "Overseer of Air"]),
    ("2-PoS", "Azarack Island", &["Protector of Sky"]),
    ("3-Gorga", "Harpy Island", &["Gorgalosk"]),
    ("4-KoS", "Pegasus Island", &["Keeper of Souls"]),
    (
        "5-SL",
        "Spiroc Island",
        &["The Spiroc Lord", "The Spiroc Guardian"],
    ),
    (
        "6-BZ",
        "Bee Island",
        &["Bazzt Zzzt", "Bzzazzt", "Bazzzazzt", "Bizazzt", "Bzzzt"],
    ),
    (
        "7-SotS",
        "Drake Island",
        &["Sister of the Spire", "Replica of the Wyrm Queen"],
    ),
    ("8-EoV", "Veeshan Island", &["Eye of Veeshan"]),
];

/// Kills of one named.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BossKills {
    pub boss: String,
    pub kills: u32,
    pub last: Option<i64>,
}

/// An island and what has been killed on it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IslandProgress {
    /// The shorthand the quest tables use, e.g. `3-Gorga`.
    pub code: String,
    pub name: String,
    pub bosses: Vec<BossKills>,
    pub kills: u32,
    pub last: Option<i64>,
    /// Quest items sourced here that you still need, across every class.
    pub items_wanted: u32,
}

/// One Sky turn-in, as a record for history kept outside the log.
///
/// `(quest, at, occurrence)` identifies it. Two complete turn-ins of the
/// same quest can land in the same second, so the time alone is not enough:
/// `occurrence` numbers them within that second, from 0, in log order.
/// Parsing the same log again yields the same records, so a store keyed on
/// all three can take them again without counting anything twice.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SkyTurnIn {
    /// The quest's name, as in [`SkyQuestDef::name`].
    pub quest: String,
    /// When the trade closed, as a log timestamp.
    pub at: i64,
    /// Which turn-in of `quest` in second `at` this is, from 0. Records kept
    /// before there was one read as 0.
    #[serde(default)]
    pub occurrence: u32,
}

/// A line a quest giver said.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GiverLine {
    pub at: i64,
    pub text: String,
    /// `[bracketed keywords]` offered — the branch points of the conversation.
    pub keywords: Vec<String>,
}

/// Tracks Sky quest progress from loot and say-channel chat.
#[derive(serde::Serialize, serde::Deserialize, Debug, Default)]
pub struct SkyTracker {
    defs: Vec<SkyQuestDef>,
    /// Lowercased item name to times looted.
    looted: HashMap<String, u32>,
    /// Lowercased phrase to when it was last said.
    said: HashMap<String, i64>,
    /// Lowercased item name to how many have been handed over.
    turned_in: HashMap<String, u32>,
    /// Lowercased item name to how many were looted and never reached your
    /// bags: auto-sold, or transmuted into something else on pickup.
    #[serde(default)]
    gone: HashMap<String, u32>,
    /// Lowercased item name to how many you hold now: kept loot in, hand-ins
    /// out, in log order, floored at zero on each removal.
    ///
    /// `None` in a tracker saved before this was kept, which is worked out
    /// from the counters above the first time it is needed — the best that
    /// can be done without the order.
    #[serde(default)]
    held: Option<HashMap<String, u32>>,
    /// Offers awaiting the line that closes the trade.
    pending_offers: Vec<(String, u64)>,
    /// Who [`Self::pending_offers`] were made to, lowercased. One trade
    /// window is open at a time, so they all share a recipient.
    #[serde(default)]
    pending_to: Option<String>,
    /// Quest name to (times completed, last completion).
    completions: HashMap<String, (u32, i64)>,
    /// Quest name to every turn-in time, so the record can outlive the log.
    /// One entry per turn-in, in log order: a time appears more than once
    /// when the quest was turned in more than once that second.
    turn_in_times: HashMap<String, Vec<i64>>,
    /// Lowercased boss name to (kills, last kill).
    boss_kills: HashMap<String, (u32, i64)>,
    /// Lowercased giver name to what they have told you.
    ///
    /// The quest text is the part a written guide needs, and it exists only
    /// while you are standing in front of the NPC — hailing them is the only
    /// way it ever reaches the log.
    giver_text: HashMap<String, Vec<GiverLine>>,
}

/// Pull `[bracketed keywords]` out of a line of NPC dialogue: the words the
/// client marks as ones you can say back.
///
/// An unclosed bracket ends the scan rather than swallowing the rest of the
/// line: a stray `[` is far likelier to be punctuation than the start of a
/// keyword that runs to the end of a sentence.
fn bracketed_keywords(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let Some(close) = after.find(']') else { break };
        let kw = after[..close].trim();
        if !kw.is_empty() {
            out.push(kw.to_string());
        }
        rest = &after[close + 1..];
    }
    out
}

/// Add a parsed quantity to a count, saturating: a quantity too large for
/// the count holds it at `u32::MAX` rather than wrapping or truncating.
fn add(count: &mut u32, n: u64) {
    *count = count.saturating_add(u32::try_from(n).unwrap_or(u32::MAX));
}

impl SkyTracker {
    pub fn new() -> Self {
        Self {
            defs: seed_quests(),
            held: Some(HashMap::new()),
            ..Self::default()
        }
    }

    /// Held, as a tracker saved before the running balance was kept worked it
    /// out:
    /// looted less handed in less gone, regardless of order.
    fn legacy_held(&self, key: &str) -> u32 {
        let of = |m: &HashMap<String, u32>| m.get(key).copied().unwrap_or(0);
        of(&self.looted)
            .saturating_sub(of(&self.turned_in))
            .saturating_sub(of(&self.gone))
    }

    /// How many of an item (by [`item_key`]) you hold now.
    fn held_of(&self, key: &str) -> u32 {
        match &self.held {
            Some(h) => h.get(key).copied().unwrap_or(0),
            None => self.legacy_held(key),
        }
    }

    /// The running balance, brought over from the counters first if this
    /// tracker was saved before it was kept.
    fn held_mut(&mut self) -> &mut HashMap<String, u32> {
        if self.held.is_none() {
            let h = self
                .looted
                .keys()
                .map(|k| (k.clone(), self.legacy_held(k)))
                .filter(|(_, n)| *n > 0)
                .collect();
            self.held = Some(h);
        }
        self.held.get_or_insert_with(HashMap::new)
    }

    /// Replace the catalogue. Used when the caller loads it from disk.
    /// Per item (by [`crate::items::match_key`]): how many reached your
    /// bags (looted, less what was sold or transmuted on pickup), and how
    /// many were handed in. What another log of the same character, an
    /// alias's, needs to net its own counts against this one's.
    pub fn balances(&self) -> Vec<(String, u32, u32)> {
        let mut keys: Vec<&String> = self.looted.keys().chain(self.turned_in.keys()).collect();
        keys.sort();
        keys.dedup();
        keys.into_iter()
            .map(|k| {
                let looted = self.looted.get(k).copied().unwrap_or(0);
                let gone = self.gone.get(k).copied().unwrap_or(0);
                let given = self.turned_in.get(k).copied().unwrap_or(0);
                (
                    crate::items::match_key(k),
                    looted.saturating_sub(gone),
                    given,
                )
            })
            .collect()
    }

    pub fn set_definitions(&mut self, defs: Vec<SkyQuestDef>) {
        self.defs = defs;
    }

    /// Add or replace one quest, keyed by name.
    pub fn define(&mut self, def: SkyQuestDef) {
        match self.defs.iter_mut().find(|d| d.name == def.name) {
            Some(existing) => *existing = def,
            None => self.defs.push(def),
        }
    }

    /// Every turn-in seen, for persisting, ordered by quest, time and
    /// occurrence.
    ///
    /// Turn-ins of one quest in the same second are kept apart by
    /// [`SkyTurnIn::occurrence`], so a store keyed on the time alone no
    /// longer has to fold them into one.
    pub fn turn_in_log(&self) -> Vec<SkyTurnIn> {
        let mut log: Vec<SkyTurnIn> = Vec::new();
        for (quest, times) in &self.turn_in_times {
            let mut seen: HashMap<i64, u32> = HashMap::new();
            for at in times {
                let n = seen.entry(*at).or_insert(0);
                log.push(SkyTurnIn {
                    quest: quest.clone(),
                    at: *at,
                    occurrence: *n,
                });
                *n = n.saturating_add(1);
            }
        }
        log.sort();
        log
    }

    pub fn definitions(&self) -> &[SkyQuestDef] {
        &self.defs
    }

    /// Note a kill, counting it if it was one of the island nameds.
    ///
    /// Matched on the exact name the log writes. Trash often shares a boss's
    /// root — `a gorgalask` against `Gorgalosk` — and a loose match would
    /// report island clears that never happened.
    pub fn on_kill(&mut self, timestamp: i64, victim: &str) {
        let v = boss_key(victim);
        let known = SKY_ISLANDS
            .iter()
            .any(|(_, _, bosses)| bosses.iter().any(|b| boss_key(b) == v));
        if !known {
            return;
        }
        let e = self.boss_kills.entry(v).or_insert((0, 0));
        e.0 = e.0.saturating_add(1);
        e.1 = e.1.max(timestamp);
    }

    /// Note an item entering your inventory.
    pub fn on_loot(&mut self, item: &str, quantity: u64) {
        let n = quantity.max(1);
        // The balance first: brought over from the counters, it must not
        // already include this.
        add(self.held_mut().entry(item_key(item)).or_insert(0), n);
        self.count_looted(item, n);
    }

    /// Count an item as looted, whether or not it stayed.
    fn count_looted(&mut self, item: &str, n: u64) {
        add(self.looted.entry(item_key(item)).or_insert(0), n);
    }

    /// Note an item looted, and what became of it on pickup.
    ///
    /// Every disposition is evidence the item dropped and was yours, so all
    /// of them count as looted. Only what is still yours counts as held:
    ///
    /// - kept: held.
    /// - stored (a depot, a hoard): held. It is still yours and can be taken
    ///   out again, which the log would never show.
    /// - sold: not held.
    /// - transmuted: the item looted is not held, the one it became is — one
    ///   of it, as the client does not say how many. When the two share a
    ///   name (a graded item becoming its grade) it is one item looted.
    pub fn on_looted(&mut self, item: &str, quantity: u64, disposition: &LootDisposition) {
        let n = quantity.max(1);
        match disposition {
            LootDisposition::Kept | LootDisposition::Stored { .. } => self.on_loot(item, n),
            LootDisposition::Sold(_) => self.on_loot_gone(item, n),
            LootDisposition::Transmuted { into } if item_key(into) == item_key(item) => {
                self.on_loot(item, 1)
            }
            LootDisposition::Transmuted { into } => {
                self.on_loot_gone(item, n);
                self.on_loot(into, 1);
            }
        }
    }

    fn on_loot_gone(&mut self, item: &str, n: u64) {
        self.count_looted(item, n);
        add(self.gone.entry(item_key(item)).or_insert(0), n);
    }

    /// Note an item offered to an NPC.
    ///
    /// Held rather than consumed: the trade may still be cancelled, and
    /// deducting an item that never left your bags would under-report what you
    /// are holding.
    ///
    /// An offer to somebody else than the offers still pending were made to
    /// means that trade was backed out of: its offers are dropped, so they
    /// cannot ride along on the next NPC's turn-in.
    pub fn on_offer(&mut self, npc: &str, item: &str, quantity: u64) {
        let to = npc.to_lowercase();
        if self.pending_to.as_deref() != Some(to.as_str()) {
            self.pending_offers.clear();
            self.pending_to = Some(to);
        }
        self.pending_offers.push((item_key(item), quantity.max(1)));
    }

    /// Drop any offers still pending: the trade window cannot survive a zone
    /// change or a new login.
    pub fn clear_offers(&mut self) {
        self.pending_offers.clear();
        self.pending_to = None;
    }

    /// Note that a trade closed, consuming everything offered into it.
    ///
    /// If the items satisfy one of `npc`'s quests, that quest is recorded as
    /// turned in — matching on the giver as well as the items, so handing the
    /// same rune to a different class's NPC cannot be read as your completion.
    ///
    /// Only offers made to `npc` are consumed; any others were a trade backed
    /// out of and are dropped.
    pub fn on_trade_complete(&mut self, timestamp: i64, npc: &str) {
        let mut offered: Vec<(String, u64)> = std::mem::take(&mut self.pending_offers);
        if self.pending_to.take().as_deref() != Some(npc.to_lowercase().as_str()) {
            offered.clear();
        }
        if offered.is_empty() {
            return;
        }
        for (item, qty) in &offered {
            // Floored: more handed in than the log saw looted came from
            // before it began, and leaves nothing of a later drop owed. The
            // balance before the counter, which it may be brought over from.
            let n = u32::try_from(*qty).unwrap_or(u32::MAX);
            if let Some(h) = self.held_mut().get_mut(item) {
                *h = h.saturating_sub(n);
            }
            add(self.turned_in.entry(item.clone()).or_insert(0), *qty);
        }

        // What was handed over, summed per item across stacks and offers:
        // a quest listing an item twice needs two of it, whether they came
        // as one stack of two or as two offers.
        let mut given: HashMap<&str, u64> = HashMap::new();
        for (item, qty) in &offered {
            let n = given.entry(item.as_str()).or_insert(0);
            *n = n.saturating_add(*qty);
        }
        let matched = self.defs.iter().find(|d| {
            d.giver.eq_ignore_ascii_case(npc)
                && d.required_counts()
                    .iter()
                    .all(|(k, want)| given.get(k.as_str()).copied().unwrap_or(0) >= *want)
        });
        if let Some(d) = matched {
            let name = d.name.clone();
            let e = self.completions.entry(name.clone()).or_insert((0, 0));
            e.0 = e.0.saturating_add(1);
            e.1 = e.1.max(timestamp);
            // Every turn-in, a second's second one included: the
            // completion count above has it, and history must too.
            self.turn_in_times.entry(name).or_default().push(timestamp);
        }
    }

    /// Note a line spoken by an NPC.
    ///
    /// Kept only for known quest givers: everything else on the say channel is
    /// other players and passing NPCs, and storing it would bury the text that
    /// matters. Repeats are dropped, so re-hailing does not duplicate.
    pub fn on_giver_line(&mut self, timestamp: i64, speaker: &str, text: &str) {
        let key = speaker.to_lowercase();
        if !self
            .defs
            .iter()
            .any(|d| d.giver.eq_ignore_ascii_case(speaker))
        {
            return;
        }
        let lines = self.giver_text.entry(key).or_default();
        if lines.iter().any(|l| l.text == text) {
            return;
        }
        lines.push(GiverLine {
            at: timestamp,
            text: text.to_string(),
            keywords: bracketed_keywords(text),
        });
    }

    /// Note something you said, which may be a quest trigger phrase.
    ///
    /// Matched as the whole utterance rather than a substring: the phrases are
    /// bare words like "skill" and "force" that appear constantly in ordinary
    /// chat, and a substring match would claim you had started every quest.
    pub fn on_say(&mut self, timestamp: i64, text: &str) {
        let t = text.trim().trim_end_matches(['.', '!', '?']).to_lowercase();
        self.said.insert(t, timestamp);
    }

    /// Progress for every quest, flagged against the character's own classes.
    ///
    /// `active_classes` are full class names ("Warrior"). An empty slice marks
    /// everything relevant, which is the honest default before the class
    /// detector has an opinion.
    pub fn report(&self, active_classes: &[String]) -> SkyReport {
        self.report_for(active_classes, active_classes)
    }

    /// As [`Self::report`], but distinguishing the classes you play now from
    /// the wider set you have ever played.
    ///
    /// Visibility follows loadouts, not items. Basing it on progress instead
    /// looked reasonable and was not: Wind Runes are shared between classes,
    /// so holding one made every class's quest that uses it "in progress" —
    /// 92 of 95 quests, which is no filter at all.
    pub fn report_for(&self, active_classes: &[String], played_classes: &[String]) -> SkyReport {
        let active: std::collections::BTreeSet<String> =
            active_classes.iter().map(|c| c.to_lowercase()).collect();
        let played: std::collections::BTreeSet<String> =
            played_classes.iter().map(|c| c.to_lowercase()).collect();
        let mut quests: Vec<SkyQuestProgress> = self
            .defs
            .iter()
            .map(|d| {
                // What is held, handed out to the rows in order: an item
                // listed twice takes two, so one held cannot fill both.
                let mut left: HashMap<String, u32> = HashMap::new();
                let items: Vec<SkyItemProgress> = d
                    .required()
                    .into_iter()
                    .map(|i| {
                        let key = item_key(&i.name);
                        let looted = *self.looted.get(&key).unwrap_or(&0);
                        let turned_in = *self.turned_in.get(&key).unwrap_or(&0);
                        let held = self.held_of(&key);
                        let spare = left.entry(key).or_insert(held);
                        let have = *spare > 0;
                        *spare = spare.saturating_sub(1);
                        SkyItemProgress {
                            island: i.source.as_deref().and_then(island_of).map(str::to_string),
                            name: i.name,
                            source: i.source,
                            looted,
                            turned_in,
                            held,
                            have,
                        }
                    })
                    .collect();
                let have_count = items.iter().filter(|i| i.have).count();
                let completed = self.completions.get(&d.name).map(|c| c.0).unwrap_or(0);
                // A class you have played keeps its quests visible after a
                // respec: half-collected sets should not vanish the moment you
                // swap, which is exactly when you want to see what you hold
                // for them. A quest you have actually turned in stays visible
                // regardless.
                let key = d.class.to_lowercase();
                let mine = active.is_empty() || active.contains(&key);
                SkyQuestProgress {
                    relevant: mine || played.contains(&key) || completed > 0,
                    current_class: mine,
                    complete: have_count == items.len(),
                    need_count: items.len() - have_count,
                    have_count,
                    last_started: self.said.get(&d.phrase.to_lowercase()).copied(),
                    completed,
                    last_completed: self.completions.get(&d.name).map(|c| c.1),
                    giver_text: self
                        .giver_text
                        .get(&d.giver.to_lowercase())
                        .cloned()
                        .unwrap_or_default(),
                    name: d.name.clone(),
                    class: d.class.clone(),
                    giver: d.giver.clone(),
                    phrase: d.phrase.clone(),
                    reward: d.reward.clone(),
                    items,
                }
            })
            .collect();

        // Your own classes first, then closest to completion — fewest items
        // still missing.
        //
        // Ranked by what is *left*, not by what is held: the question this
        // list answers is "what can I finish soonest". Ties break toward the
        // quest with more already collected, which is the one more work has
        // gone into.
        quests.sort_by(rank);

        let known: std::collections::BTreeSet<String> = self
            .defs
            .iter()
            .flat_map(|d| d.required())
            .map(|i| item_key(&i.name))
            .collect();
        let unmatched_runes: Vec<String> = self
            .looted
            .keys()
            .filter(|k| k.contains("wind rune") && !known.contains(*k))
            .cloned()
            .collect();

        // An island is worth visiting for the items still missing from
        // quests you can see.
        //
        // "Can see" here means every quest the report calls relevant — the
        // widest set the Sky view can be showing. A caller narrowing that
        // further, as the view's class filter does, has to re-tally against
        // what it actually drew: this number is a default, not the answer to
        // whatever question the screen is asking. Each item carries the
        // island it resolves to so re-tallying does not mean re-parsing the
        // source notes.
        let wanted = wanted_by_island(&quests);

        let islands: Vec<IslandProgress> = SKY_ISLANDS
            .iter()
            .map(|(code, name, bosses)| {
                let bosses: Vec<BossKills> = bosses
                    .iter()
                    .map(|b| {
                        let k = self.boss_kills.get(&boss_key(b));
                        BossKills {
                            boss: b.to_string(),
                            kills: k.map(|x| x.0).unwrap_or(0),
                            last: k.map(|x| x.1),
                        }
                    })
                    .collect();
                IslandProgress {
                    code: code.to_string(),
                    name: name.to_string(),
                    kills: bosses.iter().map(|b| b.kills).sum(),
                    last: bosses.iter().filter_map(|b| b.last).max(),
                    items_wanted: *wanted.get(*code).unwrap_or(&0),
                    bosses,
                }
            })
            .collect();

        SkyReport {
            islands,
            ready: quests.iter().filter(|q| q.complete && q.relevant).count(),
            relevant_count: quests.iter().filter(|q| q.relevant).count(),
            quests,
            unmatched_runes,
        }
    }
}

/// Your own classes first, then closest to completion: fewest items still
/// missing, ties toward the quest with more already collected.
fn rank(a: &SkyQuestProgress, b: &SkyQuestProgress) -> std::cmp::Ordering {
    b.relevant
        .cmp(&a.relevant)
        .then(b.complete.cmp(&a.complete))
        .then(a.need_count.cmp(&b.need_count))
        .then(b.have_count.cmp(&a.have_count))
        .then(a.name.cmp(&b.name))
}

/// Items still missing from the relevant quests, by island code.
fn wanted_by_island(quests: &[SkyQuestProgress]) -> HashMap<String, u32> {
    let mut wanted: HashMap<String, u32> = HashMap::new();
    for q in quests.iter().filter(|q| q.relevant && !q.complete) {
        for i in q.items.iter().filter(|i| !i.have) {
            if let Some(code) = i.island.as_deref() {
                *wanted.entry(code.to_string()).or_insert(0) += 1;
            }
        }
    }
    wanted
}

impl SkyReport {
    /// Raise each item's held count to what `listed` says is held (by
    /// [`crate::items::match_key`]): an inventory dump, which knows what was
    /// looted before the log began. The larger count wins, since the dump
    /// knows nothing of a hand-in after it was written. Rows, readiness,
    /// order and the islands' wants are worked out again. Returns how many
    /// items the listing added over the log's count.
    pub fn top_up_held(&mut self, listed: &HashMap<String, u32>) -> u32 {
        let mut added: HashMap<String, u32> = HashMap::new();
        for q in self.quests.iter_mut() {
            let mut left: HashMap<String, u32> = HashMap::new();
            for i in q.items.iter_mut() {
                let key = crate::items::match_key(&i.name);
                let n = listed.get(&key).copied().unwrap_or(0);
                if n > i.held {
                    added.insert(key.clone(), n - i.held);
                    i.held = n;
                }
                let spare = left.entry(key).or_insert(i.held);
                i.have = *spare > 0;
                *spare = spare.saturating_sub(1);
            }
            q.have_count = q.items.iter().filter(|i| i.have).count();
            q.need_count = q.items.len() - q.have_count;
            q.complete = q.need_count == 0;
        }
        self.quests.sort_by(rank);
        let wanted = wanted_by_island(&self.quests);
        for island in self.islands.iter_mut() {
            island.items_wanted = wanted.get(&island.code).copied().unwrap_or(0);
        }
        self.ready = self
            .quests
            .iter()
            .filter(|q| q.complete && q.relevant)
            .count();
        added.values().sum()
    }
}

/// Normalise a creature name for matching.
///
/// The client is inconsistent about leading articles — it writes
/// `a thunder spirit princess` for a named the wiki calls
/// `Thunder Spirit Princess` — so the article is dropped on both sides. This
/// stays safe against trash lookalikes because they differ in the *name*, not
/// the article: `a gorgalask` and `Gorgalosk` remain distinct.
fn boss_key(name: &str) -> String {
    let n = name.trim().to_lowercase();
    for article in ["a ", "an ", "the "] {
        if let Some(rest) = n.strip_prefix(article) {
            return rest.to_string();
        }
    }
    n
}

/// Which island a quest table's source note points at.
///
/// The notes are transcribed as written and not all of them are island codes.
/// The tables mark an island's trash rather than its named as `7-Trash`, and
/// in a few rows write the bare number — `7` for Drake Island, `6` for Bee
/// Island. Matching the note whole meant those four rows counted toward no
/// island at all, so an island under-reported what it still owed you.
///
/// The leading number is what identifies the island, so that is what is
/// compared; the suffix is a note about *where on* the island, which is a
/// distinction the player wants to read but not one to tally separately.
/// `1.5` stays distinct from `1` because the whole number is compared, not
/// its first character.
///
/// The rune's own `"rune"` marker resolves to nothing on purpose: runes drop
/// across the plane, so charging one to an island would invent a destination.
fn island_of(source: &str) -> Option<&'static str> {
    let head = |s: &str| s.split('-').next().unwrap_or("").trim().to_string();
    let want = head(source);
    if want.is_empty() {
        return None;
    }
    SKY_ISLANDS
        .iter()
        .find(|(code, _, _)| head(code) == want)
        .map(|(code, _, _)| *code)
}

/// Normalise an item name for matching, dropping any `+N` upgrade grade.
///
/// Drops arrive graded — `Woven Skull Cap +1`, `Silvery Ring +2` — and the
/// grade is a bonus on the same item, not a different one. The quest tables
/// are transcribed ungraded, so keying on the raw name hid every graded drop
/// from the tracker: an item you were holding read as one you still needed.
///
/// The offers in the log settle that the grade is cosmetic to a turn-in — a
/// `+1` Amethyst Amulet and a `+2` Silvery Ring were both accepted by their
/// givers — so a graded drop counts in full toward the quest that wants it.
///
/// The rule itself lives in [`crate::items::canonical_item`], next to the
/// article-stripping its NPC counterpart does; a second copy here would be a
/// second thing to keep true.
fn item_key(name: &str) -> String {
    crate::items::canonical_item(name).to_lowercase()
}

/// The transcribed quest tables, shipped so a fresh install is useful.
///
/// Every class, as written on the quest tables. Item `source` strings are
/// the island shorthand from those tables (`3-Gorga`, `7-SotS`, `8-EoV`) and
/// are notes for the player, never matched against anything.
///
/// Trigger phrases are not unique across classes — Warrior and Cleric both
/// answer to `skill`, Bard and Beastlord both to `wind` — so a phrase marks
/// every quest that uses it as started. Filtering to your own classes is
/// what keeps that from being misleading.
///
/// The tables are data, in `assets/sky-quests.json`, read at build time; see
/// [`validate`] for what every entry must hold. A table that fails it fails
/// the tests rather than reaching a player.
pub fn seed_quests() -> Vec<SkyQuestDef> {
    serde_json::from_str(SEED).expect("assets/sky-quests.json parses; tested")
}

const SEED: &str = include_str!("../assets/sky-quests.json");

/// Every problem in a quest table, or none: each quest has a name (unique),
/// a class the game has, a giver (one per class), a phrase, a rune and a
/// reward; every item has a name; and every source names an island.
pub fn validate(quests: &[SkyQuestDef]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut names = std::collections::HashSet::new();
    let mut givers: HashMap<&str, &str> = HashMap::new();
    for q in quests {
        let at = if q.name.is_empty() {
            "a quest with no name"
        } else {
            &q.name
        };
        for (field, value) in [
            ("name", &q.name),
            ("giver", &q.giver),
            ("phrase", &q.phrase),
            ("rune", &q.rune),
            ("reward", &q.reward),
        ] {
            if value.trim().is_empty() {
                problems.push(format!("{at}: no {field}"));
            }
        }
        if !names.insert(q.name.as_str()) {
            problems.push(format!("{at}: named twice"));
        }
        if !crate::class::Class::ALL.iter().any(|c| c.name() == q.class) {
            problems.push(format!("{at}: {:?} is not a class", q.class));
        }
        match givers.insert(q.class.as_str(), q.giver.as_str()) {
            Some(other) if other != q.giver => problems.push(format!(
                "{at}: given by {}, but other {} quests by {other}",
                q.giver, q.class
            )),
            _ => {}
        }
        if q.items.is_empty() {
            problems.push(format!("{at}: no items besides the rune"));
        }
        for item in &q.items {
            if item.name.trim().is_empty() {
                problems.push(format!("{at}: an item with no name"));
            }
            if let Some(source) = item.source.as_deref().filter(|s| island_of(s).is_none()) {
                problems.push(format!(
                    "{at}: {}'s source {source:?} names no island",
                    item.name
                ));
            }
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An inventory dump fills in what the log never saw looted, and never
    /// lowers what the log accounts for.
    #[test]
    fn a_dump_tops_up_what_is_held_and_finishes_a_quest() {
        let mut t = SkyTracker::new();
        let def = t.definitions()[0].clone();
        t.on_loot(&def.rune, 1);
        let mut r = t.report(std::slice::from_ref(&def.class));
        let mut listed = HashMap::new();
        for i in &def.items {
            *listed
                .entry(crate::items::match_key(&i.name))
                .or_insert(0u32) += 1;
        }
        // The dump lists no rune: the log's one stands.
        let added = r.top_up_held(&listed);
        assert_eq!(added as usize, listed.values().sum::<u32>() as usize);
        let q = r.quests.iter().find(|q| q.name == def.name).unwrap();
        assert!(q.complete, "{:?}", q.items);
        assert_eq!(q.need_count, 0);
        assert!(r.ready >= 1);
    }

    /// Spot-checks across the transcription, including the rows most easily
    /// mangled: three-item quests, and quests whose only requirement is the
    /// rune plus one no-source item.
    #[test]
    fn the_seeded_table_matches_the_transcribed_source() {
        let q = seed_quests();
        assert_eq!(validate(&q), Vec::<String>::new());
        assert_eq!(q.len(), 95, "every class transcribed");

        let by = |n: &str| q.iter().find(|d| d.name == n).unwrap().clone();

        let smash = by("Warrior Test of Smash");
        assert_eq!(smash.giver, "Torgon Blademaster");
        assert_eq!(smash.rune, "Wind Rune Jaka");
        assert_eq!(smash.reward, "Dagas");
        assert_eq!(smash.items.len(), 2);

        let claw = by("Beastlord Test of Claw");
        assert_eq!(claw.items.len(), 3);
        assert_eq!(claw.reward, "Windhowl, Spirit Render");
        // A listed item with no island shorthand keeps a None source.
        assert_eq!(claw.items[2].name, "Brass Knuckles");
        assert_eq!(claw.items[2].source, None);

        let disp = by("Magician Test of Displacement");
        assert_eq!(disp.items.len(), 3);
        assert_eq!(disp.reward, "Staff of Elemental Mastery: Air");

        // Shadow Knight's envenoming quest lists a single sourceless item.
        let env = by("Shadow Knight Test of Envenoming");
        assert_eq!(env.items.len(), 1);
        assert_eq!(env.items[0].name, "Efreeti War Shield");

        // Multi-word phrases survive transcription.
        assert_eq!(by("Ranger Test of The Earth").phrase, "elemental earth");
        assert_eq!(by("Berserker Test of Fools Errand").phrase, "fools errand");

        assert_eq!(
            q.iter().filter(|d| d.class == "Paladin").count(),
            4,
            "Paladin has four quests, not six"
        );
    }

    /// What the table check refuses: each fault is named.
    #[test]
    fn a_bad_quest_table_is_refused_with_reasons() {
        let mut q = seed_quests();
        q[1].name = q[0].name.clone();
        q[2].class = "Pirate".into();
        q[3].giver = "Somebody Else".into();
        q[4].rune.clear();
        q[5].items[0].source = Some("99-Nowhere".into());
        let problems = validate(&q);
        for want in [
            "named twice",
            "\"Pirate\" is not a class",
            "given by Somebody Else",
            "no rune",
            "names no island",
        ] {
            assert!(
                problems.iter().any(|p| p.contains(want)),
                "{want}: {problems:?}"
            );
        }
    }

    /// Swapping a class must not hide the sets you were part-way through
    /// collecting for it.
    #[test]
    fn quests_of_a_class_you_used_to_play_stay_visible() {
        let mut t = SkyTracker::new();
        t.on_loot("Wind Rune Meda", 1);
        let now = ["Shaman".to_string(), "Warrior".to_string()];
        let played = ["Shaman".into(), "Warrior".into(), "Druid".into()];
        let r = t.report_for(&now, &played);

        let wolf = r
            .quests
            .iter()
            .find(|q| q.name == "Druid Test of Wolf")
            .unwrap();
        assert!(wolf.relevant, "a class you played stays in view");
        assert!(!wolf.current_class, "but it is not one you play now");

        // A class never played stays hidden, even holding a shared rune of
        // theirs — Wind Rune Meda is also the Cleric's and the Ranger's.
        let cleric = r
            .quests
            .iter()
            .find(|q| q.name == "Cleric Test of Skill")
            .unwrap();
        assert!(!cleric.relevant, "a shared rune is not a reason to show it");
    }

    /// Runes are shared between classes, so holding one must not make every
    /// class's quest that uses it count as yours.
    #[test]
    fn a_shared_rune_does_not_make_every_class_relevant() {
        let mut t = SkyTracker::new();
        // Held by Wizard, Enchanter, Rogue, Paladin and Beastlord quests.
        t.on_loot("Wind Rune Izah", 1);
        let me = ["Druid".to_string()];
        let r = t.report_for(&me, &me);
        assert_eq!(
            r.relevant_count,
            6,
            "only the Druid six: {:?}",
            r.quests
                .iter()
                .filter(|q| q.relevant)
                .map(|q| &q.name)
                .collect::<Vec<_>>()
        );
    }

    /// A finished turn-in is history worth keeping in view too.
    #[test]
    fn a_completed_quest_stays_visible_after_a_respec() {
        let mut t = SkyTracker::new();
        for i in ["Wind Rune Izah", "Storm Sky Opal", "Efreeti Scimitar"] {
            t.on_loot(i, 1);
            t.on_offer("Strandar Pinemist", i, 1);
        }
        t.on_trade_complete(5000, "Strandar Pinemist");
        let r = t.report_for(&["Shaman".to_string()], &["Shaman".to_string()]);
        let nature = r
            .quests
            .iter()
            .find(|q| q.name == "Druid Test of Nature")
            .unwrap();
        assert_eq!(nature.have_count, 0, "items were handed over");
        assert!(nature.relevant, "completed quests stay visible");
        assert!(!nature.current_class);
    }

    /// Trash often shares a named's root. Only the named counts — it is the
    /// one that drops the island's quest item.
    #[test]
    fn island_kills_count_only_the_named() {
        let mut t = SkyTracker::new();
        t.on_kill(100, "Gorgalosk");
        t.on_kill(200, "a gorgalask");
        t.on_kill(300, "A GORGALOSK");

        let r = t.report(&[]);
        let harpy = r.islands.iter().find(|i| i.code == "3-Gorga").unwrap();
        assert_eq!(harpy.kills, 2, "both spellings of the named, not the trash");
        assert_eq!(harpy.last, Some(300));
    }

    /// The client writes some nameds with a leading article and the wiki does
    /// not; the article must not hide the kill.
    #[test]
    fn a_leading_article_does_not_hide_a_named() {
        let mut t = SkyTracker::new();
        t.on_kill(100, "a thunder spirit princess");
        t.on_kill(200, "A thunder spirit princess");
        let r = t.report(&[]);
        let fairy = r.islands.iter().find(|i| i.code == "1").unwrap();
        assert_eq!(fairy.kills, 2);
    }

    /// Bee Island holds several nameds; merging them would invent a boss that
    /// does not exist.
    #[test]
    fn an_island_with_several_nameds_counts_them_separately() {
        let mut t = SkyTracker::new();
        t.on_kill(100, "Bazzt Zzzt");
        t.on_kill(200, "Bzzazzt");
        t.on_kill(300, "Bzzazzt");

        let r = t.report(&[]);
        let bee = r.islands.iter().find(|i| i.code == "6-BZ").unwrap();
        assert_eq!(bee.kills, 3, "three kills across the island");
        let by = |n: &str| bee.bosses.iter().find(|b| b.boss == n).unwrap().kills;
        assert_eq!(by("Bazzt Zzzt"), 1);
        assert_eq!(by("Bzzazzt"), 2);
        assert_eq!(bee.last, Some(300));
    }

    /// The tables do not spell the island code out every time, and a note
    /// matched whole left those rows counted toward nothing.
    #[test]
    fn a_source_note_resolves_to_its_island_however_it_is_written() {
        assert_eq!(island_of("7-SotS"), Some("7-SotS"));
        assert_eq!(island_of("7-Trash"), Some("7-SotS"), "trash is still there");
        assert_eq!(island_of("7"), Some("7-SotS"));
        assert_eq!(island_of("6"), Some("6-BZ"));
        assert_eq!(island_of("2-PoS"), Some("2-PoS"));
        // The half-island is its own place, not a prefix of the first.
        assert_eq!(island_of("1"), Some("1"));
        assert_eq!(island_of("1.5"), Some("1.5"));
        // Runes drop plane-wide; charging one to an island would invent a
        // destination.
        assert_eq!(island_of("rune"), None);
        assert_eq!(island_of(""), None);
        assert_eq!(island_of("9-Nowhere"), None);

        // Every note in the shipped table resolves, or an island is silently
        // under-reporting what it owes.
        for d in seed_quests() {
            for i in &d.items {
                if let Some(s) = &i.source {
                    assert!(island_of(s).is_some(), "{} has no island: {s}", i.name);
                }
            }
        }
    }

    /// The items an island owes you have to include the ones its trash drops.
    #[test]
    fn an_island_counts_the_items_its_trash_drops() {
        let mut t = SkyTracker::new();
        // Warrior Test of Smash: rune + Djinni War Blade (7-SotS) + Gem of
        // Invigoration (7-Trash). Hold the first two, so only the trash drop
        // is missing.
        t.on_loot("Wind Rune Jaka", 1);
        t.on_loot("Djinni War Blade", 1);
        let r = t.report(&["Warrior".to_string()]);

        let gem = r
            .quests
            .iter()
            .find(|q| q.name == "Warrior Test of Smash")
            .unwrap()
            .items
            .iter()
            .find(|i| i.name == "Gem of Invigoration")
            .unwrap();
        assert_eq!(
            gem.source.as_deref(),
            Some("7-Trash"),
            "note kept as written"
        );
        assert_eq!(gem.island.as_deref(), Some("7-SotS"), "but tallied there");

        let drake = r.islands.iter().find(|i| i.code == "7-SotS").unwrap();
        assert!(drake.items_wanted >= 1, "the trash drop counts");
    }

    /// An island is worth visiting for what it still owes you.
    #[test]
    fn an_island_reports_how_many_wanted_items_it_sources() {
        let mut t = SkyTracker::new();
        // Warrior Test of Skill wants Azure Ring (3-Gorga); hold only the rune.
        t.on_loot("Wind Rune Neza", 1);
        let r = t.report(&["Warrior".to_string()]);
        let harpy = r.islands.iter().find(|i| i.code == "3-Gorga").unwrap();
        assert!(harpy.items_wanted >= 1, "Azure Ring is still needed there");

        // Nothing is wanted from an island whose quests are all complete or
        // belong to classes not shown.
        assert!(r.islands.iter().all(|i| i.items_wanted <= 6));
    }

    /// A completed turn-in consumes the items and records the quest.
    #[test]
    fn a_completed_trade_consumes_items_and_records_the_quest() {
        let mut t = SkyTracker::new();
        for i in ["Wind Rune Izah", "Storm Sky Opal", "Efreeti Scimitar"] {
            t.on_loot(i, 1);
        }
        let me = ["Druid".to_string()];
        assert_eq!(t.report(&me).ready, 1, "ready before handing in");

        for i in ["Efreeti Scimitar", "Storm Sky Opal", "Wind Rune Izah"] {
            t.on_offer("Strandar Pinemist", i, 1);
        }
        t.on_trade_complete(5000, "Strandar Pinemist");

        let r = t.report(&me);
        let q = r
            .quests
            .iter()
            .find(|q| q.name == "Druid Test of Nature")
            .unwrap();
        assert_eq!(q.completed, 1);
        assert_eq!(q.last_completed, Some(5000));
        assert_eq!(q.have_count, 0, "the items were handed over");
        assert!(q.items.iter().all(|i| i.turned_in == 1 && i.held == 0));
        assert_eq!(r.ready, 0, "no longer ready — you gave them away");
    }

    /// Turn-ins are logged individually so the count can outlive the log.
    #[test]
    fn every_turn_in_is_recorded_for_history() {
        let mut t = SkyTracker::new();
        for at in [1000i64, 2000] {
            for i in ["Wind Rune Izah", "Storm Sky Opal", "Efreeti Scimitar"] {
                t.on_loot(i, 1);
                t.on_offer("Strandar Pinemist", i, 1);
            }
            t.on_trade_complete(at, "Strandar Pinemist");
        }
        let log = t.turn_in_log();
        assert_eq!(log.len(), 2);
        assert!(log.iter().all(|r| r.quest == "Druid Test of Nature"));
        assert_eq!(
            t.report(&[])
                .quests
                .iter()
                .find(|q| q.name == "Druid Test of Nature")
                .unwrap()
                .completed,
            2
        );
    }

    /// A log that starts mid-session can open with a hand-in of items looted
    /// before it began. A copy looted afterwards is in the bags, and must
    /// read as held.
    #[test]
    fn a_hand_in_from_before_the_log_does_not_cancel_a_later_drop() {
        let mut t = SkyTracker::new();
        for i in ["Wind Rune Izah", "Storm Sky Opal", "Efreeti Scimitar"] {
            t.on_offer("Strandar Pinemist", i, 1);
        }
        t.on_trade_complete(1000, "Strandar Pinemist");
        t.on_looted("Wind Rune Izah", 1, &LootDisposition::Kept);
        // Sold on pickup: looted, never held.
        t.on_looted(
            "Storm Sky Opal",
            1,
            &LootDisposition::Sold(crate::event::Coin::default()),
        );
        // Transmuted into its own grade: one of it, held.
        t.on_looted(
            "Efreeti Scimitar",
            1,
            &LootDisposition::Transmuted {
                into: "Efreeti Scimitar +1".into(),
            },
        );

        let r = t.report(&["Druid".to_string()]);
        let nature = r
            .quests
            .iter()
            .find(|q| q.name == "Druid Test of Nature")
            .unwrap();
        assert_eq!(nature.completed, 1);
        let by = |n: &str| nature.items.iter().find(|i| i.name == n).unwrap();
        let rune = by("Wind Rune Izah");
        assert_eq!((rune.looted, rune.turned_in, rune.held), (1, 1, 1));
        assert!(rune.have);
        let opal = by("Storm Sky Opal");
        assert_eq!((opal.looted, opal.turned_in, opal.held), (1, 1, 0));
        let blade = by("Efreeti Scimitar");
        assert_eq!((blade.looted, blade.turned_in, blade.held), (1, 1, 1));

        // Handing in more than is held leaves none, never a debt.
        t.on_offer("Strandar Pinemist", "Wind Rune Izah", 3);
        t.on_trade_complete(2000, "Strandar Pinemist");
        t.on_loot("Wind Rune Izah", 1);
        let r = t.report(&[]);
        let rune = r
            .quests
            .iter()
            .flat_map(|q| q.items.iter())
            .find(|i| i.name == "Wind Rune Izah")
            .unwrap();
        assert_eq!((rune.looted, rune.turned_in, rune.held), (2, 4, 1));
    }

    /// A tracker saved before the running balance was kept still reads, with
    /// held worked out from its counters, and carries on from there.
    #[test]
    fn a_tracker_saved_without_the_balance_still_reads() {
        let mut t = SkyTracker::new();
        t.on_loot("Wind Rune Izah", 3);
        t.on_offer("Strandar Pinemist", "Wind Rune Izah", 1);
        t.on_trade_complete(1000, "Strandar Pinemist");
        let mut saved = serde_json::to_value(&t).unwrap();
        saved.as_object_mut().unwrap().remove("held");
        let mut old: SkyTracker = serde_json::from_value(saved).unwrap();
        let held = |t: &SkyTracker| {
            t.report(&[])
                .quests
                .iter()
                .flat_map(|q| q.items.clone())
                .find(|i| i.name == "Wind Rune Izah")
                .unwrap()
                .held
        };
        assert_eq!(held(&old), 2);
        old.on_offer("Strandar Pinemist", "Wind Rune Izah", 1);
        old.on_trade_complete(2000, "Strandar Pinemist");
        old.on_loot("Wind Rune Izah", 1);
        assert_eq!(held(&old), 2);
    }

    /// Two complete turn-ins in the same second are two in history too, told
    /// apart so a store keyed on the record keeps both and a replay adds none.
    #[test]
    fn turn_ins_in_the_same_second_stay_distinct_in_history() {
        let mut t = SkyTracker::new();
        for _ in 0..2 {
            for i in ["Wind Rune Izah", "Storm Sky Opal", "Efreeti Scimitar"] {
                t.on_loot(i, 1);
                t.on_offer("Strandar Pinemist", i, 1);
            }
            t.on_trade_complete(3000, "Strandar Pinemist");
        }
        let nature = |t: &SkyTracker| {
            t.report(&[])
                .quests
                .into_iter()
                .find(|q| q.name == "Druid Test of Nature")
                .unwrap()
        };
        assert_eq!(nature(&t).completed, 2);
        let log = t.turn_in_log();
        let at = |o| SkyTurnIn {
            quest: "Druid Test of Nature".into(),
            at: 3000,
            occurrence: o,
        };
        assert_eq!(log, vec![at(0), at(1)]);
        // Read back from a store, which keeps them as a set: still two.
        let stored: std::collections::BTreeSet<SkyTurnIn> =
            log.iter().chain(t.turn_in_log().iter()).cloned().collect();
        assert_eq!(stored.len(), 2, "a replay adds nothing");

        // A record kept before occurrences existed reads as the first.
        let old: SkyTurnIn =
            serde_json::from_str(r#"{"quest":"Druid Test of Nature","at":3000}"#).unwrap();
        assert_eq!(old, at(0));
    }

    /// A quest of the player's own listing one item twice.
    fn two_gem_quest() -> SkyQuestDef {
        SkyQuestDef {
            name: "Druid Test of Twins".into(),
            class: "Druid".into(),
            giver: "Strandar Pinemist".into(),
            phrase: "twins".into(),
            rune: "Wind Rune Izah".into(),
            items: vec![
                SkyItem {
                    name: "Storm Sky Opal".into(),
                    source: None,
                },
                SkyItem {
                    name: "Storm Sky Opal".into(),
                    source: None,
                },
            ],
            reward: "Something Paired".into(),
        }
    }

    fn twins(t: &SkyTracker) -> SkyQuestProgress {
        t.report(&[])
            .quests
            .into_iter()
            .find(|q| q.name == "Druid Test of Twins")
            .unwrap()
    }

    /// An item listed twice needs two held for the quest to be ready.
    #[test]
    fn an_item_listed_twice_needs_two_held() {
        let mut t = SkyTracker::new();
        t.define(two_gem_quest());
        t.on_loot("Wind Rune Izah", 1);
        t.on_loot("Storm Sky Opal", 1);
        let q = twins(&t);
        assert_eq!(
            q.items.iter().map(|i| i.have).collect::<Vec<_>>(),
            [true, true, false],
            "one opal fills one row"
        );
        assert_eq!((q.have_count, q.need_count, q.complete), (2, 1, false));

        t.on_loot("Storm Sky Opal", 1);
        assert!(twins(&t).complete, "a second opal fills the second row");
    }

    /// A turn-in of a quest listing an item twice completes only with two
    /// of it handed over, in one stack or in separate offers.
    #[test]
    fn an_item_listed_twice_must_be_handed_over_twice() {
        // One copy short.
        let mut t = SkyTracker::new();
        t.define(two_gem_quest());
        t.on_offer("Strandar Pinemist", "Wind Rune Izah", 1);
        t.on_offer("Strandar Pinemist", "Storm Sky Opal", 1);
        t.on_trade_complete(1000, "Strandar Pinemist");
        assert_eq!(twins(&t).completed, 0, "one opal is not two");

        // Enough in one stack.
        let mut t = SkyTracker::new();
        t.define(two_gem_quest());
        t.on_offer("Strandar Pinemist", "Wind Rune Izah", 1);
        t.on_offer("Strandar Pinemist", "Storm Sky Opal", 2);
        t.on_trade_complete(1000, "Strandar Pinemist");
        assert_eq!(twins(&t).completed, 1, "a stack of two");

        // Enough in separate offers, one of them graded.
        let mut t = SkyTracker::new();
        t.define(two_gem_quest());
        t.on_offer("Strandar Pinemist", "Storm Sky Opal", 1);
        t.on_offer("Strandar Pinemist", "Wind Rune Izah", 1);
        t.on_offer("Strandar Pinemist", "Storm Sky Opal +1", 1);
        t.on_trade_complete(1000, "Strandar Pinemist");
        assert_eq!(twins(&t).completed, 1, "two offers of one");
    }

    /// A trade backed out of must not consume anything.
    #[test]
    fn offers_without_a_completed_trade_are_not_consumed() {
        let mut t = SkyTracker::new();
        t.on_loot("Wind Rune Izah", 1);
        t.on_offer("Strandar Pinemist", "Wind Rune Izah", 1);
        // No completion line: the window was closed.
        let r = t.report(&["Druid".to_string()]);
        let rune = r
            .quests
            .iter()
            .flat_map(|q| q.items.iter())
            .find(|i| i.name == "Wind Rune Izah")
            .unwrap();
        assert_eq!(rune.held, 1, "still yours until the trade closes");
        assert_eq!(rune.turned_in, 0);
    }

    /// An offer to one NPC, backed out of, is not part of the next NPC's
    /// turn-in, and a zone change ends a trade window.
    #[test]
    fn an_abandoned_offer_does_not_join_the_next_trade() {
        let mut t = SkyTracker::new();
        for i in ["Wind Rune Izah", "Storm Sky Opal", "Efreeti Scimitar"] {
            t.on_loot(i, 1);
        }
        t.on_offer("Torgon Blademaster", "Wind Rune Izah", 1);
        t.on_offer("Strandar Pinemist", "Storm Sky Opal", 1);
        t.on_offer("Strandar Pinemist", "Efreeti Scimitar", 1);
        t.on_trade_complete(5000, "Strandar Pinemist");
        let r = t.report(&[]);
        let nature = r
            .quests
            .iter()
            .find(|q| q.name == "Druid Test of Nature")
            .unwrap();
        assert_eq!(nature.completed, 0, "the rune went to nobody");
        let rune = nature
            .items
            .iter()
            .find(|i| i.name == "Wind Rune Izah")
            .unwrap();
        assert_eq!((rune.held, rune.turned_in), (1, 0));

        let mut t = SkyTracker::new();
        t.on_offer("Strandar Pinemist", "Wind Rune Izah", 1);
        t.clear_offers();
        t.on_trade_complete(5000, "Strandar Pinemist");
        assert_eq!(t.turned_in.get("wind rune izah"), None);
    }

    /// A quantity too large for the count holds it at the top rather than
    /// truncating: 2^40 as a u32 is zero.
    #[test]
    fn a_huge_quantity_saturates_the_count() {
        let mut t = SkyTracker::new();
        t.on_loot("Wind Rune Izah", crate::parser::MAX_AMOUNT);
        t.on_loot("Wind Rune Izah", crate::parser::MAX_AMOUNT);
        t.on_offer("Strandar Pinemist", "Wind Rune Izah", 1);
        t.on_trade_complete(5000, "Strandar Pinemist");
        let r = t.report(&[]);
        let rune = r
            .quests
            .iter()
            .flat_map(|q| q.items.iter())
            .find(|i| i.name == "Wind Rune Izah")
            .unwrap();
        assert_eq!(rune.looted, u32::MAX);
        assert_eq!(rune.held, u32::MAX - 1);
    }

    /// Handing a rune to another class's NPC is not your completion.
    #[test]
    fn a_trade_with_the_wrong_giver_completes_nothing() {
        let mut t = SkyTracker::new();
        for i in ["Wind Rune Izah", "Storm Sky Opal", "Efreeti Scimitar"] {
            t.on_loot(i, 1);
            t.on_offer("Torgon Blademaster", i, 1);
        }
        t.on_trade_complete(5000, "Torgon Blademaster");
        let r = t.report(&[]);
        assert!(r.quests.iter().all(|q| q.completed == 0));
        // The items still left your bags, whoever took them.
        let rune = r
            .quests
            .iter()
            .flat_map(|q| q.items.iter())
            .find(|i| i.name == "Wind Rune Izah")
            .unwrap();
        assert_eq!(rune.held, 0);
    }

    /// Different classes share trigger phrases; the class filter is what stops
    /// that being misread as progress on a quest you never took.
    #[test]
    fn quests_for_other_classes_are_marked_and_ranked_below_your_own() {
        let mut t = SkyTracker::new();
        t.on_say(100, "skill"); // Warrior *and* Cleric answer to this
        let r = t.report(&["Warrior".to_string()]);

        let war = r
            .quests
            .iter()
            .find(|q| q.name == "Warrior Test of Skill")
            .unwrap();
        let cle = r
            .quests
            .iter()
            .find(|q| q.name == "Cleric Test of Skill")
            .unwrap();
        assert!(war.relevant);
        assert!(!cle.relevant, "Cleric quest is not yours");
        assert!(war.last_started.is_some() && cle.last_started.is_some());

        assert_eq!(r.relevant_count, 6);
        assert!(r.quests[0].relevant, "your own classes lead the list");
    }

    #[test]
    fn with_no_known_classes_everything_is_relevant() {
        let t = SkyTracker::new();
        let r = t.report(&[]);
        assert_eq!(r.relevant_count, r.quests.len());
    }

    /// The rune is consumed alongside the drops, so it is a requirement even
    /// though the table lists it in its own column.
    #[test]
    fn the_rune_counts_as_a_required_item() {
        let t = SkyTracker::new();
        let r = t.report(&[]);
        let skill = r
            .quests
            .iter()
            .find(|q| q.name == "Warrior Test of Skill")
            .unwrap();
        assert_eq!(skill.items.len(), 2, "rune plus one drop");
        assert!(skill.items.iter().any(|i| i.name == "Wind Rune Neza"));
    }

    #[test]
    fn a_quest_is_ready_only_when_every_piece_is_looted() {
        let mut t = SkyTracker::new();
        let me = ["Warrior".to_string()];
        t.on_loot("Azure Ring", 1);
        assert_eq!(t.report(&me).ready, 0, "rune still missing");
        t.on_loot("wind rune neza", 1); // case-insensitive
        let r = t.report(&me);
        assert_eq!(r.ready, 1);
        assert_eq!(
            r.quests[0].name, "Warrior Test of Skill",
            "ready quest leads"
        );
    }

    /// Ordered by what is still missing, so the quest you can finish soonest
    /// leads — even if a longer one has more pieces collected.
    #[test]
    fn quests_are_ordered_by_how_close_to_finished_they_are() {
        let mut t = SkyTracker::new();
        // Bard Test of Harmony: rune + 2 items, two of three held → 1 missing.
        t.on_loot("Wind Rune Heda", 1);
        t.on_loot("Nebulous Diamond", 1);
        // Bard Test of Pitch: rune + 1 item, rune only → 1 missing, shorter.
        t.on_loot("Wind Rune Azia", 1);
        // Bard Test of Brass: rune + 2 items, rune only → 2 missing.
        t.on_loot("Wind Rune Fana", 1);

        let r = t.report(&["Bard".to_string()]);
        let started: Vec<(&str, usize)> = r
            .quests
            .iter()
            .filter(|q| q.relevant && q.have_count > 0)
            .map(|q| (q.name.as_str(), q.need_count))
            .collect();
        // Ordered by what is left, fewest first, all the way down.
        assert!(
            started.windows(2).all(|w| w[0].1 <= w[1].1),
            "not ordered by need: {started:?}"
        );
        assert_eq!(started[0].1, 1, "a one-away quest must lead: {started:?}");
        // Among the one-away quests, the further-along one leads.
        assert_eq!(started[0].0, "Bard Test of Harmony");
    }

    #[test]
    fn multi_item_quests_report_what_is_still_needed() {
        let mut t = SkyTracker::new();
        t.on_loot("Wind Rune Jaka", 1);
        t.on_loot("Djinni War Blade", 1);
        let r = t.report(&[]);
        let smash = r
            .quests
            .iter()
            .find(|q| q.name == "Warrior Test of Smash")
            .unwrap();
        assert_eq!(smash.have_count, 2);
        assert_eq!(smash.need_count, 1);
        assert!(!smash.complete);
        let missing: Vec<&str> = smash
            .items
            .iter()
            .filter(|i| !i.have)
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(missing, vec!["Gem of Invigoration"]);
    }

    /// The phrases are bare words, so a substring match would fire constantly.
    #[test]
    fn only_the_exact_phrase_marks_a_quest_started() {
        let mut t = SkyTracker::new();
        t.on_say(500, "I have no skill at this");
        assert!(t
            .report(&[])
            .quests
            .iter()
            .all(|q| q.last_started.is_none()));
        t.on_say(900, "Skill");
        let r = t.report(&[]);
        let skill = r
            .quests
            .iter()
            .find(|q| q.name == "Warrior Test of Skill")
            .unwrap();
        assert_eq!(skill.last_started, Some(900));
    }

    /// Drops come graded, and the grade does not change what the quest wants.
    #[test]
    fn a_graded_drop_counts_toward_the_quest_that_wants_it() {
        let mut t = SkyTracker::new();
        let me = ["Wizard".to_string()];
        // Both exactly as the log writes them.
        t.on_loot("Woven Skull Cap +1", 1);
        t.on_loot("Wind Rune Fana", 1);

        let r = t.report(&me);
        let focus = r
            .quests
            .iter()
            .find(|q| q.name == "Wizard Test of Focus")
            .unwrap();
        assert!(focus.complete, "the +1 cap is the cap");
        let cap = focus
            .items
            .iter()
            .find(|i| i.name == "Woven Skull Cap")
            .unwrap();
        assert_eq!(cap.held, 1);

        // Grades of the same item stack rather than splitting the count.
        t.on_loot("Woven Skull Cap +2", 1);
        t.on_loot("woven skull cap", 1);
        let r = t.report(&me);
        let cap = r
            .quests
            .iter()
            .find(|q| q.name == "Wizard Test of Focus")
            .unwrap()
            .items
            .iter()
            .find(|i| i.name == "Woven Skull Cap")
            .unwrap()
            .clone();
        assert_eq!(cap.looted, 3);
        assert_eq!(cap.held, 3);
    }

    /// Graded items are what actually gets handed over, so the turn-in has to
    /// recognise them or the completion is never recorded.
    #[test]
    fn a_trade_of_graded_items_completes_the_quest() {
        let mut t = SkyTracker::new();
        for i in ["Wind Rune Izah", "Storm Sky Opal +1", "Efreeti Scimitar +2"] {
            t.on_loot(i, 1);
            t.on_offer("Strandar Pinemist", i, 1);
        }
        t.on_trade_complete(5000, "Strandar Pinemist");

        let r = t.report(&["Druid".to_string()]);
        let nature = r
            .quests
            .iter()
            .find(|q| q.name == "Druid Test of Nature")
            .unwrap();
        assert_eq!(nature.completed, 1);
        assert!(
            nature.items.iter().all(|i| i.turned_in == 1 && i.held == 0),
            "graded items left the bags: {:?}",
            nature.items
        );
    }

    /// Only a trailing grade is stripped; a `+` elsewhere is part of the name.
    #[test]
    fn only_a_trailing_grade_is_stripped_from_an_item_name() {
        assert_eq!(item_key("Woven Skull Cap +1"), "woven skull cap");
        assert_eq!(item_key("Woven Skull Cap+1"), "woven skull cap");
        assert_eq!(item_key("Woven Skull Cap +12"), "woven skull cap");
        assert_eq!(item_key("Spiritualist`s Ring"), "spiritualist`s ring");
        assert_eq!(item_key("Wand of +Swords"), "wand of +swords");
        assert_eq!(item_key("Staff +Air"), "staff +air");
        assert_eq!(item_key("+1"), "+1");
    }

    #[test]
    fn an_unrecognised_rune_is_surfaced_rather_than_dropped() {
        let mut t = SkyTracker::new();
        t.on_loot("Wind Rune Xyzzy", 1);
        assert_eq!(t.report(&[]).unmatched_runes, vec!["wind rune xyzzy"]);
    }

    /// Defining by name both adds new quests and corrects transcribed ones.
    #[test]
    fn definitions_can_be_added_or_corrected() {
        let mut t = SkyTracker::new();
        let before = t.definitions().len();

        // A name already in the table replaces that entry rather than
        // duplicating it — this is how a transcription error gets fixed.
        t.define(SkyQuestDef {
            name: "Druid Test of Nature".into(),
            class: "Druid".into(),
            giver: "Strandar Pinemist".into(),
            phrase: "nature".into(),
            rune: "Wind Rune Izah".into(),
            items: vec![],
            reward: "Espri".into(),
        });
        assert_eq!(t.definitions().len(), before, "corrected, not duplicated");

        // A new name is appended.
        t.define(SkyQuestDef {
            name: "Druid Test of Something New".into(),
            class: "Druid".into(),
            giver: "Strandar Pinemist".into(),
            phrase: "something".into(),
            rune: "Wind Rune Neza".into(),
            items: vec![],
            reward: "Something Green".into(),
        });
        assert_eq!(t.definitions().len(), before + 1);

        // The rune alone is enough when a quest lists no drops.
        t.on_loot("Wind Rune Neza", 1);
        let r = t.report(&[]);
        let d = r
            .quests
            .iter()
            .find(|q| q.name == "Druid Test of Something New")
            .unwrap();
        assert!(d.complete);
    }
}
