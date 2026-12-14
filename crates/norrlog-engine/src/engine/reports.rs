//! The remaining reports, and the snapshot that gathers them.

use super::*;

impl Engine {
    /// What has been hitting you, aggregated across every fight or one of them.
    ///
    /// Built from the *receiving* side, so a mob that split its attention only
    /// contributes what actually landed on you.
    pub fn incoming_report(&self, encounter_id: Option<u64>) -> IncomingReport {
        use std::collections::HashMap;
        let mut by_kind: HashMap<String, (u64, u64, u64)> = HashMap::new();
        let mut by_ability: HashMap<String, (u64, u64, u64)> = HashMap::new();
        let mut by_source: HashMap<String, (u64, u64, u64)> = HashMap::new();
        let mut source_names: HashMap<String, String> = HashMap::new();
        let mut r = IncomingReport {
            encounter_id,
            ..Default::default()
        };

        // The open encounter is searched alongside the closed ones. Asking for
        // a fight by id and getting nothing back because it is the one you are
        // still in makes this unusable for anything live — which is the moment
        // you most want to know what is hitting you.
        let selected: Vec<&Encounter> = match encounter_id {
            Some(id) => self
                .encounters
                .iter()
                .chain(self.tracker.current())
                .filter(|e| e.id == id)
                .collect(),
            None => self
                .encounters
                .iter()
                .chain(self.tracker.current())
                .collect(),
        };

        for e in selected {
            let Some(you) = e.actors.get("you") else {
                continue;
            };
            r.total += you.damage_taken;
            r.hits_taken += you.damage_taken_hits();
            r.attacks_missed += you.attacks_missed;
            r.attacks_avoided += you.avoided;
            r.deaths += you.deaths;

            for (k, v) in &you.damage_taken_by_kind {
                by_kind.entry(k.clone()).or_default().0 += v;
            }
            for (k, a) in &you.damage_taken_by_ability {
                let e = by_ability.entry(k.clone()).or_default();
                e.0 += a.total;
                e.1 += a.hits;
                e.2 = e.2.max(a.max);
                if a.max > r.biggest_hit {
                    r.biggest_hit = a.max;
                    r.biggest_hit_from = Some(k.clone());
                }
            }
            // One creature is "A giant" in one fight and "a giant" in
            // another, by where its name fell in a line: fold on casing,
            // showing the first spelling seen.
            for (k, v) in &you.damage_taken_by_source {
                let name = source_names
                    .entry(k.to_lowercase())
                    .or_insert_with(|| k.clone())
                    .clone();
                by_source.entry(name).or_default().0 += v;
            }
        }

        let total = r.total.max(1) as f64;
        let to_rows = |m: HashMap<String, (u64, u64, u64)>| -> Vec<IncomingRow> {
            let mut v: Vec<IncomingRow> = m
                .into_iter()
                .map(|(name, (t, hits, max))| IncomingRow {
                    name,
                    total: t,
                    hits,
                    max,
                    avg: if hits > 0 {
                        t as f64 / hits as f64
                    } else {
                        0.0
                    },
                    share: t as f64 / total,
                })
                .collect();
            v.sort_by_key(|x| std::cmp::Reverse(x.total));
            v
        };
        r.by_kind = to_rows(by_kind);
        r.by_ability = to_rows(by_ability);
        r.by_source = to_rows(by_source);

        let swings = r.hits_taken + r.attacks_missed + r.attacks_avoided;
        r.avoidance_rate = if swings > 0 {
            (r.attacks_missed + r.attacks_avoided) as f64 / swings as f64
        } else {
            0.0
        };
        r
    }

    /// History worth keeping between sessions.
    ///
    /// Only boss kills, the fights that contained them, levels and AA are
    /// persisted. Ordinary trash fights are deliberately left out: there are
    /// thousands, they are re-derivable from the log, and none of them backs a
    /// build guide. Each kill is matched to the encounter it happened in so
    /// the stored row carries the fight's duration and your damage, which is
    /// what per-raid averages are built from.
    pub fn history_to_persist(&self) -> HistoryRows {
        let mut kills = Vec::new();
        let mut encs = Vec::new();

        for k in self.lockouts.kills() {
            let summary = self
                .encounter_containing(k.timestamp)
                .map(|e| self.summarise(e, false));
            let (duration, your_damage, your_dps) = summary
                .as_ref()
                .map(|s| (s.duration, s.your_damage, s.your_dps))
                .unwrap_or((0, 0, 0.0));
            let build = self.build_label(k.timestamp);
            kills.push(crate::stored::StoredKill {
                timestamp: k.timestamp,
                boss: k.boss.clone(),
                difficulty: k.difficulty,
                zone: k.zone.clone(),
                solo: k.solo,
                build: build.clone(),
                duration,
                your_damage,
                your_dps,
            });
        }

        // Every fight, not only the ones that happened to contain a boss.
        // Encounters used to reach the store solely as a boss kill's companion,
        // which meant the build that fought an ordinary fight was lost on
        // restart and none of it could be searched by class combination.
        for e in self
            .encounters
            .iter()
            .chain(self.tracker.current())
            .filter(|e| e.is_significant() && e.involves_you())
            .map(|e| self.summarise(e, false))
        {
            encs.push(crate::stored::StoredEncounter {
                start: e.start,
                end: e.end,
                title: e.title,
                zone: e.zone.unwrap_or_default(),
                duration: e.duration,
                your_damage: e.your_damage,
                your_dps: e.your_dps,
                total_damage: e.damage_to_enemies,
                kills: e.kills as u32,
                deaths: e.your_deaths as u32,
                build: e.build,
                difficulty: e.difficulty,
            });
        }

        let levels = self
            .levels_with_build()
            .into_iter()
            .filter(|l| l.level.is_some() && l.complete)
            .map(|l| crate::stored::StoredLevel {
                level: l.level.unwrap_or(0),
                started: l.started,
                ended: l.ended.unwrap_or(0),
                seconds: l.seconds,
                kills: l.kills,
                percent: l.percent,
                build: l.build.clone(),
                zones: serde_json::to_string(&l.zones).unwrap_or_else(|_| "[]".into()),
            })
            .collect();

        // The stored rank is the *client* ladder position, not the rank the
        // player has. Nothing here reads it back: it is kept for lining up
        // against a per-rank price list, which numbers a toggle's ladder the
        // way the client does, ten entries for five ranks. Storing the real
        // rank would land every observation on the wrong rung of that ladder.
        let aa = self
            .exp
            .aa_purchases()
            .into_iter()
            .map(|p| (p.ability, p.client_rank, p.spent, p.last_seen))
            .collect();

        (kills, encs, levels, aa)
    }

    /// The AA catalogue from `/alt list`, matched against what has been bought.
    pub fn aa_report(&self) -> AaReport {
        let owned: std::collections::HashMap<String, (u32, u32)> = self
            .exp
            .aa_purchases()
            .into_iter()
            // The client rank, because the `/alt list` ladder is numbered that
            // way — a toggle's rank 5 sits at position 10 in the dump.
            .map(|p| (p.ability.to_lowercase(), (p.client_rank, p.spent)))
            .collect();
        self.aa.report(&owned)
    }

    /// Private conversations, threaded by correspondent.
    /// Everything the log shows dying at or after `since`, in your fights,
    /// as [`norrlog_core::achievements::kill_key`]s.
    pub fn killed_since(&self, since: i64) -> std::collections::HashSet<String> {
        self.encounters
            .iter()
            .chain(self.tracker.current())
            .filter(|e| e.end >= since)
            .flat_map(|e| &e.deaths)
            .filter(|d| d.timestamp >= since)
            .map(|d| norrlog_core::achievements::kill_key(&d.victim))
            .collect()
    }

    pub fn tell_report(&self) -> TellReport {
        self.tells.report()
    }

    /// Tradeskill activity: skill progress, combines and components.
    pub fn tradeskill_report(&self) -> TradeskillReport {
        // Tagged with the game by the collector.
        self.trades.report()
    }

    /// Where items were seen coming from, and how often.
    pub fn drop_report(&self) -> DropReport {
        self.combat.drop_tracker().report()
    }

    /// Creature profiles, keyed by zone, mode and difficulty.
    /// What considers in this log said, keyed to join the bestiary.
    pub fn considers_seen(&self) -> norrlog_core::bestiary::ConsiderSeen {
        let mut out = norrlog_core::bestiary::ConsiderSeen::new();
        for c in self.record.considered().values() {
            let e = out
                .entry(norrlog_core::bestiary::consider_key(&c.name))
                .or_default();
            for (&level, &times) in &c.levels {
                *e.0.entry(level).or_default() += times;
            }
            e.1 |= c.rare;
        }
        out
    }

    pub fn bestiary_report(&self) -> BestiaryReport {
        self.combat.bestiary().report()
    }

    /// Every health measurement this log produced, one row per death.
    ///
    /// Separate from the report because it is evidence rather than a summary:
    /// the store keeps these so a median can be taken across every log, which
    /// no amount of per-log spreads would allow.
    pub fn bestiary_health_samples(&self) -> Vec<HealthSample> {
        self.combat.bestiary().health_samples()
    }

    /// Which game this engine's log is from.
    pub fn game(&self) -> Game {
        self.combat.drop_tracker().game()
    }

    /// The record as it stands, settled but not disturbed.
    ///
    /// See [`crate::record`] for why this clones rather than finishing the
    /// live collectors in place.
    pub fn record(&self) -> crate::record::Settled {
        self.record.settle(
            &self.player,
            self.combat.drop_tracker().game(),
            self.feed_zone.as_deref(),
        )
    }

    /// Every record report, filed under `source`.
    ///
    /// `source` is the log's stem, which is the tag these rows have always
    /// carried.
    pub fn record_reports(&self, source: &str) -> crate::record::Reports {
        self.record().reports(source)
    }

    /// Everything known about the items this log has touched, gathered into
    /// one record per item.
    ///
    /// This is the shape a reference site wants: an item, what makes it, what
    /// it goes into, what drops it, what it sells for — with the observed
    /// parts kept apart from the curated ones, so a reader can always tell a
    /// recipe someone typed in from a drop this character actually saw.
    ///
    /// An item's `skill` is what this character's combines showed, else the
    /// one tradeskill this log's game makes it in by the book; a product
    /// the game's recipes disagree on is left without one. `made_by` keeps
    /// every game's recipes, each with its own tag.
    pub fn item_database(&self) -> ItemDatabase {
        use norrlog_core::recipe::RecipeBook;
        let game = self.combat.drop_tracker().game();
        self.item_database_from(RecipeBook::embedded(), RecipeBook::embedded_for(game))
    }

    /// [`Engine::item_database`] from `book`, with `scoped` (`book` narrowed
    /// to this log's game) answering for the skill.
    pub(crate) fn item_database_from(
        &self,
        book: &norrlog_core::recipe::RecipeBook,
        scoped: &norrlog_core::recipe::RecipeBook,
    ) -> ItemDatabase {
        let trades = self.trades.report();
        let drops = self.combat.drop_tracker().report();

        let game = drops.game;
        let mut items: std::collections::BTreeMap<String, ItemEntry> =
            std::collections::BTreeMap::new();
        macro_rules! entry {
            ($name:expr) => {
                items
                    .entry($name.to_lowercase())
                    .or_insert_with(|| ItemEntry {
                        item: $name.to_string(),
                        game,
                        ..Default::default()
                    })
            };
        }

        // Curated: every recipe in the book, indexed both ways — what makes
        // this item, and what this item goes into.
        for r in &book.recipes {
            entry!(r.product).made_by.push(r.clone());
            for c in r.components.iter().flatten() {
                let u = entry!(c.item);
                if !u.used_in.iter().any(|p| p.eq_ignore_ascii_case(&r.product)) {
                    u.used_in.push(r.product.clone());
                }
            }
        }
        for t in &book.tools {
            entry!(t).tool = true;
        }

        // Observed: drops, merchant prices, and combines attempted.
        for d in &drops.items {
            entry!(d.item).dropped_by = d.sources.clone();
        }
        for p in &trades.prices {
            let e = entry!(p.item);
            e.merchant_copper = Some(p.unit_copper);
            e.bought = p.bought;
            e.sold_by = p.vendors.clone();
        }
        for c in &trades.crafts {
            let e = entry!(c.item);
            e.combines = c.attempts() as u64;
            e.combine_successes = c.successes as u64;
            if e.skill.is_none() {
                e.skill = c.skill.clone();
            }
        }
        for cu in &trades.components {
            entry!(cu.item).consumed = cu.used;
        }

        let mut items: Vec<ItemEntry> = items.into_values().collect();
        for e in &mut items {
            // Not the first recipe's: that may be the other game's, or one
            // of several this game's recipes disagree on.
            if e.skill.is_none() {
                e.skill = scoped.skill_for(&e.item).map(str::to_string);
            }
            e.used_in.sort();
        }
        items.sort_by_key(|a| a.item.to_lowercase());

        ItemDatabase {
            game: drops.game,
            character: self.player.clone(),
            items,
            kills: drops.kills,
        }
    }

    /// Missions' replay timers: those running, and those run out within a
    /// day.
    pub fn replay_report(&self, now: i64) -> norrlog_core::replay::ReplayReport {
        self.replays.report(now)
    }

    /// Weekly and daily boss lockout grid.
    pub fn lockout_report(&self, now: i64) -> LockoutReport {
        let mut r = self.lockouts.report(now);
        r.current_build = self.build_label(now);
        r
    }

    /// Everything that fired on its own, rated per minute of combat.
    ///
    /// The denominator is combat time — the summed length of every fight —
    /// rather than the span of the log, for the same reason the session meter
    /// uses it: an evening is mostly running and buffing, and a proc rate
    /// charged for that describes nothing. Both figures are returned so the UI
    /// can show which one it divided by.
    pub fn proc_report(&self) -> ProcReport {
        let mut combat = 0i64;
        for e in &self.encounters {
            combat += e.duration();
        }
        if let Some(open) = self.tracker.current() {
            combat += open.duration();
        }
        // The character's own classes, so a proc one of them can cast is set
        // aside instead of being counted as something that fired by itself.
        let loadout: Vec<(norrlog_core::class::Class, u32)> = self
            .classes
            .classes_ever_declared()
            .into_iter()
            .map(|c| {
                let level = self
                    .class_levels
                    .level_of(c)
                    .unwrap_or_else(|| self.resolver.level());
                (c, level)
            })
            .collect();
        self.procs.report(&loadout, combat, self.played_seconds)
    }

    /// Look up a completed encounter by id.
    pub fn encounter(&self, id: u64) -> Option<&Encounter> {
        self.encounters.iter().find(|e| e.id == id)
    }

    pub fn session_start(&self) -> i64 {
        self.session_start
    }

    /// Every fight of the current session as one meter, plus the fight in
    /// progress.
    ///
    /// The same panels the dashboard shows for a single pull, asked of the
    /// whole session — which is the only way to see what a build actually does
    /// over an evening rather than over one lucky burn.
    ///
    /// Rate is per second **of combat**, not of wall clock. An evening is
    /// mostly running, buffing and sitting; dividing an evening's damage by an
    /// evening's seconds produces a number that describes nothing. The count
    /// of fights and the combat time come back alongside so the UI can say
    /// what the denominator was.
    pub fn session_summary(&self, zone_only: bool) -> (EncounterSummary, usize, i64) {
        let (_, summary, fights, combat) = self.session_merged(zone_only);
        (summary, fights, combat)
    }

    /// [`Self::session_summary`] with the merged encounter it was taken from,
    /// for the Encounters tab, which opens the session like one fight.
    pub fn session_merged(&self, zone_only: bool) -> (Encounter, EncounterSummary, usize, i64) {
        let zone = self.tracker.current_zone();
        let in_session = |e: &&Encounter| {
            e.start >= self.session_start && (!zone_only || e.zone.as_deref() == zone)
        };
        let mut merged = Encounter {
            id: 0,
            // Deliberately not merged: a span belongs to the fight it was cast
            // in, and a session-wide roll-up has no timeline to draw it on.
            effects: Vec::new(),
            zone: zone.map(str::to_string),
            start: 0,
            end: 0,
            actors: std::collections::HashMap::new(),
            deaths: Vec::new(),
            loot: Vec::new(),
            coin_copper: 0,
            resists: std::collections::HashMap::new(),
            timeline: Vec::new(),
            // A merged view spans many fights, so a mark from one of them
            // would sit at a moment the merged chart does not have.
            marks: Vec::new(),
            timeline_dropped: 0,
            timeline_retained: false,
            // Same reason as the marks above, and `merge_from` clears these
            // anyway: the buckets are indexed from `start`, and a session's
            // start is the evening's, not any fight's.
            dealt_ticks: std::collections::HashMap::new(),
            taken_ticks: Vec::new(),
            ticks_retained: false,
        };
        let mut fights = 0usize;
        let mut combat = 0i64;
        for e in self.encounters.iter().filter(in_session) {
            merged.merge_from(e);
            fights += 1;
            combat += e.duration();
        }
        if let Some(open) = self.tracker.current().filter(|e| in_session(e)) {
            merged.merge_from(open);
            fights += 1;
            combat += open.duration();
        }

        let combat = combat.max(1);
        let mut summary = self.summarise(&merged, true);
        // Re-base every rate on combat time. `summarise` divided by the span
        // from the first pull to the last, which includes everything that was
        // not a fight.
        let span = merged.duration().max(1) as f64;
        let scale = span / combat as f64;
        summary.duration = combat;
        summary.your_dps *= scale;
        summary.your_hps *= scale;
        for row in &mut summary.meter {
            row.dps *= scale;
            row.hps *= scale;
        }
        for g in &mut summary.outgoing_groups {
            g.dps *= scale;
            for a in &mut g.abilities {
                a.dps *= scale;
            }
        }
        summary.title = match (zone_only, zone) {
            (true, Some(z)) => z.to_string(),
            (true, None) => "this zone".to_string(),
            _ => "This session".to_string(),
        };
        (merged, summary, fights, combat)
    }

    /// Every coin this log has moved, by day, zone and kind.
    pub fn coin(&self) -> &norrlog_core::collect::CoinCollector {
        self.record.coin()
    }

    /// Coin taken from corpses during the current session, as each line
    /// said it: during a fight, after one, or with none tracked at all.
    pub fn session_coin(&self) -> u64 {
        self.record
            .coin()
            .by_kind_since(self.session_start)
            .get(&norrlog_core::collect::CoinKind::Corpse)
            .copied()
            .unwrap_or(0)
    }

    /// Produce the current snapshot.
    ///
    /// `recent_limit` bounds the encounter list; the historical browser pages
    /// through the full set via the REST API instead.
    pub fn snapshot(&self, recent_limit: usize) -> Snapshot {
        let now = self.now();

        let stated = self.classes.stated_class(now);
        let classes = self
            .classes
            .current_trio(now, 24 * 3600)
            .into_iter()
            .map(|c: ClassScore| ClassInfo {
                stated: stated == Some(c.class),
                name: c.class.name().to_string(),
                abbrev: c.class.abbrev().to_string(),
                score: c.score,
                share: c.share,
                reasons: c.top_reasons,
            })
            .collect();

        let to_info = |b: norrlog_core::ActiveBuff| BuffInfo {
            spell_id: b.spell_id,
            remaining: b.remaining(now),
            total: b.expires.map(|e| e - b.started),
            overrun: b.overrun(now),
            confidence: b.confidence,
            permanent: b.permanent,
            is_aura: b.is_aura(),
            category: serde_json::to_value(b.category)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_else(|| "other".to_string()),
            mark: b.mark.map(|m| match m {
                BuffMark::Aura => "aura".to_string(),
                BuffMark::Permanent => "permanent".to_string(),
            }),
            refreshes: b.refreshes,
            beneficial: b.beneficial,
            name: b.name,
        };
        let buffs: Vec<BuffInfo> = self
            .resolver
            .active_buffs(now)
            .into_iter()
            .map(to_info)
            .collect();
        let auras: Vec<BuffInfo> = self
            .resolver
            .active_auras(now)
            .into_iter()
            .map(to_info)
            .collect();
        let debuffs = self
            .resolver
            .active_debuffs(now)
            .into_iter()
            .map(to_info)
            .collect();
        let class_panel = self.class_panel(now, &buffs, &auras);

        // Include the fight in progress. Counting only completed encounters
        // leaves every headline figure frozen for the whole of a long boss
        // fight — exactly when they are being watched.
        let in_progress = self.tracker.current();
        let mut totals = Totals {
            encounters: self.encounters.len() + usize::from(in_progress.is_some()),
            ..Default::default()
        };
        totals.sessions = self.sessions();
        totals.played_seconds = self.played_seconds();
        totals.coin_copper = self.coin_from_corpses;
        totals.coin_from_sales_copper = self.coin_from_sales;
        totals.coin_total_copper = self.coin_from_corpses + self.coin_from_sales;
        // The settled fights are summed already; what is left to add is the
        // newest (late loot can still reach it) and the one in progress. A
        // sum that does not match (an engine read back without `adopt`) is
        // not used, and every fight is added instead.
        let mut sums = FightSums::default();
        let unsettled = if self.settled_count < self.encounters.len() {
            sums = self.settled;
            &self.encounters[self.settled_count..]
        } else {
            &self.encounters[..]
        };
        for e in unsettled.iter().chain(in_progress) {
            sums.add(e, &self.player);
        }
        sums.into_totals(&mut totals);

        // The newest encounter carries its meter so the overlay's idle mode can
        // keep the last fight on screen between pulls; the rest stay light,
        // since a full meter per row would bloat every push.
        let recent = self
            .encounters
            .iter()
            .rev()
            .take(recent_limit)
            .enumerate()
            .map(|(i, e)| self.summarise(e, i == 0))
            .collect();

        Snapshot {
            player: self.player.clone(),
            level: {
                let r = self.class_level_report();
                r.effective.unwrap_or_else(|| self.resolver.level())
            },
            level_cap: self.class_levels.cap(),
            levelling: self.class_level_report().levelling,
            zone: self.tracker.current_zone().map(str::to_string),
            zone_place: self
                .tracker
                .current_zone()
                .map(|z| norrlog_core::zone::Zone::parse(z).name),
            classes,
            current: self.tracker.current().map(|e| self.summarise(e, true)),
            recent,
            session_motes: {
                // Cheapest tier first, which is the order they are earned in
                // and the order the desktop panel uses.
                let mut v: Vec<(String, u64)> = self
                    .session_motes
                    .iter()
                    .map(|(k, n)| (k.clone(), *n))
                    .collect();
                v.sort_by(|a, b| mote_tier(&a.0).cmp(&mote_tier(&b.0)).then(a.0.cmp(&b.0)));
                v
            },
            session_motes_total: self.session_motes.values().sum(),
            session_seconds: (self.last_timestamp - self.session_start).max(0),
            buffs,
            auras,
            debuffs,
            on_others: self.on_others.report(now),
            combat_text: self.combat_text.recent(),
            combat_seq: self.combat_text.seq(),
            exp: ExpSummary {
                percent: self.xp_percent(),
                counted_percent: self.exp.current_percent(),
                calibrated: self.xp_bar_applies(),
                kills: self.exp.current_record().kills,
                kills_to_next_level: self.kills_to_next_level(),
                rate_per_hour: self.exp.current_rate_per_hour(now),
                seconds_to_next_level: self.seconds_to_next_level(now),
                aa_earned: self.exp.aa_earned(),
                aa_spent: self.exp.aa_spent_total(),
                aa_unspent: self.exp.aa_unspent(),
                aa_per_hour: self.exp.aa_per_hour(now, AA_RATE_WINDOW),
                aa_potion_charges: self.exp.aa_potion_charges(),
                aa_potion_active: self.exp.aa_potion_likely_active(),
            },
            totals,
            log_time: self.last_timestamp,
            live: self.live,
            log_missing: self.log_missing,
            alerts: self
                .alerts
                .since(self.alerts.seq().saturating_sub(SNAPSHOT_ALERTS)),
            alert_seq: self.alerts.seq(),
            class_panel,
        }
    }
}
