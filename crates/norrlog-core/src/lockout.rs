//! Boss lockout tracking.
//!
//! EverQuest Legends gates its named encounters behind two independent
//! lockouts: a **weekly** one granting full loot, and a **daily** one granting
//! a single item. Each boss exists at five difficulties, so what a player
//! actually wants to know is a grid — which of boss × difficulty still has
//! loot available, on each timer.
//!
//! Difficulty is not stated directly; it is encoded in the zone name, which the
//! client writes on entry:
//!
//! ```text
//! Nagafen's Lair - Solo              -> difficulty 0
//! Nagafen's Lair - Solo 1 (Awakened) -> difficulty 1
//! The Plane of Hate 2 (Adaptive)     -> difficulty 2
//! Nagafen's Lair - Solo 3 (Fused)    -> difficulty 3
//! Nagafen's Lair - Solo 4 (Refined)  -> difficulty 4
//! ```

use crate::parser::days_from_civil;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Difficulty tiers, 0 (base) through 4.
pub const MAX_DIFFICULTY: u8 = 4;

/// Weekday the weekly lockout resets on. The game launched on a Tuesday and
/// resets weekly on Tuesdays.
pub const WEEKLY_RESET_WEEKDAY: u8 = 2; // 1 = Monday ... 7 = Sunday

/// Hour of day both lockouts reset at, on the player's clock.
///
/// The log carries no reset message, so this cannot be derived from it — it is
/// read off the in-game timer. Two readings were taken and they disagreed by
/// an hour: 8h50m remaining at 01:10 gives 10:00, while 17m remaining at 10:45
/// gives 11:00. The second was trusted at first, being a seventeen-minute
/// estimate rather than a nine-hour one.
///
/// That was wrong, and play settled it. On Tuesday 18 August the player
/// cleared Innoruuk at difficulty 0, 1, 2 and 3 in one run, at 10:19, 10:29,
/// 10:45 and 11:05. An 11:00 reset splits that sweep in three, filing the
/// first three kills under the expiring week — which is not what clearing four
/// difficulties back to back means. A 10:00 reset puts the whole run in the
/// week it obviously belongs to, and the player confirmed the timer reads
/// 10:00.
///
/// The lesson is that a short countdown is not automatically the better
/// reading: both were estimates of the same instant, and only behaviour over a
/// reset boundary could tell them apart.
///
/// Local rather than UTC because the server keeps US time and shifts with US
/// daylight saving, as does this machine; a fixed UTC hour would be an hour out
/// for half the year. A player in another DST regime would need this adjusted.
///
/// Midnight was the original assumption, which cleared the grid eleven hours
/// early — bosses read as available while their loot was still locked.
pub const RESET_HOUR: i64 = 10;

/// Seconds in a day.
const DAY: i64 = 86_400;

/// The named encounters worth tracking, with the spellings the log uses.
///
/// Matching is on the canonical name, so "Cazic-Thule" and "Cazic Thule" both
/// resolve to one row.
pub const TRACKED_BOSSES: &[(&str, &[&str])] = &[
    ("Master Yael", &["master yael", "yael"]),
    ("Cazic-Thule", &["cazic-thule", "cazic thule"]),
    ("Lord Nagafen", &["lord nagafen", "nagafen"]),
    ("Lady Vox", &["lady vox", "vox"]),
    // Kedge Keep's named. "Phinigel Autropos pet" is a different creature and
    // is left out by the exact-name match, as it must be — killing the pet is
    // not killing the boss.
    ("Phinigel Autropos", &["phinigel autropos", "phinigel"]),
    // Sebilis's named, the first of the Kunark raids. Its weekly task pays
    // [`VOID_FRAGMENT`] rather than [`VOID_CURRENCY`].
    ("Trakanon", &["trakanon"]),
    // Skyfire's three dragons, which the fragment task names as one raid:
    // on 2026-12-10 Severilous, Talendor and Gorenaire fell inside three
    // minutes and `Fragment of the Void - Guardians of the Peak - Weekly`
    // updated four seconds after the last. Any of them marks the row, so a
    // clear counts three kills.
    (
        "Guardians of the Peak",
        &[
            "guardians of the peak",
            "severilous",
            "talendor",
            "gorenaire",
        ],
    ),
    // Veeshan's Peak's three, which the fragment task names as one raid,
    // spelled without the apostrophe: on 2026-12-16 Nexona, Hoshkar and
    // Phara Dar each updated `Fragment of the Void - Veeshans Guardians -
    // Weekly` as they fell.
    (
        "Veeshan's Guardians",
        &[
            "veeshans guardians",
            "veeshan's guardians",
            "nexona",
            "hoshkar",
            "phara dar",
        ],
    ),
    // Chardok's three royals, which the fragment task names as one raid:
    // on 2026-12-30 Prince Selrach Di`Zok, Overking Bathezid and Queen
    // Velazul Di`Zok each updated `Fragment of the Void - Chardok Royals -
    // Weekly` the second they fell. The log spells Di`Zok with a backtick.
    (
        "Chardok Royals",
        &[
            "chardok royals",
            "prince selrach di`zok",
            "prince selrach di'zok",
            "overking bathezid",
            "queen velazul di`zok",
            "queen velazul di'zok",
        ],
    ),
    // Karnor's Castle's named: `Fragment of the Void - Drusella Sathir -
    // Weekly` updated on her kill on 2026-12-17.
    ("Drusella Sathir", &["drusella sathir"]),
    // The log writes the full title, "Innoruuk, the Prince of Hate".
    (
        "Innoruuk",
        &[
            "innoruuk",
            "innoruuk, the prince of hate",
            "the prince of hate",
        ],
    ),
];

/// The Kunark raids, which pay [`VOID_FRAGMENT`] as well as
/// [`VOID_CURRENCY`]; the rest of [`TRACKED_BOSSES`] are the classic raids,
/// which pay [`VOID_CURRENCY`] only.
pub const KUNARK_RAIDS: &[&str] = &[
    "Trakanon",
    "Guardians of the Peak",
    "Veeshan's Guardians",
    "Drusella Sathir",
    "Chardok Royals",
];

/// Whether a tracked raid is one of Kunark's.
pub fn is_kunark(boss: &str) -> bool {
    KUNARK_RAIDS.contains(&boss)
}

/// Resolve a slain creature to a tracked boss, if it is one.
pub fn canonical_boss(name: &str) -> Option<&'static str> {
    let n = name.trim().to_lowercase();
    TRACKED_BOSSES
        .iter()
        .find(|(_, aliases)| aliases.iter().any(|a| *a == n))
        .map(|(canonical, _)| *canonical)
}

/// Extract the difficulty tier from a zone name.
///
/// The tier is the number immediately before the parenthesised name. A zone
/// with no such marker is difficulty 0.
pub fn difficulty_of(zone: &str) -> u8 {
    // e.g. "Nagafen's Lair - Solo 3 (Fused)"
    let Some(open) = zone.rfind(" (") else {
        return 0;
    };
    zone[..open]
        .rsplit(' ')
        .next()
        .and_then(|t| t.parse::<u8>().ok())
        .filter(|d| *d <= MAX_DIFFICULTY)
        .unwrap_or(0)
}

/// Whether a zone is a solo instance rather than a group one.
pub fn is_solo_zone(zone: &str) -> bool {
    zone.contains("- Solo")
}

/// One recorded boss kill.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BossKill {
    pub boss: String,
    pub difficulty: u8,
    pub timestamp: i64,
    pub zone: String,
    pub solo: bool,
}

/// Everything one build has killed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildRecord {
    pub build: String,
    /// Distinct boss + difficulty pairs cleared, highest difficulty first.
    pub clears: Vec<BuildClear>,
    pub total_kills: u32,
    pub first_kill: i64,
    pub last_kill: i64,
}

/// One boss at one difficulty, as cleared by a build.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildClear {
    pub boss: String,
    pub difficulty: u8,
    pub kills: u32,
    pub first: i64,
    pub last: i64,
}

/// Lockout status of one boss at one difficulty.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockoutCell {
    pub boss: String,
    pub difficulty: u8,
    /// Killed since the weekly reset — full loot already taken.
    pub weekly_done: bool,
    /// Killed since the daily reset — the single daily item already taken.
    pub daily_done: bool,
    /// Most recent kill at this difficulty, ever.
    pub last_kill: Option<i64>,
    /// Kills at this difficulty since the weekly reset.
    pub kills_this_week: u32,
}

/// The full grid, plus the period boundaries it was computed against.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockoutReport {
    pub week_start: i64,
    pub week_end: i64,
    pub day_start: i64,
    pub day_end: i64,
    pub bosses: Vec<String>,
    /// Which of `bosses` are Kunark raids (paying Void Fragments as well);
    /// the rest are classic (paying Void-Touched Potential only).
    #[serde(default)]
    pub kunark: Vec<String>,
    pub max_difficulty: u8,
    /// Row-major: one entry per boss per difficulty.
    pub cells: Vec<LockoutCell>,
    /// Weekly cells cleared, out of the total.
    pub weekly_cleared: usize,
    pub daily_cleared: usize,
    pub total_cells: usize,
    /// Raw boss kills in the period. Distinct from `*_cleared`, which counts
    /// grid cells: killing the same boss five times clears one cell but is
    /// five kills, and both numbers are worth seeing.
    pub kills_this_week: usize,
    pub kills_today: usize,
    /// The class build currently doing the killing, e.g. "WAR/DRU/BRD".
    pub current_build: String,
    /// Progress against the weekly cap on the void reward currency.
    pub void_currency: VoidCurrency,
    /// Progress against the weekly cap on [`VOID_FRAGMENT`], the Kunark
    /// raids' reward. Same shape as `void_currency`.
    #[serde(default)]
    pub void_fragment: VoidCurrency,
    /// This week's way to each reincarnation token: the dungeon crawls
    /// (their runs filled in by the caller, which has them), the classic
    /// raids and the Kunark raids.
    #[serde(default)]
    pub reincarnation: Vec<Reincarnation>,
}

/// What a week's [`RAID_REINCARNATION_GOAL`] raids earn, and, as far as is known,
/// the name of the task that counts them.
pub const REINCARNATION_TOKEN: &str = "Void-Touched Reincarnation Token";

/// What a week's [`REINCARNATION_GOAL`] dungeon crawls earn, and the name of
/// the task that counts them. The first crawl of the week in one of
/// [`crate::crawl::REINCARNATION_DUNGEONS`] assigns it, on the completion's
/// second:
///
/// ```text
/// You have completed the Dungeon Crawl and earned reward loot!
/// You have been assigned the task 'Dungeon Crawler's Reincarnation Token'.
/// Your task 'Dungeon Crawler's Reincarnation Token' has been updated.
/// Your task 'Dungeon Crawler's Reincarnation Token' has been updated.
/// ```
///
/// Two updates for one crawl, so the updates are not a count.
pub const DUNGEON_REINCARNATION_TOKEN: &str = "Dungeon Crawler's Reincarnation Token";

/// Whether a task is one that counts toward a reincarnation token.
fn is_reincarnation_task(task: &str) -> bool {
    task.eq_ignore_ascii_case(REINCARNATION_TOKEN)
        || task.eq_ignore_ascii_case(DUNGEON_REINCARNATION_TOKEN)
}

/// The token a kind of [`Reincarnation`] pays.
pub fn reincarnation_token(kind: &str) -> &'static str {
    if kind == "dungeon" {
        DUNGEON_REINCARNATION_TOKEN
    } else {
        REINCARNATION_TOKEN
    }
}

/// Crawls a week for the dungeon reincarnation token: of five different
/// classic dungeons ([`crate::crawl::reincarnation_dungeon`]). A repeat
/// does not count.
pub const REINCARNATION_GOAL: u32 = 5;

/// Raids a week for an era's reincarnation token: three different raids
/// of that era. A repeat does not count.
pub const RAID_REINCARNATION_GOAL: u32 = 3;

/// How many completions a kind of [`Reincarnation`] wants a week.
pub fn reincarnation_goal(kind: &str) -> u32 {
    if kind == "dungeon" {
        REINCARNATION_GOAL
    } else {
        RAID_REINCARNATION_GOAL
    }
}

/// One kind's count toward a reincarnation token this week.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reincarnation {
    /// `dungeon`, `classic` or `kunark`.
    pub kind: String,
    /// Completions this week; past the goal still counts up.
    pub done: u32,
    pub goal: u32,
    /// What counted, oldest first.
    pub steps: Vec<ReincarnationStep>,
    /// The item it pays.
    #[serde(default)]
    pub token: String,
    /// Tokens held, by the newest inventory dump, where the caller found
    /// one.
    #[serde(default)]
    pub held: Option<u32>,
    /// When its task was last assigned and last updated this week, from the
    /// log.
    #[serde(default)]
    pub task_taken: Option<i64>,
    #[serde(default)]
    pub task_updated: Option<i64>,
}

/// One completion that counted toward a reincarnation token.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReincarnationStep {
    /// The dungeon or the raid.
    pub what: String,
    pub difficulty: u8,
    pub at: i64,
}

impl Reincarnation {
    /// `kind`'s count from its completions this week, in any order.
    pub fn new(kind: &str, steps: Vec<ReincarnationStep>) -> Reincarnation {
        let mut r = Reincarnation {
            kind: kind.to_string(),
            goal: reincarnation_goal(kind),
            token: reincarnation_token(kind).to_string(),
            ..Default::default()
        };
        r.set_steps(steps);
        r
    }

    /// Put `steps` as what counted, in any order.
    pub fn set_steps(&mut self, mut steps: Vec<ReincarnationStep>) {
        steps.sort_by_key(|s| s.at);
        self.done = u32::try_from(steps.len()).unwrap_or(u32::MAX);
        self.steps = steps;
    }
}

/// The reward currency the void bosses hand out, and how many a week you can
/// earn.
///
/// The item line itself says nothing about where it came from — the client
/// writes "You have been given: Void-Touched Potential" with no source and no
/// quantity. The task does. Zoning into a raid zone assigns
/// `Potential of the Void - <boss> - Weekly`, and killing the boss updates it
/// at the same second the item arrives, so the pair together says both that
/// one was earned and what earned it.
///
/// The cap is not stated anywhere. It is read off play: four consecutive weeks
/// produced exactly three each, and further boss kills in those weeks produced
/// none. Every raid pays it, classic and Kunark under one cap (the player,
/// 2026-12-24), but a Kunark raid writes no line for it: its fragment task's
/// update is the only sign.
pub const VOID_CURRENCY: &str = "Void-Touched Potential";

/// How many [`VOID_CURRENCY`] can be earned in one weekly period.
pub const VOID_CURRENCY_CAP: u32 = 3;

/// The task family that pays out [`VOID_CURRENCY`], as the client names it.
const VOID_TASK_PREFIX: &str = "Potential of the Void - ";
const VOID_TASK_SUFFIX: &str = " - Weekly";

/// The reward the Kunark raids pay, which takes a +10 item to +11.
///
/// Unlike [`VOID_CURRENCY`] the client writes no "You have been given" line
/// for it: Trakanon's kill on 2026-12-10 updated
/// `Fragment of the Void - Trakanon - Weekly` and nothing else. So a completed
/// fragment task is counted as one earned, and a grant line, should a later
/// patch add one, counts only when no completion shares its second.
pub const VOID_FRAGMENT: &str = "Void Fragment of the Beyond";

/// How many [`VOID_FRAGMENT`] can be earned in one weekly period: two, as
/// the player has it from play and General chat agrees.
pub const VOID_FRAGMENT_CAP: u32 = 2;

const FRAGMENT_TASK_PREFIX: &str = "Fragment of the Void - ";

/// Which raid a fragment task is for, if it is one.
///
/// Resolved through the boss table where it can be, and kept as the task
/// writes it otherwise: the Kunark raids are not all tracked bosses yet, and
/// a fragment earned from one of those still counts against the cap.
pub fn fragment_task_boss(task: &str) -> Option<String> {
    let inner = task
        .trim()
        .strip_prefix(FRAGMENT_TASK_PREFIX)?
        .strip_suffix(VOID_TASK_SUFFIX)?
        .trim();
    if inner.is_empty() {
        return None;
    }
    Some(canonical_boss(inner).map_or_else(|| inner.to_string(), str::to_string))
}

/// Which boss a void task is for, if it is one.
///
/// The task writes the boss the way the quest text does — "Cazic Thule"
/// without the hyphen, "Innoruuk" without the title — which is exactly what
/// the alias table already resolves.
pub fn void_task_boss(task: &str) -> Option<&'static str> {
    let t = task.trim();
    let inner = t
        .strip_prefix(VOID_TASK_PREFIX)?
        .strip_suffix(VOID_TASK_SUFFIX)?;
    canonical_boss(inner)
}

/// One void reward, and the boss whose task paid it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoidGrant {
    pub at: i64,
    /// The boss whose task this was. `None` when a reward arrived with no void
    /// task completing alongside it — the item is still evidence it was
    /// earned, so it is counted, but nothing says what paid it.
    pub boss: Option<String>,
}

/// A void task taken but not yet paid out.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoidTask {
    pub boss: String,
    /// When you zoned in and picked it up.
    pub assigned: i64,
}

/// Progress against the weekly cap on [`VOID_CURRENCY`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VoidCurrency {
    /// Earned since the current weekly reset.
    pub earned_this_week: u32,
    pub cap: u32,
    /// Still available before the cap, this week.
    pub remaining: u32,
    /// What arrived this week, oldest first.
    pub this_week: Vec<VoidGrant>,
    /// Tasks taken this week that have not paid out — you zoned in and the
    /// boss is still standing.
    pub open_this_week: Vec<VoidTask>,
    /// Every grant ever seen. The cap is weekly, so the history is what shows
    /// a week was missed.
    pub all_time: usize,
}

/// Days since the Unix epoch for a timestamp.
fn days_since_epoch(ts: i64) -> i64 {
    ts.div_euclid(DAY)
}

/// Inverse of [`days_from_civil`].
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if m <= 2 {
            yoe + era * 400 + 1
        } else {
            yoe + era * 400
        },
        m,
        d,
    )
}

/// ISO weekday, 1 = Monday through 7 = Sunday.
///
/// 1970-01-01 was a Thursday, so day 0 is weekday 4.
fn weekday(ts: i64) -> u8 {
    (days_since_epoch(ts) + 3).rem_euclid(7) as u8 + 1
}

/// The reset as the server keeps it: 11:00 US Eastern, which is the 10:00
/// the player's (US Central) clock showed in [`RESET_HOUR`]'s readings.
/// One instant for everyone, wherever their clock is.
pub const RESET_EASTERN_HOUR: i64 = 11;

/// Whether US daylight saving is in force on the civil date `day` (days
/// since the epoch): from the second Sunday in March to the first Sunday
/// in November. The switch is at 02:00, long before the reset, so the date
/// decides it for the reset's purposes.
fn us_dst(day: i64) -> bool {
    let (y, m, d) = civil_from_days(day);
    // Day of month of the n-th Sunday of month `mo`.
    let nth_sunday = |mo: i64, n: i64| {
        let first = days_from_civil(y, mo, 1);
        let wd = weekday(first * DAY) as i64; // 1 = Monday .. 7 = Sunday
        1 + (7 - wd).rem_euclid(7) + 7 * (n - 1)
    };
    match m {
        4..=10 => true,
        3 => d >= nth_sunday(3, 2),
        11 => d < nth_sunday(11, 1),
        _ => false,
    }
}

/// The server's reset instant on the Eastern civil date `day`, in UTC.
fn eastern_reset_utc(day: i64) -> i64 {
    let eastern = if us_dst(day) { -4 * 3600 } else { -5 * 3600 };
    day * DAY + RESET_EASTERN_HOUR * 3600 - eastern
}

/// Start of the daily lockout period containing `now`, a log timestamp,
/// for a player whose clock is `utc_offset` seconds ahead of UTC.
///
/// The log has no zone, so where the reset falls on its clock depends on
/// whose clock it is. With the offset known (the engine is told it, or
/// measures it from a line that arrives live; never from the backlog, whose
/// last line may be weeks old) the server's single reset instant is placed on
/// this player's clock. Without it, the reset is taken as [`RESET_HOUR`]
/// on the log's clock, which is right for a US Central player and off by
/// whole hours elsewhere.
pub fn day_start_at(now: i64, utc_offset: Option<i64>) -> i64 {
    let Some(off) = utc_offset else {
        return day_start(now);
    };
    let utc = now - off;
    // The latest reset at or before now: one of the resets on the Eastern
    // dates around it.
    let day = utc.div_euclid(DAY);
    let reset = (day - 2..=day + 1)
        .map(eastern_reset_utc)
        .filter(|&r| r <= utc)
        .max()
        .expect("a reset falls within any two days");
    reset + off
}

/// [`week_start`] for a player `utc_offset` seconds ahead of UTC; see
/// [`day_start_at`].
pub fn week_start_at(now: i64, utc_offset: Option<i64>) -> i64 {
    let Some(off) = utc_offset else {
        return week_start(now);
    };
    let today = day_start_at(now, Some(off));
    // The weekday of the Eastern date the reset fell on.
    let eastern_day = (today - off).div_euclid(DAY);
    let wd = weekday(eastern_day * DAY) as i64;
    let back = (wd - WEEKLY_RESET_WEEKDAY as i64).rem_euclid(7);
    eastern_reset_utc(eastern_day - back) + off
}

/// Start of the daily lockout period containing `now`.
pub fn day_start(now: i64) -> i64 {
    let midnight = days_since_epoch(now) * DAY + RESET_HOUR * 3600;
    if midnight > now {
        midnight - DAY
    } else {
        midnight
    }
}

/// Start of the weekly lockout period containing `now`.
pub fn week_start(now: i64) -> i64 {
    let today = day_start(now);
    let wd = weekday(today) as i64;
    // Days back to the most recent reset weekday.
    let back = (wd - WEEKLY_RESET_WEEKDAY as i64).rem_euclid(7);
    today - back * DAY
}

/// Accumulates boss kills and answers lockout questions.
#[derive(serde::Serialize, serde::Deserialize, Debug, Default, Clone)]
pub struct LockoutTracker {
    kills: Vec<BossKill>,
    /// When each [`VOID_CURRENCY`] grant arrived.
    void_grants: Vec<i64>,
    /// Void tasks taken, as (when, boss).
    void_taken: Vec<(i64, String)>,
    /// Void tasks completed, as (when, boss). The completion lands on the same
    /// second as the reward, which is what ties a grant to a boss.
    void_done: Vec<(i64, String)>,
    /// [`VOID_FRAGMENT`] grant lines, should the client ever write one.
    #[serde(default)]
    fragment_grants: Vec<i64>,
    /// Fragment tasks taken and completed, as (when, raid boss).
    #[serde(default)]
    fragment_taken: Vec<(i64, String)>,
    #[serde(default)]
    fragment_done: Vec<(i64, String)>,
    /// Reincarnation token tasks, as (when, task, assigned rather than
    /// updated).
    #[serde(default)]
    reincarnation_tasks: Vec<(i64, String, bool)>,
    /// The player's clock against UTC, once measured; see [`day_start_at`].
    #[serde(skip)]
    utc_offset: Option<i64>,
}

impl LockoutTracker {
    /// The player's clock is `offset` seconds ahead of UTC (rounded to the
    /// quarter hour), so resets can be placed on it. See [`day_start_at`].
    pub fn set_utc_offset(&mut self, offset: Option<i64>) {
        self.utc_offset = offset;
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// Add another log's record of the same character: an alias's, an older
    /// log. Kills, grants and tasks are facts about the character, so the
    /// grid and the weekly caps are over every log of it.
    pub fn merge(&mut self, other: &LockoutTracker) {
        self.kills.extend(other.kills.iter().cloned());
        self.kills.sort_by_key(|k| k.timestamp);
        self.void_grants.extend(&other.void_grants);
        self.void_grants.sort_unstable();
        self.void_taken.extend(other.void_taken.iter().cloned());
        self.void_done.extend(other.void_done.iter().cloned());
        self.fragment_grants.extend(&other.fragment_grants);
        self.fragment_grants.sort_unstable();
        self.fragment_taken
            .extend(other.fragment_taken.iter().cloned());
        self.fragment_done
            .extend(other.fragment_done.iter().cloned());
        self.reincarnation_tasks
            .extend(other.reincarnation_tasks.iter().cloned());
    }

    /// How much it holds, for a caller deciding whether it changed.
    pub fn size(&self) -> usize {
        self.kills.len()
            + self.void_grants.len()
            + self.void_taken.len()
            + self.void_done.len()
            + self.fragment_grants.len()
            + self.fragment_taken.len()
            + self.fragment_done.len()
    }

    /// Record a kill, if the victim is a tracked boss.
    ///
    /// Returns true when it was recorded.
    pub fn on_kill(&mut self, timestamp: i64, victim: &str, zone: Option<&str>) -> bool {
        let Some(boss) = canonical_boss(victim) else {
            return false;
        };
        let zone = zone.unwrap_or("");
        self.kills.push(BossKill {
            boss: boss.to_string(),
            difficulty: difficulty_of(zone),
            timestamp,
            zone: zone.to_string(),
            solo: is_solo_zone(zone),
        });
        true
    }

    /// What each build has cleared, most recently active build first.
    ///
    /// The build label is supplied by the caller per kill timestamp rather
    /// than stored on the kill, so it can be derived from the *whole* log
    /// rather than only from evidence that happened to precede the kill.
    /// Kills the labeller cannot place are grouped under "unknown" rather
    /// than being attributed to whatever the character happens to be now.
    pub fn builds(&self, label: &dyn Fn(i64) -> String) -> Vec<BuildRecord> {
        let mut by_build: HashMap<String, HashMap<(String, u8), BuildClear>> = HashMap::new();
        for k in &self.kills {
            let build = match label(k.timestamp) {
                s if s.is_empty() => "unknown".to_string(),
                s => s,
            };
            let e = by_build
                .entry(build)
                .or_default()
                .entry((k.boss.clone(), k.difficulty))
                .or_insert(BuildClear {
                    boss: k.boss.clone(),
                    difficulty: k.difficulty,
                    kills: 0,
                    first: k.timestamp,
                    last: k.timestamp,
                });
            e.kills += 1;
            e.first = e.first.min(k.timestamp);
            e.last = e.last.max(k.timestamp);
        }

        let mut out: Vec<BuildRecord> = by_build
            .into_iter()
            .map(|(build, clears)| {
                let mut clears: Vec<BuildClear> = clears.into_values().collect();
                clears.sort_by(|a, b| b.difficulty.cmp(&a.difficulty).then(a.boss.cmp(&b.boss)));
                BuildRecord {
                    total_kills: clears.iter().map(|c| c.kills).sum(),
                    first_kill: clears.iter().map(|c| c.first).min().unwrap_or(0),
                    last_kill: clears.iter().map(|c| c.last).max().unwrap_or(0),
                    build,
                    clears,
                }
            })
            .collect();
        out.sort_by_key(|b| std::cmp::Reverse(b.last_kill));
        out
    }

    /// Kills within a period, for the daily and weekly counters.
    pub fn kills_between(&self, from: i64, to: i64) -> usize {
        self.kills
            .iter()
            .filter(|k| k.timestamp >= from && k.timestamp <= to)
            .count()
    }

    pub fn kills(&self) -> &[BossKill] {
        &self.kills
    }

    /// Build the lockout grid as of `now`.
    pub fn report(&self, now: i64) -> LockoutReport {
        let ws = week_start_at(now, self.utc_offset);
        let ds = day_start_at(now, self.utc_offset);
        let bosses: Vec<String> = TRACKED_BOSSES.iter().map(|(n, _)| n.to_string()).collect();

        let mut cells = Vec::new();
        for boss in &bosses {
            for difficulty in 0..=MAX_DIFFICULTY {
                let mine = self
                    .kills
                    .iter()
                    .filter(|k| &k.boss == boss && k.difficulty == difficulty);
                let mut weekly_done = false;
                let mut daily_done = false;
                let mut last_kill = None;
                let mut kills_this_week = 0;
                for k in mine {
                    if k.timestamp >= ws {
                        weekly_done = true;
                        kills_this_week += 1;
                    }
                    if k.timestamp >= ds {
                        daily_done = true;
                    }
                    last_kill = Some(last_kill.map_or(k.timestamp, |p: i64| p.max(k.timestamp)));
                }
                cells.push(LockoutCell {
                    boss: boss.clone(),
                    difficulty,
                    weekly_done,
                    daily_done,
                    last_kill,
                    kills_this_week,
                });
            }
        }

        let weekly_cleared = cells.iter().filter(|c| c.weekly_done).count();
        let daily_cleared = cells.iter().filter(|c| c.daily_done).count();
        let total_cells = cells.len();

        let kunark = bosses.iter().filter(|b| is_kunark(b)).cloned().collect();
        LockoutReport {
            kunark,
            week_start: ws,
            week_end: ws + 7 * DAY,
            day_start: ds,
            day_end: ds + DAY,
            bosses,
            max_difficulty: MAX_DIFFICULTY,
            cells,
            weekly_cleared,
            daily_cleared,
            total_cells,
            kills_this_week: self.kills_between(ws, ws + 7 * DAY),
            kills_today: self.kills_between(ds, ds + DAY),
            // Filled in by the caller, which owns the class detector.
            current_build: String::new(),
            void_currency: self.void_currency(ws),
            void_fragment: self.void_fragment(ws),
            reincarnation: ["dungeon", "classic", "kunark"]
                .into_iter()
                .map(|kind| {
                    let steps = match kind {
                        "classic" => self.raids_cleared(ws, false),
                        "kunark" => self.raids_cleared(ws, true),
                        _ => Vec::new(),
                    };
                    let mut r = Reincarnation::new(kind, steps);
                    let task = |assigned: bool| {
                        self.reincarnation_tasks
                            .iter()
                            .filter(|(at, t, a)| {
                                *at >= ws && *a == assigned && t.eq_ignore_ascii_case(&r.token)
                            })
                            .map(|(at, _, _)| *at)
                            .max()
                    };
                    (r.task_taken, r.task_updated) = (task(true), task(false));
                    r
                })
                .collect(),
        }
    }

    /// Each raid cleared since `since`, at its first kill and that kill's
    /// tier: the token wants different raids, so a raid counts once a week
    /// however many tiers of it are killed.
    fn raids_cleared(&self, since: i64, kunark: bool) -> Vec<ReincarnationStep> {
        let mut first: HashMap<&str, (i64, u8)> = HashMap::new();
        for k in self
            .kills
            .iter()
            .filter(|k| k.timestamp >= since && is_kunark(&k.boss) == kunark)
        {
            let at = first
                .entry(k.boss.as_str())
                .or_insert((k.timestamp, k.difficulty));
            if k.timestamp < at.0 {
                *at = (k.timestamp, k.difficulty);
            }
        }
        first
            .into_iter()
            .map(|(boss, (at, difficulty))| ReincarnationStep {
                what: boss.to_string(),
                difficulty,
                at,
            })
            .collect()
    }

    /// Note a [`VOID_CURRENCY`] grant.
    ///
    /// Only that one item. Everything is handed over with the same line, and a
    /// tally that counted quest rewards and tradeskill returns alongside it
    /// would answer no question at all.
    pub fn on_item_granted(&mut self, timestamp: i64, item: &str) {
        let item = item.trim();
        if item.eq_ignore_ascii_case(VOID_FRAGMENT) {
            self.fragment_grants.push(timestamp);
            self.fragment_grants.sort_unstable();
            return;
        }
        if !item.eq_ignore_ascii_case(VOID_CURRENCY) {
            return;
        }
        self.void_grants.push(timestamp);
        self.void_grants.sort_unstable();
    }

    /// Note a void task being taken — which is what zoning into its raid
    /// zone does.
    pub fn on_task_assigned(&mut self, timestamp: i64, task: &str) {
        if is_reincarnation_task(task) {
            self.reincarnation_tasks
                .push((timestamp, task.to_string(), true));
        } else if let Some(boss) = fragment_task_boss(task) {
            self.fragment_taken.push((timestamp, boss));
        } else if let Some(boss) = void_task_boss(task) {
            self.void_taken.push((timestamp, boss.to_string()));
        }
    }

    /// Note a void task advancing.
    ///
    /// These tasks have one step, and it lands on the same second as the
    /// reward, so an update is a completion. Recorded separately from the
    /// reward rather than counted as one: the item is what the cap is on, and
    /// inferring one from the other would double-count the moment a task ever
    /// gains a second step.
    pub fn on_task_updated(&mut self, timestamp: i64, task: &str) {
        if is_reincarnation_task(task) {
            self.reincarnation_tasks
                .push((timestamp, task.to_string(), false));
        } else if let Some(boss) = fragment_task_boss(task) {
            self.fragment_done.push((timestamp, boss));
        } else if let Some(boss) = void_task_boss(task) {
            self.void_done.push((timestamp, boss.to_string()));
        }
    }

    /// The boss whose void task completed at `at`, if one did.
    ///
    /// Matched on the second, because the completion and the reward are
    /// written together. A window would be worse than useless here: two of
    /// these can be finished minutes apart, and a loose match would credit the
    /// wrong boss rather than admit it did not know.
    fn boss_paying_at(&self, at: i64) -> Option<String> {
        self.void_done
            .iter()
            .find(|(t, _)| *t == at)
            .map(|(_, b)| b.clone())
    }

    /// Every [`VOID_CURRENCY`] earned: each grant line, and each Kunark
    /// raid finished in a week, which pays one with no line of its own.
    ///
    /// The cap is shared by every raid, so a Kunark raid counts only while
    /// its week is under the cap: one done after three classic grants paid
    /// nothing. A grant line on the second a Kunark raid finished is that
    /// raid's, not a second one.
    fn void_paid(&self) -> Vec<VoidGrant> {
        let mut paid: Vec<(VoidGrant, bool)> = self
            .void_grants
            .iter()
            .map(|&at| {
                let boss = self.boss_paying_at(at).or_else(|| {
                    self.fragment_done
                        .iter()
                        .find(|(t, _)| *t == at)
                        .map(|(_, b)| b.clone())
                });
                (VoidGrant { at, boss }, false)
            })
            .collect();
        for (at, boss) in self.fragment_completions() {
            if !self.void_grants.contains(&at) {
                paid.push((
                    VoidGrant {
                        at,
                        boss: Some(boss),
                    },
                    true,
                ));
            }
        }
        paid.sort_by_key(|(g, _)| g.at);
        let mut per_week: std::collections::HashMap<i64, u32> = Default::default();
        paid.into_iter()
            .filter(|(g, silent)| {
                let n = per_week
                    .entry(week_start_at(g.at, self.utc_offset))
                    .or_default();
                if *silent && *n >= VOID_CURRENCY_CAP {
                    return false;
                }
                *n += 1;
                true
            })
            .map(|(g, _)| g)
            .collect()
    }

    fn void_currency(&self, week_start: i64) -> VoidCurrency {
        let week_end = week_start + 7 * DAY;
        let paid = self.void_paid();
        let all_time = paid.len();
        let this_week: Vec<VoidGrant> = paid
            .into_iter()
            .filter(|g| g.at >= week_start && g.at < week_end)
            .collect();
        let earned = this_week.len() as u32;

        // A task taken whose boss has not paid this week. Keyed on the boss
        // rather than the task instance because re-entering the zone assigns
        // it again, and three visits to a boss you have not killed is one
        // piece of unfinished business, not three.
        let open = open_tasks(&self.void_taken, &self.void_done, week_start);

        VoidCurrency {
            earned_this_week: earned,
            cap: VOID_CURRENCY_CAP,
            // Saturating, because the cap is read off play rather than stated:
            // if a week ever produces a fourth, the right answer is "none
            // left", not a negative.
            remaining: VOID_CURRENCY_CAP.saturating_sub(earned),
            this_week,
            open_this_week: open,
            all_time,
        }
    }

    /// Each Kunark raid finished, once a week at its fragment task's last
    /// update: Veeshan's Guardians updates once for each of its three.
    fn fragment_completions(&self) -> Vec<(i64, String)> {
        let mut last: std::collections::BTreeMap<(i64, &str), i64> = Default::default();
        for (at, b) in &self.fragment_done {
            let week = week_start_at(*at, self.utc_offset);
            let e = last.entry((week, b.as_str())).or_insert(*at);
            *e = (*e).max(*at);
        }
        last.into_iter()
            .map(|((_, b), at)| (at, b.to_string()))
            .collect()
    }

    /// The week's [`VOID_FRAGMENT`]s: one for each raid whose fragment task
    /// updated in a week, at its last update, plus any grant line no update
    /// explains.
    ///
    /// One per raid, not one per update: Veeshan's Guardians updates its
    /// task once for each of its three, which counted three fragments in a
    /// week capped at two.
    fn void_fragment(&self, week_start: i64) -> VoidCurrency {
        let week_end = week_start + 7 * DAY;
        let in_week = |t: i64| t >= week_start && t < week_end;
        let mut all: Vec<VoidGrant> = self
            .fragment_completions()
            .into_iter()
            .map(|(at, b)| VoidGrant { at, boss: Some(b) })
            .collect();
        for at in &self.fragment_grants {
            if !self.fragment_done.iter().any(|(t, _)| t == at) {
                all.push(VoidGrant {
                    at: *at,
                    boss: None,
                });
            }
        }
        all.sort_by_key(|g| g.at);
        let all_time = all.len();
        let this_week: Vec<VoidGrant> = all.into_iter().filter(|g| in_week(g.at)).collect();
        let earned = this_week.len() as u32;
        VoidCurrency {
            earned_this_week: earned,
            cap: VOID_FRAGMENT_CAP,
            remaining: VOID_FRAGMENT_CAP.saturating_sub(earned),
            this_week,
            open_this_week: open_tasks(&self.fragment_taken, &self.fragment_done, week_start),
            all_time,
        }
    }
}

/// Tasks taken in the week whose boss has not paid in it, one per boss.
fn open_tasks(taken: &[(i64, String)], done: &[(i64, String)], week_start: i64) -> Vec<VoidTask> {
    let week_end = week_start + 7 * DAY;
    let in_week = |t: i64| t >= week_start && t < week_end;
    let paid: std::collections::BTreeSet<&str> = done
        .iter()
        .filter(|(t, _)| in_week(*t))
        .map(|(_, b)| b.as_str())
        .collect();
    let mut open: Vec<VoidTask> = Vec::new();
    for (at, boss) in taken.iter().filter(|(t, _)| in_week(*t)) {
        if paid.contains(boss.as_str()) || open.iter().any(|o| o.boss == *boss) {
            continue;
        }
        open.push(VoidTask {
            boss: boss.clone(),
            assigned: *at,
        });
    }
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-07-28T00:00:00Z — a Tuesday, the day the game launched.
    const TUE: i64 = 1_785_196_800;

    /// The reset instant itself: Tuesday at [`RESET_HOUR`], which is where a
    /// lockout period actually begins. Tuesday *midnight* still belongs to the
    /// week before.
    const TUE_RESET: i64 = TUE + RESET_HOUR * 3600;

    #[test]
    fn difficulty_parses_from_the_zone_name() {
        assert_eq!(difficulty_of("Nagafen's Lair - Solo"), 0);
        assert_eq!(difficulty_of("Nagafen's Lair - Solo 1 (Awakened)"), 1);
        assert_eq!(difficulty_of("The Plane of Hate 2 (Adaptive)"), 2);
        assert_eq!(difficulty_of("Nagafen's Lair - Solo 3 (Fused)"), 3);
        assert_eq!(difficulty_of("Nagafen's Lair - Solo 4 (Refined)"), 4);
        // A plain zone, and a parenthesised name with no tier.
        assert_eq!(difficulty_of("The Plane of Fear - Solo"), 0);
        assert_eq!(difficulty_of("Somewhere (Odd)"), 0);
    }

    #[test]
    fn solo_zones_are_recognised() {
        assert!(is_solo_zone("Nagafen's Lair - Solo 3 (Fused)"));
        assert!(!is_solo_zone("The Plane of Hate 2 (Adaptive)"));
    }

    #[test]
    fn boss_aliases_resolve_to_one_row() {
        assert_eq!(canonical_boss("Master Yael"), Some("Master Yael"));
        assert_eq!(canonical_boss("Cazic-Thule"), Some("Cazic-Thule"));
        assert_eq!(canonical_boss("cazic thule"), Some("Cazic-Thule"));
        assert_eq!(canonical_boss("Lord Nagafen"), Some("Lord Nagafen"));
        assert_eq!(canonical_boss("a fire giant warrior"), None);
        // The log uses the full title for Innoruuk.
        assert_eq!(
            canonical_boss("Innoruuk, the Prince of Hate"),
            Some("Innoruuk")
        );
        // Trash that merely mentions the god must not match.
        assert_eq!(canonical_boss("Cleric of Innoruuk"), None);
        assert_eq!(canonical_boss("Innoruuk`s Chosen"), None);
    }

    #[test]
    fn weekday_matches_the_calendar() {
        // 2026-07-28 is a Tuesday.
        assert_eq!(weekday(TUE), 2);
        assert_eq!(weekday(TUE + DAY), 3); // Wednesday
        assert_eq!(weekday(TUE - DAY), 1); // Monday
        assert_eq!(weekday(TUE + 5 * DAY), 7); // Sunday
    }

    #[test]
    fn week_starts_on_the_reset_tuesday() {
        // Midweek Friday resolves back to Tuesday's reset.
        let fri = TUE + 3 * DAY + 15 * 3600;
        assert_eq!(week_start(fri), TUE_RESET);
        // The reset instant is its own week start.
        assert_eq!(week_start(TUE_RESET), TUE_RESET);
        assert_eq!(week_start(TUE_RESET + 3600), TUE_RESET);
        // The following Monday still belongs to that week.
        assert_eq!(week_start(TUE + 6 * DAY), TUE_RESET);
        // The next Tuesday's reset starts a new one.
        assert_eq!(week_start(TUE_RESET + 7 * DAY), TUE_RESET + 7 * DAY);
    }

    /// The case that fixed the reset hour: a player clearing four difficulties
    /// back to back on reset day must land in one week, not two.
    ///
    /// Innoruuk at d0/d1/d2/d3 on Tuesday 18 August, at 10:19, 10:29, 10:45
    /// and 11:05. With the reset modelled an hour late the first three fell
    /// into the expiring week and the board showed them as never killed, which
    /// is what a player noticed and reported.
    #[test]
    fn a_sweep_across_reset_day_belongs_to_one_week() {
        let sweep = [
            TUE + 10 * 3600 + 19 * 60,
            TUE + 10 * 3600 + 29 * 60,
            TUE + 10 * 3600 + 45 * 60,
            TUE + 11 * 3600 + 5 * 60,
        ];
        let weeks: Vec<i64> = sweep.iter().map(|t| week_start(*t)).collect();
        assert!(
            weeks.iter().all(|w| *w == TUE_RESET),
            "the whole sweep is this week's: {weeks:?}"
        );
        // And it is genuinely the new week, not the one that just ended.
        assert_ne!(weeks[0], TUE_RESET - 7 * DAY);
    }

    /// The hours before the reset on reset day are the *end* of the old week,
    /// not the start of the new one. Getting this backwards cleared the grid
    /// ten hours early, showing bosses as lootable while they were still
    /// locked.
    #[test]
    fn tuesday_before_the_reset_is_still_last_week() {
        assert_eq!(week_start(TUE + 3600), TUE_RESET - 7 * DAY);
        assert_eq!(week_start(TUE_RESET - 1), TUE_RESET - 7 * DAY);
    }

    #[test]
    fn day_start_is_the_preceding_reset_hour() {
        let mid_afternoon = TUE + 15 * 3600;
        assert_eq!(day_start(mid_afternoon), TUE_RESET);
        assert_eq!(day_start(TUE_RESET + DAY + 60), TUE_RESET + DAY);
        // Early morning belongs to the day before, which is the whole point of
        // a reset hour that is not midnight.
        assert_eq!(day_start(TUE + 3600), TUE_RESET - DAY);
    }

    #[test]
    fn a_kill_marks_both_lockouts() {
        let mut t = LockoutTracker::new();
        let killed_at = TUE + 3 * DAY + 12 * 3600; // Friday lunchtime
        assert!(t.on_kill(
            killed_at,
            "Lord Nagafen",
            Some("Nagafen's Lair - Solo 3 (Fused)")
        ));

        let r = t.report(killed_at + 3600);
        let cell = r
            .cells
            .iter()
            .find(|c| c.boss == "Lord Nagafen" && c.difficulty == 3)
            .unwrap();
        assert!(cell.weekly_done);
        assert!(cell.daily_done);
        assert_eq!(cell.kills_this_week, 1);

        // A different difficulty of the same boss is untouched.
        let other = r
            .cells
            .iter()
            .find(|c| c.boss == "Lord Nagafen" && c.difficulty == 4)
            .unwrap();
        assert!(!other.weekly_done);
    }

    /// The daily clears overnight while the weekly holds until Tuesday.
    #[test]
    fn daily_resets_before_the_weekly_does() {
        let mut t = LockoutTracker::new();
        let killed_at = TUE + 12 * 3600; // Tuesday midday
        t.on_kill(
            killed_at,
            "Master Yael",
            Some("The Ruins of Old Paineel - Solo"),
        );

        // Next day: daily has rolled over, weekly has not.
        let r = t.report(TUE + DAY + 12 * 3600);
        let cell = r
            .cells
            .iter()
            .find(|c| c.boss == "Master Yael" && c.difficulty == 0)
            .unwrap();
        assert!(cell.weekly_done, "weekly holds until the next Tuesday");
        assert!(!cell.daily_done, "daily should have reset overnight");

        // The following Tuesday morning, still before the reset hour, the
        // weekly is very much not clear yet.
        let early = t.report(TUE_RESET + 7 * DAY - 3600);
        assert!(
            early
                .cells
                .iter()
                .find(|c| c.boss == "Master Yael" && c.difficulty == 0)
                .unwrap()
                .weekly_done,
            "an hour before the reset the lockout still holds"
        );

        // After the reset hour: both clear.
        let r2 = t.report(TUE_RESET + 7 * DAY + 3600);
        let cell2 = r2
            .cells
            .iter()
            .find(|c| c.boss == "Master Yael" && c.difficulty == 0)
            .unwrap();
        assert!(!cell2.weekly_done);
        assert!(!cell2.daily_done);
    }

    #[test]
    fn untracked_creatures_are_ignored() {
        let mut t = LockoutTracker::new();
        assert!(!t.on_kill(TUE, "a fire giant warrior", Some("Nagafen's Lair")));
        assert!(t.kills().is_empty());
    }

    /// Builds change over a character's life; a kill must be remembered
    /// against the build that actually made it.
    #[test]
    fn kills_are_grouped_by_the_build_that_made_them() {
        let mut t = LockoutTracker::new();
        t.on_kill(
            TUE,
            "Lord Nagafen",
            Some("Nagafen's Lair - Solo 4 (Refined)"),
        );
        t.on_kill(
            TUE + 100,
            "Master Yael",
            Some("The Ruins of Old Paineel - Solo"),
        );
        // An older build, earlier.
        t.on_kill(
            TUE - 500_000,
            "Cazic-Thule",
            Some("The Plane of Fear - Solo"),
        );

        let label = |ts: i64| {
            if ts < TUE - 1000 {
                "WAR/DRU/ROG".to_string()
            } else {
                "WAR/DRU/BRD".to_string()
            }
        };
        let builds = t.builds(&label);
        assert_eq!(builds.len(), 2);
        assert_eq!(builds[0].build, "WAR/DRU/BRD", "most recent build first");
        assert_eq!(builds[0].total_kills, 2);
        // Hardest clear leads.
        assert_eq!(builds[0].clears[0].boss, "Lord Nagafen");
        assert_eq!(builds[0].clears[0].difficulty, 4);
        assert_eq!(builds[1].build, "WAR/DRU/ROG");
    }

    #[test]
    fn kills_without_a_known_build_group_separately() {
        let mut t = LockoutTracker::new();
        t.on_kill(TUE, "Lady Vox", Some("The Permafrost Caverns - Solo"));
        assert_eq!(t.builds(&|_| String::new())[0].build, "unknown");
    }

    #[test]
    fn kills_between_counts_a_period() {
        let mut t = LockoutTracker::new();
        t.on_kill(TUE + 100, "Lady Vox", Some("x"));
        t.on_kill(TUE + DAY + 100, "Master Yael", Some("x"));
        assert_eq!(t.kills_between(TUE, TUE + DAY), 1);
        assert_eq!(t.kills_between(TUE, TUE + 2 * DAY), 2);
    }

    #[test]
    fn grid_covers_every_boss_and_difficulty() {
        let t = LockoutTracker::new();
        let r = t.report(TUE);
        assert_eq!(
            r.total_cells,
            TRACKED_BOSSES.len() * (MAX_DIFFICULTY as usize + 1)
        );
        assert_eq!(r.weekly_cleared, 0);
        assert_eq!(r.bosses.len(), TRACKED_BOSSES.len());
        assert!(
            r.bosses.iter().any(|b| b == "Phinigel Autropos"),
            "Kedge Keep's named is tracked too: {:?}",
            r.bosses
        );
    }

    /// The void currency is capped weekly, and the log states neither the cap
    /// nor what earned a grant — only that one arrived.
    #[test]
    fn void_currency_counts_against_the_weekly_cap() {
        let mut t = LockoutTracker::new();
        // Three in the week, which is the cap.
        for at in [TUE_RESET + 3600, TUE_RESET + 2 * DAY, TUE_RESET + 3 * DAY] {
            t.on_item_granted(at, VOID_CURRENCY);
        }
        // Last week's does not count toward this one.
        t.on_item_granted(TUE_RESET - DAY, VOID_CURRENCY);
        // Nor does anything else handed to you.
        t.on_item_granted(TUE_RESET + 4 * DAY, "Mote of Major Potential");

        let v = t.report(TUE_RESET + 4 * DAY).void_currency;
        assert_eq!(v.earned_this_week, 3);
        assert_eq!(v.cap, VOID_CURRENCY_CAP);
        assert_eq!(v.remaining, 0, "capped out");
        assert_eq!(v.this_week.len(), 3);
        assert_eq!(v.all_time, 4, "last week's is still on the record");

        // The following week starts clean.
        let next = t.report(TUE_RESET + 7 * DAY + 3600).void_currency;
        assert_eq!(next.earned_this_week, 0);
        assert_eq!(next.remaining, VOID_CURRENCY_CAP);
    }

    /// Kunark raids pay Void-Touched Potential with no line, under the cap
    /// every raid shares: after three classic grants a Kunark raid pays none.
    #[test]
    fn a_kunark_raid_pays_void_touched_potential_under_the_shared_cap() {
        let mut t = LockoutTracker::new();
        let task = "Fragment of the Void - Veeshans Guardians - Weekly";
        // Three updates, one a guardian: one raid, one reward.
        for at in [TUE_RESET + 100, TUE_RESET + 200, TUE_RESET + 300] {
            t.on_task_updated(at, task);
        }
        t.on_task_updated(TUE_RESET + 900, "Fragment of the Void - Trakanon - Weekly");
        let v = t.report(TUE_RESET + 1000).void_currency;
        assert_eq!(v.earned_this_week, 2);
        assert_eq!(v.this_week[0].at, TUE_RESET + 300);
        // A classic grant makes three; a fourth raid's would pass the cap.
        t.on_item_granted(TUE_RESET + 2000, VOID_CURRENCY);
        t.on_task_updated(
            TUE_RESET + 3000,
            "Fragment of the Void - Venril Sathir - Weekly",
        );
        let v = t.report(TUE_RESET + 4000).void_currency;
        assert_eq!((v.earned_this_week, v.remaining), (3, 0));

        // Next week, three classic grants first leave a Kunark raid nothing.
        let wk = TUE_RESET + 7 * DAY;
        for i in 1..=3 {
            t.on_item_granted(wk + i * 100, VOID_CURRENCY);
        }
        t.on_task_updated(wk + 1000, "Fragment of the Void - Trakanon - Weekly");
        let v = t.report(wk + 2000).void_currency;
        assert_eq!(v.earned_this_week, 3);
        assert!(v.this_week.iter().all(|g| g.boss.is_none()));
        assert_eq!(v.all_time, 6);
    }

    /// The reward line names no source; the task does. Zoning in assigns
    /// `Potential of the Void - <boss> - Weekly`, and it completes on the same
    /// second the item arrives.
    #[test]
    fn a_void_reward_is_attributed_to_the_task_that_paid_it() {
        let mut t = LockoutTracker::new();
        let at = TUE_RESET + 3600;
        t.on_task_assigned(at - 600, "Potential of the Void - Master Yael - Weekly");
        t.on_task_updated(at, "Potential of the Void - Master Yael - Weekly");
        t.on_item_granted(at, VOID_CURRENCY);

        // A second zone-in with the boss still standing.
        t.on_task_assigned(at + 1000, "Potential of the Void - Lady Vox - Weekly");

        let v = t.report(at + 2000).void_currency;
        assert_eq!(v.earned_this_week, 1);
        assert_eq!(v.remaining, 2);
        assert_eq!(v.this_week[0].boss.as_deref(), Some("Master Yael"));
        assert_eq!(
            v.open_this_week
                .iter()
                .map(|o| o.boss.as_str())
                .collect::<Vec<_>>(),
            vec!["Lady Vox"],
            "taken, not yet paid"
        );

        // Re-entering the zone re-assigns the same task; that is still one
        // piece of unfinished business.
        t.on_task_assigned(at + 1500, "Potential of the Void - Lady Vox - Weekly");
        assert_eq!(t.report(at + 2000).void_currency.open_this_week.len(), 1);

        // Once it pays, it is no longer open.
        t.on_task_updated(at + 3000, "Potential of the Void - Lady Vox - Weekly");
        t.on_item_granted(at + 3000, VOID_CURRENCY);
        let v = t.report(at + 4000).void_currency;
        assert!(v.open_this_week.is_empty());
        assert_eq!(v.earned_this_week, 2);
        assert_eq!(v.this_week[1].boss.as_deref(), Some("Lady Vox"));
    }

    /// The task writes bosses the way the quest text does, not the way the
    /// kill line does.
    #[test]
    fn void_task_names_resolve_to_tracked_bosses() {
        let b = |s: &str| void_task_boss(s);
        assert_eq!(
            b("Potential of the Void - Cazic Thule - Weekly"),
            Some("Cazic-Thule"),
            "the task drops the hyphen"
        );
        assert_eq!(
            b("Potential of the Void - Innoruuk - Weekly"),
            Some("Innoruuk"),
            "and the title"
        );
        assert_eq!(
            b("Potential of the Void - Phinigel Autropos - Weekly"),
            Some("Phinigel Autropos")
        );
        // Anything else assigned that week is not a void task.
        assert_eq!(b("Slay the Gnolls - Weekly"), None);
        assert_eq!(b("Potential of the Void - Somebody Else - Weekly"), None);
    }

    /// A reward with no task completing beside it is still a reward.
    #[test]
    fn an_unattributed_reward_still_counts_against_the_cap() {
        let mut t = LockoutTracker::new();
        t.on_item_granted(TUE_RESET + 60, VOID_CURRENCY);
        let v = t.report(TUE_RESET + 120).void_currency;
        assert_eq!(v.earned_this_week, 1, "the cap is on the item");
        assert_eq!(v.this_week[0].boss, None, "but nothing says what paid it");
    }

    /// Trakanon's weekly task pays a Void Fragment of the Beyond, with no
    /// grant line: the completion is the reward. Two a week, under a cap of its
    /// own apart from Void-Touched Potential's.
    #[test]
    fn a_fragment_task_counts_against_its_own_cap() {
        let mut t = LockoutTracker::new();
        let at = TUE_RESET + 2 * DAY;
        let task = "Fragment of the Void - Trakanon - Weekly";
        t.on_task_assigned(at - 900, task);
        let v = t.report(at - 600).void_fragment;
        assert_eq!(v.cap, VOID_FRAGMENT_CAP);
        assert_eq!(v.open_this_week.len(), 1, "taken, Trakanon still standing");
        assert_eq!(v.open_this_week[0].boss, "Trakanon");

        t.on_task_updated(at, task);
        let r = t.report(at + 60);
        assert_eq!(r.void_fragment.earned_this_week, 1);
        assert_eq!(r.void_fragment.remaining, 1);
        assert_eq!(
            r.void_fragment.this_week[0].boss.as_deref(),
            Some("Trakanon")
        );
        assert!(r.void_fragment.open_this_week.is_empty());
        // Every raid pays Void-Touched Potential too, a Kunark one silently.
        assert_eq!(r.void_currency.earned_this_week, 1);
        assert_eq!(
            r.void_currency.this_week[0].boss.as_deref(),
            Some("Trakanon")
        );

        // A grant line on the same second is the same fragment, not a second.
        t.on_item_granted(at, VOID_FRAGMENT);
        assert_eq!(t.report(at + 60).void_fragment.earned_this_week, 1);

        // Skyfire's task names the raid, and the grid row is that raid.
        assert_eq!(
            fragment_task_boss("Fragment of the Void - Guardians of the Peak - Weekly").as_deref(),
            Some("Guardians of the Peak")
        );
        assert_eq!(canonical_boss("Gorenaire"), Some("Guardians of the Peak"));

        // Chardok's royals are one raid, the task's row.
        assert_eq!(
            fragment_task_boss("Fragment of the Void - Chardok Royals - Weekly").as_deref(),
            Some("Chardok Royals")
        );
        for royal in [
            "Prince Selrach Di`Zok",
            "Overking Bathezid",
            "Queen Velazul Di`Zok",
        ] {
            assert_eq!(canonical_boss(royal), Some("Chardok Royals"), "{royal}");
            assert!(is_kunark(canonical_boss(royal).unwrap()));
        }

        // An untracked Kunark raid is still named as the task writes it.
        t.on_task_updated(at + DAY, "Fragment of the Void - Venril Sathir - Weekly");
        let v = t.report(at + DAY + 60).void_fragment;
        assert_eq!(v.earned_this_week, 2);
        assert_eq!(v.remaining, 0, "capped");
        assert_eq!(v.this_week[1].boss.as_deref(), Some("Venril Sathir"));
        assert_eq!(
            t.report(TUE_RESET + 7 * DAY + 60)
                .void_fragment
                .earned_this_week,
            0
        );
    }

    /// Killing the boss's pet is not killing the boss.
    #[test]
    fn phinigels_pet_is_not_phinigel() {
        assert_eq!(
            canonical_boss("Phinigel Autropos"),
            Some("Phinigel Autropos")
        );
        assert_eq!(canonical_boss("phinigel"), Some("Phinigel Autropos"));
        assert_eq!(canonical_boss("Phinigel Autropos pet"), None);
    }

    /// 2026-08-18 (a Tuesday, daylight saving) and 2026-12-01 (a Tuesday,
    /// standard time), midnight UTC.
    const AUG_18: i64 = 1_787_011_200;
    const DEC_1: i64 = 1_796_083_200;

    #[test]
    fn the_test_dates_are_what_they_say() {
        assert_eq!(civil_from_days(AUG_18 / DAY), (2026, 8, 18));
        assert_eq!(civil_from_days(DEC_1 / DAY), (2026, 12, 1));
        assert_eq!(weekday(AUG_18), 2);
        assert_eq!(weekday(DEC_1), 2);
        assert_eq!(days_from_civil(2026, 8, 18), AUG_18 / DAY);
    }

    #[test]
    fn daylight_saving_follows_the_us_rule() {
        let d = |m, day| days_from_civil(2026, m, day);
        // 2026: from Sunday 8 March to Sunday 1 November.
        assert!(!us_dst(d(3, 7)));
        assert!(us_dst(d(3, 8)));
        assert!(us_dst(d(10, 31)));
        assert!(!us_dst(d(11, 1)));
        assert!(!us_dst(d(1, 15)));
    }

    /// One reset instant for everybody, wherever their clock is; and for a
    /// US Central player it is the 10:00 the old rule used, in summer and
    /// in winter.
    #[test]
    fn the_reset_is_one_instant_on_every_clock() {
        for (base, central) in [(AUG_18, -5 * 3600), (DEC_1, -6 * 3600)] {
            // An instant in the afternoon UTC of that Tuesday.
            let utc = base + 20 * 3600;
            let mut resets = Vec::new();
            for off in [central, -7 * 3600, -8 * 3600, 0, 3600, 9 * 3600 + 1800] {
                let log_now = utc + off;
                resets.push(day_start_at(log_now, Some(off)) - off);
                assert_eq!(
                    week_start_at(log_now, Some(off)) - off,
                    resets[0],
                    "a Tuesday's reset starts the week"
                );
            }
            assert!(resets.iter().all(|&r| r == resets[0]), "{resets:?}");
            // 11:00 Eastern: 15:00 UTC in summer, 16:00 in winter.
            let hour = if base == AUG_18 { 15 } else { 16 };
            assert_eq!(resets[0], base + hour * 3600);
            // The Central player's clock reads 10:00, as the old rule says.
            let log_now = utc + central;
            assert_eq!(day_start_at(log_now, Some(central)), day_start(log_now));
            assert_eq!(week_start_at(log_now, Some(central)), week_start(log_now));
        }
    }

    #[test]
    fn before_the_reset_the_day_is_the_one_before() {
        let off = -5 * 3600;
        // 14:59 UTC on the 18th is before the reset: the 17th's still holds.
        let r = day_start_at(AUG_18 + 15 * 3600 - 60 + off, Some(off)) - off;
        assert_eq!(r, AUG_18 - DAY + 15 * 3600);
        // Without an offset, the log's clock rule stands.
        assert_eq!(day_start_at(AUG_18, None), day_start(AUG_18));
    }

    /// Veeshan's Peak updates its fragment task once for each of its three;
    /// that is one raid, so one fragment, at the last of them.
    #[test]
    fn a_raid_of_three_pays_one_fragment_a_week() {
        let mut t = LockoutTracker::new();
        let task = "Fragment of the Void - Veeshans Guardians - Weekly";
        t.on_task_assigned(TUE_RESET + 60, task);
        for (i, who) in ["Nexona", "Hoshkar", "Phara Dar"].iter().enumerate() {
            let at = TUE_RESET + 600 * (i as i64 + 1);
            assert!(t.on_kill(at, who, Some("Veeshan's Peak - Solo")));
            t.on_task_updated(at, task);
        }
        t.on_task_updated(
            TUE_RESET + 4000,
            "Fragment of the Void - Drusella Sathir - Weekly",
        );
        let f = t.report(TUE_RESET + 5000).void_fragment;
        assert_eq!(f.earned_this_week, 2);
        assert_eq!(f.remaining, 0);
        let veeshan = f
            .this_week
            .iter()
            .find(|g| g.boss.as_deref() == Some("Veeshan's Guardians"));
        assert_eq!(veeshan.map(|g| g.at), Some(TUE_RESET + 1800));
        let r = t.report(TUE_RESET + 5000);
        let cell = r
            .cells
            .iter()
            .find(|c| c.boss == "Veeshan's Guardians" && c.difficulty == 0)
            .unwrap();
        assert_eq!((cell.weekly_done, cell.kills_this_week), (true, 3));
    }

    #[test]
    fn every_kunark_raid_is_on_the_grid() {
        let r = LockoutTracker::new().report(TUE_RESET);
        assert_eq!(r.kunark.len(), KUNARK_RAIDS.len());
        assert!(r.kunark.iter().all(|k| r.bosses.contains(k)));
        assert!(!is_kunark("Innoruuk"));
    }

    /// An alias's log is the same character: its kills lock the grid too.
    #[test]
    fn another_logs_kills_count_once_merged() {
        let mut a = LockoutTracker::new();
        let mut b = LockoutTracker::new();
        a.on_kill(
            TUE_RESET + 100,
            "Lord Nagafen",
            Some("Nagafen's Lair - Solo 4 (Refined)"),
        );
        b.on_kill(
            TUE_RESET + 200,
            "Lady Vox",
            Some("Permafrost Caverns - Solo 4 (Refined)"),
        );
        b.on_item_granted(TUE_RESET + 200, VOID_CURRENCY);
        a.merge(&b);
        let r = a.report(TUE_RESET + 300);
        assert_eq!(r.weekly_cleared, 2);
        assert_eq!(r.void_currency.earned_this_week, 1);
    }

    /// A raid counts once toward its era's reincarnation token, however
    /// often and at however many tiers it is killed that week; last week's
    /// kills do not.
    #[test]
    fn each_era_s_raids_count_toward_their_own_reincarnation_token() {
        let mut t = LockoutTracker::new();
        let nag = Some("Nagafen's Lair 4 (Refined)");
        t.on_kill(
            TUE_RESET - 100,
            "Lady Vox",
            Some("Permafrost Keep 4 (Refined)"),
        );
        t.on_kill(TUE_RESET + 100, "Lord Nagafen", nag);
        t.on_kill(TUE_RESET + 200, "Lord Nagafen", nag);
        t.on_kill(
            TUE_RESET + 300,
            "Lord Nagafen",
            Some("Nagafen's Lair 1 (Awakened)"),
        );
        t.on_kill(TUE_RESET + 400, "Trakanon", Some("Sebilis 4 (Refined)"));
        let r = t.report(TUE_RESET + 500);
        let classic = r
            .reincarnation
            .iter()
            .find(|x| x.kind == "classic")
            .unwrap();
        let kunark = r.reincarnation.iter().find(|x| x.kind == "kunark").unwrap();
        assert_eq!((classic.done, classic.goal), (1, 3));
        assert_eq!(
            (classic.steps[0].difficulty, classic.steps[0].at),
            (4, TUE_RESET + 100)
        );
        assert_eq!(
            (kunark.done, kunark.steps[0].what.as_str()),
            (1, "Trakanon")
        );
        assert_eq!(kunark.token, REINCARNATION_TOKEN);
    }

    /// The dungeon task's lines, as the log wrote them on its first crawl.
    #[test]
    fn the_dungeon_token_task_is_noted_when_taken_and_updated() {
        let mut t = LockoutTracker::new();
        t.on_task_assigned(TUE_RESET - 50, DUNGEON_REINCARNATION_TOKEN);
        t.on_task_assigned(TUE_RESET + 100, DUNGEON_REINCARNATION_TOKEN);
        t.on_task_updated(TUE_RESET + 100, DUNGEON_REINCARNATION_TOKEN);
        t.on_task_updated(TUE_RESET + 100, DUNGEON_REINCARNATION_TOKEN);
        let r = t.report(TUE_RESET + 500);
        let d = r
            .reincarnation
            .iter()
            .find(|x| x.kind == "dungeon")
            .unwrap();
        assert_eq!(d.token, DUNGEON_REINCARNATION_TOKEN);
        assert_eq!(
            (d.task_taken, d.task_updated),
            (Some(TUE_RESET + 100), Some(TUE_RESET + 100))
        );
        let c = r
            .reincarnation
            .iter()
            .find(|x| x.kind == "classic")
            .unwrap();
        assert_eq!(c.task_taken, None);
    }
}
