//! Line parsing: raw EverQuest log text into [`LogEntry`] values.
//!
//! # Approach
//!
//! Every rule is a regex. Matching them one at a time over a 48 MB log would
//! mean ~40 scans per line, so we compile all patterns into a [`RegexSet`](regex::RegexSet),
//! which finds every candidate rule in a single pass, then re-run only the
//! candidates to extract captures.
//!
//! Rule order encodes precedence: the first candidate that yields a complete
//! match wins. Ordering matters because the sentence forms genuinely overlap —
//! for example a spell hit ("... for 4 points of *magic* damage by Shallow
//! Breath") and a melee hit ("... for 33 points of damage") differ only by the
//! damage-type word, so the spell rule must be tried first.

use crate::event::*;

mod rules;
mod timestamp;

use rules::*;
pub(crate) use timestamp::days_from_civil;
pub use timestamp::split_timestamp;

/// Parses raw log lines. Holds the logging character's name so `You` can be
/// resolved for display, and so self-referential lines are attributed correctly.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Parser {
    player: String,
}

impl Parser {
    pub fn new(player: impl Into<String>) -> Self {
        Parser {
            player: player.into(),
        }
    }

    /// Infer the character name from an EverQuest log filename, which follows
    /// the convention `eqlog_<Character>_<server>.txt`.
    pub fn player_from_filename(path: &str) -> Option<String> {
        Self::identity_from_filename(path).map(|(name, _)| name)
    }

    /// The character and server a log belongs to.
    ///
    /// The client names its logs `eqlog_<Character>_<server>.txt`, which is
    /// the only place either appears — nothing inside the file states which
    /// server it came from. History is keyed on both, so an alt or a second
    /// server does not silently merge into the same records.
    pub fn identity_from_filename(path: &str) -> Option<(String, String)> {
        let base = path.rsplit(['/', '\\']).next()?;
        let rest = base.strip_prefix("eqlog_")?;
        let rest = rest.strip_suffix(".txt").unwrap_or(rest);
        let (name, server) = rest.split_once('_')?;
        if name.is_empty() {
            return None;
        }
        Some((
            name.to_string(),
            Self::server_without_rotation(server).to_string(),
        ))
    }

    /// A server name with a log rotation's date taken off.
    ///
    /// A rotated copy keeps the client's name and gains a date --
    /// `eqlog_Faul_rivervale-260808.txt` -- and reading the server straight
    /// off it put `rivervale-260808`, `rivervale-260831` and `rivervale-260908`
    /// on eqldb's server list as three servers. No EverQuest server name ends
    /// in `-` and digits, so the suffix is the rotation's and not the
    /// server's.
    pub fn server_without_rotation(server: &str) -> &str {
        match server.rsplit_once('-') {
            Some((base, date))
                if !base.is_empty()
                    && !date.is_empty()
                    && date.bytes().all(|b| b.is_ascii_digit()) =>
            {
                base
            }
            _ => server,
        }
    }

    pub fn player(&self) -> &str {
        &self.player
    }

    /// Build an actor, folding the logging character's own name onto
    /// [`Actor::You`].
    ///
    /// The client mixes both forms freely — "You healed Tharn", "Tharn goes into
    /// a berserker frenzy" — and treating them as different actors would split
    /// one character's stats across two rows, halving self-healing and hiding
    /// damage taken.
    fn actor(&self, raw: &str) -> Actor {
        let a = Actor::parse(raw);
        match &a {
            Actor::Named(n) if n.eq_ignore_ascii_case(&self.player) => Actor::You,
            _ => a,
        }
    }

    /// Parse one full log line, including the bracketed timestamp.
    ///
    /// Returns `None` only when the line has no parseable timestamp (blank
    /// lines and the occasional un-timestamped banner the client writes).
    pub fn parse_line(&self, line: &str) -> Option<LogEntry> {
        let (timestamp, body) = split_timestamp(line)?;
        Some(LogEntry {
            timestamp,
            event: self.parse_body(body),
            raw: line.to_string(),
        })
    }

    /// Classify the message portion of a line (timestamp already stripped).
    pub fn parse_body(&self, body: &str) -> Event {
        for idx in COMPILED.set.matches(body).into_iter() {
            let Some(caps) = COMPILED.regexes[idx].captures(body) else {
                continue;
            };
            let g = |n: &str| caps.name(n).map(|m| m.as_str());
            // Numbers. A capture the rule leaves out is 0; one that is there
            // but is not a number up to MAX_AMOUNT marks the whole match bad,
            // and a bad match is dropped below, as though the rule had not
            // matched: the line falls to the next rule and in the end to
            // `Unknown`, never into a tracker as a wrong 0 or a wrapped value.
            let bad = std::cell::Cell::new(false);
            let num = |n: &str| match g(n) {
                None => 0,
                Some(s) => match s.trim().parse::<u64>() {
                    Ok(v) if v <= MAX_AMOUNT => v,
                    _ => {
                        bad.set(true);
                        0
                    }
                },
            };
            let num32 = |n: &str| {
                u32::try_from(num(n)).unwrap_or_else(|_| {
                    bad.set(true);
                    0
                })
            };
            // Seconds from `(capture, seconds per unit)` parts, checked.
            let secs = |parts: &[(&str, u64)]| {
                parts
                    .iter()
                    .try_fold(0u64, |acc, &(n, unit)| {
                        num(n).checked_mul(unit).and_then(|v| acc.checked_add(v))
                    })
                    .unwrap_or_else(|| {
                        bad.set(true);
                        0
                    })
            };

            let ev = match COMPILED.ids[idx] {
                RuleId::SpellDamage => Event::Damage {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::DirectSpell,
                    ability: g("spell").map(str::to_string),
                    damage_type: g("dtype").map(str::to_string),
                    flags: Flags::parse(g("flags")),
                },
                RuleId::DotTickYours => Event::Damage {
                    source: Actor::You,
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::DamageOverTime,
                    ability: g("spell").map(str::to_string),
                    damage_type: None,
                    flags: Flags::parse(g("flags")),
                },
                RuleId::DotTickOther => Event::Damage {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::DamageOverTime,
                    ability: g("spell").map(str::to_string),
                    damage_type: None,
                    flags: Flags::parse(g("flags")),
                },
                // Nobody is named, and unlike `NonMeleeGeneric` there is no
                // arguing the damage back to you: the same sentence covers your
                // dots, a group member's, and a mob's dot ticking on your ally.
                // Checked rather than assumed — of the 35 distinct spells in
                // this form in the main log, 6 are ever seen as "from your", so
                // crediting you would be wrong most of the time. It goes down
                // as damage nobody can be shown to have dealt, which keeps it
                // in the encounter and out of anyone's output.
                RuleId::DotTickUnattributed => Event::Damage {
                    source: Actor::Named(UNSEEN_ATTACKER.to_string()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::DamageOverTime,
                    ability: g("spell").map(str::to_string),
                    damage_type: None,
                    flags: Flags::parse(g("flags")),
                },
                RuleId::DamageShieldYours => Event::Damage {
                    source: Actor::You,
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::DamageShield,
                    ability: g("medium").map(str::to_string),
                    damage_type: Some("non-melee".into()),
                    flags: Flags::default(),
                },
                RuleId::DamageShieldOther => Event::Damage {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::DamageShield,
                    ability: g("medium").map(str::to_string),
                    damage_type: Some("non-melee".into()),
                    flags: Flags::default(),
                },
                RuleId::NonMeleeGeneric => {
                    let target = self.actor(g("tgt").unwrap_or_default());
                    Event::Damage {
                        // The line names nobody. When a creature took the
                        // damage it was almost certainly yours — that is what
                        // this line is, a nuke of yours the client did not name.
                        // When *you* took it, that reasoning inverts: you did
                        // not hit yourself, and saying you did would add the
                        // damage to your own output and list you among your own
                        // attackers. There is nothing in the log to name the
                        // real one, so it is named as unknown instead.
                        source: if target.is_you() {
                            Actor::Named(UNSEEN_ATTACKER.to_string())
                        } else {
                            Actor::You
                        },
                        target,
                        amount: num("amt"),
                        kind: DamageKind::DirectSpell,
                        ability: None,
                        damage_type: Some("non-melee".into()),
                        flags: Flags::default(),
                    }
                }
                RuleId::MeleeYou => Event::Damage {
                    source: Actor::You,
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::Melee,
                    ability: g("verb").map(str::to_string),
                    damage_type: None,
                    flags: Flags::parse(g("flags")),
                },
                RuleId::MeleeOther => Event::Damage {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::Melee,
                    ability: g("verb").map(str::to_string),
                    damage_type: None,
                    flags: Flags::parse(g("flags")),
                },
                RuleId::MissYou => Event::Miss {
                    source: Actor::You,
                    target: self.actor(g("tgt").unwrap_or_default()),
                    ability: g("verb").map(str::to_string),
                    flags: Flags::parse(g("flags")),
                },
                RuleId::MissOther => Event::Miss {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    ability: g("verb").map(str::to_string),
                    flags: Flags::parse(g("flags")),
                },
                RuleId::AbsorbBlow | RuleId::AbsorbThorns => Event::Absorbed {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                },
                RuleId::HealSelf => {
                    let src = self.actor(g("src").unwrap_or_default());
                    Event::Heal {
                        target: src.clone(),
                        source: src,
                        amount: num("amt"),
                        attempted: g("full").and_then(|s| s.parse().ok()),
                        spell: g("spell").map(str::to_string),
                        over_time: g("hot").is_some(),
                        flags: Flags::parse(g("flags")),
                    }
                }
                RuleId::HealOther => Event::Heal {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    attempted: g("full").and_then(|s| s.parse().ok()),
                    spell: g("spell").map(str::to_string),
                    over_time: g("hot").is_some(),
                    flags: Flags::parse(g("flags")),
                },
                RuleId::SlainByYou => Event::Death {
                    victim: self.actor(g("victim").unwrap_or_default()),
                    killer: Some(Actor::You),
                },
                RuleId::SlainByOther => Event::Death {
                    victim: self.actor(g("victim").unwrap_or_default()),
                    killer: Some(self.actor(g("killer").unwrap_or_default())),
                },
                RuleId::YouWereSlain => Event::Death {
                    victim: Actor::You,
                    killer: Some(self.actor(g("killer").unwrap_or_default())),
                },
                RuleId::LootLeft => Event::LootLeft {
                    item: g("item").unwrap_or_default().to_string(),
                    quantity: g("qty").and_then(|q| q.trim().parse().ok()).unwrap_or(1),
                    source: g("corpse").map(|c| self.actor(c)),
                },
                RuleId::LootMarked | RuleId::LootPlain => Event::Loot {
                    item: g("item").unwrap_or_default().to_string(),
                    quantity: g("qty").and_then(|q| q.trim().parse().ok()).unwrap_or(1),
                    source: g("corpse").map(|c| self.actor(c)),
                    disposition: LootDisposition::Kept,
                },
                RuleId::LootSold => Event::Loot {
                    item: g("item").unwrap_or_default().to_string(),
                    quantity: g("qty").and_then(|q| q.trim().parse().ok()).unwrap_or(1),
                    source: g("corpse").map(|c| self.actor(c)),
                    disposition: LootDisposition::Sold(Coin::parse(g("coin").unwrap_or_default())),
                },
                RuleId::LootStored => Event::Loot {
                    item: g("item").unwrap_or_default().to_string(),
                    quantity: g("qty").and_then(|q| q.trim().parse().ok()).unwrap_or(1),
                    source: g("corpse").map(|c| self.actor(c)),
                    disposition: LootDisposition::Stored {
                        destination: g("dest").unwrap_or_default().to_string(),
                    },
                },
                RuleId::LootTransmute => Event::Loot {
                    item: g("item").unwrap_or_default().to_string(),
                    quantity: g("qty").and_then(|q| q.trim().parse().ok()).unwrap_or(1),
                    source: g("corpse").map(|c| self.actor(c)),
                    disposition: LootDisposition::Transmuted {
                        into: g("into").unwrap_or_default().to_string(),
                    },
                },
                RuleId::CoinFromCorpse | RuleId::CoinSplit => Event::CoinLoot {
                    coin: Coin::parse(g("coin").unwrap_or_default()),
                },
                RuleId::MerchantSale => Event::MerchantSale {
                    coin: Coin::parse(g("coin").unwrap_or_default()),
                    item: g("item").unwrap_or_default().to_string(),
                },
                RuleId::ZoneEntered => Event::ZoneChange {
                    zone: g("zone").unwrap_or_default().to_string(),
                },
                RuleId::CastStartYou => Event::CastStart {
                    source: Actor::You,
                    spell: g("spell").unwrap_or_default().to_string(),
                    singing: false,
                },
                RuleId::SingStartYou => Event::CastStart {
                    source: Actor::You,
                    spell: g("spell").unwrap_or_default().to_string(),
                    singing: true,
                },
                RuleId::CastStartOther => Event::CastStart {
                    source: self.actor(g("src").unwrap_or_default()),
                    spell: g("spell").unwrap_or_default().to_string(),
                    singing: body.contains(" begins singing "),
                },
                RuleId::MelodyInterrupted | RuleId::SpellInterrupted => {
                    Event::CastInterrupted { source: Actor::You }
                }
                RuleId::Experience => Event::Experience {
                    percent: g("pct").and_then(|s| s.parse().ok()).unwrap_or(0.0),
                    bonus: g("bonus").is_some(),
                },
                RuleId::Consider => Event::Consider {
                    name: g("name").unwrap_or_default().trim().to_string(),
                    level: num32("level"),
                    rare: g("rare").is_some(),
                    attitude: g("attitude").unwrap_or_default().to_string(),
                    difficulty: g("difficulty").unwrap_or_default().trim().to_string(),
                },
                RuleId::ConsiderArmy => Event::ConsiderArmy,
                RuleId::CorpseDecayed => Event::CorpseDecayed {
                    npc: self.actor(g("npc").unwrap_or_default()),
                },
                RuleId::Targeted => Event::Targeted {
                    name: self.actor(g("name").unwrap_or_default()),
                    kind: g("kind").unwrap_or_default().to_string(),
                },
                RuleId::ServerVictory => Event::ServerVictory {
                    target: g("target").unwrap_or_default().to_string(),
                    credited: g("who").unwrap_or_default().to_string(),
                },
                RuleId::Location => Event::Location {
                    x: g("x").and_then(|s| s.parse().ok()).unwrap_or(0.0),
                    y: g("y").and_then(|s| s.parse().ok()).unwrap_or(0.0),
                    z: g("z").and_then(|s| s.parse().ok()).unwrap_or(0.0),
                },
                RuleId::FactionAdjusted => Event::Faction {
                    faction: g("faction").unwrap_or_default().to_string(),
                    adjustment: g("adj").and_then(|s| s.parse().ok()),
                },
                RuleId::FactionCapped => Event::Faction {
                    faction: g("faction").unwrap_or_default().to_string(),
                    adjustment: None,
                },
                RuleId::ChatChannel => Event::Chat {
                    speaker: self.actor(g("src").unwrap_or_default()),
                    channel: g("chan").unwrap_or_default().to_string(),
                    message: g("msg").unwrap_or_default().to_string(),
                },
                RuleId::ChatTellYou => Event::Tell {
                    from: self.actor(g("src").unwrap_or_default()),
                    to: Actor::You,
                    message: g("msg").unwrap_or_default().to_string(),
                },
                // "told you" is the client voicing an NPC or a pet; a
                // player's tell is "tells you". Read as a tell, the lines no
                // earlier rule claims put 5,274 NPC remarks into the Tells
                // tab on one Legends log. Chat on a channel of its own, which
                // quest and NPC tracking (say only) leave alone. The eqparser
                // fork has it as a tell.
                RuleId::ChatToldYou => Event::Chat {
                    speaker: self.actor(g("src").unwrap_or_default()),
                    channel: "told you".to_string(),
                    message: g("msg").unwrap_or_default().to_string(),
                },
                RuleId::ChatTellByYou => Event::Tell {
                    from: Actor::You,
                    to: self.actor(g("tgt").unwrap_or_default()),
                    message: g("msg").unwrap_or_default().to_string(),
                },
                RuleId::ChatSays => Event::Chat {
                    speaker: self.actor(g("src").unwrap_or_default()),
                    channel: g("verb").unwrap_or("says").to_string(),
                    message: g("msg").unwrap_or_default().to_string(),
                },
                RuleId::GroupJoined => Event::GroupChange {
                    who: self.actor(g("who").unwrap_or_default()),
                    joined: true,
                },
                RuleId::GroupLeft => Event::GroupChange {
                    who: self.actor(g("who").unwrap_or_default()),
                    joined: false,
                },
                RuleId::Activated => Event::Activated {
                    source: self.actor(g("who").unwrap_or_default()),
                    ability: g("ability").unwrap_or_default().to_string(),
                },
                RuleId::YouActivated => Event::Activated {
                    source: Actor::You,
                    ability: g("ability").unwrap_or_default().to_string(),
                },
                RuleId::OthersLooted => Event::OthersLooted {
                    looter: self.actor(g("who").unwrap_or_default()),
                    item: g("item").unwrap_or_default().to_string(),
                },
                RuleId::WhoAnonymous => Event::WhoEntry {
                    level: 0,
                    classes: String::new(),
                    title: String::new(),
                    name: g("name").unwrap_or_default().to_string(),
                    race: String::new(),
                    guild: g("guild").unwrap_or_default().to_string(),
                    zone: g("zone").unwrap_or_default().to_string(),
                },
                RuleId::WhoEntry => Event::WhoEntry {
                    level: num32("level"),
                    // Legends' abbreviations, else EverQuest's class: inside
                    // the brackets after a title past 50, the whole of it below.
                    classes: g("classes")
                        .or_else(|| g("class"))
                        .or_else(|| g("plain"))
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                    title: g("title").unwrap_or_default().trim().to_string(),
                    name: g("name").unwrap_or_default().to_string(),
                    race: g("race").unwrap_or_default().to_string(),
                    guild: g("guild").unwrap_or_default().to_string(),
                    zone: g("zone").unwrap_or_default().trim().to_string(),
                },
                RuleId::LevelUp => Event::LevelUp {
                    level: num32("level"),
                },
                RuleId::ChannelRoster => Event::ChannelRoster {
                    channels: g("list")
                        .unwrap_or_default()
                        .split(',')
                        .filter_map(|c| {
                            // "2=Necromancer(26)": drop the slot number and
                            // the occupant count, keep the name.
                            let (_, rest) = c.trim().split_once('=')?;
                            let name = rest.split('(').next()?.trim();
                            (!name.is_empty()).then(|| name.to_string())
                        })
                        .collect(),
                },
                RuleId::AbilityPointsGained => Event::AbilityPointsGained {
                    // The "an ability point" wording carries no number.
                    points: if g("points").is_some() {
                        num32("points")
                    } else {
                        1
                    },
                    unspent: num32("unspent"),
                },
                RuleId::AbilityFirstRank => Event::AbilityPointsSpent {
                    ability: g("ability").unwrap_or_default().to_string(),
                    rank: 1,
                    cost: num32("cost"),
                },
                RuleId::AbilityPointsSpent => Event::AbilityPointsSpent {
                    ability: g("ability").unwrap_or_default().to_string(),
                    rank: num32("rank"),
                    cost: num32("cost"),
                },
                RuleId::SpellSetLoaded => Event::SpellSetLoaded {
                    name: g("name").unwrap_or_default().to_string(),
                },
                RuleId::AbilityListEntry => Event::AbilityListEntry {
                    id: num32("id"),
                    ability: g("ability").unwrap_or_default().to_string(),
                },
                RuleId::AbilityListDescription => Event::AbilityListDescription {
                    text: g("text").unwrap_or_default().to_string(),
                },
                RuleId::AbilityListCost => Event::AbilityListCost {
                    cost: num32("cost"),
                },
                RuleId::Avoided => Event::Avoided {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    how: normalise_avoidance(g("how").unwrap_or_default()),
                    flags: Flags::parse(g("flags")),
                },
                RuleId::AvoidedByYou => Event::Avoided {
                    source: Actor::You,
                    target: self.actor(g("tgt").unwrap_or_default()),
                    how: normalise_avoidance(g("how").unwrap_or_default()),
                    flags: Flags::parse(g("flags")),
                },
                RuleId::ResistedYours => Event::Resisted {
                    target: self.actor(g("tgt").unwrap_or_default()),
                    spell: g("spell").unwrap_or_default().to_string(),
                },
                RuleId::ResistedGeneric => Event::Resisted {
                    target: Actor::Named("your target".into()),
                    spell: g("spell").unwrap_or_default().to_string(),
                },
                RuleId::ResistedOthers => Event::ResistedOther {
                    target: self.actor(g("tgt").unwrap_or_default()),
                    caster: self.actor(g("src").unwrap_or_default()),
                    spell: g("spell").unwrap_or_default().to_string(),
                },
                RuleId::ResistedByYou => Event::Resisted {
                    target: Actor::You,
                    spell: g("spell").unwrap_or_default().to_string(),
                },
                RuleId::SkillUp => Event::SkillUp {
                    skill: g("skill").unwrap_or_default().to_string(),
                    value: num32("value"),
                },
                RuleId::Stunned => Event::Stunned,
                RuleId::StunEnded => Event::StunEnded,
                RuleId::StunAvoided => Event::StunAvoided,
                RuleId::TaskAssigned => Event::TaskAssigned {
                    task: g("task").unwrap_or_default().to_string(),
                },
                RuleId::ReplayTimerSet | RuleId::ReplayTimerLeft => Event::ReplayTimer {
                    task: g("task").unwrap_or_default().to_string(),
                    remaining: i64::try_from(secs(&[
                        ("d", 86_400),
                        ("h", 3_600),
                        ("m", 60),
                        ("s", 1),
                    ]))
                    .unwrap_or_else(|_| {
                        bad.set(true);
                        0
                    }),
                    set: COMPILED.ids[idx] == RuleId::ReplayTimerSet,
                },
                RuleId::ItemGranted => Event::ItemGranted {
                    item: g("item").unwrap_or_default().trim().to_string(),
                },
                RuleId::TaskUpdated => Event::TaskUpdated {
                    task: g("task").unwrap_or_default().to_string(),
                },
                RuleId::AchievementEarned => Event::AchievementEarned {
                    name: g("name").unwrap_or_default().trim().to_string(),
                },
                RuleId::CraftSuccess => Event::Craft {
                    item: g("item").unwrap_or_default().to_string(),
                    success: true,
                },
                RuleId::CraftFailure => Event::Craft {
                    item: g("item").unwrap_or_default().to_string(),
                    success: false,
                },
                RuleId::ForageSuccess => Event::Forage {
                    item: Some(g("item").unwrap_or_default().trim().to_string()),
                },
                RuleId::ForageFailure => Event::Forage { item: None },
                RuleId::ComponentConsumed => Event::ComponentConsumed {
                    item: g("item").unwrap_or_default().to_string(),
                    quantity: num("qty"),
                    remaining: num("left"),
                },
                RuleId::MerchantQuotePer | RuleId::MerchantQuoteOne => Event::ItemQuoted {
                    item: g("item").unwrap_or_default().to_string(),
                    merchant: g("merchant").unwrap_or_default().to_string(),
                    coin: Coin::parse(g("coin").unwrap_or_default()),
                },
                RuleId::ItemPurchased => Event::ItemPurchased {
                    item: g("item").unwrap_or_default().to_string(),
                    quantity: num("qty"),
                    merchant: g("merchant").unwrap_or_default().to_string(),
                    coin: Coin::parse(g("coin").unwrap_or_default()),
                },
                RuleId::RecipeLearned => Event::RecipeLearned {
                    recipe: g("recipe").unwrap_or_default().to_string(),
                },
                RuleId::SongFizzle | RuleId::SpellFizzle | RuleId::SpellInterruptedNamed => {
                    Event::CastInterrupted { source: Actor::You }
                }
                RuleId::SpellInterruptedOther => Event::CastInterrupted {
                    source: self.actor(g("src").unwrap_or_default()),
                },
                // Resuming is the opposite of interrupting, and the model has
                // no word for it. Reported as a start of the same cast, which
                // is what it is: the creature is casting again from here.
                RuleId::CastResumedOther => Event::CastStart {
                    source: self.actor(g("src").unwrap_or_default()),
                    spell: String::new(),
                    singing: false,
                },
                RuleId::SpellMemorized => Event::SpellbookChange {
                    spell: g("spell").unwrap_or_default().to_string(),
                    change: SpellbookChangeKind::Memorized,
                },
                RuleId::StanceChanged => Event::StanceChanged {
                    stance: g("stance").unwrap_or_default().to_string(),
                },
                RuleId::SpellForgotten => Event::SpellbookChange {
                    spell: g("spell").unwrap_or_default().to_string(),
                    change: SpellbookChangeKind::Forgotten,
                },
                RuleId::SpellGranted => Event::SpellbookChange {
                    spell: g("spell").unwrap_or_default().to_string(),
                    change: SpellbookChangeKind::Granted,
                },
                RuleId::PetAttack => Event::PetAttack {
                    pet: self.actor(g("pet").unwrap_or_default()),
                    target: self.actor(g("target").unwrap_or_default()),
                },
                RuleId::PetLeader => Event::PetLeader {
                    pet: self.actor(g("pet").unwrap_or_default()),
                    leader: self.actor(g("leader").unwrap_or_default()),
                },
                RuleId::LoggedOn => Event::LoggedOn,
                RuleId::TradeOffer => Event::TradeOffer {
                    quantity: num("qty"),
                    item: g("item").unwrap_or_default().to_string(),
                    npc: g("npc").unwrap_or_default().to_string(),
                },
                RuleId::TradeComplete => Event::TradeComplete {
                    npc: g("npc").unwrap_or_default().to_string(),
                },
                RuleId::SkillTrained => Event::SkillTrained {
                    trainer: g("trainer").unwrap_or_default().to_string(),
                    skill: g("skill").unwrap_or_default().to_string(),
                },
                RuleId::CharmImmune => Event::CharmImmune,
                RuleId::TargetUnaffected => Event::TargetUnaffected,
                RuleId::EffectLandedOnTarget => Event::EffectLandedOnTarget {
                    target: self.actor(g("target").unwrap_or_default()),
                    text: format!("{}.", g("text").unwrap_or_default()),
                },
                RuleId::EffectWoreOffTarget => Event::EffectWoreOffTarget {
                    spell: g("spell").unwrap_or_default().to_string(),
                    target: self.actor(g("target").unwrap_or_default()),
                },
                RuleId::PetEffectWoreOff => Event::EffectWoreOffTarget {
                    spell: g("spell").unwrap_or_default().to_string(),
                    target: Actor::Named("your pet".into()),
                },
                RuleId::AbilityCooldown => Event::AbilityCooldown {
                    ability: g("ability").unwrap_or_default().to_string(),
                    remaining: secs(&[("h", 3_600), ("m", 60), ("s", 1)]),
                },
                RuleId::ItemProc => Event::ItemProc {
                    item: g("item").unwrap_or_default().to_string(),
                    effect: g("effect").unwrap_or_default().to_string(),
                },
                RuleId::EmoteWince => Event::Emote {
                    actor: self.actor(g("actor").unwrap_or_default()),
                    text: "winces".to_string(),
                },
                RuleId::EmoteGeneric => Event::Emote {
                    actor: self.actor(g("actor").unwrap_or_default()),
                    text: g("text").unwrap_or_default().to_string(),
                },
                RuleId::ZoneRuleNotice | RuleId::SystemAutoAttack | RuleId::SystemMessage => {
                    Event::System {
                        text: body.to_string(),
                    }
                }
            };
            if bad.get() {
                continue;
            }
            return ev;
        }
        Event::Unknown
    }
}

/// The largest number a line may carry: 2^40, about 1.1 trillion.
///
/// It is the overflow policy for every total built from parsed amounts.
/// Live raid mechanics really do hit for over five billion (Assassination
/// of Zek, 5,309,999,698), so u32 is too small; with every amount at most
/// 2^40, a u64 total cannot overflow before 2^24 (16.7 million) maximal
/// amounts have been added into the same one. A larger number in a line
/// is taken as a corrupt line, not a hit.
pub const MAX_AMOUNT: u64 = 1 << 40;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod consider_tests;

#[cfg(test)]
mod zone_notice_tests;

/// `/who` and the channel roster in both games' wordings. Live EverQuest's are
/// from the eqparser fork (cd8664b, a2d76c4).
#[cfg(test)]
mod who_tests;
