//! Per-fight meters and summaries.

use super::*;

impl Engine {
    /// Build the meter rows for an encounter.
    ///
    /// Includes every actor that did *anything* — dealt damage, healed, or took
    /// damage — rather than only damage dealers, so the same row set can back a
    /// damage meter, a healing meter, and a damage-taken meter. Each panel
    /// filters and sorts client-side; shares are precomputed per metric so bar
    /// widths are correct in all three.
    pub(super) fn meter_for(&self, enc: &Encounter) -> Vec<MeterRow> {
        let total_dmg = enc.total_damage().max(1) as f64;
        let total_heal: u64 = enc.actors.values().map(|s| s.healing_done).sum();
        let total_taken: u64 = enc.actors.values().map(|s| s.damage_taken).sum();
        let total_heal_f = total_heal.max(1) as f64;
        let total_taken_f = total_taken.max(1) as f64;
        let dur = enc.duration() as f64;

        enc.active_actors()
            .into_iter()
            .map(|(key, s)| {
                // What this name is: the user's mark, else the log's evidence,
                // else what the tracker already knows of pets.
                let marked = key != "you" && self.actor_marks.contains_key(key);
                let (role, mark_owner) = if key == "you" {
                    (Some(Role::Player), None)
                } else {
                    self.actor_role(&s.name)
                };
                let role = role.or((s.summoned || s.is_yours()).then_some(Role::Pet));
                let ally = matches!(role, Some(Role::Mercenary | Role::Player))
                    || (marked && role == Some(Role::Pet));
                MeterRow {
                    name: s.name.clone(),
                    key: key.to_string(),
                    damage: s.damage_done,
                    dps: enc.dps(key),
                    share: s.damage_done as f64 / total_dmg,
                    healing: s.healing_done,
                    hps: s.healing_done as f64 / dur,
                    heal_share: s.healing_done as f64 / total_heal_f,
                    damage_taken: s.damage_taken,
                    taken_share: s.damage_taken as f64 / total_taken_f,
                    healing_received: s.healing_received,
                    crit_rate: s.crit_rate(),
                    swings_by_flag: {
                        // Crit flags are already reported on their own, and a
                        // "Critical" here would sit beside Flurry as though they
                        // answered the same question.
                        let mut v: Vec<(String, u64)> = s
                            .swings_by_flag
                            .iter()
                            .filter(|(f, _)| {
                                !["Critical", "Crippling Blow", "Deadly Strike", "Slay Undead"]
                                    .iter()
                                    .chain(norrlog_core::event::FINISHERS)
                                    .any(|k| f.eq_ignore_ascii_case(k))
                            })
                            .map(|(f, n)| (f.clone(), *n))
                            .collect();
                        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                        v
                    },
                    // Two ledgers of the same shape: what happened to the swings
                    // this actor threw, and to the swings thrown at it. A plain
                    // miss is kept apart from a parry on purpose — one is failing
                    // to connect, the other is the target succeeding, and a
                    // defence that eats a third of your swings is a different
                    // problem from poor accuracy.
                    offence_outcomes: {
                        let stopped: u64 = s.swings_stopped_by.values().sum();
                        let mut v = vec![
                            ("landed".to_string(), s.hits),
                            ("missed".to_string(), s.misses.saturating_sub(stopped)),
                        ];
                        // By name after the first two: a map's order differs
                        // from run to run.
                        let mut by: Vec<(String, u64)> = s
                            .swings_stopped_by
                            .iter()
                            .map(|(k, n)| (k.clone(), *n))
                            .collect();
                        by.sort();
                        v.extend(by);
                        v.retain(|(_, n)| *n > 0);
                        v
                    },
                    defence_outcomes: {
                        let avoided: u64 = s.avoided_by.values().sum();
                        let mut v = vec![
                            ("landed".to_string(), s.damage_taken_hits()),
                            (
                                "missed".to_string(),
                                s.attacks_missed.saturating_sub(avoided),
                            ),
                        ];
                        // By name after the first two: a map's order differs
                        // from run to run.
                        let mut by: Vec<(String, u64)> =
                            s.avoided_by.iter().map(|(k, n)| (k.clone(), *n)).collect();
                        by.sort();
                        v.extend(by);
                        v.retain(|(_, n)| *n > 0);
                        v
                    },
                    melee_swings: s.hits_by_kind.get("melee").copied().unwrap_or(0) + s.misses,
                    crit_by_kind: s
                        .crit_breakdown()
                        .into_iter()
                        .map(|(k, h, c, r)| (k.to_string(), h, c, r))
                        .collect(),
                    crit_by_flag: s.crit_causes(),
                    finishers: s.finishers(),
                    heals: s.heals,
                    heal_crits: s.heal_crits,
                    heal_crit_rate: s.heal_crit_rate(),
                    over_healing: s.over_healing,
                    healing_attempted: s.healing_attempted,
                    over_heal_measured: s.heals_measured_for_overheal,
                    accuracy: s.accuracy(),
                    is_you: key == "you",
                    is_enemy: s.damaged_by_you && !s.charmed_by_you && !s.summoned && !ally,
                    is_pet: s.is_yours(),
                    name_shared: s.name_shared,
                    last_action: s.last_action,
                    stunned_seconds: s.stunned_seconds,
                    stuns: s.stuns,
                    stuns_avoided: s.stuns_avoided,
                    pet_kind: match (role, s.summoned, s.charm_seen, s.is_yours()) {
                        (Some(Role::Mercenary), ..) => Some("mercenary"),
                        (Some(Role::Player), ..) if marked => None,
                        (_, true, _, _) => Some("summoned"),
                        (_, false, true, _) => Some("charmed"),
                        // Ours, but the log never said how. Saying "charmed" here
                        // would invent a spell that was never cast.
                        (_, false, false, true) => Some("pet"),
                        // Marked a pet, by someone who knows; summoned is the
                        // only kind that has an owner other than you.
                        (Some(Role::Pet), ..) if marked => Some("summoned"),
                        _ => None,
                    }
                    .map(str::to_string),
                    pet_owner: match role {
                        Some(Role::Player) if marked => None,
                        _ => mark_owner.clone().or_else(|| s.owner.clone()),
                    },
                    role: role.map(|r| r.as_str().to_string()),
                    role_marked: marked,
                    class: self.class_of(key, &s.name),
                    merc_type: (role == Some(Role::Mercenary))
                        .then(|| self.actor_marks.get(&s.name.to_lowercase()))
                        .flatten()
                        .and_then(|m| m.merc_type.clone()),
                    // What this pet contributed to your total, which for a charmed
                    // mob is only the part it dealt while held and for anything
                    // else of yours is all of it. Reading `damage_while_charmed`
                    // directly reported zero for a summoned pet. Gated on the row
                    // being a pet at all, since the figure is meaningless — and
                    // equal to the whole of its output — for an enemy.
                    pet_damage: if s.is_yours() { s.credited_damage() } else { 0 },
                }
            })
            .collect()
    }

    pub fn summarise(&self, enc: &Encounter, with_meter: bool) -> EncounterSummary {
        let you = enc.actors.get("you");
        EncounterSummary {
            id: enc.id,
            title: enc.title(),
            opponents: enc.opponents(),
            zone: enc.zone.clone(),
            start: enc.start,
            end: enc.end,
            duration: enc.duration(),
            total_damage: enc.total_damage(),
            damage_to_enemies: enc.damage_to_enemies(),
            your_damage: you.map(|s| s.damage_done).unwrap_or(0),
            your_dps: enc.dps("you"),
            your_hps: enc.hps("you"),
            your_healing: you.map(|s| s.healing_done).unwrap_or(0),
            your_damage_taken: enc.your_damage_taken(),
            your_deaths: you.map(|s| s.deaths).unwrap_or(0),
            charm_uptime: enc.charm_uptime(),
            charm_breaks: enc.charm_breaks(),
            kills: enc
                .deaths
                .iter()
                .filter(|d| d.killer.as_deref() == Some(self.player.as_str()))
                .count(),
            loot_count: enc.loot.len(),
            coin_copper: enc.coin_copper,
            // From the fight's own midpoint: a fight that straddles a respec is
            // labelled whichever build it mostly was, matching how levels do it.
            build: self.build_label(enc.start + (enc.end - enc.start) / 2),
            difficulty: enc
                .zone
                .as_deref()
                .map(|z| norrlog_core::zone::Zone::parse(z).difficulty)
                .unwrap_or(0),
            meter: if with_meter {
                self.meter_for(enc)
            } else {
                Vec::new()
            },
            // These travel with the meter: they are detail-view data, and
            // computing them for every row of a thousand-fight list would cost
            // more than the list itself.
            outgoing_groups: if with_meter {
                Self::group_outgoing(enc)
            } else {
                Vec::new()
            },
            resists: if with_meter {
                enc.resist_tallies()
            } else {
                Vec::new()
            },
            mobs: if with_meter {
                enc.per_mob()
            } else {
                Vec::new()
            },
            tick_series: if with_meter {
                Self::tick_series(enc)
            } else {
                TickSeries::default()
            },
        }
    }

    /// Fold the fight's per-actor buckets into the four sides the chart draws.
    ///
    /// The side each actor is on is decided here, from the same three flags
    /// [`Self::meter_for`] reads, and not when the hit landed. That is the
    /// whole reason `dealt_ticks` is kept per actor: `damaged_by_you` — which
    /// is what makes a creature an enemy — is set *by* hits, so a mob's side
    /// is not yet known at the moment of its first swing, and a chart that
    /// decided as it went would put the first ten seconds of a mob's damage
    /// on the ally line and the rest on the enemy one.
    ///
    /// A charmed pet's damage counts as yours for the whole fight here, where
    /// the meter counts only what it dealt while held. The difference is
    /// deliberate and small: the meter is apportioning credit, and this is
    /// drawing what was happening. A charm that breaks mid-pull is a spike on
    /// the incoming line at the same moment, which is the more useful way to
    /// see it than a silent gap in the pet line.
    pub(super) fn tick_series(enc: &Encounter) -> TickSeries {
        let seconds = enc
            .dealt_ticks
            .values()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .max(enc.taken_ticks.len())
            // The fight's own length, so a pull that ends in ten seconds of
            // nobody hitting anything draws those ten seconds rather than
            // stopping at the last swing and looking shorter than it was.
            .max(if enc.ticks_retained {
                enc.duration() as usize
            } else {
                0
            })
            .min(norrlog_core::encounter::TICKS_MAX_SECONDS);
        if !enc.ticks_retained || seconds == 0 {
            return TickSeries::default();
        }
        let mut out = TickSeries {
            retained: true,
            you: vec![0; seconds],
            pets: vec![0; seconds],
            allies: vec![0; seconds],
            incoming: vec![0; seconds],
        };
        let add = |into: &mut Vec<u32>, from: &[u32]| {
            for (i, v) in from.iter().enumerate().take(into.len()) {
                into[i] = into[i].saturating_add(*v);
            }
        };
        for (key, run) in &enc.dealt_ticks {
            let Some(st) = enc.actors.get(key) else {
                continue;
            };
            let lane = if key == "you" {
                &mut out.you
            } else if st.is_yours() || st.summoned {
                &mut out.pets
            } else if st.damaged_by_you {
                // An enemy. Its output is on the incoming line only insofar
                // as it landed on you, which `taken_ticks` already holds --
                // what it did to everybody else is not this chart's subject.
                continue;
            } else {
                &mut out.allies
            };
            add(lane, run);
        }
        add(&mut out.incoming, &enc.taken_ticks);
        out
    }

    /// Split your output into Spell / Melee / Other, biggest group first and
    /// biggest ability first within each.
    ///
    /// Thirty ability rows in one flat list does not answer "where is my damage
    /// coming from"; three groups do, and the detail is still there inside them.
    pub(super) fn group_outgoing(enc: &Encounter) -> Vec<AbilityGroup> {
        let Some(you) = enc.actors.get("you") else {
            return Vec::new();
        };
        // The fight's own length, which is what `enc.dps("you")` divides by.
        // Sharing the denominator is the whole point: the groups then sum to
        // the DPS already on the card, and a reader can subtract.
        let seconds = enc.duration() as f64;
        let mut groups: std::collections::HashMap<&'static str, Vec<GroupedAbility>> =
            std::collections::HashMap::new();
        for (name, a) in &you.by_ability {
            if a.total == 0 {
                continue;
            }
            groups
                .entry(norrlog_core::encounter::ability_group(
                    &a.kind,
                    a.self_inflicted,
                ))
                .or_default()
                .push(GroupedAbility {
                    name: name.clone(),
                    damage: a.total,
                    hits: a.hits,
                    crits: a.crits,
                    max: a.max,
                    average: a.average(),
                    casts: a.casts,
                    share: 0.0,
                    dps: a.total as f64 / seconds,
                });
        }
        let total: u64 = you.by_ability.values().map(|a| a.total).sum();
        let mut out: Vec<AbilityGroup> = groups
            .into_iter()
            .map(|(group, mut abilities)| {
                abilities.sort_by(|a, b| b.damage.cmp(&a.damage).then_with(|| a.name.cmp(&b.name)));
                let damage: u64 = abilities.iter().map(|a| a.damage).sum();
                for a in abilities.iter_mut() {
                    a.share = if damage == 0 {
                        0.0
                    } else {
                        a.damage as f64 / damage as f64
                    };
                }
                AbilityGroup {
                    group: group.to_string(),
                    damage,
                    share: if total == 0 {
                        0.0
                    } else {
                        damage as f64 / total as f64
                    },
                    dps: damage as f64 / seconds,
                    abilities,
                }
            })
            .collect();
        out.sort_by_key(|g| std::cmp::Reverse(g.damage));
        out
    }
}
