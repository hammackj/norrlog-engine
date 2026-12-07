# norrlog-engine

Reads EverQuest and EverQuest Legends log files (`eqlog_<Name>_<server>.txt`)
into fights, damage and healing meters, experience, loot, buffs, tasks,
lockouts and more. It is the engine behind [Norrlog](https://github.com/hammackj/norrlog),
published separately so other programs reading the same logs get the same
answers.

| Crate | What it is |
|---|---|
| `norrlog-engine` | One `Engine` per log: push lines in, ask for fights, meters, experience, loot. Start here. |
| `norrlog-core` | The parser (a line to a typed `Event`) and the separate trackers the engine wires together. |
| `norrlog-api` | The report types the engine returns. They serialise to the JSON Norrlog's daemon serves. |

```rust
use norrlog_core::{Game, Parser, SpellDb};
use norrlog_engine::Engine;
use std::path::Path;

let path = "eqlog_Tharn_bertox.txt";
let player = Parser::player_from_filename(path).unwrap();
// Which game the log is from decides the rules (level cap, classes, what
// experience and buffs mean). The log's folder usually says; when it does
// not, pass Game::EverQuest or Game::EverQuestLegends yourself. Unknown
// reads as Legends.
let game = Game::from_path(Path::new(path));
let mut engine = Engine::with_game(player, SpellDb::empty(), game);
// Lines that are not valid UTF-8 are read with the bad bytes replaced.
engine.push_reader(std::io::BufReader::new(std::fs::File::open(path)?))?;
for fight in engine.encounters().iter().chain(engine.current_encounter()) {
    let s = engine.summarise(fight, false);
    println!("{}: {} damage, {:.0} dps", s.title, s.your_damage, s.your_dps);
}
```

What the game decides, and so what a wrong or unknown `Game` gets wrong:
the level cap and the levels experience is counted against, which classes
exist and how a class is told, what an experience line is worth, which buffs
and abilities the class panels track, and which features exist at all
(missions, quest lines, Plane of Sky). Damage, healing and fights are the
same in both. `Engine::new` is the same as `Game::Unknown`, which uses
Legends' rules: pick the game when you know it.

Runnable, over a log of your own:

    cargo run -p norrlog-engine --example fights -- path/to/eqlog_Name_server.txt

Give it the game's `spells_us.txt` and `spells_us_str.txt` as well and spells are
named, buffs get durations and the class guesses that rest on them work:

    cargo run -p norrlog-engine --example fights -- eqlog_Name_server.txt spells_us.txt spells_us_str.txt

## Settings

Hand-made settings (buff marks, actor classes, class modules, task and
sky-quest definitions) are read from and saved to the directory given to
`Engine::with_settings_dir`. Without one the engine keeps them in memory
only. Nothing is read from the environment.

## Bundled data

The quest guides, the Plane of Sky catalogue and the class modules are
compiled in. [ASSETS.md](ASSETS.md) says where each comes from and on
what basis it is shipped.

## Stability

Before 1.0 the API follows Norrlog's needs and may change between minor
versions. The `CHANGELOG.md` says what changed. The version follows
Norrlog's: Norrlog 0.3.0 is built with engine 0.3.0.

## Contributing

Run `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`
and `cargo test --workspace` before sending a change. Test fixtures use
made-up character names (Tharn, Orrin, Brennagh, Mirela, Garrow);
`tools/check-private.py` checks for that.

## License

MIT
