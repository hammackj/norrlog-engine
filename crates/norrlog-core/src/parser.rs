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

mod events;
mod rules;
mod timestamp;

use events::Caps;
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

    /// Parse `line` only if it is a tell, sent or received: the same
    /// timestamp split and grammar as [`Self::parse_line`], so the two never
    /// disagree, with a cheap test of the body first so other lines are
    /// passed over without running the rules.
    pub fn parse_tell(&self, line: &str) -> Option<LogEntry> {
        let (timestamp, body) = split_timestamp(line)?;
        if !(body.starts_with("You told ") || body.contains(" tells you, '")) {
            return None;
        }
        let event = self.parse_body(body);
        matches!(event, Event::Tell { .. }).then(|| LogEntry {
            timestamp,
            event,
            raw: line.to_string(),
        })
    }

    /// Classify the message portion of a line (timestamp already stripped).
    pub fn parse_body(&self, body: &str) -> Event {
        for idx in COMPILED.set.matches(body).into_iter() {
            let Some(caps) = COMPILED.regexes[idx].captures(body) else {
                continue;
            };
            let c = Caps {
                caps,
                bad: std::cell::Cell::new(false),
            };
            let id = COMPILED.ids[idx];
            // Every rule, to the builder for its kind of line. Total, so a
            // new rule cannot be left without an event.
            let ev = match id {
                RuleId::SpellDamage
                | RuleId::DotTickYours
                | RuleId::DotTickOther
                | RuleId::DotTickUnattributed
                | RuleId::DamageShieldYours
                | RuleId::DamageShieldOther
                | RuleId::NonMeleeGeneric
                | RuleId::MeleeYou
                | RuleId::MeleeOther
                | RuleId::MissYou
                | RuleId::MissOther
                | RuleId::AbsorbBlow
                | RuleId::AbsorbThorns
                | RuleId::HealSelf
                | RuleId::HealOther
                | RuleId::SlainByYou
                | RuleId::SlainByOther
                | RuleId::YouWereSlain
                | RuleId::Avoided
                | RuleId::AvoidedByYou
                | RuleId::ResistedYours
                | RuleId::ResistedGeneric
                | RuleId::ResistedOthers
                | RuleId::ResistedByYou
                | RuleId::Stunned
                | RuleId::StunEnded
                | RuleId::StunAvoided
                | RuleId::PetAttack
                | RuleId::PetLeader
                | RuleId::CharmImmune
                | RuleId::TargetUnaffected
                | RuleId::EffectLandedOnTarget
                | RuleId::EffectWoreOffTarget
                | RuleId::PetEffectWoreOff
                | RuleId::ItemProc => self.combat_event(id, &c),
                RuleId::LootLeft
                | RuleId::LootMarked
                | RuleId::LootSold
                | RuleId::LootStored
                | RuleId::LootTransmute
                | RuleId::LootPlain
                | RuleId::CoinFromCorpse
                | RuleId::CoinSplit
                | RuleId::MerchantSale
                | RuleId::OthersLooted
                | RuleId::MerchantQuotePer
                | RuleId::MerchantQuoteOne
                | RuleId::ItemPurchased
                | RuleId::TradeOffer
                | RuleId::TradeComplete => self.loot_event(id, &c),
                RuleId::CastStartYou
                | RuleId::SingStartYou
                | RuleId::CastStartOther
                | RuleId::MelodyInterrupted
                | RuleId::SongFizzle
                | RuleId::SpellFizzle
                | RuleId::SpellInterrupted
                | RuleId::SpellInterruptedNamed
                | RuleId::SpellInterruptedOther
                | RuleId::CastResumedOther
                | RuleId::SpellMemorized
                | RuleId::SpellForgotten
                | RuleId::SpellGranted
                | RuleId::SpellSetLoaded
                | RuleId::Activated
                | RuleId::YouActivated
                | RuleId::StanceChanged
                | RuleId::AbilityCooldown => self.casting_event(id, &c, body),
                RuleId::Experience
                | RuleId::LevelUp
                | RuleId::AbilityPointsGained
                | RuleId::AbilityFirstRank
                | RuleId::AbilityPointsSpent
                | RuleId::AbilityListEntry
                | RuleId::AbilityListDescription
                | RuleId::AbilityListCost
                | RuleId::SkillUp
                | RuleId::SkillTrained
                | RuleId::WhoAnonymous
                | RuleId::WhoEntry => self.character_event(id, &c),
                RuleId::TaskAssigned
                | RuleId::ReplayTimerSet
                | RuleId::ReplayTimerLeft
                | RuleId::ItemGranted
                | RuleId::TaskUpdated
                | RuleId::AchievementEarned
                | RuleId::CraftSuccess
                | RuleId::CraftFailure
                | RuleId::ForageSuccess
                | RuleId::ForageFailure
                | RuleId::ComponentConsumed
                | RuleId::RecipeLearned => self.progress_event(id, &c),
                RuleId::ZoneEntered
                | RuleId::Consider
                | RuleId::ConsiderArmy
                | RuleId::CorpseDecayed
                | RuleId::Targeted
                | RuleId::ServerVictory
                | RuleId::Location
                | RuleId::FactionAdjusted
                | RuleId::FactionCapped
                | RuleId::ChatChannel
                | RuleId::ChatTellYou
                | RuleId::ChatToldYou
                | RuleId::ChatTellByYou
                | RuleId::ChatSays
                | RuleId::GroupJoined
                | RuleId::GroupLeft
                | RuleId::ChannelRoster
                | RuleId::LoggedOn
                | RuleId::EmoteWince
                | RuleId::EmoteGeneric
                | RuleId::ZoneRuleNotice
                | RuleId::SystemAutoAttack
                | RuleId::SystemMessage => self.world_event(id, &c, body),
            };
            if c.bad.get() {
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
