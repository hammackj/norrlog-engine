//! Encounter segmentation and combat aggregation.
//!
//! EverQuest has no notion of a "fight" — the log is a flat stream. Encounters
//! are inferred: combat activity opens one, and a gap with no combat closes it.
//! Zone changes force a close, since you cannot still be fighting something in
//! a zone you have left.
//!
//! Aggregation is deliberately per-[`Actor`] rather than per-player: the log
//! shows mobs hitting each other and pets acting independently, and a DPS meter
//! that silently discarded those would misreport who did what. Classification
//! of friend vs. foe is left to the presentation layer, which has the context
//! to decide; this module records what is observable.

use crate::event::{Actor, DamageKind, Event, LogEntry};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Combat gap, in seconds, after which an encounter is considered over.
///
/// EverQuest fights contain natural lulls — medding, re-buffing, running
/// between pulls — so this is long enough to hold a fight together through a
/// pause but short enough to separate consecutive pulls.
pub const DEFAULT_IDLE_TIMEOUT: i64 = 12;

/// How long a fight stays open after the last thing in it died.
///
/// "You have slain a skeletal monk!" is the log stating outright that the
/// fight is over, and waiting [`DEFAULT_IDLE_TIMEOUT`] on top of it only ever
/// delayed the answer. What the wait is really for is the corpse: coin and
/// loot arrive a second or two after the kill and belong to the fight that
/// produced them. This is long enough for that and no longer.
///
/// Anything slower than this — a boss with six corpses to work through — still
/// lands, on the far longer [`LOOT_GRACE_SECONDS`] the daemon applies after a
/// fight has closed.
pub const KILL_SETTLE_SECONDS: i64 = 5;

/// How long before a fight opens a cast may still be counted as part of it.
///
/// A pull usually starts with a spell, and nothing has been damaged yet when
/// it goes off, so the cast arrives before the encounter exists. Six seconds
/// covers the slowest cast worth opening with plus the flight time of what it
/// throws — short enough that a buff applied while waiting is not swept into
/// the next fight.
pub const CAST_LEAD_WINDOW: i64 = 6;

/// How far back a death looks for the blows that caused it.
///
/// Long enough to cover a burst that began before the final hit, short enough
/// that ordinary chip damage from earlier in the fight does not crowd it out.
pub const DEATH_WINDOW: i64 = 15;

/// How many individual blows a death lists.
pub const DEATH_BLOWS_SHOWN: usize = 10;

/// Per-ability damage breakdown.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AbilityStats {
    pub total: u64,
    pub hits: u64,
    pub misses: u64,
    pub crits: u64,
    pub min: u64,
    pub max: u64,
    /// Times you began casting or singing this, which is not `hits`.
    ///
    /// One cast of a damage-over-time spell lands a dozen ticks, and one that
    /// is resisted lands none, so the number of times a spell went off and the
    /// number of times it did something are different questions. Only the
    /// second could be answered before this.
    ///
    /// Zero for melee, which is swung rather than cast.
    #[serde(default)]
    pub casts: u64,
    /// The mechanism that delivered it — "melee", "spell", "dot", "damage
    /// shield". Recorded per ability because the totals alone cannot say
    /// whether a name is a weapon skill, a song, or thorns, and grouping
    /// output by mechanism is the difference between a readable breakdown and
    /// thirty undifferentiated rows.
    #[serde(default)]
    pub kind: String,
    /// True when this ability was used on yourself — a health-for-mana trade
    /// rather than damage aimed at anything.
    #[serde(default)]
    pub self_inflicted: bool,
    /// Hits that were a finisher ([`crate::event::FINISHERS`]), by flag: how
    /// many, and the damage they did.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub finishers: HashMap<String, (u64, u64)>,
}

/// Which of the three groups a mechanism belongs to.
///
/// Spells and songs land the same way and read as one thing to a player;
/// weapon skills are another; thorns and damage shields are neither — they are
/// output you did not choose to make, so lumping them into either would
/// misrepresent both.
pub fn ability_group(kind: &str, self_inflicted: bool) -> &'static str {
    // A spell you cast on yourself for a price — Cannibalization trading
    // health for mana — is a cost, not output. Grouping it with your nukes put
    // it in the same column as damage aimed at something, where it competed
    // for the top of the list with the things actually killing the boss.
    if self_inflicted {
        return "Other";
    }
    match kind {
        "melee" => "Melee",
        "damage shield" => "Other",
        // "spell" and "dot" — a direct nuke and its tick are the same source.
        _ => "Spell",
    }
}

impl AbilityStats {
    fn record_hit(&mut self, amount: u64, crit: bool) {
        self.total += amount;
        self.hits += 1;
        if crit {
            self.crits += 1;
        }
        if self.min == 0 || amount < self.min {
            self.min = amount;
        }
        if amount > self.max {
            self.max = amount;
        }
    }

    pub fn average(&self) -> f64 {
        if self.hits == 0 {
            0.0
        } else {
            self.total as f64 / self.hits as f64
        }
    }

    /// Share of swings that landed, counting only attempts we observed.
    pub fn accuracy(&self) -> f64 {
        let attempts = self.hits + self.misses;
        if attempts == 0 {
            0.0
        } else {
            self.hits as f64 / attempts as f64
        }
    }
}

/// Everything one actor did, and had done to it, within an encounter.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ActorStats {
    pub name: String,
    pub damage_done: u64,
    pub damage_taken: u64,
    /// Damage you dealt to yourself. Part of `damage_done`, and subtracted
    /// back out wherever the question is how much you put into something else.
    #[serde(default)]
    pub self_damage: u64,
    /// When this actor last dealt or took damage.
    ///
    /// A fight is one encounter until combat stops, so a mob killed early in a
    /// long pull keeps its row for the rest of it — correct for the totals,
    /// misleading on a live meter, where a name sitting there reads as
    /// something still up. This is what lets a view fade what has gone quiet.
    #[serde(default)]
    pub last_action: i64,
    /// True when at least two creatures in this fight answered to this name.
    ///
    /// The log gives no instance id, so identically-named creatures are one
    /// row and nothing can separate them. What *can* be known is that they
    /// were more than one: a creature attacking or killing something with its
    /// own name is proof, and a charming class produces that constantly —
    /// your charmed fire giant warrior fighting another fire giant warrior.
    ///
    /// The row's totals then pool both sides, and if either was yours the
    /// whole row is marked as yours. This flag does not fix that. It says the
    /// number cannot be read as one creature's, which is the difference
    /// between a wrong figure and an honest one.
    #[serde(default)]
    pub name_shared: bool,
    pub healing_done: u64,
    pub healing_received: u64,
    pub hits: u64,
    pub misses: u64,
    pub crits: u64,
    /// Attacks against this actor that it actively avoided.
    pub avoided: u64,
    pub deaths: u64,
    pub killing_blows: u64,
    /// Damage split by delivery mechanism.
    pub damage_by_kind: HashMap<String, u64>,
    /// Damage *received*, split the same three ways as damage dealt.
    ///
    /// Outgoing figures on the attacker cannot answer "what is hitting me":
    /// in a multi-target fight a mob's output is spread across several
    /// victims, so incoming has to be accumulated on the receiving actor.
    pub damage_taken_by_kind: HashMap<String, u64>,
    pub damage_taken_by_ability: HashMap<String, AbilityStats>,
    pub damage_taken_by_source: HashMap<String, u64>,
    /// Attacks that missed this actor outright.
    pub attacks_missed: u64,
    /// Hits and crits per delivery mechanism.
    ///
    /// A single combined crit rate is misleading: damage shields never crit at
    /// all, and dividing melee crits by every hit including damage-shield procs
    /// and dot ticks understates the real rate substantially.
    pub hits_by_kind: HashMap<String, u64>,
    pub crits_by_kind: HashMap<String, u64>,
    /// Damage split by named ability or spell.
    pub by_ability: HashMap<String, AbilityStats>,
    /// Healing split by spell, so a healer's output can be broken down the same
    /// way damage is. Heals deliberately do not share `by_ability`: mixing them
    /// would corrupt damage totals and per-ability shares.
    pub healing_by_spell: HashMap<String, AbilityStats>,
    /// Heals cast, and how many of them crit. Separate from `hits`/`crits`,
    /// which are damage: a healer's crit rate and a melee crit rate are
    /// different questions and averaging them answers neither.
    pub heals: u64,
    pub heal_crits: u64,
    /// Overhealing, and the number of heals it could be measured on.
    ///
    /// The client states the pre-cap figure on some heal lines and not others,
    /// so this is a floor over a stated denominator rather than a total: with
    /// `heals_measured_for_overheal` below `heals`, the real waste is higher by
    /// however much the unmeasured heals spilled. Reporting it as a percentage
    /// of all healing would quietly invent the missing lines as perfect.
    pub healing_attempted: u64,
    pub over_healing: u64,
    pub heals_measured_for_overheal: u64,
    /// Which mechanism produced each crit — `Critical`, `Crippling Blow`,
    /// `Slay Undead`. A blended melee crit rate cannot say that a paladin's
    /// rate against undead is a different mechanic from an ordinary critical,
    /// and the slay hits are often the largest of the fight.
    pub crits_by_flag: HashMap<String, u64>,
    /// Every flag the client wrote on a swing, hit or miss.
    ///
    /// Separate from `crits_by_flag`, which counts only the flags that mean a
    /// critical. Flurry, Riposte, Rampage and Finishing Blow are extra attacks
    /// or reactions rather than bigger ones, and asking how often you flurry is
    /// a different question from asking how often you crit.
    ///
    /// Misses count. A flurry that misses still happened — leaving it out
    /// would report the mechanic firing less often than it does, which is the
    /// opposite of what the number is for.
    #[serde(default)]
    pub swings_by_flag: HashMap<String, u64>,
    /// How this actor's own swings were turned aside, by mechanism — dodge,
    /// parry, block, riposte. Its offence.
    ///
    /// A plain miss is not here: it is already counted in `misses`, and it is
    /// a different fact. Missing is you failing to connect; being parried is
    /// the target succeeding, and a defence that stops a third of your swings
    /// is worth telling apart from an accuracy problem.
    #[serde(default)]
    pub swings_stopped_by: HashMap<String, u64>,
    /// How this actor turned swings aside, by the same mechanisms. Its
    /// defence.
    #[serde(default)]
    pub avoided_by: HashMap<String, u64>,
    /// Seconds spent stunned, and how many stuns landed or were shrugged off.
    ///
    /// Time stunned is time not attacking, and it is the one gap in a damage
    /// meter that has no other explanation — a fight where the numbers look
    /// poor reads very differently once you can see twelve of its sixty
    /// seconds were spent unable to act.
    #[serde(default)]
    pub stunned_seconds: i64,
    #[serde(default)]
    pub stuns: u32,
    #[serde(default)]
    pub stuns_avoided: u32,
    /// True if the logging character damaged this actor — strong evidence it
    /// is an enemy.
    pub damaged_by_you: bool,
    /// True if this actor swung at the logging character *in this fight*.
    ///
    /// The other half of "was it engaged", and deliberately per-encounter. The
    /// tracker keeps a session-lifetime `hostile` set for telling a charmed mob
    /// from a summoned pet, and that is the wrong question here: in a zone you
    /// have been grinding, nearly every creature name has hit you at some point
    /// in the session, so "has it ever been hostile" is true of the whole
    /// bestiary and says nothing about the fight in progress. Reading it as
    /// engagement meant a dozen bystanders — mobs buffing each other across the
    /// room, never touched and never touching you — held every fight open
    /// forever.
    #[serde(default)]
    pub fought_you: bool,
    /// True if the logging character healed this actor — strong evidence it is
    /// an ally.
    pub healed_by_you: bool,
    /// True if this actor was under your control at any point in the fight.
    ///
    /// Charmed creatures are enemies before and after the charm, so this flag
    /// coexists with `damaged_by_you`; the UI should treat charm as the more
    /// specific classification while it holds.
    pub charmed_by_you: bool,
    /// Seconds this creature spent charmed by you during the fight.
    ///
    /// Charm on a bard is a rhythm rather than a state — it breaks and is
    /// resung constantly — so the useful figure is how much of the fight it
    /// actually held, not whether it was ever charmed at all.
    #[serde(default)]
    pub charmed_seconds: i64,
    /// How many times the charm broke.
    #[serde(default)]
    pub charm_breaks: u32,
    /// Damage this actor dealt while charmed by you. Kept apart from
    /// `damage_done` so a charmed mob's contribution can be credited to you
    /// without double counting it in the encounter total.
    pub damage_while_charmed: u64,
    /// Damage this actor absorbed while charmed by you — that is, while it was
    /// fighting on your side rather than against you.
    ///
    /// The mirror of `damage_while_charmed`, and needed for the same reason. A
    /// charmed mob keeps `damaged_by_you` from the pull that landed the charm,
    /// so without this the boss beating on your pet counted as damage your
    /// side put into the enemy — and the headline could exceed everything you
    /// and the pet dealt.
    #[serde(default)]
    pub damage_taken_while_charmed: u64,
    /// The player this creature fights for, when it is a pet.
    ///
    /// Covers your own pets and other people's. Charmed mobs of yours get an
    /// owner too, so "whose damage is this" has one answer to look up rather
    /// than two flags to combine.
    #[serde(default)]
    pub owner: Option<String>,
    /// True when the pet was summoned rather than charmed.
    ///
    /// The distinction is not cosmetic: a summoned pet is yours for the whole
    /// fight and cannot break, so counting one toward charm uptime would
    /// report a rock-solid charm you never cast. They are indistinguishable in
    /// the line that announces them — both say "Master" — so this is set from
    /// the pet's name or from `/pet leader`, never from that line.
    #[serde(default)]
    pub summoned: bool,
    /// True when a charm of yours was actually seen to land on this creature.
    ///
    /// `charmed_by_you` is the looser claim — "counts as your pet for damage
    /// credit" — and a pet announcing itself with "Master" is enough for that.
    /// It is not enough to call the creature charmed: a summoned pet says the
    /// same words. Two things clear that bar and set this, and only this is
    /// allowed to put the word on screen: a charm spell seen to land, or a
    /// "Master" line from a creature that has damaged you, which no pet of
    /// your own summoning has ever done.
    #[serde(default)]
    pub charm_seen: bool,
    /// True when `owner` is the logging character.
    ///
    /// Stored rather than compared on demand: the owner is a display name and
    /// the places that need the answer — encounter totals, the meter — do not
    /// carry the player's name to compare it against.
    #[serde(default)]
    pub owned_by_you: bool,
}

impl AbilityStats {
    /// Fold another fight's record of the same ability into this one.
    pub fn merge_from(&mut self, o: &AbilityStats) {
        self.total += o.total;
        self.hits += o.hits;
        self.misses += o.misses;
        self.crits += o.crits;
        for (f, (n, d)) in &o.finishers {
            let e = self.finishers.entry(f.clone()).or_default();
            e.0 += n;
            e.1 += d;
        }
        // `min` starts at zero on a record that has never landed anything, so
        // taking the smaller of the two would lock it there forever.
        self.min = match (self.min, o.min) {
            (0, m) | (m, 0) => m,
            (a, b) => a.min(b),
        };
        self.max = self.max.max(o.max);
        if self.kind.is_empty() {
            self.kind = o.kind.clone();
        }
    }
}

/// Sum one map of totals into another.
fn merge_counts(into: &mut HashMap<String, u64>, from: &HashMap<String, u64>) {
    for (k, v) in from {
        *into.entry(k.clone()).or_default() += v;
    }
}

/// Sum one map of ability records into another.
fn merge_abilities(into: &mut HashMap<String, AbilityStats>, from: &HashMap<String, AbilityStats>) {
    for (k, v) in from {
        into.entry(k.clone()).or_default().merge_from(v);
    }
}

impl ActorStats {
    /// Fold this actor's part in another fight into this one.
    ///
    /// Used to build a whole-session meter out of the fights that make it up.
    /// Every flag is sticky: a creature charmed in one pull and merely fought
    /// in the next was still, at some point, charmed by you.
    pub fn merge_from(&mut self, o: &ActorStats) {
        self.damage_done += o.damage_done;
        self.damage_taken += o.damage_taken;
        self.self_damage += o.self_damage;
        self.name_shared |= o.name_shared;
        self.last_action = self.last_action.max(o.last_action);
        self.stunned_seconds += o.stunned_seconds;
        self.stuns += o.stuns;
        self.stuns_avoided += o.stuns_avoided;
        self.healing_done += o.healing_done;
        self.healing_received += o.healing_received;
        self.hits += o.hits;
        self.misses += o.misses;
        self.crits += o.crits;
        self.heals += o.heals;
        self.heal_crits += o.heal_crits;
        self.healing_attempted += o.healing_attempted;
        self.over_healing += o.over_healing;
        self.heals_measured_for_overheal += o.heals_measured_for_overheal;
        self.avoided += o.avoided;
        self.deaths += o.deaths;
        self.killing_blows += o.killing_blows;
        self.attacks_missed += o.attacks_missed;
        self.charmed_seconds += o.charmed_seconds;
        self.charm_breaks += o.charm_breaks;
        self.damage_while_charmed += o.damage_while_charmed;
        self.damage_taken_while_charmed += o.damage_taken_while_charmed;
        self.damaged_by_you |= o.damaged_by_you;
        self.healed_by_you |= o.healed_by_you;
        self.charmed_by_you |= o.charmed_by_you;
        merge_counts(&mut self.damage_by_kind, &o.damage_by_kind);
        merge_counts(&mut self.damage_taken_by_kind, &o.damage_taken_by_kind);
        merge_counts(&mut self.damage_taken_by_source, &o.damage_taken_by_source);
        merge_counts(&mut self.hits_by_kind, &o.hits_by_kind);
        merge_counts(&mut self.crits_by_kind, &o.crits_by_kind);
        merge_counts(&mut self.crits_by_flag, &o.crits_by_flag);
        merge_counts(&mut self.swings_by_flag, &o.swings_by_flag);
        merge_counts(&mut self.swings_stopped_by, &o.swings_stopped_by);
        merge_counts(&mut self.avoided_by, &o.avoided_by);
        merge_abilities(&mut self.by_ability, &o.by_ability);
        merge_abilities(
            &mut self.damage_taken_by_ability,
            &o.damage_taken_by_ability,
        );
        merge_abilities(&mut self.healing_by_spell, &o.healing_by_spell);
    }

    /// Whether this creature fought for you — summoned or charmed.
    ///
    /// `charmed_by_you` is checked as well as the owner flag so fights parsed
    /// before pets carried an owner still count their charms.
    pub fn is_yours(&self) -> bool {
        self.owned_by_you || self.charmed_by_you
    }

    /// Damage this creature contributed to its owner's total.
    ///
    /// A charmed mob was an enemy before the charm landed and is one again the
    /// moment it breaks, so only what it dealt while held belongs to the
    /// charmer. Anything else fighting for you — summoned, or a pet whose kind
    /// was never established — is yours for the whole fight, so all of its
    /// output counts.
    ///
    /// Keyed on the charm rather than on `summoned` because those two are not
    /// a partition: a magician's pet is recognised by neither naming
    /// convention nor `/pet leader`, and crediting it the charmed way would
    /// silently drop every point of damage it dealt.
    pub fn credited_damage(&self) -> u64 {
        if self.charmed_by_you {
            self.damage_while_charmed
        } else {
            self.damage_done
        }
    }

    /// Share of landed attacks that critically hit, across all damage kinds.
    ///
    /// Prefer [`Self::crit_rate_for`] where the mechanism matters: this figure
    /// mixes together things with very different crit behaviour.
    pub fn crit_rate(&self) -> f64 {
        if self.hits == 0 {
            0.0
        } else {
            self.crits as f64 / self.hits as f64
        }
    }

    /// Crit rate for one delivery mechanism: "melee", "spell", "dot",
    /// "damage shield".
    pub fn crit_rate_for(&self, kind: &str) -> f64 {
        let hits = self.hits_by_kind.get(kind).copied().unwrap_or(0);
        if hits == 0 {
            return 0.0;
        }
        self.crits_by_kind.get(kind).copied().unwrap_or(0) as f64 / hits as f64
    }

    /// Hits, crits and rate per mechanism, ordered for display.
    pub fn crit_breakdown(&self) -> Vec<(&'static str, u64, u64, f64)> {
        ["melee", "spell", "dot", "damage shield"]
            .into_iter()
            .filter_map(|k| {
                let hits = self.hits_by_kind.get(k).copied().unwrap_or(0);
                if hits == 0 {
                    return None;
                }
                let crits = self.crits_by_kind.get(k).copied().unwrap_or(0);
                Some((k, hits, crits, crits as f64 / hits as f64))
            })
            .collect()
    }

    /// Share of heals that critically healed.
    ///
    /// Its own figure rather than folded into [`Self::crit_rate`]: the two come
    /// from different mechanics, and a healer who never swings a weapon would
    /// otherwise have no crit rate at all.
    pub fn heal_crit_rate(&self) -> f64 {
        if self.heals == 0 {
            0.0
        } else {
            self.heal_crits as f64 / self.heals as f64
        }
    }

    /// Finishers ([`crate::event::FINISHERS`]) across every ability, as
    /// (flag, hits, damage), most damage first.
    pub fn finishers(&self) -> Vec<(String, u64, u64)> {
        let mut by: HashMap<&str, (u64, u64)> = HashMap::new();
        for a in self.by_ability.values() {
            for (f, (n, d)) in &a.finishers {
                let e = by.entry(f).or_default();
                e.0 += n;
                e.1 += d;
            }
        }
        let mut v: Vec<_> = by
            .into_iter()
            .map(|(f, (n, d))| (f.to_string(), n, d))
            .collect();
        v.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        v
    }

    /// Crits by the mechanism that caused them, biggest first.
    pub fn crit_causes(&self) -> Vec<(String, u64)> {
        let mut v: Vec<(String, u64)> = self
            .crits_by_flag
            .iter()
            .map(|(k, n)| (k.clone(), *n))
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    }

    pub fn accuracy(&self) -> f64 {
        let attempts = self.hits + self.misses;
        if attempts == 0 {
            0.0
        } else {
            self.hits as f64 / attempts as f64
        }
    }

    /// Abilities ordered by damage contributed, highest first.
    pub fn abilities_by_damage(&self) -> Vec<(&str, &AbilityStats)> {
        let mut v: Vec<(&str, &AbilityStats)> = self
            .by_ability
            .iter()
            .map(|(k, s)| (k.as_str(), s))
            .collect();
        v.sort_by_key(|(_, s)| std::cmp::Reverse(s.total));
        v
    }

    /// What hit this actor hardest, by ability.
    pub fn incoming_by_ability(&self) -> Vec<(&str, &AbilityStats)> {
        let mut v: Vec<(&str, &AbilityStats)> = self
            .damage_taken_by_ability
            .iter()
            .map(|(k, s)| (k.as_str(), s))
            .collect();
        v.sort_by_key(|(_, s)| std::cmp::Reverse(s.total));
        v
    }

    /// Who hit this actor hardest.
    pub fn incoming_by_source(&self) -> Vec<(&str, u64)> {
        let mut v: Vec<(&str, u64)> = self
            .damage_taken_by_source
            .iter()
            .map(|(k, n)| (k.as_str(), *n))
            .collect();
        v.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        v
    }

    /// Share of attacks against this actor that failed to land.
    pub fn avoidance_rate(&self) -> f64 {
        let swings = self.damage_taken_hits() + self.attacks_missed + self.avoided;
        if swings == 0 {
            return 0.0;
        }
        (self.attacks_missed + self.avoided) as f64 / swings as f64
    }

    /// Number of damaging hits received.
    pub fn damage_taken_hits(&self) -> u64 {
        self.damage_taken_by_ability.values().map(|a| a.hits).sum()
    }

    /// Heal spells ordered by amount healed, highest first.
    pub fn spells_by_healing(&self) -> Vec<(&str, &AbilityStats)> {
        let mut v: Vec<(&str, &AbilityStats)> = self
            .healing_by_spell
            .iter()
            .map(|(k, s)| (k.as_str(), s))
            .collect();
        v.sort_by_key(|(_, s)| std::cmp::Reverse(s.total));
        v
    }

    /// Whether this actor did anything worth showing in a meter.
    ///
    /// Damage alone is too narrow a test: a dedicated healer, or a tank being
    /// beaten on, would be filtered out of every view despite being central to
    /// the fight.
    pub fn is_active(&self) -> bool {
        self.damage_done > 0 || self.healing_done > 0 || self.damage_taken > 0
    }
}

/// A death that occurred during an encounter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeathRecord {
    pub timestamp: i64,
    pub victim: String,
    pub killer: Option<String>,
    /// What landed on you in the seconds before you died, newest first.
    ///
    /// The client names a killer but never says what actually did it, and the
    /// killing blow is rarely the interesting part — a death is usually the
    /// last few seconds, not the last hit. Only recorded for your own deaths.
    #[serde(default)]
    pub final_blows: Vec<IncomingHit>,
    /// Total damage you took in [`DEATH_WINDOW`] seconds before dying.
    #[serde(default)]
    pub damage_in_window: u64,
}

/// One hit that landed on you.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncomingHit {
    pub at: i64,
    pub source: String,
    pub ability: String,
    pub amount: u64,
}

/// An item looted during an encounter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LootRecord {
    pub timestamp: i64,
    pub item: String,
    pub quantity: u64,
    pub source: Option<String>,
    /// Sale proceeds in copper, when the item was auto-sold.
    pub sold_for_copper: Option<u64>,
    /// What became of it. Kept separately from `sold_for_copper` because a
    /// sale for nothing ("for free") and a plain keep are both zero-coin
    /// events but very different outcomes.
    #[serde(default)]
    pub fate: LootFate,
    /// Container it was routed into, or the item it was combined into.
    #[serde(default)]
    pub destination: Option<String>,
}

/// What happened to an item the moment it was looted.
///
/// A flattened form of [`crate::LootDisposition`] without the payload, so it
/// can be counted and displayed. The payload lives in
/// [`LootRecord::destination`] and [`LootRecord::sold_for_copper`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LootFate {
    /// Went into your inventory.
    #[default]
    Kept,
    /// Auto-sold on pickup.
    Sold,
    /// Auto-routed into a container.
    Stored,
    /// Combined into another item on pickup.
    Transmuted,
}

impl LootFate {
    /// Flatten a disposition into (fate, destination, sale proceeds).
    ///
    /// Shared by the encounter tracker and the daemon so the two can never
    /// disagree about what happened to an item.
    pub fn split(d: &crate::event::LootDisposition) -> (LootFate, Option<String>, Option<u64>) {
        use crate::event::LootDisposition as D;
        match d {
            D::Kept => (LootFate::Kept, None, None),
            D::Sold(c) => (LootFate::Sold, None, Some(c.as_copper())),
            D::Stored { destination } => (LootFate::Stored, Some(destination.clone()), None),
            D::Transmuted { into } => (LootFate::Transmuted, Some(into.clone()), None),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LootFate::Kept => "kept",
            LootFate::Sold => "sold",
            LootFate::Stored => "stored",
            LootFate::Transmuted => "transmuted",
        }
    }
}

/// A single inferred fight.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Encounter {
    pub id: u64,
    pub zone: Option<String>,
    pub start: i64,
    /// Timestamp of the last combat activity, not of the closing gap.
    pub end: i64,
    /// Stats keyed by [`Actor::key`].
    pub actors: HashMap<String, ActorStats>,
    pub deaths: Vec<DeathRecord>,
    pub loot: Vec<LootRecord>,
    pub coin_copper: u64,
    /// Spells of yours that were shrugged off: target -> spell -> times.
    ///
    /// Kept per target as well as per spell because the two answer different
    /// questions — whether a spell is worth casting at all, and whether one
    /// creature in particular is resistant to it.
    #[serde(default)]
    pub resists: HashMap<String, HashMap<String, u64>>,
    /// Your own actions in order, for the per-skill timeline.
    ///
    /// Totals answer "what did I do"; only a time axis answers "when". A burn
    /// window, a proc chain, a dot resisted halfway through a fight — all of
    /// them are invisible in a sum and obvious in a lane.
    ///
    /// Yours alone. A charmed pet's damage counts toward your total but it is
    /// not a skill you pressed, and mixing the two makes the lanes unreadable.
    #[serde(default)]
    pub timeline: Vec<TimelineEvent>,
    /// Stance and invocation changes made during the fight.
    #[serde(default)]
    pub marks: Vec<TimelineMark>,
    /// Duration effects you landed on something, as spans. Fed by the engine,
    /// which is where the spell database lives; the tracker cannot recognise
    /// a landing phrase on its own.
    #[serde(default)]
    pub effects: Vec<TimelineEffect>,
    /// Events that happened but were not recorded, because the fight ran past
    /// [`TIMELINE_MAX`]. Reported rather than hidden: a truncated timeline that
    /// looks complete would misread as a lull.
    #[serde(default)]
    pub timeline_dropped: u64,
    /// Whether `timeline` still holds this fight's events.
    ///
    /// False means "no longer kept", not "nothing happened" — the engine
    /// releases the per-event detail of older fights to bound memory.
    #[serde(default = "yes")]
    pub timeline_retained: bool,
    /// Damage dealt per second of the fight, per actor. Index 0 is `start`.
    ///
    /// Kept per actor and folded into sides later rather than bucketed into
    /// "yours" and "theirs" here, because at the moment a hit lands nobody
    /// knows yet which side its source is on. `damaged_by_you` is what makes
    /// a creature an enemy and it is set *by* hits like this one; a mob that
    /// spends the first ten seconds hitting another player and only then
    /// turns on you would be filed as an ally for those ten seconds and an
    /// enemy afterwards, and the chart would disagree with the meter beside
    /// it. Deciding once, at the end, from the same flags the meter reads
    /// makes that impossible.
    ///
    /// Per *second* rather than per event, which is why this survives where
    /// [`Encounter::timeline`] does not: it is bounded by how long the fight
    /// ran and not by how much happened in it, so a twenty-minute fight is
    /// 1,200 numbers however many swings it held — and a fight that ran long
    /// enough to have a shape is exactly the one whose shape is worth seeing.
    #[serde(default)]
    pub dealt_ticks: HashMap<String, Vec<u32>>,
    /// Damage *you* took per second, on the same axis.
    ///
    /// Separate from `dealt_ticks` rather than derived from it: what an enemy
    /// dealt includes what it dealt to everybody else, and "how hard was I
    /// being hit" is the question this line is on the chart to answer. The
    /// target being you is known the instant the line is read, so unlike the
    /// side of a source it needs no deciding later.
    #[serde(default)]
    pub taken_ticks: Vec<u32>,
    /// Whether the per-second buckets describe one continuous fight.
    ///
    /// False on a merged view. See [`Encounter::merge_from`]: a session's
    /// span includes the gaps between its pulls, so a rate drawn across it
    /// would show real damage as a lull and would not be a rate at all.
    #[serde(default = "yes")]
    pub ticks_retained: bool,
}

fn yes() -> bool {
    true
}

/// How many of your actions one fight retains.
///
/// A busy fight is a few actions a second, so this covers something like
/// twenty minutes of unbroken output — past any real encounter, and short of
/// letting an AFK autoattack session grow without bound.
pub const TIMELINE_MAX: usize = 4000;

/// How many seconds of a fight the per-second buckets cover.
///
/// Two hours. Not a display budget — a real fight never approaches it, and
/// the chart draws whatever it is given. It is a backstop against a "fight"
/// that is really an afternoon of unbroken autoattack, where the buckets
/// would otherwise grow one entry per second per actor forever.
pub const TICKS_MAX_SECONDS: usize = 7200;

/// How one of your actions turned out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Hit,
    Crit,
    /// A swing that missed, or one the defender avoided outright.
    Miss,
    /// A spell shrugged off.
    Resist,
}

/// One thing you did, and when.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineEvent {
    pub at: i64,
    /// The spell, or the melee verb for a swing.
    pub ability: String,
    pub outcome: Outcome,
    /// Zero for anything that did not land.
    pub amount: u64,
    /// The mechanism — "melee", "spell", "dot", "damage shield". Empty for a
    /// cast or a resist, which landed nothing to classify.
    ///
    /// Carried so a damage-over-time effect can be drawn as the span it
    /// occupied rather than as the moments it ticked: uptime is the question a
    /// dot raises, and a row of dots does not answer it.
    #[serde(default)]
    pub kind: String,
}

/// A moment worth marking on the timeline that is not damage.
///
/// Stance and invocation changes: both are deliberate acts mid-fight whose
/// effect is on everything after them, so they belong as a line across the
/// chart rather than as a lane of their own.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineMark {
    pub at: i64,
    /// "stance" or "invocation".
    pub kind: String,
    pub label: String,
}

/// A duration effect you put on something, as the stretch it was running.
///
/// A slow is the clearest case: nothing about it is damage, so nothing about
/// it reached the timeline at all, and the one question it raises — was it up
/// for this fight or not — had no answer anywhere in the app. A damage-over-
/// time effect had half an answer, inferred from the spacing of its ticks;
/// this is the measured one, and it also covers the stretch after the last
/// tick that inference cannot see.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineEffect {
    pub at: i64,
    /// When it was due to run out, from the spell's own duration at the level
    /// you cast it. An expectation, not an observation.
    pub until: i64,
    /// When it actually ended, when the log said so — a wear-off message, or
    /// the target dying with it still on. `None` means nothing ever said, and
    /// `until` is the best available guess.
    #[serde(default)]
    pub ended: Option<i64>,
    pub spell: String,
    pub target: String,
    /// The game's own categorisation: "detrimental", "damage", and so on.
    pub category: String,
}

impl TimelineEffect {
    /// When the bar stops, given where the fight does.
    ///
    /// An observed ending is preferred to a predicted one, and neither is
    /// allowed to run past the end of the fight being drawn.
    pub fn ends_by(&self, fight_end: i64) -> i64 {
        self.ended.unwrap_or(self.until).min(fight_end).max(self.at)
    }

    /// True when the log never said this ended — the bar is a prediction from
    /// here on, and the UI says so rather than drawing it as fact.
    pub fn is_predicted(&self) -> bool {
        self.ended.is_none()
    }
}

/// One creature's share of a fight.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MobBreakdown {
    pub name: String,
    /// What you and yours put into it.
    pub damage_done_to_it: u64,
    /// What it put out, at anyone.
    pub damage_it_did: u64,
    /// Times it died — more than one when the same name was pulled repeatedly.
    pub kills: u32,
    pub loot: usize,
    pub resists: u64,
}

/// One spell's resist record within a fight.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResistTally {
    pub spell: String,
    pub resisted: u64,
    /// Times the same spell did land here, when it ever did.
    pub landed: u64,
    /// Targets that resisted it, most resistant first.
    pub targets: Vec<(String, u64)>,
}

impl ResistTally {
    /// Share of attempts shrugged off. Only meaningful when the spell also
    /// landed at least once — a spell that never landed has no denominator
    /// beyond its own failures.
    pub fn rate(&self) -> f64 {
        let attempts = self.resisted + self.landed;
        if attempts == 0 {
            0.0
        } else {
            self.resisted as f64 / attempts as f64
        }
    }
}

impl Encounter {
    /// Fold another fight into this one, to build a wider view.
    ///
    /// The result is a real encounter in every respect except time: `start`
    /// and `end` come to span the whole run, gaps included, so its `duration`
    /// is wall-clock and **not** a denominator for damage per second. The
    /// caller knows how much of that span was actually spent fighting and
    /// should divide by that instead.
    ///
    /// The timeline is deliberately not merged: laid end to end across an
    /// evening's pulls it would be unreadable, and the per-fight view already
    /// answers the question it exists for.
    pub fn merge_from(&mut self, o: &Encounter) {
        self.start = if self.start == 0 {
            o.start
        } else {
            self.start.min(o.start)
        };
        self.end = self.end.max(o.end);
        self.coin_copper += o.coin_copper;
        self.deaths.extend(o.deaths.iter().cloned());
        self.loot.extend(o.loot.iter().cloned());
        for (key, stats) in &o.actors {
            match self.actors.get_mut(key) {
                Some(mine) => mine.merge_from(stats),
                None => {
                    self.actors.insert(key.clone(), stats.clone());
                }
            }
        }
        for (target, spells) in &o.resists {
            let into = self.resists.entry(target.clone()).or_default();
            for (spell, n) in spells {
                *into.entry(spell.clone()).or_default() += n;
            }
        }
        self.timeline_retained = false;
        // Same argument as the timeline's, and a stronger one. These are
        // indexed from `start`, which has just moved, and the span they now
        // cover includes every gap between the folded pulls -- so a curve
        // drawn from them would put the evening's best burn next to an hour
        // of zeroes and call it a lull.
        self.dealt_ticks.clear();
        self.taken_ticks.clear();
        self.ticks_retained = false;
    }

    /// Add `amount` to a per-second bucket, growing the run to reach it.
    ///
    /// Zero-filled rather than sparse: a gap in a DPS curve is a real reading
    /// -- you were doing nothing -- and a map of only the seconds something
    /// happened cannot tell that from a second nobody recorded.
    fn add_tick(run: &mut Vec<u32>, second: usize, amount: u64) {
        if second >= TICKS_MAX_SECONDS {
            return;
        }
        if run.len() <= second {
            run.resize(second + 1, 0);
        }
        run[second] = run[second].saturating_add(amount.min(u32::MAX as u64) as u32);
    }

    /// Bucket one hit onto the fight's time axis.
    fn note_ticks(&mut self, at: i64, source_key: &str, amount: u64, target_is_you: bool) {
        if amount == 0 {
            return;
        }
        // Clamped rather than trusted: `start` is the first line of the
        // fight, but a log whose clock steps backwards -- and they do, across
        // a zone -- would otherwise index a Vec from a negative number.
        let second = (at - self.start).max(0) as usize;
        let dealt = self.dealt_ticks.entry(source_key.to_string()).or_default();
        Self::add_tick(dealt, second, amount);
        if target_is_you {
            let mut taken = std::mem::take(&mut self.taken_ticks);
            Self::add_tick(&mut taken, second, amount);
            self.taken_ticks = taken;
        }
    }

    /// Record one of your actions on the timeline, if there is room.
    fn note_timeline(&mut self, at: i64, ability: &str, outcome: Outcome, amount: u64, kind: &str) {
        if self.timeline.len() >= TIMELINE_MAX {
            self.timeline_dropped += 1;
            return;
        }
        self.timeline.push(TimelineEvent {
            at,
            ability: ability.to_string(),
            outcome,
            amount,
            kind: kind.to_string(),
        });
    }

    /// Wall-clock length. Floored at one second so a burst fight that starts
    /// and ends within the same log second cannot divide by zero.
    pub fn duration(&self) -> i64 {
        (self.end - self.start).max(1)
    }

    pub fn stats(&self, actor: &Actor) -> Option<&ActorStats> {
        self.actors.get(&actor.key())
    }

    /// Damage per second for one actor.
    pub fn dps(&self, actor_key: &str) -> f64 {
        self.actors
            .get(actor_key)
            .map(|s| s.damage_done as f64 / self.duration() as f64)
            .unwrap_or(0.0)
    }

    /// Healing per second for one actor.
    pub fn hps(&self, actor_key: &str) -> f64 {
        self.actors
            .get(actor_key)
            .map(|s| s.healing_done as f64 / self.duration() as f64)
            .unwrap_or(0.0)
    }

    /// Every point of damage dealt in the fight, by both sides.
    ///
    /// This includes enemies hitting you, so it is **not** "damage done to the
    /// boss" — see [`Self::damage_to_enemies`] for that. Kept because it is the
    /// sum of the meter, but it is a poor headline figure on its own.
    pub fn total_damage(&self) -> u64 {
        self.actors.values().map(|s| s.damage_done).sum()
    }

    /// Damage absorbed by things you fought.
    ///
    /// This is the figure a damage meter is usually asked for: how much your
    /// side put into the enemy. Measured from what enemies *took* rather than
    /// what allies *dealt*, so damage from an unidentified ally still counts.
    ///
    /// What a creature absorbed while charmed by you is not part of it. A
    /// charmed mob was an enemy before the charm landed, and keeps
    /// `damaged_by_you` from then on, so counting everything it took meant the
    /// boss hitting your own pet was scored as damage into the enemy — leaving
    /// a headline larger than everything you and the pet dealt put together.
    /// Damage done to it *before* the charm still counts, because then it
    /// really was the enemy.
    pub fn damage_absorbed_by_enemies(&self) -> u64 {
        self.actors
            .values()
            .filter(|s| s.damaged_by_you)
            .map(|s| s.damage_taken - s.damage_taken_while_charmed)
            .sum()
    }

    /// What you and your pets put into the enemy.
    ///
    /// Measured from the output side — your damage plus your pets' — rather
    /// than from what enemies absorbed. The two differ whenever anything else
    /// is hitting the same target: another player, their pet, a mob feuding
    /// with yours. Absorbed damage is a fair account of the fight but a poor
    /// account of *you*, and this figure sits beside your own numbers, so it
    /// answers the question actually being asked of it.
    ///
    /// Self-inflicted damage comes back out. Cannibalization trades health for
    /// mana; it is output that was never aimed at anything, and leaving it in
    /// credited a mana tick as damage to the boss.
    pub fn damage_to_enemies(&self) -> u64 {
        self.your_damage_with_pets()
            .saturating_sub(self.actors.get("you").map(|s| s.self_damage).unwrap_or(0))
    }

    /// Damage absorbed by you and anything fighting alongside you.
    ///
    /// Includes what your charmed pets took while they were holding, which is
    /// the half [`Self::damage_to_enemies`] sets aside.
    pub fn damage_to_allies(&self) -> u64 {
        self.actors
            .values()
            .map(|s| {
                if s.damaged_by_you {
                    s.damage_taken_while_charmed
                } else {
                    s.damage_taken
                }
            })
            .sum()
    }

    /// Your damage plus everything your charmed pets dealt while under your
    /// control.
    ///
    /// Charm is a damage cooldown for the classes that have it, so judging a
    /// bard on personal damage alone understates the pull considerably. Both
    /// figures are exposed rather than one replacing the other.
    pub fn your_damage_with_pets(&self) -> u64 {
        let own = self.actors.get("you").map(|s| s.damage_done).unwrap_or(0);
        let pets: u64 = self
            .actors
            .values()
            .filter(|s| s.is_yours())
            .map(|s| s.credited_damage())
            .sum();
        own + pets
    }

    /// Every creature fighting for you this fight that put out damage —
    /// charmed or summoned.
    pub fn your_pets(&self) -> Vec<&ActorStats> {
        let mut v: Vec<&ActorStats> = self
            .actors
            .values()
            .filter(|s| s.is_yours() && s.credited_damage() > 0)
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.credited_damage()));
        v
    }

    /// Actors that were under your control during this fight.
    /// Share of the fight your charms held, 0.0–1.0.
    ///
    /// Summed across pets and capped at 1.0: charming two creatures at once is
    /// possible but does not make a fight more than fully charmed.
    pub fn charm_uptime(&self) -> f64 {
        let held: i64 = self
            .actors
            .values()
            .filter(|s| s.charmed_by_you)
            .map(|s| s.charmed_seconds)
            .sum();
        (held as f64 / self.duration() as f64).min(1.0)
    }

    /// Total times a charm broke during the fight.
    pub fn charm_breaks(&self) -> u32 {
        self.actors.values().map(|s| s.charm_breaks).sum()
    }

    /// Creatures actually seen to be charmed, for the charm-specific figures.
    ///
    /// Keyed on `charm_seen` rather than `charmed_by_you`: the looser flag is
    /// set by a pet announcing itself, which a summoned pet does too, and
    /// counting one of those here printed "charm held 0% of the fight" under a
    /// fight where no charm was ever cast.
    pub fn charmed_pets(&self) -> Vec<&ActorStats> {
        let mut v: Vec<&ActorStats> = self
            .actors
            .values()
            .filter(|s| s.charm_seen && s.damage_while_charmed > 0)
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.damage_while_charmed));
        v
    }

    /// Actors ranked by damage done, highest first. This is the DPS meter.
    pub fn damage_ranking(&self) -> Vec<(&str, &ActorStats)> {
        let mut v: Vec<(&str, &ActorStats)> = self
            .actors
            .iter()
            .filter(|(_, s)| s.damage_done > 0)
            .map(|(k, s)| (k.as_str(), s))
            .collect();
        v.sort_by_key(|(_, s)| std::cmp::Reverse(s.damage_done));
        v
    }

    /// Actors ranked by healing done, highest first.
    pub fn healing_ranking(&self) -> Vec<(&str, &ActorStats)> {
        let mut v: Vec<(&str, &ActorStats)> = self
            .actors
            .iter()
            .filter(|(_, s)| s.healing_done > 0)
            .map(|(k, s)| (k.as_str(), s))
            .collect();
        v.sort_by_key(|(_, s)| std::cmp::Reverse(s.healing_done));
        v
    }

    /// Actors ranked by damage absorbed, highest first — who was taking the
    /// beating.
    pub fn damage_taken_ranking(&self) -> Vec<(&str, &ActorStats)> {
        let mut v: Vec<(&str, &ActorStats)> = self
            .actors
            .iter()
            .filter(|(_, s)| s.damage_taken > 0)
            .map(|(k, s)| (k.as_str(), s))
            .collect();
        v.sort_by_key(|(_, s)| std::cmp::Reverse(s.damage_taken));
        v
    }

    /// Every actor that did anything, ranked by damage. Used to build meters
    /// that must not drop pure healers or pure damage sponges.
    pub fn active_actors(&self) -> Vec<(&str, &ActorStats)> {
        let mut v: Vec<(&str, &ActorStats)> = self
            .actors
            .iter()
            .filter(|(_, s)| s.is_active())
            .map(|(k, s)| (k.as_str(), s))
            .collect();
        // Ties by key: healers and tanks often deal nothing, and among them
        // the map's order, which differs from run to run, set the rows'.
        v.sort_by(|a, b| b.1.damage_done.cmp(&a.1.damage_done).then(a.0.cmp(b.0)));
        v
    }

    /// Total damage the logging character absorbed.
    pub fn your_damage_taken(&self) -> u64 {
        self.actors.get("you").map(|s| s.damage_taken).unwrap_or(0)
    }

    /// A human-readable name for the fight.
    ///
    /// Names the encounter after the toughest thing the logging character
    /// killed, measured by damage absorbed, rather than the first thing to die.
    /// A pull that clears six trash mobs and a named boss should read as the
    /// boss fight, and kill order rarely puts the boss first.
    pub fn title(&self) -> String {
        let mut killed: Vec<(&str, u64)> = self
            .deaths
            .iter()
            .filter_map(|d| {
                // The creature's own name, not the death line's: that line
                // usually starts with the victim, capitalising its article.
                let s = self.actors.get(&d.victim.to_lowercase())?;
                s.damaged_by_you
                    .then_some((s.name.as_str(), s.damage_taken))
            })
            .collect();
        // Deduplicate repeated names (several identical trash mobs) so the
        // "+N more" count reflects distinct opponents.
        killed.sort_by_key(|(_, dmg)| std::cmp::Reverse(*dmg));
        killed.dedup_by(|a, b| a.0 == b.0);

        // A scripted boss often never dies in the log: it flees, changes
        // form or is "defeated" by a task update. Scorn in Queen of Thorns
        // took three times what the one sentinel that died did, and the fight
        // was titled after the sentinel. What you hit hardest leads when it
        // outranks every kill; the kills are the "+N more".
        if let Some(top) = self
            .actors
            .values()
            .filter(|s| s.damaged_by_you)
            .max_by_key(|s| s.damage_taken)
        {
            let beats_kills = killed.first().is_none_or(|(_, d)| top.damage_taken > *d);
            if beats_kills && !killed.iter().any(|(n, _)| *n == top.name) {
                killed.insert(0, (top.name.as_str(), top.damage_taken));
            }
        }

        if let Some((name, _)) = killed.first() {
            return match killed.len() {
                1 => name.to_string(),
                n => format!("{name} (+{} more)", n - 1),
            };
        }
        // Nothing died: name it after whatever we hit hardest. Failing that,
        // what your pet fought, then what hit you: a fight of your pet's, or
        // one where you never swung, was still about a creature, and was
        // titled "Unknown encounter".
        let pets: Vec<&str> = self
            .actors
            .values()
            .filter(|s| s.is_yours())
            .map(|s| s.name.as_str())
            .collect();
        let pet_target = |s: &&ActorStats| {
            !s.is_yours()
                && pets
                    .iter()
                    .any(|p| s.damage_taken_by_source.get(*p).is_some_and(|d| *d > 0))
        };
        self.actors
            .values()
            .filter(|s| s.damaged_by_you)
            .max_by_key(|s| s.damage_taken)
            .or_else(|| {
                self.actors
                    .values()
                    .filter(pet_target)
                    .max_by_key(|s| s.damage_taken)
            })
            .or_else(|| {
                self.actors
                    .values()
                    .filter(|s| s.fought_you && !s.is_yours())
                    .max_by_key(|s| s.damage_done)
            })
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "Unknown encounter".to_string())
    }

    /// Everything you fought here, hardest-hit first, without duplicates.
    ///
    /// [`title`](Self::title) names one creature and counts the rest as
    /// "+N more", which is the right headline and a dead end for anyone
    /// looking for a particular fight: two thirds of these encounters have
    /// more than one opponent, so a mob is more often inside the "+N" than it
    /// is in the title. Searching by name found 32% of the fights that
    /// actually contained the named creature until this list backed it.
    ///
    /// Names only, and derived from `actors`, so it stays cheap enough to put
    /// on every row of a long list — unlike [`per_mob`](Self::per_mob), which
    /// carries a full breakdown per creature.
    pub fn opponents(&self) -> Vec<String> {
        let mut foes: Vec<(&str, u64)> = self
            .actors
            .values()
            .filter(|s| s.damaged_by_you)
            .map(|s| (s.name.as_str(), s.damage_taken))
            .collect();
        foes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        foes.dedup_by(|a, b| a.0 == b.0);
        foes.into_iter().map(|(n, _)| n.to_string()).collect()
    }

    /// Whether anything worth reporting happened. Used to discard encounters
    /// opened by a stray miss.
    /// What got shrugged off in this fight, most-resisted first.
    ///
    /// `landed` comes from your own ability breakdown, so a spell that
    /// sometimes worked carries a real rate rather than a bare failure count.
    pub fn resist_tallies(&self) -> Vec<ResistTally> {
        /// Times resisted, and by whom how often.
        type Tally = (u64, Vec<(String, u64)>);
        let mut by_spell: HashMap<&str, Tally> = HashMap::new();
        for (target, spells) in &self.resists {
            for (spell, n) in spells {
                let e = by_spell.entry(spell.as_str()).or_default();
                e.0 += n;
                e.1.push((target.clone(), *n));
            }
        }
        let yours = self.actors.get("you");
        let mut out: Vec<ResistTally> = by_spell
            .into_iter()
            .map(|(spell, (resisted, mut targets))| {
                targets.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                ResistTally {
                    landed: yours
                        .and_then(|s| s.by_ability.get(spell))
                        .map(|a| a.hits)
                        .unwrap_or(0),
                    spell: spell.to_string(),
                    resisted,
                    targets,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.resisted
                .cmp(&a.resisted)
                .then_with(|| a.spell.cmp(&b.spell))
        });
        out
    }

    /// Per-creature breakdown: what you fought inside this fight.
    ///
    /// A fight bounded by a lull can span a named and the trash that followed
    /// it, which is honest about the combat but lumps their damage and loot
    /// together. This splits it back out by creature without pretending they
    /// were separate fights.
    pub fn per_mob(&self) -> Vec<MobBreakdown> {
        let mut out: Vec<MobBreakdown> = self
            .actors
            .iter()
            .filter(|(key, s)| key.as_str() != "you" && s.damaged_by_you)
            .map(|(_, s)| MobBreakdown {
                name: s.name.clone(),
                damage_done_to_it: s.damage_taken,
                damage_it_did: s.damage_done,
                kills: self
                    .deaths
                    .iter()
                    .filter(|d| d.victim.eq_ignore_ascii_case(&s.name))
                    .count() as u32,
                loot: self
                    .loot
                    .iter()
                    .filter(|l| {
                        l.source
                            .as_deref()
                            .is_some_and(|src| src.eq_ignore_ascii_case(&s.name))
                    })
                    .count(),
                resists: self
                    .resists
                    .get(&s.name)
                    .map(|m| m.values().sum())
                    .unwrap_or(0),
            })
            .collect();
        out.sort_by_key(|m| std::cmp::Reverse(m.damage_done_to_it));
        out
    }

    pub fn is_significant(&self) -> bool {
        self.total_damage() > 0
    }

    /// Whether you took part: hit something, were hit, healed, or had a pet
    /// in it. Hitting yourself does not count.
    ///
    /// The log shows other people's damage as well as yours. In a crowded
    /// guild hall that opened fights of their Cannibalize and of DoTs ticking
    /// on them, with nothing in them of yours: "Unknown encounter", 0 DPS,
    /// one with ninety players in it.
    pub fn involves_you(&self) -> bool {
        self.actors
            .values()
            .any(|s| s.damaged_by_you || s.fought_you || (s.is_yours() && s.damage_done > 0))
            || self.actors.get("you").is_some_and(|y| y.healing_done > 0)
    }

    fn entry(&mut self, actor: &Actor, player: &str) -> &mut ActorStats {
        let key = actor.key();
        // A line that starts with a creature capitalises its article ("A
        // galasaur flarefin bites Brennagh"); mid-sentence it is "a galasaur
        // flarefin". The key already folds the two; the name shown takes the
        // mid-sentence spelling whenever one turns up, so a fight that opened
        // on a line starting with the creature is not titled differently from
        // the next one against the same kind.
        if let Some(stats) = self.actors.get_mut(&key) {
            if stats.name.starts_with(|c: char| c.is_uppercase()) {
                let name = actor.display(player);
                if name.starts_with(|c: char| c.is_lowercase())
                    && name.to_lowercase() == stats.name.to_lowercase()
                {
                    stats.name = name;
                }
            }
        }
        self.actors.entry(key).or_insert_with(|| {
            let name = actor.display(player);
            // "Brennagh`s warder" says whose it is without anyone having to
            // type a command, and it is the only attribution available for
            // another player's pet that never talks to you.
            let owner = crate::event::pet_owner_in_name(&name).map(str::to_string);
            ActorStats {
                summoned: owner.is_some(),
                owned_by_you: owner.as_deref() == Some(player),
                owner,
                name,
                ..Default::default()
            }
        })
    }

    /// Pets fighting for `owner`, whatever their kind.
    pub fn pets_of(&self, owner: &str) -> Vec<&ActorStats> {
        let mut v: Vec<&ActorStats> = self
            .actors
            .values()
            .filter(|s| s.owner.as_deref() == Some(owner))
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.credited_damage()));
        v
    }
}

/// Streaming encounter segmenter.
///
/// Feed it parsed entries in timestamp order; it yields each encounter as soon
/// as the following activity proves the fight is over.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct EncounterTracker {
    player: String,
    idle_timeout: i64,
    next_id: u64,
    zone: Option<String>,
    current: Option<Encounter>,
    /// Timestamp of the most recent combat activity in the open encounter.
    last_combat: i64,
    /// Actor keys currently charmed by the logging character, each mapped to
    /// the display name to put on screen.
    ///
    /// Lives on the tracker rather than the encounter because a charm can be
    /// established in one pull and still hold when the next one starts. That
    /// same span is why entries must be removed as carefully as they are added:
    /// nothing else clears this, so anything left behind is left for the
    /// session.
    charmed: std::collections::HashMap<String, String>,
    /// When the charm currently held on each creature began.
    charm_since: std::collections::HashMap<String, i64>,
    /// Held spans that ended past the open fight's last blow, as (actor key,
    /// the fight's end when it broke, when it broke). Whether that stretch was
    /// fighting or quiet is only known once the fight closes, so `close`
    /// settles it: counted as far as the fight reached, the rest dropped.
    charm_tails: Vec<(String, i64, i64)>,
    /// When the stun currently on you began, if one is.
    stunned_since: Option<i64>,
    /// Pet actor key -> the display name of the player it belongs to.
    ///
    /// On the tracker rather than the encounter because a pet outlives any one
    /// pull: it is summoned once and fights all evening, and `/pet leader` is
    /// typed once if at all. Losing the attribution between fights would mean
    /// re-deriving it from a line that may never come again.
    pet_owners: std::collections::HashMap<String, String>,
    /// Pets known to be summoned rather than charmed.
    summoned: std::collections::HashSet<String>,
    /// Actor keys that have damaged the logging character at some point.
    ///
    /// The evidence that separates a charmed mob from a summoned pet. Both
    /// answer "Master" in identical words, and the naming conventions catch
    /// only some summons — a magician's pet is called `Lebekab`, which looks
    /// like nothing in particular. What a summoned pet never does is attack
    /// you, and what a charmed mob nearly always did is exactly that, before
    /// the charm and again when it breaks.
    hostile: std::collections::HashSet<String>,
    /// Rolling buffer of damage aimed at you, for death post-mortems.
    recent_incoming: Vec<IncomingHit>,
    /// Casts made with no fight open, awaiting one to belong to.
    pending_casts: Vec<(i64, String)>,
    /// A task step completed mid-fight: when, and the creatures still
    /// standing that were being fought then. A scripted phase change (Scorn
    /// locks at 4% and a bramble sentinel takes over the next second) leaves
    /// no gap and no corpse, so the fight ran on as one. If the next creature
    /// hit is a new one and none of these has been touched since, the fight
    /// ends there. Touching one of them first means the fight went on.
    task_turn: Option<(i64, std::collections::HashSet<String>)>,
}

/// How long after a fight closes its corpses may still be looted.
///
/// Looting happens *after* combat, and on a boss the gap can exceed the idle
/// timeout comfortably — a real Innoruuk kill yielded an item 22 seconds after
/// the encounter had closed.
pub const LOOT_GRACE_SECONDS: i64 = 120;

impl EncounterTracker {
    pub fn new(player: impl Into<String>) -> Self {
        EncounterTracker {
            player: player.into(),
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            next_id: 1,
            zone: None,
            current: None,
            last_combat: 0,
            charmed: std::collections::HashMap::new(),
            charm_since: std::collections::HashMap::new(),
            charm_tails: Vec::new(),
            stunned_since: None,
            pet_owners: std::collections::HashMap::new(),
            summoned: std::collections::HashSet::new(),
            hostile: std::collections::HashSet::new(),
            recent_incoming: Vec::new(),
            pending_casts: Vec::new(),
            task_turn: None,
        }
    }

    /// Record that a creature fights for a player, and whether it was summoned.
    ///
    /// Applied to the open encounter as well as remembered, so a pet whose
    /// owner is learned mid-fight — the moment somebody types `/pet leader` —
    /// is credited for the whole of that fight rather than from then on.
    fn set_pet_owner(&mut self, pet: &Actor, owner: &str, summoned: bool) {
        let key = pet.key();
        self.pet_owners.insert(key.clone(), owner.to_string());
        if summoned {
            self.summoned.insert(key);
        }
        let player = self.player.clone();
        let yours = owner == player;
        if let Some(enc) = self.current.as_mut() {
            let st = enc.entry(pet, &player);
            st.owner = Some(owner.to_string());
            st.owned_by_you = yours;
            if summoned {
                st.summoned = true;
            }
        }
    }

    /// Whether this creature is known to be a summoned pet rather than a
    /// charmed mob. Used to keep summoned pets out of the charm bookkeeping.
    fn is_summoned(&self, pet: &Actor) -> bool {
        self.summoned.contains(&pet.key())
            || crate::event::pet_owner_in_name(&pet.display(&self.player)).is_some()
    }

    /// Creatures under your control *right now*, by display name.
    ///
    /// The answer to "what am I holding", which is not the question
    /// [`ActorStats::charmed_by_you`] answers. That flag is deliberately sticky
    /// — it means "was yours at some point this fight", which is what damage
    /// credit needs and the opposite of what a live panel needs. Reading it for
    /// a live display accumulates every creature charmed during the fight and
    /// never drops one.
    ///
    /// Sorted, because the backing map has no order and a panel whose rows
    /// reshuffle on every poll is unreadable.
    pub fn charmed_now(&self) -> Vec<String> {
        let mut v: Vec<String> = self.charmed.values().cloned().collect();
        v.sort();
        v
    }

    /// Mark or clear a creature as charmed by you.
    ///
    /// Exists because the only in-log proof of a charm is a spell landing, and
    /// deciding *which* spell landed needs the spell database, which lives
    /// outside this crate's reach. The caller resolves it and reports the
    /// verdict here.
    ///
    /// Marking is deliberately sticky on the encounter's actor record: charm
    /// breaks and is recast constantly, and a mob that fought for you at any
    /// point in a fight should read as a pet for the whole of it rather than
    /// flickering between pet and enemy.
    /// Mark a stance or invocation change on the timeline.
    ///
    /// Only inside a fight: swapping between pulls is ordinary housekeeping,
    /// and marking it would put a line on every chart for something that
    /// happened while nothing was going on.
    pub fn note_mark(&mut self, at: i64, kind: &str, label: &str) {
        if let Some(enc) = self.current.as_mut() {
            if enc.marks.len() < TIMELINE_MAX {
                enc.marks.push(TimelineMark {
                    at,
                    kind: kind.to_string(),
                    label: label.to_string(),
                });
            }
        }
    }

    /// Record a duration effect you landed, as a span.
    ///
    /// Fed by the engine: recognising a landing phrase needs the spell
    /// database, which the tracker has no access to. Re-applying an effect
    /// already running on the same target extends the one span rather than
    /// stacking a second — the game refreshes, it does not stack, and two
    /// overlapping bars would read as two effects.
    pub fn note_effect(&mut self, at: i64, until: i64, spell: &str, target: &str, category: &str) {
        let Some(enc) = self.current.as_mut() else {
            return;
        };
        if let Some(open) = enc.effects.iter_mut().find(|e| {
            e.ended.is_none()
                && e.target.eq_ignore_ascii_case(target)
                && crate::spell::same_spell(&e.spell, spell)
                && e.until >= at
        }) {
            open.until = until;
            return;
        }
        if enc.effects.len() < TIMELINE_MAX {
            enc.effects.push(TimelineEffect {
                at,
                until,
                ended: None,
                spell: spell.to_string(),
                target: target.to_string(),
                category: category.to_string(),
            });
        }
    }

    /// Close a running effect because the log said it ended.
    ///
    /// `spell` of `None` ends everything still on that target, which is what a
    /// corpse means: nothing keeps ticking on something that is dead.
    pub fn end_effect(&mut self, at: i64, target: &str, spell: Option<&str>) {
        let Some(enc) = self.current.as_mut() else {
            return;
        };
        for e in enc.effects.iter_mut() {
            if e.ended.is_some() || !e.target.eq_ignore_ascii_case(target) {
                continue;
            }
            if spell.is_none_or(|sp| crate::spell::same_spell(&e.spell, sp)) {
                e.ended = Some(at.max(e.at));
            }
        }
    }

    pub fn set_charmed(&mut self, timestamp: i64, actor: &Actor, charmed: bool) {
        let key = actor.key();
        if charmed {
            self.charmed
                .insert(key.clone(), actor.display(&self.player));
            // Re-landing a charm that never broke must not restart the clock,
            // or a fight of constant refreshes would report almost no uptime.
            self.charm_since.entry(key.clone()).or_insert(timestamp);
            // A charm spell landing is proof the creature is no summon, so a
            // brand from an earlier `/pet leader` was wrong; lift it.
            self.summoned.remove(&key);
            if let Some(enc) = self.current.as_mut() {
                let player = self.player.clone();
                let st = enc.entry(actor, &player);
                st.summoned = false;
                st.charmed_by_you = true;
                // This path is only reached when the caller resolved a charm
                // spell against the database, so the charm is a fact here.
                st.charm_seen = true;
                st.owner = Some(player.clone());
                st.owned_by_you = true;
            }
        } else {
            self.end_charm(timestamp, actor, true);
        }
    }

    /// Stop holding a creature, recording a break only if the charm failed.
    ///
    /// A charm coming loose and a charmed pet dying both stop the clock, but
    /// only the first is a break. Counting deaths would inflate the figure a
    /// charmer reads to judge how well the charm is holding — and on a class
    /// that charms to kill, the pet dying is the *good* outcome.
    /// Let go of everything at once, none of it counted as a break.
    fn clear_charms(&mut self, timestamp: i64) {
        // The stored display name rebuilds the actor exactly: the key it was
        // filed under is that name lowercased.
        let held: Vec<String> = self.charmed.values().cloned().collect();
        for name in held {
            self.end_charm(timestamp, &Actor::Named(name), false);
        }
    }

    fn end_charm(&mut self, timestamp: i64, actor: &Actor, was_break: bool) {
        let key = actor.key();
        self.charmed.remove(&key);
        // Absent when the charm was inferred from a "Master" line rather than
        // seen to land, which starts no clock; there is then no span to close
        // and nothing to count.
        if let Some(since) = self.charm_since.remove(&key) {
            if let Some(enc) = self.current.as_mut() {
                // A wear-off is not a combat line and does not move the
                // fight's end. One landing in the quiet before the fight
                // times out billed that quiet as charmed time: Heart harpie
                // read 56 charmed seconds in a 49-second fight. Count up to
                // the last blow now; `close` decides the rest.
                let until = timestamp.min(enc.end).max(since);
                if timestamp > until {
                    self.charm_tails.push((key.clone(), until, timestamp));
                }
                let player = self.player.clone();
                let st = enc.entry(actor, &player);
                st.charmed_seconds += (until - since).max(0);
                if was_break {
                    st.charm_breaks += 1;
                }
            }
        }
    }

    pub fn with_idle_timeout(mut self, seconds: i64) -> Self {
        self.idle_timeout = seconds;
        self
    }

    pub fn current(&self) -> Option<&Encounter> {
        self.current.as_ref()
    }

    pub fn current_zone(&self) -> Option<&str> {
        self.zone.as_deref()
    }

    /// Consume one entry. Returns an encounter if this entry closed one.
    pub fn push(&mut self, entry: &LogEntry) -> Option<Encounter> {
        // Close a stale encounter before doing anything else, so the closing
        // entry is attributed to the next fight rather than the previous one.
        let mut closed = None;
        self.note_task_turn(entry);
        if self.is_stale(entry.timestamp)
            || self.starts_a_new_fight(&entry.event)
            || self.turns_on_a_task(&entry.event)
        {
            closed = self.close();
        }

        match &entry.event {
            // A stun is only worth recording inside a fight — being stunned
            // by an ambush while running somewhere is not a gap in anyone's
            // damage.
            Event::Stunned => {
                if self.current.is_some() {
                    self.stunned_since = Some(entry.timestamp);
                    let player = self.player.clone();
                    if let Some(enc) = self.current.as_mut() {
                        enc.entry(&Actor::You, &player).stuns += 1;
                    }
                }
            }
            Event::StunEnded => {
                if let Some(since) = self.stunned_since.take() {
                    let player = self.player.clone();
                    if let Some(enc) = self.current.as_mut() {
                        enc.entry(&Actor::You, &player).stunned_seconds +=
                            (entry.timestamp - since).max(0);
                    }
                }
            }
            Event::StunAvoided => {
                let player = self.player.clone();
                if let Some(enc) = self.current.as_mut() {
                    enc.entry(&Actor::You, &player).stuns_avoided += 1;
                }
            }
            Event::ZoneChange { zone } => {
                // You cannot still be fighting something in a zone you left.
                let z = self.close();
                // Nor holding it. A charmed pet does not cross the zone line
                // with you, and a login arrives here too, so this is also what
                // ends the charms of the session before. Without it the held
                // set is never emptied at all for charms known only from a
                // "Master" line: no spell was named, so no spell can wear off,
                // and a creature charmed in July was still on screen in August.
                self.clear_charms(entry.timestamp);
                self.zone = Some(zone.clone());
                return z.or(closed);
            }
            Event::PetAttack { pet, .. } => {
                // Only something you control calls you Master — but a summoned
                // pet says it too, so this proves ownership, not charm.
                let player = self.player.clone();
                let summoned = self.is_summoned(pet);
                self.set_pet_owner(pet, &player, summoned);
                // Calling it a charm needs evidence of its own, not merely the
                // absence of evidence of summoning. `is_summoned` recognises
                // the naming conventions and whatever `/pet leader` has
                // answered, and that misses a magician's pet entirely — five
                // creatures in these logs that never once attacked the player
                // were being counted as charmed, and one was still on the
                // overlay weeks later. Having fought you is what a summoned pet
                // never does.
                //
                // Deliberately not folded into `is_summoned`: that verdict is
                // recorded permanently in `summoned`, and a mob charmed before
                // it ever swung at you would be branded a pet for good.
                if !summoned && self.hostile.contains(&pet.key()) {
                    // For a charming class this line is the primary evidence a
                    // mob has switched sides: the pet announces itself when
                    // ordered to attack, and the spell that took hold often
                    // cannot be named from the log at all.
                    self.charmed.insert(pet.key(), pet.display(&player));
                    // Start the clock too, or the charm is held but never
                    // timed: this is the only evidence of charm a log gives
                    // for a spell that could not be named, and without a start
                    // there is no span for `end_charm` to close, so uptime and
                    // the break count both stay at zero for the whole session.
                    //
                    // `or_insert`, because the pet repeats this line on every
                    // attack order — dozens of times in one fight — and
                    // restarting the clock at each one would report a charm
                    // that was never held for longer than a single order.
                    self.charm_since.entry(pet.key()).or_insert(entry.timestamp);
                    if let Some(enc) = self.current.as_mut() {
                        let st = enc.entry(pet, &player);
                        st.charmed_by_you = true;
                        // Safe to call it charm on screen now: the objection
                        // was that a summoned pet says the same words, and a
                        // summoned pet has not spent the evening hitting you.
                        st.charm_seen = true;
                    }
                }
            }
            // Deliberately does not `ensure_open`: a spell is not combat until
            // something comes of it, and buffing between pulls must not open a
            // fight. See `note_cast` for where an unattached one goes.
            Event::CastStart { source, spell, .. } if source.is_you() => {
                self.note_cast(entry.timestamp, spell);
            }
            // A pet's casts, on the same footing as your own. Its procs are
            // the bulk of what a summoned pet contributes, and counting the
            // hits without the casts left no way to see how many landed.
            //
            // Only inside an open fight and only for something already known
            // to be yours: a cast by a passing creature is not your pet's, and
            // opening a fight on one would make every caster in earshot a
            // combatant.
            Event::CastStart { source, spell, .. } => {
                let key = source.key();
                let mine = self.pet_owners.get(&key).is_some_and(|o| *o == self.player)
                    || self.charmed.contains_key(&key);
                // Anyone already in the open fight -- a groupmate, the
                // creature itself -- has the cast counted too, so a breakdown
                // can say who cast what. Already in it, never added by it: a
                // cast still neither opens a fight nor makes its caster a
                // combatant.
                let fighting = self
                    .current
                    .as_ref()
                    .is_some_and(|enc| enc.actors.contains_key(&key));
                if !mine && !fighting {
                    // `closed`, not `None`: the idle check at the top of this
                    // function may have just closed a fight, and returning
                    // `None` threw it away. A dungeon is full of creatures
                    // casting at each other, so the first line after a lull is
                    // very often one of theirs — and that fight, kill and loot
                    // and all, never reached the caller. 152 of 3388 fights
                    // were missing from one character's history this way, and
                    // six in ten across a caster-heavy stretch of Unrest.
                    // The only trace it left was a gap in the encounter ids.
                    return closed;
                }
                let player = self.player.clone();
                if let Some(enc) = self.current.as_mut() {
                    enc.entry(source, &player)
                        .by_ability
                        .entry(spell.to_string())
                        .or_default()
                        .casts += 1;
                }
            }
            Event::PetLeader { pet, leader } => {
                // A creature that names a leader is a pet by definition. It
                // was also taken as proof of *summoning*, on the reasoning
                // that a charmed mob is not on anybody's pet window — and the
                // game disagrees. `/pet leader` typed at a charmed fire giant
                // answered "My leader is Tharn", which under the old rule filed
                // it as summoned and so excluded it from charm bookkeeping
                // from that moment on: uptime and breaks silently stopped
                // being counted for a creature still plainly charmed.
                //
                // So the command proves whose it is, and summoning is claimed
                // only when nothing says the creature is charmed. That still
                // catches the case this was for — a magician's pet whose
                // generated name matches no convention, which `/pet leader` is
                // the only way to identify at all.
                //
                // Not held is not enough: asked in the moment a charm has
                // lapsed, the answer comes from a creature outside the charmed
                // set, and the brand is permanent. One that has ever hit you
                // was a mob first, and nothing you summoned has done that.
                let owner = leader.display(&self.player);
                let key = pet.key();
                let summoned = !self.charmed.contains_key(&key) && !self.hostile.contains(&key);
                self.set_pet_owner(pet, &owner, summoned);
            }
            // Deliberately does *not* end a charm. Which spell wore off decides
            // that, and naming spells needs the database this crate cannot
            // see, so the caller makes the call via `set_charmed`. Clearing on
            // any effect looks safe but is not: a charmed mob is under a pile
            // of your debuffs, and the first of them to lapse would end the
            // charm early. On one Innoruuk fight that cut a 92-second charm to
            // 14 and lost most of the pet's damage.
            Event::EffectWoreOffTarget { .. } => {}
            // A resist is not combat activity in its own right: it neither
            // opens a fight nor keeps a dying one alive, so it is recorded on
            // the encounter in progress and otherwise ignored. Outside a fight
            // there is nothing to attach it to.
            // "You resist a goblin's Root!" -- their spell, which you shrugged
            // off. It is no resist of yours: filing it with them put the
            // creature's spells in your resist table under your own name, and
            // gave your timeline lanes for spells you never cast.
            Event::Resisted { target, .. } if target.is_you() => {}
            Event::Resisted { target, spell } => {
                if let Some(enc) = self.current.as_mut() {
                    let who = target.display(&self.player);
                    *enc.resists
                        .entry(who)
                        .or_default()
                        .entry(spell.clone())
                        .or_default() += 1;
                    // Apart from the arm above, the client reports only
                    // resists of your own spells, so this needs no source
                    // check.
                    enc.note_timeline(entry.timestamp, spell, Outcome::Resist, 0, "");
                }
            }
            Event::Damage {
                source,
                target,
                amount,
                kind,
                ability,
                flags,
                ..
            } => {
                self.ensure_open(entry.timestamp);
                let crit = flags.is_crit();
                let player = self.player.clone();
                let mut src_charmed = self.charmed.contains_key(&source.key());
                // The target's own charm state, which is what decides
                // whether a hit landing on it was landing on an enemy.
                let tgt_charmed = self.charmed.contains_key(&target.key());
                // Blows in either direction count: the game gives you no way to
                // attack a pet of your own summoning, so having swung at a
                // creature says it was an enemy just as plainly as being hit
                // by it does.
                if source.is_you() {
                    self.hostile.insert(target.key());
                }
                if target.is_you() {
                    self.hostile.insert(source.key());
                    // A creature you are holding does not attack you. When one
                    // does, the charm is over, and for a charm known only from
                    // a "Master" line this is the only line in the log that
                    // says so — there is no named spell to wear off.
                    //
                    // Done before the credit below rather than after, so the
                    // blow that ended the charm is not counted as your pet's
                    // work and added to your own damage.
                    if src_charmed {
                        self.end_charm(entry.timestamp, source, true);
                        src_charmed = false;
                    }
                    // Pet attribution is remembered across fights on purpose:
                    // the line naming an owner comes once and the pet fights
                    // all evening. A charmed mob gets that record too, and it
                    // outlives the charm by however long the log runs — a
                    // flighty fiend charmed on 31 July was still filed as your
                    // pet on 19 August, its damage credited to you while it
                    // was beating on you in the same fight.
                    //
                    // Being hit by it settles the question, whatever the
                    // record says and however it was arrived at. Nothing of
                    // your own turns on you.
                    //
                    // That has to include the `summoned` brand. It is inferred
                    // — `/pet leader` answers "My leader is Tharn" for a charmed
                    // mob just as readily as for a conjured one, so the verdict
                    // rests on whether the charm was known to be held at that
                    // instant, and a charm the log never named is not. A fire
                    // giant warrior charmed on 12 August was asked `/pet
                    // leader` a moment after its charm lapsed, was recorded as
                    // summoned for good, and a week later was still the
                    // player's pet in Nagafen's Lair while fighting them.
                    //
                    // Only what was attributed to *you* is dropped. Another
                    // player's pet hitting you says nothing about whose it is.
                    let was_yours = self
                        .pet_owners
                        .get(&source.key())
                        .is_some_and(|o| *o == player);
                    if was_yours {
                        self.pet_owners.remove(&source.key());
                        self.summoned.remove(&source.key());
                        if let Some(enc) = self.current.as_mut() {
                            if let Some(st) = enc.actors.get_mut(&source.key()) {
                                st.owned_by_you = false;
                                st.owner = None;
                                st.summoned = false;
                            }
                        }
                    }
                }
                // A pet is summoned once and fights all evening, while the
                // line that named its owner came in some earlier pull. Carry
                // the attribution forward so every fight credits it, not just
                // the one where `/pet leader` happened to be typed.
                let src_owner = self.pet_owners.get(&source.key()).cloned();
                let src_summoned = self.summoned.contains(&source.key());
                let enc = self.current.as_mut().unwrap();

                let ability_name = ability
                    .clone()
                    .unwrap_or_else(|| kind_label(*kind).to_string());
                let ability_label = ability_name.clone();
                let mut incoming: Option<IncomingHit> = None;
                let src_is_you = source.is_you();
                // A spell cast on yourself for a price. Its damage is real and
                // stays in the totals, but it was never aimed at anything.
                let hit_yourself = src_is_you && target.is_you();
                // Two creatures of the same name, proved by one attacking the
                // other: the log writes both as the same actor, so this line
                // is the only evidence they were ever two.
                let shared_name = !src_is_you && source.key() == target.key();
                {
                    let s = enc.entry(source, &player);
                    s.damage_done += *amount;
                    s.hits += 1;
                    if crit {
                        s.crits += 1;
                    }
                    if src_charmed {
                        s.charmed_by_you = true;
                        s.damage_while_charmed += *amount;
                    }
                    if let Some(owner) = &src_owner {
                        s.owned_by_you = owner == &player;
                        s.summoned |= src_summoned;
                        s.owner = Some(owner.clone());
                    }
                    let label = kind_label(*kind).to_string();
                    *s.damage_by_kind.entry(label.clone()).or_default() += *amount;
                    *s.hits_by_kind.entry(label.clone()).or_default() += 1;
                    for f in flags.names() {
                        *s.swings_by_flag.entry(f.to_string()).or_default() += 1;
                    }
                    if crit {
                        *s.crits_by_kind.entry(label).or_default() += 1;
                        // Also by cause. A hit can carry more than one crit
                        // flag in principle, so this can exceed `crits` — it is
                        // a tally of mechanisms, not a second count of hits.
                        for k in flags.crit_kinds() {
                            *s.crits_by_flag.entry(k.to_string()).or_default() += 1;
                        }
                    }
                    let a = s.by_ability.entry(ability_name).or_default();
                    if a.kind.is_empty() {
                        a.kind = kind_label(*kind).to_string();
                    }
                    if hit_yourself {
                        a.self_inflicted = true;
                    }
                    if shared_name {
                        s.name_shared = true;
                    }
                    s.last_action = entry.timestamp;
                    a.record_hit(*amount, crit);
                    if let Some(f) = flags.finisher() {
                        let e = a.finishers.entry(f.to_string()).or_default();
                        e.0 += 1;
                        e.1 += *amount;
                    }
                    if hit_yourself {
                        s.self_damage += *amount;
                    }
                }
                if src_is_you {
                    let outcome = if crit { Outcome::Crit } else { Outcome::Hit };
                    enc.note_timeline(
                        entry.timestamp,
                        &ability_label,
                        outcome,
                        *amount,
                        kind_label(*kind),
                    );
                }
                let mut engaged_you = false;
                {
                    let label = kind_label(*kind).to_string();
                    let ability_in = ability
                        .clone()
                        .unwrap_or_else(|| kind_label(*kind).to_string());
                    // Use the canonical actor name, not the raw text: the log
                    // writes "A giant" and "a giant" for the same creature, and
                    // keying on the literal string splits one attacker in two.
                    let source_name = enc
                        .actors
                        .get(&source.key())
                        .map(|s| s.name.clone())
                        .unwrap_or_else(|| source.display(&player));
                    let t = enc.entry(target, &player);
                    t.damage_taken += *amount;
                    t.last_action = entry.timestamp;
                    if tgt_charmed {
                        t.damage_taken_while_charmed += *amount;
                    }
                    *t.damage_taken_by_kind.entry(label).or_default() += *amount;
                    let ai = t.damage_taken_by_ability.entry(ability_in).or_default();
                    if ai.kind.is_empty() {
                        ai.kind = kind_label(*kind).to_string();
                    }
                    ai.record_hit(*amount, crit);
                    *t.damage_taken_by_source
                        .entry(source_name.clone())
                        .or_default() += *amount;
                    // Not when it was you: Cannibalize made the player the
                    // opponent, and the fight was titled after them.
                    if src_is_you && !hit_yourself {
                        t.damaged_by_you = true;
                    }
                    if target.is_you() && !hit_yourself {
                        // Engagement in this fight, recorded on the attacker.
                        // Set here rather than read off the session-wide
                        // `hostile` set; see `fought_you`.
                        engaged_you = true;
                        incoming = Some(IncomingHit {
                            at: entry.timestamp,
                            source: source_name,
                            ability: ability_label,
                            amount: *amount,
                        });
                    }
                }
                if engaged_you {
                    enc.entry(source, &player).fought_you = true;
                }
                // On the time axis, once, for both sides of the hit. After
                // `enc.entry` above rather than inside it: the source needs a
                // canonical key, and `entry` is what creates one.
                enc.note_ticks(entry.timestamp, &source.key(), *amount, target.is_you());
                // Buffered outside the encounter so a death that opens its own
                // encounter still has the run-up available.
                if let Some(hit) = incoming {
                    self.recent_incoming.push(hit);
                    let cutoff = entry.timestamp - DEATH_WINDOW;
                    self.recent_incoming.retain(|h| h.at >= cutoff);
                }
                self.last_combat = entry.timestamp;
                enc.end = entry.timestamp;
            }
            Event::Miss {
                source,
                target,
                ability,
                flags,
            } => {
                self.ensure_open(entry.timestamp);
                let player = self.player.clone();
                let enc = self.current.as_mut().unwrap();
                let name = ability.clone().unwrap_or_else(|| "melee".to_string());
                {
                    let s = enc.entry(source, &player);
                    s.misses += 1;
                    s.by_ability.entry(name.clone()).or_default().misses += 1;
                    // A flurry that misses is still a flurry.
                    for f in flags.names() {
                        *s.swings_by_flag.entry(f.to_string()).or_default() += 1;
                    }
                }
                if source.is_you() {
                    enc.note_timeline(entry.timestamp, &name, Outcome::Miss, 0, "melee");
                }
                enc.entry(target, &player).attacks_missed += 1;
                self.last_combat = entry.timestamp;
                enc.end = entry.timestamp;
            }
            Event::Avoided {
                source,
                target,
                how,
                flags,
            } => {
                self.ensure_open(entry.timestamp);
                let player = self.player.clone();
                let enc = self.current.as_mut().unwrap();
                {
                    let s = enc.entry(source, &player);
                    s.misses += 1;
                    *s.swings_stopped_by.entry(how.clone()).or_default() += 1;
                    // A flurry stopped by a parry still flurried.
                    for f in flags.names() {
                        *s.swings_by_flag.entry(f.to_string()).or_default() += 1;
                    }
                }
                {
                    let t = enc.entry(target, &player);
                    t.avoided += 1;
                    *t.avoided_by.entry(how.clone()).or_default() += 1;
                }
                if target.is_you() {
                    enc.entry(source, &player).fought_you = true;
                }
                // Counted as a miss on the timeline for the same reason the
                // meter counts it as one: from your side, the swing produced
                // nothing. The log names no ability on these lines.
                if source.is_you() {
                    enc.note_timeline(entry.timestamp, "melee", Outcome::Miss, 0, "melee");
                }
                self.last_combat = entry.timestamp;
                enc.end = entry.timestamp;
            }
            Event::Heal {
                source,
                target,
                amount,
                attempted,
                spell,
                over_time,
                flags,
            } => {
                // Healing alone does not open a fight; out-of-combat healing is
                // constant in EverQuest and would glue everything together.
                if self.current.is_none() {
                    return closed;
                }
                let player = self.player.clone();
                let enc = self.current.as_mut().unwrap();
                let src_is_you = source.is_you();
                // Unnamed heals still need a bucket, or a healer's breakdown
                // silently loses everything the client did not name.
                let spell_name = spell.clone().unwrap_or_else(|| {
                    if *over_time { "heal over time" } else { "heal" }.to_string()
                });
                let crit = flags.is_crit();
                // The mechanism, recorded for the same reason damage records
                // it: one cast of a heal-over-time lands a dozen ticks, and
                // without knowing which rows are ticks their count reads as a
                // count of casts.
                let heal_kind = if *over_time { "hot" } else { "heal" };
                {
                    let s = enc.entry(source, &player);
                    s.healing_done += *amount;
                    s.heals += 1;
                    if crit {
                        s.heal_crits += 1;
                    }
                    // Only from lines that stated both numbers. Treating a
                    // one-number line as zero overheal would read as "none
                    // wasted" when the truth is that the client did not say.
                    if let Some(full) = attempted {
                        s.heals_measured_for_overheal += 1;
                        s.healing_attempted += *full;
                        s.over_healing += full.saturating_sub(*amount);
                    }
                    let a = s.healing_by_spell.entry(spell_name.clone()).or_default();
                    if a.kind.is_empty() {
                        a.kind = heal_kind.to_string();
                    }
                    a.record_hit(*amount, crit);
                }
                // Your own healing on the timeline, on the same footing as
                // your damage. A heal-over-time is a duration effect like any
                // other and its lane is drawn as the stretch it ran, which is
                // the question it raises; before this, healing had no place on
                // the chart at all.
                if src_is_you {
                    let outcome = if crit { Outcome::Crit } else { Outcome::Hit };
                    enc.note_timeline(entry.timestamp, &spell_name, outcome, *amount, heal_kind);
                }
                {
                    let t = enc.entry(target, &player);
                    t.healing_received += *amount;
                    if src_is_you {
                        t.healed_by_you = true;
                    }
                }
            }
            Event::Death { victim, killer } => {
                self.ensure_open(entry.timestamp);
                let player = self.player.clone();
                let enc = self.current.as_mut().unwrap();
                // A creature killed by something of its own name is the same
                // proof a same-name attack is, and it is the last thing the
                // pair does — worth catching, since a short fight may produce
                // no attack line naming both.
                let shared_name = killer
                    .as_ref()
                    .is_some_and(|k| !k.is_you() && k.key() == victim.key());
                {
                    let v = enc.entry(victim, &player);
                    v.deaths += 1;
                    if shared_name {
                        v.name_shared = true;
                    }
                }
                if let Some(k) = killer {
                    enc.entry(k, &player).killing_blows += 1;
                }
                // Only your own deaths get a post-mortem: the buffer only
                // holds damage aimed at you, so attaching it to a mob's death
                // would be nonsense.
                let (final_blows, damage_in_window) = if victim.is_you() {
                    let cutoff = entry.timestamp - DEATH_WINDOW;
                    let mut blows: Vec<IncomingHit> = self
                        .recent_incoming
                        .iter()
                        .filter(|h| h.at >= cutoff)
                        .cloned()
                        .collect();
                    let total = blows.iter().map(|h| h.amount).sum();
                    blows.reverse();
                    blows.truncate(DEATH_BLOWS_SHOWN);
                    (blows, total)
                } else {
                    (Vec::new(), 0)
                };
                enc.deaths.push(DeathRecord {
                    timestamp: entry.timestamp,
                    victim: victim.display(&player),
                    killer: killer.as_ref().map(|k| k.display(&player)),
                    final_blows,
                    damage_in_window,
                });
                self.last_combat = entry.timestamp;
                enc.end = entry.timestamp;
                // Nothing keeps running on a corpse, so every span still open
                // on it stops here rather than being drawn to its predicted
                // end well past the kill.
                {
                    let name = victim.display(&self.player);
                    self.end_effect(entry.timestamp, &name, None);
                }
                // A corpse is not a pet. Nothing else would ever drop it: the
                // live set is deliberately kept across encounters, and a dead
                // creature casts no more spells to wear off, so without this
                // the charm outlives the kill for the rest of the session.
                self.end_charm(entry.timestamp, victim, false);
            }
            Event::Loot {
                item,
                quantity,
                source,
                disposition,
            } => {
                // Loot arrives just after a kill, so attribute it to the fight
                // that is still open rather than opening a new one.
                if let Some(enc) = self.current.as_mut() {
                    let (fate, destination, sold) = LootFate::split(disposition);
                    enc.loot.push(LootRecord {
                        timestamp: entry.timestamp,
                        item: item.clone(),
                        quantity: *quantity,
                        source: source.as_ref().map(|s| s.display(&self.player)),
                        sold_for_copper: sold,
                        fate,
                        destination,
                    });
                }
            }
            Event::CoinLoot { coin } => {
                if let Some(enc) = self.current.as_mut() {
                    enc.coin_copper += coin.as_copper();
                }
            }
            _ => {}
        }
        closed
    }

    fn ensure_open(&mut self, timestamp: i64) {
        if self.current.is_none() {
            self.current = Some(Encounter {
                marks: Vec::new(),
                effects: Vec::new(),
                id: self.next_id,
                zone: self.zone.clone(),
                start: timestamp,
                end: timestamp,
                actors: HashMap::new(),
                dealt_ticks: HashMap::new(),
                taken_ticks: Vec::new(),
                ticks_retained: true,
                deaths: Vec::new(),
                loot: Vec::new(),
                coin_copper: 0,
                resists: HashMap::new(),
                timeline: Vec::new(),
                timeline_dropped: 0,
                timeline_retained: true,
            });
            self.next_id += 1;
            self.last_combat = timestamp;
            // A charm held across the gap between fights keeps running, but
            // its clock must restart here. Leaving it at the previous fight's
            // end counted the lull as charmed time: a 42-second pull reported
            // 73 charmed seconds, and `charm_uptime` capped that to a tidy
            // "100% of the fight, breaking 1 time" — a sentence that cannot be
            // true, sitting on top of a figure that was not either.
            for since in self.charm_since.values_mut() {
                *since = timestamp;
            }
            // The cast that started the pull happened before anything had been
            // damaged, so there was no encounter to count it against. Crediting
            // it here is the difference between "you cast this five times" and
            // four, every fight.
            let lead: Vec<(i64, String)> = self
                .pending_casts
                .drain(..)
                .filter(|(at, _)| timestamp - at <= CAST_LEAD_WINDOW)
                .collect();
            let player = self.player.clone();
            if let Some(enc) = self.current.as_mut() {
                for (_, spell) in lead {
                    enc.entry(&Actor::You, &player)
                        .by_ability
                        .entry(spell)
                        .or_default()
                        .casts += 1;
                }
            }
        }
    }

    /// Count a cast of yours against the fight it belongs to.
    ///
    /// A cast outside combat is held rather than counted, and never opens an
    /// encounter: buffing between pulls is not a fight, and letting a spell
    /// start one would fill the history with encounters in which nothing
    /// happened. It is credited only if a fight starts shortly afterwards.
    fn note_cast(&mut self, timestamp: i64, spell: &str) {
        let player = self.player.clone();
        match self.current.as_mut() {
            Some(enc) => {
                enc.entry(&Actor::You, &player)
                    .by_ability
                    .entry(spell.to_string())
                    .or_default()
                    .casts += 1;
            }
            None => {
                self.pending_casts.push((timestamp, spell.to_string()));
                let cutoff = timestamp - CAST_LEAD_WINDOW;
                self.pending_casts.retain(|(at, _)| *at >= cutoff);
            }
        }
    }

    /// Close the open encounter, returning it if it was worth keeping.
    pub fn close(&mut self) -> Option<Encounter> {
        self.task_turn = None;
        // A charm still held when the fight ends counts up to that moment;
        // otherwise the most common case — charming right through to the kill
        // — would report zero uptime.
        let ends_at = self.current.as_ref().map(|e| e.end);
        let tails = std::mem::take(&mut self.charm_tails);
        if let (Some(end), Some(enc)) = (ends_at, self.current.as_mut()) {
            for (key, since) in self.charm_since.iter() {
                if let Some(st) = enc.actors.get_mut(key) {
                    st.charmed_seconds += (end - *since).max(0);
                }
            }
            // A break the fight went on past was held right up to it; one
            // after the last blow was held to the last blow.
            for (key, from, broke) in tails {
                if let Some(st) = enc.actors.get_mut(&key) {
                    st.charmed_seconds += (broke.min(end) - from).max(0);
                }
            }
        }
        // Charm survives the fight boundary in the game. The interval clock
        // does not: `ensure_open` restarts it at the next fight's first line,
        // so the lull in between is nobody's charmed time. Parking it at this
        // fight's end keeps the value sane for anything that reads it before
        // then.
        for since in self.charm_since.values_mut() {
            *since = ends_at.unwrap_or(*since);
        }

        // A stun still on you when the fight ends counts up to that moment —
        // the same reason a charm does. Dying stunned is the common case and
        // would otherwise report zero.
        if let (Some(since), Some(end)) = (self.stunned_since, ends_at) {
            let player = self.player.clone();
            if let Some(enc) = self.current.as_mut() {
                enc.entry(&Actor::You, &player).stunned_seconds += (end - since).max(0);
            }
            self.stunned_since = Some(end);
        }

        let mut enc = self.current.take()?;
        for st in enc.actors.values_mut() {
            fold_proc_casts(st);
            fold_heal_casts(st);
        }
        if enc.is_significant() && enc.involves_you() {
            Some(enc)
        } else {
            // An encounter with no damage was opened by a stray miss or death
            // message; reuse its id rather than leaving a gap.
            self.next_id -= 1;
            None
        }
    }

    /// Close any open encounter at end of input.
    pub fn flush(&mut self) -> Option<Encounter> {
        self.close()
    }

    /// Has everything you were fighting died?
    ///
    /// The test for whether a kill was *the* kill. Engagement is proven in
    /// either direction — you hit it, or it hit you — because a creature
    /// beating on you that you have not swung at yet is still very much part
    /// of the fight. Anything holding for you is excluded: a charmed mob is on
    /// your side while the charm lasts, and a pet was never an enemy.
    ///
    /// A corpse is required, not merely an absence of live enemies. A fight
    /// whose opponent is a creature your charmed pet is beating on has no
    /// *engaged* enemy at all by this definition, and treating that as a win
    /// would cut every charm fight short at the first lull.
    fn fight_is_won(&self) -> bool {
        let Some(enc) = self.current.as_ref() else {
            return false;
        };
        let mut killed_one = false;
        for (key, s) in &enc.actors {
            if key == "you" || s.is_yours() || self.charmed.contains_key(key) {
                continue;
            }
            // Engaged in *this* fight. Bystanders — the dozen creatures
            // buffing each other across the room, never touched and never
            // touching you — are not what the fight is waiting on.
            if !(s.damaged_by_you || s.fought_you) {
                continue;
            }
            // A creature's pet dies with it, and the log never says so: "A
            // greater mummy pet" simply stops once the mummy is slain. Waiting
            // for its death held one fight open for four minutes and fourteen
            // kills, every later pull folding into it. Its owner's death is
            // the one to wait for.
            if s.summoned && owner_died(enc, &s.name) {
                continue;
            }
            if s.deaths == 0 {
                return false;
            }
            killed_one = true;
        }
        killed_one
    }

    /// Does this line belong to the *next* fight rather than this one?
    ///
    /// A won fight stays open for a few seconds so the corpse can pay out.
    /// That window was also absorbing the next pull: chain-pulling a dungeon,
    /// where the next creature is on you within a second or two of the last
    /// one dying, produced a single encounter that ran for as long as the
    /// player kept pulling — 400 seconds and nine creatures in one Castle of
    /// Mistmoore chain. Nothing showed up in the history until the chain
    /// finally broke, and when it did it was one row containing eight mobs
    /// that had nothing to do with each other.
    ///
    /// So the settle window admits loot and coin, and nothing else. A creature
    /// swinging in it starts a new fight — unless it is already here and still
    /// alive, which is what keeps a charmed pet's own target, and a dying
    /// mob's last damage-shield tick, from splitting anything.
    fn starts_a_new_fight(&self, event: &crate::event::Event) -> bool {
        // (A task step completing mid-fight is the other way a fight ends
        // with something still standing: see `turns_on_a_task`.)
        use crate::event::Event;
        if !self.fight_is_won() {
            return false;
        }
        let Some(enc) = self.current.as_ref() else {
            return false;
        };
        let others: Vec<String> = match event {
            Event::Damage { source, target, .. }
            | Event::Miss { source, target, .. }
            | Event::Avoided { source, target, .. } => {
                vec![source.key(), target.key()]
            }
            Event::Death { victim, .. } => vec![victim.key()],
            // Loot, coin, casts, everything else: the point of the window.
            _ => return false,
        };
        others.iter().any(|k| {
            if k == "you" || self.charmed.contains_key(k) {
                return false;
            }
            if enc.actors.get(k).is_some_and(|s| s.is_yours()) {
                return false;
            }
            // Absent, a corpse, or a bystander only now joining in. A
            // creature of the same name swinging again is a different one,
            // since the log gives no way to tell two of them apart.
            enc.actors
                .get(k)
                .is_none_or(|s| s.deaths > 0 || !(s.damaged_by_you || s.fought_you))
        })
    }

    /// Keep `task_turn` current: open one when a task step completes during a
    /// fight, and drop it once a creature from before it is fought again.
    fn note_task_turn(&mut self, entry: &LogEntry) {
        use crate::event::Event;
        match &entry.event {
            Event::TaskUpdated { .. } => {
                let Some(enc) = self.current.as_ref() else {
                    return;
                };
                let standing: std::collections::HashSet<String> = enc
                    .actors
                    .iter()
                    .filter(|(_, s)| {
                        !s.is_yours() && s.deaths == 0 && (s.damaged_by_you || s.fought_you)
                    })
                    .map(|(k, _)| k.clone())
                    .collect();
                // Nothing left standing: the kill already ends the fight.
                self.task_turn = (!standing.is_empty()).then_some((entry.timestamp, standing));
            }
            Event::Damage { source, target, .. }
            | Event::Miss { source, target, .. }
            | Event::Avoided { source, target, .. } => {
                // The rest of the second the step completed in still belongs
                // to the phase it ended: Scorn's last swing is logged after
                // the task line, in the same second.
                let fought_again = self.task_turn.as_ref().is_some_and(|(at, old)| {
                    entry.timestamp > *at
                        && (old.contains(&source.key()) || old.contains(&target.key()))
                });
                if fought_again {
                    self.task_turn = None;
                }
            }
            _ => {}
        }
    }

    /// Does this line open the next phase of a scripted fight?
    ///
    /// Only after a task step completed mid-fight (`task_turn`), and only for
    /// a creature this fight has not seen, trading blows with one it has: a
    /// party member or a pet already in it is not a new opponent.
    fn turns_on_a_task(&self, event: &crate::event::Event) -> bool {
        use crate::event::Event;
        let (Some(_), Some(enc)) = (&self.task_turn, self.current.as_ref()) else {
            return false;
        };
        let keys = match event {
            Event::Damage { source, target, .. }
            | Event::Miss { source, target, .. }
            | Event::Avoided { source, target, .. } => [source.key(), target.key()],
            _ => return false,
        };
        // A creature only just seen, fighting something already in this
        // fight. Not a tick with no caster named ("an unseen attacker"), and
        // not a corpse's lingering DoT: both trail the phase that just ended.
        let known = |k: &str| k == "you" || enc.actors.contains_key(k);
        let new = |k: &str| {
            !known(k)
                && k != crate::event::UNSEEN_ATTACKER
                && !k.ends_with("'s corpse")
                && !self.charmed.contains_key(k)
                && !self.pet_owners.contains_key(k)
        };
        let [a, b] = &keys;
        (new(a) && known(b)) || (new(b) && known(a))
    }

    /// Has the open fight finished?
    ///
    /// Two deadlines, because "the fight is over" is knowable two ways. When
    /// everything you were fighting is dead the log has *said* so, and all
    /// that is left to wait for is the corpse: [`KILL_SETTLE_SECONDS`], long
    /// enough for the coin and the loot to arrive on the encounter they came
    /// from. Otherwise the fight ended without a kill — the mob fled, you
    /// gated out — and only silence proves it, which takes the full
    /// [`idle_timeout`](Self::with_idle_timeout).
    ///
    /// Deliberately computed rather than latched at the kill: an add that
    /// wades in after the last corpse is an enemy still standing again, and
    /// the window widens back out on its own.
    fn is_stale(&self, now: i64) -> bool {
        if self.current.is_none() {
            return false;
        }
        let quiet = now - self.last_combat;
        if self.fight_is_won() {
            quiet > KILL_SETTLE_SECONDS
        } else {
            quiet > self.idle_timeout
        }
    }

    /// Close a fight that has finished, without waiting for another line.
    ///
    /// `push` can only notice a fight has ended when the next line arrives to
    /// prompt it, which is fine for a log read from a file and useless for one
    /// followed live: stop fighting and stand still and nothing is written, so
    /// the fight stayed open and stayed out of the history for as long as the
    /// player kept quiet. Called on the daemon's tick, which runs whether or
    /// not the log said anything.
    pub fn close_if_idle(&mut self, now: i64) -> Option<Encounter> {
        self.is_stale(now).then(|| self.close()).flatten()
    }
}

/// Fold a proc's casts onto the row its damage landed under.
///
/// A proc is cast by its ranked name and lands by its base one: the buff
/// Spirit of the Puma casts `Puma Maw II`, and the hit reads
/// "for 154 points of prismatic damage by Puma Maw". That produced two rows —
/// eighteen casts and no damage, eighteen hits and no casts — so the output
/// list carried a phantom ability doing nothing, and the real one looked as
/// though it had never been cast.
///
/// Only cast-only rows are folded, and only onto a row that took damage under
/// the base name. Most spells land under the name they were cast with —
/// Envenomed Bolt X does — and folding those would split one ability in two
/// rather than join two into one.
fn fold_proc_casts(st: &mut ActorStats) {
    let folds: Vec<(String, String)> = st
        .by_ability
        .iter()
        .filter(|(_, a)| a.casts > 0 && a.total == 0 && a.hits == 0)
        .filter_map(|(name, _)| {
            let base = crate::spell::base_spell_name(name);
            if base == name.as_str() {
                return None;
            }
            let base = base.to_string();
            st.by_ability
                .get(&base)
                .filter(|t| t.total > 0)
                .map(|_| (name.clone(), base))
        })
        .collect();
    for (ranked, base) in folds {
        let Some(from) = st.by_ability.remove(&ranked) else {
            continue;
        };
        if let Some(to) = st.by_ability.get_mut(&base) {
            to.casts += from.casts;
        }
    }
}

/// Give each healing spell the number of times it was actually cast.
///
/// Casts are counted from the line that begins them, which lands in
/// `by_ability` — the damage breakdown — because nothing at that moment says
/// whether the spell will heal or hurt. The healing breakdown therefore had no
/// cast count at all, and the column showing its landings was read as one: a
/// heal-over-time cast once and ticking twelve times reported twelve casts.
///
/// Matched on the base name, since the log writes the rank on the cast line
/// (`Superior Healing IV`) and the heal line may not.
fn fold_heal_casts(st: &mut ActorStats) {
    if st.healing_by_spell.is_empty() {
        return;
    }
    for (name, heal) in st.healing_by_spell.iter_mut() {
        heal.casts = st
            .by_ability
            .iter()
            .filter(|(cast_name, _)| crate::spell::same_spell(cast_name, name))
            .map(|(_, a)| a.casts)
            .sum();
    }
}

/// Whether the creature a pet is named for has died in this fight.
fn owner_died(enc: &Encounter, pet: &str) -> bool {
    crate::event::pet_owner_in_name(pet)
        .and_then(|owner| enc.actors.get(&owner.to_lowercase()))
        .is_some_and(|o| o.deaths > 0)
}

fn kind_label(k: DamageKind) -> &'static str {
    match k {
        DamageKind::Melee => "melee",
        DamageKind::DirectSpell => "spell",
        DamageKind::DamageOverTime => "dot",
        DamageKind::DamageShield => "damage shield",
    }
}

#[cfg(test)]
mod tests;
