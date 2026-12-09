//! Event dispatch: what each parsed line does to the engine's state.

use super::*;

impl Engine {
    pub(super) fn push_entry(&mut self, entry: LogEntry) {
        // The gap the record's collectors are given, taken before the session
        // logic below moves `last_timestamp` on. `None` on the very first
        // entry, as a feed reports it: there is nothing for it to be a gap
        // from.
        let record_gap = (self.last_timestamp > 0).then(|| entry.timestamp - self.last_timestamp);
        self.advance_clock(&entry);

        // Grants waiting for an explanation that is not coming.
        //
        // A grant is followed by its `Welcome to level N!` in the same second.
        // Once the clock has moved past that, no level-up is going to claim
        // them and they are filed as what they are: spells handed over
        // without a level being gained, which is what a change of invocation
        // does -- 24 at once, every spell the new classes already qualify for.
        self.file_overdue_grants(&entry);

        // A `/alt list` dump has no end marker; it simply stops and ordinary
        // lines resume. Any non-dump line therefore closes the run so its
        // ranks can be merged.
        self.close_ability_dump(&entry);

        self.roster.observe(&entry.event);
        self.observe_cooldowns(&entry);

        // Someone else's cast, or a heal naming its spell, says which of the
        // spells sharing a landing message is the one that just landed.
        self.note_others_casts(&entry);

        // A tick of your own heal over time or dot: still running on them.
        self.note_own_ticks(&entry);

        self.apply_event(&entry, record_gap);

        // The record's collectors, on exactly the terms a feed gives them: the
        // zone as announced, and the fight as it stood *before* this line is
        // pushed. Before the push matters — a death is judged against the
        // encounter that was open when it was written, and pushing first
        // closes the fight and turns "did you fight this" into no.
        self.feed_collectors(&entry, record_gap);

        if let Some(done) = self.tracker.push(&entry) {
            self.close_fight(done, record_gap);
        }

        // Loot picked up after its fight closed. This runs *after* the tracker
        // sees the line, because the tracker closes a stale encounter lazily on
        // the next event — checking beforehand would still see it as open and
        // the loot would be lost from the per-fight view.
        self.attach_late_loot(&entry);

        // Coin picked up after its fight closed, on the same grace as the loot
        // above. This used to be a rare case, because a fight stayed open long
        // after its last corpse hit the floor; now that the killing blow ends
        // it, the coin off that corpse nearly always arrives to a closed
        // encounter, and the tracker's own arm would silently drop it.
        self.attach_late_coin(&entry);

        // Alerts see the line *after* the trackers have digested it, so a rule
        // and the panels can never disagree about whether something happened.
        // Conclusions no single line states — a charm coming loose, a raid
        // target dying — are raised as signals from the arms above.
        self.note_line(&entry);
    }

    /// Sessions, time played and the clock, moved on to this line.
    fn advance_clock(&mut self, entry: &LogEntry) {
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
            self.calibrate_clock(true);
        }
    }

    /// File the grants no level-up has claimed in time.
    fn file_overdue_grants(&mut self, entry: &LogEntry) {
        if entry.timestamp
            > self
                .pending_grants
                .first()
                .map_or(i64::MAX, |g| g.0 + GRANT_WINDOW)
        {
            self.file_grants(entry.timestamp, 0);
        }
    }

    /// Close a `/alt list` dump on any line that is not part of one.
    fn close_ability_dump(&mut self, entry: &LogEntry) {
        if !matches!(
            entry.event,
            Event::AbilityListEntry { .. }
                | Event::AbilityListDescription { .. }
                | Event::AbilityListCost { .. }
        ) {
            self.aa.on_other();
        }
    }

    /// Note which spell sharing a landing message someone else just cast.
    fn note_others_casts(&mut self, entry: &LogEntry) {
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
    }

    /// Note a tick of your own heal or dot on someone else.
    fn note_own_ticks(&mut self, entry: &LogEntry) {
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
    }

    /// Route the line to the state its family updates.
    fn apply_event(&mut self, entry: &LogEntry, record_gap: Option<i64>) {
        match &entry.event {
            Event::Activated { .. }
            | Event::CastStart { .. }
            | Event::SpellbookChange { .. }
            | Event::EffectWoreOffTarget { .. }
            | Event::Resisted { .. }
            | Event::CharmImmune
            | Event::EffectLandedOnTarget { .. }
            | Event::Damage { .. }
            | Event::ItemProc { .. }
            | Event::Emote { .. }
            | Event::System { .. } => self.on_spell_line(entry),
            Event::SkillUp { .. }
            | Event::LoggedOn
            | Event::SpellSetLoaded { .. }
            | Event::AbilityListEntry { .. }
            | Event::AbilityListDescription { .. }
            | Event::AbilityListCost { .. }
            | Event::AchievementEarned { .. }
            | Event::ChannelRoster { .. }
            | Event::WhoEntry { .. }
            | Event::StanceChanged { .. }
            | Event::LevelUp { .. }
            | Event::Experience { .. }
            | Event::AbilityPointsGained { .. }
            | Event::AbilityPointsSpent { .. }
            | Event::Death { .. }
            | Event::ZoneChange { .. } => self.on_character_line(entry, record_gap),
            Event::Chat { .. }
            | Event::ItemGranted { .. }
            | Event::TaskAssigned { .. }
            | Event::TaskUpdated { .. }
            | Event::ReplayTimer { .. }
            | Event::Tell { .. }
            | Event::TradeOffer { .. }
            | Event::TradeComplete { .. }
            | Event::Faction { .. } => self.on_world_line(entry),
            Event::CoinLoot { .. }
            | Event::MerchantSale { .. }
            | Event::LootLeft { .. }
            | Event::Loot { .. } => self.on_loot_line(entry),
            Event::Unknown => self.on_unparsed(entry),
            _ => {}
        }
    }

    /// Casts, landings, fades, resists and charms, and what your procs did.
    fn on_spell_line(&mut self, entry: &LogEntry) {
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
            Event::CastStart { source, .. } if source.is_you() => self.on_own_cast(entry),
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
            Event::EffectWoreOffTarget { .. } => self.on_wore_off_target(entry),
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
            Event::ItemProc { item, effect } => {
                self.procs.on_item_proc(entry.timestamp, item, effect);
            }
            // A handful of landing phrases are recognised as emotes — a dot
            // landing writes "a pledge familiar staggers." — so they never
            // reach the `Unknown` arm below where the rest are read.
            Event::Emote { actor, text } => {
                let who = actor.display(&self.player);
                let phrase = format!(" {text}.");
                self.note_effect_landed(entry.timestamp, &who, &phrase);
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
    }

    /// Your sessions, class, abilities, experience, deaths and zone.
    fn on_character_line(&mut self, entry: &LogEntry, record_gap: Option<i64>) {
        match &entry.event {
            // Tradeskill lines go to `trades`, with the record's collectors.
            Event::SkillUp { skill, .. } => self.classes.observe_skill(entry.timestamp, skill),
            Event::LoggedOn => {
                self.begin_session(entry.timestamp);
                self.seen_logon = true;
                self.npcs.clear_offers();
                // Buff timers stood still while you were logged out.
                if let Some(gap) = record_gap {
                    self.resolver.pause(gap);
                }
            }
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
            Event::WhoEntry { .. } => self.on_who_entry(entry),
            Event::StanceChanged { stance } => {
                // Mid-fight it is a decision worth seeing against the damage
                // either side of it.
                self.tracker.note_mark(entry.timestamp, "stance", stance);
            }
            Event::LevelUp { .. } => self.on_ding(entry),
            // A gain that is not a number (only a hand-built event can carry
            // one) would mark a kill paid and carry infinity over a level-up.
            Event::Experience { percent, .. } if !norrlog_core::experience::is_gain(*percent) => {}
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
            Event::AbilityPointsGained { points, unspent } => {
                self.exp
                    .on_ability_points(entry.timestamp, *points, *unspent)
            }
            Event::AbilityPointsSpent {
                ability,
                rank,
                cost,
            } => {
                self.exp
                    .on_ability_spent(entry.timestamp, ability, *rank, *cost);
                self.on_reincarnation(entry.timestamp, ability);
            }
            Event::Death { .. } => self.on_death(entry),
            Event::ZoneChange { .. } => self.on_zone_change(entry),
            _ => {}
        }
    }

    /// Chat, tells, tasks, trades with NPCs and faction.
    fn on_world_line(&mut self, entry: &LogEntry) {
        match &entry.event {
            Event::Chat { .. } => self.on_chat_line(entry),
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
            Event::Tell { .. } => self.on_tell(entry),
            Event::TradeOffer {
                item,
                quantity,
                npc,
            } => {
                self.npcs.on_offer(npc, item, *quantity);
            }
            Event::TradeComplete { npc } => {
                self.npcs.on_trade_complete(entry.timestamp, npc);
            }
            Event::Faction {
                faction,
                adjustment: Some(adj),
            } => self.npcs.on_faction(entry.timestamp, faction, *adj),
            _ => {}
        }
    }

    /// Loot, coin and what was left on a corpse.
    fn on_loot_line(&mut self, entry: &LogEntry) {
        match &entry.event {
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
            Event::Loot { .. } => self.on_looted(entry),
            _ => {}
        }
    }

    /// The record's collectors, given the line and the fight before it.
    fn feed_collectors(&mut self, entry: &LogEntry, record_gap: Option<i64>) {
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
        record.on_entry(entry, &cx);
        trades.on_entry(entry, &cx);
        quests.on_entry(entry, &cx);
        combat.on_entry(entry, &cx);
    }

    /// Tell the record a fight has closed, then file it.
    fn close_fight(&mut self, done: Encounter, record_gap: Option<i64>) {
        // A fresh context, for the same reason the feed builds one: the
        // borrow in `feed_collectors` held the encounter that has just
        // closed, and what an observer wants here is the state the next line
        // is read against.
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

    /// Attach loot picked up just after its fight closed.
    fn attach_late_loot(&mut self, entry: &LogEntry) {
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
    }

    /// Attach coin picked up just after its fight closed.
    fn attach_late_coin(&mut self, entry: &LogEntry) {
        if let Event::CoinLoot { coin } = &entry.event {
            if self.tracker.current().is_none() {
                if let Some(last) = self.encounters.last_mut() {
                    if entry.timestamp - last.end <= norrlog_core::encounter::LOOT_GRACE_SECONDS {
                        last.coin_copper += coin.as_copper();
                    }
                }
            }
        }
    }

    /// File a finished fight. The one before it can no longer change, so
    /// it joins the settled sums.
    ///
    /// The fight that has just fallen out of the most recent
    /// [`TIMELINE_ENCOUNTERS`] gives up its timeline. Only that one: every
    /// fight older than it gave up its own when it crossed the same line,
    /// so walking the whole prefix again on every push (as this once did)
    /// is quadratic in the length of the log for no change.
    pub(super) fn push_encounter(&mut self, done: Encounter) {
        self.encounters.push(done);
        self.settle();
        if let Some(i) = self.encounters.len().checked_sub(TIMELINE_ENCOUNTERS + 1) {
            release_timeline(&mut self.encounters[i]);
        }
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

    /// Release the per-event timeline of all but the most recent fights.
    ///
    /// Every encounter in the log stays in memory, and a full log holds
    /// thousands of them. Their summaries are small; a per-event list is not.
    /// The fights whose timeline anyone opens are the recent ones, so older
    /// fights keep their totals and give up their detail — and say so, rather
    /// than presenting an empty timeline as a quiet fight.
    ///
    /// A sweep of the whole list, run once when a checkpoint is adopted (one
    /// written with a longer window would otherwise keep its extra
    /// timelines for good); each new fight trims only the one it pushes out.
    pub(super) fn trim_timelines(&mut self) {
        let cut = self.encounters.len().saturating_sub(TIMELINE_ENCOUNTERS);
        for e in &mut self.encounters[..cut] {
            release_timeline(e);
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

#[cfg(test)]
thread_local! {
    /// How many fights [`release_timeline`] has looked at on this thread.
    pub(super) static TIMELINE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Drop one fight's timeline, if it still has one.
fn release_timeline(e: &mut Encounter) {
    #[cfg(test)]
    TIMELINE_VISITS.with(|v| v.set(v.get() + 1));
    if e.timeline_retained {
        e.timeline = Vec::new();
        e.timeline_retained = false;
    }
}
