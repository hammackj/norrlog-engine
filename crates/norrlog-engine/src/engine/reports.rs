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

    /// Fights worth keeping between sessions: every significant one you
    /// took part in, with the build that fought it.
    pub fn history_to_persist(&self) -> Vec<crate::stored::StoredEncounter> {
        self.encounters
            .iter()
            .chain(self.tracker.current())
            .filter(|e| e.is_significant() && e.involves_you())
            .map(|e| self.summarise(e, false))
            .map(|e| crate::stored::StoredEncounter {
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
            })
            .collect()
    }

    /// Which game this engine's log is from.
    pub fn game(&self) -> Game {
        self.game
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
            zone: self.tracker.current_zone().map(str::to_string),
            zone_place: self
                .tracker
                .current_zone()
                .map(|z| norrlog_core::zone::Zone::parse(z).name),
            classes,
            current: self.tracker.current().map(|e| self.summarise(e, true)),
            recent,
            session_seconds: (self.last_timestamp - self.session_start).max(0),
            session_motes: self.session_motes().0,
            session_motes_total: self.session_motes().1,
            buffs,
            auras,
            debuffs,
            on_others: self.on_others.report(now),
            combat_text: self.combat_text.recent(),
            combat_seq: self.combat_text.seq(),
            totals,
            log_time: self.last_timestamp,
            live: self.live,
            log_missing: self.log_missing,
            alerts: self
                .alerts
                .since(self.alerts.seq().saturating_sub(SNAPSHOT_ALERTS)),
            alert_seq: self.alerts.seq(),
            class_panel,
            crawl: self.crawls.current(),
            rare_timers: self
                .rare_timers
                .current(self.tracker.current_zone(), self.last_timestamp),
        }
    }
}
