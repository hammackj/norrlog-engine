//! The streaming segmenter: entries in, closed encounters out.

use super::*;

/// Streaming encounter segmenter.
///
/// Feed it parsed entries in timestamp order; it yields each encounter as soon
/// as the following activity proves the fight is over.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct EncounterTracker {
    player: String,
    idle_timeout: i64,
    next_id: u64,
    zone: Option<String>,
    current: Option<Encounter>,
    /// Timestamp of the most recent combat activity in the open encounter.
    last_combat: i64,
    /// Actor keys currently charmed by the logging character, each mapped to
    /// the display name to put on screen.
    ///
    /// Lives on the tracker rather than the encounter because a charm can be
    /// established in one pull and still hold when the next one starts. That
    /// same span is why entries must be removed as carefully as they are added:
    /// nothing else clears this, so anything left behind is left for the
    /// session.
    charmed: std::collections::HashMap<String, String>,
    /// When the charm currently held on each creature began.
    charm_since: std::collections::HashMap<String, i64>,
    /// Held spans that ended past the open fight's last blow, as (actor key,
    /// the fight's end when it broke, when it broke). Whether that stretch was
    /// fighting or quiet is only known once the fight closes, so `close`
    /// settles it: counted as far as the fight reached, the rest dropped.
    charm_tails: Vec<(String, i64, i64)>,
    /// When the stun currently on you began, if one is.
    stunned_since: Option<i64>,
    /// Pet actor key -> the display name of the player it belongs to.
    ///
    /// On the tracker rather than the encounter because a pet outlives any one
    /// pull: it is summoned once and fights all evening, and `/pet leader` is
    /// typed once if at all. Losing the attribution between fights would mean
    /// re-deriving it from a line that may never come again.
    pet_owners: std::collections::HashMap<String, String>,
    /// Pets known to be summoned rather than charmed.
    summoned: std::collections::HashSet<String>,
    /// Actor keys that have damaged the logging character at some point.
    ///
    /// The evidence that separates a charmed mob from a summoned pet. Both
    /// answer "Master" in identical words, and the naming conventions catch
    /// only some summons — a magician's pet is called `Lebekab`, which looks
    /// like nothing in particular. What a summoned pet never does is attack
    /// you, and what a charmed mob nearly always did is exactly that, before
    /// the charm and again when it breaks.
    hostile: std::collections::HashSet<String>,
    /// Rolling buffer of damage aimed at you, for death post-mortems.
    recent_incoming: Vec<IncomingHit>,
    /// Casts made with no fight open, awaiting one to belong to.
    pending_casts: Vec<(i64, String)>,
    /// A task step completed mid-fight: when, and the creatures still
    /// standing that were being fought then. A scripted phase change (Scorn
    /// locks at 4% and a bramble sentinel takes over the next second) leaves
    /// no gap and no corpse, so the fight ran on as one. If the next creature
    /// hit is a new one and none of these has been touched since, the fight
    /// ends there. Touching one of them first means the fight went on.
    task_turn: Option<(i64, std::collections::HashSet<String>)>,
}

/// How long after a fight closes its corpses may still be looted.
///
/// Looting happens *after* combat, and on a boss the gap can exceed the idle
/// timeout comfortably — a real Innoruuk kill yielded an item 22 seconds after
/// the encounter had closed.
pub const LOOT_GRACE_SECONDS: i64 = 120;

impl EncounterTracker {
    pub fn new(player: impl Into<String>) -> Self {
        EncounterTracker {
            player: player.into(),
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            next_id: 1,
            zone: None,
            current: None,
            last_combat: 0,
            charmed: std::collections::HashMap::new(),
            charm_since: std::collections::HashMap::new(),
            charm_tails: Vec::new(),
            stunned_since: None,
            pet_owners: std::collections::HashMap::new(),
            summoned: std::collections::HashSet::new(),
            hostile: std::collections::HashSet::new(),
            recent_incoming: Vec::new(),
            pending_casts: Vec::new(),
            task_turn: None,
        }
    }

    /// Record that a creature fights for a player, and whether it was summoned.
    ///
    /// Applied to the open encounter as well as remembered, so a pet whose
    /// owner is learned mid-fight — the moment somebody types `/pet leader` —
    /// is credited for the whole of that fight rather than from then on.
    fn set_pet_owner(&mut self, pet: &Actor, owner: &str, summoned: bool) {
        let key = pet.key();
        self.pet_owners.insert(key.clone(), owner.to_string());
        if summoned {
            self.summoned.insert(key);
        }
        let player = self.player.clone();
        let yours = owner == player;
        if let Some(enc) = self.current.as_mut() {
            let st = enc.entry(pet, &player);
            st.owner = Some(owner.to_string());
            st.owned_by_you = yours;
            if summoned {
                st.summoned = true;
            }
        }
    }

    /// Whether this creature is known to be a summoned pet rather than a
    /// charmed mob. Used to keep summoned pets out of the charm bookkeeping.
    fn is_summoned(&self, pet: &Actor) -> bool {
        self.summoned.contains(&pet.key())
            || crate::event::pet_owner_in_name(&pet.display(&self.player)).is_some()
    }

    /// Creatures under your control *right now*, by display name.
    ///
    /// The answer to "what am I holding", which is not the question
    /// [`ActorStats::charmed_by_you`] answers. That flag is deliberately sticky
    /// — it means "was yours at some point this fight", which is what damage
    /// credit needs and the opposite of what a live panel needs. Reading it for
    /// a live display accumulates every creature charmed during the fight and
    /// never drops one.
    ///
    /// Sorted, because the backing map has no order and a panel whose rows
    /// reshuffle on every poll is unreadable.
    pub fn charmed_now(&self) -> Vec<String> {
        let mut v: Vec<String> = self.charmed.values().cloned().collect();
        v.sort();
        v
    }

    /// Mark or clear a creature as charmed by you.
    ///
    /// Exists because the only in-log proof of a charm is a spell landing, and
    /// deciding *which* spell landed needs the spell database, which lives
    /// outside this crate's reach. The caller resolves it and reports the
    /// verdict here.
    ///
    /// Marking is deliberately sticky on the encounter's actor record: charm
    /// breaks and is recast constantly, and a mob that fought for you at any
    /// point in a fight should read as a pet for the whole of it rather than
    /// flickering between pet and enemy.
    /// Mark a stance or invocation change on the timeline.
    ///
    /// Only inside a fight: swapping between pulls is ordinary housekeeping,
    /// and marking it would put a line on every chart for something that
    /// happened while nothing was going on.
    pub fn note_mark(&mut self, at: i64, kind: &str, label: &str) {
        if let Some(enc) = self.current.as_mut() {
            if enc.marks.len() < TIMELINE_MAX {
                enc.marks.push(TimelineMark {
                    at,
                    kind: kind.to_string(),
                    label: label.to_string(),
                });
            }
        }
    }

    /// Record a duration effect you landed, as a span.
    ///
    /// Fed by the engine: recognising a landing phrase needs the spell
    /// database, which the tracker has no access to. Re-applying an effect
    /// already running on the same target extends the one span rather than
    /// stacking a second — the game refreshes, it does not stack, and two
    /// overlapping bars would read as two effects.
    pub fn note_effect(&mut self, at: i64, until: i64, spell: &str, target: &str, category: &str) {
        let Some(enc) = self.current.as_mut() else {
            return;
        };
        if let Some(open) = enc.effects.iter_mut().find(|e| {
            e.ended.is_none()
                && e.target.eq_ignore_ascii_case(target)
                && crate::spell::same_spell(&e.spell, spell)
                && e.until >= at
        }) {
            open.until = until;
            return;
        }
        if enc.effects.len() < TIMELINE_MAX {
            enc.effects.push(TimelineEffect {
                at,
                until,
                ended: None,
                spell: spell.to_string(),
                target: target.to_string(),
                category: category.to_string(),
            });
        }
    }

    /// Close a running effect because the log said it ended.
    ///
    /// `spell` of `None` ends everything still on that target, which is what a
    /// corpse means: nothing keeps ticking on something that is dead.
    pub fn end_effect(&mut self, at: i64, target: &str, spell: Option<&str>) {
        let Some(enc) = self.current.as_mut() else {
            return;
        };
        for e in enc.effects.iter_mut() {
            if e.ended.is_some() || !e.target.eq_ignore_ascii_case(target) {
                continue;
            }
            if spell.is_none_or(|sp| crate::spell::same_spell(&e.spell, sp)) {
                e.ended = Some(at.max(e.at));
            }
        }
    }

    pub fn set_charmed(&mut self, timestamp: i64, actor: &Actor, charmed: bool) {
        let key = actor.key();
        if charmed {
            self.charmed
                .insert(key.clone(), actor.display(&self.player));
            // Re-landing a charm that never broke must not restart the clock,
            // or a fight of constant refreshes would report almost no uptime.
            self.charm_since.entry(key.clone()).or_insert(timestamp);
            // A charm spell landing is proof the creature is no summon, so a
            // brand from an earlier `/pet leader` was wrong; lift it.
            self.summoned.remove(&key);
            if let Some(enc) = self.current.as_mut() {
                let player = self.player.clone();
                let st = enc.entry(actor, &player);
                st.summoned = false;
                st.charmed_by_you = true;
                // This path is only reached when the caller resolved a charm
                // spell against the database, so the charm is a fact here.
                st.charm_seen = true;
                st.owner = Some(player.clone());
                st.owned_by_you = true;
            }
        } else {
            self.end_charm(timestamp, actor, true);
        }
    }

    /// Stop holding a creature, recording a break only if the charm failed.
    ///
    /// A charm coming loose and a charmed pet dying both stop the clock, but
    /// only the first is a break. Counting deaths would inflate the figure a
    /// charmer reads to judge how well the charm is holding — and on a class
    /// that charms to kill, the pet dying is the *good* outcome.
    /// Let go of everything at once, none of it counted as a break.
    fn clear_charms(&mut self, timestamp: i64) {
        // The stored display name rebuilds the actor exactly: the key it was
        // filed under is that name lowercased.
        let held: Vec<String> = self.charmed.values().cloned().collect();
        for name in held {
            self.end_charm(timestamp, &Actor::Named(name), false);
        }
    }

    fn end_charm(&mut self, timestamp: i64, actor: &Actor, was_break: bool) {
        let key = actor.key();
        self.charmed.remove(&key);
        // Absent when the charm was inferred from a "Master" line rather than
        // seen to land, which starts no clock; there is then no span to close
        // and nothing to count.
        if let Some(since) = self.charm_since.remove(&key) {
            if let Some(enc) = self.current.as_mut() {
                // A wear-off is not a combat line and does not move the
                // fight's end. One landing in the quiet before the fight
                // times out billed that quiet as charmed time: Heart harpie
                // read 56 charmed seconds in a 49-second fight. Count up to
                // the last blow now; `close` decides the rest.
                let until = timestamp.min(enc.end).max(since);
                if timestamp > until {
                    self.charm_tails.push((key.clone(), until, timestamp));
                }
                let player = self.player.clone();
                let st = enc.entry(actor, &player);
                st.charmed_seconds += (until - since).max(0);
                if was_break {
                    st.charm_breaks += 1;
                }
            }
        }
    }

    pub fn with_idle_timeout(mut self, seconds: i64) -> Self {
        self.idle_timeout = seconds;
        self
    }

    pub fn current(&self) -> Option<&Encounter> {
        self.current.as_ref()
    }

    pub fn current_zone(&self) -> Option<&str> {
        self.zone.as_deref()
    }

    /// Consume one entry. Returns an encounter if this entry closed one.
    pub fn push(&mut self, entry: &LogEntry) -> Option<Encounter> {
        // Close a stale encounter before doing anything else, so the closing
        // entry is attributed to the next fight rather than the previous one.
        let mut closed = None;
        self.note_task_turn(entry);
        if self.is_stale(entry.timestamp)
            || self.starts_a_new_fight(&entry.event)
            || self.turns_on_a_task(&entry.event)
        {
            closed = self.close();
        }

        match &entry.event {
            // A stun is only worth recording inside a fight — being stunned
            // by an ambush while running somewhere is not a gap in anyone's
            // damage.
            Event::Stunned => {
                if self.current.is_some() {
                    self.stunned_since = Some(entry.timestamp);
                    let player = self.player.clone();
                    if let Some(enc) = self.current.as_mut() {
                        enc.entry(&Actor::You, &player).stuns += 1;
                    }
                }
            }
            Event::StunEnded => {
                if let Some(since) = self.stunned_since.take() {
                    let player = self.player.clone();
                    if let Some(enc) = self.current.as_mut() {
                        enc.entry(&Actor::You, &player).stunned_seconds +=
                            (entry.timestamp - since).max(0);
                    }
                }
            }
            Event::StunAvoided => {
                let player = self.player.clone();
                if let Some(enc) = self.current.as_mut() {
                    enc.entry(&Actor::You, &player).stuns_avoided += 1;
                }
            }
            Event::ZoneChange { zone } => {
                // You cannot still be fighting something in a zone you left.
                let z = self.close();
                // Nor holding it. A charmed pet does not cross the zone line
                // with you, and a login arrives here too, so this is also what
                // ends the charms of the session before. Without it the held
                // set is never emptied at all for charms known only from a
                // "Master" line: no spell was named, so no spell can wear off,
                // and a creature charmed in July was still on screen in August.
                self.clear_charms(entry.timestamp);
                self.zone = Some(zone.clone());
                return z.or(closed);
            }
            Event::PetAttack { pet, .. } => {
                // Only something you control calls you Master — but a summoned
                // pet says it too, so this proves ownership, not charm.
                let player = self.player.clone();
                let summoned = self.is_summoned(pet);
                self.set_pet_owner(pet, &player, summoned);
                // Calling it a charm needs evidence of its own, not merely the
                // absence of evidence of summoning. `is_summoned` recognises
                // the naming conventions and whatever `/pet leader` has
                // answered, and that misses a magician's pet entirely — five
                // creatures in these logs that never once attacked the player
                // were being counted as charmed, and one was still on the
                // overlay weeks later. Having fought you is what a summoned pet
                // never does.
                //
                // Deliberately not folded into `is_summoned`: that verdict is
                // recorded permanently in `summoned`, and a mob charmed before
                // it ever swung at you would be branded a pet for good.
                if !summoned && self.hostile.contains(&pet.key()) {
                    // For a charming class this line is the primary evidence a
                    // mob has switched sides: the pet announces itself when
                    // ordered to attack, and the spell that took hold often
                    // cannot be named from the log at all.
                    self.charmed.insert(pet.key(), pet.display(&player));
                    // Start the clock too, or the charm is held but never
                    // timed: this is the only evidence of charm a log gives
                    // for a spell that could not be named, and without a start
                    // there is no span for `end_charm` to close, so uptime and
                    // the break count both stay at zero for the whole session.
                    //
                    // `or_insert`, because the pet repeats this line on every
                    // attack order — dozens of times in one fight — and
                    // restarting the clock at each one would report a charm
                    // that was never held for longer than a single order.
                    self.charm_since.entry(pet.key()).or_insert(entry.timestamp);
                    if let Some(enc) = self.current.as_mut() {
                        let st = enc.entry(pet, &player);
                        st.charmed_by_you = true;
                        // Safe to call it charm on screen now: the objection
                        // was that a summoned pet says the same words, and a
                        // summoned pet has not spent the evening hitting you.
                        st.charm_seen = true;
                    }
                }
            }
            // Deliberately does not `ensure_open`: a spell is not combat until
            // something comes of it, and buffing between pulls must not open a
            // fight. See `note_cast` for where an unattached one goes.
            Event::CastStart { source, spell, .. } if source.is_you() => {
                self.note_cast(entry.timestamp, spell);
            }
            // A pet's casts, on the same footing as your own. Its procs are
            // the bulk of what a summoned pet contributes, and counting the
            // hits without the casts left no way to see how many landed.
            //
            // Only inside an open fight and only for something already known
            // to be yours: a cast by a passing creature is not your pet's, and
            // opening a fight on one would make every caster in earshot a
            // combatant.
            Event::CastStart { source, spell, .. } => {
                let key = source.key();
                let mine = self.pet_owners.get(&key).is_some_and(|o| *o == self.player)
                    || self.charmed.contains_key(&key);
                // Anyone already in the open fight -- a groupmate, the
                // creature itself -- has the cast counted too, so a breakdown
                // can say who cast what. Already in it, never added by it: a
                // cast still neither opens a fight nor makes its caster a
                // combatant.
                let fighting = self
                    .current
                    .as_ref()
                    .is_some_and(|enc| enc.actors.contains_key(&key));
                if !mine && !fighting {
                    // `closed`, not `None`: the idle check at the top of this
                    // function may have just closed a fight, and returning
                    // `None` threw it away. A dungeon is full of creatures
                    // casting at each other, so the first line after a lull is
                    // very often one of theirs — and that fight, kill and loot
                    // and all, never reached the caller. 152 of 3388 fights
                    // were missing from one character's history this way, and
                    // six in ten across a caster-heavy stretch of Unrest.
                    // The only trace it left was a gap in the encounter ids.
                    return closed;
                }
                let player = self.player.clone();
                if let Some(enc) = self.current.as_mut() {
                    enc.entry(source, &player)
                        .by_ability
                        .entry(spell.to_string())
                        .or_default()
                        .casts += 1;
                }
            }
            Event::PetLeader { pet, leader } => {
                // A creature that names a leader is a pet by definition. It
                // was also taken as proof of *summoning*, on the reasoning
                // that a charmed mob is not on anybody's pet window — and the
                // game disagrees. `/pet leader` typed at a charmed fire giant
                // answered "My leader is Tharn", which under the old rule filed
                // it as summoned and so excluded it from charm bookkeeping
                // from that moment on: uptime and breaks silently stopped
                // being counted for a creature still plainly charmed.
                //
                // So the command proves whose it is, and summoning is claimed
                // only when nothing says the creature is charmed. That still
                // catches the case this was for — a magician's pet whose
                // generated name matches no convention, which `/pet leader` is
                // the only way to identify at all.
                //
                // Not held is not enough: asked in the moment a charm has
                // lapsed, the answer comes from a creature outside the charmed
                // set, and the brand is permanent. One that has ever hit you
                // was a mob first, and nothing you summoned has done that.
                let owner = leader.display(&self.player);
                let key = pet.key();
                let summoned = !self.charmed.contains_key(&key) && !self.hostile.contains(&key);
                self.set_pet_owner(pet, &owner, summoned);
            }
            // Deliberately does *not* end a charm. Which spell wore off decides
            // that, and naming spells needs the database this crate cannot
            // see, so the caller makes the call via `set_charmed`. Clearing on
            // any effect looks safe but is not: a charmed mob is under a pile
            // of your debuffs, and the first of them to lapse would end the
            // charm early. On one Innoruuk fight that cut a 92-second charm to
            // 14 and lost most of the pet's damage.
            Event::EffectWoreOffTarget { .. } => {}
            // A resist is not combat activity in its own right: it neither
            // opens a fight nor keeps a dying one alive, so it is recorded on
            // the encounter in progress and otherwise ignored. Outside a fight
            // there is nothing to attach it to.
            // "You resist a goblin's Root!" -- their spell, which you shrugged
            // off. It is no resist of yours: filing it with them put the
            // creature's spells in your resist table under your own name, and
            // gave your timeline lanes for spells you never cast.
            Event::Resisted { target, .. } if target.is_you() => {}
            Event::Resisted { target, spell } => {
                if let Some(enc) = self.current.as_mut() {
                    let who = target.display(&self.player);
                    *enc.resists
                        .entry(who)
                        .or_default()
                        .entry(spell.clone())
                        .or_default() += 1;
                    // Apart from the arm above, the client reports only
                    // resists of your own spells, so this needs no source
                    // check.
                    enc.note_timeline(entry.timestamp, spell, Outcome::Resist, 0, "");
                }
            }
            Event::Damage {
                source,
                target,
                amount,
                kind,
                ability,
                flags,
                ..
            } => {
                self.ensure_open(entry.timestamp);
                let crit = flags.is_crit();
                let player = self.player.clone();
                let mut src_charmed = self.charmed.contains_key(&source.key());
                // The target's own charm state, which is what decides
                // whether a hit landing on it was landing on an enemy.
                let tgt_charmed = self.charmed.contains_key(&target.key());
                // Blows in either direction count: the game gives you no way to
                // attack a pet of your own summoning, so having swung at a
                // creature says it was an enemy just as plainly as being hit
                // by it does.
                if source.is_you() {
                    self.hostile.insert(target.key());
                }
                if target.is_you() {
                    self.hostile.insert(source.key());
                    // A creature you are holding does not attack you. When one
                    // does, the charm is over, and for a charm known only from
                    // a "Master" line this is the only line in the log that
                    // says so — there is no named spell to wear off.
                    //
                    // Done before the credit below rather than after, so the
                    // blow that ended the charm is not counted as your pet's
                    // work and added to your own damage.
                    if src_charmed {
                        self.end_charm(entry.timestamp, source, true);
                        src_charmed = false;
                    }
                    // Pet attribution is remembered across fights on purpose:
                    // the line naming an owner comes once and the pet fights
                    // all evening. A charmed mob gets that record too, and it
                    // outlives the charm by however long the log runs — a
                    // flighty fiend charmed on 31 July was still filed as your
                    // pet on 19 August, its damage credited to you while it
                    // was beating on you in the same fight.
                    //
                    // Being hit by it settles the question, whatever the
                    // record says and however it was arrived at. Nothing of
                    // your own turns on you.
                    //
                    // That has to include the `summoned` brand. It is inferred
                    // — `/pet leader` answers "My leader is Tharn" for a charmed
                    // mob just as readily as for a conjured one, so the verdict
                    // rests on whether the charm was known to be held at that
                    // instant, and a charm the log never named is not. A fire
                    // giant warrior charmed on 12 August was asked `/pet
                    // leader` a moment after its charm lapsed, was recorded as
                    // summoned for good, and a week later was still the
                    // player's pet in Nagafen's Lair while fighting them.
                    //
                    // Only what was attributed to *you* is dropped. Another
                    // player's pet hitting you says nothing about whose it is.
                    let was_yours = self
                        .pet_owners
                        .get(&source.key())
                        .is_some_and(|o| *o == player);
                    if was_yours {
                        self.pet_owners.remove(&source.key());
                        self.summoned.remove(&source.key());
                        if let Some(enc) = self.current.as_mut() {
                            if let Some(st) = enc.actors.get_mut(&source.key()) {
                                st.owned_by_you = false;
                                st.owner = None;
                                st.summoned = false;
                            }
                        }
                    }
                }
                // A pet is summoned once and fights all evening, while the
                // line that named its owner came in some earlier pull. Carry
                // the attribution forward so every fight credits it, not just
                // the one where `/pet leader` happened to be typed.
                let src_owner = self.pet_owners.get(&source.key()).cloned();
                let src_summoned = self.summoned.contains(&source.key());
                let enc = self.current.as_mut().unwrap();

                let ability_name = ability
                    .clone()
                    .unwrap_or_else(|| kind_label(*kind).to_string());
                let ability_label = ability_name.clone();
                let mut incoming: Option<IncomingHit> = None;
                let src_is_you = source.is_you();
                // A spell cast on yourself for a price. Its damage is real and
                // stays in the totals, but it was never aimed at anything.
                let hit_yourself = src_is_you && target.is_you();
                // Two creatures of the same name, proved by one attacking the
                // other: the log writes both as the same actor, so this line
                // is the only evidence they were ever two.
                let shared_name = !src_is_you && source.key() == target.key();
                {
                    let s = enc.entry(source, &player);
                    s.damage_done += *amount;
                    s.hits += 1;
                    if crit {
                        s.crits += 1;
                    }
                    if src_charmed {
                        s.charmed_by_you = true;
                        s.damage_while_charmed += *amount;
                    }
                    if let Some(owner) = &src_owner {
                        s.owned_by_you = owner == &player;
                        s.summoned |= src_summoned;
                        s.owner = Some(owner.clone());
                    }
                    let label = kind_label(*kind).to_string();
                    *s.damage_by_kind.entry(label.clone()).or_default() += *amount;
                    *s.hits_by_kind.entry(label.clone()).or_default() += 1;
                    for f in flags.names() {
                        *s.swings_by_flag.entry(f.to_string()).or_default() += 1;
                    }
                    if crit {
                        *s.crits_by_kind.entry(label).or_default() += 1;
                        // Also by cause. A hit can carry more than one crit
                        // flag in principle, so this can exceed `crits` — it is
                        // a tally of mechanisms, not a second count of hits.
                        for k in flags.crit_kinds() {
                            *s.crits_by_flag.entry(k.to_string()).or_default() += 1;
                        }
                    }
                    let a = s.by_ability.entry(ability_name).or_default();
                    if a.kind.is_empty() {
                        a.kind = kind_label(*kind).to_string();
                    }
                    if hit_yourself {
                        a.self_inflicted = true;
                    }
                    if shared_name {
                        s.name_shared = true;
                    }
                    s.last_action = entry.timestamp;
                    a.record_hit(*amount, crit);
                    if let Some(f) = flags.finisher() {
                        let e = a.finishers.entry(f.to_string()).or_default();
                        e.0 += 1;
                        e.1 += *amount;
                    }
                    if hit_yourself {
                        s.self_damage += *amount;
                    }
                }
                if src_is_you {
                    let outcome = if crit { Outcome::Crit } else { Outcome::Hit };
                    enc.note_timeline(
                        entry.timestamp,
                        &ability_label,
                        outcome,
                        *amount,
                        kind_label(*kind),
                    );
                }
                let mut engaged_you = false;
                {
                    let label = kind_label(*kind).to_string();
                    let ability_in = ability
                        .clone()
                        .unwrap_or_else(|| kind_label(*kind).to_string());
                    // Use the canonical actor name, not the raw text: the log
                    // writes "A giant" and "a giant" for the same creature, and
                    // keying on the literal string splits one attacker in two.
                    let source_name = enc
                        .actors
                        .get(&source.key())
                        .map(|s| s.name.clone())
                        .unwrap_or_else(|| source.display(&player));
                    let t = enc.entry(target, &player);
                    t.damage_taken += *amount;
                    t.last_action = entry.timestamp;
                    if tgt_charmed {
                        t.damage_taken_while_charmed += *amount;
                    }
                    *t.damage_taken_by_kind.entry(label).or_default() += *amount;
                    let ai = t.damage_taken_by_ability.entry(ability_in).or_default();
                    if ai.kind.is_empty() {
                        ai.kind = kind_label(*kind).to_string();
                    }
                    ai.record_hit(*amount, crit);
                    *t.damage_taken_by_source
                        .entry(source_name.clone())
                        .or_default() += *amount;
                    // Not when it was you: Cannibalize made the player the
                    // opponent, and the fight was titled after them.
                    if src_is_you && !hit_yourself {
                        t.damaged_by_you = true;
                    }
                    if target.is_you() && !hit_yourself {
                        // Engagement in this fight, recorded on the attacker.
                        // Set here rather than read off the session-wide
                        // `hostile` set; see `fought_you`.
                        engaged_you = true;
                        incoming = Some(IncomingHit {
                            at: entry.timestamp,
                            source: source_name,
                            ability: ability_label,
                            amount: *amount,
                        });
                    }
                }
                if engaged_you {
                    enc.entry(source, &player).fought_you = true;
                }
                // On the time axis, once, for both sides of the hit. After
                // `enc.entry` above rather than inside it: the source needs a
                // canonical key, and `entry` is what creates one.
                enc.note_ticks(entry.timestamp, &source.key(), *amount, target.is_you());
                // Buffered outside the encounter so a death that opens its own
                // encounter still has the run-up available.
                if let Some(hit) = incoming {
                    self.recent_incoming.push(hit);
                    let cutoff = entry.timestamp - DEATH_WINDOW;
                    self.recent_incoming.retain(|h| h.at >= cutoff);
                }
                self.last_combat = entry.timestamp;
                enc.end = entry.timestamp;
            }
            Event::Miss {
                source,
                target,
                ability,
                flags,
            } => {
                self.ensure_open(entry.timestamp);
                let player = self.player.clone();
                let enc = self.current.as_mut().unwrap();
                let name = ability.clone().unwrap_or_else(|| "melee".to_string());
                {
                    let s = enc.entry(source, &player);
                    s.misses += 1;
                    s.by_ability.entry(name.clone()).or_default().misses += 1;
                    // A flurry that misses is still a flurry.
                    for f in flags.names() {
                        *s.swings_by_flag.entry(f.to_string()).or_default() += 1;
                    }
                }
                if source.is_you() {
                    enc.note_timeline(entry.timestamp, &name, Outcome::Miss, 0, "melee");
                }
                enc.entry(target, &player).attacks_missed += 1;
                self.last_combat = entry.timestamp;
                enc.end = entry.timestamp;
            }
            Event::Avoided {
                source,
                target,
                how,
                flags,
            } => {
                self.ensure_open(entry.timestamp);
                let player = self.player.clone();
                let enc = self.current.as_mut().unwrap();
                {
                    let s = enc.entry(source, &player);
                    s.misses += 1;
                    *s.swings_stopped_by.entry(how.clone()).or_default() += 1;
                    // A flurry stopped by a parry still flurried.
                    for f in flags.names() {
                        *s.swings_by_flag.entry(f.to_string()).or_default() += 1;
                    }
                }
                {
                    let t = enc.entry(target, &player);
                    t.avoided += 1;
                    *t.avoided_by.entry(how.clone()).or_default() += 1;
                }
                if target.is_you() {
                    enc.entry(source, &player).fought_you = true;
                }
                // Counted as a miss on the timeline for the same reason the
                // meter counts it as one: from your side, the swing produced
                // nothing. The log names no ability on these lines.
                if source.is_you() {
                    enc.note_timeline(entry.timestamp, "melee", Outcome::Miss, 0, "melee");
                }
                self.last_combat = entry.timestamp;
                enc.end = entry.timestamp;
            }
            Event::Heal {
                source,
                target,
                amount,
                attempted,
                spell,
                over_time,
                flags,
            } => {
                // Healing alone does not open a fight; out-of-combat healing is
                // constant in EverQuest and would glue everything together.
                if self.current.is_none() {
                    return closed;
                }
                let player = self.player.clone();
                let enc = self.current.as_mut().unwrap();
                let src_is_you = source.is_you();
                // Unnamed heals still need a bucket, or a healer's breakdown
                // silently loses everything the client did not name.
                let spell_name = spell.clone().unwrap_or_else(|| {
                    if *over_time { "heal over time" } else { "heal" }.to_string()
                });
                let crit = flags.is_crit();
                // The mechanism, recorded for the same reason damage records
                // it: one cast of a heal-over-time lands a dozen ticks, and
                // without knowing which rows are ticks their count reads as a
                // count of casts.
                let heal_kind = if *over_time { "hot" } else { "heal" };
                {
                    let s = enc.entry(source, &player);
                    s.healing_done += *amount;
                    s.heals += 1;
                    if crit {
                        s.heal_crits += 1;
                    }
                    // Only from lines that stated both numbers. Treating a
                    // one-number line as zero overheal would read as "none
                    // wasted" when the truth is that the client did not say.
                    if let Some(full) = attempted {
                        s.heals_measured_for_overheal += 1;
                        s.healing_attempted += *full;
                        s.over_healing += full.saturating_sub(*amount);
                    }
                    let a = s.healing_by_spell.entry(spell_name.clone()).or_default();
                    if a.kind.is_empty() {
                        a.kind = heal_kind.to_string();
                    }
                    a.record_hit(*amount, crit);
                }
                // Your own healing on the timeline, on the same footing as
                // your damage. A heal-over-time is a duration effect like any
                // other and its lane is drawn as the stretch it ran, which is
                // the question it raises; before this, healing had no place on
                // the chart at all.
                if src_is_you {
                    let outcome = if crit { Outcome::Crit } else { Outcome::Hit };
                    enc.note_timeline(entry.timestamp, &spell_name, outcome, *amount, heal_kind);
                }
                {
                    let t = enc.entry(target, &player);
                    t.healing_received += *amount;
                    if src_is_you {
                        t.healed_by_you = true;
                    }
                }
            }
            Event::Death { victim, killer } => {
                self.ensure_open(entry.timestamp);
                let player = self.player.clone();
                let enc = self.current.as_mut().unwrap();
                // A creature killed by something of its own name is the same
                // proof a same-name attack is, and it is the last thing the
                // pair does — worth catching, since a short fight may produce
                // no attack line naming both.
                let shared_name = killer
                    .as_ref()
                    .is_some_and(|k| !k.is_you() && k.key() == victim.key());
                {
                    let v = enc.entry(victim, &player);
                    v.deaths += 1;
                    if shared_name {
                        v.name_shared = true;
                    }
                }
                if let Some(k) = killer {
                    enc.entry(k, &player).killing_blows += 1;
                }
                // Only your own deaths get a post-mortem: the buffer only
                // holds damage aimed at you, so attaching it to a mob's death
                // would be nonsense.
                let (final_blows, damage_in_window) = if victim.is_you() {
                    let cutoff = entry.timestamp - DEATH_WINDOW;
                    let mut blows: Vec<IncomingHit> = self
                        .recent_incoming
                        .iter()
                        .filter(|h| h.at >= cutoff)
                        .cloned()
                        .collect();
                    let total = blows.iter().map(|h| h.amount).sum();
                    blows.reverse();
                    blows.truncate(DEATH_BLOWS_SHOWN);
                    (blows, total)
                } else {
                    (Vec::new(), 0)
                };
                enc.deaths.push(DeathRecord {
                    timestamp: entry.timestamp,
                    victim: victim.display(&player),
                    killer: killer.as_ref().map(|k| k.display(&player)),
                    final_blows,
                    damage_in_window,
                });
                self.last_combat = entry.timestamp;
                enc.end = entry.timestamp;
                // Nothing keeps running on a corpse, so every span still open
                // on it stops here rather than being drawn to its predicted
                // end well past the kill.
                {
                    let name = victim.display(&self.player);
                    self.end_effect(entry.timestamp, &name, None);
                }
                // A corpse is not a pet. Nothing else would ever drop it: the
                // live set is deliberately kept across encounters, and a dead
                // creature casts no more spells to wear off, so without this
                // the charm outlives the kill for the rest of the session.
                self.end_charm(entry.timestamp, victim, false);
            }
            Event::Loot {
                item,
                quantity,
                source,
                disposition,
            } => {
                // Loot arrives just after a kill, so attribute it to the fight
                // that is still open rather than opening a new one.
                if let Some(enc) = self.current.as_mut() {
                    let (fate, destination, sold) = LootFate::split(disposition);
                    enc.loot.push(LootRecord {
                        timestamp: entry.timestamp,
                        item: item.clone(),
                        quantity: *quantity,
                        source: source.as_ref().map(|s| s.display(&self.player)),
                        sold_for_copper: sold,
                        fate,
                        destination,
                    });
                }
            }
            Event::CoinLoot { coin } => {
                if let Some(enc) = self.current.as_mut() {
                    enc.coin_copper += coin.as_copper();
                }
            }
            _ => {}
        }
        closed
    }

    fn ensure_open(&mut self, timestamp: i64) {
        if self.current.is_none() {
            self.current = Some(Encounter {
                marks: Vec::new(),
                effects: Vec::new(),
                id: self.next_id,
                zone: self.zone.clone(),
                start: timestamp,
                end: timestamp,
                actors: HashMap::new(),
                dealt_ticks: HashMap::new(),
                taken_ticks: Vec::new(),
                ticks_retained: true,
                deaths: Vec::new(),
                loot: Vec::new(),
                coin_copper: 0,
                resists: HashMap::new(),
                timeline: Vec::new(),
                timeline_dropped: 0,
                timeline_retained: true,
            });
            self.next_id += 1;
            self.last_combat = timestamp;
            // A charm held across the gap between fights keeps running, but
            // its clock must restart here. Leaving it at the previous fight's
            // end counted the lull as charmed time: a 42-second pull reported
            // 73 charmed seconds, and `charm_uptime` capped that to a tidy
            // "100% of the fight, breaking 1 time" — a sentence that cannot be
            // true, sitting on top of a figure that was not either.
            for since in self.charm_since.values_mut() {
                *since = timestamp;
            }
            // The cast that started the pull happened before anything had been
            // damaged, so there was no encounter to count it against. Crediting
            // it here is the difference between "you cast this five times" and
            // four, every fight.
            let lead: Vec<(i64, String)> = self
                .pending_casts
                .drain(..)
                .filter(|(at, _)| timestamp - at <= CAST_LEAD_WINDOW)
                .collect();
            let player = self.player.clone();
            if let Some(enc) = self.current.as_mut() {
                for (_, spell) in lead {
                    enc.entry(&Actor::You, &player)
                        .by_ability
                        .entry(spell)
                        .or_default()
                        .casts += 1;
                }
            }
        }
    }

    /// Count a cast of yours against the fight it belongs to.
    ///
    /// A cast outside combat is held rather than counted, and never opens an
    /// encounter: buffing between pulls is not a fight, and letting a spell
    /// start one would fill the history with encounters in which nothing
    /// happened. It is credited only if a fight starts shortly afterwards.
    fn note_cast(&mut self, timestamp: i64, spell: &str) {
        let player = self.player.clone();
        match self.current.as_mut() {
            Some(enc) => {
                enc.entry(&Actor::You, &player)
                    .by_ability
                    .entry(spell.to_string())
                    .or_default()
                    .casts += 1;
            }
            None => {
                self.pending_casts.push((timestamp, spell.to_string()));
                let cutoff = timestamp - CAST_LEAD_WINDOW;
                self.pending_casts.retain(|(at, _)| *at >= cutoff);
            }
        }
    }

    /// Close the open encounter, returning it if it was worth keeping.
    pub fn close(&mut self) -> Option<Encounter> {
        self.task_turn = None;
        // A charm still held when the fight ends counts up to that moment;
        // otherwise the most common case — charming right through to the kill
        // — would report zero uptime.
        let ends_at = self.current.as_ref().map(|e| e.end);
        let tails = std::mem::take(&mut self.charm_tails);
        if let (Some(end), Some(enc)) = (ends_at, self.current.as_mut()) {
            for (key, since) in self.charm_since.iter() {
                if let Some(st) = enc.actors.get_mut(key) {
                    st.charmed_seconds += (end - *since).max(0);
                }
            }
            // A break the fight went on past was held right up to it; one
            // after the last blow was held to the last blow.
            for (key, from, broke) in tails {
                if let Some(st) = enc.actors.get_mut(&key) {
                    st.charmed_seconds += (broke.min(end) - from).max(0);
                }
            }
        }
        // Charm survives the fight boundary in the game. The interval clock
        // does not: `ensure_open` restarts it at the next fight's first line,
        // so the lull in between is nobody's charmed time. Parking it at this
        // fight's end keeps the value sane for anything that reads it before
        // then.
        for since in self.charm_since.values_mut() {
            *since = ends_at.unwrap_or(*since);
        }

        // A stun still on you when the fight ends counts up to that moment —
        // the same reason a charm does. Dying stunned is the common case and
        // would otherwise report zero.
        if let (Some(since), Some(end)) = (self.stunned_since, ends_at) {
            let player = self.player.clone();
            if let Some(enc) = self.current.as_mut() {
                enc.entry(&Actor::You, &player).stunned_seconds += (end - since).max(0);
            }
            self.stunned_since = Some(end);
        }

        let mut enc = self.current.take()?;
        for st in enc.actors.values_mut() {
            fold_proc_casts(st);
            fold_heal_casts(st);
        }
        if enc.is_significant() && enc.involves_you() {
            Some(enc)
        } else {
            // An encounter with no damage was opened by a stray miss or death
            // message; reuse its id rather than leaving a gap.
            self.next_id -= 1;
            None
        }
    }

    /// Close any open encounter at end of input.
    pub fn flush(&mut self) -> Option<Encounter> {
        self.close()
    }

    /// Has everything you were fighting died?
    ///
    /// The test for whether a kill was *the* kill. Engagement is proven in
    /// either direction — you hit it, or it hit you — because a creature
    /// beating on you that you have not swung at yet is still very much part
    /// of the fight. Anything holding for you is excluded: a charmed mob is on
    /// your side while the charm lasts, and a pet was never an enemy.
    ///
    /// A corpse is required, not merely an absence of live enemies. A fight
    /// whose opponent is a creature your charmed pet is beating on has no
    /// *engaged* enemy at all by this definition, and treating that as a win
    /// would cut every charm fight short at the first lull.
    fn fight_is_won(&self) -> bool {
        let Some(enc) = self.current.as_ref() else {
            return false;
        };
        let mut killed_one = false;
        for (key, s) in &enc.actors {
            if key == "you" || s.is_yours() || self.charmed.contains_key(key) {
                continue;
            }
            // Engaged in *this* fight. Bystanders — the dozen creatures
            // buffing each other across the room, never touched and never
            // touching you — are not what the fight is waiting on.
            if !(s.damaged_by_you || s.fought_you) {
                continue;
            }
            // A creature's pet dies with it, and the log never says so: "A
            // greater mummy pet" simply stops once the mummy is slain. Waiting
            // for its death held one fight open for four minutes and fourteen
            // kills, every later pull folding into it. Its owner's death is
            // the one to wait for.
            if s.summoned && owner_died(enc, &s.name) {
                continue;
            }
            if s.deaths == 0 {
                return false;
            }
            killed_one = true;
        }
        killed_one
    }

    /// Does this line belong to the *next* fight rather than this one?
    ///
    /// A won fight stays open for a few seconds so the corpse can pay out.
    /// That window was also absorbing the next pull: chain-pulling a dungeon,
    /// where the next creature is on you within a second or two of the last
    /// one dying, produced a single encounter that ran for as long as the
    /// player kept pulling — 400 seconds and nine creatures in one Castle of
    /// Mistmoore chain. Nothing showed up in the history until the chain
    /// finally broke, and when it did it was one row containing eight mobs
    /// that had nothing to do with each other.
    ///
    /// So the settle window admits loot and coin, and nothing else. A creature
    /// swinging in it starts a new fight — unless it is already here and still
    /// alive, which is what keeps a charmed pet's own target, and a dying
    /// mob's last damage-shield tick, from splitting anything.
    fn starts_a_new_fight(&self, event: &crate::event::Event) -> bool {
        // (A task step completing mid-fight is the other way a fight ends
        // with something still standing: see `turns_on_a_task`.)
        use crate::event::Event;
        if !self.fight_is_won() {
            return false;
        }
        let Some(enc) = self.current.as_ref() else {
            return false;
        };
        let others: Vec<String> = match event {
            Event::Damage { source, target, .. }
            | Event::Miss { source, target, .. }
            | Event::Avoided { source, target, .. } => {
                vec![source.key(), target.key()]
            }
            Event::Death { victim, .. } => vec![victim.key()],
            // Loot, coin, casts, everything else: the point of the window.
            _ => return false,
        };
        others.iter().any(|k| {
            if k == "you" || self.charmed.contains_key(k) {
                return false;
            }
            if enc.actors.get(k).is_some_and(|s| s.is_yours()) {
                return false;
            }
            // Absent, a corpse, or a bystander only now joining in. A
            // creature of the same name swinging again is a different one,
            // since the log gives no way to tell two of them apart.
            enc.actors
                .get(k)
                .is_none_or(|s| s.deaths > 0 || !(s.damaged_by_you || s.fought_you))
        })
    }

    /// Keep `task_turn` current: open one when a task step completes during a
    /// fight, and drop it once a creature from before it is fought again.
    fn note_task_turn(&mut self, entry: &LogEntry) {
        use crate::event::Event;
        match &entry.event {
            Event::TaskUpdated { .. } => {
                let Some(enc) = self.current.as_ref() else {
                    return;
                };
                let standing: std::collections::HashSet<String> = enc
                    .actors
                    .iter()
                    .filter(|(_, s)| {
                        !s.is_yours() && s.deaths == 0 && (s.damaged_by_you || s.fought_you)
                    })
                    .map(|(k, _)| k.clone())
                    .collect();
                // Nothing left standing: the kill already ends the fight.
                self.task_turn = (!standing.is_empty()).then_some((entry.timestamp, standing));
            }
            Event::Damage { source, target, .. }
            | Event::Miss { source, target, .. }
            | Event::Avoided { source, target, .. } => {
                // The rest of the second the step completed in still belongs
                // to the phase it ended: Scorn's last swing is logged after
                // the task line, in the same second.
                let fought_again = self.task_turn.as_ref().is_some_and(|(at, old)| {
                    entry.timestamp > *at
                        && (old.contains(&source.key()) || old.contains(&target.key()))
                });
                if fought_again {
                    self.task_turn = None;
                }
            }
            _ => {}
        }
    }

    /// Does this line open the next phase of a scripted fight?
    ///
    /// Only after a task step completed mid-fight (`task_turn`), and only for
    /// a creature this fight has not seen, trading blows with one it has: a
    /// party member or a pet already in it is not a new opponent.
    fn turns_on_a_task(&self, event: &crate::event::Event) -> bool {
        use crate::event::Event;
        let (Some(_), Some(enc)) = (&self.task_turn, self.current.as_ref()) else {
            return false;
        };
        let keys = match event {
            Event::Damage { source, target, .. }
            | Event::Miss { source, target, .. }
            | Event::Avoided { source, target, .. } => [source.key(), target.key()],
            _ => return false,
        };
        // A creature only just seen, fighting something already in this
        // fight. Not a tick with no caster named ("an unseen attacker"), and
        // not a corpse's lingering DoT: both trail the phase that just ended.
        let known = |k: &str| k == "you" || enc.actors.contains_key(k);
        let new = |k: &str| {
            !known(k)
                && k != crate::event::UNSEEN_ATTACKER
                && !k.ends_with("'s corpse")
                && !self.charmed.contains_key(k)
                && !self.pet_owners.contains_key(k)
        };
        let [a, b] = &keys;
        (new(a) && known(b)) || (new(b) && known(a))
    }

    /// Has the open fight finished?
    ///
    /// Two deadlines, because "the fight is over" is knowable two ways. When
    /// everything you were fighting is dead the log has *said* so, and all
    /// that is left to wait for is the corpse: [`KILL_SETTLE_SECONDS`], long
    /// enough for the coin and the loot to arrive on the encounter they came
    /// from. Otherwise the fight ended without a kill — the mob fled, you
    /// gated out — and only silence proves it, which takes the full
    /// [`idle_timeout`](Self::with_idle_timeout).
    ///
    /// Deliberately computed rather than latched at the kill: an add that
    /// wades in after the last corpse is an enemy still standing again, and
    /// the window widens back out on its own.
    fn is_stale(&self, now: i64) -> bool {
        if self.current.is_none() {
            return false;
        }
        let quiet = now - self.last_combat;
        if self.fight_is_won() {
            quiet > KILL_SETTLE_SECONDS
        } else {
            quiet > self.idle_timeout
        }
    }

    /// Close a fight that has finished, without waiting for another line.
    ///
    /// `push` can only notice a fight has ended when the next line arrives to
    /// prompt it, which is fine for a log read from a file and useless for one
    /// followed live: stop fighting and stand still and nothing is written, so
    /// the fight stayed open and stayed out of the history for as long as the
    /// player kept quiet. Called on the daemon's tick, which runs whether or
    /// not the log said anything.
    pub fn close_if_idle(&mut self, now: i64) -> Option<Encounter> {
        self.is_stale(now).then(|| self.close()).flatten()
    }
}

/// Fold a proc's casts onto the row its damage landed under.
///
/// A proc is cast by its ranked name and lands by its base one: the buff
/// Spirit of the Puma casts `Puma Maw II`, and the hit reads
/// "for 154 points of prismatic damage by Puma Maw". That produced two rows —
/// eighteen casts and no damage, eighteen hits and no casts — so the output
/// list carried a phantom ability doing nothing, and the real one looked as
/// though it had never been cast.
///
/// Only cast-only rows are folded, and only onto a row that took damage under
/// the base name. Most spells land under the name they were cast with —
/// Envenomed Bolt X does — and folding those would split one ability in two
/// rather than join two into one.
pub(super) fn fold_proc_casts(st: &mut ActorStats) {
    let folds: Vec<(String, String)> = st
        .by_ability
        .iter()
        .filter(|(_, a)| a.casts > 0 && a.total == 0 && a.hits == 0)
        .filter_map(|(name, _)| {
            let base = crate::spell::base_spell_name(name);
            if base == name.as_str() {
                return None;
            }
            let base = base.to_string();
            st.by_ability
                .get(&base)
                .filter(|t| t.total > 0)
                .map(|_| (name.clone(), base))
        })
        .collect();
    for (ranked, base) in folds {
        let Some(from) = st.by_ability.remove(&ranked) else {
            continue;
        };
        if let Some(to) = st.by_ability.get_mut(&base) {
            to.casts += from.casts;
        }
    }
}

/// Give each healing spell the number of times it was actually cast.
///
/// Casts are counted from the line that begins them, which lands in
/// `by_ability` — the damage breakdown — because nothing at that moment says
/// whether the spell will heal or hurt. The healing breakdown therefore had no
/// cast count at all, and the column showing its landings was read as one: a
/// heal-over-time cast once and ticking twelve times reported twelve casts.
///
/// Matched on the base name, since the log writes the rank on the cast line
/// (`Superior Healing IV`) and the heal line may not.
pub(super) fn fold_heal_casts(st: &mut ActorStats) {
    if st.healing_by_spell.is_empty() {
        return;
    }
    for (name, heal) in st.healing_by_spell.iter_mut() {
        heal.casts = st
            .by_ability
            .iter()
            .filter(|(cast_name, _)| crate::spell::same_spell(cast_name, name))
            .map(|(_, a)| a.casts)
            .sum();
    }
}

/// Whether the creature a pet is named for has died in this fight.
pub(super) fn owner_died(enc: &Encounter, pet: &str) -> bool {
    crate::event::pet_owner_in_name(pet)
        .and_then(|owner| enc.actors.get(&owner.to_lowercase()))
        .is_some_and(|o| o.deaths > 0)
}

pub(super) fn kind_label(k: DamageKind) -> &'static str {
    match k {
        DamageKind::Melee => "melee",
        DamageKind::DirectSpell => "spell",
        DamageKind::DamageOverTime => "dot",
        DamageKind::DamageShield => "damage shield",
    }
}
