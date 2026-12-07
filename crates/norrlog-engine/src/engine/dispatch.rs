//! Event dispatch: what each parsed line does to the engine's state.

use super::*;

impl Engine {
    pub(super) fn push_entry(&mut self, entry: LogEntry) {
        // The gap the record's collectors are given, taken before the session
        // logic below moves `last_timestamp` on. `None` on the very first
        // entry, as a feed reports it: there is nothing for it to be a gap
        // from.
        let record_gap = (self.last_timestamp > 0).then(|| entry.timestamp - self.last_timestamp);
        // A session starts at a logon, which the client states outright; see
        // the `LoggedOn` arm below. Until one has been seen the log may have
        // begun mid-session, so fall back to inferring a boundary from a long
        // silence.
        // A logon line starts its own session in the `LoggedOn` arm; one
        // that is also the first line, or follows a silence, must not start
        // two.
        if !self.seen_logon && !matches!(entry.event, Event::LoggedOn) {
            let long_gap = self.last_timestamp > 0
                && entry.timestamp - self.last_timestamp > SESSION_GAP_SECONDS;
            if long_gap || self.sessions == 0 {
                self.begin_session(entry.timestamp);
            }
        }
        // Time played. A gap longer than the threshold is the game being
        // shut (or left idle), so it is not.
        if self.last_timestamp > 0 {
            let gap = entry.timestamp - self.last_timestamp;
            if gap > 0 && gap <= SESSION_GAP_SECONDS {
                self.played_seconds += gap;
            }
        }
        self.last_timestamp = entry.timestamp;
        // Keep the log/system clock relationship current while following live;
        // see `calibrate_clock` for why once-at-startup is not enough.
        if self.live {
            self.calibrate_clock();
        }

        // Grants waiting for an explanation that is not coming.
        //
        // A grant is followed by its `Welcome to level N!` in the same second.
        // Once the clock has moved past that, no level-up is going to claim
        // them and they are filed as what they are: spells handed over
        // without a level being gained, which is what a change of invocation
        // does -- 24 at once, every spell the new classes already qualify for.
        if entry.timestamp
            > self
                .pending_grants
                .first()
                .map_or(i64::MAX, |g| g.0 + GRANT_WINDOW)
        {
            self.file_grants(entry.timestamp, 0);
        }

        // A `/alt list` dump has no end marker; it simply stops and ordinary
        // lines resume. Any non-dump line therefore closes the run so its
        // ranks can be merged.
        if !matches!(
            entry.event,
            Event::AbilityListEntry { .. }
                | Event::AbilityListDescription { .. }
                | Event::AbilityListCost { .. }
        ) {
            self.aa.on_other();
        }

        self.roster.observe(&entry.event);
        self.observe_cooldowns(&entry);

        // Someone else's cast, or a heal naming its spell, says which of the
        // spells sharing a landing message is the one that just landed.
        match &entry.event {
            Event::CastStart { source, spell, .. } if !source.is_you() => {
                self.resolver.note_cast_by_other(entry.timestamp, spell);
                self.externals
                    .on_cast(entry.timestamp, &source.display(&self.player), spell);
                // A creature's announced cast reaches the bestiary through
                // `combat`.
            }
            Event::Heal {
                spell: Some(spell), ..
            } => self.resolver.note_cast_by_other(entry.timestamp, spell),
            // "Xeker activates Thief's Sight Rk. III." names what lands next,
            // which shares its text with your own Thief's Vision.
            Event::Activated { source, ability } if !source.is_you() => {
                self.resolver.note_cast_by_other(entry.timestamp, ability)
            }
            _ => {}
        }

        // A tick of your own heal over time or dot: still running on them.
        match &entry.event {
            Event::Heal {
                source,
                target,
                spell: Some(spell),
                over_time: true,
                ..
            } if source.is_you() && !target.is_you() => {
                let who = target.display(&self.player);
                self.on_others.ticked(entry.timestamp, spell, &who, "heal");
            }
            Event::Damage {
                source,
                target,
                kind: norrlog_core::event::DamageKind::DamageOverTime,
                ability: Some(spell),
                ..
            } if source.is_you() && !target.is_you() => {
                let who = target.display(&self.player);
                self.on_others
                    .ticked(entry.timestamp, spell, &who, "damage");
            }
            _ => {}
        }

        match &entry.event {
            // A discipline or an AA is activated, not cast, but names what is
            // about to land just the same: several of a monk's discs share
            // "You adopt the balanced ways of the tiger."
            Event::Activated {
                source: norrlog_core::event::Actor::You,
                ability,
            } => {
                self.resolver.note_cast(entry.timestamp, ability);
            }
            Event::CastStart { source, spell, .. } if source.is_you() => {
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
            Event::SpellbookChange { spell, change }
                if !matches!(change, SpellbookChangeKind::Forgotten) =>
            {
                self.resolver.note_known_spell(spell);
                self.observe_class_spell(entry.timestamp, spell);
                // Memorising a spell you already own says nothing about how
                // you got it. Only a grant does.
                if matches!(change, SpellbookChangeKind::Granted) {
                    self.pending_grants.push((entry.timestamp, spell.clone()));
                }
            }
            // Tradeskill lines go to `trades`, with the record's collectors.
            Event::SkillUp { skill, .. } => self.classes.observe_skill(entry.timestamp, skill),
            Event::Chat {
                speaker,
                channel,
                message,
            } => {
                // Quest text arrives as ordinary say-channel chat; other
                // channels are player conversation and would only be noise.
                // Tasks and Sky quests read the same lines through `quests`.
                if channel.eq_ignore_ascii_case("say") || channel.eq_ignore_ascii_case("says") {
                    if speaker.is_you() {
                        self.npcs.on_your_say(entry.timestamp, message);
                    } else {
                        self.npcs.on_npc_line(
                            entry.timestamp,
                            &speaker.display(&self.player),
                            message,
                        );
                    }
                }
            }
            Event::ItemGranted { item } => self.lockouts.on_item_granted(entry.timestamp, item),
            Event::TaskAssigned { task } => {
                self.lockouts.on_task_assigned(entry.timestamp, task);
            }
            Event::TaskUpdated { task } => {
                self.lockouts.on_task_updated(entry.timestamp, task);
            }
            Event::ReplayTimer {
                task,
                remaining,
                set,
            } => {
                self.replays
                    .on_timer(entry.timestamp, task, *remaining, *set);
            }
            Event::EffectWoreOffTarget { spell, target } => {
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
            Event::Resisted { target, spell } => {
                // Only charm resists reach the overlay. Everything resists
                // everything constantly; the whole value of the panel is that
                // it stays quiet until the thing you care about fails.
                if self.spell_is_charm(spell) {
                    self.note_charm_failure(
                        entry.timestamp,
                        &target.display(&self.player),
                        "resisted",
                        spell,
                    );
                }
            }
            Event::CharmImmune => {
                // The line names nobody, so the target is the one we were last
                // trying to charm.
                let (t, sp) = self.last_charm_attempt.clone().unwrap_or_default();
                self.note_charm_failure(entry.timestamp, &t, "immune", &sp);
            }
            Event::EffectLandedOnTarget { target, text } => {
                let who = target.display(&self.player);
                self.note_effect_landed(entry.timestamp, &who, text);
                // The line names no spell, and eleven share this text — six
                // charms, the rest mez and damage. So it counts as a charm
                // only when a charm spell of yours landed moments earlier.
                // Guessing from the text alone would hand an enemy's damage to
                // you the instant a mez broke.
                if self.landed_effect_is_your_charm(entry.timestamp, text) {
                    self.tracker.set_charmed(entry.timestamp, target, true);
                }
            }
            Event::LoggedOn => {
                self.begin_session(entry.timestamp);
                self.seen_logon = true;
                // Buff timers stood still while you were logged out.
                if let Some(gap) = record_gap {
                    self.resolver.pause(gap);
                }
            }
            Event::Tell { .. } => self.on_tell(&entry),
            Event::TradeOffer { item, quantity, .. } => {
                self.npcs.on_offer(item, *quantity);
            }
            Event::TradeComplete { npc } => {
                self.npcs.on_trade_complete(entry.timestamp, npc);
            }
            // What it says about the creature reaches the bestiary through
            // `combat`, which keeps people out of it.
            Event::Damage {
                source,
                amount,
                ability,
                ..
            } => {
                // What your own procs actually did. Only the total: an area
                // proc writes one of these per creature it caught, so counting
                // them would report its rate as many times the truth.
                if source.is_you() {
                    if let Some(a) = ability.as_deref() {
                        self.procs.on_proc_damage(a, *amount);
                    }
                }
            }
            Event::Faction {
                faction,
                adjustment: Some(adj),
            } => self.npcs.on_faction(entry.timestamp, faction, *adj),
            Event::SpellSetLoaded { name } => {
                self.classes.observe_spell_set(entry.timestamp, name);
                // An invocation swap changes what you are, so a fight either
                // side of one is two different characters' damage.
                self.tracker.note_mark(entry.timestamp, "invocation", name);
            }
            Event::AbilityListEntry { id, ability } => {
                self.aa.on_entry(*id, ability);
                self.aa_pending_desc.clear();
                self.aa_description_open = false;
            }
            Event::AbilityListDescription { text } => {
                self.aa_pending_desc = text.clone();
                self.aa_description_open = true;
            }
            Event::AbilityListCost { cost } => {
                self.aa_description_open = false;
                let desc = std::mem::take(&mut self.aa_pending_desc);
                // Trailing blank lines are the client's spacing, not the
                // description.
                self.aa.on_cost(*cost, desc.trim_end());
            }
            Event::AchievementEarned { name } => {
                // "Druid's Combat Proficiency, Level 50" is the only line that
                // states a named class's level, and the only way to learn the
                // level of a class that capped before this log began.
                self.class_levels.on_achievement(entry.timestamp, name);
            }
            // "Targeted (Player): Dorrak", like a `/who` row, proves a person;
            // `combat` keeps that set.
            Event::ChannelRoster { channels } => {
                // EverQuest joins you to your class's channel; Legends
                // characters swap classes, so there a channel may name one
                // no longer played. One-class games only.
                if self.class_slots == 1 {
                    self.classes.observe_channels(entry.timestamp, channels);
                    self.on_class_stated(entry.timestamp);
                }
            }
            Event::WhoEntry {
                level,
                classes,
                name,
                ..
            } => {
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
            Event::ItemProc { item, effect } => {
                self.procs.on_item_proc(entry.timestamp, item, effect);
            }
            Event::StanceChanged { stance } => {
                // Mid-fight it is a decision worth seeing against the damage
                // either side of it.
                self.tracker.note_mark(entry.timestamp, "stance", stance);
            }
            Event::LevelUp { level } => {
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
            Event::Experience { percent, bonus } => {
                self.xp_unclaimed = Some(entry.timestamp);
                self.exp.on_experience(entry.timestamp, *percent, *bonus);
                // The gain that caused a level-up comes a line after it, in
                // the same second. Only the bar reading knows how much of it
                // the old level still needed; the rest is the new level's.
                if let Some((at, before)) = self.xp_ding.take() {
                    if (0..=1).contains(&(entry.timestamp - at)) {
                        let level = self.exp.current_record().level.unwrap_or(0);
                        self.carry_xp_bar(level, (before + percent - 100.).max(0.));
                    }
                }
            }
            Event::CoinLoot { coin } => self.coin_from_corpses += coin.as_copper(),
            // Selling to a vendor is income just like an auto-sale.
            Event::MerchantSale { coin, .. } => self.coin_from_sales += coin.as_copper(),
            // An item you saw and did not take. It says as much about the
            // creature as one you did, and nothing at all about your
            // inventory: `combat` files it in the drop tables, and the loot
            // list keeps it here.
            Event::LootLeft {
                item,
                source: Some(norrlog_core::event::Actor::Named(npc)),
                ..
            } => {
                if !self.is_a_player(npc) {
                    self.all_left.push(LeftRecord {
                        timestamp: entry.timestamp,
                        item: item.clone(),
                        source: Some(npc.clone()),
                    });
                }
            }
            Event::Loot {
                item,
                quantity,
                source,
                disposition,
            } => {
                // Recorded here as well as inside the encounter, because loot
                // frequently arrives after the fight has closed.
                if is_mote(item) {
                    *self.session_motes.entry(item.clone()).or_insert(0) += (*quantity).max(1);
                }

                // What came off a creature's corpse reaches the drop tables
                // through `combat`.
                let (fate, destination, sold) =
                    norrlog_core::encounter::LootFate::split(disposition);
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
                        norrlog_core::encounter::LootFate::Kept
                            | norrlog_core::encounter::LootFate::Stored
                    ),
                    zone: self.zone_at(record.timestamp),
                };
                self.all_loot.push(record);
                self.emit(norrlog_api::Event::Pickup(pickup));
            }
            Event::AbilityPointsGained { points, unspent } => {
                self.exp
                    .on_ability_points(entry.timestamp, *points, *unspent)
            }
            Event::AbilityPointsSpent {
                ability,
                rank,
                cost,
            } => self
                .exp
                .on_ability_spent(entry.timestamp, ability, *rank, *cost),
            Event::Death { victim, killer } => {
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
                        let was_raid_target = self.lockouts.on_kill(
                            entry.timestamp,
                            &name,
                            self.tracker.current_zone(),
                        );
                        // Only raid targets. "Something died" is every other line
                        // in the log and would make the alert worthless.
                        if was_raid_target {
                            self.alerts
                                .on_signal(entry.timestamp, Signal::BossKilled { boss: &name });
                        }
                    }
                }
            }
            Event::ZoneChange { zone } => {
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
            // A handful of landing phrases are recognised as emotes — a dot
            // landing writes "a pledge familiar staggers." — so they never
            // reach the `Unknown` arm below where the rest are read.
            Event::Emote { actor, text } => {
                let who = actor.display(&self.player);
                let phrase = format!(" {text}.");
                self.note_effect_landed(entry.timestamp, &who, &phrase);
            }
            Event::Unknown => {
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
            // A few spells land with a line shaped like a notice: a monk's
            // "You have entered the Drunken Monkey stance adequately." is
            // read as one so that it does not end the fight as a zone would,
            // and is still the stance taking hold.
            Event::System { text } => {
                if self.resolver.is_fade_of_active(text) {
                    self.resolver.resolve_fade(entry.timestamp, text);
                } else if self.resolver.db().is_landing_text(text) {
                    self.resolver.resolve_landing(entry.timestamp, text);
                }
            }
            _ => {}
        }

        // The record's collectors, on exactly the terms a feed gives them: the
        // zone as announced, and the fight as it stood *before* this line is
        // pushed. Before the push matters — a death is judged against the
        // encounter that was open when it was written, and pushing first
        // closes the fight and turns "did you fight this" into no.
        {
            let game = self.combat.drop_tracker().game();
            let Engine {
                record,
                trades,
                quests,
                combat,
                tracker,
                player,
                feed_zone,
                paid_death,
                ..
            } = self;
            let cx = Context {
                player,
                game,
                zone: feed_zone.as_deref(),
                gap: record_gap,
                encounter: tracker.current(),
                paid: std::mem::take(paid_death),
            };
            record.on_entry(&entry, &cx);
            trades.on_entry(&entry, &cx);
            quests.on_entry(&entry, &cx);
            combat.on_entry(&entry, &cx);
        }

        if let Some(done) = self.tracker.push(&entry) {
            // A fresh context, for the same reason the feed builds one: the
            // borrow above held the encounter that has just closed, and what
            // an observer wants here is the state the next line is read
            // against.
            {
                let game = self.combat.drop_tracker().game();
                let Engine {
                    record,
                    tracker,
                    player,
                    feed_zone,
                    ..
                } = self;
                let cx = Context {
                    player,
                    game,
                    zone: feed_zone.as_deref(),
                    gap: record_gap,
                    encounter: tracker.current(),
                    paid: false,
                };
                record.on_encounter_end(&done, &cx);
            }
            self.push_encounter(done);
        }

        // Loot picked up after its fight closed. This runs *after* the tracker
        // sees the line, because the tracker closes a stale encounter lazily on
        // the next event — checking beforehand would still see it as open and
        // the loot would be lost from the per-fight view.
        if matches!(entry.event, Event::Loot { .. }) && self.tracker.current().is_none() {
            if let Some(rec) = self.all_loot.last().cloned() {
                if let Some(last) = self.encounters.last_mut() {
                    let within_grace =
                        rec.timestamp - last.end <= norrlog_core::encounter::LOOT_GRACE_SECONDS;
                    let already = last
                        .loot
                        .iter()
                        .any(|l| l.timestamp == rec.timestamp && l.item == rec.item);
                    if within_grace && !already {
                        last.loot.push(rec);
                    }
                }
            }
        }

        // Coin picked up after its fight closed, on the same grace as the loot
        // above. This used to be a rare case, because a fight stayed open long
        // after its last corpse hit the floor; now that the killing blow ends
        // it, the coin off that corpse nearly always arrives to a closed
        // encounter, and the tracker's own arm would silently drop it.
        if let Event::CoinLoot { coin } = &entry.event {
            if self.tracker.current().is_none() {
                if let Some(last) = self.encounters.last_mut() {
                    if entry.timestamp - last.end <= norrlog_core::encounter::LOOT_GRACE_SECONDS {
                        last.coin_copper += coin.as_copper();
                    }
                }
            }
        }

        // Alerts see the line *after* the trackers have digested it, so a rule
        // and the panels can never disagree about whether something happened.
        // Conclusions no single line states — a charm coming loose, a raid
        // target dying — are raised as signals from the arms above.
        self.note_line(&entry);
    }

    /// Release the per-event timeline of all but the most recent fights.
    ///
    /// Every encounter in the log stays in memory, and a full log holds
    /// thousands of them. Their summaries are small; a per-event list is not.
    /// The fights whose timeline anyone opens are the recent ones, so older
    /// fights keep their totals and give up their detail — and say so, rather
    /// than presenting an empty timeline as a quiet fight.
    /// File a finished fight. The one before it can no longer change, so
    /// it joins the settled sums.
    pub(super) fn push_encounter(&mut self, done: Encounter) {
        self.encounters.push(done);
        self.settle();
        self.trim_timelines();
    }

    /// Bring [`Self::settled`] up to all but the newest fight, rebuilding
    /// it when it does not describe a prefix of `encounters` (a checkpoint
    /// written before it was kept).
    pub(super) fn settle(&mut self) {
        let upto = self.encounters.len().saturating_sub(1);
        if self.settled_count > upto {
            self.settled = FightSums::default();
            self.settled_count = 0;
        }
        for e in &self.encounters[self.settled_count..upto] {
            self.settled.add(e, &self.player);
        }
        self.settled_count = upto;
    }

    pub(super) fn trim_timelines(&mut self) {
        if self.encounters.len() <= TIMELINE_ENCOUNTERS {
            return;
        }
        let cut = self.encounters.len() - TIMELINE_ENCOUNTERS;
        for e in &mut self.encounters[..cut] {
            if e.timeline_retained {
                e.timeline = Vec::new();
                e.timeline_retained = false;
            }
        }
    }

    /// File every grant still waiting, against the level that explains them.
    ///
    /// `level` is 0 when nothing does. That is not a missing value to be
    /// filled in later: a spell granted on a change of invocation was granted
    /// because the character already met its requirement, so the level it
    /// arrived at says nothing about the level it is given at. Recording a 0
    /// keeps the two cases apart; guessing would merge them.
    pub(super) fn file_grants(&mut self, _now: i64, level: u32) {
        for (at, spell) in std::mem::take(&mut self.pending_grants) {
            let build = self.build_label(at);
            self.grants.push(crate::stored::StoredGrant {
                spell,
                level,
                at,
                build,
            });
        }
    }

    /// Every grant read so far, with the still-unexplained ones filed as
    /// having no level. Called at a flush, where waiting longer is not an
    /// option: the log may simply end here.
    pub fn grants_to_persist(&self) -> Vec<crate::stored::StoredGrant> {
        let mut out = self.grants.clone();
        for (at, spell) in &self.pending_grants {
            out.push(crate::stored::StoredGrant {
                spell: spell.clone(),
                level: 0,
                at: *at,
                build: self.build_label(*at),
            });
        }
        out
    }

    /// In a one-class game, a different class stated is a switch: the buffs
    /// gathered so far belong to the other class, and the client drops them
    /// without a fade line. Five-day combat stances from a Warrior session
    /// otherwise sat on a Shaman's buff list.
    pub(super) fn on_class_stated(&mut self, at: i64) {
        let Some(now) = self.classes.stated_class(at) else {
            return;
        };
        if self.buff_class.is_some_and(|was| was != now) {
            self.resolver.clear_buffs();
            // A persona has its own level; the last one's progress is not
            // this one's.
            self.exp.on_class_switch(at);
        }
        self.buff_class = Some(now);
    }

    pub(super) fn observe_class_spell(&mut self, timestamp: i64, spell: &str) {
        if let Some(levels) = self.resolver.db().class_levels_for_name(spell) {
            self.classes.observe_spell(timestamp, spell, &levels);
        }
    }
}
