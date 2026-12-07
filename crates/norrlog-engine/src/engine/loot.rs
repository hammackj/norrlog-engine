//! Loot and coin: recent pickups, tallies and item detail.

use super::*;

impl Engine {
    /// Items picked up since `since` that you could still photograph.
    ///
    /// Two filters, each of which exists because the answer is useless
    /// without it:
    ///
    /// * **Ungraded only.** A `+1` is a different tooltip from the item it is
    ///   a roll of, so a screenshot of one is not a screenshot of the other.
    ///   Everywhere else in this program a grade is folded away as noise;
    ///   here it disqualifies the drop outright.
    /// * **Recent.** Bags fill and chat scrolls; an item looted this morning
    ///   is a guess, not a fact. The caller picks the window.
    ///
    /// # What is deliberately *not* filtered
    ///
    /// Fate. This once dropped everything auto-sold or transmuted on pickup,
    /// on the reasoning that you cannot photograph what you no longer have.
    /// That was wrong about the game: the client writes a clickable item link
    /// into chat as it sells, and the link opens the same tooltip. On a
    /// character with auto-sell running it was also almost the whole list —
    /// 111 of the 148 wanted items in one real log had only ever been sold, so
    /// the panel stayed empty through exactly the sessions it existed for.
    ///
    /// [`RecentPickup::held`] carries the distinction instead, because it
    /// changes where you point the camera rather than whether you can.
    ///
    /// One entry per item, carrying the most recent sighting.
    pub fn recent_pickups(&self, since: i64) -> Vec<RecentPickup> {
        use norrlog_core::encounter::LootFate;
        use std::collections::HashMap;
        let mut map: HashMap<String, RecentPickup> = HashMap::new();
        for l in self.all_loot.iter().filter(|l| l.timestamp >= since) {
            if norrlog_core::drops::split_grade(&l.item).1.is_some() {
                continue;
            }
            let key = norrlog_core::drops::match_key(&l.item);
            if key.is_empty() {
                continue;
            }
            let e = map.entry(key).or_insert_with(|| RecentPickup {
                item: l.item.trim().to_string(),
                at: 0,
                count: 0,
                source: None,
                held: false,
                zone: None,
            });
            e.count += l.quantity;
            // Held if any copy inside the window is still yours: two dropped
            // and one auto-sold means you have one to point at.
            e.held |= matches!(l.fate, LootFate::Kept | LootFate::Stored);
            if l.timestamp >= e.at {
                e.at = l.timestamp;
                // The most recent corpse it came off, so the panel names one
                // that is probably still on the ground next to you.
                if l.source.is_some() {
                    e.source = l.source.clone();
                }
                // The place that copy came from, which is the one you can
                // still walk back to and photograph in.
                e.zone = self.zone_at(l.timestamp);
            }
        }
        let mut v: Vec<RecentPickup> = map.into_values().collect();
        v.sort_by_key(|p| std::cmp::Reverse(p.at));
        v
    }

    /// Aggregate every looted item across the log, most recent first.
    /// The whole log's loot. The server always asks for a window, so this
    /// unbounded form exists for the tests.
    #[cfg(test)]
    pub fn loot_tally(&self) -> Vec<LootTally> {
        self.loot_tally_since(None)
    }

    /// Aggregate looted items, most recent first.
    ///
    /// `since` bounds it to one play session; `None` covers the whole log.
    /// Everything known about one item: who dropped it, how often against how
    /// many kills, where, and what it was worth.
    ///
    /// The drop rate's denominator is deaths of that creature inside your own
    /// encounters. That is the honest denominator available — it counts corpses
    /// you were present for, which is what a drop rate from a personal log can
    /// mean. It is not the game's underlying loot table, and a corpse left
    /// unlooted still counts as a kill, so a rate reads low rather than wrong.
    pub fn loot_detail(&self, item: &str) -> Option<LootDetail> {
        use norrlog_core::encounter::LootFate;
        use std::collections::HashMap;
        /// An instance mode and tier, or `None` where no zone was known.
        type Tier = Option<(norrlog_core::zone::Mode, u8)>;

        let wanted = item.to_lowercase();
        let drops: Vec<_> = self
            .all_loot
            .iter()
            .filter(|l| l.item.to_lowercase() == wanted)
            .collect();
        let left: Vec<_> = self
            .all_left
            .iter()
            .filter(|l| l.item.to_lowercase() == wanted)
            .collect();
        // An item never picked up still has a page. It is a normal outcome
        // here — the client has no auto-sell, so most of what drops is left
        // where it fell — and refusing to open it made every such row in the
        // list a dead end.
        if drops.is_empty() && left.is_empty() {
            return None;
        }

        // Deaths per creature in your fights, keyed with the article stripped
        // so "a scaled wolf tracker" from a death line meets the drop
        // tracker's "scaled wolf tracker". Built once, not per source.
        //
        // Counted per tier as well as in all, because a source row is per
        // tier: an Awakened and a Refined goblin are different creatures with
        // different loot, and the rate for each needs its own kills.
        let tier_of = |zone: Option<&String>| {
            zone.map(|z| {
                let z = norrlog_core::zone::Zone::parse(z);
                (z.mode, z.difficulty)
            })
        };
        let mut deaths: HashMap<String, u64> = HashMap::new();
        let mut deaths_in: HashMap<(String, Tier), u64> = HashMap::new();
        for enc in self.encounters.iter().chain(self.tracker.current()) {
            let tier = tier_of(enc.zone.as_ref());
            for d in &enc.deaths {
                if !d.victim.eq_ignore_ascii_case(&self.player) {
                    let key = norrlog_core::drops::canonical_npc(&d.victim).to_lowercase();
                    *deaths_in.entry((key.clone(), tier)).or_default() += 1;
                    *deaths.entry(key).or_default() += 1;
                }
            }
        }

        // Times this item was seen on a corpse and left there, per creature,
        // and where. Keyed with the client's article stripped so it meets the
        // loot rows; the zone is the one the sighting happened in, found the
        // way a pickup's is.
        // Per zone, sightings either way: an item only ever left still
        // dropped somewhere, and a zone count of 0 beside a creature row
        // naming the zone contradicted itself.
        let mut zones: HashMap<String, u64> = HashMap::new();
        let mut left_behind: HashMap<(String, Tier), (String, u64, Vec<String>)> = HashMap::new();
        for l in &left {
            if let Some(src) = &l.source {
                let zone = self.zone_label_at(l.timestamp);
                let e = left_behind
                    .entry((
                        norrlog_core::drops::canonical_npc(src).to_lowercase(),
                        tier_of(zone.as_ref()),
                    ))
                    .or_insert_with(|| (src.clone(), 0, Vec::new()));
                e.1 += 1;
                if let Some(z) = zone {
                    *zones.entry(z.clone()).or_default() += 1;
                    if !e.2.contains(&z) {
                        e.2.push(z);
                    }
                }
            }
        }

        let mut by_mob: HashMap<(String, Tier), LootSource> = HashMap::new();
        let mut stacks: HashMap<u64, u64> = HashMap::new();
        let (mut kept, mut sold, mut stored, mut transmuted) = (0u64, 0u64, 0u64, 0u64);
        let (mut sold_total, mut sales, mut best_sale) = (0u64, 0u64, 0u64);

        for l in &drops {
            *stacks.entry(l.quantity.max(1)).or_default() += 1;
            match l.fate {
                LootFate::Kept => kept += l.quantity,
                LootFate::Sold => sold += l.quantity,
                LootFate::Stored => stored += l.quantity,
                LootFate::Transmuted => transmuted += l.quantity,
            }
            if let Some(c) = l.sold_for_copper {
                sold_total += c;
                sales += 1;
                best_sale = best_sale.max(c);
            }
            // The zone you were in, whether or not a fight was open: the
            // last fight's corpse is looted before that fight closes.
            let zone = self.zone_label_at(l.timestamp);
            if let Some(z) = &zone {
                *zones.entry(z.clone()).or_default() += 1;
            }
            if let Some(src) = &l.source {
                // Keyed the way `left_behind` and `kills` are, article
                // stripped, or a creature both looted and left on would meet
                // itself as two rows.
                let tier = tier_of(zone.as_ref());
                let e = by_mob
                    .entry((norrlog_core::drops::canonical_npc(src).to_lowercase(), tier))
                    .or_insert_with(|| LootSource {
                        mob: src.clone(),
                        drops: 0,
                        left: 0,
                        quantity: 0,
                        kills: 0,
                        rate: None,
                        zones: Vec::new(),
                        last: 0,
                        mode: String::new(),
                        difficulty: 0,
                    });
                e.drops += 1;
                e.quantity += l.quantity;
                e.last = e.last.max(l.timestamp);
                if let Some(z) = zone {
                    if !e.zones.contains(&z) {
                        e.zones.push(z);
                    }
                }
            }
        }

        // A creature you saw drop this and never looted from has no entry in
        // the loot log at all, so it would be missing from a table headed
        // "Dropped by" — which is the very omission this is here to fix.
        for (key, (npc, left, seen_in)) in &left_behind {
            if !by_mob.contains_key(key) {
                by_mob.insert(
                    key.clone(),
                    LootSource {
                        mob: npc.clone(),
                        drops: 0,
                        left: *left,
                        quantity: 0,
                        kills: 0,
                        rate: None,
                        // Where this item was seen on this creature: with no
                        // loot behind the row, every one of them is a sighting
                        // left on the corpse.
                        zones: seen_in.clone(),
                        last: 0,
                        mode: String::new(),
                        difficulty: 0,
                    },
                );
            }
        }

        let mut sources: Vec<LootSource> = by_mob
            .into_iter()
            .map(|((key, tier), mut s)| {
                // The larger of two counts that see different kills. Deaths
                // in your fights include a groupmate's kill you never hit,
                // whose corpse you could still loot; the drop tracker counts
                // only kills you took part in, but also one made outside any
                // open encounter, which the fights never see (the eqparser
                // fork's case, fc4e21b). On the Legends reference log the
                // first runs larger (108 against 75 for one skeleton), so
                // taking the tracker's alone would shrink the denominator and
                // inflate the figure. The larger keeps it a floor.
                //
                // Per tier where the tier is known, from the bestiary, which
                // counts kills by zone variant as the tracker does by name.
                // Where it is not (a drop outside any fight with a zone), the
                // row is about the creature at large and takes the pooled
                // counts, as every row did before tiers were split.
                s.kills = match tier {
                    Some((mode, difficulty)) => deaths_in
                        .get(&(key.clone(), tier))
                        .copied()
                        .unwrap_or(0)
                        .max(self.combat.bestiary().kills_in_tier(&key, mode, difficulty)),
                    None => deaths
                        .get(key.as_str())
                        .copied()
                        .unwrap_or(0)
                        .max(self.combat.drop_tracker().kills_of(&key)),
                };
                if let Some((mode, difficulty)) = tier {
                    s.mode = mode.as_str().to_string();
                    s.difficulty = difficulty;
                }
                // The times you walked away from it are in the drop tracker,
                // not in the loot log — the loot log only ever records what
                // you actually took.
                s.left = left_behind
                    .get(&(key.clone(), tier))
                    .map(|(_, n, _)| *n)
                    .unwrap_or(0);
                s.rate = (s.kills > 0).then(|| (s.drops + s.left) as f64 / s.kills as f64);
                s.zones.sort();
                s
            })
            .collect();
        sources.sort_by(|a, b| {
            (b.drops + b.left)
                .cmp(&(a.drops + a.left))
                .then_with(|| a.mob.cmp(&b.mob))
        });

        let mut zones: Vec<(String, u64)> = zones.into_iter().collect();
        zones.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut stacks: Vec<(u64, u64)> = stacks.into_iter().collect();
        stacks.sort_by_key(|s| s.0);

        Some(LootDetail {
            // Whichever list has it. An item only ever left behind has no
            // loot row to take the spelling from.
            item: drops
                .first()
                .map(|l| l.item.clone())
                .unwrap_or_else(|| left[0].item.clone()),
            total: drops.iter().map(|l| l.quantity).sum(),
            drops: drops.len() as u64,
            left: left.len() as u64,
            // Both lists bound the span. An item picked up once and walked
            // past ten times was seen over the whole of that stretch, and
            // dating it only by the pickup would say it was seen once.
            first_seen: drops
                .iter()
                .map(|l| l.timestamp)
                .chain(left.iter().map(|l| l.timestamp))
                .min()
                .unwrap_or(0),
            last_seen: drops
                .iter()
                .map(|l| l.timestamp)
                .chain(left.iter().map(|l| l.timestamp))
                .max()
                .unwrap_or(0),
            sources,
            zones,
            kept,
            sold,
            stored,
            transmuted,
            sold_total_copper: sold_total,
            sales,
            best_sale_copper: best_sale,
            buy_price_copper: self
                .trades
                .report()
                .prices
                .iter()
                .find(|p| p.item.eq_ignore_ascii_case(item))
                .map(|p| p.unit_copper),
            stacks,
        })
    }

    pub fn loot_tally_since(&self, since: Option<i64>) -> Vec<LootTally> {
        use std::collections::HashMap;
        let mut map: HashMap<String, LootTally> = HashMap::new();
        {
            for l in self
                .all_loot
                .iter()
                .filter(|l| since.is_none_or(|s| l.timestamp >= s))
            {
                let t = map.entry(l.item.clone()).or_insert_with(|| LootTally {
                    item: l.item.clone(),
                    count: 0,
                    left: 0,
                    sources: Vec::new(),
                    last_seen: 0,
                    sold_total_copper: 0,
                    kept: 0,
                    sold: 0,
                    stored: 0,
                    transmuted: 0,
                    stored_in: Vec::new(),
                    transmuted_into: Vec::new(),
                });
                t.count += l.quantity;
                t.last_seen = t.last_seen.max(l.timestamp);
                t.sold_total_copper += l.sold_for_copper.unwrap_or(0);
                use norrlog_core::encounter::LootFate;
                match l.fate {
                    LootFate::Kept => t.kept += l.quantity,
                    LootFate::Sold => t.sold += l.quantity,
                    LootFate::Stored => t.stored += l.quantity,
                    LootFate::Transmuted => t.transmuted += l.quantity,
                }
                if let Some(d) = &l.destination {
                    let bucket = match l.fate {
                        LootFate::Transmuted => &mut t.transmuted_into,
                        _ => &mut t.stored_in,
                    };
                    if !bucket.contains(d) {
                        bucket.push(d.clone());
                    }
                }
                if let Some(src) = &l.source {
                    if !t.sources.contains(src) {
                        t.sources.push(src.clone());
                    }
                }
            }
        }
        // Items left on a corpse, folded in on the same key. An item never
        // picked up gets a row of its own: it is something the log saw drop,
        // and leaving it out is what made this list describe the player's
        // taste rather than the creatures' loot.
        for l in self
            .all_left
            .iter()
            .filter(|l| since.is_none_or(|s| l.timestamp >= s))
        {
            let t = map.entry(l.item.clone()).or_insert_with(|| LootTally {
                item: l.item.clone(),
                count: 0,
                left: 0,
                sources: Vec::new(),
                last_seen: 0,
                sold_total_copper: 0,
                kept: 0,
                sold: 0,
                stored: 0,
                transmuted: 0,
                stored_in: Vec::new(),
                transmuted_into: Vec::new(),
            });
            t.left += 1;
            t.last_seen = t.last_seen.max(l.timestamp);
            if let Some(src) = &l.source {
                if !t.sources.contains(src) {
                    t.sources.push(src.clone());
                }
            }
        }

        let mut v: Vec<LootTally> = map.into_values().collect();
        // Newest first; a chest's items all land in the same second, so the
        // name breaks the tie, or the order is the HashMap's and changes on
        // every start.
        v.sort_by(|a, b| {
            b.last_seen
                .cmp(&a.last_seen)
                .then_with(|| a.item.cmp(&b.item))
        });
        v
    }
}
