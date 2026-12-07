//! Charms: what broke them, and spans of effects on targets.

use super::*;

impl Engine {
    /// Whether a named effect wearing off a creature ends its charm.
    ///
    /// True for a charm spell, and also when the database has never heard of
    /// the spell — without the data to rule it out, ending the charm is the
    /// safer error, since the alternative credits an enemy's own damage to
    /// you. A spell that is known and is not a charm leaves the charm alone.
    pub(super) fn fading_effect_ends_a_charm(&self, spell: &str) -> bool {
        let db = self.resolver.db();
        let base = norrlog_core::spell::base_spell_name(spell);
        let candidates = db.candidates_for_name(base);
        if candidates.is_empty() {
            return true;
        }
        candidates
            .iter()
            .filter_map(|id| db.get(*id))
            .any(|sp| sp.is_charm)
    }

    /// Whether a spell name, with or without its rank, is a charm.
    pub(super) fn spell_is_charm(&self, spell: &str) -> bool {
        let db = self.resolver.db();
        db.candidates_for_name(norrlog_core::spell::base_spell_name(spell))
            .iter()
            .filter_map(|id| db.get(*id))
            .any(|sp| sp.is_charm)
    }

    pub(super) fn note_charm_failure(
        &mut self,
        at: i64,
        target: &str,
        kind: &'static str,
        spell: &str,
    ) {
        self.charm_failures.push(CharmFailure {
            at,
            target: target.to_string(),
            kind,
            spell: spell.to_string(),
        });
        // Bound the list, but do not age it here: pruning against the newest
        // failure's own timestamp means a lone entry never expires, because
        // nothing later ever arrives to push it out. Age is applied when the
        // report is read, against the current time.
        if self.charm_failures.len() > CHARM_FAILURE_MAX {
            let excess = self.charm_failures.len() - CHARM_FAILURE_MAX;
            self.charm_failures.drain(0..excess);
        }
        // Two of the three failure lines name nobody and no spell, so a text
        // rule on them could not say what failed. This one can.
        self.alerts
            .on_signal(at, Signal::CharmResisted { target, how: kind });
    }

    /// You, or a name the client has positively said is a person; see
    /// [`norrlog_core::collect::CombatCollector::is_person`].
    pub(super) fn is_a_player(&self, name: &str) -> bool {
        self.combat.is_person(name)
    }

    /// Charm state and recent failures.
    pub fn charm_report(&self) -> CharmReport {
        let now = self.now();
        let cur = self.tracker.current();
        // Aged here rather than on insert: the overlay must go quiet on its
        // own after a fight, not sit showing a resist from hours ago because
        // it happened to be the last one.
        let mut failures: Vec<CharmFailure> = self
            .charm_failures
            .iter()
            .filter(|f| now - f.at <= CHARM_FAILURE_WINDOW)
            .cloned()
            .collect();
        failures.reverse();
        CharmReport {
            recent_failures: failures.iter().filter(|f| now - f.at <= 60).count(),
            // The live set, not the encounter's `charmed_by_you` flag: that one
            // is sticky on purpose, so reading it here listed every creature
            // charmed during the fight and cleared none of them on a break.
            charmed: self.tracker.charmed_now(),
            uptime: cur.map(|e| e.charm_uptime()).unwrap_or(0.0),
            breaks: cur.map(|e| e.charm_breaks()).unwrap_or(0),
            failures,
        }
    }

    /// Record a duration effect of yours landing on a creature.
    ///
    /// The phrase alone is not enough to name the spell — several share one,
    /// which is the whole reason charm detection pairs the text with a cast —
    /// so the same pairing is required here: the spell must be one you cast
    /// within the resolver's association window. Without that a mob slowing
    /// itself, or a groupmate's slow, would be recorded as yours.
    ///
    /// Only effects with a real duration are kept. An instant detrimental has
    /// no span to draw, and drawing it as a zero-length bar would say the
    /// opposite of what it means.
    pub(super) fn note_effect_on_target(&mut self, timestamp: i64, body: &str) {
        let Some((target, span)) =
            self.resolver
                .db()
                .split_landing_on_other(body)
                .and_then(|(t, ids)| {
                    self.resolve_span(timestamp, ids)
                        .map(|s| (t.to_string(), s))
                })
        else {
            return;
        };
        let (name, seconds, category) = span;
        self.tracker
            .note_effect(timestamp, timestamp + seconds, &name, &target, &category);
        self.on_others
            .landed(timestamp, timestamp + seconds, &name, &target, &category);
    }

    /// The same, for lines the parser already split for us.
    ///
    /// Most landing phrases never reach [`Self::note_effect_on_target`],
    /// because they are not `Unknown`: `staggers` is one of a handful the
    /// parser recognises as an emote, and `'s eyes glaze over.` has a rule of
    /// its own for charm detection. They are landings all the same.
    pub(super) fn note_effect_landed(&mut self, timestamp: i64, target: &str, phrase: &str) {
        // With and without the leading space: the spell file keeps it on some
        // phrases (`'s eyes glaze over.`) and not others (`staggers.`), and an
        // emote hands us the words with neither the space nor the full stop.
        let db = self.resolver.db();
        let ids = [phrase, phrase.trim_start()]
            .into_iter()
            .map(|p| db.candidates_for_landing_on_other(p))
            .find(|ids| !ids.is_empty())
            .unwrap_or(&[]);
        let Some((name, seconds, category)) = self.resolve_span(timestamp, ids) else {
            return;
        };
        self.tracker
            .note_effect(timestamp, timestamp + seconds, &name, target, &category);
        self.on_others
            .landed(timestamp, timestamp + seconds, &name, target, &category);
    }

    /// Pick the spell behind a landing, and how long it should run.
    ///
    /// The phrase alone is not enough to name the spell — `staggers.` belongs
    /// to nearly six hundred of them, which is the whole reason charm
    /// detection pairs the text with a cast — so the same pairing is required
    /// here: the spell must be one you cast within the resolver's association
    /// window. Without that, a mob slowing itself or a groupmate's slow would
    /// be recorded as yours.
    ///
    /// The order of the tests is load-bearing. Six hundred candidates on a
    /// line that appears thousands of times over a log is enough for this to
    /// matter: the two field comparisons reject nearly all of them and cost
    /// nothing, `cast_recently` searches, and building the category string is
    /// left until there is a winner to build it for.
    pub(super) fn resolve_span(
        &self,
        timestamp: i64,
        ids: &[u32],
    ) -> Option<(String, i64, String)> {
        let db = self.resolver.db();
        let level = self.resolver.level();
        // The rank you cast, when it is among the candidates, is the one that
        // landed, and its siblings are out even if they last longer: "Harm
        // Touch VI" is instant and "Harm Touch XII" is a 36 s dot under the
        // same phrase, and matching on the base name drew a 36 s bar for a
        // spell with no duration at the rank cast. Found from the few recent
        // casts rather than by testing every candidate. `ids` is sorted.
        let exact: Vec<u32> = self
            .resolver
            .recent_cast_names(timestamp)
            .flat_map(|n| db.candidates_for_name(n).iter().copied())
            .filter(|id| ids.binary_search(id).is_ok())
            .collect();
        let pool: &[u32] = if exact.is_empty() { ids } else { &exact };
        let best = pool
            .iter()
            .filter_map(|id| db.get(*id))
            // Only effects with a real duration. An instant has no span to
            // draw, and a zero-length bar would say the opposite of what it
            // means; a permanent has no end worth drawing on one fight.
            .filter(|sp| sp.is_timed_buff() && !sp.is_permanent())
            .filter(|sp| !exact.is_empty() || self.resolver.cast_recently(timestamp, &sp.name))
            // Longest of the candidates you cast: ranks of one spell share a
            // phrase, and the one still in your book is the longer. Candidates
            // are in id order, so a tie goes the same way every run.
            .max_by_key(|sp| sp.duration_seconds(level))?;
        let seconds = best.duration_seconds(level);
        if seconds <= 0 {
            return None;
        }
        let category = serde_json::to_value(best.category())
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "other".to_string());
        Some((best.name.clone(), seconds, category))
    }

    /// Whether a landing on someone else was a charm you cast.
    ///
    /// Requires both that the text belongs to a charm spell and that you cast
    /// that same spell within the resolver's association window — the pairing
    /// is what disambiguates a charm from a mez sharing the phrase.
    pub(super) fn landed_effect_is_your_charm(&self, timestamp: i64, text: &str) -> bool {
        self.charm_among(
            timestamp,
            self.resolver.db().candidates_for_landing_on_other(text),
        )
    }

    /// Whether any of these spells is a charm you cast within the resolver's
    /// association window.
    pub(super) fn charm_among(&self, timestamp: i64, ids: &[u32]) -> bool {
        ids.iter()
            .filter_map(|id| self.resolver.db().get(*id))
            .any(|sp| sp.is_charm && self.resolver.cast_recently(timestamp, &sp.name))
    }
}
