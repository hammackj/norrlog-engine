//! Class modules and the class panel: cooldowns, timers, ability shares.

use super::*;

/// How much log time may pass before the timers' class is looked at again
/// when nothing has stated it; see [`Engine::observe_cooldowns`].
const CLASS_RECHECK_SECS: i64 = 60;

impl Engine {
    // -- Class modules ------------------------------------------------------

    /// Feed the ability timers and the melody.
    pub(super) fn observe_cooldowns(&mut self, entry: &LogEntry) {
        let at = entry.timestamp;
        // Which class is played can take a scan of all the class evidence
        // when the log states none, and asked on every line that made the
        // first read of a long log slow down as it went. A statement or a
        // loaded spell set is acted on at once; evidence alone shifts over
        // hours, so a minute of log time between looks loses nothing.
        let declared = self.classes.declarations();
        let due = self
            .timers_checked
            .is_none_or(|(t, d)| d != declared || at < t || at - t >= CLASS_RECHECK_SECS);
        if due {
            self.timers_checked = Some((at, declared));
            let class = self.active_class();
            if class != self.timers_for {
                self.timers_for = class;
                let timers = class.map(|c| self.class_timers(c)).unwrap_or_default();
                self.cooldowns.set_timers(timers);
            }
        }
        match &entry.event {
            Event::Activated {
                source: norrlog_core::event::Actor::You,
                ability,
            } => {
                let recast = self.spell_recast(ability);
                self.cooldowns.used(at, ability, recast);
            }
            Event::CastStart {
                source,
                spell,
                singing,
            } if source.is_you() => {
                let recast = self.spell_recast(spell);
                self.cooldowns.used(at, spell, recast);
                // A song with a recast of its own (Lyrical Prankster) is timed
                // with the abilities, not sung in the melody.
                if *singing && recast.is_none() {
                    let duration = self.spell_duration(spell);
                    self.melody.sang(at, spell, duration);
                }
            }
            Event::AbilityCooldown { ability, remaining } => {
                self.cooldowns
                    .reported(at, ability, i64::try_from(*remaining).unwrap_or(i64::MAX));
            }
            _ => {}
        }
    }

    /// The reuse timer of every ability `class` has, from the spell file, by
    /// ability name without its rank. Where one name sits on two timers
    /// (NPC spells share player names), the class's own highest-level one.
    pub(super) fn class_timers(
        &self,
        class: norrlog_core::class::Class,
    ) -> std::collections::HashMap<String, u32> {
        let mut best: std::collections::HashMap<String, (u8, u32)> =
            std::collections::HashMap::new();
        for s in self.resolver.db().all() {
            let level = s.class_levels[class.index()];
            if s.timer == 0 || level == norrlog_core::class::CLASS_CANNOT_CAST {
                continue;
            }
            let k = norrlog_core::class_module::ability_key(&s.name);
            match best.get(&k) {
                Some(&(l, _)) if l >= level => {}
                _ => {
                    best.insert(k, (level, s.timer));
                }
            }
        }
        best.into_iter().map(|(k, (_, t))| (k, t)).collect()
    }

    /// The spells called `name`, by its full name and failing that without
    /// its rank.
    pub(super) fn spells_named(&self, name: &str) -> Vec<&norrlog_core::spell::Spell> {
        let db = self.resolver.db();
        let mut ids = db.candidates_for_name(name);
        if ids.is_empty() {
            ids = db.candidates_for_name(norrlog_core::spell::base_spell_name(name));
        }
        ids.iter().filter_map(|id| db.get(*id)).collect()
    }

    /// A spell's recast in seconds, when the spell file gives one. An AA's
    /// spell gives 0; the tracker learns those.
    pub(super) fn spell_recast(&self, name: &str) -> Option<i64> {
        self.spells_named(name)
            .iter()
            .map(|s| i64::from(s.recast_ms / 1000))
            .max()
            .filter(|&r| r > 0)
    }

    pub(super) fn spell_duration(&self, name: &str) -> Option<i64> {
        let level = self.resolver.level();
        self.spells_named(name)
            .iter()
            .map(|s| s.duration_seconds(level))
            .max()
            .filter(|&d| d > 0)
    }

    /// The class the character is playing, as the class panel takes it:
    /// what it last stated, failing that the strongest evidence.
    pub fn played_class(&self) -> Option<norrlog_core::class::Class> {
        self.active_class()
    }

    /// The class the character is playing: what it last stated, failing
    /// that the strongest evidence.
    pub(super) fn active_class(&self) -> Option<norrlog_core::class::Class> {
        let now = self.now();
        const WINDOW: i64 = 24 * 3600;
        // Asked on every line, so the loadout the log declared is read
        // first, without scoring: `current_trio` tallies every piece of
        // evidence ever recorded, and on every line that made a long log's
        // whole read slow down as it went (380 MB of Legends log took hours
        // with the spell file loaded). Its first class is this one's.
        self.classes.stated_class(now).or_else(|| {
            if let Some(set) = self.classes.declared_trio(now, WINDOW) {
                return set.first().copied();
            }
            self.classes
                .current_trio(now, WINDOW)
                .into_iter()
                .next()
                .map(|c| c.class)
        })
    }

    /// The module for the class being played, unless it is switched off.
    pub fn class_module(&self) -> Option<&norrlog_core::class_module::ClassModule> {
        let class = self.active_class()?;
        self.class_modules
            .iter()
            .find(|m| m.class == class)
            .filter(|m| !self.class_modules_off.contains(m.class.name()))
    }

    /// Every module, whether it is on, and whether it is the one in use.
    pub fn class_modules(&self) -> serde_json::Value {
        let active = self.active_class();
        let list: Vec<serde_json::Value> = self
            .class_modules
            .iter()
            .map(|m| {
                let mut v = serde_json::to_value(m).unwrap_or_default();
                if let Some(o) = v.as_object_mut() {
                    o.insert(
                        "enabled".into(),
                        (!self.class_modules_off.contains(m.class.name())).into(),
                    );
                    o.insert("active".into(), (active == Some(m.class)).into());
                    o.insert("class".into(), m.class.name().into());
                }
                v
            })
            .collect();
        serde_json::json!({ "modules": list })
    }

    /// Switch a class's module on or off. `Ok(false)` when no class has
    /// that name.
    ///
    /// The change applies at once. An error means it could not be saved: it
    /// stays in effect, and is saved with the next edit of the same file
    /// that saves (see "Saving" on [`Engine::with_settings_dir`]); the file
    /// keeps what it last held until then.
    pub fn set_class_module(&mut self, class: &str, enabled: bool) -> anyhow::Result<bool> {
        let Some(m) = self
            .class_modules
            .iter()
            .find(|m| m.class.name().eq_ignore_ascii_case(class))
        else {
            return Ok(false);
        };
        let name = m.class.name().to_string();
        let switch = |off: &mut std::collections::BTreeSet<String>, name: &str, is_off: bool| {
            if is_off {
                off.insert(name.to_string());
            } else {
                off.remove(name);
            }
        };
        switch(&mut self.class_modules_off, &name, !enabled);
        let saved = self.save_edit(
            "class-modules.json",
            |u| &mut u.class_modules,
            ClassModulesFile::default,
            name,
            !enabled,
            |file: &mut ClassModulesFile, name, is_off| switch(&mut file.off, name, is_off),
        )?;
        if let Some(file) = saved {
            self.class_modules_off = file.off;
        }
        Ok(true)
    }

    pub(super) fn class_panel(
        &self,
        now: i64,
        buffs: &[BuffInfo],
        auras: &[BuffInfo],
    ) -> Option<norrlog_api::ClassPanel> {
        use norrlog_core::class_module::buff_matches;
        let up = |name: &str| {
            buffs
                .iter()
                .chain(auras)
                .find(|b| buff_matches(name, &b.name))
        };
        let external = self.external_timers(now, &up);
        let Some(m) = self.class_module() else {
            // No module for this class, or it is off: the epics alone, once
            // one has been seen, under the class's name.
            if external.iter().all(|x| !x.up && x.next_in.is_none()) {
                return None;
            }
            return Some(norrlog_api::ClassPanel {
                class: self
                    .active_class()
                    .map_or("From others".to_string(), |c| c.name().to_string()),
                about: "What other classes put on you.".into(),
                external,
                ..Default::default()
            });
        };
        let watched = m
            .buffs
            .iter()
            .filter(|w| {
                std::iter::once(&w.name)
                    .chain(&w.also)
                    .any(|n| up(n).is_some() || self.within_reach(m.class, n) == Some(true))
            })
            .map(|w| {
                // The first of the line that is up, named as it is.
                let (name, b) = std::iter::once(&w.name)
                    .chain(&w.also)
                    .find_map(|n| up(n).map(|b| (n, Some(b))))
                    .unwrap_or((&w.name, None));
                norrlog_api::WatchedBuff {
                    name: name.clone(),
                    buff: b.map(|b| b.name.clone()),
                    remaining: b.and_then(|b| b.remaining),
                    warn: w.warn,
                    note: w.note.clone(),
                }
            })
            .collect();
        let slots = m
            .slots
            .iter()
            .map(|s| {
                let b = s.any_of.iter().find_map(|n| up(n));
                norrlog_api::SlotState {
                    label: s.label.clone(),
                    running: b.map(|b| b.name.clone()),
                    remaining: b.and_then(|b| b.remaining),
                    empty: s.empty.clone(),
                }
            })
            .collect();
        let cooldowns = m
            .cooldowns
            .iter()
            .filter(|c| {
                self.within_reach(m.class, &c.name) == Some(true)
                    || self.cooldowns.state(&c.name, now).used_ago.is_some()
            })
            .map(|c| norrlog_api::CooldownRow {
                state: {
                    let s = self.cooldowns.state(&c.name, now);
                    // The module's name, without the rank: shorter, and the
                    // same whichever rank the character has trained. An
                    // upgrade with a name of its own is named as used, so
                    // "Assault X" is not shown as Mayhem.
                    let upgrade = norrlog_core::class_module::ability_key(&s.name)
                        != norrlog_core::class_module::ability_key(&c.name);
                    norrlog_core::class_module::CooldownState {
                        name: if upgrade {
                            s.name.clone()
                        } else {
                            c.name.clone()
                        },
                        ..s
                    }
                },
                group: c.group.clone(),
            })
            .collect::<Vec<_>>();
        // One row per timer: two of the module's names on one timer are one
        // row, and every other timer you have used gets a row of its own.
        let mut seen = std::collections::HashSet::new();
        let mut cooldowns: Vec<norrlog_api::CooldownRow> = cooldowns
            .into_iter()
            .filter(|r| r.state.timer.is_none_or(|t| seen.insert(t)))
            .collect();
        for (timer, name) in self.cooldowns.used_timers() {
            if seen.insert(timer) {
                cooldowns.push(norrlog_api::CooldownRow {
                    state: self.cooldowns.state(&name, now),
                    group: "other".into(),
                });
            }
        }
        let panel = m.panel.clone();
        let mut out = norrlog_api::ClassPanel {
            class: m.class.name().to_string(),
            about: m.about.clone(),
            buffs: watched,
            slots,
            cooldowns,
            panel: panel.clone(),
            external,
            ..Default::default()
        };
        match panel.as_deref() {
            Some("melody") => out.melody = self.melody.state(now),
            Some("on_targets") => {
                out.on_targets = self
                    .on_others
                    .report(now)
                    .into_iter()
                    .filter(|o| o.category == "detrimental" || o.category == "damage")
                    .collect();
            }
            Some("backstab") => out.backstab = self.ability_share("backstab"),
            _ => {}
        }
        Some(out)
    }

    /// Whether a module's spell is one this character can have: `Some(true)`
    /// when the loaded spell file gives it to `class` at or below the
    /// character's level in that class (any level, while that is not
    /// known), `Some(false)` when it is above it, and `None` when the file
    /// does not give it to the class at all. A module is written for one
    /// game at the top level; Legends' file lacks most of live's newer
    /// spells, and a level 47 shaman has none of the level 85 ones, so
    /// those are left off rather than listed as never seen. An AA is not a
    /// spell the class learns at a level, so it is `None` too, and is shown
    /// once the log has seen it used.
    fn within_reach(&self, class: norrlog_core::class::Class, name: &str) -> Option<bool> {
        let learnt = self
            .resolver
            .db()
            .class_levels_for_name(name)?
            .get(class.index())
            .copied()
            .filter(|&l| l < 254)?;
        Some(
            self.class_levels
                .level_of(class)
                .is_none_or(|have| have >= u32::from(learnt)),
        )
    }

    /// The bard and shaman epics: on you now, and when the next is due by
    /// the last caster's recast. A cast lands on the group at once, so when
    /// it was only seen landing, the landing stands in for the cast.
    pub(super) fn external_timers<'a>(
        &self,
        now: i64,
        up: &impl Fn(&str) -> Option<&'a BuffInfo>,
    ) -> Vec<norrlog_api::ExternalTimer> {
        use norrlog_core::class_module::{EXTERNALS, EXTERNAL_STALE};
        EXTERNALS
            .iter()
            .map(|x| {
                let on = up(x.name);
                let landed = on.and_then(|b| Some(now - (b.total? - b.remaining?)));
                let cast = self.externals.last(x.name);
                // The landing follows its cast by the cast time; a landing
                // well after the last cast seen is someone else's click.
                let at = match (cast.map(|c| c.0), landed) {
                    (Some(c), Some(l)) if l - c <= 15 => Some(c),
                    (Some(c), Some(l)) => Some(c.max(l)),
                    (c, l) => c.or(l),
                };
                norrlog_api::ExternalTimer {
                    name: x.name.to_string(),
                    label: x.label.to_string(),
                    up: on.is_some(),
                    remaining: on.and_then(|b| b.remaining),
                    caster: cast.map(|c| c.1.to_string()),
                    next_in: at
                        .filter(|t| now - t <= EXTERNAL_STALE)
                        .map(|t| (t + x.recast - now).max(0)),
                }
            })
            .collect()
    }

    /// One ability's part of your damage in the fight going on, or failing
    /// that the last one.
    pub(super) fn ability_share(&self, ability: &str) -> Option<norrlog_api::AbilityShare> {
        let (enc, live) = match self.tracker.current() {
            Some(e) => (e, true),
            None => (self.encounters.last()?, false),
        };
        let you = enc.actors.get("you")?;
        let a = you.by_ability.get(ability)?;
        Some(norrlog_api::AbilityShare {
            ability: ability.to_string(),
            damage: a.total,
            hits: a.hits,
            crits: a.crits,
            share: if you.damage_done > 0 {
                a.total as f64 / you.damage_done as f64
            } else {
                0.0
            },
            live,
            finishers: {
                let mut v: Vec<_> = a
                    .finishers
                    .iter()
                    .map(|(f, (n, d))| (f.clone(), *n, *d))
                    .collect();
                v.sort_by_key(|a| std::cmp::Reverse(a.2));
                v
            },
        })
    }

    pub(super) fn load_class_modules_off(&mut self) {
        self.class_modules_off = match self.load_settings::<ClassModulesFile>("class-modules.json")
        {
            Loaded::Read(file) => file.off,
            Loaded::Absent | Loaded::Failed => Default::default(),
        };
    }
}

/// `class-modules.json`: the classes whose module is switched off.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct ClassModulesFile {
    #[serde(default)]
    off: std::collections::BTreeSet<String>,
}
