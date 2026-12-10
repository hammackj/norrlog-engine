//! Alternate advancement catalogue, read from `/alt list`.
//!
//! # What `/alt list` gives us
//!
//! The client dumps the abilities available to your class combination, one
//! block per rank:
//!
//! ```text
//! Ability #3815: Destructive Cascade
//! Description: ...increases the damage dealt by your critical damage over time spells by 125%.
//! Cost per Level: 2
//! Ability #3815: Destructive Cascade
//! Description: ...by 150%.
//! Cost per Level: 4
//! ```
//!
//! Repeated IDs are successive ranks, not duplicates. Nothing in the dump
//! states which rank you currently hold — that comes from the purchase lines
//! the client writes when you buy one, which this module is matched against.
//!
//! # The dump is capped
//!
//! Every observed dump stops at exactly [`DUMP_CAP`] entries, and two dumps
//! taken eleven minutes apart were identical. So the catalogue in the log is a
//! *prefix* of the real one, and a ladder can be cut short: on the character
//! this was built against, Destructive Cascade's three ranks match the
//! purchase history exactly, while Steadfast Will shows two ranks despite rank
//! six having been bought.
//!
//! Consequently this module reports **ranks seen**, never "max rank", and
//! flags any ability whose owned rank exceeds what the dump showed. Repeated
//! dumps are merged rather than replaced, so coverage can only improve.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Entries after which every observed `/alt list` dump stops.
///
/// Not a rule of the game we can verify — an observation. It is recorded so
/// that a dump of exactly this length can be reported as probably truncated
/// rather than silently trusted as complete.
pub const DUMP_CAP: usize = 100;

/// Split a toggle ability's name into its base name and its state.
///
/// The client models a switchable ability as two abilities sharing one rank
/// ladder: `Symphonic Aura: Disabled` holds the odd ranks and
/// `Symphonic Aura: Enabled` the even ones, and buying the next rank is how you
/// flip it. So the ladder runs 1..10 for what the player has as five ranks, and
/// the paid ranks alternate with free ones — the wiki lists Symphonic Aura's
/// costs as `0/0/3/0/3/0/3/0/3/0`, which is exactly what the log shows.
///
/// Taken apart, the two halves look like two half-finished abilities, each
/// missing every other rank. Together they are one ability at rank 5 that cost
/// 12 points and is currently on.
///
/// Returns `None` for an ordinary ability. Matching is case-insensitive because
/// these names are compared as lowercased keys in places.
pub fn toggle_parts(name: &str) -> Option<(&str, bool)> {
    let lower = name.to_ascii_lowercase();
    for (suffix, enabled) in [(": enabled", true), (": disabled", false)] {
        if lower.ends_with(suffix) {
            return Some((name[..name.len() - suffix.len()].trim_end(), enabled));
        }
    }
    None
}

/// The rank the player actually has, from the rank the client counts.
///
/// A toggle spends two client ranks per real one — one to pay for it, one to
/// switch it back on — so client rank 10 is rank 5. Ordinary abilities are
/// unchanged.
pub fn real_rank(client_rank: u32, is_toggle: bool) -> u32 {
    if is_toggle {
        client_rank.div_ceil(2)
    } else {
        client_rank
    }
}

/// One purchasable rank of an ability.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AaRank {
    /// 1-based, in the order the dump listed them.
    pub rank: u32,
    pub cost: u32,
    pub description: String,
}

/// An ability as the game's own data describes it, beside `/alt list`:
/// for example the server's AA messages, which are not capped as the dump
/// is. Merged into the report by name.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct KnownAa {
    pub name: String,
    /// The ranks known, each by its number; there may be gaps.
    pub ranks: Vec<AaRank>,
    /// The ladder's top rank, when the top has been seen.
    pub top: Option<u32>,
    /// The rank held, when the source says.
    pub held: Option<u32>,
}

/// An ability as described by `/alt list`, with what we know you own.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AaAbility {
    pub id: u32,
    pub name: String,
    pub ranks: Vec<AaRank>,
    /// Highest rank seen bought in the log, numbered as the client numbers the
    /// ladder. Ranks bought before logging began are invisible, so this is a
    /// floor. For a toggle this counts both the paid rank and the free flip
    /// back on, so it runs to twice `real_owned_rank`.
    pub owned_rank: u32,
    /// The rank the player has, which for a toggle is half of `owned_rank`.
    #[serde(default)]
    pub real_owned_rank: u32,
    /// True when the client splits this ability into `: Enabled` / `: Disabled`
    /// halves sharing one ladder.
    #[serde(default)]
    pub is_toggle: bool,
    /// Points spent on it within the log.
    pub spent: u32,
    /// Cost of the ranks listed above `owned_rank`. `None` when the dump did
    /// not show enough of the ladder for the answer to mean anything.
    pub cost_to_finish: Option<u32>,
    /// Owned more ranks than the dump listed — proof the ladder is cut short.
    pub truncated: bool,
    /// The ladder's top rank, when the game's own data has shown it.
    #[serde(default)]
    pub top: Option<u32>,
    /// Ranks filled in from the game's own data ([`KnownAa`]) rather than
    /// the dump; an ability with none in the dump has id 0.
    #[serde(default)]
    pub from_game: bool,
}

/// Everything the AA catalogue view shows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AaReport {
    pub abilities: Vec<AaAbility>,
    /// Entries in the most recent dump, before merging.
    pub last_dump_entries: usize,
    /// The dump stopped exactly on the cap, so the catalogue is incomplete.
    pub dump_probably_truncated: bool,
    /// Abilities bought that no dump ever described.
    pub undescribed: Vec<String>,
    /// Total cost of every unowned rank we can actually see.
    pub visible_cost_to_finish: u32,
    /// Abilities the game's own data added to or filled in.
    #[serde(default)]
    pub from_game: usize,
}

/// Accumulates `/alt list` dumps and matches them against purchases.
#[derive(serde::Serialize, serde::Deserialize, Debug, Default)]
pub struct AaCatalog {
    /// Ability id to (name, ranks).
    known: HashMap<u32, (String, Vec<AaRank>)>,
    /// Ranks accumulated for the dump currently being read.
    pending: HashMap<u32, Vec<AaRank>>,
    /// The entry awaiting its `Cost per Level:` line.
    open: Option<(u32, String)>,
    last_dump_entries: usize,
    in_dump: usize,
}

impl AaCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Note an `Ability #N: Name` line.
    ///
    /// A dump is not delimited in the log — it simply starts, and combat lines
    /// resume after it. So an entry arriving while another is still open ends
    /// the previous one, and the run is closed lazily by [`Self::report`].
    pub fn on_entry(&mut self, id: u32, name: &str) {
        self.open = Some((id, name.to_string()));
        if self.in_dump == 0 {
            // A fresh run: start collecting again rather than doubling the
            // rank counts of the run before it.
            self.pending.clear();
        }
        self.in_dump += 1;
        self.known
            .entry(id)
            .or_insert_with(|| (name.to_string(), Vec::new()));
    }

    /// Note the `Cost per Level: N` line that closes an entry.
    pub fn on_cost(&mut self, cost: u32, description: &str) {
        let Some((id, _)) = self.open.take() else {
            return;
        };
        let ranks = self.pending.entry(id).or_default();
        ranks.push(AaRank {
            rank: ranks.len() as u32 + 1,
            cost,
            description: description.to_string(),
        });
    }

    /// Note any line that is not part of a dump, ending the current run.
    pub fn on_other(&mut self) {
        if self.in_dump == 0 {
            return;
        }
        self.last_dump_entries = self.in_dump;
        self.in_dump = 0;
        self.open = None;
        // Merge: a later dump may show more of a ladder than an earlier one,
        // never fewer, so keep whichever saw further.
        for (id, ranks) in self.pending.drain() {
            if let Some((_, existing)) = self.known.get_mut(&id) {
                if ranks.len() > existing.len() {
                    *existing = ranks;
                }
            }
        }
    }

    /// Entries in the latest dump: the one being read, if any.
    fn dump_entries(&self) -> usize {
        if self.in_dump > 0 {
            self.in_dump
        } else {
            self.last_dump_entries
        }
    }

    pub fn is_empty(&self) -> bool {
        self.known.is_empty()
    }

    /// Cross-reference the catalogue with what has been bought.
    ///
    /// `owned` maps lowercased ability name to (highest rank, points spent).
    ///
    /// A dump still being read counts as far as its complete rows go, by
    /// the same rule as a finished one (the longer ladder wins), so a log
    /// that ends mid-dump, or a report asked for before the next line, sees
    /// it. An entry still waiting for its cost line adds nothing.
    pub fn report(&self, owned: &HashMap<String, (u32, u32)>, game: &[KnownAa]) -> AaReport {
        // Toggles are left to the dump: the game files each half apart, and
        // the dump's one ladder is how they are counted here.
        let game: HashMap<String, &KnownAa> = game
            .iter()
            .filter(|k| toggle_parts(&k.name).is_none())
            .map(|k| (k.name.to_lowercase(), k))
            .collect();
        let mut abilities: Vec<AaAbility> = self
            .known
            .iter()
            .map(|(id, (name, ranks))| {
                let ranks = match self.pending.get(id) {
                    Some(reading) if self.in_dump > 0 && reading.len() > ranks.len() => reading,
                    _ => ranks,
                };
                let known = game.get(&name.to_lowercase()).copied();
                // Purchases are folded under the base name, so a toggle's
                // catalogue entry has to look itself up without its suffix or
                // it reports owning nothing.
                let toggle = toggle_parts(name);
                let lookup = toggle.map(|(b, _)| b).unwrap_or(name).to_lowercase();
                let (owned_rank, spent) = owned.get(&lookup).copied().unwrap_or((0, 0));
                if let Some(k) = known {
                    return filled(*id, name, ranks, k, owned_rank, spent);
                }
                let truncated = owned_rank as usize > ranks.len();
                AaAbility {
                    id: *id,
                    // Shown as the player knows it, not as the client files it.
                    name: toggle
                        .map(|(b, _)| b.to_string())
                        .unwrap_or_else(|| name.clone()),
                    is_toggle: toggle.is_some(),
                    real_owned_rank: real_rank(owned_rank, toggle.is_some()),
                    // Only meaningful when the dump showed at least as far as
                    // we have already climbed.
                    cost_to_finish: (!truncated).then(|| {
                        ranks
                            .iter()
                            .filter(|r| r.rank > owned_rank)
                            .map(|r| r.cost)
                            .sum()
                    }),
                    owned_rank,
                    spent,
                    truncated,
                    ranks: ranks.clone(),
                    top: None,
                    from_game: false,
                }
            })
            .collect();
        // What the game knows that no dump listed.
        let dumped: std::collections::HashSet<String> =
            self.known.values().map(|(n, _)| n.to_lowercase()).collect();
        for (lower, k) in &game {
            if dumped.contains(lower) {
                continue;
            }
            let (owned_rank, spent) = owned.get(lower).copied().unwrap_or((0, 0));
            abilities.push(filled(0, &k.name, &[], k, owned_rank, spent));
        }

        // Unfinished and cheapest-to-finish first: that is the buy list.
        abilities.sort_by(|a, b| {
            let a_done = a.cost_to_finish == Some(0);
            let b_done = b.cost_to_finish == Some(0);
            a_done
                .cmp(&b_done)
                .then(
                    a.cost_to_finish
                        .unwrap_or(u32::MAX)
                        .cmp(&b.cost_to_finish.unwrap_or(u32::MAX)),
                )
                .then(a.name.cmp(&b.name))
        });

        // A toggle described under either half describes the whole ability, so
        // record the base name too. Without this the unseen half is reported as
        // an ability no dump ever described, when it is not a separate ability
        // at all.
        let described: std::collections::BTreeSet<String> = self
            .known
            .values()
            .flat_map(|(n, _)| {
                let base = toggle_parts(n).map(|(b, _)| b.to_lowercase());
                std::iter::once(n.to_lowercase()).chain(base)
            })
            .chain(game.keys().cloned())
            .collect();
        let mut undescribed: Vec<String> = owned
            .iter()
            .filter(|(k, _)| !described.contains(*k))
            .map(|(k, _)| k.clone())
            .collect();
        undescribed.sort();

        AaReport {
            from_game: abilities.iter().filter(|a| a.from_game).count(),
            visible_cost_to_finish: abilities.iter().filter_map(|a| a.cost_to_finish).sum(),
            last_dump_entries: self.dump_entries(),
            dump_probably_truncated: self.dump_entries() >= DUMP_CAP,
            undescribed,
            abilities,
        }
    }
}

/// An ability with the game's own data folded in: the dump's ranks where it
/// listed them, the game's where it did not; the rank held is the higher of
/// the log's purchases and what the game says.
fn filled(
    id: u32,
    name: &str,
    dumped: &[AaRank],
    k: &KnownAa,
    log_rank: u32,
    spent: u32,
) -> AaAbility {
    let mut by_rank: std::collections::BTreeMap<u32, AaRank> =
        k.ranks.iter().map(|r| (r.rank, r.clone())).collect();
    for r in dumped {
        let mut r = r.clone();
        if r.description.is_empty() {
            if let Some(g) = by_rank.get(&r.rank) {
                r.description = g.description.clone();
            }
        }
        by_rank.insert(r.rank, r);
    }
    let ranks: Vec<AaRank> = by_rank.into_values().collect();
    let owned_rank = log_rank.max(k.held.unwrap_or(0));
    let highest = ranks.last().map(|r| r.rank).unwrap_or(0);
    let truncated = owned_rank > highest;
    // The cost to the top, only when the top is known and so is every rank
    // between it and the one held: a ladder whose top the game has not shown
    // is not finished just because its known ranks are bought.
    let top = k.top.unwrap_or(highest);
    let above = |r: &&AaRank| r.rank > owned_rank && r.rank <= top;
    let complete = k.top.is_some()
        && ranks.iter().filter(above).count() as u32 == top.saturating_sub(owned_rank);
    AaAbility {
        id,
        name: name.to_string(),
        is_toggle: false,
        real_owned_rank: owned_rank,
        cost_to_finish: (!truncated && complete)
            .then(|| ranks.iter().filter(above).map(|r| r.cost).sum()),
        owned_rank,
        spent,
        truncated,
        ranks,
        top: k.top,
        from_game: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(c: &mut AaCatalog, entries: &[(u32, &str, u32)]) {
        for (id, name, cost) in entries {
            c.on_entry(*id, name);
            c.on_cost(*cost, "");
        }
        c.on_other();
    }

    fn owned(pairs: &[(&str, u32, u32)]) -> HashMap<String, (u32, u32)> {
        pairs
            .iter()
            .map(|(n, r, s)| (n.to_lowercase(), (*r, *s)))
            .collect()
    }

    /// Repeated ids are successive ranks. This is the whole format.
    #[test]
    fn a_repeated_ability_id_builds_a_rank_ladder() {
        let mut c = AaCatalog::new();
        feed(
            &mut c,
            &[
                (3815, "Destructive Cascade", 2),
                (3815, "Destructive Cascade", 4),
                (3815, "Destructive Cascade", 6),
            ],
        );
        let r = c.report(&owned(&[("Destructive Cascade", 2, 6)]), &[]);
        assert_eq!(r.abilities.len(), 1);
        let d = &r.abilities[0];
        assert_eq!(d.ranks.len(), 3);
        assert_eq!(
            d.ranks.iter().map(|x| x.cost).collect::<Vec<_>>(),
            vec![2, 4, 6]
        );
        assert_eq!(d.owned_rank, 2);
        // Only rank 3 is left, at 6 points.
        assert_eq!(d.cost_to_finish, Some(6));
        assert!(!d.truncated);
    }

    /// The dump is a prefix of the real catalogue, so owning more ranks than
    /// it lists is expected and must not be reported as a finished ability.
    #[test]
    fn owning_past_the_listed_ladder_is_flagged_not_reported_as_complete() {
        let mut c = AaCatalog::new();
        feed(
            &mut c,
            &[(434, "Steadfast Will", 6), (434, "Steadfast Will", 3)],
        );
        let r = c.report(&owned(&[("Steadfast Will", 6, 16)]), &[]);
        let s = &r.abilities[0];
        assert!(s.truncated, "rank 6 owned but only 2 ranks listed");
        assert_eq!(
            s.cost_to_finish, None,
            "no honest answer from a cut-short ladder"
        );
    }

    /// Two dumps must not double the ladder.
    #[test]
    fn repeating_a_dump_does_not_double_the_ranks() {
        let mut c = AaCatalog::new();
        let d = [(40, "Combat Fury", 2), (40, "Combat Fury", 3)];
        feed(&mut c, &d);
        feed(&mut c, &d);
        assert_eq!(c.report(&owned(&[]), &[]).abilities[0].ranks.len(), 2);
    }

    /// A later, fuller dump wins; a shorter one never erases what we saw.
    #[test]
    fn a_longer_ladder_replaces_a_shorter_one_and_not_the_reverse() {
        let mut c = AaCatalog::new();
        feed(&mut c, &[(1, "Innate Eminence", 3)]);
        feed(
            &mut c,
            &[(1, "Innate Eminence", 3), (1, "Innate Eminence", 5)],
        );
        assert_eq!(c.report(&owned(&[]), &[]).abilities[0].ranks.len(), 2);
        feed(&mut c, &[(1, "Innate Eminence", 3)]);
        assert_eq!(
            c.report(&owned(&[]), &[]).abilities[0].ranks.len(),
            2,
            "a shorter later dump must not lose ranks"
        );
    }

    #[test]
    fn a_dump_the_log_ends_in_is_reported() {
        let mut c = AaCatalog::new();
        c.on_entry(40, "Combat Fury");
        c.on_cost(3, "");
        // No line after it: the log ended, or the report came first.
        let r = c.report(&owned(&[]), &[]);
        assert_eq!(r.abilities[0].ranks.len(), 1);
        assert_eq!(r.abilities[0].cost_to_finish, Some(3));
        assert_eq!(r.last_dump_entries, 1);
        // A row with no cost line yet adds no rank.
        c.on_entry(40, "Combat Fury");
        assert_eq!(c.report(&owned(&[]), &[]).abilities[0].ranks.len(), 1);
        c.on_cost(4, "");
        assert_eq!(
            c.report(&owned(&[]), &[]).abilities[0].cost_to_finish,
            Some(7)
        );
        // Ending the dump changes nothing; reading it again doubles nothing.
        c.on_other();
        assert_eq!(c.report(&owned(&[]), &[]).abilities[0].ranks.len(), 2);
        feed(&mut c, &[(40, "Combat Fury", 3), (40, "Combat Fury", 4)]);
        let r = c.report(&owned(&[]), &[]);
        assert_eq!(r.abilities[0].ranks.len(), 2);
        assert_eq!(r.abilities[0].cost_to_finish, Some(7));
    }

    #[test]
    fn a_full_length_dump_is_reported_as_probably_truncated() {
        let mut c = AaCatalog::new();
        let entries: Vec<(u32, &str, u32)> =
            (0..DUMP_CAP as u32).map(|i| (i, "Filler", 1)).collect();
        feed(&mut c, &entries);
        let r = c.report(&owned(&[]), &[]);
        assert_eq!(r.last_dump_entries, DUMP_CAP);
        assert!(r.dump_probably_truncated);
    }

    #[test]
    fn abilities_bought_but_never_described_are_listed() {
        let mut c = AaCatalog::new();
        feed(&mut c, &[(40, "Combat Fury", 2)]);
        let r = c.report(
            &owned(&[("Combat Fury", 1, 2), ("Hastened Whatever", 3, 0)]),
            &[],
        );
        assert_eq!(r.undescribed, vec!["hastened whatever"]);
    }

    /// A toggle is described by whichever half the dump happened to list.
    ///
    /// Only `Symphonic Aura: Enabled` is ever described in the real log, and
    /// before this the `: Disabled` half was reported as an ability nothing had
    /// ever described — which read as a hole in the catalogue rather than as
    /// the other end of a switch.
    #[test]
    fn a_toggle_is_one_ability_under_its_base_name() {
        let mut c = AaCatalog::new();
        feed(&mut c, &[(152, "Symphonic Aura: Enabled", 0)]);
        // Purchases arrive already folded, under the base name.
        let r = c.report(&owned(&[("Symphonic Aura", 10, 12)]), &[]);
        let a = &r.abilities[0];
        assert_eq!(a.name, "Symphonic Aura", "shown as the player knows it");
        assert!(a.is_toggle);
        assert_eq!(a.owned_rank, 10, "the client's ladder position");
        assert_eq!(a.real_owned_rank, 5, "five ranks, for five aura songs");
        assert_eq!(a.spent, 12);
        assert!(
            r.undescribed.is_empty(),
            "the other half is not a separate ability"
        );
    }

    #[test]
    fn toggle_names_split_either_way_round() {
        assert_eq!(
            toggle_parts("Symphonic Aura: Enabled"),
            Some(("Symphonic Aura", true))
        );
        assert_eq!(
            toggle_parts("symphonic aura: disabled"),
            Some(("symphonic aura", false))
        );
        assert_eq!(toggle_parts("Combat Fury"), None);
        // Real ranks pair up; an ordinary ability is untouched.
        assert_eq!(real_rank(10, true), 5);
        assert_eq!(real_rank(9, true), 5, "mid-pair still counts as the rank");
        assert_eq!(real_rank(1, true), 1);
        assert_eq!(real_rank(7, false), 7);
    }

    /// The buy list leads with what is cheapest to finish, not with what is
    /// already done.
    #[test]
    fn finished_abilities_sort_below_unfinished_ones() {
        let mut c = AaCatalog::new();
        feed(&mut c, &[(1, "Done", 5), (2, "Cheap", 1), (3, "Dear", 9)]);
        let r = c.report(&owned(&[("Done", 1, 5)]), &[]);
        let names: Vec<&str> = r.abilities.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["Cheap", "Dear", "Done"]);
    }

    fn rank(rank: u32, cost: u32, description: &str) -> AaRank {
        AaRank {
            rank,
            cost,
            description: description.into(),
        }
    }

    /// The game's data fills the ladder past where the dump stopped, says
    /// where the top is, and can say what is held when the log cannot.
    #[test]
    fn the_game_s_ranks_fill_a_ladder_the_dump_cut_short() {
        let mut c = AaCatalog::new();
        feed(
            &mut c,
            &[(80, "Steadfast Will", 2), (80, "Steadfast Will", 4)],
        );
        let game = [KnownAa {
            name: "Steadfast Will".into(),
            ranks: vec![rank(2, 4, "two"), rank(3, 6, "three"), rank(4, 6, "four")],
            top: Some(4),
            held: Some(2),
        }];
        let r = c.report(&owned(&[]), &game);
        let a = &r.abilities[0];
        assert_eq!(a.id, 80);
        let got: Vec<(u32, u32)> = a.ranks.iter().map(|r| (r.rank, r.cost)).collect();
        assert_eq!(got, [(1, 2), (2, 4), (3, 6), (4, 6)]);
        // The dump said nothing of rank 2's text; the game did.
        assert_eq!(a.ranks[1].description, "two");
        assert_eq!((a.owned_rank, a.top, a.truncated), (2, Some(4), false));
        assert_eq!(a.cost_to_finish, Some(12));
        assert!(a.from_game);
        assert_eq!(r.from_game, 1);
        // A purchase in the log above what the game last said wins.
        let r = c.report(&owned(&[("Steadfast Will", 3, 6)]), &game);
        assert_eq!(
            (r.abilities[0].owned_rank, r.abilities[0].cost_to_finish),
            (3, Some(6))
        );
    }

    /// An AA no dump listed is added from the game's data; a ladder with a
    /// gap above the rank held has no cost to finish.
    #[test]
    fn the_game_adds_what_no_dump_listed() {
        let c = AaCatalog::new();
        let game = [KnownAa {
            name: "Harm Touch".into(),
            ranks: vec![rank(7, 0, ""), rank(11, 3, "")],
            top: Some(12),
            held: Some(10),
        }];
        let r = c.report(&owned(&[("Harm Touch", 11, 3)]), &game);
        let a = &r.abilities[0];
        assert_eq!((a.id, a.name.as_str(), a.owned_rank), (0, "Harm Touch", 11));
        // Rank 12 is not known: what is left cannot be priced.
        assert_eq!(a.cost_to_finish, None);
        assert!(r.undescribed.is_empty());
        // Every known rank bought, but the top never shown: not finished.
        let game = [KnownAa {
            top: None,
            ranks: vec![rank(10, 3, ""), rank(11, 3, "")],
            ..game[0].clone()
        }];
        let r = c.report(&owned(&[("Harm Touch", 11, 3)]), &game);
        assert_eq!(r.abilities[0].cost_to_finish, None);
    }
}
