//! The bestiary: what each creature this log fought was like, and what was
//! seen on its corpse. See [`norrlog_core::bestiary`] for what is kept and
//! why.

use super::*;
use norrlog_core::bestiary::{
    BestiaryReport, CastSeen, ConsiderSeen, HealthSample, NpcDrop, NpcProfile, Swing,
};
use norrlog_core::event::{Actor, DamageKind};

impl Engine {
    /// Whether `name` is you, someone the log has shown to be a person, a
    /// mercenary or a pet, or a name the user marked: none of them belongs in
    /// the bestiary. Anything else that fights is taken for a creature.
    fn not_a_creature(&self, name: &str) -> bool {
        name.eq_ignore_ascii_case(&self.player)
            || name.eq_ignore_ascii_case("you")
            || self.people.contains(&name.to_lowercase())
            || self.roster.role(name).is_some()
            || self.actor_marks.contains_key(&name.to_lowercase())
    }

    fn creature<'a>(&self, actor: &'a Actor) -> Option<&'a str> {
        match actor {
            Actor::Named(n) if !self.not_a_creature(n) => Some(n),
            _ => None,
        }
    }

    /// What one line says about a creature. Kills are credited in
    /// `on_death`, where the fight that proves you took part is known.
    pub(super) fn note_bestiary(&mut self, entry: &LogEntry) {
        let at = entry.timestamp;
        match &entry.event {
            Event::Targeted {
                name: Actor::Named(n),
                kind,
            } if kind.eq_ignore_ascii_case("player") => {
                self.people.insert(n.to_lowercase());
            }
            Event::Damage {
                source,
                target,
                amount,
                kind,
                ability,
                damage_type,
                ..
            } => {
                if let Some(npc) = self.creature(target) {
                    let npc = npc.to_string();
                    self.bestiary.on_damage_to(at, &npc, *amount);
                }
                if let Some(npc) = self.creature(source) {
                    let npc = npc.to_string();
                    let on_you = target.is_you();
                    match (kind, ability.as_deref()) {
                        (DamageKind::DirectSpell, Some(spell)) => self.bestiary.on_npc_cast(
                            at,
                            &npc,
                            spell,
                            CastSeen::Landed {
                                amount: *amount,
                                element: damage_type.as_deref(),
                            },
                            on_you,
                        ),
                        (DamageKind::DamageOverTime, Some(spell)) => self.bestiary.on_npc_cast(
                            at,
                            &npc,
                            spell,
                            CastSeen::Tick { amount: *amount },
                            on_you,
                        ),
                        (DamageKind::Melee, _) if on_you => {
                            self.bestiary.on_swing(at, &npc, Swing::Hit(*amount))
                        }
                        _ => {}
                    }
                }
            }
            // Filed only against something already on record as having
            // fought.
            Event::CastStart { source, spell, .. } => {
                if let Some(npc) = self.creature(source) {
                    let npc = npc.to_string();
                    self.bestiary
                        .on_npc_cast(at, &npc, spell, CastSeen::Announced, false);
                }
            }
            Event::Miss { source, target, .. } if target.is_you() => {
                if let Some(npc) = self.creature(source) {
                    let npc = npc.to_string();
                    self.bestiary.on_swing(at, &npc, Swing::Missed);
                }
            }
            Event::Avoided { source, target, .. } if target.is_you() => {
                if let Some(npc) = self.creature(source) {
                    let npc = npc.to_string();
                    self.bestiary.on_swing(at, &npc, Swing::Avoided);
                }
            }
            Event::Consider {
                name, level, rare, ..
            } => {
                let e = self
                    .considers
                    .entry(norrlog_core::bestiary::consider_key(name))
                    .or_default();
                *e.0.entry(*level).or_default() += 1;
                e.1 |= *rare;
            }
            Event::StanceChanged { stance } => self.bestiary.on_stance(stance),
            Event::ZoneChange { zone } => self.bestiary.on_zone(zone),
            Event::Death {
                victim,
                killer: Some(Actor::Named(k)),
                ..
            } if victim.is_you() => self.bestiary.on_your_death(at, k),
            _ => {}
        }
    }

    /// The level you are at now, for the melee pairings.
    pub(super) fn note_bestiary_level(&mut self, level: u32) {
        self.bestiary.on_level(level);
    }

    /// A creature a consider called rare died: in your own instance, its
    /// respawn is timed.
    pub(super) fn note_rare(&mut self, entry: &LogEntry) {
        let Event::Death {
            victim: Actor::Named(name),
            ..
        } = &entry.event
        else {
            return;
        };
        let rare = self
            .considers
            .get(&norrlog_core::bestiary::consider_key(name))
            .is_some_and(|c| c.1);
        if rare {
            self.crawls.on_rare_kill(entry.timestamp);
        }
        if let (true, Some(zone)) = (rare, self.tracker.current_zone()) {
            let zone = zone.to_string();
            self.rare_timers.on_kill(entry.timestamp, &zone, name);
        }
    }

    /// A creature you took part in killing.
    pub(super) fn note_bestiary_kill(&mut self, at: i64, name: &str) {
        if !self.not_a_creature(name) {
            self.bestiary.on_kill(at, name);
        }
    }

    /// Every creature this log fought, with the levels considers showed.
    /// Drops are not in it: they are joined by [`attach_drops`] over every
    /// log being read together.
    pub fn bestiary_report(&self) -> BestiaryReport {
        let mut r = self.bestiary.report();
        norrlog_core::bestiary::attach_considers(&mut r.npcs, &self.considers);
        r
    }

    /// Every health measurement, for merging with other logs'.
    pub fn bestiary_health_samples(&self) -> Vec<HealthSample> {
        self.bestiary.health_samples()
    }

    /// What considers in this log said, for merging with other logs'.
    pub fn considers_seen(&self) -> &ConsiderSeen {
        &self.considers
    }
}

/// Fill each profile's drops from what `logs` saw on corpses: matched on the
/// creature (article off, case folded) and the zone's place, mode and tier,
/// with the profile's kills as the denominator.
pub fn attach_drops(npcs: &mut [NpcProfile], logs: &[&Sightings]) {
    use norrlog_core::items::canonical_npc;
    use norrlog_core::zone::{Mode, Zone};
    use std::collections::HashMap;
    type Key = (String, String, Mode, u8);
    let key_of = |npc: &str, zone: &str| -> Key {
        let z = Zone::parse(zone);
        (
            canonical_npc(npc).to_lowercase(),
            z.name.to_lowercase(),
            z.mode,
            z.difficulty,
        )
    };
    let mut seen: HashMap<Key, HashMap<String, NpcDrop>> = HashMap::new();
    fn slot<'a>(
        seen: &'a mut HashMap<Key, HashMap<String, NpcDrop>>,
        key: Key,
        item: &str,
    ) -> &'a mut NpcDrop {
        let base = norrlog_core::items::canonical_item(item).to_string();
        seen.entry(key)
            .or_default()
            .entry(base.to_lowercase())
            .or_insert_with(|| NpcDrop {
                item: base,
                ..Default::default()
            })
    }
    for s in logs.iter().flat_map(|s| &s.loot) {
        let (Some(src), Some(zone)) = (&s.record.source, &s.zone) else {
            continue;
        };
        let d = slot(&mut seen, key_of(src, zone), &s.record.item);
        d.taken += 1;
        d.quantity += s.record.quantity.max(1);
        d.last = d.last.max(s.record.timestamp);
    }
    for s in logs.iter().flat_map(|s| &s.left) {
        let (Some(src), Some(zone)) = (&s.record.source, &s.zone) else {
            continue;
        };
        let d = slot(&mut seen, key_of(src, zone), &s.record.item);
        d.left += 1;
        d.last = d.last.max(s.record.timestamp);
    }
    for p in npcs {
        let key = (
            p.identity().to_lowercase(),
            p.zone.to_lowercase(),
            p.mode,
            p.difficulty,
        );
        let Some(items) = seen.get(&key) else {
            continue;
        };
        let mut drops: Vec<NpcDrop> = items
            .values()
            .cloned()
            .map(|mut d| {
                d.rate = (p.kills > 0).then(|| (d.taken + d.left) as f64 / p.kills as f64);
                d
            })
            .collect();
        drops.sort_by(|a, b| {
            (b.taken + b.left)
                .cmp(&(a.taken + a.left))
                .then_with(|| a.item.cmp(&b.item))
        });
        p.drops = drops;
    }
}
