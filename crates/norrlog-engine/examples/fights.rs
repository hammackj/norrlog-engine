//! Every fight in a log, one line each.
//!
//!     cargo run -p norrlog-engine --example fights -- <eqlog_Name_server.txt> [spells_us.txt spells_us_str.txt]
//!
//! The log's filename names the character (`eqlog_<Name>_<server>.txt`).
//! The game's `spells_us.txt` and `spells_us_str.txt`, from the EverQuest folder,
//! are optional: without them damage and fights still come out, but spells
//! are not named.

use norrlog_core::{Game, Parser, SpellDb};
use norrlog_engine::Engine;
use std::io::BufRead;
use std::path::Path;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(log) = args.first() else {
        anyhow::bail!("usage: fights <eqlog_Name_server.txt> [spells_us.txt spells_us_str.txt]");
    };
    let player = Parser::player_from_filename(log)
        .ok_or_else(|| anyhow::anyhow!("{log} is not named eqlog_<Name>_<server>.txt"))?;
    let spells = match (args.get(1), args.get(2)) {
        (Some(s), Some(d)) => SpellDb::load(Path::new(s), Path::new(d))?,
        _ => SpellDb::empty(),
    };
    let game = Game::from_path(Path::new(log));
    let mut engine = Engine::with_game(player, spells, game);

    // Logs are mostly UTF-8 but not always; a line that is not is skipped.
    for line in std::io::BufReader::new(std::fs::File::open(log)?).split(b'\n') {
        if let Ok(line) = String::from_utf8(line?) {
            engine.push_line(line.trim_end_matches('\r'));
        }
    }

    for fight in engine.encounters().iter().chain(engine.current_encounter()) {
        let s = engine.summarise(fight, false);
        println!(
            "{:>5}s  {:>9} dmg  {:>7.0} dps  {}{}",
            s.duration,
            s.your_damage,
            s.your_dps,
            s.title,
            s.zone.map(|z| format!("  ({z})")).unwrap_or_default(),
        );
    }
    Ok(())
}
