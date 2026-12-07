# Bundled data, and where it comes from

The engine compiles in the data below. This file says where each part
comes from and on what basis it is shipped (issue #18). It is the
project's own account, not legal advice. A source that objects to how its
work is used here gets the data removed: open an issue.

## Quest guides: `crates/norrlog-core/assets/questlines/*.json`

Eleven quest lines (Artisan's Prize, the Cloak of Fortune, the Rallos Zek
earring and others), written from **Bonzz's guides at bonzz.com**. Each
file's `source` field links the guide it follows, and its `about` says so.

- **Taken:** facts about the game. These are item, NPC and zone names,
  what to say to an NPC, which item to use on which, combine orders,
  trivials, class lists, and what a step needs.
- **Not taken:** the guides' own writing, pictures and maps. Notes are
  written in this project's words and are kept short. For anything
  beyond the steps, the files point readers to the guide.
- **Checked** on 2026-12-06 against all 28 pages the files cite. No note
  shares eight or more consecutive words with its page, except where the
  shared words are the game's own text: NPC dialogue, item and NPC names,
  class abbreviations, a combine order. Two location notes that came
  close to the guide's wording were rewritten.
- **Basis:** steps and names are facts about a commercial game, restated
  here in our own words with the source credited and linked. No
  permission has been sought or given.

## Plane of Sky quests: `crates/norrlog-core/assets/sky-quests.json`

Ninety-five quests transcribed by hand: class, giver, trigger phrase,
rune, items with the island they drop on, and reward. Only names and
facts, no prose.

## Project-authored

- `assets/class-modules/*.json`: the class panels' timers, buffs and
  alerts, written for this project. They name the game's abilities.
- `assets/recipe-tools.json`: the items a tradeskill combine hands back,
  named by this project from the game's own messages.

## Test fixtures (not compiled into the library)

- `assets/test-recipes.json`: six recipes the unit tests are written
  against, included only under `cfg(test)`. A recipe's components are
  facts about the game.
- `assets/zones-observed.txt`: zone names as the client logs them, from
  this project's own logs.

## Not shipped

- **EQTraders' recipe listings** are EQTraders' work, and are neither
  shipped nor read. The recipe book is built at runtime from recipes seen
  in the game: those the item sites have collected (eqldb, eqdb) and those
  a local collector has seen. Before `dd20058`, `src/recipe.rs` built in
  a book read from `assets/recipes.json`, which an import script grew from
  EQTraders' listings; `dd20058` replaced it with the list of tools and the
  test fixture above. That file and its import script are not in this
  repository's history: the earlier commits hold only the code that names
  them, and do not build as they stand. No tag or release points at those
  commits, and none ever will.
- The game's own art, and screenshot crops of it: none are shipped here.
