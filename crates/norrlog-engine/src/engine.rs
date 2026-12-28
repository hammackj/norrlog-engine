//! The analysis engine: owns every stateful piece of the pipeline and
//! publishes an immutable [`Snapshot`] for the API and overlay to read.
//!
//! Keeping all mutable state behind one struct means the HTTP layer never
//! touches a parser or tracker directly; it reads a cheap clone of the latest
//! snapshot. That keeps request handling lock-free apart from a brief read.

use norrlog_core::alert::{AlertBook, AlertFire, AlertRule, Signal};
use norrlog_core::class::{ClassDetector, ClassScore};
use norrlog_core::encounter::{Encounter, EncounterTracker};
use norrlog_core::game::Game;
use norrlog_core::procs::{ProcRegistry, ProcReport, ProcTracker};
use norrlog_core::roster::Role;
use norrlog_core::spell::{BuffMark, SpellDb, SpellResolver};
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

pub use bestiary::attach_drops;
pub use loot::{
    loot_detail, loot_tally, KillCount, LeftRecord, LeftSighting, LootSighting, Sightings,
};
pub use norrlog_api::{ClassInfo, LootDetail, LootSource, LootTally, Totals};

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
    /// Motes looted this session, lowest tier first, with the total. On the
    /// snapshot because the overlay renders from it and nothing else.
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
    /// The EverQuest Legends dungeon crawl you are in, with its totals so
    /// far, until you leave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crawl: Option<norrlog_core::crawl::LiveCrawl>,
    /// Rares killed in the instance you are in (your own, not a crawl),
    /// soonest back first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rare_timers: Vec<norrlog_core::rare::RareTimer>,
}

/// How many past fires ride along on each snapshot.
///
/// Only has to cover the gap between two publishes, which is a poll interval.
const SNAPSHOT_ALERTS: u64 = 20;

/// Fallback session boundary, used only until a logon is seen.
///
/// The client announces each logon outright, which is what normally starts a
/// session. This covers the case where the log begins part-way through one —
/// there is no marker to find behind us, and treating the whole file as a
/// single session would be worse than guessing from its quiet stretches.
const SESSION_GAP_SECONDS: i64 = 30 * 60;

/// How long a charm failure stays on the overlay.
const CHARM_FAILURE_WINDOW: i64 = 300;
/// Hard cap on retained failures, so a pathological fight cannot grow the list
/// without bound.
const CHARM_FAILURE_MAX: usize = 50;

/// A settings file as read at startup.
enum Loaded<T> {
    /// No such file (or no settings directory).
    Absent,
    Read(T),
    /// There, but unreadable or not valid; recorded in the engine's
    /// settings errors.
    Failed,
}

/// Edits to each settings file that it does not hold yet, because saving
/// them failed, by the key they change, oldest first: the latest edit of a
/// key replaces any earlier one. A removal is kept as an edit (`None`).
/// Each is in effect in the engine, and is saved with the next edit of the
/// same file that saves; see [`Engine::save_edit`].
#[derive(Default)]
struct UnsavedEdits {
    buff_marks: Vec<(String, Option<BuffMark>)>,
    actor_marks: Vec<(String, Option<ActorMark>)>,
    /// By class name, as the file keeps them.
    actor_classes: Vec<(String, Option<String>)>,
    /// Whether the class's module is switched off.
    class_modules: Vec<(String, bool)>,
}

/// Wall-clock seconds since the Unix epoch.
fn system_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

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
    /// actor classes and marks, class modules. `None` keeps them in memory
    /// only.
    /// Not part of a checkpoint: it is where this run keeps them, not
    /// something the log said.
    #[serde(skip)]
    settings_dir: Option<std::path::PathBuf>,
    /// Settings files that are there but could not be read or parsed, by
    /// file name, with why. Not saved over while they stay that way.
    #[serde(skip)]
    settings_errors: std::collections::BTreeMap<String, String>,
    /// Edits in effect here that their settings file does not hold yet,
    /// because saving them failed. See [`Engine::save_edit`].
    #[serde(skip)]
    unsaved: UnsavedEdits,
    parser: Parser,
    tracker: EncounterTracker,
    /// Your spells running on others, for the overlay's `others` panel.
    on_others: norrlog_core::on_others::OnOthers,
    combat_text: norrlog_core::combat_text::CombatTexts,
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
    /// When `timers_for` was last checked, and the detector's
    /// [`declarations`](ClassDetector::declarations) then. Not saved: a
    /// resumed engine checks on its first line.
    #[serde(skip)]
    timers_checked: Option<(i64, usize)>,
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
    /// Effects that fire on their own: weapon and buff procs, and worn item
    /// procs. Which spells are procs comes from the spell file, so this knows
    /// nothing until one is loaded.
    procs: ProcTracker,
    /// Recent charm failures, for the resist overlay.
    charm_failures: Vec<CharmFailure>,
    /// The last charm we tried to land, so nameless failure lines can be
    /// attributed to something.
    last_charm_attempt: Option<(String, String)>,
    /// Which game the log is from.
    #[serde(default)]
    game: Game,
    /// What each creature fought was like; see [`norrlog_core::bestiary`].
    #[serde(default)]
    bestiary: norrlog_core::bestiary::Bestiary,
    /// Names the client has called people (`Targeted (Player):`), lowercased,
    /// kept out of the bestiary beside the roster's.
    #[serde(default)]
    people: std::collections::BTreeSet<String>,
    /// The levels considers showed, per creature.
    #[serde(default)]
    considers: norrlog_core::bestiary::ConsiderSeen,
    encounters: Vec<Encounter>,
    /// The last item looted, so one picked up just after its fight closed
    /// can still join that fight.
    #[serde(default)]
    last_loot: Option<norrlog_core::encounter::LootRecord>,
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
    /// Typed events for `/api/events`, drained after each batch. Only live
    /// lines add to it: see [`Engine::emit`].
    events: VecDeque<norrlog_api::Event>,
    /// Every item looted, recorded apart from fights: corpses are looted
    /// after combat ends, often past the fight's idle timeout.
    #[serde(default)]
    all_loot: Vec<norrlog_core::encounter::LootRecord>,
    /// Items seen on a corpse and left there. In EverQuest, with no
    /// auto-sell, usually more than what is taken.
    #[serde(default)]
    all_left: Vec<LeftRecord>,
    /// Where you were, over time: (arrived, place name, the client's label).
    #[serde(default)]
    zone_log: Vec<(i64, String, String)>,
    /// Every coin moved, by day, zone and kind.
    #[serde(default)]
    coin: norrlog_core::coin::CoinCollector,
    /// Motes looted since the current session began.
    #[serde(default)]
    session_motes: std::collections::BTreeMap<String, u64>,
    /// Every level this log stated, by `/who` or `Welcome to level N!`, with
    /// its time: what a dungeon crawl is filed under. Only this log's own
    /// lines, never the stored class levels, which can be from later on.
    #[serde(default)]
    level_log: Vec<(i64, u32)>,
    /// The Plane of Sky quests: loot, hand-ins, kills and what givers said.
    #[serde(default = "norrlog_core::skyquest::SkyTracker::new")]
    sky: norrlog_core::skyquest::SkyTracker,
    /// Raid kills, void rewards and their tasks: the lockout grid.
    #[serde(default)]
    lockouts: norrlog_core::lockout::LockoutTracker,
    /// Dungeon crawls: each completed run and its motes.
    #[serde(default)]
    crawls: norrlog_core::crawl::CrawlTracker,
    /// Rares killed in your own instances, and when they should be back.
    #[serde(default)]
    rare_timers: norrlog_core::rare::RareTimers,
    player: String,
    last_timestamp: i64,
    /// When the current play session began.
    session_start: i64,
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
    /// reads with EverQuest Legends' rules (level cap, classes, what buffs
    /// mean), which are wrong for a live EverQuest log.
    /// Use [`with_game`](Self::with_game) when you know: the daemon always
    /// does.
    pub fn new(player: String, spell_db: SpellDb) -> Engine {
        Engine::with_game(player, spell_db, Game::Unknown)
    }

    /// An engine that knows which game its log came from, so what it observes
    /// is recorded as being about that game rather than about EverQuest in
    /// general.
    pub fn with_game(player: String, spell_db: SpellDb, game: Game) -> Engine {
        let mut e = Engine {
            parser: Parser::new(&player),
            tracker: EncounterTracker::new(&player),
            on_others: Default::default(),
            combat_text: Default::default(),
            roster: Default::default(),
            actor_marks: Default::default(),
            actor_classes: Default::default(),
            cooldowns: Default::default(),
            timers_for: None,
            timers_checked: None,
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
            procs: ProcTracker::new(),
            charm_failures: Vec::new(),
            last_charm_attempt: None,
            game,
            bestiary: norrlog_core::bestiary::Bestiary::new(game, &player),
            people: Default::default(),
            considers: Default::default(),
            encounters: Vec::new(),
            last_loot: None,
            settled: FightSums::default(),
            settled_count: 0,
            events: VecDeque::new(),
            all_loot: Vec::new(),
            all_left: Vec::new(),
            zone_log: Vec::new(),
            coin: Default::default(),
            session_motes: Default::default(),
            level_log: Vec::new(),
            sky: norrlog_core::skyquest::SkyTracker::new(),
            crawls: norrlog_core::crawl::CrawlTracker::new(),
            rare_timers: Default::default(),
            lockouts: norrlog_core::lockout::LockoutTracker::new(),
            // Hand-made state that nothing can regenerate, so it sits with the
            // buff marks in the config directory rather than beside the
            // rebuildable database. See [`Engine::with_settings_dir`].
            player,
            last_timestamp: 0,
            session_start: 0,
            sessions: 0,
            played_seconds: 0,
            seen_logon: false,
            clock_offset: None,
            newest_arrived: None,
            live: false,
            log_missing: false,
            settings_dir: None,
            settings_errors: Default::default(),
            unsaved: Default::default(),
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
    ///
    /// Engines in one process or several can share `dir`: each edit is made
    /// to the file as it stands, under a lock, and the editing engine then
    /// takes up what the file holds, so no engine's save discards another's
    /// edit.
    ///
    /// # Saving
    ///
    /// An edit whose save fails stays in effect in this engine, and is kept
    /// as unsaved, a removal as much as an addition. The next edit of the
    /// same file saves it too: the file is read as it stands then, this
    /// engine's unsaved edits are applied to it in the order they were
    /// made, the new one last, and the result is written. For an entry this
    /// engine changed, its edit wins over what the file holds, another
    /// engine's later edit of that entry included, as it would had the
    /// first save gone through; every other entry keeps what the file
    /// holds. An engine dropped before a save goes through loses its
    /// unsaved edits, and the file keeps what it last held.
    ///
    /// # Moving
    ///
    /// Called again on an engine that has a settings directory, it moves the
    /// engine to `dir` (which may be the same one, read again): every
    /// setting is then what a new engine opened on `dir` would have, the
    /// built-in defaults wherever `dir` has no file or one that cannot be
    /// read. Nothing of the old directory stays, its errors and unsaved
    /// edits included, and nothing is written to either directory. What the
    /// engine read from the log is kept.
    pub fn with_settings_dir(mut self, dir: Option<std::path::PathBuf>) -> Self {
        self.settings_dir = dir;
        // Another directory's errors and unsaved edits are not this one's.
        self.settings_errors.clear();
        self.unsaved = Default::default();
        // Each load replaces what it loads, with what a fresh engine has
        // where there is no file or it cannot be read.
        self.load_marks();
        self.load_actor_marks();
        self.load_actor_classes();
        self.load_class_modules_off();
        self.load_sky_quests();
        self
    }

    /// A named file in the settings directory, if there is one.
    fn settings_file(&self, name: &str) -> Option<std::path::PathBuf> {
        self.settings_dir.as_ref().map(|d| d.join(name))
    }

    /// Change the settings file `name` as it stands on disk now, under a
    /// lock, and return what it holds afterwards; see
    /// [`crate::settings::update`]. `None` without a settings directory,
    /// where settings live in memory only. On an error the file keeps what
    /// it last held.
    fn update_settings<T>(
        &mut self,
        name: &str,
        absent: impl FnOnce() -> T,
        edit: impl FnOnce(&mut T),
    ) -> anyhow::Result<Option<T>>
    where
        T: Serialize + serde::de::DeserializeOwned,
    {
        let Some(path) = self.settings_file(name) else {
            return Ok(None);
        };
        let saved = crate::settings::update(&path, absent, edit)?;
        // It read and saved: whatever was wrong with it has been put right.
        self.settings_errors.remove(name);
        Ok(Some(saved))
    }

    /// Make one edit, `value` for `key`, to the settings file `name`, with
    /// `apply`, and save it along with any earlier edits of that file whose
    /// save failed (`unsaved` picks them out). Returns what the file holds
    /// afterwards, as [`Engine::update_settings`] does; the caller has
    /// already applied the edit in memory.
    ///
    /// The merge rule is the one under "Saving" on
    /// [`Engine::with_settings_dir`]: the pending edits are applied, in the
    /// order made, to the file as it stands under the lock. A save that goes
    /// through takes them all; one that fails keeps them all, the new one
    /// with them. Without a settings directory nothing is pending.
    fn save_edit<T, V: Clone>(
        &mut self,
        name: &str,
        unsaved: fn(&mut UnsavedEdits) -> &mut Vec<(String, V)>,
        absent: impl FnOnce() -> T,
        key: String,
        value: V,
        apply: impl Fn(&mut T, &str, V),
    ) -> anyhow::Result<Option<T>>
    where
        T: Serialize + serde::de::DeserializeOwned,
    {
        if self.settings_dir.is_none() {
            return Ok(None);
        }
        let pending = unsaved(&mut self.unsaved);
        pending.retain(|(k, _)| *k != key);
        pending.push((key, value));
        let edits = pending.clone();
        let saved = self.update_settings(name, absent, |file| {
            for (k, v) in edits {
                apply(file, &k, v);
            }
        })?;
        unsaved(&mut self.unsaved).clear();
        Ok(saved)
    }

    /// Read the settings file `name` at startup. A file that is there but
    /// cannot be read or parsed is recorded in [`Engine::settings_errors`]
    /// rather than taken for an absent one, and the setters refuse to save
    /// over it.
    fn load_settings<T: serde::de::DeserializeOwned>(&mut self, name: &str) -> Loaded<T> {
        let Some(path) = self.settings_file(name) else {
            return Loaded::Absent;
        };
        let read = crate::settings::read_optional(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| {
                t.map(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
                    .transpose()
            });
        match read {
            Ok(None) => Loaded::Absent,
            Ok(Some(v)) => Loaded::Read(v),
            Err(e) => {
                eprintln!(
                    "[norrlogd] {name} cannot be read ({e}); it is left as it is and not saved over"
                );
                self.settings_errors.insert(name.to_string(), e);
                Loaded::Failed
            }
        }
    }

    /// Settings files that are there but could not be read or parsed when
    /// the settings directory was loaded, as (file name, why). What they
    /// hold is not in effect, and a setter that would save over one fails
    /// instead, so nothing in them is lost. Repairing or removing the file
    /// is the way back; the next successful save of it clears its entry.
    pub fn settings_errors(&self) -> Vec<(String, String)> {
        self.settings_errors
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Take the buff marks as `marks` says, clearing any it does not hold.
    fn replace_buff_marks(&mut self, marks: std::collections::BTreeMap<String, BuffMark>) {
        for (name, _) in self.resolver.marks() {
            if !marks.contains_key(&name) {
                self.resolver.set_mark(&name, None);
            }
        }
        for (name, mark) in marks {
            self.resolver.set_mark(&name, Some(mark));
        }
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
    /// what the checkpoint read, as an edit while running would be; one
    /// deleted since the checkpoint is gone from it too).
    pub fn adopt(&mut self, saved: Engine) {
        let mut fresh = std::mem::replace(self, saved);
        self.resolver.swap_db(&mut fresh.resolver);
        self.settings_dir = fresh.settings_dir;
        self.settings_errors = fresh.settings_errors;
        self.unsaved = fresh.unsaved;
        self.alerts = fresh.alerts;
        self.log_missing = fresh.log_missing;

        self.replace_buff_marks(fresh.resolver.marks().into_iter().collect());
        self.actor_marks = fresh.actor_marks;
        self.actor_classes = fresh.actor_classes;
        self.class_modules = fresh.class_modules;
        self.class_modules_off = fresh.class_modules_off;
        // The quest table is the settings', not the checkpoint's.
        self.sky.set_definitions(fresh.sky.definitions().to_vec());

        // The checkpoint's sums are rebuilt rather than trusted.
        self.settled = FightSums::default();
        self.settled_count = 0;
        self.settle();
        self.trim_timelines();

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
        // The motes panel is "this session".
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

    pub fn push_line(&mut self, line: &str) {
        let Some(entry) = self.parser.parse_line(line) else {
            return;
        };
        self.push_entry(entry);
    }

    /// Record a live line for the alerts view and run the line-level rules.
    fn note_line(&mut self, entry: &LogEntry) {
        if !self.live {
            return;
        }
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

    /// How many undrained events to keep. A client that stops reading loses
    /// the oldest, as a lagging broadcast receiver does; it never holds the
    /// engine's memory hostage.
    const MOST_PENDING_EVENTS: usize = 1024;

    /// Queue an event for `/api/events` — if the engine is live.
    ///
    /// The initial parse replays the whole log, and announcing months of zone
    /// changes to a client that has just connected would be noise, not news. The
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
}

mod bestiary;
mod charm;
mod class_panel;
mod dispatch;
mod events;
mod levels;
mod loot;
mod marks;
mod meters;
mod reports;
mod sky;

#[cfg(test)]
mod tests;
