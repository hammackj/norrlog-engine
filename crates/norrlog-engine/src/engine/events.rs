//! What the larger events do, one method each; [`Engine::push_entry`]'s
//! match names them.

use super::*;

impl Engine {
    /// A cast of your own begins.
    pub(super) fn on_own_cast(&mut self, entry: &LogEntry) {
        let Event::CastStart { spell, .. } = &entry.event else {
            return;
        };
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
    }

    /// Something of yours wore off a target.
    pub(super) fn on_wore_off_target(&mut self, entry: &LogEntry) {
        let Event::EffectWoreOffTarget { spell, target, .. } = &entry.event else {
            return;
        };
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

    /// A row of `/who`.
    pub(super) fn on_who_entry(&mut self, entry: &LogEntry) {
        let Event::WhoEntry {
            level,
            classes,
            name,
            race,
            ..
        } = &entry.event
        else {
            return;
        };
        if name.eq_ignore_ascii_case(&self.player) {
            let trio = norrlog_core::class::parse_class_list(classes);
            if !trio.is_empty() {
                self.class_levels
                    .on_who_as(entry.timestamp, *level, race, &trio);
                self.note_level(entry.timestamp, *level);
                // Spell durations scale with the caster's level. A log that
                // never shows a ding would otherwise time every spell at
                // level 1: Turgur's Insects, a tick a level, ran 6 s.
                self.resolver.set_level(*level);
                // The game naming your own loadout beats any inference
                // from spell set names or cast history.
                self.classes.observe_who(entry.timestamp, &trio);
                self.on_class_stated(entry.timestamp);
            }
        }
    }

    /// A rank in `Class Reincarnation: <class>`, Legends' word that the
    /// class was set back to level 1. The game gives one for the race and
    /// each of the three classes reincarnated, which need not be the ones
    /// being played; when one is, so is the character's level, since a
    /// loadout sharing a reset class drops to its level.
    pub(super) fn on_reincarnation(&mut self, at: i64, ability: &str) {
        if self.class_slots < 2 {
            return;
        }
        let Some(class) = ability
            .strip_prefix("Class Reincarnation: ")
            .and_then(norrlog_core::class::parse_class_name)
        else {
            return;
        };
        self.class_levels.on_reincarnation(at, class);
        // Only a trio the game named: a guessed one drops the level of a
        // character who reset some other trio. Unnamed, the next
        // `Welcome to level N!` sets the level instead.
        let declared = self.classes.declared_trio(at, 24 * 3600);
        if declared.is_some_and(|t| t.contains(&class)) {
            self.resolver.set_level(1);
            self.note_level(at, 1);
        }
    }

    /// `Welcome to level N!`
    pub(super) fn on_ding(&mut self, entry: &LogEntry) {
        let Event::LevelUp { level, .. } = &entry.event else {
            return;
        };
        self.resolver.set_level(*level);
        self.note_level(entry.timestamp, *level);
        let trio = self.current_loadout(entry.timestamp);
        self.class_levels
            .on_level_up(entry.timestamp, *level, &trio);
    }

    /// An item looted: kept as the last pickup, so one that arrives just
    /// after its fight closed can still join that fight.
    pub(super) fn on_looted(&mut self, entry: &LogEntry) {
        let Event::Loot {
            item,
            quantity,
            source,
            disposition,
            ..
        } = &entry.event
        else {
            return;
        };
        let (fate, destination, sold) = norrlog_core::encounter::LootFate::split(disposition);
        self.last_loot = Some(norrlog_core::encounter::LootRecord {
            timestamp: entry.timestamp,
            item: item.clone(),
            quantity: *quantity,
            source: source.as_ref().map(|s| s.display(&self.player)),
            sold_for_copper: sold,
            fate,
            destination,
        });
    }

    /// A death, anybody's.
    pub(super) fn on_death(&mut self, entry: &LogEntry) {
        let Event::Death { victim, killer, .. } = &entry.event else {
            return;
        };
        if !victim.is_you() {
            self.on_others.died(&victim.display(&self.player));
        }
        // Your own death strips your buffs. The client logs no fade
        // lines for it, so this is the only chance to notice.
        if victim.is_you() {
            self.resolver.clear_on_death();
        }
        // Everything below is about a creature you killed, so your own
        // death is not it.
        //
        // Credit is by *participation*, not the killing blow. The game
        // attributes the final hit to whoever landed it, which for a
        // charming class is routinely your own charmed pet:
        //   "Lady Vox has been slain by a priest of Nagafen!"
        else {
            let fought_it = self
                .tracker
                .current()
                .and_then(|e| e.actors.get(&victim.key()))
                .is_some_and(|s| s.damaged_by_you);
            if killer.as_ref().is_some_and(|k| k.is_you()) || fought_it {
                let name = victim.display(&self.player);
                self.note_bestiary_kill(entry.timestamp, &name);
                // A Sky island's named is routinely finished by a charmed
                // pet, so it is counted on participation too.
                self.sky.on_kill(entry.timestamp, &name);
                // A raid's lockout, at the tier of the zone it died in.
                self.lockouts
                    .on_kill(entry.timestamp, &name, self.tracker.current_zone());
                // Only raid targets. "Something died" is every other line
                // in the log and would make the alert worthless.
                if norrlog_core::alert::raid_target(&name).is_some() {
                    self.alerts
                        .on_signal(entry.timestamp, Signal::BossKilled { boss: &name });
                }
            }
        }
    }

    /// You entered a zone.
    pub(super) fn on_zone_change(&mut self, entry: &LogEntry) {
        let Event::ZoneChange { zone, .. } = &entry.event else {
            return;
        };
        let place = norrlog_core::zone::Zone::parse(zone).name;
        self.emit(norrlog_api::Event::ZoneChanged {
            zone: (!place.is_empty()).then_some(place),
            raw: zone.clone(),
        });
        // Most buffs do not survive a zone line in practice, but rather
        // than drop them we simply let them expire naturally.
        self.resolver.expire(entry.timestamp);
    }

    /// A line no rule names.
    pub(super) fn on_unparsed(&mut self, entry: &LogEntry) {
        let Event::Unknown = &entry.event else {
            return;
        };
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
}
