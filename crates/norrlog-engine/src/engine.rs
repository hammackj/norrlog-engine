//! The analysis engine: owns every stateful piece of the pipeline and
//! publishes an immutable [`Snapshot`] for the API and overlay to read.
//!
//! Keeping all mutable state behind one struct means the HTTP layer never
//! touches a parser or tracker directly; it reads a cheap clone of the latest
//! snapshot. That keeps request handling lock-free apart from a brief read.

use norrlog_core::aa::{AaCatalog, AaReport};
use norrlog_core::alert::{AlertBook, AlertFire, AlertRule, Signal};
use norrlog_core::bestiary::{BestiaryReport, HealthSample};
use norrlog_core::class::{ClassDetector, ClassScore};
use norrlog_core::drops::DropReport;
use norrlog_core::encounter::{Encounter, EncounterTracker};
use norrlog_core::experience::{ExpTracker, LevelRecord};
use norrlog_core::feed::{Context, Observer};
use norrlog_core::game::Game;
use norrlog_core::lockout::{LockoutReport, LockoutTracker};
use norrlog_core::npc::NpcTracker;
use norrlog_core::procs::{ProcRegistry, ProcReport, ProcTracker};
use norrlog_core::roster::Role;
use norrlog_core::skyquest::{SkyQuestDef, SkyReport, SkyTracker};
use norrlog_core::spell::{BuffMark, SpellDb, SpellResolver};
use norrlog_core::task::{TaskDef, TaskReport, TaskTracker};
use norrlog_core::tells::{TellReport, TellTracker};
use norrlog_core::tradeskill::TradeskillReport;
use norrlog_core::{Event, LogEntry, Parser, SpellbookChangeKind};
use serde::Serialize;
use std::collections::VecDeque;
use std::path::Path;

pub use norrlog_api::{AbilityGroup, EncounterSummary, GroupedAbility, MeterRow, TickSeries};

/// A charm that failed to take, for the resist overlay.
#[derive(Debug, Clone, Serialize)]
pub struct CharmFailure {
    pub at: i64,
    pub target: String,
    /// One of [`CHARM_FAILURE_KINDS`].
    pub kind: &'static str,
    pub spell: String,
}

/// What a [`CharmFailure`] can be.
pub const CHARM_FAILURE_KINDS: [&str; 3] = ["resisted", "immune", "unaffected"];

/// Read back from a checkpoint with `kind` owned, then matched to
/// [`CHARM_FAILURE_KINDS`] (an unknown kind is an error): a derived
/// `Deserialize` would tie a `&'static str` to the deserializer's lifetime.
impl<'de> serde::Deserialize<'de> for CharmFailure {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Read {
            at: i64,
            target: String,
            kind: String,
            spell: String,
        }
        let r = Read::deserialize(d)?;
        Ok(CharmFailure {
            at: r.at,
            target: r.target,
            kind: norrlog_core::statics::known_or_err(&r.kind, &CHARM_FAILURE_KINDS)?,
            spell: r.spell,
        })
    }
}

/// What the charm overlay shows.
#[derive(Debug, Clone, Serialize)]
pub struct CharmReport {
    /// Most recent failures first.
    pub failures: Vec<CharmFailure>,
    /// Creatures charmed right now.
    pub charmed: Vec<String>,
    /// Charm uptime for the fight in progress, 0.0–1.0.
    pub uptime: f64,
    pub breaks: u32,
    /// Failures within the last minute, for an at-a-glance "it is not landing".
    pub recent_failures: usize,
}

/// An active buff with its remaining time.
#[derive(Debug, Clone, Serialize)]
pub struct BuffInfo {
    pub spell_id: u32,
    pub name: String,
    pub remaining: Option<i64>,
    pub total: Option<i64>,
    /// Seconds past its listed duration, for a buff kept on by the game's
    /// overrun allowance (`Profile::buff_overrun`); `remaining` is then 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overrun: Option<i64>,
    /// How sure we are this is the right spell; the UI dims low values because
    /// landing text alone is ambiguous.
    pub confidence: f32,
    /// Lasts until you zone; shown as permanent rather than counted down.
    pub permanent: bool,
    /// Self-sustaining aura (a passively recast bard song), rather than a
    /// timed buff. Reported separately so pulsing songs do not bury real timers.
    pub is_aura: bool,
    /// A user-declared classification: "aura", "permanent", or absent.
    pub mark: Option<String>,
    /// What the effect does — "heal", "buff", "cure", "damage", ... — so the
    /// UI can colour by function rather than by guessing from the name.
    pub category: String,
    /// Times this effect has re-landed. High counts are what identify an aura.
    pub refreshes: u32,
    /// False for detrimental effects, which are listed as debuffs.
    pub beneficial: bool,
}

pub use norrlog_api::{ClassInfo, ExperienceReport, LootDetail, LootSource, LootTally, Totals};

/// An item seen on a corpse and deliberately not taken.
///
/// No quantity: the client does not say how many were lying there, only that
/// the item was. Counting one would be inventing a number, and a stack left
/// behind is one sighting either way.
#[derive(serde::Deserialize, Debug, Clone, Serialize)]
pub struct LeftRecord {
    pub timestamp: i64,
    pub item: String,
    /// The corpse it was left on. Always named — the line has nowhere else to
    /// put it — but kept optional to match [`LootRecord`](norrlog_core::encounter::LootRecord).
    pub source: Option<String>,
}

/// An item you picked up recently and probably still have.
///
/// Built by [`Engine::recent_pickups`], which documents why "probably" is the
/// strongest word available here.
#[derive(Debug, Clone, Serialize)]
pub struct RecentPickup {
    /// The name as the client wrote it, ungraded by construction.
    pub item: String,
    /// When it was last picked up, in the log's clock.
    pub at: i64,
    /// How many arrived inside the window.
    pub count: u64,
    /// The most recent corpse it came off, when the log named one.
    pub source: Option<String>,
    /// Whether it is still in your bags.
    ///
    /// Not a filter, a label. Something auto-sold on pickup is gone from your
    /// inventory but the client still writes a clickable item link into chat
    /// for it, and that link opens the same tooltip — so it can be
    /// photographed, just from a different place. The panel says which.
    pub held: bool,
    /// Where you were standing when the most recent copy arrived.
    ///
    /// The parsed place name, so it can be compared against the zones the item
    /// site lists for the item. `None` when the log cannot say — see
    /// [`Engine::zone_at`] — and a missing zone makes no claim either way.
    pub zone: Option<String>,
}

/// One row of an incoming-damage breakdown.
#[derive(Debug, Clone, Serialize)]
pub struct IncomingRow {
    pub name: String,
    pub total: u64,
    pub hits: u64,
    pub max: u64,
    pub avg: f64,
    pub share: f64,
}

/// What has been hitting you, and how.
#[derive(Debug, Clone, Default, Serialize)]
pub struct IncomingReport {
    pub total: u64,
    /// Melee, spell, dot, damage shield.
    pub by_kind: Vec<IncomingRow>,
    /// Which attack or spell.
    pub by_ability: Vec<IncomingRow>,
    /// Which creature.
    pub by_source: Vec<IncomingRow>,
    pub hits_taken: u64,
    pub attacks_missed: u64,
    pub attacks_avoided: u64,
    /// Share of attacks against you that failed to land.
    pub avoidance_rate: f64,
    pub deaths: u64,
    /// Largest single hit you have taken, and what caused it.
    pub biggest_hit: u64,
    pub biggest_hit_from: Option<String>,
    /// Encounters the figures cover; `None` means every encounter.
    pub encounter_id: Option<u64>,
}

/// Live experience summary carried in every snapshot.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ExpSummary {
    /// Progress through the level: what the player last read off their bar
    /// plus what the log added since, when they have set it for this level;
    /// otherwise what the log adds up to on its own.
    pub percent: f64,
    /// What the log adds up to on its own. It falls short of the bar
    /// wherever the log did not see the experience (a level begun before
    /// the log, a gain it does not print).
    pub counted_percent: f64,
    /// Whether `percent` starts from a figure the player set.
    pub calibrated: bool,
    pub kills: u32,
    /// Kills still to go at this level's experience per kill, rounded up;
    /// `None` before the level has a kill to go by.
    pub kills_to_next_level: Option<u32>,
    pub rate_per_hour: f64,
    pub seconds_to_next_level: Option<i64>,
    pub aa_earned: u32,
    pub aa_unspent: u32,
    /// Lifetime points spent. Shown rather than earned, because spent and
    /// unspent are the pair the character sheet shows and so the pair the
    /// player can check at a glance.
    pub aa_spent: u32,
    pub aa_per_hour: f64,
    /// Doubled awards remaining from experience potions.
    pub aa_potion_charges: u32,
    pub aa_potion_active: bool,
}

/// What a flush writes of the engine's history: boss kills, encounters,
/// levels, and AA purchases as (ability, rank, cost, when).
pub type HistoryRows = (
    Vec<crate::stored::StoredKill>,
    Vec<crate::stored::StoredEncounter>,
    Vec<crate::stored::StoredLevel>,
    Vec<(String, u32, u32, i64)>,
);

/// The experience bar as the player read it: `stated` percent on `level`,
/// when the log had counted `counted` of that level. The log never prints
/// the bar, only gains, so a level begun before the log, or a gain it does
/// not print, leaves the count short; this is the correction.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct XpBar {
    pub level: u32,
    pub stated: f64,
    pub counted: f64,
}

/// Everything the UI needs, as of the last processed line.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Snapshot {
    pub player: String,
    /// The character's effective level — the lowest class in the loadout,
    /// which is what `/who` reports. The last level-up message is no use here:
    /// it names no class, so after a swap it keeps reporting the level of the
    /// class that left.
    pub level: u32,
    /// The game's level cap, for the overlay's capped readout.
    pub level_cap: u32,
    /// The class earning experience, when it can be pinned down.
    pub levelling: Option<String>,
    pub zone: Option<String>,
    /// The place, with the instance mode and tier stripped off.
    ///
    /// `zone` is what the client wrote — "The Permafrost Caverns - Solo" — and
    /// that string is three facts in one, which is why [`Zone::parse`] exists.
    /// Everything filed by place uses the parsed name, so a consumer matching
    /// "where am I" against a list of zones has to compare against this one:
    /// the raw label matches nothing while you are inside an instance, which
    /// is most of the time.
    ///
    /// Carried rather than derived by the caller because the grammar has one
    /// implementation and it is the parser's. A second reading of it in the
    /// window would be a second thing to keep in step with the client's
    /// habits, and it would be wrong in exactly the cases the doc comment on
    /// [`Zone::parse`] spends forty lines on.
    ///
    /// [`Zone::parse`]: norrlog_core::zone::Zone::parse
    #[serde(default)]
    pub zone_place: Option<String>,
    pub classes: Vec<ClassInfo>,
    /// The fight in progress, if any.
    pub current: Option<EncounterSummary>,
    /// Completed fights, newest first.
    pub recent: Vec<EncounterSummary>,
    /// Motes looted this session, biggest tier last, with the total.
    ///
    /// Carried on the snapshot rather than fetched: the overlay renders from
    /// this and nothing else, and a second poll loop for one panel would be a
    /// second thing to keep in step. Kept as a running tally so the cost is a
    /// map bump per looted line rather than a walk of every item on every
    /// snapshot.
    #[serde(default)]
    pub session_motes: Vec<(String, u64)>,
    #[serde(default)]
    pub session_motes_total: u64,
    /// Seconds the current sitting has been going, so a per-hour figure can be
    /// worked out without a second request. Measured against the log's own
    /// clock — the wall clock is a timezone away from it.
    #[serde(default)]
    pub session_seconds: i64,
    pub buffs: Vec<BuffInfo>,
    /// Passively recast songs. Bards run up to five at once.
    pub auras: Vec<BuffInfo>,
    /// Detrimental effects currently on you.
    pub debuffs: Vec<BuffInfo>,
    /// Your spells running on others: heals over time, dots, slows.
    #[serde(default)]
    pub on_others: Vec<norrlog_core::on_others::OnOther>,
    /// Your newest hits, damage taken and heals, for the overlays' floating
    /// combat text. Live lines only: the initial read adds none.
    #[serde(default)]
    pub combat_text: Vec<norrlog_core::combat_text::CombatText>,
    /// The highest combat-text sequence issued, so a client that connects
    /// mid-fight starts from here rather than replaying what is listed.
    #[serde(default)]
    pub combat_seq: u64,
    /// Progress through the current level, and the rate it is moving at.
    pub exp: ExpSummary,
    pub totals: Totals,
    /// Log timestamp of the most recent line processed.
    pub log_time: i64,
    /// True once the initial backlog has been read and we are following live.
    pub live: bool,
    /// The chosen log does not exist yet. Normal before `/log on`; the
    /// daemon waits for it rather than reading nothing for ever.
    pub log_missing: bool,
    /// Alerts that recently went off, oldest first.
    ///
    /// Carried on the snapshot rather than pushed on their own channel so a
    /// client that missed a frame still catches up: play everything newer than
    /// the sequence you last played, then remember `alert_seq`.
    pub alerts: Vec<AlertFire>,
    /// The highest alert sequence issued so far. A client records this on its
    /// first snapshot without playing anything, so connecting mid-session does
    /// not replay the last few minutes at you.
    pub alert_seq: u64,
    /// The class module for the character's class, when it has one and it
    /// is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class_panel: Option<norrlog_api::ClassPanel>,
}

/// How many past fires ride along on each snapshot.
///
/// Only has to cover the gap between two publishes, which is a poll interval.
const SNAPSHOT_ALERTS: u64 = 20;

/// Window for the "AA per hour" figure.
///
/// Wider than the experience window: points arrive as whole units and far less
/// often, so a short window reads zero most of the time.
/// How long a charm failure stays on the overlay.
/// Fallback session boundary, used only until a logon is seen.
///
/// The client announces each logon outright, which is what normally starts a
/// session. This covers the case where the log begins part-way through one —
/// there is no marker to find behind us, and treating the whole file as a
/// single session would be worse than guessing from its quiet stretches.
const SESSION_GAP_SECONDS: i64 = 30 * 60;

const CHARM_FAILURE_WINDOW: i64 = 300;
/// Hard cap on retained failures, so a pathological fight cannot grow the list
/// without bound.
const CHARM_FAILURE_MAX: usize = 50;

const AA_RATE_WINDOW: i64 = 2 * 3600;

/// Rank a mote tier, so the panel reads in the order they are earned.
///
/// Unknown adjectives sort last rather than first: a tier nobody has taught
/// this function about is more likely to be a new high one than a new low one.
fn mote_tier(name: &str) -> u8 {
    let n = name.to_lowercase();
    for (i, tier) in [
        "infinitesimal",
        "minor",
        "lesser",
        "intermediate",
        "greater",
        "major",
        "grand",
    ]
    .iter()
    .enumerate()
    {
        if n.contains(tier) {
            return i as u8;
        }
    }
    u8::MAX
}

/// Whether a looted item is a Mote of Potential.
///
/// Matched on the word rather than the full name because the tiers differ only
/// by their adjective — Infinitesimal, Minor, Lesser, Major — and a new one
/// would otherwise go uncounted until somebody noticed.
fn is_mote(item: &str) -> bool {
    item.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| w.eq_ignore_ascii_case("mote"))
}

/// Wall-clock seconds since the Unix epoch.
fn system_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Everything known about one item, curated and observed kept apart.
///
/// The separation is the point. A recipe comes from a reference site and is
/// true of the game; a drop, a price or a combine count comes from one
/// character's log and is true of what that character happened to see. Merging
/// them would produce a record nobody could audit later.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ItemEntry {
    pub item: String,
    /// Which game the *observations* are from. Curated recipes carry their own
    /// game tag, since a book entry may describe a game this log is not.
    pub game: norrlog_core::game::Game,
    /// The tradeskill that makes it, when known.
    pub skill: Option<String>,
    /// Curated: recipes that produce it.
    pub made_by: Vec<norrlog_core::recipe::Recipe>,
    /// Curated: products it is a component of.
    pub used_in: Vec<String>,
    /// Curated: a tool a combine hands back rather than consumes.
    pub tool: bool,
    /// Observed: creatures it was looted from.
    pub dropped_by: Vec<norrlog_core::drops::DropSighting>,
    /// Observed: the last unit price a merchant charged, in copper.
    pub merchant_copper: Option<u64>,
    /// Observed: how many were bought.
    pub bought: u64,
    /// Observed: who sold it and where — the counterpart to `dropped_by`, and
    /// the other way an item enters the world.
    pub sold_by: Vec<norrlog_core::tradeskill::VendorPrice>,
    /// Observed: combines attempted at it, and how many succeeded.
    pub combines: u64,
    pub combine_successes: u64,
    /// Observed: how many were consumed by combines.
    pub consumed: u64,
}

/// The item database this log has contributed to.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ItemDatabase {
    /// The game the observations describe. `unknown` when the install could
    /// not be identified — see [`norrlog_core::game`].
    pub game: norrlog_core::game::Game,
    /// Whose log the observations came from.
    pub character: String,
    pub items: Vec<ItemEntry>,
    /// Creatures killed and how often, as the denominator behind every
    /// sighting count. Not a drop rate: corpses you never looted are in here
    /// too, so a rate derived from it is a floor.
    pub kills: Vec<(String, u64)>,
}

/// Owns the parsing pipeline and derives snapshots from it.
/// How long a grant waits for the level-up that explains it.
///
/// In every log on file the two share a timestamp; a second of slack costs
/// nothing and covers a log written either side of a tick.
const GRANT_WINDOW: i64 = 1;

/// The user's word on what a name in the meter is.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ActorMark {
    pub role: norrlog_core::roster::Role,
    /// Whose mercenary or pet; meaningless for a player.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// A mercenary's job: "healer", "tank", "melee" or "caster".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merc_type: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Engine {
    /// Where hand-made settings are read from and saved to: buff marks,
    /// actor classes and marks, class modules, task and sky-quest
    /// definitions, questline ticks. `None` keeps them in memory only.
    /// Not part of a checkpoint: it is where this run keeps them, not
    /// something the log said.
    #[serde(skip)]
    settings_dir: Option<std::path::PathBuf>,
    parser: Parser,
    tracker: EncounterTracker,
    /// Your spells running on others, for the overlay's `others` panel.
    on_others: norrlog_core::on_others::OnOthers,
    combat_text: norrlog_core::combat_text::CombatTexts,
    /// What the player read off their experience bar, if they set it.
    xp_bar: Option<XpBar>,
    /// A level-up the bar reading applied to, and where the bar truly stood
    /// before it, until the gain that caused it arrives; see
    /// [`Engine::carry_xp_bar`].
    xp_ding: Option<(i64, f64)>,
    /// The bar reading moved on by itself (carried over a level-up) since it
    /// was last saved.
    xp_bar_moved: bool,
    resolver: SpellResolver,
    /// The last bard and shaman epic casts seen: when the next is due.
    externals: norrlog_core::class_module::ExternalCasts,
    /// Who is a player and who a mercenary, as the log shows it.
    roster: norrlog_core::roster::Roster,
    /// The user's word on what a name is, and whose: it outranks `roster`.
    /// Keyed lowercase; see [`Engine::set_actor_mark`].
    actor_marks: std::collections::BTreeMap<String, ActorMark>,
    /// The user's word on someone's class, keyed lowercase. Apart from the
    /// marks because it is a separate question: a mercenary has a class too.
    actor_classes: std::collections::BTreeMap<String, norrlog_core::class::Class>,
    /// Your abilities' timers and the songs you sang, for the class module.
    cooldowns: norrlog_core::class_module::Cooldowns,
    /// The class whose reuse timers `cooldowns` was given.
    timers_for: Option<norrlog_core::class::Class>,
    melody: norrlog_core::class_module::Melody,
    /// Every class's module, and the classes whose module the player has
    /// switched off (`class-modules.json`).
    class_modules: Vec<norrlog_core::class_module::ClassModule>,
    class_modules_off: std::collections::BTreeSet<String>,
    classes: ClassDetector,
    /// The class the buffs were gathered under, in a one-class game. A
    /// different class stated means a switch, and another class's buffs.
    buff_class: Option<norrlog_core::class::Class>,
    /// Per-class levels, which the single reported level cannot express.
    class_levels: norrlog_core::classlevel::ClassLevelTracker,
    /// Classes held at once in this game (`profile::class_slots`).
    class_slots: u8,
    exp: ExpTracker,
    /// Effects that fire on their own: weapon and buff procs, and worn item
    /// procs. Which spells are procs comes from the spell file, so this knows
    /// nothing until one is loaded.
    procs: ProcTracker,
    /// Spells the game handed over, and the ones not yet attributed.
    ///
    /// Two fields because the log states the effect before the cause: the
    /// grant lines come first and the `Welcome to level 7!` that explains them
    /// comes after, so a grant cannot be filed the moment it is read.
    grants: Vec<crate::stored::StoredGrant>,
    pending_grants: Vec<(i64, String)>,
    lockouts: LockoutTracker,
    /// Missions' replay timers.
    #[serde(default)]
    replays: norrlog_core::replay::ReplayTracker,
    /// Tasks and Sky quests, driven as an [`Observer`]: the same collector
    /// eqldb runs, so a kill is credited to a quest by one rule.
    quests: norrlog_core::collect::QuestCollector,
    aa: AaCatalog,
    /// Private conversations: never written into a checkpoint, which would
    /// be one more copy of them beside the log. After a restore,
    /// [`Engine::read_tells`] reads them back from the log itself.
    #[serde(skip)]
    tells: TellTracker,
    npcs: NpcTracker,
    /// Recent charm failures, for the resist overlay.
    charm_failures: Vec<CharmFailure>,
    /// The last charm we tried to land, so nameless failure lines can be
    /// attributed to something.
    last_charm_attempt: Option<(String, String)>,
    /// The description line awaiting its cost, so a rank keeps its text.
    aa_pending_desc: String,
    /// Whether a `Description:` has been read and its `Cost per Level:` has
    /// not. Only inside that window does an unstamped line mean anything.
    aa_description_open: bool,
    /// Driven as an [`Observer`], the same collector eqldb runs, so there is
    /// one set of tradeskill rules rather than a copy here.
    trades: norrlog_core::collect::TradeCollector,
    /// Drops and creature profiles, driven as an [`Observer`]: the same
    /// collector eqldb runs. Drops are tagged with the game they were seen
    /// in (see [`norrlog_core::game`] for why that is not optional), and it
    /// keeps the names the client has proved are people out of both.
    combat: norrlog_core::collect::CombatCollector,
    encounters: Vec<Encounter>,
    /// The fights in `encounters` that can no longer change, summed: all
    /// but the newest, which late loot and coin can still reach. Kept as
    /// each is pushed, so a snapshot adds two fights, not the whole log.
    /// See [`Engine::settle`].
    #[serde(default)]
    settled: FightSums,
    /// How many of `encounters` are in `settled`. A checkpoint from before
    /// it was kept reads as 0, and the sums are rebuilt.
    #[serde(default)]
    settled_count: usize,
    /// Coin taken from corpses, and coin from items auto-sold on pickup.
    ///
    /// Tracked here rather than only inside encounters for the same reason as
    /// loot: coin can arrive after a fight has closed. Sales are counted
    /// separately from corpse coin because they are a distinct income stream —
    /// and omitting them understated total income by more than half.
    coin_from_corpses: u64,
    coin_from_sales: u64,
    /// When the game last paid you experience that no death has claimed yet.
    ///
    /// The game prints the experience line just before the death line of
    /// every kill it credits to you, so that line is the game's own word on
    /// whose kill it was. Participation (your damage on it in the open
    /// fight) misses every kill your group, mercenary or pet finished on a
    /// creature you never touched: Dorrak, grouped with a mercenary, had 29
    /// greater spurbones paid out and 16 counted. Each line credits one
    /// death and is spent on it.
    xp_unclaimed: Option<i64>,
    /// Whether the line being read is a death that experience paid for,
    /// handed to the observers as [`Context::paid`].
    paid_death: bool,
    /// Every loot event, recorded independently of encounters.
    ///
    /// Loot must not depend on a fight being open. Corpses are looted *after*
    /// combat ends, and on a boss that can be well past the encounter's idle
    /// timeout — a real Innoruuk kill dropped an item 22 seconds after the
    /// fight closed, and it was silently discarded. Encounters still keep their
    /// own copy for per-fight display; this list is the authoritative tally.
    all_loot: Vec<norrlog_core::encounter::LootRecord>,
    /// Where you were, over time: the place name, from the moment you arrived.
    ///
    /// Loot carries no zone of its own, and the fight it belongs to is not a
    /// reliable stand-in: a chest, a ground spawn or a forage happens with no
    /// fight open at all, and those are exactly the pickups worth asking about.
    /// Kept as arrival times rather than spans because that is what the log
    /// gives — you are somewhere until the next zone line says otherwise.
    ///
    /// The parsed place name, not the client's label, so it can be compared
    /// with a list of zones from anywhere else. See [`Snapshot::zone_place`].
    /// The label rides along for what the place name drops: the instance's
    /// mode and tier.
    zone_log: Vec<(i64, String, String)>,
    /// Typed events for `/api/events`, drained after each batch. Only live
    /// lines add to it: see [`Engine::emit`].
    events: VecDeque<norrlog_api::Event>,
    /// Items seen on a corpse and left there.
    ///
    /// The counterpart to `all_loot`, and in EverQuest not a small one. The
    /// client has no auto-sell, so junk is simply not picked up: across the
    /// sample logs 36 items were left against 42 taken, and on a real evening
    /// the ratio runs further that way. A tally built only from `all_loot`
    /// therefore describes what the player fancied carrying, not what the
    /// creatures dropped.
    ///
    /// Kept per event rather than only as a count in the drop tracker so it
    /// can be scoped to a session and attributed to a zone, exactly as loot
    /// is.
    all_left: Vec<LeftRecord>,
    player: String,
    last_timestamp: i64,
    /// When the current play session began.
    session_start: i64,
    /// Motes looted since the current session began.
    session_motes: std::collections::HashMap<String, u64>,
    /// Sessions seen so far, and the seconds inside them.
    ///
    /// A rate needs a denominator, and the log's span is the wrong one: it
    /// includes every hour the game was not running. These count only the
    /// stretches the log was being written, so "per hour" means an hour of
    /// playing rather than an hour of the calendar.
    sessions: u32,
    played_seconds: i64,
    /// Whether a logon has been seen, after which gaps stop being used.
    seen_logon: bool,
    /// Difference between log time and system time, learned once we are
    /// following the file live.
    ///
    /// EverQuest writes local time with no zone, which we parse as if it were
    /// UTC. Rather than guess the machine's offset we measure it: when tailing
    /// reaches the end of the file, the newest line is approximately "now".
    clock_offset: Option<i64>,
    /// When the newest line arrived, by this machine's monotonic clock:
    /// what [`Engine::now`] counts on from, so a correction to the system
    /// clock cannot rewind or jump a live timer.
    #[serde(skip)]
    newest_arrived: Option<std::time::Instant>,
    live: bool,
    log_missing: bool,
    /// The six collectors that read this log for the *record* rather than for
    /// the screen — who was here, what considered at what, which faction a
    /// kill moved, how high a skill has reached, and where things stood.
    ///
    /// Nothing on any panel needs these. They ride this parse because the
    /// alternative is a second program opening the same file, which is how
    /// they were read until now. See [`crate::record`].
    record: crate::record::Record,
    /// The zone exactly as the client announced it.
    ///
    /// Distinct from [`Engine::zone_log`], which holds the *parsed* place
    /// name. The record's collectors were written against a
    /// [`Feed`](norrlog_core::feed::Feed), which passes the raw string
    /// through, and a marker filed under "Befallen" by one reader and
    /// "befallen" by another is two markers. Keeping the raw string is
    /// cheaper than teaching six collectors which spelling this one is.
    feed_zone: Option<String>,
    /// Alert rules and what they have fired.
    /// The rules come from config and are set after start, and what fired
    /// is live only: a checkpoint starts it afresh.
    #[serde(skip, default = "AlertBook::new")]
    alerts: AlertBook,
    /// The last lines to arrive, so the alerts view can offer "tell me when
    /// this happens" against something the player just watched scroll past.
    ///
    /// Live lines only: the backlog is hundreds of thousands of lines and none
    /// of it is what just happened. Not kept in a checkpoint: they are raw
    /// lines, tells included, and a restored engine is not live.
    #[serde(skip)]
    recent_lines: VecDeque<LogLine>,
    line_seq: u64,
}

pub use norrlog_api::LogLine;

/// The fight-by-fight part of [`Totals`], for summing encounters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
struct FightSums {
    total_damage: u64,
    damage_to_enemies: u64,
    items_looted: usize,
    kills: usize,
    your_damage: u64,
    your_healing: u64,
    your_damage_taken: u64,
    deaths: u64,
}

impl FightSums {
    fn add(&mut self, e: &Encounter, player: &str) {
        self.total_damage += e.total_damage();
        self.damage_to_enemies += e.damage_to_enemies();
        self.items_looted += e.loot.len();
        self.kills += e
            .deaths
            .iter()
            .filter(|d| d.killer.as_deref() == Some(player))
            .count();
        if let Some(you) = e.actors.get("you") {
            self.your_damage += you.damage_done;
            self.your_healing += you.healing_done;
            self.your_damage_taken += you.damage_taken;
            self.deaths += you.deaths;
        }
    }

    fn into_totals(self, t: &mut Totals) {
        t.total_damage = self.total_damage;
        t.damage_to_enemies = self.damage_to_enemies;
        t.items_looted = self.items_looted;
        t.kills = self.kills;
        t.your_damage = self.your_damage;
        t.your_healing = self.your_healing;
        t.your_damage_taken = self.your_damage_taken;
        t.deaths = self.deaths;
    }
}

/// How many recent lines are kept for the alerts view.
///
/// Combat writes tens of lines a second, so this is a few seconds of a busy
/// fight and a long while of standing still. It exists to be scrolled, not
/// searched — the log file itself is the archive.
const RECENT_LINES: usize = 400;

/// How many recent fights keep their per-event timeline.
///
/// An evening's worth of pulls, which is as far back as anyone opens a fight
/// to ask when something fired.
const TIMELINE_ENCOUNTERS: usize = 25;

impl Engine {
    /// An engine for `player`'s log, not told which game it came from: it
    /// reads with EverQuest Legends' rules (level cap, classes, what
    /// experience and buffs mean), which are wrong for a live EverQuest log.
    /// Use [`with_game`](Self::with_game) when you know: the daemon always
    /// does.
    pub fn new(player: String, spell_db: SpellDb) -> Engine {
        Engine::with_game(player, spell_db, Game::Unknown)
    }

    /// An engine that knows which game its log came from, so what it observes
    /// is recorded as being about that game rather than about EverQuest in
    /// general.
    pub fn with_game(player: String, spell_db: SpellDb, game: Game) -> Engine {
        let kinds = spell_db.creature_kinds();
        let mut e = Engine {
            parser: Parser::new(&player),
            tracker: EncounterTracker::new(&player),
            on_others: Default::default(),
            combat_text: Default::default(),
            xp_bar: None,
            xp_ding: None,
            xp_bar_moved: false,
            roster: Default::default(),
            actor_marks: Default::default(),
            actor_classes: Default::default(),
            cooldowns: Default::default(),
            timers_for: None,
            melody: Default::default(),
            class_modules: norrlog_core::class_module::all(),
            class_modules_off: Default::default(),
            externals: Default::default(),
            resolver: {
                let mut r = SpellResolver::new(spell_db, 1);
                r.set_overrun(norrlog_core::profile::profile(game).buff_overrun);
                r
            },
            classes: ClassDetector::with_slots(
                norrlog_core::profile::profile(game).class_slots.into(),
            ),
            class_slots: norrlog_core::profile::profile(game).class_slots,
            buff_class: None,
            class_levels: norrlog_core::classlevel::ClassLevelTracker::for_profile(
                &norrlog_core::profile::profile(game),
            ),
            exp: ExpTracker::new(),
            procs: ProcTracker::new(),
            grants: Vec::new(),
            pending_grants: Vec::new(),
            lockouts: LockoutTracker::new(),
            replays: Default::default(),
            quests: norrlog_core::collect::QuestCollector::with(
                TaskTracker::new(),
                SkyTracker::new(),
            ),
            aa: AaCatalog::new(),
            tells: TellTracker::new(),
            npcs: NpcTracker::new(),
            charm_failures: Vec::new(),
            last_charm_attempt: None,
            aa_pending_desc: String::new(),
            aa_description_open: false,
            trades: norrlog_core::collect::TradeCollector::new(game),
            combat: norrlog_core::collect::CombatCollector::new(&player, game)
                .with_spell_kinds(kinds),
            encounters: Vec::new(),
            settled: FightSums::default(),
            settled_count: 0,
            coin_from_corpses: 0,
            coin_from_sales: 0,
            xp_unclaimed: None,
            paid_death: false,
            all_loot: Vec::new(),
            zone_log: Vec::new(),
            events: VecDeque::new(),
            all_left: Vec::new(),
            // Hand-made state that nothing can regenerate, so it sits with the
            // buff marks in the config directory rather than beside the
            // rebuildable database. See [`Engine::with_settings_dir`].
            player,
            last_timestamp: 0,
            session_start: 0,
            session_motes: std::collections::HashMap::new(),
            sessions: 0,
            played_seconds: 0,
            seen_logon: false,
            clock_offset: None,
            newest_arrived: None,
            live: false,
            log_missing: false,
            record: crate::record::Record::new(),
            settings_dir: None,
            feed_zone: None,
            alerts: AlertBook::new(),
            recent_lines: VecDeque::new(),
            line_seq: 0,
        };
        // Reads the proc tables out of the spell file it was just given. With
        // no spell file this leaves the tracker empty, and it says so rather
        // than reporting item procs as though they were the whole story.
        let registry = ProcRegistry::from_spells(e.resolver.db());
        e.procs.set_registry(registry);
        e
    }

    /// Keep hand-made settings in `dir` (one JSON file each), loading
    /// whatever is there now. Without it they last only as long as the
    /// engine.
    pub fn with_settings_dir(mut self, dir: Option<std::path::PathBuf>) -> Self {
        self.settings_dir = dir;
        self.load_marks();
        self.load_actor_marks();
        self.load_actor_classes();
        self.load_class_modules_off();
        self.load_task_defs();
        self.load_sky_quests();
        self
    }

    /// A named file in the settings directory, if there is one.
    fn settings_file(&self, name: &str) -> Option<std::path::PathBuf> {
        self.settings_dir.as_ref().map(|d| d.join(name))
    }

    /// Save `value` as the settings file `name`, atomically: on an error the
    /// file keeps what it last held. Nothing to do without a settings
    /// directory, where settings live in memory only.
    fn write_settings<T: Serialize + ?Sized>(&self, name: &str, value: &T) -> anyhow::Result<()> {
        use anyhow::Context as _;
        let Some(path) = self.settings_file(name) else {
            return Ok(());
        };
        let json = serde_json::to_string_pretty(value)?;
        crate::settings::write_atomic(&path, json.as_bytes())
            .with_context(|| format!("saving {}", path.display()))
    }

    /// Load the spell database from the game directory, if present.
    pub fn load_spell_db(game_dir: Option<&Path>) -> SpellDb {
        let Some(dir) = game_dir else {
            return SpellDb::empty();
        };
        match SpellDb::load(&dir.join("spells_us.txt"), &dir.join("spells_us_str.txt")) {
            Ok(db) => {
                eprintln!("[norrlogd] spell database loaded: {} spells", db.len());
                db
            }
            Err(e) => {
                eprintln!("[norrlogd] no spell database ({e}); buff timers disabled");
                SpellDb::empty()
            }
        }
    }

    /// Whether the log being followed is still waiting to be created.
    pub fn set_log_missing(&mut self, missing: bool) {
        self.log_missing = missing;
    }

    /// Become `saved`, an engine read back from a checkpoint, keeping from
    /// this one (built now, with the settings loaded now) what a checkpoint
    /// leaves out: the spell database and the alert rules. As after a read
    /// of the backlog, it is not live yet, and nothing it queued while live
    /// is sent again.
    ///
    /// The checkpoint holds what was read from the log; the settings are the
    /// player's word as it stands now, so this engine's win over the
    /// checkpoint's copies, cleared ones included: buff marks, actor marks
    /// and classes, class modules, and task and Sky definitions (applied to
    /// what the checkpoint read, as an edit while running would be).
    pub fn adopt(&mut self, saved: Engine) {
        let mut fresh = std::mem::replace(self, saved);
        self.resolver.swap_db(&mut fresh.resolver);
        self.settings_dir = fresh.settings_dir;
        self.alerts = fresh.alerts;
        self.log_missing = fresh.log_missing;

        let now: std::collections::BTreeMap<String, BuffMark> =
            fresh.resolver.marks().into_iter().collect();
        for (name, _) in self.resolver.marks() {
            if !now.contains_key(&name) {
                self.resolver.set_mark(&name, None);
            }
        }
        for (name, mark) in now {
            self.resolver.set_mark(&name, Some(mark));
        }
        self.actor_marks = fresh.actor_marks;
        self.actor_classes = fresh.actor_classes;
        self.class_modules = fresh.class_modules;
        self.class_modules_off = fresh.class_modules_off;
        for def in fresh.quests.task_tracker().definitions() {
            self.quests.task_tracker_mut().define(def);
        }
        for def in fresh.quests.sky_tracker().definitions() {
            self.quests.sky_tracker_mut().define(def.clone());
        }

        // The checkpoint's sums are rebuilt rather than trusted.
        self.settled = FightSums::default();
        self.settled_count = 0;
        self.settle();

        self.events.clear();
        self.set_live(false);
    }

    /// Mark the backlog as consumed; subsequent lines are live.
    pub fn set_live(&mut self, live: bool) {
        self.live = live;
        // Alerts are about what is happening now. Arming only once the backlog
        // is consumed is what keeps startup silent.
        self.alerts.arm(live);
        if live {
            self.calibrate_clock();
        }
    }

    /// Learn the offset between log time and system time.
    ///
    /// Re-run on every line while following live, not just once. Calibrating
    /// only at startup leaves the offset stale by however long the app sat
    /// running before play began: `now()` would then resolve to earlier than
    /// the newest line, get clamped to it, and stop advancing between lines —
    /// freezing every buff timer during exactly the lulls you would check them
    /// in. Recalibrating makes `now()` equal "newest line plus real time
    /// elapsed since it arrived", which is self-correcting.
    fn calibrate_clock(&mut self) {
        if self.last_timestamp == 0 {
            return;
        }
        let offset = self.last_timestamp - system_now();
        self.clock_offset = Some(offset);
        self.newest_arrived = Some(std::time::Instant::now());
        // The player's zone, to the quarter hour: what places the server's
        // reset on this log's clock.
        let zone = Some((offset as f64 / 900.0).round() as i64 * 900);
        self.lockouts.set_utc_offset(zone);
        self.quests.task_tracker_mut().set_utc_offset(zone);
    }

    /// How far the log's clock runs ahead of this machine's, in seconds, once
    /// a live line has been seen to measure it against.
    ///
    /// The two are not the same clock and are not always the same *domain*:
    /// the client writes local wall time with no zone on it, so a log
    /// timestamp read back is out by the offset — five hours, here. Anything
    /// pairing a log line with something outside the log has to cross that,
    /// and the screenshot reader is the first thing that does: it matches a
    /// `Taking a screenshot...` against a file's mtime, and without this it
    /// looked five hours into the past and found nothing, every time.
    ///
    /// `None` until a line has arrived live, which is also when nothing has
    /// any business converting.
    pub fn clock_offset(&self) -> Option<i64> {
        self.clock_offset
    }

    /// The newest line's time, in the log's clock; 0 before any line.
    pub fn last_timestamp(&self) -> i64 {
        self.last_timestamp
    }

    /// The current zone as a place name; see `Snapshot::zone_place`.
    pub fn zone_place(&self) -> Option<String> {
        self.tracker
            .current_zone()
            .map(|z| norrlog_core::zone::Zone::parse(z).name)
            .filter(|z| !z.is_empty())
    }

    /// Current time in the log's clock domain.
    ///
    /// While following live this is the newest line's stamp plus the time
    /// since it arrived, by the monotonic clock, so buff timers keep counting
    /// down during a quiet stretch instead of freezing on the last line seen,
    /// and a correction to the system clock moves nothing.
    ///
    /// The log's own clock is followed as written: when its stamps step
    /// back (a daylight-saving change, the player's clock corrected), `now`
    /// steps back with the next line. Each line is the client's word on the
    /// time, and nothing better is known. A machine that sleeps stops the
    /// monotonic clock; the first line after waking puts `now` right again.
    pub fn now(&self) -> i64 {
        match (self.live, self.newest_arrived) {
            (true, Some(at)) => self.last_timestamp + at.elapsed().as_secs() as i64,
            _ => self.last_timestamp,
        }
    }

    /// Start a session at `at`, closing out the one before it.
    ///
    /// Called from both boundaries — the logon line the client states, and the
    /// long silence inferred when no logon has been seen — so the count and the
    /// played total cannot disagree about what a session is.
    /// Start a session at `at`: the one place a session boundary is made,
    /// so the start, the count and the session's tallies always move
    /// together.
    ///
    /// The policy: a logon line starts a session, however soon after the
    /// last one (a two-minute relog is a new session). Until the log has
    /// shown a logon it may have begun mid-session, so the first line and
    /// any silence longer than [`SESSION_GAP_SECONDS`] start one instead.
    /// After a logon, silence is idling, not a boundary. Time played is
    /// counted apart from all this; see [`Engine::played_seconds`].
    fn begin_session(&mut self, at: i64) {
        self.session_start = at;
        self.sessions += 1;
        // The panel is "this session", not "since the daemon started".
        self.session_motes.clear();
    }

    /// Seconds of play.
    ///
    /// The sum of the gaps between consecutive lines that are shorter than
    /// `SESSION_GAP_SECONDS` (30 minutes). Deliberately not derived from session starts:
    /// `session_start` stops moving once a logon line has been seen — after
    /// that the client states its own boundaries — and a log whose logons are
    /// sparse would count every night the game was closed as time played. It
    /// did: 536 hours over a 23-day log, which is 23 hours a day.
    ///
    /// Counting only the short gaps needs no notion of where a session begins,
    /// which is why it cannot drift from one.
    pub fn played_seconds(&self) -> i64 {
        self.played_seconds
    }

    /// Sessions the log covers: one per logon, and before the first logon,
    /// one per silence of over 30 minutes. Idling after a logon is not a
    /// new session.
    pub fn sessions(&self) -> u32 {
        self.sessions.max(1)
    }

    /// The spell file this binary loaded, for callers that need to place a
    /// name without going through the resolver's cast history.
    pub fn spell_db(&self) -> &norrlog_core::spell::SpellDb {
        self.resolver.db()
    }

    /// Feed one raw log line.
    /// Every line of `reader`, pushed in turn: a whole log, or what has
    /// been added to one. A byte that is not UTF-8 is replaced and its line
    /// still read, the same as the daemon's follower; a real read failure
    /// is returned. Returns the number of lines.
    pub fn push_reader(&mut self, reader: impl std::io::BufRead) -> std::io::Result<u64> {
        norrlog_core::lines::each_line(reader, |l| self.push_line(l))
    }

    /// Read the tells, and only the tells, from `reader`: the part of the
    /// log a checkpoint covered, after [`Engine::adopt`], since checkpoints
    /// leave private conversations out. Every other line is skipped
    /// unparsed, so this is quick even over a large log. Returns the number
    /// of tells.
    pub fn read_tells(&mut self, reader: impl std::io::BufRead) -> std::io::Result<u64> {
        let mut n = 0;
        norrlog_core::lines::each_line(reader, |line| {
            if !(line.contains(" tells you, '") || line.contains("] You told ")) {
                return;
            }
            if let Some(entry) = self.parser.parse_line(line) {
                if matches!(entry.event, Event::Tell { .. }) {
                    self.on_tell(&entry);
                    n += 1;
                }
            }
        })?;
        Ok(n)
    }

    fn on_tell(&mut self, entry: &LogEntry) {
        let Event::Tell { from, to, message } = &entry.event else {
            return;
        };
        // The counterpart is whichever end is not you.
        let outgoing = from.is_you();
        let other = if outgoing { to } else { from };
        self.tells.on_tell(
            entry.timestamp,
            &other.display(&self.player),
            outgoing,
            message,
        );
    }

    pub fn push_line(&mut self, line: &str) {
        let Some(entry) = self.parser.parse_line(line) else {
            self.push_continuation(line);
            return;
        };
        self.push_entry(entry);
    }

    /// A line the client wrote with no timestamp of its own.
    ///
    /// The client stamps every line it writes except one: the body of a long
    /// alternate-advancement description, which it spills across as many
    /// lines as it needs and stamps only the first. Those continuations are
    /// unparseable on their own — there is no timestamp to split off and no
    /// rule that would match the prose — so they were dropped, and every
    /// description longer than a line was silently truncated to its first.
    ///
    /// It is worth 1,985 lines across the sample logs, and on the largest of
    /// them a fifth of the file. Every one sits between a `Description:` line
    /// and the `Cost per Level:` that closes it — checked, not assumed —
    /// which is exactly the window this appends into. Outside that window
    /// there is nothing sensible to do with an unstamped line, and it is
    /// dropped as before.
    fn push_continuation(&mut self, line: &str) {
        if !self.aa_description_open {
            return;
        }
        // A blank line is a paragraph break in the middle of a description,
        // not the end of one. Kept, so the text reads as it was written.
        self.aa_pending_desc.push('\n');
        self.aa_pending_desc.push_str(line.trim_end());
    }

    /// Record a live line for the alerts view and run the line-level rules.
    fn note_line(&mut self, entry: &LogEntry) {
        if !self.live {
            return;
        }
        self.note_screenshot(entry);
        // Split the borrow: the rules need the player name to render "you"
        // into something speakable, and it lives on the same struct.
        let Engine {
            alerts,
            player,
            recent_lines,
            line_seq,
            combat_text,
            ..
        } = self;
        alerts.on_line(entry.timestamp, &entry.raw, &entry.event, player);
        combat_text.on_event(entry.timestamp, &entry.event, player);
        *line_seq += 1;
        recent_lines.push_back(LogLine {
            seq: *line_seq,
            at: entry.timestamp,
            text: norrlog_core::alert::strip_timestamp(&entry.raw).to_string(),
        });
        while recent_lines.len() > RECENT_LINES {
            recent_lines.pop_front();
        }
    }

    /// Whether the backlog has been consumed and we are following the file.
    /// Until then, alerts are disarmed and no lines are retained.
    pub fn is_live(&self) -> bool {
        self.live
    }

    /// Recent lines newer than `since`, oldest first.
    pub fn lines_since(&self, since: u64) -> Vec<LogLine> {
        self.recent_lines
            .iter()
            .filter(|l| l.seq > since)
            .cloned()
            .collect()
    }

    /// Evaluate the triggers that depend on elapsed time rather than on a line
    /// arriving.
    ///
    /// Called on every publish, including the quiet ones: a buff running out
    /// while you stand still is exactly the case a warning is for, and no log
    /// line marks it.
    pub fn tick(&mut self) {
        let now = self.now();
        // A fight that ended without a kill — the mob fled, you gated out, you
        // simply stopped — is closed by silence, and `push` can only notice
        // silence when a line finally breaks it. Standing still after a pull
        // writes nothing to the log, so the fight stayed open and stayed out
        // of the history for as long as the player kept quiet: the reason the
        // last fight took "a good minute" to appear. The tick runs regardless.
        if self.live {
            if let Some(done) = self.tracker.close_if_idle(now) {
                self.push_encounter(done);
            }
        }
        // Permanents have no meaningful countdown, and auras re-land every few
        // seconds by design — warning about either would be constant noise.
        let watched: Vec<(String, i64)> = self
            .resolver
            .active_buffs(now)
            .into_iter()
            .filter(|b| !b.permanent && !b.is_aura())
            .filter_map(|b| b.remaining(now).map(|r| (b.name.clone(), r)))
            .collect();
        self.alerts.on_buffs(now, &watched);
        // Abilities the class module times, as they come back.
        if let Some(m) = self.class_module() {
            let names: Vec<String> = m.cooldowns.iter().map(|c| c.name.clone()).collect();
            for name in self.cooldowns.newly_ready(now, &names) {
                self.alerts
                    .on_signal(now, Signal::AbilityReady { name: &name });
            }
        }
    }

    // ---- alert rules ---------------------------------------------------

    pub fn alert_rules(&self) -> &[AlertRule] {
        self.alerts.rules()
    }

    pub fn set_alert_rules(&mut self, rules: Vec<AlertRule>) {
        self.alerts.set_rules(rules);
    }

    pub fn put_alert_rule(&mut self, rule: AlertRule) {
        self.alerts.put(rule);
    }

    pub fn remove_alert_rule(&mut self, id: &str) {
        self.alerts.remove(id);
    }

    fn push_entry(&mut self, entry: LogEntry) {
        // The gap the record's collectors are given, taken before the session
        // logic below moves `last_timestamp` on. `None` on the very first
        // entry, as a feed reports it: there is nothing for it to be a gap
        // from.
        let record_gap = (self.last_timestamp > 0).then(|| entry.timestamp - self.last_timestamp);
        // A session starts at a logon, which the client states outright; see
        // the `LoggedOn` arm below. Until one has been seen the log may have
        // begun mid-session, so fall back to inferring a boundary from a long
        // silence.
        // A logon line starts its own session in the `LoggedOn` arm; one
        // that is also the first line, or follows a silence, must not start
        // two.
        if !self.seen_logon && !matches!(entry.event, Event::LoggedOn) {
            let long_gap = self.last_timestamp > 0
                && entry.timestamp - self.last_timestamp > SESSION_GAP_SECONDS;
            if long_gap || self.sessions == 0 {
                self.begin_session(entry.timestamp);
            }
        }
        // Time played. A gap longer than the threshold is the game being
        // shut (or left idle), so it is not.
        if self.last_timestamp > 0 {
            let gap = entry.timestamp - self.last_timestamp;
            if gap > 0 && gap <= SESSION_GAP_SECONDS {
                self.played_seconds += gap;
            }
        }
        self.last_timestamp = entry.timestamp;
        // Keep the log/system clock relationship current while following live;
        // see `calibrate_clock` for why once-at-startup is not enough.
        if self.live {
            self.calibrate_clock();
        }

        // Grants waiting for an explanation that is not coming.
        //
        // A grant is followed by its `Welcome to level N!` in the same second.
        // Once the clock has moved past that, no level-up is going to claim
        // them and they are filed as what they are: spells handed over
        // without a level being gained, which is what a change of invocation
        // does -- 24 at once, every spell the new classes already qualify for.
        if entry.timestamp
            > self
                .pending_grants
                .first()
                .map_or(i64::MAX, |g| g.0 + GRANT_WINDOW)
        {
            self.file_grants(entry.timestamp, 0);
        }

        // A `/alt list` dump has no end marker; it simply stops and ordinary
        // lines resume. Any non-dump line therefore closes the run so its
        // ranks can be merged.
        if !matches!(
            entry.event,
            Event::AbilityListEntry { .. }
                | Event::AbilityListDescription { .. }
                | Event::AbilityListCost { .. }
        ) {
            self.aa.on_other();
        }

        self.roster.observe(&entry.event);
        self.observe_cooldowns(&entry);

        // Someone else's cast, or a heal naming its spell, says which of the
        // spells sharing a landing message is the one that just landed.
        match &entry.event {
            Event::CastStart { source, spell, .. } if !source.is_you() => {
                self.resolver.note_cast_by_other(entry.timestamp, spell);
                self.externals
                    .on_cast(entry.timestamp, &source.display(&self.player), spell);
                // A creature's announced cast reaches the bestiary through
                // `combat`.
            }
            Event::Heal {
                spell: Some(spell), ..
            } => self.resolver.note_cast_by_other(entry.timestamp, spell),
            // "Xeker activates Thief's Sight Rk. III." names what lands next,
            // which shares its text with your own Thief's Vision.
            Event::Activated { source, ability } if !source.is_you() => {
                self.resolver.note_cast_by_other(entry.timestamp, ability)
            }
            _ => {}
        }

        // A tick of your own heal over time or dot: still running on them.
        match &entry.event {
            Event::Heal {
                source,
                target,
                spell: Some(spell),
                over_time: true,
                ..
            } if source.is_you() && !target.is_you() => {
                let who = target.display(&self.player);
                self.on_others.ticked(entry.timestamp, spell, &who, "heal");
            }
            Event::Damage {
                source,
                target,
                kind: norrlog_core::event::DamageKind::DamageOverTime,
                ability: Some(spell),
                ..
            } if source.is_you() && !target.is_you() => {
                let who = target.display(&self.player);
                self.on_others
                    .ticked(entry.timestamp, spell, &who, "damage");
            }
            _ => {}
        }

        match &entry.event {
            // A discipline or an AA is activated, not cast, but names what is
            // about to land just the same: several of a monk's discs share
            // "You adopt the balanced ways of the tiger."
            Event::Activated {
                source: norrlog_core::event::Actor::You,
                ability,
            } => {
                self.resolver.note_cast(entry.timestamp, ability);
            }
            Event::CastStart { source, spell, .. } if source.is_you() => {
                self.resolver.note_cast(entry.timestamp, spell);
                self.observe_class_spell(entry.timestamp, spell);
                // A proc is written exactly like a cast, because the client
                // considers it one. The tracker keeps only the names the spell
                // file lists as procs and ignores the rest.
                self.procs.on_cast(entry.timestamp, spell);
                // Remember the charm being sung so a nameless failure line can
                // be attributed. The target is unknown at cast time, so the
                // creature currently being fought stands in for it.
                if self.spell_is_charm(spell) {
                    let target = self
                        .tracker
                        .current()
                        .and_then(|e| {
                            e.actors
                                .values()
                                .filter(|a| a.damaged_by_you && !a.charmed_by_you)
                                .max_by_key(|a| a.damage_taken)
                                .map(|a| a.name.clone())
                        })
                        .unwrap_or_else(|| "your target".to_string());
                    self.last_charm_attempt = Some((target, spell.clone()));
                }
                // Drinking an experience potion is logged as casting it.
                if norrlog_core::experience::is_aa_potion(spell) {
                    self.exp.on_aa_potion(entry.timestamp);
                }
            }
            Event::SpellbookChange { spell, change }
                if !matches!(change, SpellbookChangeKind::Forgotten) =>
            {
                self.resolver.note_known_spell(spell);
                self.observe_class_spell(entry.timestamp, spell);
                // Memorising a spell you already own says nothing about how
                // you got it. Only a grant does.
                if matches!(change, SpellbookChangeKind::Granted) {
                    self.pending_grants.push((entry.timestamp, spell.clone()));
                }
            }
            // Tradeskill lines go to `trades`, with the record's collectors.
            Event::SkillUp { skill, .. } => self.classes.observe_skill(entry.timestamp, skill),
            Event::Chat {
                speaker,
                channel,
                message,
            } => {
                // Quest text arrives as ordinary say-channel chat; other
                // channels are player conversation and would only be noise.
                // Tasks and Sky quests read the same lines through `quests`.
                if channel.eq_ignore_ascii_case("say") || channel.eq_ignore_ascii_case("says") {
                    if speaker.is_you() {
                        self.npcs.on_your_say(entry.timestamp, message);
                    } else {
                        self.npcs.on_npc_line(
                            entry.timestamp,
                            &speaker.display(&self.player),
                            message,
                        );
                    }
                }
            }
            Event::ItemGranted { item } => self.lockouts.on_item_granted(entry.timestamp, item),
            Event::TaskAssigned { task } => {
                self.lockouts.on_task_assigned(entry.timestamp, task);
            }
            Event::TaskUpdated { task } => {
                self.lockouts.on_task_updated(entry.timestamp, task);
            }
            Event::ReplayTimer {
                task,
                remaining,
                set,
            } => {
                self.replays
                    .on_timer(entry.timestamp, task, *remaining, *set);
            }
            Event::EffectWoreOffTarget { spell, target } => {
                // Where the span actually stops. Everything else about its
                // length is the spell file's expectation; this is the log
                // saying so.
                let who = target.display(&self.player);
                self.tracker.end_effect(entry.timestamp, &who, Some(spell));
                self.on_others.wore_off(entry.timestamp, &who, spell);
                if self.fading_effect_ends_a_charm(spell) {
                    self.tracker.set_charmed(entry.timestamp, target, false);
                    // The line names a fading spell, not a charm break; only
                    // the spell database and the tracker together know it was
                    // one. So the alert cannot come from a text rule.
                    let who = target.display(&self.player);
                    self.alerts
                        .on_signal(entry.timestamp, Signal::CharmBroken { target: &who });
                }
            }
            Event::Resisted { target, spell } => {
                // Only charm resists reach the overlay. Everything resists
                // everything constantly; the whole value of the panel is that
                // it stays quiet until the thing you care about fails.
                if self.spell_is_charm(spell) {
                    self.note_charm_failure(
                        entry.timestamp,
                        &target.display(&self.player),
                        "resisted",
                        spell,
                    );
                }
            }
            Event::CharmImmune => {
                // The line names nobody, so the target is the one we were last
                // trying to charm.
                let (t, sp) = self.last_charm_attempt.clone().unwrap_or_default();
                self.note_charm_failure(entry.timestamp, &t, "immune", &sp);
            }
            Event::EffectLandedOnTarget { target, text } => {
                let who = target.display(&self.player);
                self.note_effect_landed(entry.timestamp, &who, text);
                // The line names no spell, and eleven share this text — six
                // charms, the rest mez and damage. So it counts as a charm
                // only when a charm spell of yours landed moments earlier.
                // Guessing from the text alone would hand an enemy's damage to
                // you the instant a mez broke.
                if self.landed_effect_is_your_charm(entry.timestamp, text) {
                    self.tracker.set_charmed(entry.timestamp, target, true);
                }
            }
            Event::LoggedOn => {
                self.begin_session(entry.timestamp);
                self.seen_logon = true;
                // Buff timers stood still while you were logged out.
                if let Some(gap) = record_gap {
                    self.resolver.pause(gap);
                }
            }
            Event::Tell { .. } => self.on_tell(&entry),
            Event::TradeOffer { item, quantity, .. } => {
                self.npcs.on_offer(item, *quantity);
            }
            Event::TradeComplete { npc } => {
                self.npcs.on_trade_complete(entry.timestamp, npc);
            }
            // What it says about the creature reaches the bestiary through
            // `combat`, which keeps people out of it.
            Event::Damage {
                source,
                amount,
                ability,
                ..
            } => {
                // What your own procs actually did. Only the total: an area
                // proc writes one of these per creature it caught, so counting
                // them would report its rate as many times the truth.
                if source.is_you() {
                    if let Some(a) = ability.as_deref() {
                        self.procs.on_proc_damage(a, *amount);
                    }
                }
            }
            Event::Faction {
                faction,
                adjustment: Some(adj),
            } => self.npcs.on_faction(entry.timestamp, faction, *adj),
            Event::SpellSetLoaded { name } => {
                self.classes.observe_spell_set(entry.timestamp, name);
                // An invocation swap changes what you are, so a fight either
                // side of one is two different characters' damage.
                self.tracker.note_mark(entry.timestamp, "invocation", name);
            }
            Event::AbilityListEntry { id, ability } => {
                self.aa.on_entry(*id, ability);
                self.aa_pending_desc.clear();
                self.aa_description_open = false;
            }
            Event::AbilityListDescription { text } => {
                self.aa_pending_desc = text.clone();
                self.aa_description_open = true;
            }
            Event::AbilityListCost { cost } => {
                self.aa_description_open = false;
                let desc = std::mem::take(&mut self.aa_pending_desc);
                // Trailing blank lines are the client's spacing, not the
                // description.
                self.aa.on_cost(*cost, desc.trim_end());
            }
            Event::AchievementEarned { name } => {
                // "Druid's Combat Proficiency, Level 50" is the only line that
                // states a named class's level, and the only way to learn the
                // level of a class that capped before this log began.
                self.class_levels.on_achievement(entry.timestamp, name);
            }
            // "Targeted (Player): Dorrak", like a `/who` row, proves a person;
            // `combat` keeps that set.
            Event::ChannelRoster { channels } => {
                // EverQuest joins you to your class's channel; Legends
                // characters swap classes, so there a channel may name one
                // no longer played. One-class games only.
                if self.class_slots == 1 {
                    self.classes.observe_channels(entry.timestamp, channels);
                    self.on_class_stated(entry.timestamp);
                }
            }
            Event::WhoEntry {
                level,
                classes,
                name,
                ..
            } => {
                // Every row is a person, which `combat` notes.
                if name.eq_ignore_ascii_case(&self.player) {
                    let trio = norrlog_core::class::parse_class_list(classes);
                    if !trio.is_empty() {
                        self.class_levels.on_who(entry.timestamp, *level, &trio);
                        // The game naming your own loadout beats any inference
                        // from spell set names or cast history.
                        self.classes.observe_who(entry.timestamp, &trio);
                        self.on_class_stated(entry.timestamp);
                        // After the class: a switch empties the level, and
                        // this is the line that fills it.
                        if *level > 0 {
                            self.exp.on_level_stated(entry.timestamp, *level);
                        }
                    }
                }
            }
            Event::ItemProc { item, effect } => {
                self.procs.on_item_proc(entry.timestamp, item, effect);
            }
            Event::StanceChanged { stance } => {
                // Mid-fight it is a decision worth seeing against the damage
                // either side of it.
                self.tracker.note_mark(entry.timestamp, "stance", stance);
            }
            Event::LevelUp { level } => {
                // The grants for this level were printed a moment ago, before
                // the line that says which level it is.
                self.file_grants(entry.timestamp, *level);
                self.resolver.set_level(*level);
                let before = self.xp_bar_applies().then(|| self.xp_percent());
                self.exp.on_level_up(entry.timestamp, *level);
                if let Some(before) = before {
                    self.xp_ding = Some((entry.timestamp, before));
                    // Held at the new level from zero until the gain says
                    // how far past the ding it went.
                    self.carry_xp_bar(*level, 0.);
                }
                let trio = self.current_loadout(entry.timestamp);
                self.class_levels
                    .on_level_up(entry.timestamp, *level, &trio);
            }
            Event::Experience { percent, bonus } => {
                self.xp_unclaimed = Some(entry.timestamp);
                self.exp.on_experience(entry.timestamp, *percent, *bonus);
                // The gain that caused a level-up comes a line after it, in
                // the same second. Only the bar reading knows how much of it
                // the old level still needed; the rest is the new level's.
                if let Some((at, before)) = self.xp_ding.take() {
                    if (0..=1).contains(&(entry.timestamp - at)) {
                        let level = self.exp.current_record().level.unwrap_or(0);
                        self.carry_xp_bar(level, (before + percent - 100.).max(0.));
                    }
                }
            }
            Event::CoinLoot { coin } => self.coin_from_corpses += coin.as_copper(),
            // Selling to a vendor is income just like an auto-sale.
            Event::MerchantSale { coin, .. } => self.coin_from_sales += coin.as_copper(),
            // An item you saw and did not take. It says as much about the
            // creature as one you did, and nothing at all about your
            // inventory: `combat` files it in the drop tables, and the loot
            // list keeps it here.
            Event::LootLeft {
                item,
                source: Some(norrlog_core::event::Actor::Named(npc)),
                ..
            } => {
                if !self.is_a_player(npc) {
                    self.all_left.push(LeftRecord {
                        timestamp: entry.timestamp,
                        item: item.clone(),
                        source: Some(npc.clone()),
                    });
                }
            }
            Event::Loot {
                item,
                quantity,
                source,
                disposition,
            } => {
                // Recorded here as well as inside the encounter, because loot
                // frequently arrives after the fight has closed.
                if is_mote(item) {
                    *self.session_motes.entry(item.clone()).or_insert(0) += (*quantity).max(1);
                }

                // What came off a creature's corpse reaches the drop tables
                // through `combat`.
                let (fate, destination, sold) =
                    norrlog_core::encounter::LootFate::split(disposition);
                let record = norrlog_core::encounter::LootRecord {
                    timestamp: entry.timestamp,
                    item: item.clone(),
                    quantity: *quantity,
                    source: source.as_ref().map(|s| s.display(&self.player)),
                    sold_for_copper: sold,
                    fate,
                    destination,
                };
                if let Some(c) = record.sold_for_copper {
                    self.coin_from_sales += c;
                }
                let pickup = norrlog_api::Pickup {
                    item: record.item.trim().to_string(),
                    at: record.timestamp,
                    count: record.quantity,
                    source: record.source.clone(),
                    held: matches!(
                        record.fate,
                        norrlog_core::encounter::LootFate::Kept
                            | norrlog_core::encounter::LootFate::Stored
                    ),
                    zone: self.zone_at(record.timestamp),
                };
                self.all_loot.push(record);
                self.emit(norrlog_api::Event::Pickup(pickup));
            }
            Event::AbilityPointsGained { points, unspent } => {
                self.exp
                    .on_ability_points(entry.timestamp, *points, *unspent)
            }
            Event::AbilityPointsSpent {
                ability,
                rank,
                cost,
            } => self
                .exp
                .on_ability_spent(entry.timestamp, ability, *rank, *cost),
            Event::Death { victim, killer } => {
                if !victim.is_you() {
                    self.on_others.died(&victim.display(&self.player));
                }
                // Your own death strips your buffs. The client logs no fade
                // lines for it, so this is the only chance to notice.
                if victim.is_you() {
                    self.resolver.clear_on_death();
                }
                // Everything below is about a creature you killed, so your own
                // death is not it. Without this guard the credit check passed
                // on your death — a damage shield or thorns is enough to mark
                // you as damaged by you — and you were recorded as a creature
                // you had killed. That reached npc_kills and the bestiary, and
                // worst, experience attribution, where a death was counted as
                // a kill.
                //
                // Found by comparing CombatCollector against history.db over
                // the reference log: 580 creatures matched, plus one row for
                // the player. The collector has the check in an else already.
                else {
                    // Credit is by *participation*, not the killing blow. The game
                    // attributes the final hit to whoever landed it, which for a
                    // charming class is routinely your own charmed pet:
                    //   "Innoruuk, the Prince of Hate has been slain by Innoruuk`s Chosen!"
                    //   "Lady Vox has been slain by a priest of Nagafen!"
                    // Requiring your own killing blow silently discarded those
                    // kills from both experience attribution and boss lockouts.
                    //
                    // And participation is itself only a proxy: the game pays
                    // experience on kills you never touched when a groupmate,
                    // mercenary or pet finished them, and says so on the line
                    // before. So a fresh, unclaimed experience line credits
                    // the death too. Within a second, because coin and the
                    // corpse's last words can land between the two.
                    let paid = self.xp_unclaimed.take().is_some_and(|at| {
                        (0..=norrlog_core::feed::PAID_WITHIN).contains(&(entry.timestamp - at))
                    });
                    // Tasks and Sky quests take the same verdict through
                    // `quests`, which reads it from the context.
                    self.paid_death = paid;
                    let fought_it = paid
                        || self
                            .tracker
                            .current()
                            .and_then(|e| e.actors.get(&victim.key()))
                            .is_some_and(|s| s.damaged_by_you);
                    if killer.as_ref().is_some_and(|k| k.is_you()) || fought_it {
                        let name = victim.display(&self.player);
                        self.exp.on_kill(entry.timestamp, &name);
                        // The drop tables' denominator and the bestiary's
                        // health floor follow from the same verdict in
                        // `combat`.
                        // Difficulty comes from the zone, so use the zone we were
                        // in when it died, not wherever we ended up later.
                        let was_raid_target = self.lockouts.on_kill(
                            entry.timestamp,
                            &name,
                            self.tracker.current_zone(),
                        );
                        // Only raid targets. "Something died" is every other line
                        // in the log and would make the alert worthless.
                        if was_raid_target {
                            self.alerts
                                .on_signal(entry.timestamp, Signal::BossKilled { boss: &name });
                        }
                    }
                }
            }
            Event::ZoneChange { zone } => {
                // The zone as the client wrote it, for the record's
                // collectors; see the field. Set before they are dispatched
                // below, because the line announces an arrival that has
                // already happened.
                self.feed_zone = Some(zone.clone());
                // Where you are, remembered with its arrival time, so a pickup
                // can be placed later without a fight having been open.
                let place = norrlog_core::zone::Zone::parse(zone).name;
                self.emit(norrlog_api::Event::ZoneChanged {
                    zone: (!place.is_empty()).then(|| place.clone()),
                    raw: zone.clone(),
                });
                if self.zone_log.last().map(|(_, _, l)| l.as_str()) != Some(zone.as_str()) {
                    self.zone_log.push((entry.timestamp, place, zone.clone()));
                }
                // Most buffs do not survive a zone line in practice, but rather
                // than drop them we simply let them expire naturally.
                self.resolver.expire(entry.timestamp);
                self.exp.on_zone(entry.timestamp, zone);
                self.npcs.on_zone(zone);
            }
            // A handful of landing phrases are recognised as emotes — a dot
            // landing writes "a pledge familiar staggers." — so they never
            // reach the `Unknown` arm below where the rest are read.
            Event::Emote { actor, text } => {
                let who = actor.display(&self.player);
                let phrase = format!(" {text}.");
                self.note_effect_landed(entry.timestamp, &who, &phrase);
            }
            Event::Unknown => {
                // Effect flavour text is only recognisable via the spell
                // database, so it arrives here rather than as a typed event.
                let body = entry
                    .raw
                    .split_once("] ")
                    .map(|(_, b)| b)
                    .unwrap_or(&entry.raw);
                // Fade first, but only when it would end something actually
                // active. Many strings are both a landing and a wear-off
                // message, and reading a buff's expiry as a debuff landing
                // conjures effects the player never had.
                if self.resolver.is_fade_of_active(body) {
                    self.resolver.resolve_fade(entry.timestamp, body);
                } else if self.resolver.db().is_landing_text(body) {
                    self.resolver.resolve_landing(entry.timestamp, body);
                } else if self.resolver.db().is_fade_text(body) {
                    self.resolver.resolve_fade(entry.timestamp, body);
                } else {
                    // A spell landing on somebody else. Tried last, after
                    // every reading that concerns you: the strings overlap,
                    // and a buff of your own expiring must not be read as
                    // something taking hold on a creature.
                    //
                    // A charm is told apart the way the typed `'s eyes glaze
                    // over` case is: the text names no spell and several
                    // share each string, so it is a charm only when a charm
                    // of yours landed moments before. From the eqparser fork
                    // (1a3e47c), which until then could only see that one text.
                    let charmed = self
                        .resolver
                        .db()
                        .split_landing_on_other(body)
                        .filter(|(_, ids)| self.charm_among(entry.timestamp, ids))
                        .map(|(target, _)| norrlog_core::event::Actor::parse(target));
                    if let Some(target) = charmed {
                        self.tracker.set_charmed(entry.timestamp, &target, true);
                    }
                    // A slow deals no damage, so nothing about it ever reached
                    // the timeline; this is where it gets there.
                    self.note_effect_on_target(entry.timestamp, body);
                }
            }
            // A few spells land with a line shaped like a notice: a monk's
            // "You have entered the Drunken Monkey stance adequately." is
            // read as one so that it does not end the fight as a zone would,
            // and is still the stance taking hold.
            Event::System { text } => {
                if self.resolver.is_fade_of_active(text) {
                    self.resolver.resolve_fade(entry.timestamp, text);
                } else if self.resolver.db().is_landing_text(text) {
                    self.resolver.resolve_landing(entry.timestamp, text);
                }
            }
            _ => {}
        }

        // The record's collectors, on exactly the terms a feed gives them: the
        // zone as announced, and the fight as it stood *before* this line is
        // pushed. Before the push matters — a death is judged against the
        // encounter that was open when it was written, and pushing first
        // closes the fight and turns "did you fight this" into no.
        {
            let game = self.combat.drop_tracker().game();
            let Engine {
                record,
                trades,
                quests,
                combat,
                tracker,
                player,
                feed_zone,
                paid_death,
                ..
            } = self;
            let cx = Context {
                player,
                game,
                zone: feed_zone.as_deref(),
                gap: record_gap,
                encounter: tracker.current(),
                paid: std::mem::take(paid_death),
            };
            record.on_entry(&entry, &cx);
            trades.on_entry(&entry, &cx);
            quests.on_entry(&entry, &cx);
            combat.on_entry(&entry, &cx);
        }

        if let Some(done) = self.tracker.push(&entry) {
            // A fresh context, for the same reason the feed builds one: the
            // borrow above held the encounter that has just closed, and what
            // an observer wants here is the state the next line is read
            // against.
            {
                let game = self.combat.drop_tracker().game();
                let Engine {
                    record,
                    tracker,
                    player,
                    feed_zone,
                    ..
                } = self;
                let cx = Context {
                    player,
                    game,
                    zone: feed_zone.as_deref(),
                    gap: record_gap,
                    encounter: tracker.current(),
                    paid: false,
                };
                record.on_encounter_end(&done, &cx);
            }
            self.push_encounter(done);
        }

        // Loot picked up after its fight closed. This runs *after* the tracker
        // sees the line, because the tracker closes a stale encounter lazily on
        // the next event — checking beforehand would still see it as open and
        // the loot would be lost from the per-fight view.
        if matches!(entry.event, Event::Loot { .. }) && self.tracker.current().is_none() {
            if let Some(rec) = self.all_loot.last().cloned() {
                if let Some(last) = self.encounters.last_mut() {
                    let within_grace =
                        rec.timestamp - last.end <= norrlog_core::encounter::LOOT_GRACE_SECONDS;
                    let already = last
                        .loot
                        .iter()
                        .any(|l| l.timestamp == rec.timestamp && l.item == rec.item);
                    if within_grace && !already {
                        last.loot.push(rec);
                    }
                }
            }
        }

        // Coin picked up after its fight closed, on the same grace as the loot
        // above. This used to be a rare case, because a fight stayed open long
        // after its last corpse hit the floor; now that the killing blow ends
        // it, the coin off that corpse nearly always arrives to a closed
        // encounter, and the tracker's own arm would silently drop it.
        if let Event::CoinLoot { coin } = &entry.event {
            if self.tracker.current().is_none() {
                if let Some(last) = self.encounters.last_mut() {
                    if entry.timestamp - last.end <= norrlog_core::encounter::LOOT_GRACE_SECONDS {
                        last.coin_copper += coin.as_copper();
                    }
                }
            }
        }

        // Alerts see the line *after* the trackers have digested it, so a rule
        // and the panels can never disagree about whether something happened.
        // Conclusions no single line states — a charm coming loose, a raid
        // target dying — are raised as signals from the arms above.
        self.note_line(&entry);
    }

    /// Release the per-event timeline of all but the most recent fights.
    ///
    /// Every encounter in the log stays in memory, and a full log holds
    /// thousands of them. Their summaries are small; a per-event list is not.
    /// The fights whose timeline anyone opens are the recent ones, so older
    /// fights keep their totals and give up their detail — and say so, rather
    /// than presenting an empty timeline as a quiet fight.
    /// File a finished fight. The one before it can no longer change, so
    /// it joins the settled sums.
    fn push_encounter(&mut self, done: Encounter) {
        self.encounters.push(done);
        self.settle();
        self.trim_timelines();
    }

    /// Bring [`Self::settled`] up to all but the newest fight, rebuilding
    /// it when it does not describe a prefix of `encounters` (a checkpoint
    /// written before it was kept).
    fn settle(&mut self) {
        let upto = self.encounters.len().saturating_sub(1);
        if self.settled_count > upto {
            self.settled = FightSums::default();
            self.settled_count = 0;
        }
        for e in &self.encounters[self.settled_count..upto] {
            self.settled.add(e, &self.player);
        }
        self.settled_count = upto;
    }

    fn trim_timelines(&mut self) {
        if self.encounters.len() <= TIMELINE_ENCOUNTERS {
            return;
        }
        let cut = self.encounters.len() - TIMELINE_ENCOUNTERS;
        for e in &mut self.encounters[..cut] {
            if e.timeline_retained {
                e.timeline = Vec::new();
                e.timeline_retained = false;
            }
        }
    }

    /// File every grant still waiting, against the level that explains them.
    ///
    /// `level` is 0 when nothing does. That is not a missing value to be
    /// filled in later: a spell granted on a change of invocation was granted
    /// because the character already met its requirement, so the level it
    /// arrived at says nothing about the level it is given at. Recording a 0
    /// keeps the two cases apart; guessing would merge them.
    fn file_grants(&mut self, _now: i64, level: u32) {
        for (at, spell) in std::mem::take(&mut self.pending_grants) {
            let build = self.build_label(at);
            self.grants.push(crate::stored::StoredGrant {
                spell,
                level,
                at,
                build,
            });
        }
    }

    /// Every grant read so far, with the still-unexplained ones filed as
    /// having no level. Called at a flush, where waiting longer is not an
    /// option: the log may simply end here.
    pub fn grants_to_persist(&self) -> Vec<crate::stored::StoredGrant> {
        let mut out = self.grants.clone();
        for (at, spell) in &self.pending_grants {
            out.push(crate::stored::StoredGrant {
                spell: spell.clone(),
                level: 0,
                at: *at,
                build: self.build_label(*at),
            });
        }
        out
    }

    /// In a one-class game, a different class stated is a switch: the buffs
    /// gathered so far belong to the other class, and the client drops them
    /// without a fade line. Five-day combat stances from a Warrior session
    /// otherwise sat on a Shaman's buff list.
    fn on_class_stated(&mut self, at: i64) {
        let Some(now) = self.classes.stated_class(at) else {
            return;
        };
        if self.buff_class.is_some_and(|was| was != now) {
            self.resolver.clear_buffs();
            // A persona has its own level; the last one's progress is not
            // this one's.
            self.exp.on_class_switch(at);
        }
        self.buff_class = Some(now);
    }

    fn observe_class_spell(&mut self, timestamp: i64, spell: &str) {
        if let Some(levels) = self.resolver.db().class_levels_for_name(spell) {
            self.classes.observe_spell(timestamp, spell, &levels);
        }
    }

    /// Every fight that has ended, oldest first.
    pub fn encounters(&self) -> &[Encounter] {
        &self.encounters
    }

    /// The fight still going, if there is one. A fight ends on a kill, or on
    /// a quiet spell that the next line (or [`tick`](Self::tick), while live)
    /// notices, so at the end of a finished log the last fight is usually
    /// still here.
    pub fn current_encounter(&self) -> Option<&Encounter> {
        self.tracker.current()
    }

    /// Declare how an effect should be classified, and persist it.
    ///
    /// Held by the daemon rather than the GUI so the overlay — which has no
    /// access to GUI config — classifies identically.
    ///
    /// The change applies at once. An error means it could not be saved: it
    /// holds until the engine is dropped, and the file keeps what it last
    /// held.
    pub fn set_buff_mark(&mut self, name: &str, mark: Option<BuffMark>) -> anyhow::Result<()> {
        self.resolver.set_mark(name, mark);
        self.save_marks()
    }

    pub fn buff_marks(&self) -> Vec<(String, BuffMark)> {
        self.resolver.marks()
    }

    /// Where declarations are stored between runs.
    fn marks_path(&self) -> Option<std::path::PathBuf> {
        // Hand-made state, not derived: this is a correction nothing can
        // regenerate, so it goes to the config directory rather than beside
        // the rebuildable database. See [`Engine::with_settings_dir`].
        self.settings_file("buff-marks.json")
    }

    fn save_marks(&self) -> anyhow::Result<()> {
        let map: std::collections::BTreeMap<String, BuffMark> =
            self.resolver.marks().into_iter().collect();
        self.write_settings("buff-marks.json", &map)
    }

    fn load_marks(&mut self) {
        let Some(path) = self.marks_path() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(map) = serde_json::from_str::<std::collections::BTreeMap<String, BuffMark>>(&text)
        else {
            eprintln!("[norrlogd] buff-marks.json is unreadable; ignoring it");
            return;
        };
        for (name, mark) in map {
            self.resolver.set_mark(&name, Some(mark));
        }
    }

    // -- Actor marks --------------------------------------------------------

    /// Say what `name` is, and whose: "player", "mercenary" or "pet", with
    /// the owner for the last two. `None` takes the mark back, and the log's
    /// own evidence applies again. Saved at once, and applied to every fight,
    /// past ones included, since the meter reads it when it is built.    ///
    /// The change applies at once. An error means it could not be saved: it
    /// holds until the engine is dropped, and the file keeps what it last
    /// held.
    pub fn set_actor_mark(&mut self, name: &str, mark: Option<ActorMark>) -> anyhow::Result<()> {
        let key = name.trim().to_lowercase();
        if key.is_empty() {
            return Ok(());
        }
        match mark {
            Some(m) => {
                self.actor_marks.insert(key, m);
            }
            None => {
                self.actor_marks.remove(&key);
            }
        }
        self.save_actor_marks()
    }

    /// Say what class `name` is, or take it back with `None`. Saved at once
    /// and applied to every fight, as the marks are.
    ///
    /// The change applies at once. An error means it could not be saved: it
    /// holds until the engine is dropped, and the file keeps what it last
    /// held.
    pub fn set_actor_class(
        &mut self,
        name: &str,
        class: Option<norrlog_core::class::Class>,
    ) -> anyhow::Result<()> {
        let key = name.trim().to_lowercase();
        if key.is_empty() {
            return Ok(());
        }
        match class {
            Some(c) => {
                self.actor_classes.insert(key, c);
            }
            None => {
                self.actor_classes.remove(&key);
            }
        }
        let named: std::collections::BTreeMap<&str, &str> = self
            .actor_classes
            .iter()
            .map(|(k, c)| (k.as_str(), c.name()))
            .collect();
        self.write_settings("actor-classes.json", &named)
    }

    fn load_actor_classes(&mut self) {
        let Some(text) = self
            .settings_file("actor-classes.json")
            .and_then(|p| std::fs::read_to_string(p).ok())
        else {
            return;
        };
        match serde_json::from_str::<std::collections::BTreeMap<String, String>>(&text) {
            Ok(map) => {
                self.actor_classes = map
                    .into_iter()
                    .filter_map(|(k, c)| Some((k, norrlog_core::class::parse_class_name(&c)?)))
                    .collect();
            }
            Err(_) => eprintln!("[norrlogd] actor-classes.json is unreadable; ignoring it"),
        }
    }

    /// The class to show for a meter row: yours as the log says it, anyone
    /// else's as you marked it.
    fn class_of(&self, key: &str, name: &str) -> Option<String> {
        let class = if key == "you" {
            self.active_class()
        } else {
            self.actor_classes.get(&name.to_lowercase()).copied()
        };
        class.map(|c| c.name().to_string())
    }

    pub fn actor_marks(&self) -> Vec<(String, ActorMark)> {
        self.actor_marks
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// What `name` is: the user's mark, else what the log showed.
    pub fn actor_role(&self, name: &str) -> (Option<norrlog_core::roster::Role>, Option<String>) {
        match self.actor_marks.get(&name.to_lowercase()) {
            Some(m) => (Some(m.role), m.owner.clone()),
            None => (self.roster.role(name), None),
        }
    }

    fn actor_marks_path(&self) -> Option<std::path::PathBuf> {
        // Hand-made, like the buff marks: a correction nothing regenerates.
        self.settings_file("actor-marks.json")
    }

    fn save_actor_marks(&self) -> anyhow::Result<()> {
        self.write_settings("actor-marks.json", &self.actor_marks)
    }

    fn load_actor_marks(&mut self) {
        let Some(path) = self.actor_marks_path() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        match serde_json::from_str(&text) {
            Ok(map) => self.actor_marks = map,
            Err(_) => eprintln!("[norrlogd] actor-marks.json is unreadable; ignoring it"),
        }
    }

    // -- Class modules ------------------------------------------------------

    /// Feed the ability timers and the melody.
    fn observe_cooldowns(&mut self, entry: &LogEntry) {
        let at = entry.timestamp;
        let class = self.active_class();
        if class != self.timers_for {
            self.timers_for = class;
            let timers = class.map(|c| self.class_timers(c)).unwrap_or_default();
            self.cooldowns.set_timers(timers);
        }
        match &entry.event {
            Event::Activated {
                source: norrlog_core::event::Actor::You,
                ability,
            } => {
                let recast = self.spell_recast(ability);
                self.cooldowns.used(at, ability, recast);
            }
            Event::CastStart {
                source,
                spell,
                singing,
            } if source.is_you() => {
                let recast = self.spell_recast(spell);
                self.cooldowns.used(at, spell, recast);
                // A song with a recast of its own (Lyrical Prankster) is timed
                // with the abilities, not sung in the melody.
                if *singing && recast.is_none() {
                    let duration = self.spell_duration(spell);
                    self.melody.sang(at, spell, duration);
                }
            }
            Event::AbilityCooldown { ability, remaining } => {
                self.cooldowns
                    .reported(at, ability, i64::try_from(*remaining).unwrap_or(i64::MAX));
            }
            _ => {}
        }
    }

    /// The reuse timer of every ability `class` has, from the spell file, by
    /// ability name without its rank. Where one name sits on two timers
    /// (NPC spells share player names), the class's own highest-level one.
    fn class_timers(
        &self,
        class: norrlog_core::class::Class,
    ) -> std::collections::HashMap<String, u32> {
        let mut best: std::collections::HashMap<String, (u8, u32)> =
            std::collections::HashMap::new();
        for s in self.resolver.db().all() {
            let level = s.class_levels[class.index()];
            if s.timer == 0 || level == norrlog_core::class::CLASS_CANNOT_CAST {
                continue;
            }
            let k = norrlog_core::class_module::ability_key(&s.name);
            match best.get(&k) {
                Some(&(l, _)) if l >= level => {}
                _ => {
                    best.insert(k, (level, s.timer));
                }
            }
        }
        best.into_iter().map(|(k, (_, t))| (k, t)).collect()
    }

    /// The spells called `name`, by its full name and failing that without
    /// its rank.
    fn spells_named(&self, name: &str) -> Vec<&norrlog_core::spell::Spell> {
        let db = self.resolver.db();
        let mut ids = db.candidates_for_name(name);
        if ids.is_empty() {
            ids = db.candidates_for_name(norrlog_core::spell::base_spell_name(name));
        }
        ids.iter().filter_map(|id| db.get(*id)).collect()
    }

    /// A spell's recast in seconds, when the spell file gives one. An AA's
    /// spell gives 0; the tracker learns those.
    fn spell_recast(&self, name: &str) -> Option<i64> {
        self.spells_named(name)
            .iter()
            .map(|s| i64::from(s.recast_ms / 1000))
            .max()
            .filter(|&r| r > 0)
    }

    fn spell_duration(&self, name: &str) -> Option<i64> {
        let level = self.resolver.level();
        self.spells_named(name)
            .iter()
            .map(|s| s.duration_seconds(level))
            .max()
            .filter(|&d| d > 0)
    }

    /// The class the character is playing: what it last stated, failing
    /// that the strongest evidence.
    fn active_class(&self) -> Option<norrlog_core::class::Class> {
        let now = self.now();
        self.classes.stated_class(now).or_else(|| {
            self.classes
                .current_trio(now, 24 * 3600)
                .into_iter()
                .next()
                .map(|c| c.class)
        })
    }

    /// The module for the class being played, unless it is switched off.
    pub fn class_module(&self) -> Option<&norrlog_core::class_module::ClassModule> {
        let class = self.active_class()?;
        self.class_modules
            .iter()
            .find(|m| m.class == class)
            .filter(|m| !self.class_modules_off.contains(m.class.name()))
    }

    /// Every module, whether it is on, and whether it is the one in use.
    pub fn class_modules(&self) -> serde_json::Value {
        let active = self.active_class();
        let list: Vec<serde_json::Value> = self
            .class_modules
            .iter()
            .map(|m| {
                let mut v = serde_json::to_value(m).unwrap_or_default();
                if let Some(o) = v.as_object_mut() {
                    o.insert(
                        "enabled".into(),
                        (!self.class_modules_off.contains(m.class.name())).into(),
                    );
                    o.insert("active".into(), (active == Some(m.class)).into());
                    o.insert("class".into(), m.class.name().into());
                }
                v
            })
            .collect();
        serde_json::json!({ "modules": list })
    }

    /// Switch a class's module on or off. `Ok(false)` when no class has
    /// that name.    ///
    /// The change applies at once. An error means it could not be saved: it
    /// holds until the engine is dropped, and the file keeps what it last
    /// held.
    pub fn set_class_module(&mut self, class: &str, enabled: bool) -> anyhow::Result<bool> {
        let Some(m) = self
            .class_modules
            .iter()
            .find(|m| m.class.name().eq_ignore_ascii_case(class))
        else {
            return Ok(false);
        };
        let name = m.class.name().to_string();
        if enabled {
            self.class_modules_off.remove(&name);
        } else {
            self.class_modules_off.insert(name);
        }
        self.save_class_modules_off()?;
        Ok(true)
    }

    fn class_panel(
        &self,
        now: i64,
        buffs: &[BuffInfo],
        auras: &[BuffInfo],
    ) -> Option<norrlog_api::ClassPanel> {
        use norrlog_core::class_module::buff_matches;
        let up = |name: &str| {
            buffs
                .iter()
                .chain(auras)
                .find(|b| buff_matches(name, &b.name))
        };
        let external = self.external_timers(now, &up);
        let Some(m) = self.class_module() else {
            // No module for this class, or it is off: the epics alone, once
            // one has been seen, under the class's name.
            if external.iter().all(|x| !x.up && x.next_in.is_none()) {
                return None;
            }
            return Some(norrlog_api::ClassPanel {
                class: self
                    .active_class()
                    .map_or("From others".to_string(), |c| c.name().to_string()),
                about: "What other classes put on you.".into(),
                external,
                ..Default::default()
            });
        };
        let watched = m
            .buffs
            .iter()
            .map(|w| {
                // The first of the line that is up, named as it is.
                let (name, b) = std::iter::once(&w.name)
                    .chain(&w.also)
                    .find_map(|n| up(n).map(|b| (n, Some(b))))
                    .unwrap_or((&w.name, None));
                norrlog_api::WatchedBuff {
                    name: name.clone(),
                    buff: b.map(|b| b.name.clone()),
                    remaining: b.and_then(|b| b.remaining),
                    warn: w.warn,
                    note: w.note.clone(),
                }
            })
            .collect();
        let slots = m
            .slots
            .iter()
            .map(|s| {
                let b = s.any_of.iter().find_map(|n| up(n));
                norrlog_api::SlotState {
                    label: s.label.clone(),
                    running: b.map(|b| b.name.clone()),
                    remaining: b.and_then(|b| b.remaining),
                    empty: s.empty.clone(),
                }
            })
            .collect();
        let cooldowns = m
            .cooldowns
            .iter()
            .map(|c| norrlog_api::CooldownRow {
                state: {
                    let s = self.cooldowns.state(&c.name, now);
                    // The module's name, without the rank: shorter, and the
                    // same whichever rank the character has trained. An
                    // upgrade with a name of its own is named as used, so
                    // "Assault X" is not shown as Mayhem.
                    let upgrade = norrlog_core::class_module::ability_key(&s.name)
                        != norrlog_core::class_module::ability_key(&c.name);
                    norrlog_core::class_module::CooldownState {
                        name: if upgrade {
                            s.name.clone()
                        } else {
                            c.name.clone()
                        },
                        ..s
                    }
                },
                group: c.group.clone(),
            })
            .collect::<Vec<_>>();
        // One row per timer: two of the module's names on one timer are one
        // row, and every other timer you have used gets a row of its own.
        let mut seen = std::collections::HashSet::new();
        let mut cooldowns: Vec<norrlog_api::CooldownRow> = cooldowns
            .into_iter()
            .filter(|r| r.state.timer.is_none_or(|t| seen.insert(t)))
            .collect();
        for (timer, name) in self.cooldowns.used_timers() {
            if seen.insert(timer) {
                cooldowns.push(norrlog_api::CooldownRow {
                    state: self.cooldowns.state(&name, now),
                    group: "other".into(),
                });
            }
        }
        let panel = m.panel.clone();
        let mut out = norrlog_api::ClassPanel {
            class: m.class.name().to_string(),
            about: m.about.clone(),
            buffs: watched,
            slots,
            cooldowns,
            panel: panel.clone(),
            external,
            ..Default::default()
        };
        match panel.as_deref() {
            Some("melody") => out.melody = self.melody.state(now),
            Some("on_targets") => {
                out.on_targets = self
                    .on_others
                    .report(now)
                    .into_iter()
                    .filter(|o| o.category == "detrimental" || o.category == "damage")
                    .collect();
            }
            Some("backstab") => out.backstab = self.ability_share("backstab"),
            _ => {}
        }
        Some(out)
    }

    /// The bard and shaman epics: on you now, and when the next is due by
    /// the last caster's recast. A cast lands on the group at once, so when
    /// it was only seen landing, the landing stands in for the cast.
    fn external_timers<'a>(
        &self,
        now: i64,
        up: &impl Fn(&str) -> Option<&'a BuffInfo>,
    ) -> Vec<norrlog_api::ExternalTimer> {
        use norrlog_core::class_module::{EXTERNALS, EXTERNAL_STALE};
        EXTERNALS
            .iter()
            .map(|x| {
                let on = up(x.name);
                let landed = on.and_then(|b| Some(now - (b.total? - b.remaining?)));
                let cast = self.externals.last(x.name);
                // The landing follows its cast by the cast time; a landing
                // well after the last cast seen is someone else's click.
                let at = match (cast.map(|c| c.0), landed) {
                    (Some(c), Some(l)) if l - c <= 15 => Some(c),
                    (Some(c), Some(l)) => Some(c.max(l)),
                    (c, l) => c.or(l),
                };
                norrlog_api::ExternalTimer {
                    name: x.name.to_string(),
                    label: x.label.to_string(),
                    up: on.is_some(),
                    remaining: on.and_then(|b| b.remaining),
                    caster: cast.map(|c| c.1.to_string()),
                    next_in: at
                        .filter(|t| now - t <= EXTERNAL_STALE)
                        .map(|t| (t + x.recast - now).max(0)),
                }
            })
            .collect()
    }

    /// One ability's part of your damage in the fight going on, or failing
    /// that the last one.
    fn ability_share(&self, ability: &str) -> Option<norrlog_api::AbilityShare> {
        let (enc, live) = match self.tracker.current() {
            Some(e) => (e, true),
            None => (self.encounters.last()?, false),
        };
        let you = enc.actors.get("you")?;
        let a = you.by_ability.get(ability)?;
        Some(norrlog_api::AbilityShare {
            ability: ability.to_string(),
            damage: a.total,
            hits: a.hits,
            crits: a.crits,
            share: if you.damage_done > 0 {
                a.total as f64 / you.damage_done as f64
            } else {
                0.0
            },
            live,
            finishers: {
                let mut v: Vec<_> = a
                    .finishers
                    .iter()
                    .map(|(f, (n, d))| (f.clone(), *n, *d))
                    .collect();
                v.sort_by_key(|a| std::cmp::Reverse(a.2));
                v
            },
        })
    }

    fn class_modules_path(&self) -> Option<std::path::PathBuf> {
        self.settings_file("class-modules.json")
    }

    fn save_class_modules_off(&self) -> anyhow::Result<()> {
        self.write_settings(
            "class-modules.json",
            &serde_json::json!({ "off": self.class_modules_off }),
        )
    }

    fn load_class_modules_off(&mut self) {
        let Some(path) = self.class_modules_path() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        #[derive(serde::Deserialize)]
        struct Saved {
            #[serde(default)]
            off: std::collections::BTreeSet<String>,
        }
        match serde_json::from_str::<Saved>(&text) {
            Ok(s) => self.class_modules_off = s.off,
            Err(_) => eprintln!("[norrlogd] class-modules.json is unreadable; ignoring it"),
        }
    }

    // -- Screenshot marks ---------------------------------------------------

    /// The line the client writes when it takes a picture.
    ///
    /// Matched on the text rather than given an `Event` variant because it is
    /// not an event about the game — nothing in the world happened, and every
    /// consumer of `Event` would have to learn to ignore it. It is a fact
    /// about the *client*. It goes out as `Event::ScreenshotTaken`, which is
    /// how the eqldb collector learns there is a picture to read.
    const TOOK_A_SHOT: &'static str = "Taking a screenshot...";

    fn note_screenshot(&mut self, entry: &LogEntry) {
        // The whole line after the timestamp, not a suffix of it. A player
        // typing the phrase into say or a tell ends a line with it too, and
        // ending on it is the only thing a suffix test can tell you.
        if norrlog_core::alert::strip_timestamp(&entry.raw).trim() != Self::TOOK_A_SHOT {
            return;
        }
        if let Some(off) = self.clock_offset {
            self.emit(norrlog_api::Event::ScreenshotTaken {
                log_ts: entry.timestamp,
                local_ts: entry.timestamp - off,
            });
        }
    }

    /// How many undrained events to keep. A client that stops reading loses
    /// the oldest, as a lagging broadcast receiver does; it never holds the
    /// engine's memory hostage.
    const MOST_PENDING_EVENTS: usize = 1024;

    /// Queue an event for `/api/events` — if the engine is live.
    ///
    /// The initial parse replays the whole log, and announcing months of loot
    /// to a client that has just connected would be noise, not news. The
    /// clock offset is set by the first live line and never by a backlog one,
    /// so it is the test.
    fn emit(&mut self, e: norrlog_api::Event) {
        if self.clock_offset.is_none() {
            return;
        }
        self.events.push_back(e);
        while self.events.len() > Self::MOST_PENDING_EVENTS {
            self.events.pop_front();
        }
    }

    /// Take every event queued since this was last called.
    pub fn take_events(&mut self) -> Vec<norrlog_api::Event> {
        self.events.drain(..).collect()
    }

    /// Items picked up since `since` that you could still photograph.
    ///
    /// Two filters, each of which exists because the answer is useless
    /// without it:
    ///
    /// * **Ungraded only.** A `+1` is a different tooltip from the item it is
    ///   a roll of, so a screenshot of one is not a screenshot of the other.
    ///   Everywhere else in this program a grade is folded away as noise;
    ///   here it disqualifies the drop outright.
    /// * **Recent.** Bags fill and chat scrolls; an item looted this morning
    ///   is a guess, not a fact. The caller picks the window.
    ///
    /// # What is deliberately *not* filtered
    ///
    /// Fate. This once dropped everything auto-sold or transmuted on pickup,
    /// on the reasoning that you cannot photograph what you no longer have.
    /// That was wrong about the game: the client writes a clickable item link
    /// into chat as it sells, and the link opens the same tooltip. On a
    /// character with auto-sell running it was also almost the whole list —
    /// 111 of the 148 wanted items in one real log had only ever been sold, so
    /// the panel stayed empty through exactly the sessions it existed for.
    ///
    /// [`RecentPickup::held`] carries the distinction instead, because it
    /// changes where you point the camera rather than whether you can.
    ///
    /// One entry per item, carrying the most recent sighting.
    pub fn recent_pickups(&self, since: i64) -> Vec<RecentPickup> {
        use norrlog_core::encounter::LootFate;
        use std::collections::HashMap;
        let mut map: HashMap<String, RecentPickup> = HashMap::new();
        for l in self.all_loot.iter().filter(|l| l.timestamp >= since) {
            if norrlog_core::drops::split_grade(&l.item).1.is_some() {
                continue;
            }
            let key = norrlog_core::drops::match_key(&l.item);
            if key.is_empty() {
                continue;
            }
            let e = map.entry(key).or_insert_with(|| RecentPickup {
                item: l.item.trim().to_string(),
                at: 0,
                count: 0,
                source: None,
                held: false,
                zone: None,
            });
            e.count += l.quantity;
            // Held if any copy inside the window is still yours: two dropped
            // and one auto-sold means you have one to point at.
            e.held |= matches!(l.fate, LootFate::Kept | LootFate::Stored);
            if l.timestamp >= e.at {
                e.at = l.timestamp;
                // The most recent corpse it came off, so the panel names one
                // that is probably still on the ground next to you.
                if l.source.is_some() {
                    e.source = l.source.clone();
                }
                // The place that copy came from, which is the one you can
                // still walk back to and photograph in.
                e.zone = self.zone_at(l.timestamp);
            }
        }
        let mut v: Vec<RecentPickup> = map.into_values().collect();
        v.sort_by_key(|p| std::cmp::Reverse(p.at));
        v
    }

    /// What has been hitting you, aggregated across every fight or one of them.
    ///
    /// Built from the *receiving* side, so a mob that split its attention only
    /// contributes what actually landed on you.
    pub fn incoming_report(&self, encounter_id: Option<u64>) -> IncomingReport {
        use std::collections::HashMap;
        let mut by_kind: HashMap<String, (u64, u64, u64)> = HashMap::new();
        let mut by_ability: HashMap<String, (u64, u64, u64)> = HashMap::new();
        let mut by_source: HashMap<String, (u64, u64, u64)> = HashMap::new();
        let mut r = IncomingReport {
            encounter_id,
            ..Default::default()
        };

        // The open encounter is searched alongside the closed ones. Asking for
        // a fight by id and getting nothing back because it is the one you are
        // still in makes this unusable for anything live — which is the moment
        // you most want to know what is hitting you.
        let selected: Vec<&Encounter> = match encounter_id {
            Some(id) => self
                .encounters
                .iter()
                .chain(self.tracker.current())
                .filter(|e| e.id == id)
                .collect(),
            None => self
                .encounters
                .iter()
                .chain(self.tracker.current())
                .collect(),
        };

        for e in selected {
            let Some(you) = e.actors.get("you") else {
                continue;
            };
            r.total += you.damage_taken;
            r.hits_taken += you.damage_taken_hits();
            r.attacks_missed += you.attacks_missed;
            r.attacks_avoided += you.avoided;
            r.deaths += you.deaths;

            for (k, v) in &you.damage_taken_by_kind {
                by_kind.entry(k.clone()).or_default().0 += v;
            }
            for (k, a) in &you.damage_taken_by_ability {
                let e = by_ability.entry(k.clone()).or_default();
                e.0 += a.total;
                e.1 += a.hits;
                e.2 = e.2.max(a.max);
                if a.max > r.biggest_hit {
                    r.biggest_hit = a.max;
                    r.biggest_hit_from = Some(k.clone());
                }
            }
            for (k, v) in &you.damage_taken_by_source {
                by_source.entry(k.clone()).or_default().0 += v;
            }
        }

        let total = r.total.max(1) as f64;
        let to_rows = |m: HashMap<String, (u64, u64, u64)>| -> Vec<IncomingRow> {
            let mut v: Vec<IncomingRow> = m
                .into_iter()
                .map(|(name, (t, hits, max))| IncomingRow {
                    name,
                    total: t,
                    hits,
                    max,
                    avg: if hits > 0 {
                        t as f64 / hits as f64
                    } else {
                        0.0
                    },
                    share: t as f64 / total,
                })
                .collect();
            v.sort_by_key(|x| std::cmp::Reverse(x.total));
            v
        };
        r.by_kind = to_rows(by_kind);
        r.by_ability = to_rows(by_ability);
        r.by_source = to_rows(by_source);

        let swings = r.hits_taken + r.attacks_missed + r.attacks_avoided;
        r.avoidance_rate = if swings > 0 {
            (r.attacks_missed + r.attacks_avoided) as f64 / swings as f64
        } else {
            0.0
        };
        r
    }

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
    fn current_loadout(&self, at: i64) -> Vec<norrlog_core::class::Class> {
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
    pub fn set_xp_bar(&mut self, stated: Option<f64>) -> Option<XpBar> {
        self.xp_ding = None;
        self.xp_bar_moved = false;
        self.xp_bar = stated.map(|stated| XpBar {
            level: self.exp.current_record().level.unwrap_or(0),
            stated: stated.clamp(0., 100.),
            counted: self.exp.current_percent(),
        });
        self.xp_bar
    }

    /// Move the bar reading on to `level`, standing at `stated` with the
    /// log's count as it is now. A reading made once then holds level after
    /// level: the log's own count starts every level at the gain that
    /// crossed it, which it can only split by guessing where the old level
    /// stood, and came out 0.162% short on live EQ.
    fn carry_xp_bar(&mut self, level: u32, stated: f64) {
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

    /// Kills to the next level at this level's experience per kill.
    fn kills_to_next_level(&self) -> Option<u32> {
        let r = self.exp.current_record();
        let per_kill = r.percent_per_kill();
        (per_kill > 0.).then(|| ((100. - self.xp_percent()).max(0.) / per_kill).ceil() as u32)
    }

    /// A bar reading saved earlier, as [`Engine::set_xp_bar`] recorded it.
    pub fn restore_xp_bar(&mut self, bar: XpBar) {
        self.xp_bar = Some(bar);
    }

    /// Whether the bar reading is about the level now in progress. A level
    /// gained since starts from zero, where the log's own count is right.
    fn xp_bar_applies(&self) -> bool {
        self.xp_bar
            .is_some_and(|b| b.level == self.exp.current_record().level.unwrap_or(0))
    }

    /// Progress through the level, from the bar reading when it applies.
    fn xp_percent(&self) -> f64 {
        let counted = self.exp.current_percent();
        match self.xp_bar {
            Some(b) if self.xp_bar_applies() => (b.stated + counted - b.counted).clamp(0., 100.),
            _ => counted,
        }
    }

    /// Time to the next level at the current rate, from the bar reading
    /// when it applies: the log's own count would promise a level too late.
    fn seconds_to_next_level(&self, now: i64) -> Option<i64> {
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

    /// Every class with evidence in the last day, ranked, including the ones
    /// the trio selection rejected.
    pub fn class_ranking(&self) -> Vec<norrlog_core::class::ClassScore> {
        let now = self.now();
        self.classes.ranked_in_window(now - 24 * 3600, now)
    }

    /// History worth keeping between sessions.
    ///
    /// Only boss kills, the fights that contained them, levels and AA are
    /// persisted. Ordinary trash fights are deliberately left out: there are
    /// thousands, they are re-derivable from the log, and none of them backs a
    /// build guide. Each kill is matched to the encounter it happened in so
    /// the stored row carries the fight's duration and your damage, which is
    /// what per-raid averages are built from.
    pub fn history_to_persist(&self) -> HistoryRows {
        let mut kills = Vec::new();
        let mut encs = Vec::new();

        for k in self.lockouts.kills() {
            let summary = self
                .encounter_containing(k.timestamp)
                .map(|e| self.summarise(e, false));
            let (duration, your_damage, your_dps) = summary
                .as_ref()
                .map(|s| (s.duration, s.your_damage, s.your_dps))
                .unwrap_or((0, 0, 0.0));
            let build = self.build_label(k.timestamp);
            kills.push(crate::stored::StoredKill {
                timestamp: k.timestamp,
                boss: k.boss.clone(),
                difficulty: k.difficulty,
                zone: k.zone.clone(),
                solo: k.solo,
                build: build.clone(),
                duration,
                your_damage,
                your_dps,
            });
        }

        // Every fight, not only the ones that happened to contain a boss.
        // Encounters used to reach the store solely as a boss kill's companion,
        // which meant the build that fought an ordinary fight was lost on
        // restart and none of it could be searched by class combination.
        for e in self
            .encounters
            .iter()
            .chain(self.tracker.current())
            .filter(|e| e.is_significant() && e.involves_you())
            .map(|e| self.summarise(e, false))
        {
            encs.push(crate::stored::StoredEncounter {
                start: e.start,
                end: e.end,
                title: e.title,
                zone: e.zone.unwrap_or_default(),
                duration: e.duration,
                your_damage: e.your_damage,
                your_dps: e.your_dps,
                total_damage: e.damage_to_enemies,
                kills: e.kills as u32,
                deaths: e.your_deaths as u32,
                build: e.build,
                difficulty: e.difficulty,
            });
        }

        let levels = self
            .levels_with_build()
            .into_iter()
            .filter(|l| l.level.is_some() && l.complete)
            .map(|l| crate::stored::StoredLevel {
                level: l.level.unwrap_or(0),
                started: l.started,
                ended: l.ended.unwrap_or(0),
                seconds: l.seconds,
                kills: l.kills,
                percent: l.percent,
                build: l.build.clone(),
                zones: serde_json::to_string(&l.zones).unwrap_or_else(|_| "[]".into()),
            })
            .collect();

        // The stored rank is the *client* ladder position, not the rank the
        // player has. Nothing here reads it back — the table exists for eqdb,
        // which lines these up against the wiki's per-rank price list, and the
        // wiki numbers a toggle's ladder the way the client does: ten entries
        // for five ranks. Storing the real rank would land every observation
        // on the wrong rung of that ladder.
        let aa = self
            .exp
            .aa_purchases()
            .into_iter()
            .map(|p| (p.ability, p.client_rank, p.spent, p.last_seen))
            .collect();

        (kills, encs, levels, aa)
    }

    /// The completed encounter a timestamp falls inside, if any.
    fn encounter_containing(&self, ts: i64) -> Option<&Encounter> {
        self.encounters
            .iter()
            .find(|e| ts >= e.start && ts <= e.end + norrlog_core::encounter::LOOT_GRACE_SECONDS)
    }

    /// Where you were at a given moment, as a place name.
    ///
    /// The zone line you last walked through before then, and nothing else.
    /// The fight a moment belongs to is not a second opinion — an encounter
    /// takes its zone from the same lines this does — so a log whose head
    /// predates any zone line answers `None` here rather than reaching for the
    /// zone you happen to be standing in now. A pickup that cannot be placed
    /// should make no claim about where it came from.
    pub fn zone_at(&self, ts: i64) -> Option<String> {
        self.zone_log
            .iter()
            .rev()
            .find(|(at, _, _)| *at <= ts)
            .map(|(_, z, _)| z.clone())
    }

    /// [`Engine::zone_at`] as the client wrote it, mode and tier included.
    fn zone_label_at(&self, ts: i64) -> Option<String> {
        self.zone_log
            .iter()
            .rev()
            .find(|(at, _, _)| *at <= ts)
            .map(|(_, _, l)| l.clone())
    }

    /// Whether a named effect wearing off a creature ends its charm.
    ///
    /// True for a charm spell, and also when the database has never heard of
    /// the spell — without the data to rule it out, ending the charm is the
    /// safer error, since the alternative credits an enemy's own damage to
    /// you. A spell that is known and is not a charm leaves the charm alone.
    fn fading_effect_ends_a_charm(&self, spell: &str) -> bool {
        let db = self.resolver.db();
        let base = norrlog_core::spell::base_spell_name(spell);
        let candidates = db.candidates_for_name(base);
        if candidates.is_empty() {
            return true;
        }
        candidates
            .iter()
            .filter_map(|id| db.get(*id))
            .any(|sp| sp.is_charm)
    }

    /// Whether a spell name, with or without its rank, is a charm.
    fn spell_is_charm(&self, spell: &str) -> bool {
        let db = self.resolver.db();
        db.candidates_for_name(norrlog_core::spell::base_spell_name(spell))
            .iter()
            .filter_map(|id| db.get(*id))
            .any(|sp| sp.is_charm)
    }

    fn note_charm_failure(&mut self, at: i64, target: &str, kind: &'static str, spell: &str) {
        self.charm_failures.push(CharmFailure {
            at,
            target: target.to_string(),
            kind,
            spell: spell.to_string(),
        });
        // Bound the list, but do not age it here: pruning against the newest
        // failure's own timestamp means a lone entry never expires, because
        // nothing later ever arrives to push it out. Age is applied when the
        // report is read, against the current time.
        if self.charm_failures.len() > CHARM_FAILURE_MAX {
            let excess = self.charm_failures.len() - CHARM_FAILURE_MAX;
            self.charm_failures.drain(0..excess);
        }
        // Two of the three failure lines name nobody and no spell, so a text
        // rule on them could not say what failed. This one can.
        self.alerts
            .on_signal(at, Signal::CharmResisted { target, how: kind });
    }

    /// You, or a name the client has positively said is a person; see
    /// [`norrlog_core::collect::CombatCollector::is_person`].
    fn is_a_player(&self, name: &str) -> bool {
        self.combat.is_person(name)
    }

    /// Charm state and recent failures.
    pub fn charm_report(&self) -> CharmReport {
        let now = self.now();
        let cur = self.tracker.current();
        // Aged here rather than on insert: the overlay must go quiet on its
        // own after a fight, not sit showing a resist from hours ago because
        // it happened to be the last one.
        let mut failures: Vec<CharmFailure> = self
            .charm_failures
            .iter()
            .filter(|f| now - f.at <= CHARM_FAILURE_WINDOW)
            .cloned()
            .collect();
        failures.reverse();
        CharmReport {
            recent_failures: failures.iter().filter(|f| now - f.at <= 60).count(),
            // The live set, not the encounter's `charmed_by_you` flag: that one
            // is sticky on purpose, so reading it here listed every creature
            // charmed during the fight and cleared none of them on a break.
            charmed: self.tracker.charmed_now(),
            uptime: cur.map(|e| e.charm_uptime()).unwrap_or(0.0),
            breaks: cur.map(|e| e.charm_breaks()).unwrap_or(0),
            failures,
        }
    }

    /// Record a duration effect of yours landing on a creature.
    ///
    /// The phrase alone is not enough to name the spell — several share one,
    /// which is the whole reason charm detection pairs the text with a cast —
    /// so the same pairing is required here: the spell must be one you cast
    /// within the resolver's association window. Without that a mob slowing
    /// itself, or a groupmate's slow, would be recorded as yours.
    ///
    /// Only effects with a real duration are kept. An instant detrimental has
    /// no span to draw, and drawing it as a zero-length bar would say the
    /// opposite of what it means.
    fn note_effect_on_target(&mut self, timestamp: i64, body: &str) {
        let Some((target, span)) =
            self.resolver
                .db()
                .split_landing_on_other(body)
                .and_then(|(t, ids)| {
                    self.resolve_span(timestamp, ids)
                        .map(|s| (t.to_string(), s))
                })
        else {
            return;
        };
        let (name, seconds, category) = span;
        self.tracker
            .note_effect(timestamp, timestamp + seconds, &name, &target, &category);
        self.on_others
            .landed(timestamp, timestamp + seconds, &name, &target, &category);
    }

    /// The same, for lines the parser already split for us.
    ///
    /// Most landing phrases never reach [`Self::note_effect_on_target`],
    /// because they are not `Unknown`: `staggers` is one of a handful the
    /// parser recognises as an emote, and `'s eyes glaze over.` has a rule of
    /// its own for charm detection. They are landings all the same.
    fn note_effect_landed(&mut self, timestamp: i64, target: &str, phrase: &str) {
        // With and without the leading space: the spell file keeps it on some
        // phrases (`'s eyes glaze over.`) and not others (`staggers.`), and an
        // emote hands us the words with neither the space nor the full stop.
        let db = self.resolver.db();
        let ids = [phrase, phrase.trim_start()]
            .into_iter()
            .map(|p| db.candidates_for_landing_on_other(p))
            .find(|ids| !ids.is_empty())
            .unwrap_or(&[]);
        let Some((name, seconds, category)) = self.resolve_span(timestamp, ids) else {
            return;
        };
        self.tracker
            .note_effect(timestamp, timestamp + seconds, &name, target, &category);
        self.on_others
            .landed(timestamp, timestamp + seconds, &name, target, &category);
    }

    /// Pick the spell behind a landing, and how long it should run.
    ///
    /// The phrase alone is not enough to name the spell — `staggers.` belongs
    /// to nearly six hundred of them, which is the whole reason charm
    /// detection pairs the text with a cast — so the same pairing is required
    /// here: the spell must be one you cast within the resolver's association
    /// window. Without that, a mob slowing itself or a groupmate's slow would
    /// be recorded as yours.
    ///
    /// The order of the tests is load-bearing. Six hundred candidates on a
    /// line that appears thousands of times over a log is enough for this to
    /// matter: the two field comparisons reject nearly all of them and cost
    /// nothing, `cast_recently` searches, and building the category string is
    /// left until there is a winner to build it for.
    fn resolve_span(&self, timestamp: i64, ids: &[u32]) -> Option<(String, i64, String)> {
        let db = self.resolver.db();
        let level = self.resolver.level();
        // The rank you cast, when it is among the candidates, is the one that
        // landed, and its siblings are out even if they last longer: "Harm
        // Touch VI" is instant and "Harm Touch XII" is a 36 s dot under the
        // same phrase, and matching on the base name drew a 36 s bar for a
        // spell with no duration at the rank cast. Found from the few recent
        // casts rather than by testing every candidate. `ids` is sorted.
        let exact: Vec<u32> = self
            .resolver
            .recent_cast_names(timestamp)
            .flat_map(|n| db.candidates_for_name(n).iter().copied())
            .filter(|id| ids.binary_search(id).is_ok())
            .collect();
        let pool: &[u32] = if exact.is_empty() { ids } else { &exact };
        let best = pool
            .iter()
            .filter_map(|id| db.get(*id))
            // Only effects with a real duration. An instant has no span to
            // draw, and a zero-length bar would say the opposite of what it
            // means; a permanent has no end worth drawing on one fight.
            .filter(|sp| sp.is_timed_buff() && !sp.is_permanent())
            .filter(|sp| !exact.is_empty() || self.resolver.cast_recently(timestamp, &sp.name))
            // Longest of the candidates you cast: ranks of one spell share a
            // phrase, and the one still in your book is the longer. Candidates
            // are in id order, so a tie goes the same way every run.
            .max_by_key(|sp| sp.duration_seconds(level))?;
        let seconds = best.duration_seconds(level);
        if seconds <= 0 {
            return None;
        }
        let category = serde_json::to_value(best.category())
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "other".to_string());
        Some((best.name.clone(), seconds, category))
    }

    /// Whether a landing on someone else was a charm you cast.
    ///
    /// Requires both that the text belongs to a charm spell and that you cast
    /// that same spell within the resolver's association window — the pairing
    /// is what disambiguates a charm from a mez sharing the phrase.
    fn landed_effect_is_your_charm(&self, timestamp: i64, text: &str) -> bool {
        self.charm_among(
            timestamp,
            self.resolver.db().candidates_for_landing_on_other(text),
        )
    }

    /// Whether any of these spells is a charm you cast within the resolver's
    /// association window.
    fn charm_among(&self, timestamp: i64, ids: &[u32]) -> bool {
        ids.iter()
            .filter_map(|id| self.resolver.db().get(*id))
            .any(|sp| sp.is_charm && self.resolver.cast_recently(timestamp, &sp.name))
    }

    /// The AA catalogue from `/alt list`, matched against what has been bought.
    pub fn aa_report(&self) -> AaReport {
        let owned: std::collections::HashMap<String, (u32, u32)> = self
            .exp
            .aa_purchases()
            .into_iter()
            // The client rank, because the `/alt list` ladder is numbered that
            // way — a toggle's rank 5 sits at position 10 in the dump.
            .map(|p| (p.ability.to_lowercase(), (p.client_rank, p.spent)))
            .collect();
        self.aa.report(&owned)
    }

    /// Private conversations, threaded by correspondent.
    pub fn tell_report(&self) -> TellReport {
        self.tells.report()
    }

    /// Plane of Sky quest progress, flagged against the character's classes.
    /// Sky turn-ins seen in this log, for the history database.
    pub fn sky_turn_ins(&self) -> Vec<(String, i64)> {
        self.quests.sky_tracker().turn_in_log()
    }

    /// Fold stored turn-in counts into a report.
    ///
    /// The tracker only knows the log in front of it. Counts kept in history
    /// span every log ever parsed, so where history knows more it wins — a
    /// quest turned in five times last week should not read as new because
    /// the log rotated.
    pub fn apply_stored_turn_ins(report: &mut SkyReport, stored: &[(String, u32, i64)]) {
        for q in report.quests.iter_mut() {
            if let Some((_, count, last)) = stored.iter().find(|(n, _, _)| n == &q.name) {
                if *count > q.completed {
                    q.completed = *count;
                    q.last_completed = Some(*last);
                }
            }
        }
    }

    pub fn sky_report(&self) -> SkyReport {
        let now = self.current_class_names();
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
        self.quests.sky_tracker().report_for(&now, &played)
    }

    /// The character's current classes by full name, for matching against
    /// data keyed on class ("Warrior", not "WAR").
    fn current_class_names(&self) -> Vec<String> {
        self.classes
            .current_trio(self.now(), 24 * 3600)
            .into_iter()
            .map(|c| c.class.name().to_string())
            .collect()
    }

    /// Add or replace a Sky quest definition, and persist the catalogue.    ///
    /// The change applies at once. An error means it could not be saved: it
    /// holds until the engine is dropped, and the file keeps what it last
    /// held.
    pub fn define_sky_quest(&mut self, def: SkyQuestDef) -> anyhow::Result<()> {
        self.quests.sky_tracker_mut().define(def);
        self.save_sky_quests()
    }

    fn sky_path(&self) -> Option<std::path::PathBuf> {
        // Hand-made state, not derived: this is a correction nothing can
        // regenerate, so it goes to the config directory rather than beside
        // the rebuildable database. See [`Engine::with_settings_dir`].
        self.settings_file("sky-quests.json")
    }

    fn save_sky_quests(&self) -> anyhow::Result<()> {
        self.write_settings("sky-quests.json", self.quests.sky_tracker().definitions())
    }

    fn load_sky_quests(&mut self) {
        let Some(path) = self.sky_path() else { return };
        let Ok(text) = std::fs::read_to_string(&path) else {
            // No file yet: keep the seeded table.
            return;
        };
        match serde_json::from_str::<Vec<SkyQuestDef>>(&text) {
            Ok(defs) => self.quests.sky_tracker_mut().set_definitions(defs),
            Err(_) => {
                eprintln!("[norrlogd] sky-quests.json is unreadable; using the built-in table")
            }
        }
    }

    /// What the log has said that the quest lines can use.
    /// Everything the log shows dying at or after `since`, in your fights,
    /// as [`norrlog_core::questline::kill_key`]s.
    pub fn killed_since(&self, since: i64) -> std::collections::HashSet<String> {
        self.encounters
            .iter()
            .chain(self.tracker.current())
            .filter(|e| e.end >= since)
            .flat_map(|e| &e.deaths)
            .filter(|d| d.timestamp >= since)
            .map(|d| norrlog_core::questline::kill_key(&d.victim))
            .collect()
    }

    pub fn questline_evidence(&self) -> norrlog_core::questline::Evidence {
        self.quests.questline_evidence().clone()
    }

    /// Quest-line lines ticked by hand, by character then line id. A tick is
    /// the player's word and nothing can regenerate it, so it goes to the
    /// config directory. See [`Engine::with_settings_dir`].
    fn questline_ticks_path(&self) -> Option<std::path::PathBuf> {
        self.settings_file("questline-ticks.json")
    }

    /// Every character's ticks: none when there is no file yet, an error
    /// when there is one that cannot be read, so it is never written over.
    fn read_questline_ticks(
        &self,
    ) -> anyhow::Result<std::collections::BTreeMap<String, std::collections::BTreeSet<String>>>
    {
        let Some(path) = self.questline_ticks_path() else {
            return Ok(Default::default());
        };
        match crate::settings::read_optional(&path)? {
            None => Ok(Default::default()),
            Some(t) => serde_json::from_str(&t).map_err(|e| {
                anyhow::anyhow!("{} is not valid ({e}); it is left as it is", path.display())
            }),
        }
    }

    /// This character's hand ticks; none if the file cannot be read.
    pub fn questline_ticks(&self) -> std::collections::BTreeSet<String> {
        self.read_questline_ticks()
            .unwrap_or_default()
            .remove(&self.player.to_lowercase())
            .unwrap_or_default()
    }

    /// Tick or untick a line for this character.
    pub fn set_questline_tick(&self, line: &str, on: bool) -> anyhow::Result<()> {
        if self.questline_ticks_path().is_none() {
            anyhow::bail!("no config directory to keep ticks in");
        }
        // Every character's ticks share the file: read, change and write it
        // as one step, and never over a file that could not be read.
        let _one_at_a_time = crate::settings::SHARED_FILES
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut all = self.read_questline_ticks()?;
        let mine = all.entry(self.player.to_lowercase()).or_default();
        if on {
            mine.insert(line.to_string());
        } else {
            mine.remove(line);
        }
        self.write_settings("questline-ticks.json", &all)
    }

    /// Tasks and achievements.
    pub fn task_report(&self) -> TaskReport {
        self.quests.task_tracker().report()
    }

    /// Seed a task's objectives, and persist them.    ///
    /// The change applies at once. An error means it could not be saved: it
    /// holds until the engine is dropped, and the file keeps what it last
    /// held.
    pub fn define_task(&mut self, def: TaskDef) -> anyhow::Result<()> {
        self.quests.task_tracker_mut().define(def);
        self.save_task_defs()
    }

    /// Where hand-seeded task definitions live between runs.
    ///
    /// Separate from the log entirely: the client never states a task's
    /// objectives, so this is knowledge the player supplies and we must not
    /// lose on restart.
    fn task_defs_path(&self) -> Option<std::path::PathBuf> {
        // Hand-made state, not derived: this is a correction nothing can
        // regenerate, so it goes to the config directory rather than beside
        // the rebuildable database. See [`Engine::with_settings_dir`].
        self.settings_file("tasks.json")
    }

    fn save_task_defs(&self) -> anyhow::Result<()> {
        self.write_settings("tasks.json", &self.quests.task_tracker().definitions())
    }

    fn load_task_defs(&mut self) {
        let Some(path) = self.task_defs_path() else {
            return;
        };
        let defs: Vec<TaskDef> = match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(d) => d,
                Err(_) => {
                    eprintln!("[norrlogd] tasks.json is unreadable; using defaults");
                    Vec::new()
                }
            },
            // No file yet: ship the known task so a fresh install is useful.
            Err(_) => norrlog_core::task::seed_definitions(),
        };
        for d in defs {
            self.quests.task_tracker_mut().define(d);
        }
    }

    /// Tradeskill activity: skill progress, combines and components.
    pub fn tradeskill_report(&self) -> TradeskillReport {
        // Tagged with the game by the collector.
        self.trades.report()
    }

    /// Where items were seen coming from, and how often.
    pub fn drop_report(&self) -> DropReport {
        self.combat.drop_tracker().report()
    }

    /// Creature profiles, keyed by zone, mode and difficulty.
    /// What considers in this log said, keyed to join the bestiary.
    pub fn considers_seen(&self) -> norrlog_core::bestiary::ConsiderSeen {
        let mut out = norrlog_core::bestiary::ConsiderSeen::new();
        for c in self.record.considered().values() {
            let e = out
                .entry(norrlog_core::bestiary::consider_key(&c.name))
                .or_default();
            for (&level, &times) in &c.levels {
                *e.0.entry(level).or_default() += times;
            }
            e.1 |= c.rare;
        }
        out
    }

    pub fn bestiary_report(&self) -> BestiaryReport {
        self.combat.bestiary().report()
    }

    /// Every health measurement this log produced, one row per death.
    ///
    /// Separate from the report because it is evidence rather than a summary:
    /// the store keeps these so a median can be taken across every log, which
    /// no amount of per-log spreads would allow.
    pub fn bestiary_health_samples(&self) -> Vec<HealthSample> {
        self.combat.bestiary().health_samples()
    }

    /// Which game this engine's log is from.
    pub fn game(&self) -> Game {
        self.combat.drop_tracker().game()
    }

    /// The record as it stands, settled but not disturbed.
    ///
    /// See [`crate::record`] for why this clones rather than finishing the
    /// live collectors in place.
    pub fn record(&self) -> crate::record::Settled {
        self.record.settle(
            &self.player,
            self.combat.drop_tracker().game(),
            self.feed_zone.as_deref(),
        )
    }

    /// Every record report, filed under `source`.
    ///
    /// `source` is the log's stem, which is the tag these rows have always
    /// carried.
    pub fn record_reports(&self, source: &str) -> crate::record::Reports {
        self.record().reports(source)
    }

    /// Everything known about the items this log has touched, gathered into
    /// one record per item.
    ///
    /// This is the shape a reference site wants: an item, what makes it, what
    /// it goes into, what drops it, what it sells for — with the observed
    /// parts kept apart from the curated ones, so a reader can always tell a
    /// recipe someone typed in from a drop this character actually saw.
    pub fn item_database(&self) -> ItemDatabase {
        let book = norrlog_core::recipe::RecipeBook::embedded();
        let trades = self.trades.report();
        let drops = self.combat.drop_tracker().report();

        let game = drops.game;
        let mut items: std::collections::BTreeMap<String, ItemEntry> =
            std::collections::BTreeMap::new();
        macro_rules! entry {
            ($name:expr) => {
                items
                    .entry($name.to_lowercase())
                    .or_insert_with(|| ItemEntry {
                        item: $name.to_string(),
                        game,
                        ..Default::default()
                    })
            };
        }

        // Curated: every recipe in the book, indexed both ways — what makes
        // this item, and what this item goes into.
        for r in &book.recipes {
            entry!(r.product).made_by.push(r.clone());
            for c in r.components.iter().flatten() {
                let u = entry!(c.item);
                if !u.used_in.iter().any(|p| p.eq_ignore_ascii_case(&r.product)) {
                    u.used_in.push(r.product.clone());
                }
            }
        }
        for t in &book.tools {
            entry!(t).tool = true;
        }

        // Observed: drops, merchant prices, and combines attempted.
        for d in &drops.items {
            entry!(d.item).dropped_by = d.sources.clone();
        }
        for p in &trades.prices {
            let e = entry!(p.item);
            e.merchant_copper = Some(p.unit_copper);
            e.bought = p.bought;
            e.sold_by = p.vendors.clone();
        }
        for c in &trades.crafts {
            let e = entry!(c.item);
            e.combines = c.attempts() as u64;
            e.combine_successes = c.successes as u64;
            if e.skill.is_none() {
                e.skill = c.skill.clone();
            }
        }
        for cu in &trades.components {
            entry!(cu.item).consumed = cu.used;
        }

        let mut items: Vec<ItemEntry> = items.into_values().collect();
        for e in &mut items {
            if e.skill.is_none() {
                e.skill = e.made_by.first().map(|r| r.skill.clone());
            }
            e.used_in.sort();
        }
        items.sort_by_key(|a| a.item.to_lowercase());

        ItemDatabase {
            game: drops.game,
            character: self.player.clone(),
            items,
            kills: drops.kills,
        }
    }

    /// Missions' replay timers: those running, and those run out within a
    /// day.
    pub fn replay_report(&self, now: i64) -> norrlog_core::replay::ReplayReport {
        self.replays.report(now)
    }

    /// Weekly and daily boss lockout grid.
    pub fn lockout_report(&self, now: i64) -> LockoutReport {
        let mut r = self.lockouts.report(now);
        r.current_build = self.build_label(now);
        r
    }

    /// Completed levels, each labelled with the build that earned it.
    ///
    /// The label is derived here rather than stamped at level-up so it can use
    /// evidence from the whole log, including after the level ended. Taken
    /// from the level's midpoint, which is more representative than either
    /// edge — a level that straddles a respec is reported as whichever build
    /// it mostly was, and the neighbouring levels show the change.
    fn levels_with_build(&self) -> Vec<LevelRecord> {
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

    /// Everything that fired on its own, rated per minute of combat.
    ///
    /// The denominator is combat time — the summed length of every fight —
    /// rather than the span of the log, for the same reason the session meter
    /// uses it: an evening is mostly running and buffing, and a proc rate
    /// charged for that describes nothing. Both figures are returned so the UI
    /// can show which one it divided by.
    pub fn proc_report(&self) -> ProcReport {
        let mut combat = 0i64;
        for e in &self.encounters {
            combat += e.duration();
        }
        if let Some(open) = self.tracker.current() {
            combat += open.duration();
        }
        // The character's own classes, so a proc one of them can cast is set
        // aside instead of being counted as something that fired by itself.
        let loadout: Vec<(norrlog_core::class::Class, u32)> = self
            .classes
            .classes_ever_declared()
            .into_iter()
            .map(|c| {
                let level = self
                    .class_levels
                    .level_of(c)
                    .unwrap_or_else(|| self.resolver.level());
                (c, level)
            })
            .collect();
        self.procs.report(&loadout, combat, self.played_seconds)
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

    /// Look up a completed encounter by id.
    pub fn encounter(&self, id: u64) -> Option<&Encounter> {
        self.encounters.iter().find(|e| e.id == id)
    }

    pub fn session_start(&self) -> i64 {
        self.session_start
    }

    /// Every fight of the current session as one meter, plus the fight in
    /// progress.
    ///
    /// The same panels the dashboard shows for a single pull, asked of the
    /// whole session — which is the only way to see what a build actually does
    /// over an evening rather than over one lucky burn.
    ///
    /// Rate is per second **of combat**, not of wall clock. An evening is
    /// mostly running, buffing and sitting; dividing an evening's damage by an
    /// evening's seconds produces a number that describes nothing. The count
    /// of fights and the combat time come back alongside so the UI can say
    /// what the denominator was.
    pub fn session_summary(&self, zone_only: bool) -> (EncounterSummary, usize, i64) {
        let (_, summary, fights, combat) = self.session_merged(zone_only);
        (summary, fights, combat)
    }

    /// [`Self::session_summary`] with the merged encounter it was taken from,
    /// for the Encounters tab, which opens the session like one fight.
    pub fn session_merged(&self, zone_only: bool) -> (Encounter, EncounterSummary, usize, i64) {
        let zone = self.tracker.current_zone();
        let in_session = |e: &&Encounter| {
            e.start >= self.session_start && (!zone_only || e.zone.as_deref() == zone)
        };
        let mut merged = Encounter {
            id: 0,
            // Deliberately not merged: a span belongs to the fight it was cast
            // in, and a session-wide roll-up has no timeline to draw it on.
            effects: Vec::new(),
            zone: zone.map(str::to_string),
            start: 0,
            end: 0,
            actors: std::collections::HashMap::new(),
            deaths: Vec::new(),
            loot: Vec::new(),
            coin_copper: 0,
            resists: std::collections::HashMap::new(),
            timeline: Vec::new(),
            // A merged view spans many fights, so a mark from one of them
            // would sit at a moment the merged chart does not have.
            marks: Vec::new(),
            timeline_dropped: 0,
            timeline_retained: false,
            // Same reason as the marks above, and `merge_from` clears these
            // anyway: the buckets are indexed from `start`, and a session's
            // start is the evening's, not any fight's.
            dealt_ticks: std::collections::HashMap::new(),
            taken_ticks: Vec::new(),
            ticks_retained: false,
        };
        let mut fights = 0usize;
        let mut combat = 0i64;
        for e in self.encounters.iter().filter(in_session) {
            merged.merge_from(e);
            fights += 1;
            combat += e.duration();
        }
        if let Some(open) = self.tracker.current().filter(|e| in_session(e)) {
            merged.merge_from(open);
            fights += 1;
            combat += open.duration();
        }

        let combat = combat.max(1);
        let mut summary = self.summarise(&merged, true);
        // Re-base every rate on combat time. `summarise` divided by the span
        // from the first pull to the last, which includes everything that was
        // not a fight.
        let span = merged.duration().max(1) as f64;
        let scale = span / combat as f64;
        summary.duration = combat;
        summary.your_dps *= scale;
        summary.your_hps *= scale;
        for row in &mut summary.meter {
            row.dps *= scale;
            row.hps *= scale;
        }
        for g in &mut summary.outgoing_groups {
            g.dps *= scale;
            for a in &mut g.abilities {
                a.dps *= scale;
            }
        }
        summary.title = match (zone_only, zone) {
            (true, Some(z)) => z.to_string(),
            (true, None) => "this zone".to_string(),
            _ => "This session".to_string(),
        };
        (merged, summary, fights, combat)
    }

    /// Every coin this log has moved, by day, zone and kind.
    pub fn coin(&self) -> &norrlog_core::collect::CoinCollector {
        self.record.coin()
    }

    /// Coin taken from corpses during the current session, as each line
    /// said it: during a fight, after one, or with none tracked at all.
    pub fn session_coin(&self) -> u64 {
        self.record
            .coin()
            .by_kind_since(self.session_start)
            .get(&norrlog_core::collect::CoinKind::Corpse)
            .copied()
            .unwrap_or(0)
    }

    /// Aggregate every looted item across the log, most recent first.
    /// The whole log's loot. The server always asks for a window, so this
    /// unbounded form exists for the tests.
    #[cfg(test)]
    pub fn loot_tally(&self) -> Vec<LootTally> {
        self.loot_tally_since(None)
    }

    /// Aggregate looted items, most recent first.
    ///
    /// `since` bounds it to one play session; `None` covers the whole log.
    /// Everything known about one item: who dropped it, how often against how
    /// many kills, where, and what it was worth.
    ///
    /// The drop rate's denominator is deaths of that creature inside your own
    /// encounters. That is the honest denominator available — it counts corpses
    /// you were present for, which is what a drop rate from a personal log can
    /// mean. It is not the game's underlying loot table, and a corpse left
    /// unlooted still counts as a kill, so a rate reads low rather than wrong.
    pub fn loot_detail(&self, item: &str) -> Option<LootDetail> {
        use norrlog_core::encounter::LootFate;
        use std::collections::HashMap;
        /// An instance mode and tier, or `None` where no zone was known.
        type Tier = Option<(norrlog_core::zone::Mode, u8)>;

        let wanted = item.to_lowercase();
        let drops: Vec<_> = self
            .all_loot
            .iter()
            .filter(|l| l.item.to_lowercase() == wanted)
            .collect();
        let left: Vec<_> = self
            .all_left
            .iter()
            .filter(|l| l.item.to_lowercase() == wanted)
            .collect();
        // An item never picked up still has a page. It is a normal outcome
        // here — the client has no auto-sell, so most of what drops is left
        // where it fell — and refusing to open it made every such row in the
        // list a dead end.
        if drops.is_empty() && left.is_empty() {
            return None;
        }

        // Deaths per creature in your fights, keyed with the article stripped
        // so "a scaled wolf tracker" from a death line meets the drop
        // tracker's "scaled wolf tracker". Built once, not per source.
        //
        // Counted per tier as well as in all, because a source row is per
        // tier: an Awakened and a Refined goblin are different creatures with
        // different loot, and the rate for each needs its own kills.
        let tier_of = |zone: Option<&String>| {
            zone.map(|z| {
                let z = norrlog_core::zone::Zone::parse(z);
                (z.mode, z.difficulty)
            })
        };
        let mut deaths: HashMap<String, u64> = HashMap::new();
        let mut deaths_in: HashMap<(String, Tier), u64> = HashMap::new();
        for enc in self.encounters.iter().chain(self.tracker.current()) {
            let tier = tier_of(enc.zone.as_ref());
            for d in &enc.deaths {
                if !d.victim.eq_ignore_ascii_case(&self.player) {
                    let key = norrlog_core::drops::canonical_npc(&d.victim).to_lowercase();
                    *deaths_in.entry((key.clone(), tier)).or_default() += 1;
                    *deaths.entry(key).or_default() += 1;
                }
            }
        }

        // Times this item was seen on a corpse and left there, per creature,
        // and where. Keyed with the client's article stripped so it meets the
        // loot rows; the zone is the one the sighting happened in, found the
        // way a pickup's is.
        // Per zone, sightings either way: an item only ever left still
        // dropped somewhere, and a zone count of 0 beside a creature row
        // naming the zone contradicted itself.
        let mut zones: HashMap<String, u64> = HashMap::new();
        let mut left_behind: HashMap<(String, Tier), (String, u64, Vec<String>)> = HashMap::new();
        for l in &left {
            if let Some(src) = &l.source {
                let zone = self.zone_label_at(l.timestamp);
                let e = left_behind
                    .entry((
                        norrlog_core::drops::canonical_npc(src).to_lowercase(),
                        tier_of(zone.as_ref()),
                    ))
                    .or_insert_with(|| (src.clone(), 0, Vec::new()));
                e.1 += 1;
                if let Some(z) = zone {
                    *zones.entry(z.clone()).or_default() += 1;
                    if !e.2.contains(&z) {
                        e.2.push(z);
                    }
                }
            }
        }

        let mut by_mob: HashMap<(String, Tier), LootSource> = HashMap::new();
        let mut stacks: HashMap<u64, u64> = HashMap::new();
        let (mut kept, mut sold, mut stored, mut transmuted) = (0u64, 0u64, 0u64, 0u64);
        let (mut sold_total, mut sales, mut best_sale) = (0u64, 0u64, 0u64);

        for l in &drops {
            *stacks.entry(l.quantity.max(1)).or_default() += 1;
            match l.fate {
                LootFate::Kept => kept += l.quantity,
                LootFate::Sold => sold += l.quantity,
                LootFate::Stored => stored += l.quantity,
                LootFate::Transmuted => transmuted += l.quantity,
            }
            if let Some(c) = l.sold_for_copper {
                sold_total += c;
                sales += 1;
                best_sale = best_sale.max(c);
            }
            // The zone you were in, whether or not a fight was open: the
            // last fight's corpse is looted before that fight closes.
            let zone = self.zone_label_at(l.timestamp);
            if let Some(z) = &zone {
                *zones.entry(z.clone()).or_default() += 1;
            }
            if let Some(src) = &l.source {
                // Keyed the way `left_behind` and `kills` are, article
                // stripped, or a creature both looted and left on would meet
                // itself as two rows.
                let tier = tier_of(zone.as_ref());
                let e = by_mob
                    .entry((norrlog_core::drops::canonical_npc(src).to_lowercase(), tier))
                    .or_insert_with(|| LootSource {
                        mob: src.clone(),
                        drops: 0,
                        left: 0,
                        quantity: 0,
                        kills: 0,
                        rate: None,
                        zones: Vec::new(),
                        last: 0,
                        mode: String::new(),
                        difficulty: 0,
                    });
                e.drops += 1;
                e.quantity += l.quantity;
                e.last = e.last.max(l.timestamp);
                if let Some(z) = zone {
                    if !e.zones.contains(&z) {
                        e.zones.push(z);
                    }
                }
            }
        }

        // A creature you saw drop this and never looted from has no entry in
        // the loot log at all, so it would be missing from a table headed
        // "Dropped by" — which is the very omission this is here to fix.
        for (key, (npc, left, seen_in)) in &left_behind {
            if !by_mob.contains_key(key) {
                by_mob.insert(
                    key.clone(),
                    LootSource {
                        mob: npc.clone(),
                        drops: 0,
                        left: *left,
                        quantity: 0,
                        kills: 0,
                        rate: None,
                        // Where this item was seen on this creature: with no
                        // loot behind the row, every one of them is a sighting
                        // left on the corpse.
                        zones: seen_in.clone(),
                        last: 0,
                        mode: String::new(),
                        difficulty: 0,
                    },
                );
            }
        }

        let mut sources: Vec<LootSource> = by_mob
            .into_iter()
            .map(|((key, tier), mut s)| {
                // The larger of two counts that see different kills. Deaths
                // in your fights include a groupmate's kill you never hit,
                // whose corpse you could still loot; the drop tracker counts
                // only kills you took part in, but also one made outside any
                // open encounter, which the fights never see (the eqparser
                // fork's case, fc4e21b). On the Legends reference log the
                // first runs larger (108 against 75 for one skeleton), so
                // taking the tracker's alone would shrink the denominator and
                // inflate the figure. The larger keeps it a floor.
                //
                // Per tier where the tier is known, from the bestiary, which
                // counts kills by zone variant as the tracker does by name.
                // Where it is not (a drop outside any fight with a zone), the
                // row is about the creature at large and takes the pooled
                // counts, as every row did before tiers were split.
                s.kills = match tier {
                    Some((mode, difficulty)) => deaths_in
                        .get(&(key.clone(), tier))
                        .copied()
                        .unwrap_or(0)
                        .max(self.combat.bestiary().kills_in_tier(&key, mode, difficulty)),
                    None => deaths
                        .get(key.as_str())
                        .copied()
                        .unwrap_or(0)
                        .max(self.combat.drop_tracker().kills_of(&key)),
                };
                if let Some((mode, difficulty)) = tier {
                    s.mode = mode.as_str().to_string();
                    s.difficulty = difficulty;
                }
                // The times you walked away from it are in the drop tracker,
                // not in the loot log — the loot log only ever records what
                // you actually took.
                s.left = left_behind
                    .get(&(key.clone(), tier))
                    .map(|(_, n, _)| *n)
                    .unwrap_or(0);
                s.rate = (s.kills > 0).then(|| (s.drops + s.left) as f64 / s.kills as f64);
                s.zones.sort();
                s
            })
            .collect();
        sources.sort_by(|a, b| {
            (b.drops + b.left)
                .cmp(&(a.drops + a.left))
                .then_with(|| a.mob.cmp(&b.mob))
        });

        let mut zones: Vec<(String, u64)> = zones.into_iter().collect();
        zones.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut stacks: Vec<(u64, u64)> = stacks.into_iter().collect();
        stacks.sort_by_key(|s| s.0);

        Some(LootDetail {
            // Whichever list has it. An item only ever left behind has no
            // loot row to take the spelling from.
            item: drops
                .first()
                .map(|l| l.item.clone())
                .unwrap_or_else(|| left[0].item.clone()),
            total: drops.iter().map(|l| l.quantity).sum(),
            drops: drops.len() as u64,
            left: left.len() as u64,
            // Both lists bound the span. An item picked up once and walked
            // past ten times was seen over the whole of that stretch, and
            // dating it only by the pickup would say it was seen once.
            first_seen: drops
                .iter()
                .map(|l| l.timestamp)
                .chain(left.iter().map(|l| l.timestamp))
                .min()
                .unwrap_or(0),
            last_seen: drops
                .iter()
                .map(|l| l.timestamp)
                .chain(left.iter().map(|l| l.timestamp))
                .max()
                .unwrap_or(0),
            sources,
            zones,
            kept,
            sold,
            stored,
            transmuted,
            sold_total_copper: sold_total,
            sales,
            best_sale_copper: best_sale,
            buy_price_copper: self
                .trades
                .report()
                .prices
                .iter()
                .find(|p| p.item.eq_ignore_ascii_case(item))
                .map(|p| p.unit_copper),
            stacks,
        })
    }

    pub fn loot_tally_since(&self, since: Option<i64>) -> Vec<LootTally> {
        use std::collections::HashMap;
        let mut map: HashMap<String, LootTally> = HashMap::new();
        {
            for l in self
                .all_loot
                .iter()
                .filter(|l| since.is_none_or(|s| l.timestamp >= s))
            {
                let t = map.entry(l.item.clone()).or_insert_with(|| LootTally {
                    item: l.item.clone(),
                    count: 0,
                    left: 0,
                    sources: Vec::new(),
                    last_seen: 0,
                    sold_total_copper: 0,
                    kept: 0,
                    sold: 0,
                    stored: 0,
                    transmuted: 0,
                    stored_in: Vec::new(),
                    transmuted_into: Vec::new(),
                });
                t.count += l.quantity;
                t.last_seen = t.last_seen.max(l.timestamp);
                t.sold_total_copper += l.sold_for_copper.unwrap_or(0);
                use norrlog_core::encounter::LootFate;
                match l.fate {
                    LootFate::Kept => t.kept += l.quantity,
                    LootFate::Sold => t.sold += l.quantity,
                    LootFate::Stored => t.stored += l.quantity,
                    LootFate::Transmuted => t.transmuted += l.quantity,
                }
                if let Some(d) = &l.destination {
                    let bucket = match l.fate {
                        LootFate::Transmuted => &mut t.transmuted_into,
                        _ => &mut t.stored_in,
                    };
                    if !bucket.contains(d) {
                        bucket.push(d.clone());
                    }
                }
                if let Some(src) = &l.source {
                    if !t.sources.contains(src) {
                        t.sources.push(src.clone());
                    }
                }
            }
        }
        // Items left on a corpse, folded in on the same key. An item never
        // picked up gets a row of its own: it is something the log saw drop,
        // and leaving it out is what made this list describe the player's
        // taste rather than the creatures' loot.
        for l in self
            .all_left
            .iter()
            .filter(|l| since.is_none_or(|s| l.timestamp >= s))
        {
            let t = map.entry(l.item.clone()).or_insert_with(|| LootTally {
                item: l.item.clone(),
                count: 0,
                left: 0,
                sources: Vec::new(),
                last_seen: 0,
                sold_total_copper: 0,
                kept: 0,
                sold: 0,
                stored: 0,
                transmuted: 0,
                stored_in: Vec::new(),
                transmuted_into: Vec::new(),
            });
            t.left += 1;
            t.last_seen = t.last_seen.max(l.timestamp);
            if let Some(src) = &l.source {
                if !t.sources.contains(src) {
                    t.sources.push(src.clone());
                }
            }
        }

        let mut v: Vec<LootTally> = map.into_values().collect();
        // Newest first; a chest's items all land in the same second, so the
        // name breaks the tie, or the order is the HashMap's and changes on
        // every start.
        v.sort_by(|a, b| {
            b.last_seen
                .cmp(&a.last_seen)
                .then_with(|| a.item.cmp(&b.item))
        });
        v
    }

    /// Build the meter rows for an encounter.
    ///
    /// Includes every actor that did *anything* — dealt damage, healed, or took
    /// damage — rather than only damage dealers, so the same row set can back a
    /// damage meter, a healing meter, and a damage-taken meter. Each panel
    /// filters and sorts client-side; shares are precomputed per metric so bar
    /// widths are correct in all three.
    fn meter_for(&self, enc: &Encounter) -> Vec<MeterRow> {
        let total_dmg = enc.total_damage().max(1) as f64;
        let total_heal: u64 = enc.actors.values().map(|s| s.healing_done).sum();
        let total_taken: u64 = enc.actors.values().map(|s| s.damage_taken).sum();
        let total_heal_f = total_heal.max(1) as f64;
        let total_taken_f = total_taken.max(1) as f64;
        let dur = enc.duration() as f64;

        enc.active_actors()
            .into_iter()
            .map(|(key, s)| {
                // What this name is: the user's mark, else the log's evidence,
                // else what the tracker already knows of pets.
                let marked = key != "you" && self.actor_marks.contains_key(key);
                let (role, mark_owner) = if key == "you" {
                    (Some(Role::Player), None)
                } else {
                    self.actor_role(&s.name)
                };
                let role = role.or((s.summoned || s.is_yours()).then_some(Role::Pet));
                let ally = matches!(role, Some(Role::Mercenary | Role::Player))
                    || (marked && role == Some(Role::Pet));
                MeterRow {
                    name: s.name.clone(),
                    key: key.to_string(),
                    damage: s.damage_done,
                    dps: enc.dps(key),
                    share: s.damage_done as f64 / total_dmg,
                    healing: s.healing_done,
                    hps: s.healing_done as f64 / dur,
                    heal_share: s.healing_done as f64 / total_heal_f,
                    damage_taken: s.damage_taken,
                    taken_share: s.damage_taken as f64 / total_taken_f,
                    healing_received: s.healing_received,
                    crit_rate: s.crit_rate(),
                    swings_by_flag: {
                        // Crit flags are already reported on their own, and a
                        // "Critical" here would sit beside Flurry as though they
                        // answered the same question.
                        let mut v: Vec<(String, u64)> = s
                            .swings_by_flag
                            .iter()
                            .filter(|(f, _)| {
                                !["Critical", "Crippling Blow", "Deadly Strike", "Slay Undead"]
                                    .iter()
                                    .chain(norrlog_core::event::FINISHERS)
                                    .any(|k| f.eq_ignore_ascii_case(k))
                            })
                            .map(|(f, n)| (f.clone(), *n))
                            .collect();
                        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                        v
                    },
                    // Two ledgers of the same shape: what happened to the swings
                    // this actor threw, and to the swings thrown at it. A plain
                    // miss is kept apart from a parry on purpose — one is failing
                    // to connect, the other is the target succeeding, and a
                    // defence that eats a third of your swings is a different
                    // problem from poor accuracy.
                    offence_outcomes: {
                        let stopped: u64 = s.swings_stopped_by.values().sum();
                        let mut v = vec![
                            ("landed".to_string(), s.hits),
                            ("missed".to_string(), s.misses.saturating_sub(stopped)),
                        ];
                        // By name after the first two: a map's order differs
                        // from run to run.
                        let mut by: Vec<(String, u64)> = s
                            .swings_stopped_by
                            .iter()
                            .map(|(k, n)| (k.clone(), *n))
                            .collect();
                        by.sort();
                        v.extend(by);
                        v.retain(|(_, n)| *n > 0);
                        v
                    },
                    defence_outcomes: {
                        let avoided: u64 = s.avoided_by.values().sum();
                        let mut v = vec![
                            ("landed".to_string(), s.damage_taken_hits()),
                            (
                                "missed".to_string(),
                                s.attacks_missed.saturating_sub(avoided),
                            ),
                        ];
                        // By name after the first two: a map's order differs
                        // from run to run.
                        let mut by: Vec<(String, u64)> =
                            s.avoided_by.iter().map(|(k, n)| (k.clone(), *n)).collect();
                        by.sort();
                        v.extend(by);
                        v.retain(|(_, n)| *n > 0);
                        v
                    },
                    melee_swings: s.hits_by_kind.get("melee").copied().unwrap_or(0) + s.misses,
                    crit_by_kind: s
                        .crit_breakdown()
                        .into_iter()
                        .map(|(k, h, c, r)| (k.to_string(), h, c, r))
                        .collect(),
                    crit_by_flag: s.crit_causes(),
                    finishers: s.finishers(),
                    heals: s.heals,
                    heal_crits: s.heal_crits,
                    heal_crit_rate: s.heal_crit_rate(),
                    over_healing: s.over_healing,
                    healing_attempted: s.healing_attempted,
                    over_heal_measured: s.heals_measured_for_overheal,
                    accuracy: s.accuracy(),
                    is_you: key == "you",
                    is_enemy: s.damaged_by_you && !s.charmed_by_you && !s.summoned && !ally,
                    is_pet: s.is_yours(),
                    name_shared: s.name_shared,
                    last_action: s.last_action,
                    stunned_seconds: s.stunned_seconds,
                    stuns: s.stuns,
                    stuns_avoided: s.stuns_avoided,
                    pet_kind: match (role, s.summoned, s.charm_seen, s.is_yours()) {
                        (Some(Role::Mercenary), ..) => Some("mercenary"),
                        (Some(Role::Player), ..) if marked => None,
                        (_, true, _, _) => Some("summoned"),
                        (_, false, true, _) => Some("charmed"),
                        // Ours, but the log never said how. Saying "charmed" here
                        // would invent a spell that was never cast.
                        (_, false, false, true) => Some("pet"),
                        // Marked a pet, by someone who knows; summoned is the
                        // only kind that has an owner other than you.
                        (Some(Role::Pet), ..) if marked => Some("summoned"),
                        _ => None,
                    }
                    .map(str::to_string),
                    pet_owner: match role {
                        Some(Role::Player) if marked => None,
                        _ => mark_owner.clone().or_else(|| s.owner.clone()),
                    },
                    role: role.map(|r| r.as_str().to_string()),
                    role_marked: marked,
                    class: self.class_of(key, &s.name),
                    merc_type: (role == Some(Role::Mercenary))
                        .then(|| self.actor_marks.get(&s.name.to_lowercase()))
                        .flatten()
                        .and_then(|m| m.merc_type.clone()),
                    // What this pet contributed to your total, which for a charmed
                    // mob is only the part it dealt while held and for anything
                    // else of yours is all of it. Reading `damage_while_charmed`
                    // directly reported zero for a summoned pet. Gated on the row
                    // being a pet at all, since the figure is meaningless — and
                    // equal to the whole of its output — for an enemy.
                    pet_damage: if s.is_yours() { s.credited_damage() } else { 0 },
                }
            })
            .collect()
    }

    pub fn summarise(&self, enc: &Encounter, with_meter: bool) -> EncounterSummary {
        let you = enc.actors.get("you");
        EncounterSummary {
            id: enc.id,
            title: enc.title(),
            opponents: enc.opponents(),
            zone: enc.zone.clone(),
            start: enc.start,
            end: enc.end,
            duration: enc.duration(),
            total_damage: enc.total_damage(),
            damage_to_enemies: enc.damage_to_enemies(),
            your_damage: you.map(|s| s.damage_done).unwrap_or(0),
            your_dps: enc.dps("you"),
            your_hps: enc.hps("you"),
            your_healing: you.map(|s| s.healing_done).unwrap_or(0),
            your_damage_taken: enc.your_damage_taken(),
            your_deaths: you.map(|s| s.deaths).unwrap_or(0),
            charm_uptime: enc.charm_uptime(),
            charm_breaks: enc.charm_breaks(),
            kills: enc
                .deaths
                .iter()
                .filter(|d| d.killer.as_deref() == Some(self.player.as_str()))
                .count(),
            loot_count: enc.loot.len(),
            coin_copper: enc.coin_copper,
            // From the fight's own midpoint: a fight that straddles a respec is
            // labelled whichever build it mostly was, matching how levels do it.
            build: self.build_label(enc.start + (enc.end - enc.start) / 2),
            difficulty: enc
                .zone
                .as_deref()
                .map(norrlog_core::lockout::difficulty_of)
                .unwrap_or(0),
            meter: if with_meter {
                self.meter_for(enc)
            } else {
                Vec::new()
            },
            // These travel with the meter: they are detail-view data, and
            // computing them for every row of a thousand-fight list would cost
            // more than the list itself.
            outgoing_groups: if with_meter {
                Self::group_outgoing(enc)
            } else {
                Vec::new()
            },
            resists: if with_meter {
                enc.resist_tallies()
            } else {
                Vec::new()
            },
            mobs: if with_meter {
                enc.per_mob()
            } else {
                Vec::new()
            },
            tick_series: if with_meter {
                Self::tick_series(enc)
            } else {
                TickSeries::default()
            },
        }
    }

    /// Fold the fight's per-actor buckets into the four sides the chart draws.
    ///
    /// The side each actor is on is decided here, from the same three flags
    /// [`Self::meter_for`] reads, and not when the hit landed. That is the
    /// whole reason `dealt_ticks` is kept per actor: `damaged_by_you` — which
    /// is what makes a creature an enemy — is set *by* hits, so a mob's side
    /// is not yet known at the moment of its first swing, and a chart that
    /// decided as it went would put the first ten seconds of a mob's damage
    /// on the ally line and the rest on the enemy one.
    ///
    /// A charmed pet's damage counts as yours for the whole fight here, where
    /// the meter counts only what it dealt while held. The difference is
    /// deliberate and small: the meter is apportioning credit, and this is
    /// drawing what was happening. A charm that breaks mid-pull is a spike on
    /// the incoming line at the same moment, which is the more useful way to
    /// see it than a silent gap in the pet line.
    fn tick_series(enc: &Encounter) -> TickSeries {
        let seconds = enc
            .dealt_ticks
            .values()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .max(enc.taken_ticks.len())
            // The fight's own length, so a pull that ends in ten seconds of
            // nobody hitting anything draws those ten seconds rather than
            // stopping at the last swing and looking shorter than it was.
            .max(if enc.ticks_retained {
                enc.duration() as usize
            } else {
                0
            })
            .min(norrlog_core::encounter::TICKS_MAX_SECONDS);
        if !enc.ticks_retained || seconds == 0 {
            return TickSeries::default();
        }
        let mut out = TickSeries {
            retained: true,
            you: vec![0; seconds],
            pets: vec![0; seconds],
            allies: vec![0; seconds],
            incoming: vec![0; seconds],
        };
        let add = |into: &mut Vec<u32>, from: &[u32]| {
            for (i, v) in from.iter().enumerate().take(into.len()) {
                into[i] = into[i].saturating_add(*v);
            }
        };
        for (key, run) in &enc.dealt_ticks {
            let Some(st) = enc.actors.get(key) else {
                continue;
            };
            let lane = if key == "you" {
                &mut out.you
            } else if st.is_yours() || st.summoned {
                &mut out.pets
            } else if st.damaged_by_you {
                // An enemy. Its output is on the incoming line only insofar
                // as it landed on you, which `taken_ticks` already holds --
                // what it did to everybody else is not this chart's subject.
                continue;
            } else {
                &mut out.allies
            };
            add(lane, run);
        }
        add(&mut out.incoming, &enc.taken_ticks);
        out
    }

    /// Split your output into Spell / Melee / Other, biggest group first and
    /// biggest ability first within each.
    ///
    /// Thirty ability rows in one flat list does not answer "where is my damage
    /// coming from"; three groups do, and the detail is still there inside them.
    fn group_outgoing(enc: &Encounter) -> Vec<AbilityGroup> {
        let Some(you) = enc.actors.get("you") else {
            return Vec::new();
        };
        // The fight's own length, which is what `enc.dps("you")` divides by.
        // Sharing the denominator is the whole point: the groups then sum to
        // the DPS already on the card, and a reader can subtract.
        let seconds = enc.duration() as f64;
        let mut groups: std::collections::HashMap<&'static str, Vec<GroupedAbility>> =
            std::collections::HashMap::new();
        for (name, a) in &you.by_ability {
            if a.total == 0 {
                continue;
            }
            groups
                .entry(norrlog_core::encounter::ability_group(
                    &a.kind,
                    a.self_inflicted,
                ))
                .or_default()
                .push(GroupedAbility {
                    name: name.clone(),
                    damage: a.total,
                    hits: a.hits,
                    crits: a.crits,
                    max: a.max,
                    average: a.average(),
                    casts: a.casts,
                    share: 0.0,
                    dps: a.total as f64 / seconds,
                });
        }
        let total: u64 = you.by_ability.values().map(|a| a.total).sum();
        let mut out: Vec<AbilityGroup> = groups
            .into_iter()
            .map(|(group, mut abilities)| {
                abilities.sort_by(|a, b| b.damage.cmp(&a.damage).then_with(|| a.name.cmp(&b.name)));
                let damage: u64 = abilities.iter().map(|a| a.damage).sum();
                for a in abilities.iter_mut() {
                    a.share = if damage == 0 {
                        0.0
                    } else {
                        a.damage as f64 / damage as f64
                    };
                }
                AbilityGroup {
                    group: group.to_string(),
                    damage,
                    share: if total == 0 {
                        0.0
                    } else {
                        damage as f64 / total as f64
                    },
                    dps: damage as f64 / seconds,
                    abilities,
                }
            })
            .collect();
        out.sort_by_key(|g| std::cmp::Reverse(g.damage));
        out
    }

    /// Produce the current snapshot.
    ///
    /// `recent_limit` bounds the encounter list; the historical browser pages
    /// through the full set via the REST API instead.
    pub fn snapshot(&self, recent_limit: usize) -> Snapshot {
        let now = self.now();

        let stated = self.classes.stated_class(now);
        let classes = self
            .classes
            .current_trio(now, 24 * 3600)
            .into_iter()
            .map(|c: ClassScore| ClassInfo {
                stated: stated == Some(c.class),
                name: c.class.name().to_string(),
                abbrev: c.class.abbrev().to_string(),
                score: c.score,
                share: c.share,
                reasons: c.top_reasons,
            })
            .collect();

        let to_info = |b: norrlog_core::ActiveBuff| BuffInfo {
            spell_id: b.spell_id,
            remaining: b.remaining(now),
            total: b.expires.map(|e| e - b.started),
            overrun: b.overrun(now),
            confidence: b.confidence,
            permanent: b.permanent,
            is_aura: b.is_aura(),
            category: serde_json::to_value(b.category)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_else(|| "other".to_string()),
            mark: b.mark.map(|m| match m {
                BuffMark::Aura => "aura".to_string(),
                BuffMark::Permanent => "permanent".to_string(),
            }),
            refreshes: b.refreshes,
            beneficial: b.beneficial,
            name: b.name,
        };
        let buffs: Vec<BuffInfo> = self
            .resolver
            .active_buffs(now)
            .into_iter()
            .map(to_info)
            .collect();
        let auras: Vec<BuffInfo> = self
            .resolver
            .active_auras(now)
            .into_iter()
            .map(to_info)
            .collect();
        let debuffs = self
            .resolver
            .active_debuffs(now)
            .into_iter()
            .map(to_info)
            .collect();
        let class_panel = self.class_panel(now, &buffs, &auras);

        // Include the fight in progress. Counting only completed encounters
        // leaves every headline figure frozen for the whole of a long boss
        // fight — exactly when they are being watched.
        let in_progress = self.tracker.current();
        let mut totals = Totals {
            encounters: self.encounters.len() + usize::from(in_progress.is_some()),
            ..Default::default()
        };
        totals.sessions = self.sessions();
        totals.played_seconds = self.played_seconds();
        totals.coin_copper = self.coin_from_corpses;
        totals.coin_from_sales_copper = self.coin_from_sales;
        totals.coin_total_copper = self.coin_from_corpses + self.coin_from_sales;
        // The settled fights are summed already; what is left to add is the
        // newest (late loot can still reach it) and the one in progress. A
        // sum that does not match (an engine read back without `adopt`) is
        // not used, and every fight is added instead.
        let mut sums = FightSums::default();
        let unsettled = if self.settled_count < self.encounters.len() {
            sums = self.settled;
            &self.encounters[self.settled_count..]
        } else {
            &self.encounters[..]
        };
        for e in unsettled.iter().chain(in_progress) {
            sums.add(e, &self.player);
        }
        sums.into_totals(&mut totals);

        // The newest encounter carries its meter so the overlay's idle mode can
        // keep the last fight on screen between pulls; the rest stay light,
        // since a full meter per row would bloat every push.
        let recent = self
            .encounters
            .iter()
            .rev()
            .take(recent_limit)
            .enumerate()
            .map(|(i, e)| self.summarise(e, i == 0))
            .collect();

        Snapshot {
            player: self.player.clone(),
            level: {
                let r = self.class_level_report();
                r.effective.unwrap_or_else(|| self.resolver.level())
            },
            level_cap: self.class_levels.cap(),
            levelling: self.class_level_report().levelling,
            zone: self.tracker.current_zone().map(str::to_string),
            zone_place: self
                .tracker
                .current_zone()
                .map(|z| norrlog_core::zone::Zone::parse(z).name),
            classes,
            current: self.tracker.current().map(|e| self.summarise(e, true)),
            recent,
            session_motes: {
                // Cheapest tier first, which is the order they are earned in
                // and the order the desktop panel uses.
                let mut v: Vec<(String, u64)> = self
                    .session_motes
                    .iter()
                    .map(|(k, n)| (k.clone(), *n))
                    .collect();
                v.sort_by(|a, b| mote_tier(&a.0).cmp(&mote_tier(&b.0)).then(a.0.cmp(&b.0)));
                v
            },
            session_motes_total: self.session_motes.values().sum(),
            session_seconds: (self.last_timestamp - self.session_start).max(0),
            buffs,
            auras,
            debuffs,
            on_others: self.on_others.report(now),
            combat_text: self.combat_text.recent(),
            combat_seq: self.combat_text.seq(),
            exp: ExpSummary {
                percent: self.xp_percent(),
                counted_percent: self.exp.current_percent(),
                calibrated: self.xp_bar_applies(),
                kills: self.exp.current_record().kills,
                kills_to_next_level: self.kills_to_next_level(),
                rate_per_hour: self.exp.current_rate_per_hour(now),
                seconds_to_next_level: self.seconds_to_next_level(now),
                aa_earned: self.exp.aa_earned(),
                aa_spent: self.exp.aa_spent_total(),
                aa_unspent: self.exp.aa_unspent(),
                aa_per_hour: self.exp.aa_per_hour(now, AA_RATE_WINDOW),
                aa_potion_charges: self.exp.aa_potion_charges(),
                aa_potion_active: self.exp.aa_potion_likely_active(),
            },
            totals,
            log_time: self.last_timestamp,
            live: self.live,
            log_missing: self.log_missing,
            alerts: self
                .alerts
                .since(self.alerts.seq().saturating_sub(SNAPSHOT_ALERTS)),
            alert_seq: self.alerts.seq(),
            class_panel,
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod screenshot_notice_tests;
