//! The types the engine reports in: fight summaries, meters, class panels,
//! alerts and the rest. They serialise to the JSON the Norrlog daemon serves,
//! so they are also the daemon's wire types, shared by the daemon and every
//! client.
//!
//! The daemon serialises these and clients deserialise them, so the two cannot
//! drift: a field renamed here is renamed on both sides at once, and a client
//! built against an older copy is refused by [`API_VERSION`] rather than left
//! to misread a payload. Until this crate the API was shaped for one
//! JavaScript renderer — ninety-odd responses built with `json!` and a socket
//! that said only "something changed" — which was fine for that renderer and
//! would have meant every Rust client re-declaring the same structs by hand.
//!
//! The parser's own endpoints move onto types here as each tab is ported;
//! the untyped ones keep working meanwhile.

pub mod pidfile;

/// A fingerprint of this crate's sources, for telling whether something
/// saved from an earlier build was read by the same code.
pub const SOURCE_HASH: u64 = match u64::from_str_radix(env!("NORRLOG_SOURCE_HASH"), 16) {
    Ok(h) => h,
    Err(_) => panic!("build.rs writes NORRLOG_SOURCE_HASH as hex"),
};

use serde::{Deserialize, Serialize};

/// What `/api/hello` names itself, so a client can tell this daemon from
/// anything else that happens to hold the port.
pub const IDENTITY: &str = "norrlogd";

/// What the daemon called itself before the rename to Norrlog. A daemon of
/// the old build may still be running, or be what an installed collector
/// starts, so it is still recognised for one release.
pub const OLD_IDENTITY: &str = "eqlparserd";

/// Bumped when a type here changes incompatibly. A client refuses a daemon
/// whose number differs from its own and says which side to update.
pub const API_VERSION: u32 = 1;

/// `GET /api/hello`: who this daemon is and what it is following.
///
/// The first thing every client asks, and the only endpoint guaranteed to keep
/// its shape across API versions — so a client too old or too new can still
/// read enough of it to say so.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    /// Always [`IDENTITY`].
    pub identity: String,
    /// The daemon's crate version.
    pub version: String,
    /// The daemon's [`API_VERSION`].
    pub api_version: u32,
    /// The daemon's process id, for a client that must stop it.
    pub pid: u32,
    /// The port it serves on.
    pub port: u16,
    /// When the daemon started, Unix seconds.
    pub started_at: i64,
    /// `everquest-legends` or `everquest`: never pool the two.
    pub game: String,
    /// The log being followed.
    pub log: String,
    /// From the log's filename; empty when it carries none.
    pub character: String,
    /// The server, from the log's filename; empty when it carries none.
    pub server: String,
    /// The game install, when known.
    pub game_dir: Option<String>,
    /// Clients holding a socket open right now (`/ws` or `/api/events`).
    pub clients: usize,
    /// Seconds the daemon waits, once the last client has gone and nothing
    /// has been asked of it, before exiting. `None` when it never does.
    pub idle_exit_secs: Option<u64>,
    /// The log's clock minus this machine's, in seconds, once a live line has
    /// been seen to measure it; `None` before. The client writes local wall
    /// time with no zone, so anything pairing a log timestamp with a file's
    /// mtime needs this --- the collector filing a screenshot taken while it
    /// was closed, for one. Added within API 1: defaulted, so a client that
    /// predates it and a daemon that predates it both still read the other.
    #[serde(default)]
    pub clock_offset: Option<i64>,
    /// Where the followed character is, as a place name: the zone with any
    /// instance mode or tier parsed off.
    /// `None` before the log has said, and from daemons older than the field.
    #[serde(default)]
    pub zone: Option<String>,
    /// How far the initial parse of the log has got, while it runs; `None`
    /// once the daemon is following live, and from daemons older than the
    /// field. A daemon on its first parse answers only this: everything else
    /// waits for the parse.
    #[serde(default)]
    pub parsing: Option<ParseProgress>,
}

/// Bytes of the log the initial parse has read, of how many.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseProgress {
    pub read: u64,
    pub total: u64,
}

impl ParseProgress {
    /// Whole percent, 0 to 100.
    pub fn percent(&self) -> u64 {
        (self.read.min(self.total) * 100)
            .checked_div(self.total)
            .unwrap_or(0)
    }
}

impl std::fmt::Display for ParseProgress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const MB: u64 = 1024 * 1024;
        write!(
            f,
            "{}% ({} of {} MB)",
            self.percent(),
            self.read / MB,
            self.total.div_ceil(MB)
        )
    }
}

/// One thing that happened, pushed on `/api/events` as it happens.
///
/// Only live lines produce events. The initial parse replays the whole log,
/// and announcing three months of zone changes to a client that has just
/// connected would be noise, not news.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// A zone-in line. The parsed place name, `None` when the client's text
    /// did not parse to one.
    ZoneChanged { zone: Option<String>, raw: String },
    /// This stream fell behind and `count` events were dropped before it
    /// could be sent them. Whatever a client keeps from events may be
    /// missing some: read it again from the API.
    Missed {
        /// How many events were dropped.
        count: u64,
    },
}

/// A panel another app asks the overlay to draw: `PUT /api/panels/{id}`.
///
/// The overlay's extension slot. The daemon stores and serves it and knows
/// nothing of what it says, so an app can put its prompt over the game
/// without the daemon taking on that app's job. A panel lapses `ttl_secs`
/// after it was last put, so an app that closes or crashes takes its panel
/// with it; an app keeps one up by putting it again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Panel {
    pub title: String,
    /// A short line beside the title: counts, mostly.
    #[serde(default)]
    pub meta: String,
    pub rows: Vec<PanelRow>,
    /// Seconds the panel stays without being put again. Clamped to 5..=600.
    #[serde(default = "Panel::default_ttl")]
    pub ttl_secs: u32,
}

impl Panel {
    pub const fn default_ttl() -> u32 {
        60
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PanelRow {
    /// Left: the name of the thing.
    pub name: String,
    /// Right: what about it.
    #[serde(default)]
    pub value: String,
    /// An optional second line, left and right, in the quieter style.
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub note_value: Option<String>,
    /// Drawn in the highlight colour: something only you know.
    #[serde(default)]
    pub highlight: bool,
}

/// `GET /api/panels`: every panel still up, oldest put first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Panels {
    pub panels: Vec<PanelUp>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PanelUp {
    pub id: String,
    #[serde(flatten)]
    pub panel: Panel,
}

/// `GET /api/update/latest`: the newest published release of the app, as
/// the project's GitHub releases list it. The daemon asks, because it has
/// the TLS stack the app is built without.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LatestRelease {
    /// `None` when there is no published release, or none could be read.
    pub release: Option<Release>,
    /// Why none could be read; `None` when there simply is none yet.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Release {
    /// The tag, such as `v0.2.0`.
    pub tag: String,
    pub name: String,
    /// The release notes, as written (Markdown).
    pub notes: String,
    /// The release's page, for a browser.
    pub url: String,
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub size: u64,
}

/// `POST /api/update/fetch`: download one file of a release, and its
/// signature, for the app to check and install.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FetchUpdate {
    pub tag: String,
    pub asset: String,
}

/// Where a fetched update was put. Nothing about it is trusted yet: the app
/// checks the signature against the key it was built with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FetchedUpdate {
    pub path: String,
    /// The `.minisig` file's text.
    pub signature: String,
}

/// What a non-2xx answer carries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
}

// Loot: `GET /api/loot[?session=1]` and `GET /api/loot/item?item=…`. Moved
// here from the daemon's engine, which writes them.

/// `GET /api/loot`, every item or (`?session=1`) this session's.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LootList {
    pub total: usize,
    pub items: Vec<LootTally>,
    /// When the current session began, in the log's clock; 0 before one has.
    /// Always reported, so a client can label the session from either list.
    pub session_start: i64,
    pub session_coin_copper: u64,
}

/// Coin of each kind, in copper. `income` is everything but `spent`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoinSplit {
    /// Off corpses, a group's split included.
    pub corpse: u64,
    /// Items sold as they were looted.
    pub autosold: u64,
    /// Items sold to a merchant.
    pub merchant: u64,
    /// Paid to merchants.
    pub spent: u64,
    pub income: u64,
}

/// One day's coin, for the history.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoinDay {
    /// The date, `YYYY-MM-DD`, in the log's (the player's) clock.
    pub date: String,
    pub income: u64,
    pub spent: u64,
}

/// Coin made in one zone, all time.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoinZone {
    pub zone: String,
    pub income: u64,
}

/// `GET /api/coin`: this session's coin and rate, and the followed log's
/// totals.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CoinReport {
    /// When the session began and the log's clock now; 0 before a session.
    pub session_start: i64,
    pub now: i64,
    pub session: CoinSplit,
    /// Income per hour over the session, once it is five minutes old.
    pub per_hour: Option<u64>,
    /// Income in the last hour of the log's clock.
    pub last_hour: u64,
    /// The followed log, as far as it has been read.
    pub all_time: CoinSplit,
    /// The first coin on file, in the log's clock.
    pub since: Option<i64>,
    /// The last fourteen days with any coin, newest first.
    pub days: Vec<CoinDay>,
    /// The zones that paid best, most first.
    pub zones: Vec<CoinZone>,
    /// True when [`Self::all_time`] (and [`Self::since`]) cover only the
    /// window the log was loaded from, not the whole log, so the figure is a
    /// floor.
    #[serde(default)]
    pub partial: bool,
}

/// Everything the log can say about one item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LootDetail {
    pub item: String,
    /// Items received. A stack of five counts as five.
    pub total: u64,
    /// Times it dropped and you took it. A stack of five counts as one.
    pub drops: u64,
    /// Times it dropped and you left it on the corpse. `drops + left` is how
    /// often it was seen at all. In live EverQuest, with no auto-sell, it is
    /// usually the larger of the two. 0 from older daemons.
    #[serde(default)]
    pub left: u64,
    pub first_seen: i64,
    pub last_seen: i64,
    /// Who dropped it, most drops first.
    pub sources: Vec<LootSource>,
    /// Where it was seen dropping: (zone, sightings, taken and left).
    pub zones: Vec<(String, u64)>,
    pub kept: u64,
    pub sold: u64,
    pub stored: u64,
    pub transmuted: u64,
    /// Sale proceeds across every time it was auto-sold.
    pub sold_total_copper: u64,
    pub sales: u64,
    pub best_sale_copper: u64,
    /// Stack sizes it arrived in: (size, times). Anything other than a single
    /// `(1, n)` means the item stacks, which is worth seeing.
    pub stacks: Vec<(u64, u64)>,
}

/// One creature's record of dropping an item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LootSource {
    pub mob: String,
    /// Times this creature dropped it and you took it.
    pub drops: u64,
    /// Times it dropped and you left it on the corpse. Still the creature
    /// dropping it, which is what a rate is about. 0 from older daemons.
    #[serde(default)]
    pub left: u64,
    /// Items received from it in total.
    pub quantity: u64,
    /// Times this creature died in a fight of yours — the denominator.
    pub kills: u64,
    /// `(drops + left) / kills`: sightings per kill. Both go on top, because
    /// the question is how often the creature drops the item, not how often
    /// you fancied picking it up.
    ///
    /// Not a probability, and it can exceed 1: the client writes one line per
    /// slot on the corpse, so a creature that drops two of an item yields two
    /// sightings from one kill. Two per kill is what happened, so the apps
    /// show it as "per kill", not a percentage. A floor the other way: a
    /// corpse you never opened still counts as a kill. `None` when no kill of
    /// this creature was observed, rather than a fabricated certainty.
    pub rate: Option<f64>,
    pub zones: Vec<String>,
    pub last: i64,
    /// The instance mode this row is about: `open`, `solo`, `group` or
    /// `instance`, or empty when the drop happened outside any fight with a
    /// zone, which leaves its tier unknown.
    ///
    /// A creature at two tiers is two rows. Its loot and its kill count both
    /// differ between them, and one rate over the pair would describe
    /// neither. Empty from older daemons.
    #[serde(default)]
    pub mode: String,
    /// The instance tier, 0 in the open world.
    #[serde(default)]
    pub difficulty: u8,
}

/// A looted item aggregated across the log.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LootTally {
    pub item: String,
    /// Quantity actually taken. Zero for an item only ever left behind.
    pub count: u64,
    /// Times it was seen on a corpse and left there. In live EverQuest most
    /// of what drops is not picked up, so a list built on `count` alone is
    /// what you fancied carrying, not what the creatures dropped. 0 from
    /// older daemons.
    #[serde(default)]
    pub left: u64,
    pub sources: Vec<String>,
    pub last_seen: i64,
    pub sold_total_copper: u64,
    /// How many of this item met each fate. The same item is routinely both
    /// kept and auto-sold across a log, so this is a breakdown rather than a
    /// single verdict.
    pub kept: u64,
    pub sold: u64,
    pub stored: u64,
    pub transmuted: u64,
    /// Containers it was auto-routed into.
    pub stored_in: Vec<String>,
    /// Items it was combined into on pickup.
    ///
    /// Kept apart from `stored_in` because the two are different facts that
    /// happen to share a field in the log line: "Dragon Hoard" is where an
    /// item sits, "Whitened Treant Fists +2" is what it became. Two items in
    /// this log met both fates, and merging them read as nonsense.
    pub transmuted_into: Vec<String>,
}

// ---------------------------------------------------------------------------
// Sky: `GET /api/sky`, the Plane of Sky quests (EverQuest Legends).

// Bestiary: `GET /api/bestiary` is core's report, merged across the
// followed character's logs (its aliases' and older logs too), with what was
// seen on each creature's corpse.
pub use norrlog_core::bestiary::{
    BestiaryReport, ConsideredLevel, CreatureKind, MeleeAgainst, NpcCast, NpcDrop, NpcProfile,
};
pub use norrlog_core::crawl::{CrawlGroup, CrawlRun, LiveCrawl};
/// `GET /api/lockouts`: the raid grid by tier, and the weekly void rewards.
pub use norrlog_core::lockout::{
    LockoutCell, LockoutReport, Reincarnation, ReincarnationStep, VoidCurrency, VoidGrant, VoidTask,
};
pub use norrlog_core::rare::RareTimer;
pub use norrlog_core::skyquest::{
    BossKills, GiverLine, IslandProgress, SkyItemProgress, SkyQuestProgress, SkyReport,
};

/// `GET /api/sky`: the quests, and the inventory dump that topped up what
/// is held, if one was read.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkyReply {
    #[serde(flatten)]
    pub report: SkyReport,
    /// The followed character's `/outputfile inventory` dump, when there is
    /// one. A held count is the larger of what the log accounts for and
    /// what the dump lists.
    #[serde(default)]
    pub inventory: Option<SkyInventory>,
}

/// The inventory dump a Sky reply read.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SkyInventory {
    /// The file's name.
    pub file: String,
    /// Seconds since it was written, by this machine's clock.
    pub age_seconds: Option<u64>,
    /// Sky items it lists that the log alone did not account for.
    pub added: u32,
}

pub use norrlog_core::achievements::{Objective, SlayerEntry};

/// `GET /api/slayer`: the slayer achievements of the followed character,
/// from its achievements dumps, closest to done first.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SlayerReply {
    /// The dumps read, newest first: one per name of the character.
    pub files: Vec<DumpFile>,
    pub entries: Vec<SlayerEntry>,
}

/// One dump file a reply read.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DumpFile {
    pub file: String,
    /// Seconds since it was written, by this machine's clock.
    pub age_seconds: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tag is part of the contract: a client in another language reads
    /// `"type": "zone_changed"`, and a rename here would break it silently.
    #[test]
    fn events_are_tagged_in_snake_case() {
        let e = Event::ZoneChanged {
            zone: Some("East Commonlands".into()),
            raw: "East Commonlands".into(),
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["type"], "zone_changed");
        assert_eq!(
            serde_json::to_value(Event::Missed { count: 3 }).unwrap(),
            serde_json::json!({"type": "missed", "count": 3})
        );
        // A hello from before `clock_offset` existed still reads.
        let old = r#"{"identity":"norrlogd","version":"0.1.0","api_version":1,"pid":1,"port":1,
            "started_at":0,"game":"g","log":"l","character":"","server":"","game_dir":null,
            "screenshots_dir":null,"clients":0,"idle_exit_secs":null}"#;
        assert_eq!(
            serde_json::from_str::<Hello>(old).unwrap().clock_offset,
            None
        );
        assert_eq!(serde_json::from_str::<Hello>(old).unwrap().zone, None);
        for e in [e, Event::Missed { count: 3 }] {
            let back: Event = serde_json::from_value(serde_json::to_value(&e).unwrap()).unwrap();
            assert_eq!(back, e);
        }
    }
}

/// `GET /api/daemon-log?since=N`: what the daemon has written to stderr,
/// from line `since` on.
///
/// Served by the daemon itself because nothing else is guaranteed to have
/// it: a daemon one app started outlives that app, and whoever opens a log
/// view later is not its parent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonLog {
    pub lines: Vec<DaemonLogLine>,
    /// Pass back as `since` to get only what came after.
    pub next: u64,
    /// Whether lines older than `since` had already been dropped.
    pub dropped: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonLogLine {
    pub seq: u64,
    pub text: String,
}

// ---- Dashboard --------------------------------------------------------------

/// `GET /api/session?scope=session|zone`: every fight since the session
/// began (or in this zone), merged into one.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionReply {
    pub summary: EncounterSummary,
    pub fights: usize,
    /// Seconds of combat, the denominator behind every rate in `summary`.
    pub combat_seconds: i64,
    pub session_start: i64,
}

// ---- Settings ---------------------------------------------------------------

/// `GET /api/logs`: the logs beside the followed one, and whose history is on
/// file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogsReply {
    pub dir: Option<String>,
    pub current: String,
    /// Null until the history database has been opened.
    pub following: Option<Following>,
    pub characters: Vec<KnownCharacter>,
    /// Most recently written first.
    pub logs: Vec<LogFile>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Following {
    pub character: Option<String>,
    pub server: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KnownCharacter {
    pub character: String,
    pub server: Option<String>,
    pub kills: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogFile {
    pub path: String,
    pub name: String,
    pub character: Option<String>,
    pub server: Option<String>,
    pub bytes: u64,
    /// Unix seconds.
    pub modified: i64,
    pub current: bool,
}

/// `GET /api/logs/status`: every log in the folder and how far behind each is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogsStatusReply {
    pub dir: Option<String>,
    /// Seconds between sweeps of the logs that are not followed.
    pub every: Option<u64>,
    /// Why nothing was looked at, when nothing was.
    pub why: Option<String>,
    /// Worst gap first.
    pub logs: Vec<LogStatusRow>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogStatusRow {
    pub path: String,
    pub name: String,
    pub player: String,
    pub server: String,
    pub followed: bool,
    pub bytes: u64,
    pub parsed: u64,
    pub behind: u64,
    pub last_seen: i64,
}

// ---- Encounters -----------------------------------------------------------

/// `GET /api/encounters`: one page of fights, newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EncounterPage {
    /// Fights matching the filters, of which this is `offset..`.
    pub total: usize,
    pub offset: usize,
    pub encounters: Vec<EncounterBrief>,
}

/// A fight as the list shows it. The daemon sends more (meters, tick series
/// and the like, empty in a list); a client reading a list needs only this.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EncounterBrief {
    pub id: u64,
    /// Named after whichever creature took the most damage; the rest are
    /// "+N more".
    pub title: String,
    /// Everything fought, hardest-hit first: what `title` hides, and what
    /// `search` matches.
    #[serde(default)]
    pub opponents: Vec<String>,
    pub zone: Option<String>,
    pub start: i64,
    pub end: i64,
    pub duration: i64,
    /// Both sides' damage, so not a meter's headline.
    pub total_damage: u64,
    pub damage_to_enemies: u64,
    pub your_damage: u64,
    pub your_dps: f64,
    pub your_healing: u64,
    pub your_damage_taken: u64,
    pub your_deaths: u64,
    pub kills: usize,
    pub loot_count: usize,
    pub coin_copper: u64,
    /// The class trio active at the time, e.g. "WAR/DRU/BRD".
    pub build: String,
    /// Instance tier from the zone name: 0 open world to 4 Refined.
    pub difficulty: u8,
}

/// `GET /api/mobs`: the same history, one row per creature.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MobPage {
    pub total: usize,
    pub offset: usize,
    pub mobs: Vec<MobRow>,
}

/// One creature within one fight: "how did I do against a skeletal monk".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MobRow {
    /// The fight it belongs to, so a row still opens the whole encounter.
    pub encounter_id: u64,
    pub name: String,
    pub zone: Option<String>,
    pub start: i64,
    /// The *fight's* duration. A creature inside a pull has no clock of its
    /// own: the log records when an actor last acted but never when it first
    /// did, and the timeline does not name targets. Reporting a share of the
    /// fight's seconds as "its" duration, or dividing damage by it to make a
    /// per-mob DPS, would be inventing the denominator. `shared_with` says
    /// how far off the fight's own figures are instead.
    pub duration: i64,
    pub build: String,
    pub difficulty: u8,
    pub damage_done_to_it: u64,
    pub damage_it_did: u64,
    pub kills: u32,
    pub loot: usize,
    pub resists: u64,
    /// Other creatures in the same fight. 0 means this row *is* the fight.
    pub shared_with: usize,
}

// ---------------------------------------------------------------------------
// One fight in full: `GET /api/encounters/{id}`, and the live meter in the
// snapshot. Moved here from the daemon's engine so the GPUI parser reads the
// detail through the same structs the daemon writes it with.

pub use norrlog_core::encounter::{
    AbilityStats, ActorStats, DeathRecord, Encounter, IncomingHit, LootRecord, MobBreakdown,
    Outcome, ResistTally, TimelineEffect, TimelineEvent, TimelineMark, DEATH_WINDOW,
};

/// `GET /api/procs`: how often each proc fired, per minute of combat.
pub use norrlog_core::procs::{ProcKind, ProcReport, ProcRow};

// ---------------------------------------------------------------------------
// Two parts of the snapshot (`/ws`, `GET /api/snapshot`) that the Character
// and Classes tabs read. Moved here from the daemon's engine.

/// Detected class with supporting evidence.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassInfo {
    pub name: String,
    pub abbrev: String,
    pub score: f32,
    pub share: f32,
    pub reasons: Vec<String>,
    /// True when the game named this class (a `/who` row, or in live
    /// EverQuest the class channel) rather than it being read off the
    /// evidence. A share is how much of the evidence pointed one way;
    /// beside a line that says the word outright it is not a confidence in
    /// anything, so the apps say "stated" instead. Absent from older
    /// daemons, which read as not stated.
    #[serde(default)]
    pub stated: bool,
}

/// Career totals across every parsed encounter.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Totals {
    /// Fights, the one in progress included.
    pub encounters: usize,
    /// Every point dealt by both sides. Includes enemies hitting you, so it is
    /// not the figure a damage meter usually wants.
    pub total_damage: u64,
    /// Damage your side put into the enemy — the meaningful headline number.
    pub damage_to_enemies: u64,
    /// Damage you dealt, summed over every fight.
    pub your_damage: u64,
    /// Healing you did, summed over every fight.
    pub your_healing: u64,
    /// Damage you took, summed over every fight.
    pub your_damage_taken: u64,
    /// Creatures the log says you killed.
    pub kills: usize,
    /// Times you died inside a fight.
    pub deaths: u64,
    /// Items looted while a fight was open or just after it closed.
    pub items_looted: usize,
    /// Sessions seen in this log, and the seconds spent inside them. The
    /// denominator for any "per hour" figure, since the log's own span counts
    /// the days the game was closed.
    #[serde(default)]
    pub sessions: u32,
    /// Seconds of play: the sum of gaps between lines shorter than 30
    /// minutes, so a night with the game closed is not counted.
    #[serde(default)]
    pub played_seconds: i64,
}

// Class levels: `GET /api/class-levels`, core's own types.

pub use norrlog_core::classlevel::{ClassLevel, ClassLevelReport, LevelSource};

/// The 16 classes, in the order the spell file lists their levels.
pub use norrlog_core::class::{Class, CLASS_CANNOT_CAST};

// ---------------------------------------------------------------------------
// `GET /api/spell?name=…`: a spell's hover card, from the spell file.

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SpellLookup {
    #[serde(default)]
    pub name: String,
    /// `local` (the spell file) or `unknown` (no card).
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub local: Option<LocalSpell>,
}

/// What the daemon's own spell file says.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LocalSpell {
    #[serde(default)]
    pub id: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub is_charm: bool,
    /// Level per class in `Class::ALL` order; `CLASS_CANNOT_CAST` for never.
    #[serde(default)]
    pub classes: Vec<u8>,
}

/// `GET /api/encounters/{id}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncounterDetail {
    pub summary: EncounterSummary,
    pub encounter: Encounter,
    /// Creatures you charmed in this fight.
    pub charmed_pets: Vec<ActorStats>,
    /// Everything that fought for you, summoned pets included. Kept beside
    /// `charmed_pets` rather than replacing it: uptime and breaks only mean
    /// something for charms.
    pub your_pets: Vec<ActorStats>,
    pub your_damage_with_pets: u64,
}

/// `GET /api/encounters/session`: every fight of this session as one, shaped
/// like a fight's detail. Rates are per second of combat.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionDetail {
    #[serde(flatten)]
    pub detail: EncounterDetail,
    pub fights: usize,
    pub combat_seconds: i64,
    pub session_start: i64,
}

/// One row of a live damage meter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeterRow {
    /// As the log names this actor.
    pub name: String,
    /// The tracker's key: lowercased, `you` for the player.
    pub key: String,
    /// Damage dealt in the fight.
    pub damage: u64,
    /// `damage` per second of the whole fight, not of this actor's time
    /// in it.
    pub dps: f64,
    /// Fraction of the encounter's total damage, 0.0–1.0. Drives bar widths.
    pub share: f64,
    /// Healing done, and its share of all healing in the fight.
    pub healing: u64,
    /// Healing per second of the whole fight.
    pub hps: f64,
    /// Share of all healing in the fight, 0.0–1.0.
    pub heal_share: f64,
    /// Damage absorbed, and its share of all damage absorbed.
    pub damage_taken: u64,
    /// Share of all damage taken in the fight, 0.0–1.0.
    pub taken_share: f64,
    /// Healing landed on this actor, from anyone.
    pub healing_received: u64,
    /// Combined crit rate across all mechanisms. Diluted by damage shields,
    /// which never crit — prefer `crit_by_kind` when the mechanism matters.
    pub crit_rate: f64,
    /// Per-mechanism crit: (kind, hits, crits, rate).
    pub crit_by_kind: Vec<(String, u64, u64, f64)>,
    /// What produced the crits: (flag, count). `Slay Undead` is a separate
    /// mechanism from an ordinary `Critical` and the melee rate alone cannot
    /// say which one a paladin's biggest hits came from.
    pub crit_by_flag: Vec<(String, u64)>,
    /// Extra-attack and reaction flags, as (flag, swings), most frequent
    /// first — Flurry, Riposte, Rampage, Finishing Blow. Counted over hits and
    /// misses alike; see `ActorStats::swings_by_flag`.
    #[serde(default)]
    pub swings_by_flag: Vec<(String, u64)>,
    /// Killing-blow finishers — Assassinate, Headshot, Decapitate — as (flag,
    /// hits, damage), most damage first. Kept out of `swings_by_flag`: they
    /// are not extra attacks.
    #[serde(default)]
    pub finishers: Vec<(String, u64, u64)>,
    /// Melee swings, the denominator those flags are a rate against.
    #[serde(default)]
    pub melee_swings: u64,
    /// What became of this actor's own swings: (outcome, count), covering
    /// landed, missed, and each way a target turned one aside.
    #[serde(default)]
    pub offence_outcomes: Vec<(String, u64)>,
    /// The same for swings aimed at this actor — its defence.
    #[serde(default)]
    pub defence_outcomes: Vec<(String, u64)>,
    /// Heals cast and how many crit. Kept apart from `crit_rate`, which is
    /// damage: a healer who never swings would otherwise have no crit rate.
    pub heals: u64,
    /// Heals that were critical.
    pub heal_crits: u64,
    /// `heal_crits` over heals, 0.0–1.0; 0 with no heals.
    pub heal_crit_rate: f64,
    /// Overhealing, over the number of heals that stated a pre-cap figure.
    ///
    /// `over_heal_measured` is below `heals` whenever the client wrote only one
    /// number, so this is a floor: the real waste is higher by whatever the
    /// unmeasured heals spilled. The denominator travels with the figure so the
    /// UI cannot present it as a share of all healing.
    pub over_healing: u64,
    /// The full amount the heals were for, before overhealing.
    pub healing_attempted: u64,
    /// Heals whose overheal the log let us measure.
    pub over_heal_measured: u64,
    /// Hits over hits and misses, 0.0–1.0; 0 with no swings.
    pub accuracy: f64,
    /// True when this actor is the logging character.
    pub is_you: bool,
    /// True when the logging character has damaged this actor, i.e. it is an
    /// opponent rather than an ally.
    pub is_enemy: bool,
    /// True when this actor fought for you — charmed or summoned. Takes
    /// precedence over `is_enemy` in the UI: a charmed creature is an enemy by
    /// origin but fights for you, and its damage counts toward your total.
    pub is_pet: bool,
    /// At least two creatures in the fight answered to this name, so the row's
    /// numbers pool them and cannot be read as one creature's. See
    /// `ActorStats::name_shared`.
    #[serde(default)]
    pub name_shared: bool,
    /// When this actor last dealt or took damage, in the log's clock. Compare
    /// against the encounter's `end` for seconds since; see
    /// `ActorStats::last_action`.
    #[serde(default)]
    pub last_action: i64,
    /// Seconds this actor spent stunned in the fight, and the stuns behind it.
    /// Only ever populated for you — the client states nobody else's.
    #[serde(default)]
    pub stunned_seconds: i64,
    /// Stuns that landed on you (only ever counted for you).
    #[serde(default)]
    pub stuns: u32,
    /// Stuns you avoided (only ever counted for you).
    #[serde(default)]
    pub stuns_avoided: u32,
    /// "charmed", "summoned", "pet", or absent when this is not a pet.
    ///
    /// Charmed and summoned are worth telling apart on screen: a charm can
    /// break and a summoned pet cannot, so they demand different amounts of
    /// attention. The plain "pet" is the honest third answer — the creature
    /// fights for you, and nothing in the log says which kind it is. A pet
    /// with a generated name that was never asked `/pet leader` lands here.
    pub pet_kind: Option<String>,
    /// The player this pet fights for, including other people's pets. Absent
    /// for anything that is not a pet.
    pub pet_owner: Option<String>,
    /// "player", "mercenary" or "pet": what this name is, by the user's mark
    /// or by what the log showed it do (`norrlog_core::roster`). Absent when
    /// nothing says, which is every creature you fought.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Whether `role` is the user's mark rather than the log's evidence.
    #[serde(default)]
    pub role_marked: bool,
    /// The class, full name ("Shadow Knight"): yours from what the log says,
    /// anyone else's from the user's mark. Absent when nobody said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// A mercenary's job as the user marked it: "healer", "tank", "melee"
    /// or "caster".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merc_type: Option<String>,
    /// Damage this actor dealt while charmed by you.
    pub pet_damage: u64,
}

/// The sixteen classes as (name, abbreviation), in the game's order, for
/// the meter's class mark and its tag.
pub const CLASSES: [(&str, &str); 16] = [
    ("Warrior", "WAR"),
    ("Cleric", "CLR"),
    ("Paladin", "PAL"),
    ("Ranger", "RNG"),
    ("Shadow Knight", "SHD"),
    ("Druid", "DRU"),
    ("Monk", "MNK"),
    ("Bard", "BRD"),
    ("Rogue", "ROG"),
    ("Shaman", "SHM"),
    ("Necromancer", "NEC"),
    ("Wizard", "WIZ"),
    ("Magician", "MAG"),
    ("Enchanter", "ENC"),
    ("Beastlord", "BST"),
    ("Berserker", "BER"),
];

/// The mercenary jobs as (stored value, menu label, tag).
pub const MERC_TYPES: [(&str, &str, &str); 4] = [
    ("healer", "Healer", "healer"),
    ("tank", "Tank", "tank"),
    ("melee", "Melee DPS", "melee dps"),
    ("caster", "Caster DPS", "caster dps"),
];

/// "ROG" for "Rogue".
pub fn class_abbrev(name: &str) -> Option<&'static str> {
    CLASSES
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, a)| *a)
}

/// A compact view of one fight, for lists and the overlay.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncounterSummary {
    /// Stable for the life of the engine; the key `/api/encounters/{id}` takes.
    pub id: u64,
    /// The main enemy, or a list of them, as the log named them.
    pub title: String,
    /// Everything you fought, hardest-hit first. `title` names one of these
    /// and hides the rest behind "+N more"; this is what makes those findable,
    /// and it is what `search` matches against.
    #[serde(default)]
    pub opponents: Vec<String>,
    /// Where it happened; `None` when the log had not said by then.
    pub zone: Option<String>,
    /// First line of the fight, on the log's clock (see the crate docs:
    /// local wall time read as UTC, not a real instant).
    pub start: i64,
    /// Last line of the fight, on the same clock as `start`.
    pub end: i64,
    /// `end - start` in seconds, at least 1, so per-second rates are
    /// always defined.
    pub duration: i64,
    /// Every point dealt by both sides. Includes enemies hitting you, so it is
    /// not the figure a damage meter usually wants.
    pub total_damage: u64,
    /// Damage your side put into the enemy — the meaningful headline number.
    pub damage_to_enemies: u64,
    /// Damage you dealt in the fight.
    pub your_damage: u64,
    /// `your_damage / duration`.
    pub your_dps: f64,
    /// Your healing per second of the fight.
    pub your_hps: f64,
    /// Healing you did in the fight.
    pub your_healing: u64,
    /// Damage you absorbed. Surfaced alongside output so a fight that went
    /// badly is visible, not just one that went well.
    pub your_damage_taken: u64,
    /// Times you died in the fight.
    pub your_deaths: u64,
    /// Share of the fight your charms held, 0.0–1.0.
    pub charm_uptime: f64,
    /// Times a charm of yours broke during the fight.
    pub charm_breaks: u32,
    /// Creatures the log says you killed in the fight.
    pub kills: usize,
    /// Items looted from it, late loot included.
    pub loot_count: usize,
    /// Coin taken from its corpses, in copper (1p = 1000c).
    pub coin_copper: u64,
    /// The class trio active when this was fought, e.g. "WAR/DRU/BRD".
    ///
    /// Resolved per encounter rather than looked up later: a build changes over
    /// a character's life, so which one fought a given fight is only knowable
    /// from its own timestamp.
    pub build: String,
    /// Instance tier from the zone name — 0 for open world, 4 for Refined.
    pub difficulty: u8,
    /// Populated for the live encounter and on demand; empty in long lists.
    pub meter: Vec<MeterRow>,
    /// Your output grouped by mechanism, populated alongside `meter`.
    #[serde(default)]
    pub outgoing_groups: Vec<AbilityGroup>,
    /// What was shrugged off, populated alongside `meter`.
    #[serde(default)]
    pub resists: Vec<ResistTally>,
    /// Per-creature split, populated alongside `meter`.
    #[serde(default)]
    pub mobs: Vec<MobBreakdown>,
    /// The fight's damage on a time axis, one number per second.
    #[serde(default)]
    pub tick_series: TickSeries,
}

/// Damage per second of the fight, split by side.
///
/// Four runs of the same length, index 0 being the fight's first second, so a
/// reader can add them or subtract them without lining anything up. Every run
/// is zero-filled to the fight's length: a second nobody did anything in is a
/// reading, and leaving it out would draw a lull as a straight line between
/// the peaks either side of it.
///
/// Raw per-second totals, not a smoothed rate. A one-second bucket is spiky
/// enough to be unreadable on its own -- a two-handed swing lands in one
/// second and nothing lands in the next -- so the chart rolls a window over
/// it. Which window is a display choice and belongs where the display is;
/// what happened in each second is a fact and belongs here.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TickSeries {
    /// Whether these describe one continuous fight; see
    /// [`norrlog_core::encounter::Encounter::ticks_retained`].
    pub retained: bool,
    /// Your own damage.
    pub you: Vec<u32>,
    /// Your pets', charmed or summoned.
    pub pets: Vec<u32>,
    /// Everyone else on your side, and their pets.
    pub allies: Vec<u32>,
    /// What landed on you.
    pub incoming: Vec<u32>,
}

/// Your damage under one mechanism — Spell, Melee or Other.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AbilityGroup {
    pub group: String,
    pub damage: u64,
    /// Share of your damage in this fight, 0.0–1.0.
    pub share: f64,
    /// This group's damage over the fight's whole length.
    ///
    /// Over the *fight*, not over the time the group was being used, so the
    /// three groups add up to `your_dps` and can be read against it and
    /// against each other. A melee figure divided by the seconds you were
    /// actually swinging would be a bigger, truer-sounding number that no
    /// longer answers "where is my damage coming from" — it would rank a
    /// weapon you drew twice above the one you held all fight.
    pub dps: f64,
    /// Abilities within the group, biggest first.
    pub abilities: Vec<GroupedAbility>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupedAbility {
    pub name: String,
    pub damage: u64,
    pub hits: u64,
    pub crits: u64,
    pub max: u64,
    pub average: f64,
    /// Times it was cast, which is not `hits`; see [`AbilityStats::casts`](norrlog_core::encounter::AbilityStats::casts).
    /// Zero for anything swung rather than cast.
    pub casts: u64,
    /// Share of its own group, so bars read within the group.
    pub share: f64,
    /// This ability's damage over the fight's whole length.
    ///
    /// Same denominator as [`AbilityGroup::dps`] and for the same reason: a
    /// group's abilities sum to the group, and the groups sum to `your_dps`.
    /// A dot's damage spread over the fight is what it contributed to the
    /// fight; spreading it over its own uptime instead would say something
    /// about the spell rather than about this pull.
    pub dps: f64,
}
// ---------------------------------------------------------------------------
// The class panels.

pub use norrlog_core::class_module::{CooldownState, SongState};
pub use norrlog_core::game::Game;
pub use norrlog_core::on_others::OnOther;

/// What the class module for the character's class shows: the buffs it keeps
/// up, the abilities it times, and its own panel. Carried on the snapshot as
/// `class_panel`, absent when the class has no module or it is switched off.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ClassPanel {
    pub class: String,
    pub about: String,
    #[serde(default)]
    pub buffs: Vec<WatchedBuff>,
    #[serde(default)]
    pub slots: Vec<SlotState>,
    #[serde(default)]
    pub cooldowns: Vec<CooldownRow>,
    /// Which of the panels below this class has: "melody", "backstab",
    /// "on_targets".
    #[serde(default)]
    pub panel: Option<String>,
    #[serde(default)]
    pub melody: Vec<SongState>,
    /// Your slows, malos and dots on whatever you are fighting.
    #[serde(default)]
    pub on_targets: Vec<OnOther>,
    #[serde(default)]
    pub backstab: Option<AbilityShare>,
    /// What other classes put on you, whatever yours: the bard and shaman
    /// epics.
    #[serde(default)]
    pub external: Vec<ExternalTimer>,
}

/// An effect another class's click puts on you, and when it comes next.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExternalTimer {
    /// The spell.
    pub name: String,
    /// "Bard epic".
    pub label: String,
    /// On you now.
    pub up: bool,
    /// Seconds left on you, when it is up and its length is known.
    pub remaining: Option<i64>,
    /// Who cast it last.
    pub caster: Option<String>,
    /// Seconds until that caster can click it again, by its recast; 0 when
    /// it is due. None when no cast has been seen lately.
    pub next_in: Option<i64>,
}

/// A buff the module keeps up, and whether it is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WatchedBuff {
    /// As the module names it, without a rank.
    pub name: String,
    /// The buff that matched, rank and all, when one is up.
    #[serde(default)]
    pub buff: Option<String>,
    #[serde(default)]
    pub remaining: Option<i64>,
    /// Shown as a warning while it is not up.
    #[serde(default)]
    pub warn: bool,
    /// The module's note on it, such as what it does not stack with.
    #[serde(default)]
    pub note: Option<String>,
}

/// One of several buffs that run one at a time, and which is running.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlotState {
    pub label: String,
    #[serde(default)]
    pub running: Option<String>,
    #[serde(default)]
    pub remaining: Option<i64>,
    #[serde(default)]
    pub empty: String,
}

/// An ability's timer, with the module's grouping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CooldownRow {
    #[serde(flatten)]
    pub state: CooldownState,
    #[serde(default)]
    pub group: String,
}

/// One ability's part of your damage in a fight.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AbilityShare {
    pub ability: String,
    pub damage: u64,
    pub hits: u64,
    pub crits: u64,
    /// Of your damage in the fight, 0..1.
    pub share: f64,
    /// Whether the fight is still going.
    #[serde(default)]
    pub live: bool,
    /// Of these hits, the finishers (a rogue's Assassinate): (flag, hits,
    /// damage).
    #[serde(default)]
    pub finishers: Vec<(String, u64, u64)>,
}

// ---------------------------------------------------------------------------
// Alerts: `GET /api/alerts`, `POST /api/alerts`, `POST /api/alerts/delete`
// and the feed, `GET /api/lines?since=N`. Fires ride on the snapshot.

pub use norrlog_core::alert::{with_you, AlertFire, AlertRule, SignalKind, Sound, Trigger};

/// `GET /api/alerts`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlertsReply {
    #[serde(default)]
    pub rules: Vec<AlertRule>,
    /// False when the daemon has no database: rules die with it.
    #[serde(default)]
    pub persisted: bool,
}

/// One line as the alerts view sees it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogLine {
    /// Monotonic, so a client can ask for only what it has not seen.
    pub seq: u64,
    pub at: i64,
    /// The line with the client's timestamp prefix removed.
    pub text: String,
}

/// `GET /api/lines?since=N`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LinesReply {
    #[serde(default)]
    pub lines: Vec<LogLine>,
    #[serde(default)]
    pub live: bool,
}

pub use norrlog_core::zone::{Mode, MAX_TIER, TIER_NAMES};

// ---------------------------------------------------------------------------
// Log search: `GET /api/search`.

/// One line that matched.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    /// 1-based, counted in the file, so a later search can ask for what lies
    /// before it.
    pub line: u64,
    /// The client's timestamp, as written: `Fri Nov 13 13:36:13 2026`. Empty
    /// for a line without one.
    pub stamp: String,
    /// The rest of the line.
    pub text: String,
    /// Where the query matched in `text`, as byte ranges `[start, end)`.
    #[serde(default)]
    pub marks: Vec<[usize; 2]>,
}

/// The newest matches in one log, newest first.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchReply {
    #[serde(default)]
    pub hits: Vec<SearchHit>,
    /// Every match in the log (before `before`, when given), of which `hits`
    /// are the newest.
    #[serde(default)]
    pub total: u64,
    /// The file searched, by name.
    #[serde(default)]
    pub log: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub seconds: f64,
    /// Why nothing was searched: a pattern that does not compile, a log that
    /// is not there.
    #[serde(default)]
    pub error: Option<String>,
}

/// `GET /api/crawls`: dungeon crawls run, grouped by dungeon and tier, over
/// the followed log and the character's other logs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CrawlReport {
    pub groups: Vec<CrawlGroup>,
    /// Completed runs in all.
    pub runs: u32,
    /// Motes from them in all.
    pub motes: u64,
    /// Every completed run, newest first. Empty from a daemon older than
    /// the field.
    #[serde(default)]
    pub every: Vec<CrawlRun>,
    /// The daemon's clock, in log time (the player's clock read as UTC),
    /// and when this game week began: what "today" and "this week" are
    /// measured from. 0 from older daemons.
    #[serde(default)]
    pub now: i64,
    #[serde(default)]
    pub week_start: i64,
}
