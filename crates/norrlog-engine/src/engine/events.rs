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
        // Drinking an experience potion is logged as casting it.
        if norrlog_core::experience::is_aa_potion(spell) {
            self.exp.on_aa_potion(entry.timestamp);
        }
    }

    /// A line in a chat channel.
    pub(super) fn on_chat_line(&mut self, entry: &LogEntry) {
        let Event::Chat {
            speaker,
            channel,
            message,
            ..
        } = &entry.event
        else {
            return;
        };
        // Quest text arrives as ordinary say-channel chat; other
        // channels are player conversation and would only be noise.
        // Tasks and Sky quests read the same lines through `quests`.
        if channel.eq_ignore_ascii_case("say") || channel.eq_ignore_ascii_case("says") {
            if speaker.is_you() {
                self.npcs.on_your_say(entry.timestamp, message);
            } else {
                self.npcs
                    .on_npc_line(entry.timestamp, &speaker.display(&self.player), message);
            }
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
            ..
        } = &entry.event
        else {
            return;
        };
        // Every row is a person, which `combat` notes.
        if name.eq_ignore_ascii_case(&self.player) {
            let trio = norrlog_core::class::parse_class_list(classes);
            if !trio.is_empty() {
                self.class_levels.on_who(entry.timestamp, *level, &trio);
                // The game naming your own loadout beats any inference
                // from spell set names or cast history.
                self.classes.observe_who(entry.timestamp, &trio);
                self.on_class_stated(entry.timestamp);
                // After the class: a switch empties the level, and
                // this is the line that fills it.
                if *level > 0 {
                    self.exp.on_level_stated(entry.timestamp, *level);
                }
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
            self.exp.on_level_stated(at, 1);
        }
    }

    /// `Welcome to level N!`
    pub(super) fn on_ding(&mut self, entry: &LogEntry) {
        let Event::LevelUp { level, .. } = &entry.event else {
            return;
        };
        // The grants for this level were printed a moment ago, before
        // the line that says which level it is.
        self.file_grants(entry.timestamp, *level);
        self.resolver.set_level(*level);
        let before = self.xp_bar_applies().then(|| self.xp_percent());
        self.exp.on_level_up(entry.timestamp, *level);
        if let Some(before) = before {
            self.xp_ding = Some((entry.timestamp, before));
            // Held at the new level from zero until the gain says
            // how far past the ding it went.
            self.carry_xp_bar(*level, 0.);
        }
        let trio = self.current_loadout(entry.timestamp);
        self.class_levels
            .on_level_up(entry.timestamp, *level, &trio);
    }

    /// An item looted.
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
        // Recorded here as well as inside the encounter, because loot
        // frequently arrives after the fight has closed.
        if is_mote(item) {
            *self.session_motes.entry(item.clone()).or_insert(0) += (*quantity).max(1);
        }

        // What came off a creature's corpse reaches the drop tables
        // through `combat`.
        let (fate, destination, sold) = norrlog_core::encounter::LootFate::split(disposition);
        let record = norrlog_core::encounter::LootRecord {
            timestamp: entry.timestamp,
            item: item.clone(),
            quantity: *quantity,
            source: source.as_ref().map(|s| s.display(&self.player)),
            sold_for_copper: sold,
            fate,
            destination,
        };
        if let Some(c) = record.sold_for_copper {
            self.coin_from_sales += c;
        }
        let pickup = norrlog_api::Pickup {
            item: record.item.trim().to_string(),
            at: record.timestamp,
            count: record.quantity,
            source: record.source.clone(),
            held: matches!(
                record.fate,
                norrlog_core::encounter::LootFate::Kept | norrlog_core::encounter::LootFate::Stored
            ),
            zone: self.zone_at(record.timestamp),
        };
        self.all_loot.push(record);
        self.emit(norrlog_api::Event::Pickup(pickup));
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
        // death is not it. Without this guard the credit check passed
        // on your death — a damage shield or thorns is enough to mark
        // you as damaged by you — and you were recorded as a creature
        // you had killed. That reached npc_kills and the bestiary, and
        // worst, experience attribution, where a death was counted as
        // a kill.
        //
        // Found by comparing CombatCollector against history.db over
        // the reference log: 580 creatures matched, plus one row for
        // the player. The collector has the check in an else already.
        else {
            // Credit is by *participation*, not the killing blow. The game
            // attributes the final hit to whoever landed it, which for a
            // charming class is routinely your own charmed pet:
            //   "Innoruuk, the Prince of Hate has been slain by Innoruuk`s Chosen!"
            //   "Lady Vox has been slain by a priest of Nagafen!"
            // Requiring your own killing blow silently discarded those
            // kills from both experience attribution and boss lockouts.
            //
            // And participation is itself only a proxy: the game pays
            // experience on kills you never touched when a groupmate,
            // mercenary or pet finished them, and says so on the line
            // before. So a fresh, unclaimed experience line credits
            // the death too. Within a second, because coin and the
            // corpse's last words can land between the two.
            let paid = self.xp_unclaimed.take().is_some_and(|at| {
                (0..=norrlog_core::feed::PAID_WITHIN).contains(&(entry.timestamp - at))
            });
            // Tasks and Sky quests take the same verdict through
            // `quests`, which reads it from the context.
            self.paid_death = paid;
            let fought_it = paid
                || self
                    .tracker
                    .current()
                    .and_then(|e| e.actors.get(&victim.key()))
                    .is_some_and(|s| s.damaged_by_you);
            if killer.as_ref().is_some_and(|k| k.is_you()) || fought_it {
                let name = victim.display(&self.player);
                self.exp.on_kill(entry.timestamp, &name);
                // The drop tables' denominator and the bestiary's
                // health floor follow from the same verdict in
                // `combat`.
                // Difficulty comes from the zone, so use the zone we were
                // in when it died, not wherever we ended up later.
                let was_raid_target =
                    self.lockouts
                        .on_kill(entry.timestamp, &name, self.tracker.current_zone());
                // Only raid targets. "Something died" is every other line
                // in the log and would make the alert worthless.
                if was_raid_target {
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
        // The zone as the client wrote it, for the record's
        // collectors; see the field. Set before they are dispatched
        // below, because the line announces an arrival that has
        // already happened.
        self.feed_zone = Some(zone.clone());
        // Where you are, remembered with its arrival time, so a pickup
        // can be placed later without a fight having been open.
        let place = norrlog_core::zone::Zone::parse(zone).name;
        self.emit(norrlog_api::Event::ZoneChanged {
            zone: (!place.is_empty()).then(|| place.clone()),
            raw: zone.clone(),
        });
        if self.zone_log.last().map(|(_, _, l)| l.as_str()) != Some(zone.as_str()) {
            self.zone_log.push((entry.timestamp, place, zone.clone()));
        }
        // Most buffs do not survive a zone line in practice, but rather
        // than drop them we simply let them expire naturally.
        self.resolver.expire(entry.timestamp);
        self.exp.on_zone(entry.timestamp, zone);
        self.npcs.on_zone(zone);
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
