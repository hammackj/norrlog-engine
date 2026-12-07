//! Quest lines: a long quest written down as a tree, and ticked off from the
//! log.
//!
//! # Why a tree
//!
//! The Artisan's Prize is months of work: every tradeskill to 300, a trophy
//! per skill, three earlier quests whose rewards are combined at the end, and
//! nine supply tasks of five combines each. The Earring of the Solstice alone
//! is nine items made from about a hundred parts, many of them made in turn.
//! Written down, that is a tree: a step, the items it needs, what each item is
//! made of. The definition is hand-written from the guides (see the `source`
//! of each quest line) and shipped in `assets/questlines`.
//!
//! # What ticks a line
//!
//! Nothing in the log says "step 3 done". What it does say:
//!
//! - an item entered your bags: looted, foraged, bought, or made;
//! - an item went into a combine, or to an NPC in a trade;
//! - a skill went up, and to what;
//! - an achievement was completed, which for the tradeskills names the level
//!   ("Baking (250)");
//! - a task was assigned or updated.
//!
//! An inventory dump (`/outputfile inventory`) adds what you are holding now.
//! What none of those can show, the player ticks by hand.
//!
//! # Counting the same item twice
//!
//! Celestial Essence appears fifteen times in the Solstice tree. Three in
//! the bags should tick three of them, not all fifteen, so the items you have
//! are a pool handed out in the tree's order. An item that has been made, or
//! is held, also stands for everything it was made from: a Blessed Sickle
//! Blade in the bags means its Sheet Metal, gem, mold and the rest are done
//! without spending any of the pool on them. A tool comes back from the
//! combine, so one Smithy Hammer ticks every line that names one.
//!
//! # Choosing between alternatives
//!
//! A line of alternatives (`any`) is done when one of them is, and only
//! the one taken uses up what it is made of. When more than one is done,
//! the one taken is the one leaving the shortest shopping list for the
//! whole quest line: the fewest items still to get. On a tie, the first
//! written, at the first point where two ways of choosing differ.
//!
//! A choice at one point can change which alternatives are done at a later
//! one, so the shortest list is found by going through the quest line once
//! per way of choosing. That is exponential in the points with a choice to
//! make, so it is done only when there are at most sixteen ways. Past that,
//! each point is chosen on its own by an estimate: the alternative whose
//! items the rest of the quest line asks for least, counting every line as
//! written. The estimate cannot see that a later line of alternatives is
//! satisfied another way, so it can leave a longer list where alternatives
//! share items with later lines.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::event::LootDisposition;
use serde::{Deserialize, Serialize};

fn one() -> u32 {
    1
}

/// How an item is made.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Make {
    /// The tradeskill, as the guide names it ("Brewing", "Smithing"). Empty
    /// when the guide does not say.
    #[serde(default)]
    pub skill: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trivial: Option<u32>,
    /// The container, when it matters ("Mixing Bowl", "Glaze Mortar").
    #[serde(default, rename = "in", skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    /// How many one combine makes.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub makes: u32,
}

fn is_one(n: &u32) -> bool {
    *n == 1
}

/// One line of a quest line. Which fields are set says what it is: a heading
/// with parts, an item, a skill level, an achievement, or a quest line
/// included whole.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Node {
    /// A heading: a step, or a group of items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// An item to have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    #[serde(default = "one")]
    pub count: u32,
    /// A skill to reach: `skill` at `level`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u32>,
    /// Done when this achievement is completed. On a heading, it finishes
    /// the whole heading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub achievement: Option<String>,
    /// A heading finished when this item has been had or made: a supply
    /// task by its seal, a combine by what it makes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reward: Option<String>,
    /// Items that exist only once this is done, any of which finishes it
    /// too: an item that becomes the next one, such as a cloak replaced by
    /// its next tier, is gone from the bags once the quest has moved on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub later: Vec<String>,
    /// The task window's name for it, shown as taken or not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// A creature to kill: done when the log shows it die in your fight,
    /// `count` times.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kill: Option<String>,
    /// A line the game writes only once this is done, such as the Seer's
    /// "Your soul has formed a bond with the Plane of Time." Matched as a
    /// piece of any line, case and all. On a heading it finishes the
    /// heading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heard: Option<String>,
    /// Another quest line, by id, in place of this node's parts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub make: Option<Make>,
    /// Where it comes from when not made: buy, forage, drop, ground, cast,
    /// quest, player.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub get: Option<String>,
    #[serde(default, rename = "where", skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    /// Who drops, sells or casts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Handed back by the combine.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tool: bool,
    /// Any one of the parts will do.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub any: bool,
    /// This many of the parts will do: "three of the six achievements".
    #[serde(default, skip_serializing_if = "is_zero")]
    pub need: u32,
    /// The title of an earlier heading beside this one whose being done
    /// finishes this one too: what a supply task's turn-ins are made from
    /// stops being asked for once they are made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serves: Option<String>,
    /// Not needed for the quest: shown, never counted against it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Node>,
}

impl Node {
    fn label(&self) -> String {
        if let Some(t) = &self.title {
            return t.clone();
        }
        if let Some(i) = &self.item {
            return i.clone();
        }
        if let (Some(s), Some(l)) = (&self.skill, self.level) {
            return format!("{s} {l}");
        }
        if let Some(a) = &self.achievement {
            return a.clone();
        }
        if let Some(k) = &self.kill {
            return format!("Kill {k}");
        }
        if let Some(h) = &self.heard {
            return h.clone();
        }
        self.include.clone().unwrap_or_default()
    }
}

/// A quest line as shipped.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Questline {
    pub id: String,
    pub name: String,
    pub about: String,
    /// The guide it was written from.
    pub source: String,
    /// The games it exists in; empty for every game. The Artisan's Prize
    /// and the Planes of Power are live EverQuest's: Legends has neither.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub games: Vec<crate::game::Game>,
    pub parts: Vec<Node>,
}

impl Questline {
    pub fn for_game(&self, game: crate::game::Game) -> bool {
        self.games.is_empty() || self.games.contains(&game)
    }
}

/// The shipped quest lines a game has.
pub fn shipped_for(game: crate::game::Game) -> Vec<&'static Questline> {
    shipped().iter().filter(|q| q.for_game(game)).collect()
}

const SHIPPED: &[&str] = &[
    include_str!("../assets/questlines/artisans-prize.json"),
    include_str!("../assets/questlines/earring-of-the-solstice.json"),
    include_str!("../assets/questlines/planar-progression.json"),
    include_str!("../assets/questlines/aid-grimel.json"),
    include_str!("../assets/questlines/erons-jewelry.json"),
    include_str!("../assets/questlines/fishermans-companion.json"),
    include_str!("../assets/questlines/hargar-fishing-pail.json"),
    include_str!("../assets/questlines/adventurers-stone.json"),
    include_str!("../assets/questlines/cloak-of-fortune.json"),
    include_str!("../assets/questlines/mask-of-the-vortex.json"),
    include_str!("../assets/questlines/rallos-zek-earring.json"),
];

/// The quest lines that come with the app.
pub fn shipped() -> &'static [Questline] {
    static ALL: std::sync::OnceLock<Vec<Questline>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        SHIPPED
            .iter()
            .map(|j| serde_json::from_str(j).expect("a shipped quest line parses"))
            .collect()
    })
}

/// What the log has said that a quest line can use. One character's: the
/// daemon follows one log.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Evidence {
    /// Best value seen, by [`skill_key`].
    pub skills: HashMap<String, u32>,
    /// Lowercased.
    pub achievements: HashSet<String>,
    /// Items into the bags (looted, foraged, bought, made, caught), by
    /// [`item_key`]. Like everything item-shaped here, only items a quest
    /// line names are kept.
    pub got: HashMap<String, u64>,
    pub made: HashMap<String, u64>,
    /// Used up in combines.
    pub used: HashMap<String, u64>,
    /// Handed to an NPC in a completed trade.
    pub gave: HashMap<String, u64>,
    /// Every move in and out of the bags, with its time: what an inventory
    /// dump is brought up to date with.
    pub moves: HashMap<String, Vec<(i64, i64)>>,
    /// Keep every item, not only those the shipped lines name: for a quest
    /// line written on the spot, as the tests do.
    #[serde(skip)]
    pub keep_all: bool,
    /// Task name, lowercased, to updates seen since it was assigned.
    pub tasks: HashMap<String, u32>,
    /// Kills of the creatures a quest line names, by [`kill_key`].
    pub kills: HashMap<String, u32>,
    /// The confirmation lines a quest line names that have been seen,
    /// lowercased.
    pub heard: HashSet<String>,
    /// Offered and not yet traded.
    #[serde(skip)]
    offered: Vec<(String, u64)>,
    /// Who [`Self::offered`] went to, lowercased: one trade window at a time.
    #[serde(skip)]
    offered_to: Option<String>,
}

/// What the shipped quest lines listen for: kills and confirmation lines.
/// Only these are kept, so a long log does not fill the evidence with every
/// creature ever killed.
struct Watched {
    /// Item keys.
    items: HashSet<String>,
    /// Items a quest line marks as a tool, by item key.
    tools: HashSet<String>,
    kills: HashSet<String>,
    /// As the guides write them, with backticks as apostrophes. Matched
    /// with case: lowercasing every unparsed line of a gigabyte log costs
    /// more than the lines are worth.
    heard: Vec<String>,
}

fn watched() -> &'static Watched {
    static W: std::sync::OnceLock<Watched> = std::sync::OnceLock::new();
    W.get_or_init(|| {
        fn walk(n: &Node, w: &mut Watched) {
            if let Some(k) = &n.kill {
                w.kills.insert(kill_key(k));
            }
            for i in [&n.item, &n.reward].into_iter().flatten().chain(&n.later) {
                w.items.insert(item_key(i));
            }
            if let (true, Some(i)) = (n.tool, &n.item) {
                w.tools.insert(item_key(i));
            }
            if let Some(h) = &n.heard {
                let h = h.trim().replace('`', "'");
                if !w.heard.contains(&h) {
                    w.heard.push(h);
                }
            }
            for p in &n.parts {
                walk(p, w);
            }
        }
        let mut w = Watched {
            items: HashSet::new(),
            tools: HashSet::new(),
            kills: HashSet::new(),
            heard: Vec::new(),
        };
        for q in shipped() {
            for p in &q.parts {
                walk(p, &mut w);
            }
        }
        w
    })
}

/// A creature's name as matched: lowercased, without an article, and with
/// the client's backtick read as an apostrophe ("Aerin`Dar").
pub fn kill_key(name: &str) -> String {
    let n = name.trim().to_lowercase().replace('`', "'");
    for a in ["a ", "an ", "the "] {
        if let Some(rest) = n.strip_prefix(a) {
            return rest.trim_start().to_string();
        }
    }
    n
}

/// What advanced loot hands you when someone else shares it out: "3
/// Fossilized Kismet Imbued Silk were given to you." or "A Fallen Vah Shir
/// Skull was given to you."
fn given_to_you(msg: &str) -> Option<(&str, u64)> {
    if let Some(rest) = msg.strip_suffix(" were given to you.") {
        let (n, item) = rest.split_once(' ')?;
        return Some((item, n.parse().ok()?));
    }
    let rest = msg.strip_suffix(" was given to you.")?;
    let item = rest
        .strip_prefix("A ")
        .or_else(|| rest.strip_prefix("An "))
        .unwrap_or(rest);
    Some((item, 1))
}

/// An item's name as counted: lowercased, without a `+N` grade.
/// Add a quantity to a count, saturating rather than wrapping.
fn add(count: &mut u64, n: u64) {
    *count = count.saturating_add(n);
}

/// A quantity as a move in or out of the bags, held at `i64::MAX` rather
/// than wrapping negative.
fn signed(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

pub fn item_key(name: &str) -> String {
    crate::drops::split_grade(name).0.trim().to_lowercase()
}

/// The guides, the skill-up lines and the achievements each name the
/// tradeskills their own way.
pub fn skill_key(name: &str) -> String {
    let n = name.trim().to_lowercase();
    match n.as_str() {
        "smithing" | "blacksmithing" => "blacksmithing".into(),
        "jewelry" | "jewelry making" | "jewelcrafting" | "jewelcraft" => "jewelry making".into(),
        "poison" | "poisonmaking" | "poison making" | "poisoncrafting" | "make poison" => {
            "make poison".into()
        }
        "tinker" | "tinkering" => "tinkering".into(),
        _ => n,
    }
}

/// The achievements and objectives an `/outputfile achievements` dump marks
/// complete. A line is `C` or `I`, a tab, and the name; an objective has a
/// second tab, and some a leading "....". Section headings have neither.
pub fn completed_in_dump(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|l| l.trim_end_matches('\r').strip_prefix("C\t"))
        .map(|n| {
            n.trim_start_matches('\t')
                .trim_start_matches(".... ")
                .trim()
        })
        .filter(|n| !n.is_empty())
        .collect()
}

impl Evidence {
    /// Count a move of an item a quest line names; anything else is dropped.
    fn moved(&mut self, at: i64, item: &str, n: i64) -> Option<String> {
        let k = item_key(item);
        if !self.keep_all && !watched().items.contains(&k) {
            return None;
        }
        self.moves.entry(k.clone()).or_default().push((at, n));
        Some(k)
    }

    pub fn on_skill(&mut self, skill: &str, value: u32) {
        let v = self.skills.entry(skill_key(skill)).or_default();
        *v = (*v).max(value);
    }

    /// "Baking (250)" is the level as well as the achievement.
    pub fn on_achievement(&mut self, name: &str) {
        self.achievements.insert(name.trim().to_lowercase());
        let Some((skill, rest)) = name.trim().rsplit_once(" (") else {
            return;
        };
        let level = rest.strip_suffix(')').and_then(|l| l.parse::<u32>().ok());
        if let Some(level) = level {
            if crate::tradeskill::is_tradeskill(&canonical_skill(skill)) {
                self.on_skill(skill, level);
            }
        }
    }

    pub fn on_got(&mut self, at: i64, item: &str, n: u64) {
        if let Some(k) = self.moved(at, item, signed(n)) {
            add(self.got.entry(k).or_default(), n);
        }
    }

    /// An item looted, and what became of it on pickup.
    ///
    /// Every disposition counts in [`Self::got`]: the item was yours, which
    /// is what a reward step asks. Only what is still yours counts in
    /// [`Self::moves`]: kept and stored items (a depot or hoard can be
    /// emptied again), not sold ones. A transmuted item is replaced by one
    /// of what it became, the client not saying how many; when the two share
    /// a name it is one item got.
    pub fn on_looted(&mut self, at: i64, item: &str, n: u64, disposition: &LootDisposition) {
        let n = n.max(1);
        match disposition {
            LootDisposition::Kept | LootDisposition::Stored { .. } => self.on_got(at, item, n),
            LootDisposition::Sold(_) => self.on_got_gone(at, item, n),
            LootDisposition::Transmuted { into } if item_key(into) == item_key(item) => {
                self.on_got(at, item, 1)
            }
            LootDisposition::Transmuted { into } => {
                self.on_got_gone(at, item, n);
                self.on_got(at, into, 1);
            }
        }
    }

    /// Got, and out of the bags again at once.
    fn on_got_gone(&mut self, at: i64, item: &str, n: u64) {
        self.on_got(at, item, n);
        self.moved(at, item, -signed(n));
    }

    /// A combine made it. A combine also hands back its tools with the same
    /// line, so a tool already had is not made again: one character's log
    /// "made" sixteen Smithy Hammers that way.
    pub fn on_made(&mut self, at: i64, item: &str) {
        let k = item_key(item);
        let had = self.got.get(&k).copied().unwrap_or(0) > 0;
        let tool =
            watched().tools.contains(&k) || crate::recipe::RecipeBook::embedded().is_tool(item);
        if had && tool {
            return;
        }
        if let Some(k) = self.moved(at, item, 1) {
            *self.made.entry(k.clone()).or_default() += 1;
            *self.got.entry(k).or_default() += 1;
        }
    }

    pub fn on_used(&mut self, at: i64, item: &str, n: u64) {
        if let Some(k) = self.moved(at, item, -signed(n)) {
            add(self.used.entry(k).or_default(), n);
        }
    }

    /// Sold to a merchant: one, as the client writes a sale.
    pub fn on_sold(&mut self, at: i64, item: &str) {
        self.moved(at, item, -1);
    }

    /// An item offered to `npc`. Offers still pending to somebody else were
    /// a trade backed out of, and are dropped.
    pub fn on_offer(&mut self, npc: &str, item: &str, n: u64) {
        let to = npc.to_lowercase();
        if self.offered_to.as_deref() != Some(to.as_str()) {
            self.offered.clear();
            self.offered_to = Some(to);
        }
        self.offered.push((item.to_string(), n));
    }

    /// Drop any offers still pending: a zone change or a new login ends the
    /// trade window.
    pub fn clear_offers(&mut self) {
        self.offered.clear();
        self.offered_to = None;
    }

    /// The trade with `npc` closed: what was offered to them left the bags.
    pub fn on_trade_complete(&mut self, at: i64, npc: &str) {
        let mut offered = std::mem::take(&mut self.offered);
        if self.offered_to.take().as_deref() != Some(npc.to_lowercase().as_str()) {
            offered.clear();
        }
        for (item, n) in offered {
            if let Some(k) = self.moved(at, &item, -signed(n)) {
                add(self.gave.entry(k).or_default(), n);
            }
        }
    }

    /// Something died in your fight.
    pub fn on_kill(&mut self, victim: &str) {
        let k = kill_key(victim);
        if watched().kills.contains(&k) {
            *self.kills.entry(k).or_default() += 1;
        }
    }

    /// A line no rule turned into anything more specific, or chat: the
    /// confirmation lines are matched here, and a fish caught is an item in
    /// the bags.
    pub fn on_line(&mut self, at: i64, raw: &str) {
        let msg = raw.split_once("] ").map_or(raw, |(_, m)| m).trim();
        if let Some(fish) = msg
            .strip_prefix("You caught ")
            .and_then(|f| f.strip_suffix('!'))
        {
            let fish = fish
                .strip_prefix("a ")
                .or_else(|| fish.strip_prefix("an "))
                .unwrap_or(fish);
            self.on_got(at, fish, 1);
            return;
        }
        if let Some((item, n)) = given_to_you(msg) {
            self.on_got(at, item, n);
            return;
        }
        let w = watched();
        if w.heard.is_empty() {
            return;
        }
        let msg: std::borrow::Cow<str> = if msg.contains('`') {
            msg.replace('`', "'").into()
        } else {
            msg.into()
        };
        for h in &w.heard {
            if msg.contains(h.as_str()) {
                self.heard.insert(h.to_lowercase());
            }
        }
    }

    pub fn on_task_assigned(&mut self, task: &str) {
        self.tasks.insert(task.trim().to_lowercase(), 0);
    }

    pub fn on_task_updated(&mut self, task: &str) {
        *self.tasks.entry(task.trim().to_lowercase()).or_default() += 1;
    }
}

/// The skill-up line's own name for a tradeskill, for
/// [`crate::tradeskill::is_tradeskill`].
fn canonical_skill(name: &str) -> String {
    match skill_key(name).as_str() {
        "blacksmithing" => "Blacksmithing".into(),
        "jewelry making" => "Jewelry Making".into(),
        "make poison" => "Make Poison".into(),
        "tinkering" => "Tinkering".into(),
        other => {
            let mut c = other.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        }
    }
}

/// One line of the evaluated tree.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LineState {
    /// Stable across runs while the names above it stay: what a hand tick
    /// is kept under.
    pub id: String,
    /// "step", "item", "skill", "achievement".
    pub kind: String,
    pub label: String,
    pub count: u32,
    /// Of `count`, how many are accounted for.
    pub have: u32,
    pub done: bool,
    /// Why it is done, or how far it is: "made 2", "in your bags",
    /// "ticked", "Baking 212 of 250".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// Ticked by hand.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ticked: bool,
    /// Every part is done and this is not: it can be combined now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub make: Option<Make>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub get: Option<String>,
    #[serde(default, rename = "where", skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tool: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub any: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// A task window entry's state: "not taken", "taken", "3 updates".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// Lines below, done and total, counting only items, skills and
    /// achievements.
    pub leaves_done: u32,
    pub leaves: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<LineState>,
}

/// Something still to get, summed across the tree.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Need {
    pub item: String,
    /// Still to get. `u32::MAX` when the lines summed into this row ask for
    /// more than that.
    pub count: u32,
    /// Already got toward it, so a row can read "3 / 14". Held at
    /// `u32::MAX` like `count`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub have: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub get: Option<String>,
    #[serde(default, rename = "where", skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Handed back by each combine, so one does for every line.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tool: bool,
}

/// A combine whose parts are all in hand.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ready {
    pub id: String,
    pub item: String,
    /// A combine, or else a hand-in to `from`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub make: Option<Make>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, rename = "where", skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    /// Your skill in it, when a skill-up has said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_now: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QuestlineReport {
    pub id: String,
    pub name: String,
    pub about: String,
    pub source: String,
    pub parts: Vec<LineState>,
    pub leaves_done: u32,
    pub leaves: u32,
    /// Leaves not yet in hand, raw materials first: what to go and get.
    pub needs: Vec<Need>,
    pub ready: Vec<Ready>,
    /// Your tradeskills as the log has them, by the skill-up line's name.
    pub skills: BTreeMap<String, u32>,
    /// Whether an inventory dump was read, and how old the newest is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bags_age_seconds: Option<u64>,
    pub bags_read: bool,
    /// Recipes known, by tradeskill, from the recipe dumps: past 300 a skill
    /// rises with how many recipes you know, not with trivials.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub recipes: BTreeMap<String, u32>,
    /// Whether an `/outputfile achievements` dump was read: the Planes of
    /// Power flags and every tradeskill level are in it.
    #[serde(default)]
    pub achievements_read: bool,
}

/// What evaluation needs besides the log.
#[derive(Debug, Clone, Default)]
pub struct Extra {
    /// Item key to count held, from inventory dumps.
    pub held: Option<HashMap<String, u64>>,
    /// When the newest dump was written, as a log timestamp: moves after it
    /// are added to what it says.
    pub held_at: Option<i64>,
    pub bags_age_seconds: Option<u64>,
    /// Line ids ticked by hand.
    pub ticked: BTreeSet<String>,
    /// Recipes known, by tradeskill, from `/outputfile recipes` dumps.
    pub recipes: BTreeMap<String, u32>,
    /// Whether an achievements dump was read into the evidence.
    pub achievements_read: bool,
}

struct Eval<'a> {
    ev: &'a Evidence,
    extra: &'a Extra,
    /// The quest line being evaluated, for what it asks for in all.
    root: &'a [Node],
    /// Items left to hand out, by key.
    pool: HashMap<String, u64>,
    /// While an alternative is gone through, what it took from
    /// [`Self::pool`]: each key and what it held before, to put back.
    journal: Vec<(String, Option<u64>)>,
    /// Alternatives open, one inside another.
    branching: usize,
    /// How many of each item the whole quest line asks for, worked out the
    /// first time alternatives have to be chosen between.
    wanted: Option<HashMap<String, u64>>,
    needs: Vec<Need>,
    ready: Vec<Ready>,
    /// The quest lines being expanded, outermost first: one that includes
    /// itself, directly or not, stops here instead of recursing forever.
    active: Vec<String>,
    /// Across several quest lines at once ([`needs_in`]): each quest line
    /// included, by id, and the top one it was first gone through under.
    /// Another top one including it again does not ask for it again.
    once: Option<HashMap<String, String>>,
    limits: Limits,
    /// Choices forced on alternatives, in the order the points with two or
    /// more done are met: at the n-th such point, the `plan[n]`-th of the
    /// ones done is taken. Past its end the estimate in
    /// [`Self::alternatives`] chooses. Set by [`walk`]'s search.
    plan: Vec<usize>,
    /// At each point with two or more alternatives done, in the order met:
    /// which of the ones done was taken, and how many there were.
    choices: Vec<(usize, usize)>,
    /// Lines open on the way down from the top, and lines made so far.
    depth: usize,
    lines: usize,
    /// The first limit reached, if one was.
    over: Option<QuestlineError>,
}

impl Eval<'_> {
    fn of(map: &HashMap<String, u64>, k: &str) -> u64 {
        map.get(k).copied().unwrap_or(0)
    }

    /// What there is of an item to hand out. With an inventory dump, what
    /// it held, brought up to date by the moves the log shows since it was
    /// written. Without one, what the log shows coming in less what it shows
    /// going out (into combines, to merchants, to NPCs) -- which overcounts
    /// what was destroyed, banked on another character or traded away, and
    /// is why a dump is asked for.
    ///
    /// The moves are applied in the order the log shows them, and the
    /// balance never drops below zero on the way: a removal of more than
    /// is known to be held took something from before the log (or the
    /// dump), and must not cancel what comes in afterwards. Netting every
    /// move first and flooring only the total made a log that starts with
    /// a hand-in read a later drop as not held.
    fn available(&mut self, k: &str) -> u64 {
        if let Some(n) = self.pool.get(k) {
            return *n;
        }
        let moves = self.ev.moves.get(k).map(Vec::as_slice).unwrap_or(&[]);
        let run = |start: i64, moves: &mut dyn Iterator<Item = &(i64, i64)>| {
            moves.fold(start, |a, (_, d)| a.saturating_add(*d).max(0)) as u64
        };
        let n = match &self.extra.held {
            Some(h) => {
                let since = self.extra.held_at.unwrap_or(i64::MAX);
                run(
                    signed(h.get(k).copied().unwrap_or(0)),
                    &mut moves.iter().filter(|(t, _)| *t > since),
                )
            }
            None => run(0, &mut moves.iter()),
        };
        self.pool.insert(k.to_string(), n);
        n
    }

    /// Set what is left of an item, noting what it was while an
    /// alternative is being tried so it can be put back.
    fn set_pool(&mut self, k: String, n: u64) {
        let was = self.pool.insert(k.clone(), n);
        if self.branching > 0 {
            self.journal.push((k, was));
        }
    }

    /// Put [`Self::pool`] back as it was when the journal was `mark` long.
    fn roll_back(&mut self, mark: usize) {
        for (k, was) in self.journal.drain(mark..).rev() {
            match was {
                Some(n) => self.pool.insert(k, n),
                None => self.pool.remove(&k),
            };
        }
    }

    /// How many of each item the lines in `parts` ask for, included quest
    /// lines and all: tools and optional lines aside, every line counted as
    /// written. Within [`Self::limits`]' depth, and each included quest
    /// line worked out once.
    fn asked(
        &self,
        parts: &[Node],
        quests: &[Questline],
        depth: usize,
        seen: &mut HashMap<String, HashMap<String, u64>>,
        out: &mut HashMap<String, u64>,
    ) {
        if depth >= self.limits.depth {
            return;
        }
        for p in parts {
            if let (Some(i), false, false) = (&p.item, p.tool, p.optional) {
                let n = out.entry(item_key(i)).or_default();
                *n = n.saturating_add(u64::from(p.count));
            }
            if let Some(q) = p
                .include
                .as_ref()
                .and_then(|inc| quests.iter().find(|q| &q.id == inc))
            {
                // Marked before it is gone through, so a ring ends here.
                if !seen.contains_key(&q.id) {
                    seen.insert(q.id.clone(), HashMap::new());
                    let mut inner = HashMap::new();
                    self.asked(&q.parts, quests, depth + 1, seen, &mut inner);
                    seen.insert(q.id.clone(), inner);
                }
                for (k, n) in &seen[&q.id] {
                    let m = out.entry(k.clone()).or_default();
                    *m = m.saturating_add(*n);
                }
            }
            self.asked(&p.parts, quests, depth + 1, seen, out);
        }
    }

    /// Alternatives, `parts` of a node with `any`: each is gone through
    /// against what there is before any of them, and only the one taken
    /// keeps what it used and what it adds to the shopping list. With none
    /// done, each stays listed and what any of them counted toward itself
    /// stays set aside; with one done, it is taken.
    ///
    /// With more than one done, [`Self::plan`] says which when it reaches
    /// this far, and otherwise an estimate does: the one whose items the
    /// rest of the quest line wants least, every line of it counted as
    /// written, the first on a tie. The estimate looks no further than
    /// this point, so it can be wrong where alternatives share items with
    /// later lines; [`walk`] tries every choice when there are few.
    fn alternatives(
        &mut self,
        parts: &[Node],
        id: &str,
        covered: bool,
        quests: &[Questline],
        s: &mut LineState,
    ) {
        struct Tried {
            done: bool,
            pool: Vec<(String, u64)>,
            needs: Vec<Need>,
            ready: Vec<Ready>,
        }
        let (needs_at, ready_at) = (self.needs.len(), self.ready.len());
        let mut tried: Vec<Tried> = Vec::new();
        let mut seen: HashMap<String, u32> = HashMap::new();
        self.branching += 1;
        for p in parts {
            let mark = self.journal.len();
            let line = self.part(p, id, covered, quests, &mut seen);
            let mut pool: Vec<(String, u64)> = Vec::new();
            for (k, _) in &self.journal[mark..] {
                if !pool.iter().any(|(x, _)| x == k) {
                    pool.push((k.clone(), self.pool[k]));
                }
            }
            self.roll_back(mark);
            tried.push(Tried {
                done: line.done,
                pool,
                needs: self.needs.split_off(needs_at),
                ready: self.ready.split_off(ready_at),
            });
            s.parts.push(line);
            if self.spent() {
                break;
            }
        }
        self.branching -= 1;

        let done: Vec<usize> = (0..tried.len()).filter(|i| tried[*i].done).collect();
        let take = match done.as_slice() {
            [] => None,
            [one] => Some(*one),
            _ => {
                let at = match self.plan.get(self.choices.len()) {
                    Some(forced) => (*forced).min(done.len() - 1),
                    None if done.iter().all(|i| tried[*i].pool.is_empty()) => 0,
                    None => {
                        // What the rest of the quest line asks for, and what
                        // would be short of it after each choice.
                        if self.wanted.is_none() {
                            let mut all = HashMap::new();
                            self.asked(self.root, quests, 0, &mut HashMap::new(), &mut all);
                            self.wanted = Some(all);
                        }
                        let mut here = HashMap::new();
                        self.asked(parts, quests, 0, &mut HashMap::new(), &mut here);
                        let wanted = self.wanted.as_ref().unwrap();
                        let rest = |k: &str| Self::of(wanted, k).saturating_sub(Self::of(&here, k));
                        let mut keys: Vec<&String> = done
                            .iter()
                            .flat_map(|i| tried[*i].pool.iter().map(|(k, _)| k))
                            .collect();
                        keys.sort();
                        keys.dedup();
                        let short = |t: &Tried| -> u64 {
                            keys.iter()
                                .map(|k| {
                                    let left = t
                                        .pool
                                        .iter()
                                        .find(|(x, _)| x == *k)
                                        .map(|(_, n)| *n)
                                        // Put back as it was, and as every
                                        // alternative found it.
                                        .unwrap_or_else(|| Self::of(&self.pool, k));
                                    rest(k).saturating_sub(left)
                                })
                                .fold(0u64, u64::saturating_add)
                        };
                        (0..done.len())
                            .min_by_key(|j| short(&tried[done[*j]]))
                            .unwrap_or(0)
                    }
                };
                self.choices.push((at, done.len()));
                Some(done[at])
            }
        };
        match take {
            Some(i) => {
                let t = tried.swap_remove(i);
                for (k, n) in t.pool {
                    self.set_pool(k, n);
                }
                self.needs.extend(t.needs);
                self.ready.extend(t.ready);
            }
            None => {
                for t in tried {
                    for (k, n) in t.pool {
                        let n = self.pool.get(&k).map_or(n, |m| n.min(*m));
                        self.set_pool(k, n);
                    }
                    self.needs.extend(t.needs);
                    self.ready.extend(t.ready);
                }
            }
        }
    }

    /// One line of a list of parts, its id made unique among `seen`.
    fn part(
        &mut self,
        p: &Node,
        id: &str,
        covered: bool,
        quests: &[Questline],
        seen: &mut HashMap<String, u32>,
    ) -> LineState {
        let slug = slug(&p.label());
        let k = seen.entry(slug.clone()).or_default();
        *k += 1;
        let pid = if *k == 1 {
            format!("{id}/{slug}")
        } else {
            format!("{id}/{slug}~{k}")
        };
        self.line(p, pid, covered, quests)
    }

    /// Whether quest line `id`, included here, is to be gone through: always,
    /// unless [`Self::once`] has it from under another top quest line.
    fn first_under_top(&mut self, id: &str) -> bool {
        let top = self.active.get(1).cloned().unwrap_or_default();
        match &mut self.once {
            None => true,
            Some(seen) => seen.entry(id.to_string()).or_insert(top.clone()) == &top,
        }
    }

    /// Whether the line budget is used up: every list of parts still open
    /// stops, whatever limit [`Self::over`] names.
    fn spent(&self) -> bool {
        self.lines > self.limits.lines
    }

    fn skill(&self, name: &str) -> Option<u32> {
        self.ev.skills.get(&skill_key(name)).copied()
    }

    /// One line and everything under it, within [`Self::limits`]: a line
    /// past either is kept as a marker and not expanded, and the first
    /// limit reached is noted in [`Self::over`].
    fn line(&mut self, n: &Node, id: String, covered: bool, quests: &[Questline]) -> LineState {
        self.lines += 1;
        let over = if self.depth >= self.limits.depth {
            Some(QuestlineError::TooDeep {
                quest: self.active[0].clone(),
                limit: self.limits.depth,
            })
        } else if self.lines > self.limits.lines {
            Some(QuestlineError::TooLarge {
                quest: self.active[0].clone(),
                limit: self.limits.lines,
            })
        } else {
            None
        };
        if let Some(e) = over {
            let status = match &e {
                QuestlineError::TooDeep { .. } => "not shown: nested too deep",
                _ => "not shown: the quest line is too large",
            };
            self.over.get_or_insert(e);
            return LineState {
                id,
                label: n.label(),
                count: n.count,
                status: Some(status.into()),
                leaves: 1,
                ..Default::default()
            };
        }
        self.depth += 1;
        let s = self.expand(n, id, covered, quests);
        self.depth -= 1;
        s
    }

    fn expand(&mut self, n: &Node, id: String, covered: bool, quests: &[Questline]) -> LineState {
        let ticked = self.extra.ticked.contains(&id);
        let mut s = LineState {
            id: id.clone(),
            label: n.label(),
            count: n.count,
            ticked,
            make: n.make.clone(),
            get: n.get.clone(),
            zone: n.zone.clone(),
            from: n.from.clone(),
            note: n.note.clone(),
            tool: n.tool,
            any: n.any,
            optional: n.optional,
            link: n.link.clone(),
            ..Default::default()
        };
        if let Some(t) = &n.task {
            let k = t.to_lowercase();
            s.task = Some(match self.ev.tasks.get(&k) {
                None => format!("task {t}: not taken"),
                Some(0) => format!("task {t}: taken"),
                Some(u) => format!("task {t}: {u} update{}", if *u == 1 { "" } else { "s" }),
            });
        }

        // An item: in hand, made, turned in, or part of something that is.
        if let Some(item) = &n.item {
            s.kind = "item".into();
            let k = item_key(item);
            let need = n.count as u64;
            let heard = n.heard.as_ref().is_some_and(|h| {
                self.ev
                    .heard
                    .contains(&h.trim().replace('`', "'").to_lowercase())
            });
            let (have, why) = if covered {
                (need, Some("used in what it makes".to_string()))
            } else if ticked {
                (need, Some("ticked".to_string()))
            } else if heard {
                (need, Some("confirmed in the log".to_string()))
            } else if Self::of(&self.ev.gave, &k) >= need {
                (need, Some("turned in".to_string()))
            } else {
                let avail = self.available(&k);
                let take = avail.min(need);
                if !n.tool {
                    self.set_pool(k.clone(), avail - take);
                }
                let made = Self::of(&self.ev.made, &k);
                let why = (take > 0).then(|| {
                    if made > 0 {
                        format!("made {made}")
                    } else if self.extra.held.is_some() {
                        "in hand".to_string()
                    } else {
                        "got, by the log".to_string()
                    }
                });
                (take, why)
            };
            s.have = have as u32;
            s.done = have >= need;
            s.status = why;
            let child_covered = covered || s.done;
            self.parts(&n.parts, n.any, &id, child_covered, quests, &mut s);
            if !s.done && !n.parts.is_empty() {
                s.ready = all_done(n.any, &s.parts)
                    && (n.make.is_some() || n.get.as_deref() == Some("quest"));
                if s.ready {
                    self.ready.push(Ready {
                        id: id.clone(),
                        item: item.clone(),
                        make: n.make.clone(),
                        from: n.from.clone(),
                        zone: n.zone.clone(),
                        skill_now: n.make.as_ref().and_then(|m| self.skill(&m.skill)),
                    });
                }
            }
            if !s.done && n.parts.is_empty() && !n.optional {
                self.needs.push(Need {
                    item: item.clone(),
                    count: n.count - s.have,
                    have: s.have,
                    get: n.get.clone(),
                    zone: n.zone.clone(),
                    from: n.from.clone(),
                    note: n.note.clone(),
                    tool: n.tool,
                });
            }
            let (d, t) = leaves(n.any, &s.parts);
            s.leaves_done = d.saturating_add(s.done as u32);
            s.leaves = t.saturating_add(1);
            return s;
        }

        if let Some(k) = &n.kill {
            s.kind = "kill".into();
            let killed = self.ev.kills.get(&kill_key(k)).copied().unwrap_or(0);
            s.have = if covered || ticked {
                n.count
            } else {
                killed.min(n.count)
            };
            s.done = s.have >= n.count;
            s.status = if ticked {
                Some("ticked".into())
            } else if killed > 0 {
                Some(format!("killed {killed}×"))
            } else {
                None
            };
            s.leaves_done = s.done as u32;
            s.leaves = 1;
            return s;
        }

        if let (Some(skill), Some(level)) = (&n.skill, n.level) {
            s.kind = "skill".into();
            let now = self.skill(skill);
            s.done = covered || ticked || now.is_some_and(|v| v >= level);
            s.status = Some(match now {
                _ if ticked => "ticked".into(),
                Some(v) if v >= level => format!("at {v}"),
                Some(v) => format!("{v} of {level}"),
                None if covered => "done".into(),
                None => "no skill-up logged yet".into(),
            });
            s.have = s.done as u32;
            s.leaves_done = s.done as u32;
            s.leaves = 1;
            return s;
        }

        // A heading, an achievement, or an included quest line.
        let earned = n
            .achievement
            .as_ref()
            .is_some_and(|a| self.ev.achievements.contains(&a.trim().to_lowercase()));
        let had = |r: &String| {
            let k = item_key(r);
            Self::of(&self.ev.got, &k) > 0
                || Self::of(&self.ev.made, &k) > 0
                || Self::of(&self.ev.gave, &k) > 0
                || self
                    .extra
                    .held
                    .as_ref()
                    .is_some_and(|h| h.get(&k).is_some_and(|n| *n > 0))
        };
        let rewarded = n.reward.iter().chain(&n.later).find(|r| had(r));
        let heard = n.heard.as_ref().is_some_and(|h| {
            self.ev
                .heard
                .contains(&h.trim().replace('`', "'").to_lowercase())
        });
        let finished = covered || ticked || earned || rewarded.is_some() || heard;
        s.kind = if n.heard.is_some() && n.parts.is_empty() && n.include.is_none() {
            "heard".into()
        } else if n.title.is_some() || n.include.is_some() {
            "step".into()
        } else {
            "achievement".into()
        };
        let included = n
            .include
            .as_ref()
            .and_then(|inc| quests.iter().find(|q| &q.id == inc));
        // An include that cannot be followed is shown as what is wrong, not
        // as an empty heading (see `validate`).
        let mut problem = None;
        if let (Some(inc), None) = (&n.include, included) {
            problem = Some(format!("{inc} is not a known quest line"));
        }
        let included = included.filter(|q| {
            let again = self.active.contains(&q.id);
            if again {
                problem = Some(format!("{} includes itself", q.id));
            }
            !again
        });
        let included = included.filter(|q| self.first_under_top(&q.id));
        if let Some(q) = included {
            let inc = &q.id;
            if s.label == *inc {
                s.label = q.name.clone();
            }
            if s.link.is_none() {
                s.link = Some(q.source.clone());
            }
            self.active.push(q.id.clone());
            self.parts(&q.parts, false, &id, finished, quests, &mut s);
            self.active.pop();
        } else {
            self.parts(&n.parts, n.any, &id, finished, quests, &mut s);
        }
        let met = s.parts.iter().filter(|p| p.done).count() as u32;
        s.done = finished
            || if n.need > 0 {
                met >= n.need
            } else {
                (!n.parts.is_empty() || n.include.is_some()) && all_done(n.any, &s.parts)
            };
        s.status = if ticked {
            Some("ticked".into())
        } else if earned {
            Some("achievement earned".into())
        } else if let Some(r) = rewarded {
            Some(format!("have {r}"))
        } else if heard {
            Some("confirmed in the log".into())
        } else if n.need > 0 {
            Some(format!("{} of {} needed", met.min(n.need), n.need))
        } else {
            None
        };
        if problem.is_some() {
            s.status = problem;
        }
        s.have = s.done as u32;
        let (d, t) = if n.need > 0 {
            (met.min(n.need), n.need)
        } else {
            leaves(n.any, &s.parts)
        };
        if s.parts.is_empty() {
            s.leaves_done = s.done as u32;
            s.leaves = 1;
        } else {
            s.leaves_done = if s.done { t } else { d };
            s.leaves = t;
        }
        s
    }

    /// The lines under one heading, `parts` of a node whose `any` is given.
    /// Borrowed, so an included quest line is gone through where it is
    /// defined rather than copied first.
    fn parts(
        &mut self,
        parts: &[Node],
        any: bool,
        id: &str,
        covered: bool,
        quests: &[Questline],
        s: &mut LineState,
    ) {
        if any {
            return self.alternatives(parts, id, covered, quests, s);
        }
        let mut seen: HashMap<String, u32> = HashMap::new();
        let mut done_titles: HashSet<String> = HashSet::new();
        for p in parts {
            let covered = covered || p.serves.as_ref().is_some_and(|t| done_titles.contains(t));
            let line = self.part(p, id, covered, quests, &mut seen);
            if let (true, Some(t)) = (line.done, &p.title) {
                done_titles.insert(t.clone());
            }
            s.parts.push(line);
            // Past the size limit, the rest is not gone through either,
            // whichever limit was reached first.
            if self.spent() {
                break;
            }
        }
    }
}

/// Whether a heading's parts finish it. Optional lines do not hold it back,
/// unless optional lines are all it has.
fn all_done(any: bool, parts: &[LineState]) -> bool {
    if any {
        return parts.iter().any(|p| p.done);
    }
    let mut needed = parts.iter().filter(|p| !p.optional).peekable();
    if needed.peek().is_none() {
        return !parts.is_empty() && parts.iter().all(|p| p.done);
    }
    needed.all(|p| p.done)
}

/// Lines done and lines in all, under a heading. Optional lines do not
/// count unless they are all there is; of alternatives only the one furthest
/// along counts, so seven trophy stages are one line, not seven. Held at
/// `u32::MAX`: a heading's `need` counts as that many lines.
fn leaves(any: bool, parts: &[LineState]) -> (u32, u32) {
    let needed = parts.iter().any(|p| !p.optional);
    let counted = parts.iter().filter(|p| !needed || !p.optional);
    if any {
        return counted
            .map(|p| (p.leaves_done, p.leaves))
            .max_by(|a, b| {
                let f = |(d, t): (u32, u32)| d as f64 / t.max(1) as f64;
                f(*a).total_cmp(&f(*b)).then(b.1.cmp(&a.1))
            })
            .unwrap_or((0, 0));
    }
    counted.fold((0u32, 0u32), |(d, t), p| {
        (d.saturating_add(p.leaves_done), t.saturating_add(p.leaves))
    })
}

/// A line's id piece: lowercase letters and digits, words joined by `-`.
fn slug(s: &str) -> String {
    let mut out = String::new();
    for w in s
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        if !out.is_empty() {
            out.push('-');
        }
        out.push_str(w);
    }
    out
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// A place as matched: lowercased, without a leading "the", and without
/// what follows a comma. The client writes "The Plane of Knowledge" and
/// "Doomfire, the Burning Lands"; the guides write "Plane of Knowledge" and
/// "Doomfire".
pub fn place_key(name: &str) -> String {
    let n = name.trim().to_lowercase();
    let n = n.split(',').next().unwrap_or_default().trim();
    n.strip_prefix("the ").unwrap_or(n).trim().to_string()
}

/// Whether a guide's "where" names this zone. A guide can name two ("Halls
/// of Honor or Plane of Valor"); a vague one ("most planar zones") names
/// none.
pub fn found_in(guide: &str, zone: &str) -> bool {
    let here = place_key(zone);
    !here.is_empty() && guide.split(" or ").any(|g| place_key(g) == here)
}

/// What is wrong with a set of quest lines, so that they cannot be
/// evaluated as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestlineError {
    /// Two quest lines share this id.
    Duplicate(String),
    /// `quest` includes `include`, which is not among them.
    Missing { quest: String, include: String },
    /// These quest lines include each other in a ring, in this order.
    Cycle(Vec<String>),
    /// Evaluating `quest` went deeper than `limit` lines, counting both
    /// nested parts and includes ([`Limits::depth`]).
    TooDeep { quest: String, limit: usize },
    /// Evaluating `quest` made more than `limit` lines, every occurrence of
    /// a shared include counted ([`Limits::lines`]).
    TooLarge { quest: String, limit: usize },
}

/// How far [`evaluate_within`] goes before it stops expanding a quest line.
///
/// A catalogue that passes [`validate`] has no rings, but nothing bounds
/// how deep its includes go or how often one is shared: a chain of
/// thousands of lines, or a line including another twice at every level,
/// would exhaust the stack or the memory evaluating it. The shipped quest
/// lines are at most 13 deep and 1,400 lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Lines open at once from the top down: a part, an included quest
    /// line's parts, and so on.
    pub depth: usize,
    /// Lines in the whole report, a shared include counted each time it is
    /// expanded.
    pub lines: usize,
}

impl Limits {
    pub const DEFAULT: Limits = Limits {
        depth: 64,
        lines: 20_000,
    };
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl std::fmt::Display for QuestlineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            QuestlineError::Duplicate(id) => write!(f, "two quest lines are both {id}"),
            QuestlineError::Missing { quest, include } => {
                write!(
                    f,
                    "{quest} includes {include}, which is not a quest line here"
                )
            }
            QuestlineError::Cycle(ids) => {
                write!(f, "quest lines include each other: {}", ids.join(" -> "))
            }
            QuestlineError::TooDeep { quest, limit } => {
                write!(f, "{quest} nests more than {limit} lines deep")
            }
            QuestlineError::TooLarge { quest, limit } => {
                write!(f, "{quest} expands to more than {limit} lines")
            }
        }
    }
}

impl std::error::Error for QuestlineError {}

/// Check that `all` can be evaluated: ids are unique, every include names
/// one of them, and no quest line includes itself, directly or through
/// others. Two lines including a third is fine. [`evaluate`] copes with all
/// of these without hanging, by marking the include, but a caller with its
/// own definitions should check them here first.
pub fn validate(all: &[Questline]) -> Result<(), QuestlineError> {
    fn includes<'a>(n: &'a Node, out: &mut Vec<&'a str>) {
        if let Some(i) = &n.include {
            out.push(i);
        }
        for p in &n.parts {
            includes(p, out);
        }
    }
    let mut by_id: HashMap<&str, Vec<&str>> = HashMap::new();
    for q in all {
        let mut inc = Vec::new();
        for p in &q.parts {
            includes(p, &mut inc);
        }
        if by_id.insert(&q.id, inc).is_some() {
            return Err(QuestlineError::Duplicate(q.id.clone()));
        }
    }
    for q in all {
        for inc in &by_id[q.id.as_str()] {
            if !by_id.contains_key(inc) {
                return Err(QuestlineError::Missing {
                    quest: q.id.clone(),
                    include: inc.to_string(),
                });
            }
        }
    }
    // Depth first, with the path so far: an include back onto it is a ring.
    // Iterative, so a long chain of definitions cannot exhaust the stack.
    let mut done: HashSet<&str> = HashSet::new();
    for q in all {
        if done.contains(q.id.as_str()) {
            continue;
        }
        let mut path: Vec<(&str, usize)> = vec![(q.id.as_str(), 0)];
        while let Some((id, next)) = path.last().copied() {
            let edges = &by_id[id];
            if next == edges.len() {
                done.insert(id);
                path.pop();
                continue;
            }
            path.last_mut().unwrap().1 += 1;
            let to = edges[next];
            if let Some(at) = path.iter().position(|(p, _)| *p == to) {
                let mut ring: Vec<String> = path[at..].iter().map(|(p, _)| p.to_string()).collect();
                ring.push(to.to_string());
                return Err(QuestlineError::Cycle(ring));
            }
            if !done.contains(to) {
                path.push((to, 0));
            }
        }
    }
    Ok(())
}

/// The quest lines no other one includes: evaluating these covers them all,
/// each once.
pub fn roots(all: &[Questline]) -> Vec<&Questline> {
    fn includes(n: &Node, out: &mut HashSet<String>) {
        if let Some(i) = &n.include {
            out.insert(i.clone());
        }
        for p in &n.parts {
            includes(p, out);
        }
    }
    let mut inc = HashSet::new();
    for q in all {
        for p in &q.parts {
            includes(p, &mut inc);
        }
    }
    all.iter().filter(|q| !inc.contains(&q.id)).collect()
}

/// What is still to get in one zone, across every quest line of `game`.
///
/// Rows are summed as in a [`QuestlineReport`]: one per item and source, so
/// the same item foraged and dropped there is two rows. The top quest lines
/// ([`roots`]) are gone through together, so what is held counts once
/// toward all of them, and a quest line two of them include is asked for
/// once. Each top quest line has the line budget of [`Limits::DEFAULT`].
pub fn needs_in(
    all: &[Questline],
    game: crate::game::Game,
    ev: &Evidence,
    extra: &Extra,
    zone: &str,
) -> Vec<Need> {
    let tops: Vec<Node> = roots(all)
        .into_iter()
        .filter(|q| q.for_game(game))
        .map(|q| Node {
            include: Some(q.id.clone()),
            ..Default::default()
        })
        .collect();
    let limits = Limits {
        depth: Limits::DEFAULT.depth + 1,
        lines: Limits::DEFAULT.lines.saturating_mul(tops.len()),
    };
    let every = Questline {
        id: String::new(),
        name: String::new(),
        about: String::new(),
        source: String::new(),
        games: Vec::new(),
        parts: tops,
    };
    let (e, _) = walk(&every, all, ev, extra, limits, true);
    sum_needs(
        e.needs
            .into_iter()
            .filter(|n| n.zone.as_deref().is_some_and(|z| found_in(z, zone))),
    )
}

/// Evaluate a quest line against what the log and the bags say.
///
/// Where more than one alternative of a line is done, the one taken is the
/// one leaving the shortest shopping list (the first written on a tie),
/// found by trying every way of choosing when there are at most sixteen,
/// and estimated point by point when there are more. See
/// [the module docs](self#choosing-between-alternatives).
///
/// Within [`Limits::DEFAULT`]: a line past them is shown as not evaluated
/// rather than expanded. [`evaluate_within`] sets other limits and says
/// when one was reached.
pub fn evaluate(q: &Questline, all: &[Questline], ev: &Evidence, extra: &Extra) -> QuestlineReport {
    evaluate_bounded(q, all, ev, extra, Limits::DEFAULT).0
}

/// [`evaluate`] within `limits`, or [`QuestlineError::TooDeep`] or
/// [`QuestlineError::TooLarge`] for the first one reached.
pub fn evaluate_within(
    q: &Questline,
    all: &[Questline],
    ev: &Evidence,
    extra: &Extra,
    limits: Limits,
) -> Result<QuestlineReport, QuestlineError> {
    match evaluate_bounded(q, all, ev, extra, limits) {
        (_, Some(e)) => Err(e),
        (r, None) => Ok(r),
    }
}

/// One row per item and source, summed, raw materials first. The sums are
/// taken wide and held at `u32::MAX` when they do not fit a [`Need`].
fn sum_needs(raw: impl IntoIterator<Item = Need>) -> Vec<Need> {
    let mut rows: Vec<(Need, u64, u64)> = Vec::new();
    for n in raw {
        let (count, have) = (u64::from(n.count), u64::from(n.have));
        match rows.iter_mut().find(|(m, _, _)| {
            item_key(&m.item) == item_key(&n.item)
                && (m.tool || n.tool || (m.get == n.get && m.zone == n.zone))
        }) {
            Some((m, c, h)) if m.tool || n.tool => {
                m.tool = true;
                *c = (*c).max(count);
                *h = (*h).max(have);
            }
            Some((_, c, h)) => {
                *c = c.saturating_add(count);
                *h = h.saturating_add(have);
            }
            None => rows.push((n, count, have)),
        }
    }
    let fit = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
    let mut needs: Vec<Need> = rows
        .into_iter()
        .map(|(mut m, c, h)| {
            m.count = fit(c);
            m.have = fit(h);
            m
        })
        .collect();
    let order = |g: &Option<String>| match g.as_deref() {
        Some("buy") => 9,
        None => 8,
        _ => 0,
    };
    needs.sort_by(|a, b| {
        order(&a.get)
            .cmp(&order(&b.get))
            .then_with(|| a.get.cmp(&b.get))
            .then_with(|| a.zone.cmp(&b.zone))
            .then_with(|| a.item.cmp(&b.item))
    });
    needs
}

/// The most ways of choosing between alternatives done that [`walk`] tries
/// in full. Each is a whole evaluation of the quest line, so the search
/// costs at most this many times one; past it, the estimate in
/// [`Eval::alternatives`] chooses alone. Sixteen covers four points of two
/// alternatives done, or two of four, which is more than the shipped quest
/// lines have at once.
const EXACT_CHOICES: usize = 16;

/// Items still to get, every row of the shopping list summed as reported.
fn shortfall(needs: &[Need]) -> u64 {
    sum_needs(needs.iter().cloned())
        .iter()
        .map(|n| u64::from(n.count))
        .fold(0, u64::saturating_add)
}

/// Every plan that departs from `choices` first at or after point `from`:
/// the choices made before that point, then another alternative there.
fn other_plans(choices: &[(usize, usize)], from: usize, open: &mut Vec<Vec<usize>>) {
    for (j, (taken, ways)) in choices.iter().enumerate().skip(from) {
        for other in (0..*ways).filter(|a| a != taken) {
            let mut plan: Vec<usize> = choices[..j].iter().map(|(t, _)| *t).collect();
            plan.push(other);
            open.push(plan);
        }
    }
}

/// Go through `q`, leaving what was found in the [`Eval`] and the lines
/// under a heading standing for `q`.
///
/// # Choosing between alternatives done
///
/// Where more than one alternative is done, the one taken is the one that
/// leaves the shortest shopping list for the whole quest line: the fewest
/// items still to get, summed over its rows. On a tie the first written
/// is taken, at the first point where two choices differ.
///
/// That is found exactly by going through the quest line once per way of
/// choosing, when there are at most [`EXACT_CHOICES`] of them (a choice
/// made at one point can change which alternatives are done at a later
/// one, so the ways are counted as they are found). With more, or when a
/// [`Limits`] was reached, the estimate in [`Eval::alternatives`] chooses
/// at each point on its own, which can leave a longer list where
/// alternatives share items with later lines.
fn walk<'a>(
    q: &'a Questline,
    all: &[Questline],
    ev: &'a Evidence,
    extra: &'a Extra,
    limits: Limits,
    once: bool,
) -> (Eval<'a>, LineState) {
    let first = walk_planned(q, all, ev, extra, limits, once, Vec::new());
    let ways = first
        .0
        .choices
        .iter()
        .try_fold(1usize, |w, (_, n)| w.checked_mul(*n));
    if first.0.over.is_some() || ways.is_none_or(|w| !(2..=EXACT_CHOICES).contains(&w)) {
        return first;
    }
    let key = |e: &Eval| {
        (
            shortfall(&e.needs),
            e.choices.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
        )
    };
    let mut best_key = key(&first.0);
    let mut best = None;
    let mut open = Vec::new();
    other_plans(&first.0.choices, 0, &mut open);
    let mut tried = 1;
    while let Some(plan) = open.pop() {
        tried += 1;
        if tried > EXACT_CHOICES {
            return first;
        }
        let from = plan.len();
        let w = walk_planned(q, all, ev, extra, limits, once, plan);
        other_plans(&w.0.choices, from, &mut open);
        if w.0.over.is_none() {
            let k = key(&w.0);
            if k < best_key {
                best_key = k;
                best = Some(w);
            }
        }
    }
    best.unwrap_or(first)
}

/// [`walk`] once, the choices between alternatives done forced by `plan`
/// as far as it goes (see [`Eval::plan`]).
fn walk_planned<'a>(
    q: &'a Questline,
    all: &[Questline],
    ev: &'a Evidence,
    extra: &'a Extra,
    limits: Limits,
    once: bool,
    plan: Vec<usize>,
) -> (Eval<'a>, LineState) {
    let mut e = Eval {
        ev,
        extra,
        root: &q.parts,
        pool: HashMap::new(),
        journal: Vec::new(),
        branching: 0,
        wanted: None,
        needs: Vec::new(),
        ready: Vec::new(),
        active: vec![q.id.clone()],
        once: once.then(HashMap::new),
        limits,
        plan,
        choices: Vec::new(),
        depth: 0,
        lines: 0,
        over: None,
    };
    let mut top = LineState::default();
    e.parts(&q.parts, false, &q.id, false, all, &mut top);
    (e, top)
}

fn evaluate_bounded(
    q: &Questline,
    all: &[Questline],
    ev: &Evidence,
    extra: &Extra,
    limits: Limits,
) -> (QuestlineReport, Option<QuestlineError>) {
    let (e, top) = walk(q, all, ev, extra, limits, false);
    let (leaves_done, leaves) = leaves(false, &top.parts);

    let needs = sum_needs(e.needs);
    let mut ready: Vec<Ready> = Vec::new();
    for r in e.ready {
        if !ready.iter().any(|x| x.item == r.item) {
            ready.push(r);
        }
    }
    let skills = ev
        .skills
        .iter()
        .filter(|(k, _)| crate::tradeskill::is_tradeskill(&canonical_skill(k)))
        .map(|(k, v)| (canonical_skill(k), *v))
        .collect();
    let report = QuestlineReport {
        id: q.id.clone(),
        name: q.name.clone(),
        about: q.about.clone(),
        source: q.source.clone(),
        parts: top.parts,
        leaves_done,
        leaves,
        needs,
        ready,
        skills,
        bags_age_seconds: extra.bags_age_seconds,
        bags_read: extra.held.is_some(),
        recipes: extra
            .recipes
            .iter()
            .map(|(k, v)| (canonical_skill(k), *v))
            .collect(),
        achievements_read: extra.achievements_read,
    };
    (report, e.over)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(json: &str) -> Questline {
        serde_json::from_str(json).unwrap()
    }

    fn find<'a>(s: &'a [LineState], label: &str) -> &'a LineState {
        fn walk<'a>(s: &'a [LineState], label: &str) -> Option<&'a LineState> {
            s.iter().find_map(|l| {
                if l.label == label {
                    Some(l)
                } else {
                    walk(&l.parts, label)
                }
            })
        }
        walk(s, label).unwrap_or_else(|| panic!("{label} in the tree"))
    }

    fn line(id: &str, includes: &[&str]) -> Questline {
        let parts: Vec<String> = includes
            .iter()
            .map(|i| format!(r#"{{ "include": "{i}" }}"#))
            .collect();
        q(&format!(
            r#"{{ "id": "{id}", "name": "{id}", "about": "", "source": "", "parts": [{}] }}"#,
            parts.join(",")
        ))
    }

    /// A chain of `n` quest lines, each including the next.
    fn chain(n: usize) -> Vec<Questline> {
        (0..n)
            .map(|i| {
                let next = format!("q{}", i + 1);
                let inc: &[&str] = if i + 1 < n { &[next.as_str()] } else { &[] };
                line(&format!("q{i}"), inc)
            })
            .collect()
    }

    /// A long acyclic chain of includes, which `validate` accepts, must not
    /// exhaust the stack: past the depth limit the line is marked, not
    /// expanded.
    #[test]
    fn a_deep_chain_of_includes_is_cut_at_the_limit() {
        let all = chain(20_000);
        let r = evaluate(&all[0], &all, &Evidence::default(), &Extra::default());
        let mut depth = 0;
        let mut at = &r.parts;
        while let Some(p) = at.first() {
            depth += 1;
            at = &p.parts;
            if at.is_empty() {
                assert!(p.status.as_deref().unwrap_or("").contains("too deep"));
            }
        }
        assert_eq!(depth, Limits::DEFAULT.depth + 1);
    }

    /// The limits are where they say: a chain exactly as deep as the limit
    /// is whole, one line deeper is refused with the quest named.
    #[test]
    fn evaluate_within_reports_the_depth_limit_at_its_boundary() {
        let limits = Limits {
            depth: 10,
            lines: 1_000,
        };
        // A chain of n quest lines is n - 1 includes deep.
        let all = chain(11);
        assert!(evaluate_within(
            &all[0],
            &all,
            &Evidence::default(),
            &Extra::default(),
            limits
        )
        .is_ok());
        let all = chain(12);
        assert_eq!(
            evaluate_within(
                &all[0],
                &all,
                &Evidence::default(),
                &Extra::default(),
                limits
            ),
            Err(QuestlineError::TooDeep {
                quest: "q0".into(),
                limit: 10
            })
        );
    }

    /// A quest line including another twice at every level is shallow and
    /// acyclic but doubles at each level: 2^40 lines expanded in full.
    #[test]
    fn a_shared_subquest_is_bounded_by_the_line_limit() {
        let n = 40;
        let all: Vec<Questline> = (0..n)
            .map(|i| {
                let next = format!("q{}", i + 1);
                let inc: &[&str] = if i + 1 < n {
                    &[next.as_str(), next.as_str()]
                } else {
                    &[]
                };
                line(&format!("q{i}"), inc)
            })
            .collect();
        assert_eq!(validate(&all), Ok(()));
        let r = evaluate(&all[0], &all, &Evidence::default(), &Extra::default());
        fn count(p: &[LineState]) -> usize {
            p.iter().map(|l| 1 + count(&l.parts)).sum()
        }
        // The lines within the limit, and the one marking where it stopped.
        assert_eq!(count(&r.parts), Limits::DEFAULT.lines + 1);

        // Exactly at the limit is whole: 2 + 4 + ... + 2^k lines.
        let small = |lines| Limits { depth: 64, lines };
        let all = &all[n - 4..];
        let ev = Evidence::default();
        let x = Extra::default();
        assert!(evaluate_within(&all[0], all, &ev, &x, small(2 + 4 + 8)).is_ok());
        assert_eq!(
            evaluate_within(&all[0], all, &ev, &x, small(2 + 4 + 8 - 1)),
            Err(QuestlineError::TooLarge {
                quest: format!("q{}", n - 4),
                limit: 13
            })
        );
    }

    /// Reaching the depth limit first must not switch off the line budget:
    /// once the budget is spent every open list of parts stops, and the
    /// error is still the first limit reached.
    #[test]
    fn the_line_budget_holds_after_the_depth_limit_is_reached() {
        let mut all = chain(8);
        let items: Vec<String> = (0..500)
            .map(|i| format!(r#"{{ "item": "Pebble {i}" }}"#))
            .collect();
        all.push(q(&format!(
            r#"{{ "id": "top", "name": "top", "about": "", "source": "",
                "parts": [ {{ "include": "q0" }}, {{ "title": "Pebbles", "parts": [{}] }} ] }}"#,
            items.join(",")
        )));
        let top = all.last().unwrap().clone();
        let limits = Limits {
            depth: 3,
            lines: 20,
        };
        let ev = Evidence::default();
        let x = Extra::default();
        assert_eq!(
            evaluate_within(&top, &all, &ev, &x, limits),
            Err(QuestlineError::TooDeep {
                quest: "top".into(),
                limit: 3
            })
        );
        let (r, _) = evaluate_bounded(&top, &all, &ev, &x, limits);
        fn count(p: &[LineState]) -> usize {
            p.iter().map(|l| 1 + count(&l.parts)).sum()
        }
        // The lines within the budget, and the one marking where it ran out.
        assert_eq!(count(&r.parts), limits.lines + 1);
    }

    /// Two lines asking for the same item from the same place are one row,
    /// summed: up to `u32::MAX` exactly, and held there past it rather than
    /// overflowing.
    #[test]
    fn a_shopping_row_sums_to_u32_max_and_stops_there() {
        let row = |second: u32| {
            let q = q(&format!(
                r#"{{ "id": "big", "name": "Big", "about": "", "source": "",
                    "parts": [
                        {{ "title": "One", "parts": [
                            {{ "item": "Grain", "count": {}, "get": "forage", "where": "Field" }}
                        ]}},
                        {{ "title": "Two", "parts": [
                            {{ "item": "Grain", "count": {second}, "get": "forage", "where": "Field" }}
                        ]}}
                    ] }}"#,
                u32::MAX - 1
            ));
            let mut ev = Evidence {
                keep_all: true,
                ..Default::default()
            };
            ev.on_got(0, "Grain", 5);
            let r = evaluate(&q, &[], &ev, &Extra::default());
            assert_eq!(r.needs.len(), 1, "{:?}", r.needs);
            (r.needs[0].count, r.needs[0].have)
        };
        assert_eq!(row(1), (u32::MAX - 5, 5));
        assert_eq!(row(6), (u32::MAX, 5));
        assert_eq!(row(u32::MAX), (u32::MAX, 5));

        // "This many of the parts" is counted as that many lines: two
        // headings each asking for `u32::MAX` hold the total there too.
        let q = q(
            r#"{ "id": "many", "name": "Many", "about": "", "source": "",
            "parts": [
                { "title": "One", "need": 4294967295, "parts": [{ "achievement": "A" }] },
                { "title": "Two", "need": 4294967295, "parts": [{ "achievement": "B" }] }
            ] }"#,
        );
        let r = evaluate(&q, &[], &Evidence::default(), &Extra::default());
        assert_eq!((r.leaves_done, r.leaves), (0, u32::MAX));
    }

    /// Alternatives `a` and `b`, in that order, inside a quest line.
    fn either(a: &str, b: &str, before: &str, after: &str) -> Questline {
        q(&format!(
            r#"{{ "id": "pick", "name": "Pick", "about": "", "source": "",
                "parts": [ {before}
                    {{ "title": "Either", "any": true, "parts": [
                        {{ "item": "{a}", "get": "drop" }},
                        {{ "item": "{b}", "get": "drop" }}
                    ]}}
                    {after}
                ] }}"#
        ))
    }

    fn holding(items: &[&str]) -> Evidence {
        let mut ev = Evidence {
            keep_all: true,
            ..Default::default()
        };
        for i in items {
            ev.on_got(0, i, 1);
        }
        ev
    }

    /// Of alternatives only the one taken uses up what it is made of: with
    /// one of each, "amber or beryl, then beryl" is done whichever way round
    /// the alternatives are written.
    #[test]
    fn an_alternative_not_taken_leaves_its_item_for_later_lines() {
        let ev = holding(&["Amber", "Beryl"]);
        let after = r#", { "item": "Beryl", "get": "drop" }"#;
        for (a, b) in [("Amber", "Beryl"), ("Beryl", "Amber")] {
            let q = either(a, b, "", after);
            let r = evaluate(&q, &[], &ev, &Extra::default());
            assert!(r.parts.iter().all(|p| p.done), "{a} first: {:?}", r.parts);
            assert!(r.needs.is_empty(), "{a} first: {:?}", r.needs);
        }
    }

    /// One alternative done drops the others from the shopping list, and
    /// only those: an earlier line asking for the same item as an
    /// alternative not taken is still asked for.
    #[test]
    fn an_alternative_done_keeps_other_lines_for_the_same_item() {
        let ev = holding(&["Amber"]);
        let before = r#"{ "item": "Coral", "get": "drop" },"#;
        for (a, b) in [("Amber", "Coral"), ("Coral", "Amber")] {
            let q = either(a, b, before, "");
            let r = evaluate(&q, &[], &ev, &Extra::default());
            assert_eq!(
                r.needs
                    .iter()
                    .map(|n| (n.item.as_str(), n.count))
                    .collect::<Vec<_>>(),
                [("Coral", 1)],
                "{a} first"
            );
        }
        // With none done, every alternative is still listed.
        let q = either("Amber", "Coral", "", "");
        let r = evaluate(&q, &[], &Evidence::default(), &Extra::default());
        let mut items: Vec<_> = r.needs.iter().map(|n| n.item.as_str()).collect();
        items.sort();
        assert_eq!(items, ["Amber", "Coral"]);
    }

    /// The lines under an alternative not taken are not asked for either,
    /// and the one taken keeps its own.
    #[test]
    fn an_alternative_not_taken_drops_its_parts_too() {
        let q = q(
            r#"{ "id": "nest", "name": "Nest", "about": "", "source": "",
            "parts": [
                { "title": "Either", "any": true, "parts": [
                    { "title": "Long way", "parts": [
                        { "item": "Amber", "get": "drop" },
                        { "item": "Coral", "get": "drop" }
                    ]},
                    { "title": "Short way", "parts": [
                        { "item": "Beryl", "get": "drop" }
                    ]}
                ]}
            ] }"#,
        );
        let r = evaluate(&q, &[], &holding(&["Beryl"]), &Extra::default());
        assert!(r.needs.is_empty(), "{:?}", r.needs);
        let r = evaluate(&q, &[], &holding(&["Amber"]), &Extra::default());
        let mut items: Vec<_> = r.needs.iter().map(|n| n.item.as_str()).collect();
        items.sort();
        assert_eq!(items, ["Beryl", "Coral"]);
    }

    /// Two alternatives done, and the first one written is not the one
    /// that leaves the shortest list (#62). Holding one amber and one
    /// beryl, "amber or beryl" comes first and "amber, or two beryl"
    /// later. Taking the amber first leaves the later choice with neither
    /// done, and both of its alternatives listed; taking the beryl leaves
    /// the amber for it, and nothing to get. The estimate the evaluator
    /// used alone before called the two choices even and took the first.
    #[test]
    fn of_alternatives_done_the_one_leaving_the_shortest_list_is_taken() {
        let fixture = |first: &str, second: &str| {
            q(&format!(
                r#"{{ "id": "best", "name": "Best", "about": "", "source": "",
                "parts": [
                    {{ "title": "Now", "any": true, "parts": [
                        {{ "item": "{first}", "get": "drop", "where": "Lavastorm" }},
                        {{ "item": "{second}", "get": "drop", "where": "Lavastorm" }}
                    ]}},
                    {{ "title": "Later", "any": true, "parts": [
                        {{ "item": "Amber", "get": "drop", "where": "Lavastorm" }},
                        {{ "title": "Two beryl", "parts": [
                            {{ "item": "Beryl", "get": "drop", "where": "Lavastorm" }},
                            {{ "item": "Beryl", "get": "drop", "where": "Lavastorm" }}
                        ]}}
                    ]}}
                ] }}"#
            ))
        };
        let ev = holding(&["Amber", "Beryl"]);
        for (a, b) in [("Amber", "Beryl"), ("Beryl", "Amber")] {
            let r = evaluate(&fixture(a, b), &[], &ev, &Extra::default());
            assert!(r.parts.iter().all(|p| p.done), "{a} first: {:?}", r.parts);
            assert!(r.needs.is_empty(), "{a} first: {:?}", r.needs);
        }
        // The same choice when every quest line is gone through at once.
        let all = [fixture("Amber", "Beryl")];
        let here = needs_in(
            &all,
            crate::game::Game::EverQuestLegends,
            &ev,
            &Extra::default(),
            "Lavastorm",
        );
        assert!(here.is_empty(), "{here:?}");
        let here = needs_in(
            &all,
            crate::game::Game::EverQuestLegends,
            &Evidence::default(),
            &Extra::default(),
            "Lavastorm",
        );
        assert!(!here.is_empty(), "the fixture's items are in the zone");
    }

    /// Past [`EXACT_CHOICES`] ways of choosing, the estimate chooses alone,
    /// and the fixture above comes out as it did before #62: four more
    /// points of two alternatives done make 32 ways.
    #[test]
    fn past_the_bound_the_estimate_chooses_alternatives() {
        let pair = |a: &str, b: &str| {
            format!(
                r#"{{ "title": "{a} or {b}", "any": true, "parts": [
                    {{ "item": "{a}", "get": "drop" }}, {{ "item": "{b}", "get": "drop" }}
                ]}}"#
            )
        };
        let extra = [
            "Agate", "Basalt", "Chert", "Dolomite", "Flint", "Gneiss", "Jade", "Onyx",
        ];
        let more: Vec<String> = extra.chunks(2).map(|p| pair(p[0], p[1])).collect();
        let fixture = q(&format!(
            r#"{{ "id": "many", "name": "Many", "about": "", "source": "",
            "parts": [
                {}, {},
                {{ "title": "Later", "any": true, "parts": [
                    {{ "item": "Amber", "get": "drop" }},
                    {{ "title": "Two beryl", "parts": [
                        {{ "item": "Beryl", "get": "drop" }},
                        {{ "item": "Beryl", "get": "drop" }}
                    ]}}
                ]}}
            ] }}"#,
            pair("Amber", "Beryl"),
            more.join(",")
        ));
        let mut held = vec!["Amber", "Beryl"];
        held.extend(extra);
        let ev = holding(&held);
        let r = evaluate(&fixture, &[], &ev, &Extra::default());
        let mut items: Vec<_> = r.needs.iter().map(|n| (n.item.as_str(), n.count)).collect();
        items.sort();
        assert_eq!(items, [("Amber", 1), ("Beryl", 1)]);
        // With three of the four extra points, sixteen ways in all (the
        // bound), the search finds the empty list.
        let fewer = q(&format!(
            r#"{{ "id": "fewer", "name": "Fewer", "about": "", "source": "",
            "parts": [
                {}, {},
                {{ "title": "Later", "any": true, "parts": [
                    {{ "item": "Amber", "get": "drop" }},
                    {{ "title": "Two beryl", "parts": [
                        {{ "item": "Beryl", "get": "drop" }},
                        {{ "item": "Beryl", "get": "drop" }}
                    ]}}
                ]}}
            ] }}"#,
            pair("Amber", "Beryl"),
            more[..3].join(",")
        ));
        let r = evaluate(&fewer, &[], &ev, &Extra::default());
        assert!(r.needs.is_empty(), "{:?}", r.needs);
    }

    #[test]
    fn validate_finds_rings_missing_and_duplicate_ids() {
        let ok = [line("a", &["b", "c"]), line("b", &["c"]), line("c", &[])];
        assert_eq!(validate(&ok), Ok(()), "a shared include is not a ring");
        let ring = [line("a", &["b"]), line("b", &["c"]), line("c", &["a"])];
        assert_eq!(
            validate(&ring),
            Err(QuestlineError::Cycle(vec![
                "a".into(),
                "b".into(),
                "c".into(),
                "a".into()
            ]))
        );
        assert_eq!(
            validate(&[line("a", &["a"])]),
            Err(QuestlineError::Cycle(vec!["a".into(), "a".into()]))
        );
        assert_eq!(
            validate(&[line("a", &["gone"])]),
            Err(QuestlineError::Missing {
                quest: "a".into(),
                include: "gone".into()
            })
        );
        assert_eq!(
            validate(&[line("a", &[]), line("a", &[])]),
            Err(QuestlineError::Duplicate("a".into()))
        );
    }

    #[test]
    fn every_shipped_quest_line_validates() {
        assert_eq!(validate(shipped()), Ok(()));
    }

    #[test]
    fn evaluating_a_ring_or_a_missing_include_says_so_and_ends() {
        let ring = [line("a", &["b"]), line("b", &["a"])];
        let r = evaluate(&ring[0], &ring, &Evidence::default(), &Extra::default());
        let b = find(&r.parts, "b");
        let back = find(&b.parts, "a");
        assert_eq!(back.status.as_deref(), Some("a includes itself"));
        assert!(back.parts.is_empty() && !back.done);

        let lone = [line("a", &["gone"])];
        let r = evaluate(&lone[0], &lone, &Evidence::default(), &Extra::default());
        assert_eq!(
            find(&r.parts, "gone").status.as_deref(),
            Some("gone is not a known quest line")
        );
    }

    const CAKE: &str = r#"{
        "id": "cake", "name": "Cake", "about": "", "source": "",
        "parts": [
            { "title": "Bake", "parts": [
                { "item": "Cake", "make": { "skill": "Baking", "trivial": 50 }, "parts": [
                    { "item": "Celestial Essence", "make": { "skill": "Baking", "trivial": 15 }, "parts": [
                        { "item": "Celestial Solvent", "get": "buy" },
                        { "item": "Scent of Marr", "get": "buy" }
                    ]},
                    { "item": "Celestial Essence", "make": { "skill": "Baking", "trivial": 15 }, "parts": [
                        { "item": "Celestial Solvent", "get": "buy" },
                        { "item": "Scent of Marr", "get": "buy" }
                    ]},
                    { "item": "Smithy Hammer", "tool": true, "get": "buy" },
                    { "item": "Spoon", "tool": true, "get": "buy" },
                    { "title": "an egg", "any": true, "parts": [
                        { "item": "Egg", "get": "buy" },
                        { "item": "Lizard Egg", "get": "drop" }
                    ]}
                ]}
            ]},
            { "skill": "Baking", "level": 250 },
            { "title": "Earring", "achievement": "Earring of the Solstice", "parts": [
                { "item": "Earring of the Solstice" }
            ]}
        ]
    }"#;

    #[test]
    fn one_item_in_hand_ticks_one_line_of_it() {
        let q = q(CAKE);
        let mut ev = Evidence {
            keep_all: true,
            ..Default::default()
        };
        ev.on_made(0, "Celestial Essence");
        let r = evaluate(&q, &[], &ev, &Extra::default());
        let cake = find(&r.parts, "Cake");
        let ess: Vec<_> = cake
            .parts
            .iter()
            .filter(|p| p.label == "Celestial Essence")
            .collect();
        assert!(ess[0].done && !ess[1].done, "{ess:?}");
        assert_eq!(ess[0].status.as_deref(), Some("made 1"));
        // The made one needs nothing more; the other still wants its solvent.
        assert!(ess[0].parts.iter().all(|p| p.done));
        assert!(r
            .needs
            .iter()
            .any(|n| n.item == "Celestial Solvent" && n.count == 1));
    }

    #[test]
    fn a_made_item_stands_for_its_parts_and_a_tool_is_not_used_up() {
        let q = q(CAKE);
        let mut ev = Evidence {
            keep_all: true,
            ..Default::default()
        };
        ev.on_got(0, "Celestial Solvent", 2);
        ev.on_got(0, "Scent of Marr", 2);
        ev.on_got(0, "Smithy Hammer", 1);
        ev.on_got(0, "Spoon", 1);
        ev.on_got(0, "Lizard Egg", 1);
        let r = evaluate(&q, &[], &ev, &Extra::default());
        let cake = find(&r.parts, "Cake");
        assert!(!cake.done);
        // Both essences are ready to combine, and so, once they are, is the cake.
        assert_eq!(r.ready.len(), 1, "{:?}", r.ready);
        assert_eq!(r.ready[0].item, "Celestial Essence");
        assert!(
            r.needs
                .iter()
                .all(|n| n.item != "Egg" && n.item != "Celestial Solvent"),
            "the egg is one of two: {:?}",
            r.needs
        );

        ev.on_made(0, "Cake");
        let r = evaluate(&q, &[], &ev, &Extra::default());
        let cake = find(&r.parts, "Cake");
        assert!(cake.done && cake.parts.iter().all(|p| p.done));
        assert_eq!(
            find(&r.parts, "Bake").leaves_done,
            find(&r.parts, "Bake").leaves
        );
    }

    #[test]
    fn skills_come_from_skill_ups_and_tradeskill_achievements() {
        let q = q(CAKE);
        let mut ev = Evidence {
            keep_all: true,
            ..Default::default()
        };
        ev.on_skill("Baking", 212);
        let r = evaluate(&q, &[], &ev, &Extra::default());
        let b = find(&r.parts, "Baking 250");
        assert!(!b.done);
        assert_eq!(b.status.as_deref(), Some("212 of 250"));

        ev.on_achievement("Baking (250)");
        ev.on_achievement("Jewelcrafting (200)");
        let r = evaluate(&q, &[], &ev, &Extra::default());
        assert!(find(&r.parts, "Baking 250").done);
        assert_eq!(r.skills.get("Jewelry Making"), Some(&200));
    }

    #[test]
    fn an_achievement_finishes_its_heading_and_ticks_are_kept_by_id() {
        let q = q(CAKE);
        let mut ev = Evidence {
            keep_all: true,
            ..Default::default()
        };
        ev.on_achievement("Earring of the Solstice");
        let r = evaluate(&q, &[], &ev, &Extra::default());
        let e = find(&r.parts, "Earring");
        assert!(e.done && e.parts[0].done);

        let mut extra = Extra::default();
        extra.ticked.insert("cake/baking-250".into());
        let r = evaluate(&q, &[], &Evidence::default(), &extra);
        assert!(find(&r.parts, "Baking 250").done);
    }

    /// An offer backed out of is not given away by the next NPC's trade.
    #[test]
    fn an_abandoned_offer_is_not_given_to_the_next_npc() {
        let mut ev = Evidence {
            keep_all: true,
            ..Default::default()
        };
        ev.on_offer("Garrow", "Earring of the Solstice", 1);
        ev.on_offer("Mirela", "Celestial Essence", 1);
        ev.on_trade_complete(0, "Mirela");
        assert_eq!(ev.gave.get("earring of the solstice"), None);
        assert_eq!(ev.gave.get("celestial essence"), Some(&1));

        ev.on_offer("Mirela", "Earring of the Solstice", 1);
        ev.clear_offers();
        ev.on_trade_complete(1, "Mirela");
        assert_eq!(ev.gave.get("earring of the solstice"), None);
    }

    /// A drop sold or transmuted on pickup was got, but is not in the bags.
    #[test]
    fn a_drop_sold_on_pickup_is_got_but_not_held() {
        use crate::event::{Coin, LootDisposition as D};
        let mut ev = Evidence {
            keep_all: true,
            ..Default::default()
        };
        let net = |ev: &Evidence, k: &str| ev.moves[k].iter().map(|(_, d)| d).sum::<i64>();
        ev.on_looted(0, "Celestial Essence", 2, &D::Kept);
        ev.on_looted(1, "Celestial Essence", 1, &D::Sold(Coin::default()));
        ev.on_looted(
            2,
            "Celestial Essence",
            1,
            &D::Stored {
                destination: "tradeskill depot".into(),
            },
        );
        ev.on_looted(
            3,
            "Celestial Essence",
            1,
            &D::Transmuted {
                into: "Earring of the Solstice".into(),
            },
        );
        assert_eq!(ev.got["celestial essence"], 5);
        assert_eq!(net(&ev, "celestial essence"), 3, "kept 2 and stored 1");
        assert_eq!(ev.got["earring of the solstice"], 1);
        assert_eq!(net(&ev, "earring of the solstice"), 1);
    }

    /// Quantities too large for a move saturate; they never wrap negative.
    #[test]
    fn a_huge_quantity_never_reads_as_none_held() {
        let mut ev = Evidence {
            keep_all: true,
            ..Default::default()
        };
        ev.on_got(0, "Celestial Essence", u64::MAX);
        ev.on_got(1, "Celestial Essence", u64::MAX);
        assert_eq!(ev.got["celestial essence"], u64::MAX);
        let mut e = Eval {
            ev: &ev,
            extra: &Extra::default(),
            root: &[],
            pool: HashMap::new(),
            journal: Vec::new(),
            branching: 0,
            wanted: None,
            needs: Vec::new(),
            ready: Vec::new(),
            active: Vec::new(),
            once: None,
            limits: Limits::DEFAULT,
            plan: Vec::new(),
            choices: Vec::new(),
            depth: 0,
            lines: 0,
            over: None,
        };
        assert_eq!(e.available("celestial essence"), i64::MAX as u64);
    }

    #[test]
    fn a_turn_in_counts_and_held_items_beat_an_old_log() {
        let q = q(CAKE);
        let mut ev = Evidence {
            keep_all: true,
            ..Default::default()
        };
        ev.on_offer("Mirela", "Earring of the Solstice", 1);
        ev.on_trade_complete(0, "Mirela");
        let r = evaluate(&q, &[], &ev, &Extra::default());
        assert_eq!(
            find(&r.parts, "Earring of the Solstice").status.as_deref(),
            Some("turned in")
        );
        let extra = Extra {
            held: Some([("celestial essence".to_string(), 2)].into()),
            ..Default::default()
        };
        let r = evaluate(&q, &[], &Evidence::default(), &extra);
        let cake = find(&r.parts, "Cake");
        assert!(cake
            .parts
            .iter()
            .filter(|p| p.label == "Celestial Essence")
            .all(|p| p.done));
    }

    /// A log that starts by using up something got before it began must not
    /// cancel what comes in later, with or without a dump. (Used in a
    /// combine rather than handed in: a hand-in ticks its lines as turned
    /// in whatever is held.)
    #[test]
    fn a_removal_from_before_the_log_does_not_cancel_a_later_drop() {
        let q = q(CAKE);
        let ess = |r: &QuestlineReport| {
            find(&r.parts, "Cake")
                .parts
                .iter()
                .filter(|p| p.label == "Celestial Essence")
                .map(|p| p.done)
                .collect::<Vec<_>>()
        };
        let mut ev = Evidence {
            keep_all: true,
            ..Default::default()
        };
        // A rotated log: two used up that it never saw come in.
        ev.on_used(10, "Celestial Essence", 2);
        ev.on_looted(20, "Celestial Essence", 1, &LootDisposition::Kept);
        let r = evaluate(&q, &[], &ev, &Extra::default());
        assert_eq!(ess(&r), [true, false], "the later drop is held");

        // A dump saying none were held, then the same moves after it.
        let extra = Extra {
            held: Some(HashMap::new()),
            held_at: Some(5),
            ..Default::default()
        };
        let r = evaluate(&q, &[], &ev, &extra);
        assert_eq!(ess(&r), [true, false], "brought up to date in order");
    }

    #[test]
    fn a_later_cloak_finishes_every_stage_before_it() {
        let all = shipped();
        let cloak = all.iter().find(|q| q.id == "cloak-of-fortune").unwrap();
        let extra = Extra {
            held: Some([("smudged cloak of fortune's fool".to_string(), 1)].into()),
            ..Default::default()
        };
        let r = evaluate(cloak, all, &Evidence::default(), &extra);
        for s in [
            "1. Beginner's Luck",
            "2. Breaking Hearts",
            "3. Reel Big Fish",
            "4. If Wishes Were Fishes",
        ] {
            assert!(find(&r.parts, s).done, "{s}");
        }
        let five = find(&r.parts, "5. Voluntary Madness");
        assert!(!five.done);
        assert!(find(&five.parts, "Wear the Drained Smudged cloak to 100%").done);
        assert!(!find(&five.parts, "Purified Stein Charm").done);

        // The combine that makes a tier is enough on its own.
        let mut ev = Evidence::default();
        ev.on_made(0, "Drained Rusted Cloak of Fortune's Fool");
        let r = evaluate(cloak, all, &ev, &Extra::default());
        assert!(find(&r.parts, "1. Beginner's Luck").done);
        assert!(!find(&r.parts, "2. Breaking Hearts").done);
    }

    #[test]
    fn the_mask_worn_and_the_achievements_done_say_where_the_vortex_is() {
        let all = shipped();
        let mask = all.iter().find(|q| q.id == "mask-of-the-vortex").unwrap();
        let extra = Extra {
            held: Some([("yearning ruined mask of the vortex".to_string(), 1)].into()),
            ..Default::default()
        };
        let mut ev = Evidence::default();
        ev.on_achievement("Stormslayer");
        let r = evaluate(mask, all, &ev, &extra);
        assert!(find(&r.parts, "1. Shards of Magic").done);
        assert!(find(&r.parts, "2. Colossal Applications").done);
        let three = find(&r.parts, "3. Songs of Stability");
        assert!(!three.done);
        assert!(find(&three.parts, "Wear the Ravenous Ruined mask to 100%").done);
        let gate = find(&three.parts, "2 of the six Shattering of Ro achievements");
        assert!(!gate.done, "one of two");
        assert_eq!(gate.status.as_deref(), Some("1 of 2 needed"));
        assert_eq!((gate.leaves_done, gate.leaves), (1, 2));

        ev.on_achievement("Paragon of Shattering of Ro");
        ev.on_achievement("Conqueror of Shattering of Ro");
        let r = evaluate(mask, all, &ev, &extra);
        let three = find(&r.parts, "3. Songs of Stability");
        let gate = find(&three.parts, "2 of the six Shattering of Ro achievements");
        assert!(gate.done);
        assert_eq!(
            (gate.leaves_done, gate.leaves),
            (2, 2),
            "a third is not counted"
        );
    }

    #[test]
    fn any_class_earring_of_a_tier_finishes_the_quests_before_it() {
        let all = shipped();
        let zek = all.iter().find(|q| q.id == "rallos-zek-earring").unwrap();
        let extra = Extra {
            held: Some(
                [(
                    "blooded wrathful mystic earring of rallos zek".to_string(),
                    1,
                )]
                .into(),
            ),
            ..Default::default()
        };
        let r = evaluate(zek, all, &Evidence::default(), &extra);
        for s in [
            "1. All Hail the Cleansing",
            "2. Orcs on Ice",
            "3. The Foundation",
            "4. The Morale of Despair",
            "5. Strategic Results",
            "6. Tactical Observations",
        ] {
            assert!(find(&r.parts, s).done, "{s}");
        }
        let seven = find(&r.parts, "7. Totality of War");
        assert!(!seven.done);
        assert!(find(&seven.parts, "Wear the Wrathful earring to 100%").done);
    }

    #[test]
    fn a_trophy_in_the_bags_ticks_its_skill_at_any_stage() {
        let all = shipped();
        let prize = all.iter().find(|q| q.id == "artisans-prize").unwrap();
        let held: HashMap<String, u64> = [("journeyman baker trophy", 1), ("brewmaster's mug", 1)]
            .into_iter()
            .map(|(k, n)| (k.to_string(), n))
            .collect();
        let extra = Extra {
            held: Some(held),
            ..Default::default()
        };
        let r = evaluate(prize, all, &Evidence::default(), &extra);
        let step = find(&r.parts, "2. Trophies");
        assert!(find(&step.parts, "Baking trophy").done);
        assert!(find(&step.parts, "Brewing trophy").done);
        assert!(!find(&step.parts, "Fletching trophy").done);
        assert!(
            find(&r.parts, "12. A trophy at level 7").done,
            "the maxed mug is not used up by step 2"
        );
        assert!(
            r.needs.iter().all(|n| !n.item.ends_with(" Trophy")),
            "the stages are alternatives, not a shopping list"
        );
    }

    #[test]
    fn an_achievements_dump_finishes_flags_and_states_skills() {
        let dump = "Planes of Power: Progression\r\n\
            I\tMavuin's Innocence\r\n\
            C\t\tSpeak to Mavuin in the Plane of Justice\r\n\
            C\t\tComplete a trial in the Plane of Justice, then speak to a member of The Tribunal about Mavuin\r\n\
            C\tBaking (300)\r\n\
            I\tBaking (350)\r\n\
            C\t\t.... Ryveron - Rebuilding-Ore\r\n";
        let done = completed_in_dump(dump);
        assert_eq!(done.len(), 4);
        assert!(done.contains(&"Ryveron - Rebuilding-Ore"));
        let mut ev = Evidence::default();
        for a in done {
            ev.on_achievement(a);
        }
        assert_eq!(ev.skills.get("baking"), Some(&300));
        let all = shipped();
        let pop = all.iter().find(|q| q.id == "planar-progression").unwrap();
        let r = evaluate(pop, all, &ev, &Extra::default());
        let justice = find(&r.parts, "1. Plane of Justice: Mavuin");
        assert!(justice.done, "the trial objective is the whole of step 1");
        assert!(!find(&r.parts, "2. Plane of Disease: Grummus").done);
    }

    #[test]
    fn a_zone_lists_what_is_still_to_get_there() {
        assert!(found_in("Plane of Knowledge", "The Plane of Knowledge"));
        assert!(found_in("Doomfire", "Doomfire, the Burning Lands"));
        assert!(found_in(
            "Halls of Honor or Plane of Valor",
            "Plane of Valor"
        ));
        assert!(found_in(
            "Reef of Coirnav or the Buried Sea",
            "The Buried Sea"
        ));
        assert!(!found_in("most planar zones", "Plane of Valor"));
        assert!(!found_in("Plane of Valor", ""));

        let all = shipped();
        assert_eq!(
            roots(all).iter().map(|q| q.id.as_str()).collect::<Vec<_>>(),
            [
                "artisans-prize",
                "cloak-of-fortune",
                "mask-of-the-vortex",
                "rallos-zek-earring"
            ]
        );
        let mut ev = Evidence::default();
        ev.on_got(0, "Twitching Soot", 3);
        let mine = crate::game::Game::EverQuest;
        let here = needs_in(all, mine, &ev, &Extra::default(), "The Mechamatic Guardian");
        let soot = here.iter().find(|n| n.item == "Twitching Soot").unwrap();
        assert_eq!((soot.have, soot.count), (3, 11));
        assert!(here
            .iter()
            .all(|n| n.zone.as_deref() == Some("The Mechamatic Guardian")));
        let legends = crate::game::Game::EverQuestLegends;
        let there = needs_in(
            all,
            legends,
            &ev,
            &Extra::default(),
            "The Mechamatic Guardian",
        );
        assert!(there.is_empty());
        assert!(
            shipped_for(legends).is_empty(),
            "Legends has no Artisan's Prize"
        );
    }

    /// A zone's list keeps every requirement there: two lines for the same
    /// item from different sources stay two rows, independent quest lines
    /// asking for the same item add up, what is held counts once, and a
    /// quest line included by two others is asked for once.
    #[test]
    fn a_zone_keeps_every_row_for_the_same_item() {
        let gem = |get: &str, n: u32| {
            format!(r#"{{ "item": "Opal", "count": {n}, "get": "{get}", "where": "Glade" }}"#)
        };
        let quest = |id: &str, parts: &[String]| {
            q(&format!(
                r#"{{ "id": "{id}", "name": "{id}", "about": "", "source": "", "parts": [{}] }}"#,
                parts.join(",")
            ))
        };
        let inc = |id: &str| format!(r#"{{ "include": "{id}" }}"#);
        let mine = crate::game::Game::EverQuest;
        let rows = |all: &[Questline], ev: &Evidence| {
            let mut r: Vec<_> = needs_in(all, mine, ev, &Extra::default(), "Glade")
                .into_iter()
                .map(|n| (n.get.unwrap_or_default(), n.count, n.have))
                .collect();
            r.sort();
            r
        };

        let one = [quest("gems", &[gem("forage", 2), gem("drop", 3)])];
        let r = evaluate(&one[0], &one, &Evidence::default(), &Extra::default());
        assert_eq!(r.needs.len(), 2);
        assert_eq!(
            rows(&one, &Evidence::default()),
            [("drop".into(), 3, 0), ("forage".into(), 2, 0)]
        );

        let two = [
            quest("first", &[gem("drop", 1)]),
            quest("second", &[gem("drop", 2)]),
        ];
        assert_eq!(rows(&two, &Evidence::default()), [("drop".into(), 3, 0)]);
        let mut ev = Evidence {
            keep_all: true,
            ..Default::default()
        };
        ev.on_got(0, "Opal", 1);
        assert_eq!(rows(&two, &ev), [("drop".into(), 2, 0)]);

        let shared = [
            quest("first", &[inc("both"), gem("drop", 1)]),
            quest("second", &[inc("both")]),
            quest("both", &[gem("drop", 4)]),
        ];
        assert_eq!(rows(&shared, &Evidence::default()), [("drop".into(), 5, 0)]);
    }

    #[test]
    fn kills_confirmation_lines_and_fish_tick_the_flags() {
        let all = shipped();
        let pop = all.iter().find(|q| q.id == "planar-progression").unwrap();
        let mut ev = Evidence {
            keep_all: true,
            ..Default::default()
        };
        ev.on_kill("Grummus");
        ev.on_kill("a moss snake");
        ev.on_kill("Aerin`Dar");
        ev.on_line(
             0,
            "[Mon Nov 30 10:00:00 2026] Seer Mal Nae`Shi says, 'Your soul has formed a bond with \
             the Plane of Time. You can now pass through the portal in the Plane of Tranquility safely.'",
        );
        ev.on_line(
            0,
            "[Mon Nov 30 10:00:00 2026] You caught a Dragonscale Bullhead!",
        );
        ev.on_line(0, "[Mon Nov 30 10:00:00 2026] You caught something...");
        assert_eq!(ev.kills.len(), 2, "only the creatures a quest line names");
        let r = evaluate(pop, all, &ev, &Extra::default());
        let grummus = find(&r.parts, "2. Plane of Disease: Grummus");
        assert!(find(&grummus.parts, "Kill Grummus").done);
        assert!(!grummus.done, "the hail is the achievements dump's to show");
        let valor = find(&r.parts, "4. Plane of Valor: Aerin'Dar");
        assert!(!valor.done, "the projection hail is still to do");
        assert_eq!(
            find(&valor.parts, "Kill Aerin`Dar").status.as_deref(),
            Some("killed 1×")
        );
        let time = find(&r.parts, "23. The Plane of Time");
        assert!(time.done);
        assert_eq!(time.status.as_deref(), Some("confirmed in the log"));
        assert_eq!(ev.got.get("dragonscale bullhead"), Some(&1));
    }

    #[test]
    fn the_shipped_quest_lines_parse_and_include_each_other() {
        let all = shipped();
        let prize = all.iter().find(|q| q.id == "artisans-prize").unwrap();
        let r = evaluate(prize, all, &Evidence::default(), &Extra::default());
        assert!(r.leaves > 100, "{} leaves", r.leaves);
        assert_eq!(r.leaves_done, 0);
        let sol = find(&r.parts, "Lucky Cabbage");
        assert!(!sol.done);
        // One Sculpting Tools does for every line that names one.
        let tools: Vec<_> = r
            .needs
            .iter()
            .filter(|n| n.item == "Sculpting Tools")
            .collect();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].count, 1);
        // Ids are unique, so a tick lands on one line.
        fn ids(s: &[LineState], out: &mut Vec<String>) {
            for l in s {
                out.push(l.id.clone());
                ids(&l.parts, out);
            }
        }
        let mut v = Vec::new();
        ids(&r.parts, &mut v);
        let n = v.len();
        v.sort();
        v.dedup();
        assert_eq!(v.len(), n);
    }
}
