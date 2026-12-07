//! Encounter report: runs the full pipeline over a log and prints the biggest
//! fights with their damage breakdowns.
//!
//! Usage: `norrlog-report <logfile> [game-dir]`

use norrlog_core::class::ClassDetector;
use norrlog_core::encounter::{Encounter, EncounterTracker};
use norrlog_core::spell::{SpellDb, SpellResolver};
use norrlog_core::{Event, Parser, SpellbookChangeKind};
use std::io::BufReader;
use std::path::Path;
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    // Paths as the OS gives them: a log under a folder whose name is not
    // UTF-8 still opens.
    let mut args = std::env::args_os().skip(1);
    let path = args
        .next()
        .ok_or_else(|| anyhow::anyhow!("usage: norrlog-report <logfile> [game-dir]"))?;
    let game_dir = args.next();

    let player =
        Parser::player_from_filename(&path.to_string_lossy()).unwrap_or_else(|| "You".into());
    let parser = Parser::new(&player);
    let mut tracker = EncounterTracker::new(&player);
    let mut classes = ClassDetector::new();

    let mut resolver = match &game_dir {
        Some(dir) => {
            let d = Path::new(dir);
            SpellResolver::new(
                SpellDb::load(&d.join("spells_us.txt"), &d.join("spells_us_str.txt"))?,
                1,
            )
        }
        None => SpellResolver::new(SpellDb::empty(), 1),
    };

    let reader = BufReader::with_capacity(1 << 20, std::fs::File::open(&path)?);
    let mut encounters: Vec<Encounter> = Vec::new();
    let mut gathered = Gathered::default();
    let mut last_ts = 0i64;

    let start = Instant::now();
    // A byte that is not UTF-8 is replaced and the line still read, as
    // the engine's own reader does.
    for line in norrlog_core::lines::lossy_lines(reader) {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Some(entry) = parser.parse_line(&line) else {
            continue;
        };
        last_ts = entry.timestamp;
        gathered.note(&entry.event);

        match &entry.event {
            Event::CastStart { source, spell, .. } if source.is_you() => {
                resolver.note_cast(entry.timestamp, spell);
                if let Some(l) = resolver.db().class_levels_for_name(spell) {
                    classes.observe_spell(entry.timestamp, spell, &l);
                }
            }
            Event::SpellbookChange { spell, change }
                if !matches!(change, SpellbookChangeKind::Forgotten) =>
            {
                resolver.note_known_spell(spell);
                if let Some(l) = resolver.db().class_levels_for_name(spell) {
                    classes.observe_spell(entry.timestamp, spell, &l);
                }
            }
            Event::SkillUp { skill, .. } => classes.observe_skill(entry.timestamp, skill),
            Event::LevelUp { level } => resolver.set_level(*level),
            _ => {}
        }

        if let Some(done) = tracker.push(&entry) {
            encounters.push(done);
        }
    }
    if let Some(done) = tracker.flush() {
        encounters.push(done);
    }
    let elapsed = start.elapsed();

    println!("player     : {player}  (level {})", resolver.level());
    println!("encounters : {}", encounters.len());
    println!("parsed in  : {:.2}s", elapsed.as_secs_f64());

    let trio = classes.current_trio(last_ts, 24 * 3600);
    let trio_s: Vec<String> = trio.iter().map(|c| c.class.abbrev().to_string()).collect();
    println!("classes    : {}", trio_s.join("/"));

    // Longest fights are the interesting ones; short trash pulls dominate by
    // count but say little.
    // Ranked by reference: the encounters are not copied to be reordered.
    let by_damage = top_by(&encounters, 8, Encounter::total_damage);

    println!("\n=== top 8 encounters by total damage ===");
    for e in by_damage {
        println!(
            "\n#{}  {}  [{}]  {}s   total {} dmg",
            e.id,
            e.title(),
            e.zone.as_deref().unwrap_or("?"),
            e.duration(),
            e.total_damage()
        );
        for (key, s) in e.damage_ranking().iter().take(5) {
            println!(
                "    {:<28} {:>9} dmg  {:>8.1} dps  {:>5.1}% crit  {:>5.1}% acc",
                s.name,
                s.damage_done,
                e.dps(key),
                100.0 * s.crit_rate(),
                100.0 * s.accuracy()
            );
        }
        if let Some(you) = e.actors.get("you") {
            let abilities = you.abilities_by_damage();
            if !abilities.is_empty() {
                println!("    your top abilities:");
                for (name, st) in abilities.iter().take(5) {
                    println!(
                        "      {:<26} {:>8} ({:>5.1}%)  avg {:>6.1}  max {:>5}",
                        name,
                        st.total,
                        100.0 * st.total as f64 / you.damage_done.max(1) as f64,
                        st.average(),
                        st.max
                    );
                }
            }
            if you.deaths > 0 {
                println!("    you died {}x", you.deaths);
            }
        }
        let pets = e.charmed_pets();
        if !pets.is_empty() {
            let with = e.your_damage_with_pets();
            let own = e.actors.get("you").map(|s| s.damage_done).unwrap_or(0);
            println!(
                "    charmed pets: {}  (+{} dmg -> your total {} = {:.1} dps)",
                pets.iter()
                    .map(|p| format!("{} [{}]", p.name, p.damage_while_charmed))
                    .collect::<Vec<_>>()
                    .join(", "),
                with - own,
                with,
                with as f64 / e.duration() as f64
            );
        }
        if !e.loot.is_empty() {
            let items: Vec<String> = e.loot.iter().map(|l| l.item.clone()).collect();
            println!("    loot: {}", items.join(", "));
        }
    }

    // Aggregate view across the whole log.
    let total_dmg: u64 = encounters.iter().map(|e| e.total_damage()).sum();
    let your_dmg: u64 = encounters
        .iter()
        .filter_map(|e| e.actors.get("you"))
        .map(|s| s.damage_done)
        .sum();
    let your_deaths: u64 = encounters
        .iter()
        .filter_map(|e| e.actors.get("you"))
        .map(|s| s.deaths)
        .sum();
    let kills: usize = encounters
        .iter()
        .map(|e| {
            e.deaths
                .iter()
                .filter(|d| d.killer.as_deref() == Some(player.as_str()))
                .count()
        })
        .sum();
    // From the log rather than the fights: loot and coin with no fight open
    // (a corpse looted after the fight closed, a chest, a split) are not in
    // any encounter, and summing the encounters' rows left them out.
    let Gathered {
        loot: loot_count,
        coin_copper: coin,
    } = gathered;

    println!("\n=== totals ===");
    println!("damage (all actors) : {total_dmg}");
    println!("damage (you)        : {your_dmg}");
    println!("kills by you        : {kills}");
    println!("your deaths         : {your_deaths}");
    println!("items looted        : {loot_count}");
    println!("coin                : {:.2} platinum", coin as f64 / 1000.0);

    Ok(())
}

/// Loot and corpse coin over the whole log, counted as each line is read,
/// whether or not a fight was open to take it.
#[derive(Debug, Default, PartialEq)]
struct Gathered {
    /// Loot lines: what you took, one per line.
    loot: usize,
    /// Coin from corpses and splits, in copper.
    coin_copper: u64,
}

impl Gathered {
    fn note(&mut self, event: &Event) {
        match event {
            Event::Loot { .. } => self.loot += 1,
            Event::CoinLoot { coin } => {
                self.coin_copper = self.coin_copper.saturating_add(coin.as_copper())
            }
            _ => {}
        }
    }
}

/// The `n` items with the highest `key`, highest first, borrowed from
/// `items`. Equal keys keep the order they had in `items`. Each key is
/// computed once.
fn top_by<T>(items: &[T], n: usize, key: impl Fn(&T) -> u64) -> Vec<&T> {
    let mut ranked: Vec<(u64, &T)> = items.iter().map(|t| (key(t), t)).collect();
    // Stable, so ties stay in log order.
    ranked.sort_by_key(|(k, _)| std::cmp::Reverse(*k));
    ranked.truncate(n);
    ranked.into_iter().map(|(_, t)| t).collect()
}

#[cfg(test)]
mod tests {
    use super::top_by;

    #[test]
    fn top_by_ranks_by_reference_and_keeps_tie_order() {
        // (id, damage)
        let fights = [(1, 10), (2, 50), (3, 50), (4, 0), (5, 70), (6, 50)];
        let top: Vec<u32> = top_by(&fights, 4, |f| f.1).iter().map(|f| f.0).collect();
        assert_eq!(top, vec![5, 2, 3, 6]);
        // The ranking borrows: the source is untouched and in log order.
        assert_eq!(fights.map(|f| f.0), [1, 2, 3, 4, 5, 6]);
        assert_eq!(top_by(&fights, 99, |f| f.1).len(), fights.len());
        assert!(top_by(&fights[..0], 8, |f| f.1).is_empty());
    }
}
