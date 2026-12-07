//! What one actor did in a fight, per ability.

use super::*;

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
    pub(super) fn record_hit(&mut self, amount: u64, crit: bool) {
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
pub(super) fn merge_counts(into: &mut HashMap<String, u64>, from: &HashMap<String, u64>) {
    for (k, v) in from {
        *into.entry(k.clone()).or_default() += v;
    }
}

/// Sum one map of ability records into another.
pub(super) fn merge_abilities(
    into: &mut HashMap<String, AbilityStats>,
    from: &HashMap<String, AbilityStats>,
) {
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
