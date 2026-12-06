# Changelog

## Unreleased

- **First release as its own repository.** `norrlog-core`, `norrlog-api`
  and `norrlog-engine` moved out of the Norrlog repository, history
  included, so they can be published and used without the app.
- `Engine::current_encounter` returns the fight still going, which at the
  end of a finished log is usually the last one.
- `norrlog_engine::FINGERPRINT` (and each crate's `SOURCE_HASH`) changes
  whenever the code that reads a log does, so a cache of what an engine
  read can tell when it is stale.
- `norrlog_core::Game` is exported at the crate root.
- **Replay timers.** "You have received a replay timer for 'X'" and
  "'X' replay timer: ... remaining." are read as `Event::ReplayTimer`, and
  `Engine::replay_report` lists the missions still locked (soonest first)
  and those that ran out within a day. Live EverQuest's profile has a new
  `missions` feature.
