//! Loot and coin: tallies, item detail, motes and where you were.

use super::*;

impl Engine {
    /// The whole log's loot. The server always asks for a window, so this
    /// unbounded form exists for the tests.
    #[cfg(test)]
    pub fn loot_tally(&self) -> Vec<LootTally> {
        self.loot_tally_since(None)
    }

    /// Looted and left items, most recent first; `since` bounds it to one
    /// play session, `None` covers the whole log.
    pub fn loot_tally_since(&self, since: Option<i64>) -> Vec<LootTally> {
        loot_tally(&[&self.sightings()], since)
    }

    /// Everything this log knows about one item.
    pub fn loot_detail(&self, item: &str) -> Option<LootDetail> {
        loot_detail(&[&self.sightings()], item)
    }

    /// A cheap stamp of what [`Engine::sightings`], the coin and the Sky
    /// tracker hold: it changes whenever any of them could have, so a caller
    /// keeping them can skip writing what has not moved.
    pub fn loot_stamp(&self) -> String {
        let coin: u64 = self.coin.totals().values().map(|c| c.times).sum();
        format!(
            "{}:{}:{}:{}:{}",
            self.all_loot.len(),
            self.all_left.len(),
            self.encounters.len(),
            coin,
            self.sky.turn_in_log().len(),
        ) + &format!(
            ":{}:{}:{}:b{}:{}",
            self.crawls.runs().len(),
            self.level_log.len(),
            self.lockouts.size(),
            self.bestiary.size(),
            self.considers.len()
        ) + &format!(":c{}", self.crawl_stamp())
    }

    /// What the crawl runs gave besides their count: their kills and
    /// experience lines, so a stored run is written again once it carries
    /// them.
    fn crawl_stamp(&self) -> u64 {
        self.crawls
            .runs()
            .iter()
            .map(|r| {
                u64::from(r.kills)
                    + u64::from(r.xp_gains)
                    + r.items
                    + r.sold_coin
                    + u64::from(r.rare_kills)
            })
            .sum()
    }

    /// What this log saw drop, taken or left, with where, and the deaths in
    /// its fights: what [`loot_tally`] and [`loot_detail`] read, and what a
    /// caller keeps to combine logs (an alias's, say) with this one.
    pub fn sightings(&self) -> Sightings {
        use std::collections::HashMap;
        let mut kills: HashMap<(String, Option<String>), u64> = HashMap::new();
        for enc in self.encounters.iter().chain(self.tracker.current()) {
            for d in &enc.deaths {
                if !d.victim.eq_ignore_ascii_case(&self.player) {
                    let key = norrlog_core::items::canonical_npc(&d.victim).to_lowercase();
                    *kills.entry((key, enc.zone.clone())).or_default() += 1;
                }
            }
        }
        Sightings {
            loot: self
                .all_loot
                .iter()
                .map(|l| LootSighting {
                    zone: self.zone_label_at(l.timestamp),
                    record: l.clone(),
                })
                .collect(),
            left: self
                .all_left
                .iter()
                .map(|l| LeftSighting {
                    zone: self.zone_label_at(l.timestamp),
                    record: l.clone(),
                })
                .collect(),
            kills: kills
                .into_iter()
                .map(|((creature, zone), count)| KillCount {
                    creature,
                    zone,
                    count,
                })
                .collect(),
        }
    }

    /// Where you were at `ts`: the place name, mode and tier stripped.
    pub fn zone_at(&self, ts: i64) -> Option<String> {
        self.zone_log
            .iter()
            .rev()
            .find(|(at, _, _)| *at <= ts)
            .map(|(_, z, _)| z.clone())
    }

    /// [`Engine::zone_at`] as the client wrote it, mode and tier included.
    fn zone_label_at(&self, ts: i64) -> Option<String> {
        self.zone_log
            .iter()
            .rev()
            .find(|(at, _, _)| *at <= ts)
            .map(|(_, _, l)| l.clone())
    }

    /// Every coin moved in the log, by day, zone and kind.
    pub fn coin(&self) -> &norrlog_core::coin::CoinCollector {
        &self.coin
    }

    /// Coin taken from corpses during the current session.
    pub fn session_coin(&self) -> u64 {
        self.coin
            .by_kind_since(self.session_start)
            .get(&norrlog_core::coin::CoinKind::Corpse)
            .copied()
            .unwrap_or(0)
    }

    /// The level a crawl completing now was run at: the last `/who` or
    /// `Welcome to level N!` in this log. Not the stored class levels: a
    /// log of an alias with no level line of its own read those, which held
    /// a loadout levelled the day after the run. None where the log has
    /// stated no level yet; a caller with the character's other logs can
    /// fill it from theirs (see [`norrlog_core::crawl::level_at`]).
    fn crawl_level(&self) -> Option<u32> {
        self.level_log.last().map(|(_, l)| *l)
    }

    /// Every level this log stated, oldest first, with its time.
    pub fn level_log(&self) -> &[(i64, u32)] {
        &self.level_log
    }

    /// Note a level this log stated.
    pub(super) fn note_level(&mut self, at: i64, level: u32) {
        self.note_bestiary_level(level);
        if self.level_log.last().map(|(_, l)| *l) != Some(level) {
            self.level_log.push((at, level));
        }
    }

    /// Raid kills, void rewards and their tasks, as this log saw them.
    pub fn lockouts(&self) -> &norrlog_core::lockout::LockoutTracker {
        &self.lockouts
    }

    /// The lockout grid as of `now` (on the log's clock), over this log and
    /// `others` (the character's other logs' trackers).
    pub fn lockout_report(
        &self,
        now: i64,
        others: &[&norrlog_core::lockout::LockoutTracker],
    ) -> norrlog_core::lockout::LockoutReport {
        let mut all = self.lockouts.clone();
        for o in others {
            all.merge(o);
        }
        let mut r = all.report(now);
        r.current_build = self.build_label(now);
        r
    }

    /// Every dungeon crawl this log saw completed, oldest first.
    pub fn crawl_runs(&self) -> Vec<norrlog_core::crawl::CrawlRun> {
        self.crawls.runs()
    }

    /// Motes looted this session, lowest tier first, with the total.
    pub fn session_motes(&self) -> (Vec<(String, u64)>, u64) {
        let mut v: Vec<(String, u64)> = self
            .session_motes
            .iter()
            .map(|(k, n)| (k.clone(), *n))
            .collect();
        v.sort_by(|a, b| norrlog_core::crawl::mote_order(&a.0, &b.0));
        let total = v.iter().map(|(_, n)| n).sum();
        (v, total)
    }

    /// Loot, coin, motes and the Sky quests, from one line.
    pub(super) fn note_loot(&mut self, entry: &LogEntry) {
        let at = entry.timestamp;
        self.coin.on_entry(entry, self.tracker.current_zone());
        // Taken out so the level can be asked of the engine on completion.
        let mut crawls = std::mem::take(&mut self.crawls);
        crawls.set_you(&self.player);
        crawls.on_entry(entry, || self.crawl_level());
        self.crawls = crawls;
        match &entry.event {
            Event::Loot {
                item,
                quantity,
                disposition,
                ..
            } => {
                // `on_looted` has just made the record.
                if let Some(rec) = self.last_loot.clone() {
                    self.all_loot.push(rec);
                }
                if is_mote(item) && at >= self.session_start {
                    *self.session_motes.entry(item.clone()).or_default() += *quantity;
                }
                self.sky.on_looted(item, *quantity, disposition);
            }
            Event::LootLeft {
                item,
                source: Some(src),
                ..
            } => {
                self.all_left.push(LeftRecord {
                    timestamp: at,
                    item: item.clone(),
                    source: Some(src.display(&self.player)),
                });
            }
            Event::ZoneChange { zone } => {
                let place = norrlog_core::zone::Zone::parse(zone).name;
                if self.zone_log.last().map(|(_, _, l)| l.as_str()) != Some(zone.as_str()) {
                    self.zone_log.push((at, place, zone.clone()));
                }
                // A trade window does not survive a zone change.
                self.sky.clear_offers();
            }
            Event::LoggedOn => self.sky.clear_offers(),
            Event::Chat {
                speaker,
                channel,
                message,
            } if channel.eq_ignore_ascii_case("say") || channel.eq_ignore_ascii_case("says") => {
                if speaker.is_you() {
                    self.sky.on_say(at, message);
                } else {
                    let who = speaker.display(&self.player);
                    self.sky.on_giver_line(at, &who, message);
                }
            }
            Event::TradeOffer {
                item,
                quantity,
                npc,
            } => self.sky.on_offer(npc, item, *quantity),
            Event::TradeComplete { npc } => self.sky.on_trade_complete(at, npc),
            Event::ItemGranted { item } => self.lockouts.on_item_granted(at, item),
            Event::TaskAssigned { task } => self.lockouts.on_task_assigned(at, task),
            Event::TaskUpdated { task } => self.lockouts.on_task_updated(at, task),
            _ => {}
        }
    }
}

/// An item seen on a corpse and deliberately not taken.
///
/// No quantity: the client does not say how many were lying there, only that
/// the item was.
#[derive(serde::Deserialize, Debug, Clone, Serialize)]
pub struct LeftRecord {
    pub timestamp: i64,
    pub item: String,
    pub source: Option<String>,
}

use norrlog_core::crawl::is_mote;

/// What one log saw drop and die: its loot, what was left on corpses, and
/// the deaths in its fights, each with the zone as the client labelled it.
/// See [`Engine::sightings`].
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
pub struct Sightings {
    pub loot: Vec<LootSighting>,
    pub left: Vec<LeftSighting>,
    pub kills: Vec<KillCount>,
}

/// An item taken, and the zone label it was taken in.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct LootSighting {
    pub record: norrlog_core::encounter::LootRecord,
    pub zone: Option<String>,
}

/// An item left on a corpse, and the zone label it was seen in.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct LeftSighting {
    pub record: LeftRecord,
    pub zone: Option<String>,
}

/// Deaths of one creature (its name without the article, lowercased) in one
/// zone label, inside fights.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct KillCount {
    pub creature: String,
    pub zone: Option<String>,
    pub count: u64,
}

/// An instance mode and tier, or `None` where no zone was known.
type Tier = Option<(norrlog_core::zone::Mode, u8)>;

fn tier_of(zone: Option<&str>) -> Tier {
    zone.map(|z| {
        let z = norrlog_core::zone::Zone::parse(z);
        (z.mode, z.difficulty)
    })
}

/// Looted and left items across `logs`, newest first; `since` bounds it.
///
/// An item never picked up gets a row of its own: it is something the log
/// saw drop, and leaving it out made the list describe the player's taste
/// rather than the creatures' loot.
pub fn loot_tally(logs: &[&Sightings], since: Option<i64>) -> Vec<LootTally> {
    use norrlog_core::encounter::LootFate;
    use std::collections::HashMap;
    let blank = |item: &str| LootTally {
        item: item.to_string(),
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
    };
    let mut map: HashMap<String, LootTally> = HashMap::new();
    let within = |ts: i64| since.is_none_or(|s| ts >= s);
    for l in logs
        .iter()
        .flat_map(|s| &s.loot)
        .map(|l| &l.record)
        .filter(|l| within(l.timestamp))
    {
        let t = map.entry(l.item.clone()).or_insert_with(|| blank(&l.item));
        t.count += l.quantity;
        t.last_seen = t.last_seen.max(l.timestamp);
        t.sold_total_copper += l.sold_for_copper.unwrap_or(0);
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
    for l in logs
        .iter()
        .flat_map(|s| &s.left)
        .map(|l| &l.record)
        .filter(|l| within(l.timestamp))
    {
        let t = map.entry(l.item.clone()).or_insert_with(|| blank(&l.item));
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
    // name breaks the tie.
    v.sort_by(|a, b| {
        b.last_seen
            .cmp(&a.last_seen)
            .then_with(|| a.item.cmp(&b.item))
    });
    v
}

/// Everything `logs` know about one item: who dropped it, how often against
/// how many kills, where, and what it was worth.
///
/// The rate's denominator is deaths of that creature inside fights the logs
/// hold: a corpse left unopened still counts, and a kill outside any fight
/// does not, so a rate reads low rather than wrong.
pub fn loot_detail(logs: &[&Sightings], item: &str) -> Option<LootDetail> {
    use norrlog_core::encounter::LootFate;
    use norrlog_core::items::canonical_npc;
    use std::collections::HashMap;

    let wanted = item.to_lowercase();
    let drops: Vec<&LootSighting> = logs
        .iter()
        .flat_map(|s| &s.loot)
        .filter(|l| l.record.item.to_lowercase() == wanted)
        .collect();
    let left: Vec<&LeftSighting> = logs
        .iter()
        .flat_map(|s| &s.left)
        .filter(|l| l.record.item.to_lowercase() == wanted)
        .collect();
    if drops.is_empty() && left.is_empty() {
        return None;
    }

    // Deaths per creature, in all and per tier: a creature at two tiers is
    // two creatures with different loot.
    let mut deaths: HashMap<String, u64> = HashMap::new();
    let mut deaths_in: HashMap<(String, Tier), u64> = HashMap::new();
    for k in logs.iter().flat_map(|s| &s.kills) {
        *deaths_in
            .entry((k.creature.clone(), tier_of(k.zone.as_deref())))
            .or_default() += k.count;
        *deaths.entry(k.creature.clone()).or_default() += k.count;
    }

    // Per zone, sightings either way.
    let mut zones: HashMap<String, u64> = HashMap::new();
    let mut left_behind: HashMap<(String, Tier), (String, u64, Vec<String>)> = HashMap::new();
    for l in &left {
        if let Some(src) = &l.record.source {
            let e = left_behind
                .entry((
                    canonical_npc(src).to_lowercase(),
                    tier_of(l.zone.as_deref()),
                ))
                .or_insert_with(|| (src.clone(), 0, Vec::new()));
            e.1 += 1;
            if let Some(z) = &l.zone {
                *zones.entry(z.clone()).or_default() += 1;
                if !e.2.contains(z) {
                    e.2.push(z.clone());
                }
            }
        }
    }

    let blank = |mob: &str| LootSource {
        mob: mob.to_string(),
        drops: 0,
        left: 0,
        quantity: 0,
        kills: 0,
        rate: None,
        zones: Vec::new(),
        last: 0,
        mode: String::new(),
        difficulty: 0,
    };
    let mut by_mob: HashMap<(String, Tier), LootSource> = HashMap::new();
    let mut stacks: HashMap<u64, u64> = HashMap::new();
    let (mut kept, mut sold, mut stored, mut transmuted) = (0u64, 0u64, 0u64, 0u64);
    let (mut sold_total, mut sales, mut best_sale) = (0u64, 0u64, 0u64);
    for s in &drops {
        let l = &s.record;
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
        if let Some(z) = &s.zone {
            *zones.entry(z.clone()).or_default() += 1;
        }
        if let Some(src) = &l.source {
            let e = by_mob
                .entry((
                    canonical_npc(src).to_lowercase(),
                    tier_of(s.zone.as_deref()),
                ))
                .or_insert_with(|| blank(src));
            e.drops += 1;
            e.quantity += l.quantity;
            e.last = e.last.max(l.timestamp);
            if let Some(z) = &s.zone {
                if !e.zones.contains(z) {
                    e.zones.push(z.clone());
                }
            }
        }
    }
    // A creature seen dropping this and never looted from still belongs
    // under "Dropped by".
    for (key, (npc, _, seen_in)) in &left_behind {
        by_mob.entry(key.clone()).or_insert_with(|| LootSource {
            zones: seen_in.clone(),
            ..blank(npc)
        });
    }

    let mut sources: Vec<LootSource> = by_mob
        .into_iter()
        .map(|((key, tier), mut s)| {
            s.kills = match tier {
                Some(_) => deaths_in.get(&(key.clone(), tier)).copied().unwrap_or(0),
                None => deaths.get(key.as_str()).copied().unwrap_or(0),
            };
            if let Some((mode, difficulty)) = tier {
                s.mode = mode.as_str().to_string();
                s.difficulty = difficulty;
            }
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
    let times = || {
        drops
            .iter()
            .map(|l| l.record.timestamp)
            .chain(left.iter().map(|l| l.record.timestamp))
    };
    Some(LootDetail {
        item: drops
            .first()
            .map(|l| l.record.item.clone())
            .unwrap_or_else(|| left[0].record.item.clone()),
        total: drops.iter().map(|l| l.record.quantity).sum(),
        drops: drops.len() as u64,
        left: left.len() as u64,
        first_seen: times().min().unwrap_or(0),
        last_seen: times().max().unwrap_or(0),
        sources,
        zones,
        kept,
        sold,
        stored,
        transmuted,
        sold_total_copper: sold_total,
        sales,
        best_sale_copper: best_sale,
        stacks,
    })
}
