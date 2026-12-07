//! From a matched rule to its event, by kind of line. [`Parser::parse_body`]
//! routes each rule to one of these.

use super::*;

impl Parser {
    /// The event for a combat rule: damage, misses, heals, deaths, resists, stuns and what lands on or wears off a target.
    pub(super) fn combat_event(&self, id: RuleId, c: &Caps) -> Event {
        match id {
            RuleId::SpellDamage
            | RuleId::DotTickYours
            | RuleId::DotTickOther
            | RuleId::DotTickUnattributed
            | RuleId::DamageShieldYours
            | RuleId::DamageShieldOther
            | RuleId::NonMeleeGeneric => self.spell_damage_event(id, c),
            RuleId::MeleeYou
            | RuleId::MeleeOther
            | RuleId::MissYou
            | RuleId::MissOther
            | RuleId::AbsorbBlow
            | RuleId::AbsorbThorns
            | RuleId::Avoided
            | RuleId::AvoidedByYou => self.melee_event(id, c),
            RuleId::HealSelf
            | RuleId::HealOther
            | RuleId::SlainByYou
            | RuleId::SlainByOther
            | RuleId::YouWereSlain => self.heal_or_death_event(id, c),
            RuleId::ResistedYours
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
            | RuleId::ItemProc => self.effect_event(id, c),
            _ => unreachable!("{id:?} is not a combat rule"),
        }
    }

    /// Damage from spells, damage over time and damage shields.
    fn spell_damage_event(&self, id: RuleId, c: &Caps) -> Event {
        match id {
            RuleId::SpellDamage => Event::Damage {
                source: self.actor(c.g("src").unwrap_or_default()),
                target: self.actor(c.g("tgt").unwrap_or_default()),
                amount: c.num("amt"),
                kind: DamageKind::DirectSpell,
                ability: c.g("spell").map(str::to_string),
                damage_type: c.g("dtype").map(str::to_string),
                flags: Flags::parse(c.g("flags")),
            },
            RuleId::DotTickYours => Event::Damage {
                source: Actor::You,
                target: self.actor(c.g("tgt").unwrap_or_default()),
                amount: c.num("amt"),
                kind: DamageKind::DamageOverTime,
                ability: c.g("spell").map(str::to_string),
                damage_type: None,
                flags: Flags::parse(c.g("flags")),
            },
            RuleId::DotTickOther => Event::Damage {
                source: self.actor(c.g("src").unwrap_or_default()),
                target: self.actor(c.g("tgt").unwrap_or_default()),
                amount: c.num("amt"),
                kind: DamageKind::DamageOverTime,
                ability: c.g("spell").map(str::to_string),
                damage_type: None,
                flags: Flags::parse(c.g("flags")),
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
                target: self.actor(c.g("tgt").unwrap_or_default()),
                amount: c.num("amt"),
                kind: DamageKind::DamageOverTime,
                ability: c.g("spell").map(str::to_string),
                damage_type: None,
                flags: Flags::parse(c.g("flags")),
            },
            RuleId::DamageShieldYours => Event::Damage {
                source: Actor::You,
                target: self.actor(c.g("tgt").unwrap_or_default()),
                amount: c.num("amt"),
                kind: DamageKind::DamageShield,
                ability: c.g("medium").map(str::to_string),
                damage_type: Some("non-melee".into()),
                flags: Flags::default(),
            },
            RuleId::DamageShieldOther => Event::Damage {
                source: self.actor(c.g("src").unwrap_or_default()),
                target: self.actor(c.g("tgt").unwrap_or_default()),
                amount: c.num("amt"),
                kind: DamageKind::DamageShield,
                ability: c.g("medium").map(str::to_string),
                damage_type: Some("non-melee".into()),
                flags: Flags::default(),
            },
            RuleId::NonMeleeGeneric => {
                let target = self.actor(c.g("tgt").unwrap_or_default());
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
                    amount: c.num("amt"),
                    kind: DamageKind::DirectSpell,
                    ability: None,
                    damage_type: Some("non-melee".into()),
                    flags: Flags::default(),
                }
            }
            _ => unreachable!("{id:?} is not a spell damage rule"),
        }
    }

    /// Melee: hits, misses, absorbed blows and avoided swings.
    fn melee_event(&self, id: RuleId, c: &Caps) -> Event {
        match id {
            RuleId::MeleeYou => Event::Damage {
                source: Actor::You,
                target: self.actor(c.g("tgt").unwrap_or_default()),
                amount: c.num("amt"),
                kind: DamageKind::Melee,
                ability: c.g("verb").map(str::to_string),
                damage_type: None,
                flags: Flags::parse(c.g("flags")),
            },
            RuleId::MeleeOther => Event::Damage {
                source: self.actor(c.g("src").unwrap_or_default()),
                target: self.actor(c.g("tgt").unwrap_or_default()),
                amount: c.num("amt"),
                kind: DamageKind::Melee,
                ability: c.g("verb").map(str::to_string),
                damage_type: None,
                flags: Flags::parse(c.g("flags")),
            },
            RuleId::MissYou => Event::Miss {
                source: Actor::You,
                target: self.actor(c.g("tgt").unwrap_or_default()),
                ability: c.g("verb").map(str::to_string),
                flags: Flags::parse(c.g("flags")),
            },
            RuleId::MissOther => Event::Miss {
                source: self.actor(c.g("src").unwrap_or_default()),
                target: self.actor(c.g("tgt").unwrap_or_default()),
                ability: c.g("verb").map(str::to_string),
                flags: Flags::parse(c.g("flags")),
            },
            RuleId::AbsorbBlow | RuleId::AbsorbThorns => Event::Absorbed {
                source: self.actor(c.g("src").unwrap_or_default()),
                target: self.actor(c.g("tgt").unwrap_or_default()),
            },
            RuleId::Avoided => Event::Avoided {
                source: self.actor(c.g("src").unwrap_or_default()),
                target: self.actor(c.g("tgt").unwrap_or_default()),
                how: normalise_avoidance(c.g("how").unwrap_or_default()),
                flags: Flags::parse(c.g("flags")),
            },
            RuleId::AvoidedByYou => Event::Avoided {
                source: Actor::You,
                target: self.actor(c.g("tgt").unwrap_or_default()),
                how: normalise_avoidance(c.g("how").unwrap_or_default()),
                flags: Flags::parse(c.g("flags")),
            },
            _ => unreachable!("{id:?} is not a melee rule"),
        }
    }

    /// Heals and deaths.
    fn heal_or_death_event(&self, id: RuleId, c: &Caps) -> Event {
        match id {
            RuleId::HealSelf => {
                let src = self.actor(c.g("src").unwrap_or_default());
                Event::Heal {
                    target: src.clone(),
                    source: src,
                    amount: c.num("amt"),
                    attempted: c.g("full").and_then(|s| s.parse().ok()),
                    spell: c.g("spell").map(str::to_string),
                    over_time: c.g("hot").is_some(),
                    flags: Flags::parse(c.g("flags")),
                }
            }
            RuleId::HealOther => Event::Heal {
                source: self.actor(c.g("src").unwrap_or_default()),
                target: self.actor(c.g("tgt").unwrap_or_default()),
                amount: c.num("amt"),
                attempted: c.g("full").and_then(|s| s.parse().ok()),
                spell: c.g("spell").map(str::to_string),
                over_time: c.g("hot").is_some(),
                flags: Flags::parse(c.g("flags")),
            },
            RuleId::SlainByYou => Event::Death {
                victim: self.actor(c.g("victim").unwrap_or_default()),
                killer: Some(Actor::You),
            },
            RuleId::SlainByOther => Event::Death {
                victim: self.actor(c.g("victim").unwrap_or_default()),
                killer: Some(self.actor(c.g("killer").unwrap_or_default())),
            },
            RuleId::YouWereSlain => Event::Death {
                victim: Actor::You,
                killer: Some(self.actor(c.g("killer").unwrap_or_default())),
            },
            _ => unreachable!("{id:?} is not a heal or death rule"),
        }
    }

    /// Resists, stuns, pet orders and what lands on or wears off a target.
    fn effect_event(&self, id: RuleId, c: &Caps) -> Event {
        match id {
            RuleId::ResistedYours => Event::Resisted {
                target: self.actor(c.g("tgt").unwrap_or_default()),
                spell: c.g("spell").unwrap_or_default().to_string(),
            },
            RuleId::ResistedGeneric => Event::Resisted {
                target: Actor::Named("your target".into()),
                spell: c.g("spell").unwrap_or_default().to_string(),
            },
            RuleId::ResistedOthers => Event::ResistedOther {
                target: self.actor(c.g("tgt").unwrap_or_default()),
                caster: self.actor(c.g("src").unwrap_or_default()),
                spell: c.g("spell").unwrap_or_default().to_string(),
            },
            RuleId::ResistedByYou => Event::Resisted {
                target: Actor::You,
                spell: c.g("spell").unwrap_or_default().to_string(),
            },
            RuleId::Stunned => Event::Stunned,
            RuleId::StunEnded => Event::StunEnded,
            RuleId::StunAvoided => Event::StunAvoided,
            RuleId::PetAttack => Event::PetAttack {
                pet: self.actor(c.g("pet").unwrap_or_default()),
                target: self.actor(c.g("target").unwrap_or_default()),
            },
            RuleId::PetLeader => Event::PetLeader {
                pet: self.actor(c.g("pet").unwrap_or_default()),
                leader: self.actor(c.g("leader").unwrap_or_default()),
            },
            RuleId::CharmImmune => Event::CharmImmune,
            RuleId::TargetUnaffected => Event::TargetUnaffected,
            RuleId::EffectLandedOnTarget => Event::EffectLandedOnTarget {
                target: self.actor(c.g("target").unwrap_or_default()),
                text: format!("{}.", c.g("text").unwrap_or_default()),
            },
            RuleId::EffectWoreOffTarget => Event::EffectWoreOffTarget {
                spell: c.g("spell").unwrap_or_default().to_string(),
                target: self.actor(c.g("target").unwrap_or_default()),
            },
            RuleId::PetEffectWoreOff => Event::EffectWoreOffTarget {
                spell: c.g("spell").unwrap_or_default().to_string(),
                target: Actor::Named("your pet".into()),
            },
            RuleId::ItemProc => Event::ItemProc {
                item: c.g("item").unwrap_or_default().to_string(),
                effect: c.g("effect").unwrap_or_default().to_string(),
            },
            _ => unreachable!("{id:?} is not an effect rule"),
        }
    }

    /// The event for a loot rule: loot, coin, merchants and trades.
    pub(super) fn loot_event(&self, id: RuleId, c: &Caps) -> Event {
        match id {
            RuleId::LootLeft => Event::LootLeft {
                item: c.g("item").unwrap_or_default().to_string(),
                quantity: c.count_or("qty", 1),
                source: c.g("corpse").map(|c| self.actor(c)),
            },
            RuleId::LootMarked | RuleId::LootPlain => Event::Loot {
                item: c.g("item").unwrap_or_default().to_string(),
                quantity: c.count_or("qty", 1),
                source: c.g("corpse").map(|c| self.actor(c)),
                disposition: LootDisposition::Kept,
            },
            RuleId::LootSold => Event::Loot {
                item: c.g("item").unwrap_or_default().to_string(),
                quantity: c.count_or("qty", 1),
                source: c.g("corpse").map(|c| self.actor(c)),
                disposition: LootDisposition::Sold(Coin::parse(c.g("coin").unwrap_or_default())),
            },
            RuleId::LootStored => Event::Loot {
                item: c.g("item").unwrap_or_default().to_string(),
                quantity: c.count_or("qty", 1),
                source: c.g("corpse").map(|c| self.actor(c)),
                disposition: LootDisposition::Stored {
                    destination: c.g("dest").unwrap_or_default().to_string(),
                },
            },
            RuleId::LootTransmute => Event::Loot {
                item: c.g("item").unwrap_or_default().to_string(),
                quantity: c.count_or("qty", 1),
                source: c.g("corpse").map(|c| self.actor(c)),
                disposition: LootDisposition::Transmuted {
                    into: c.g("into").unwrap_or_default().to_string(),
                },
            },
            RuleId::CoinFromCorpse | RuleId::CoinSplit => Event::CoinLoot {
                coin: Coin::parse(c.g("coin").unwrap_or_default()),
            },
            RuleId::MerchantSale => Event::MerchantSale {
                coin: Coin::parse(c.g("coin").unwrap_or_default()),
                item: c.g("item").unwrap_or_default().to_string(),
            },
            RuleId::OthersLooted => Event::OthersLooted {
                looter: self.actor(c.g("who").unwrap_or_default()),
                item: c.g("item").unwrap_or_default().to_string(),
            },
            RuleId::MerchantQuotePer | RuleId::MerchantQuoteOne => Event::ItemQuoted {
                item: c.g("item").unwrap_or_default().to_string(),
                merchant: c.g("merchant").unwrap_or_default().to_string(),
                coin: Coin::parse(c.g("coin").unwrap_or_default()),
            },
            RuleId::ItemPurchased => Event::ItemPurchased {
                item: c.g("item").unwrap_or_default().to_string(),
                quantity: c.num("qty"),
                merchant: c.g("merchant").unwrap_or_default().to_string(),
                coin: Coin::parse(c.g("coin").unwrap_or_default()),
            },
            RuleId::TradeOffer => Event::TradeOffer {
                quantity: c.num("qty"),
                item: c.g("item").unwrap_or_default().to_string(),
                npc: c.g("npc").unwrap_or_default().to_string(),
            },
            RuleId::TradeComplete => Event::TradeComplete {
                npc: c.g("npc").unwrap_or_default().to_string(),
            },
            _ => unreachable!("{id:?} is not a loot rule"),
        }
    }

    /// The event for a casting rule: casts, songs, fizzles and interruptions, the spellbook, activated abilities, cooldowns and stances.
    pub(super) fn casting_event(&self, id: RuleId, c: &Caps, body: &str) -> Event {
        match id {
            RuleId::CastStartYou => Event::CastStart {
                source: Actor::You,
                spell: c.g("spell").unwrap_or_default().to_string(),
                singing: false,
            },
            RuleId::SingStartYou => Event::CastStart {
                source: Actor::You,
                spell: c.g("spell").unwrap_or_default().to_string(),
                singing: true,
            },
            RuleId::CastStartOther => Event::CastStart {
                source: self.actor(c.g("src").unwrap_or_default()),
                spell: c.g("spell").unwrap_or_default().to_string(),
                singing: body.contains(" begins singing "),
            },
            RuleId::MelodyInterrupted | RuleId::SpellInterrupted => {
                Event::CastInterrupted { source: Actor::You }
            }
            RuleId::Activated => Event::Activated {
                source: self.actor(c.g("who").unwrap_or_default()),
                ability: c.g("ability").unwrap_or_default().to_string(),
            },
            RuleId::YouActivated => Event::Activated {
                source: Actor::You,
                ability: c.g("ability").unwrap_or_default().to_string(),
            },
            RuleId::SpellSetLoaded => Event::SpellSetLoaded {
                name: c.g("name").unwrap_or_default().to_string(),
            },
            RuleId::SongFizzle | RuleId::SpellFizzle | RuleId::SpellInterruptedNamed => {
                Event::CastInterrupted { source: Actor::You }
            }
            RuleId::SpellInterruptedOther => Event::CastInterrupted {
                source: self.actor(c.g("src").unwrap_or_default()),
            },
            // Resuming is the opposite of interrupting, and the model has
            // no word for it. Reported as a start of the same cast, which
            // is what it is: the creature is casting again from here.
            RuleId::CastResumedOther => Event::CastStart {
                source: self.actor(c.g("src").unwrap_or_default()),
                spell: String::new(),
                singing: false,
            },
            RuleId::SpellMemorized => Event::SpellbookChange {
                spell: c.g("spell").unwrap_or_default().to_string(),
                change: SpellbookChangeKind::Memorized,
            },
            RuleId::StanceChanged => Event::StanceChanged {
                stance: c.g("stance").unwrap_or_default().to_string(),
            },
            RuleId::SpellForgotten => Event::SpellbookChange {
                spell: c.g("spell").unwrap_or_default().to_string(),
                change: SpellbookChangeKind::Forgotten,
            },
            RuleId::SpellGranted => Event::SpellbookChange {
                spell: c.g("spell").unwrap_or_default().to_string(),
                change: SpellbookChangeKind::Granted,
            },
            RuleId::AbilityCooldown => Event::AbilityCooldown {
                ability: c.g("ability").unwrap_or_default().to_string(),
                remaining: c.secs(&[("h", 3_600), ("m", 60), ("s", 1)]),
            },
            _ => unreachable!("{id:?} is not a casting rule"),
        }
    }

    /// The event for a character rule: experience, levels, AAs, skills and `/who`.
    pub(super) fn character_event(&self, id: RuleId, c: &Caps) -> Event {
        match id {
            RuleId::Experience => Event::Experience {
                percent: c.percent_or("pct", 0.0),
                bonus: c.g("bonus").is_some(),
            },
            RuleId::WhoAnonymous => Event::WhoEntry {
                level: 0,
                classes: String::new(),
                title: String::new(),
                name: c.g("name").unwrap_or_default().to_string(),
                race: String::new(),
                guild: c.g("guild").unwrap_or_default().to_string(),
                zone: c.g("zone").unwrap_or_default().to_string(),
            },
            RuleId::WhoEntry => Event::WhoEntry {
                level: c.num32("level"),
                // Legends' abbreviations, else EverQuest's class: inside
                // the brackets after a title past 50, the whole of it below.
                classes: c
                    .g("classes")
                    .or_else(|| c.g("class"))
                    .or_else(|| c.g("plain"))
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                title: c.g("title").unwrap_or_default().trim().to_string(),
                name: c.g("name").unwrap_or_default().to_string(),
                race: c.g("race").unwrap_or_default().to_string(),
                guild: c.g("guild").unwrap_or_default().to_string(),
                zone: c.g("zone").unwrap_or_default().trim().to_string(),
            },
            RuleId::LevelUp => Event::LevelUp {
                level: c.num32("level"),
            },
            RuleId::AbilityPointsGained => Event::AbilityPointsGained {
                // The "an ability point" wording carries no number.
                points: if c.g("points").is_some() {
                    c.num32("points")
                } else {
                    1
                },
                unspent: c.num32("unspent"),
            },
            RuleId::AbilityFirstRank => Event::AbilityPointsSpent {
                ability: c.g("ability").unwrap_or_default().to_string(),
                rank: 1,
                cost: c.num32("cost"),
            },
            RuleId::AbilityPointsSpent => Event::AbilityPointsSpent {
                ability: c.g("ability").unwrap_or_default().to_string(),
                rank: c.num32("rank"),
                cost: c.num32("cost"),
            },
            RuleId::AbilityListEntry => Event::AbilityListEntry {
                id: c.num32("id"),
                ability: c.g("ability").unwrap_or_default().to_string(),
            },
            RuleId::AbilityListDescription => Event::AbilityListDescription {
                text: c.g("text").unwrap_or_default().to_string(),
            },
            RuleId::AbilityListCost => Event::AbilityListCost {
                cost: c.num32("cost"),
            },
            RuleId::SkillUp => Event::SkillUp {
                skill: c.g("skill").unwrap_or_default().to_string(),
                value: c.num32("value"),
            },
            RuleId::SkillTrained => Event::SkillTrained {
                trainer: c.g("trainer").unwrap_or_default().to_string(),
                skill: c.g("skill").unwrap_or_default().to_string(),
            },
            _ => unreachable!("{id:?} is not a character rule"),
        }
    }

    /// The event for a progress rule: tasks, lockouts, achievements, crafting and forage.
    pub(super) fn progress_event(&self, id: RuleId, c: &Caps) -> Event {
        match id {
            RuleId::TaskAssigned => Event::TaskAssigned {
                task: c.g("task").unwrap_or_default().to_string(),
            },
            RuleId::ReplayTimerSet | RuleId::ReplayTimerLeft => Event::ReplayTimer {
                task: c.g("task").unwrap_or_default().to_string(),
                remaining: i64::try_from(c.secs(&[
                    ("d", 86_400),
                    ("h", 3_600),
                    ("m", 60),
                    ("s", 1),
                ]))
                .unwrap_or_else(|_| {
                    c.bad.set(true);
                    0
                }),
                set: id == RuleId::ReplayTimerSet,
            },
            RuleId::ItemGranted => Event::ItemGranted {
                item: c.g("item").unwrap_or_default().trim().to_string(),
            },
            RuleId::TaskUpdated => Event::TaskUpdated {
                task: c.g("task").unwrap_or_default().to_string(),
            },
            RuleId::AchievementEarned => Event::AchievementEarned {
                name: c.g("name").unwrap_or_default().trim().to_string(),
            },
            RuleId::CraftSuccess => Event::Craft {
                item: c.g("item").unwrap_or_default().to_string(),
                success: true,
            },
            RuleId::CraftFailure => Event::Craft {
                item: c.g("item").unwrap_or_default().to_string(),
                success: false,
            },
            RuleId::ForageSuccess => Event::Forage {
                item: Some(c.g("item").unwrap_or_default().trim().to_string()),
            },
            RuleId::ForageFailure => Event::Forage { item: None },
            RuleId::ComponentConsumed => Event::ComponentConsumed {
                item: c.g("item").unwrap_or_default().to_string(),
                quantity: c.num("qty"),
                remaining: c.num("left"),
            },
            RuleId::RecipeLearned => Event::RecipeLearned {
                recipe: c.g("recipe").unwrap_or_default().to_string(),
            },
            _ => unreachable!("{id:?} is not a progress rule"),
        }
    }

    /// The event for a world rule: zones, considers, targets, faction, chat, groups, emotes and system lines.
    pub(super) fn world_event(&self, id: RuleId, c: &Caps, body: &str) -> Event {
        match id {
            RuleId::ZoneEntered => Event::ZoneChange {
                zone: c.g("zone").unwrap_or_default().to_string(),
            },
            RuleId::Consider => Event::Consider {
                name: c.g("name").unwrap_or_default().trim().to_string(),
                level: c.num32("level"),
                rare: c.g("rare").is_some(),
                attitude: c.g("attitude").unwrap_or_default().to_string(),
                difficulty: c.g("difficulty").unwrap_or_default().trim().to_string(),
            },
            RuleId::ConsiderArmy => Event::ConsiderArmy,
            RuleId::CorpseDecayed => Event::CorpseDecayed {
                npc: self.actor(c.g("npc").unwrap_or_default()),
            },
            RuleId::Targeted => Event::Targeted {
                name: self.actor(c.g("name").unwrap_or_default()),
                kind: c.g("kind").unwrap_or_default().to_string(),
            },
            RuleId::ServerVictory => Event::ServerVictory {
                target: c.g("target").unwrap_or_default().to_string(),
                credited: c.g("who").unwrap_or_default().to_string(),
            },
            RuleId::Location => Event::Location {
                x: c.coord("x"),
                y: c.coord("y"),
                z: c.coord("z"),
            },
            RuleId::FactionAdjusted => Event::Faction {
                faction: c.g("faction").unwrap_or_default().to_string(),
                adjustment: c.g("adj").and_then(|s| s.parse().ok()),
            },
            RuleId::FactionCapped => Event::Faction {
                faction: c.g("faction").unwrap_or_default().to_string(),
                adjustment: None,
            },
            RuleId::ChatChannel => Event::Chat {
                speaker: self.actor(c.g("src").unwrap_or_default()),
                channel: c.g("chan").unwrap_or_default().to_string(),
                message: c.g("msg").unwrap_or_default().to_string(),
            },
            RuleId::ChatTellYou => Event::Tell {
                from: self.actor(c.g("src").unwrap_or_default()),
                to: Actor::You,
                message: c.g("msg").unwrap_or_default().to_string(),
            },
            // "told you" is the client voicing an NPC or a pet; a
            // player's tell is "tells you". Read as a tell, the lines no
            // earlier rule claims put 5,274 NPC remarks into the Tells
            // tab on one Legends log. Chat on a channel of its own, which
            // quest and NPC tracking (say only) leave alone. The eqparser
            // fork has it as a tell.
            RuleId::ChatToldYou => Event::Chat {
                speaker: self.actor(c.g("src").unwrap_or_default()),
                channel: "told you".to_string(),
                message: c.g("msg").unwrap_or_default().to_string(),
            },
            RuleId::ChatTellByYou => Event::Tell {
                from: Actor::You,
                to: self.actor(c.g("tgt").unwrap_or_default()),
                message: c.g("msg").unwrap_or_default().to_string(),
            },
            RuleId::ChatSays => Event::Chat {
                speaker: self.actor(c.g("src").unwrap_or_default()),
                channel: c.g("verb").unwrap_or("says").to_string(),
                message: c.g("msg").unwrap_or_default().to_string(),
            },
            RuleId::GroupJoined => Event::GroupChange {
                who: self.actor(c.g("who").unwrap_or_default()),
                joined: true,
            },
            RuleId::GroupLeft => Event::GroupChange {
                who: self.actor(c.g("who").unwrap_or_default()),
                joined: false,
            },
            RuleId::ChannelRoster => Event::ChannelRoster {
                channels: c
                    .g("list")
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
            RuleId::LoggedOn => Event::LoggedOn,
            RuleId::EmoteWince => Event::Emote {
                actor: self.actor(c.g("actor").unwrap_or_default()),
                text: "winces".to_string(),
            },
            RuleId::EmoteGeneric => Event::Emote {
                actor: self.actor(c.g("actor").unwrap_or_default()),
                text: c.g("text").unwrap_or_default().to_string(),
            },
            RuleId::ZoneRuleNotice | RuleId::SystemAutoAttack | RuleId::SystemMessage => {
                Event::System {
                    text: body.to_string(),
                }
            }
            _ => unreachable!("{id:?} is not a world rule"),
        }
    }
}

/// A rule's captures, read as the event builders need them. A capture the
/// rule leaves out is 0; one that is there but is not a number up to
/// [`MAX_AMOUNT`] marks the whole match `bad`, and a bad match is dropped
/// as though the rule had not matched: the line falls to the next rule and
/// in the end to `Unknown`, never into a tracker as a wrong 0 or a wrapped
/// value.
pub(super) struct Caps<'a> {
    pub(super) caps: regex::Captures<'a>,
    pub(super) bad: std::cell::Cell<bool>,
}

impl Caps<'_> {
    fn g(&self, n: &str) -> Option<&str> {
        self.caps.name(n).map(|m| m.as_str())
    }

    fn num(&self, n: &str) -> u64 {
        match self.g(n) {
            None => 0,
            Some(s) => match s.trim().parse::<u64>() {
                Ok(v) if v <= MAX_AMOUNT => v,
                _ => {
                    self.bad.set(true);
                    0
                }
            },
        }
    }

    /// A count the line may leave out: `absent` when the capture did not
    /// take part, and checked as [`Self::num`] is when it did. A number that
    /// is there but unusable marks the line bad rather than reading as
    /// `absent`.
    fn count_or(&self, n: &str, absent: u64) -> u64 {
        match self.g(n) {
            None => absent,
            Some(_) => self.num(n),
        }
    }

    /// A coordinate: a finite decimal, or the line is bad. The rule's
    /// `[\d.]+` admits "1.2.3" and a run of digits too long for an `f64`,
    /// and reading either as 0.0 would put you at the origin.
    fn coord(&self, n: &str) -> f64 {
        match self
            .g(n)
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
        {
            Some(v) => v,
            None => {
                self.bad.set(true);
                0.0
            }
        }
    }

    /// A percentage the line may leave out: `absent` when the capture did
    /// not take part, else a finite decimal or the line is bad. The rule's
    /// `[\d.]+` admits "1.2.3" and a run of digits too long for an `f64`;
    /// reading the first as 0 would make a gain out of a garbled line, and
    /// the second would put infinity into the totals.
    fn percent_or(&self, n: &str, absent: f64) -> f64 {
        match self.g(n) {
            None => absent,
            Some(_) => self.coord(n),
        }
    }

    fn num32(&self, n: &str) -> u32 {
        u32::try_from(self.num(n)).unwrap_or_else(|_| {
            self.bad.set(true);
            0
        })
    }

    /// Seconds from `(capture, seconds per unit)` parts, checked.
    fn secs(&self, parts: &[(&str, u64)]) -> u64 {
        parts
            .iter()
            .try_fold(0u64, |acc, &(n, unit)| {
                self.num(n)
                    .checked_mul(unit)
                    .and_then(|v| acc.checked_add(v))
            })
            .unwrap_or_else(|| {
                self.bad.set(true);
                0
            })
    }
}
