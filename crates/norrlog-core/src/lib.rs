//! Parsing for EverQuest and EverQuest Legends log files.
//!
//! A log line goes through three stages, each usable on its own:
//!
//! * [`parser`] turns a line into a [`LogEntry`]: a timestamp and a typed
//!   [`Event`] (damage, a heal, a kill, loot, experience, a zone change and
//!   about two hundred more).
//! * The trackers read events and keep a picture: [`EncounterTracker`]
//!   splits them into fights, [`ExpTracker`] follows experience,
//!   [`LockoutTracker`], [`TaskTracker`], [`TradeskillTracker`] and the
//!   rest each follow one thing.
//! * [`SpellDb`] and [`SpellResolver`], given the game's `spells_us.txt`,
//!   name what landed and for how long.
//!
//! Most programs want all of that wired together. The `norrlog-engine`
//! crate does it, and is where to start; reach for this crate directly to
//! parse lines or run one tracker.
//!
//! ```
//! use norrlog_core::{Event, Parser};
//!
//! let parser = Parser::new("Tharn");
//! let entry = parser
//!     .parse_line("[Mon Nov 16 12:00:00 2026] You slash a gnoll for 120 points of damage.")
//!     .unwrap();
//! assert!(matches!(entry.event, Event::Damage { .. }));
//! ```

pub mod aa;
pub mod achievements;
pub mod alert;
pub mod bestiary;
pub mod bundle;
pub mod class;
pub mod class_module;
pub mod classlevel;
pub mod collect;
pub mod combat_text;
pub mod drops;
pub mod encounter;
pub mod event;
pub mod experience;
pub mod feed;
pub mod game;
pub mod guide;
pub mod itemids;
pub mod lines;
pub mod lockout;
pub mod npc;
pub mod on_others;
pub mod parser;
pub mod preview;
pub mod procs;
pub mod profile;
pub mod questline;
pub mod recipe;
pub mod replay;
pub mod roster;
pub mod skyquest;
pub mod spell;
pub mod statics;
pub mod task;
pub mod tells;
pub mod tradeskill;
pub mod zone;

/// A fingerprint of this crate's sources, for telling whether something
/// saved from an earlier build was read by the same code.
pub const SOURCE_HASH: u64 = match u64::from_str_radix(env!("NORRLOG_SOURCE_HASH"), 16) {
    Ok(h) => h,
    Err(_) => panic!("build.rs writes NORRLOG_SOURCE_HASH as hex"),
};

pub use class::{Class, ClassDetector, ClassScore};
pub use collect::{
    AaCollector, AaStep, CombatCollector, ConsiderCollector, Considered, FactionCause,
    FactionCollector, FactionMoves, ForageCollector, Marker, MarkerCollector, MarkerKind, Player,
    PlayerCollector, QuestCollector, SkillCollector, TradeCollector, ZoneForage,
};
pub use encounter::{ActorStats, Encounter, EncounterTracker};
pub use event::{
    Actor, Coin, DamageKind, Event, Flags, LogEntry, LootDisposition, SpellbookChangeKind,
};
pub use experience::{ExpSource, ExpTracker, LevelRecord};
pub use feed::{Context, Feed, Observer};
pub use game::Game;
pub use lockout::{BossKill, LockoutReport, LockoutTracker};
pub use parser::Parser;
pub use procs::{ProcKind, ProcRegistry, ProcReport, ProcRow, ProcTracker};
pub use spell::{ActiveBuff, Spell, SpellDb, SpellResolver};
pub use task::{TaskReport, TaskTracker};
pub use tradeskill::{TradeskillReport, TradeskillTracker};
