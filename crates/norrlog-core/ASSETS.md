# Bundled data, and where it comes from

The engine compiles in the data below. This file says where each part
comes from and on what basis it is shipped (issue #18). It is the
project's own account, not legal advice. A source that objects to how its
work is used here gets the data removed: open an issue.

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
  shipped nor read. The recipe book is built at runtime from recipe files
  on the player's machine. Before `dd20058`, `src/recipe.rs` built in a
  book read from `assets/recipes.json`, which an import script grew from
  EQTraders' listings; `dd20058` replaced it with the list of tools and the
  test fixture above. That file and its import script are not in this
  repository's history: the earlier commits hold only the code that names
  them, and do not build as they stand. No tag or release points at those
  commits, and none ever will.
- The game's own art, and screenshot crops of it: none are shipped here.
