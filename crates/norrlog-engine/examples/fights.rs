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

fn main() -> anyhow::Result<()> {
    // Paths as the OS gives them, so a folder name that is not UTF-8 works.
    let args: Vec<std::path::PathBuf> = std::env::args_os().skip(1).map(Into::into).collect();
    let Some(log) = args.first() else {
        anyhow::bail!("usage: fights <eqlog_Name_server.txt> [spells_us.txt spells_us_str.txt]");
    };
    let player = Parser::player_from_filename(&log.to_string_lossy()).ok_or_else(|| {
        anyhow::anyhow!("{} is not named eqlog_<Name>_<server>.txt", log.display())
    })?;
    let spells = match (args.get(1), args.get(2)) {
        (Some(s), Some(d)) => SpellDb::load(s, d)?,
        _ => SpellDb::empty(),
    };
    let game = Game::from_path(log);
    let mut engine = Engine::with_game(player, spells, game);

    // Logs are mostly UTF-8 but not always; a bad byte is replaced and the
    // line still read.
    engine.push_reader(std::io::BufReader::new(std::fs::File::open(log)?))?;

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
