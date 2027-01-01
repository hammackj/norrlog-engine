# Changelog

## 0.6.7 (2027-01-01)

- `achievements`: reads the client's `/outputfile achievements` dump,
  merges an alias's dump by the larger count, and lists the slayer
  achievements closest to done first with what is left (`slayer`).
  `norrlog-api` has `SlayerReply` for `GET /api/slayer`.

## 0.6.6 (2026-12-31)

- **Chardok Royals**, a Kunark raid on the lockout grid: ``Prince Selrach
  Di`Zok``, Overking Bathezid and ``Queen Velazul Di`Zok``, which the
  `Fragment of the Void - Chardok Royals - Weekly` task counts as one.

## 0.6.5 (2026-12-29)

- A raid reincarnation token wants three different raids of its era a
  week, not five: `RAID_REINCARNATION_GOAL`, and `reincarnation_goal`
  gives each kind's.
- `reincarnation_steps` counts each reincarnation dungeon once a week,
  at its first completion: the token wants five different dungeons, as
  raids already counted different raids.
- `CrawlRun.rare_kills`: rare creatures killed in the run, by anyone
  (a crawl's completion asks for some); a rare is one your /con called
  so. It is part of the crawl stamp, so stored runs are written again.
- **The crawl in progress.** `CrawlTracker::current` gives the dungeon
  crawl you are in, with its totals so far and whether it has completed,
  as a `LiveCrawl`; the snapshot carries it as `crawl`. A tier 0 crawl,
  whose zone name has no tier, counts once its "creating instance" line
  is seen; the open zone never does.
- **Leaving a crawl.** "<you> has been removed from <place>." ends that
  place's run: kept if it completed, dropped if not. Stepped out without
  being removed (a death, the bank), the run is still `current`, with
  `away` set. `CrawlTracker::set_you` names you; a groupmate's removal
  changes nothing.
- **A run's coin counts auto-sold loot.** `CrawlRun::coin` adds what loot
  sold for on pickup, and `sold_coin` is that part of it. The loot stamp
  moves with it, so stored runs are counted again.
- **Rare spawn timers.** `norrlog_core::rare` times the respawn of a rare
  (a creature a consider called "a rare creature") killed in your own
  instance ("<place> - Solo", "- Group" or tiered; a tiered one may be a
  crawl or farmed, which the log cannot tell apart): 9 minutes in the
  classic zones, 22 in Kunark's (`KUNARK_ZONES`). The snapshot carries the
  zone you are in as `rare_timers`.

## 0.6.4 (2026-12-27)

- **A crawl run keeps what it gave.** `CrawlRun` now carries `kills`,
  `deaths`, the experience its kills stated (`xp_gains`, `xp_milli` in
  thousandths of a percent, `xp_unstated` for lines with no percentage),
  `chest_xp` (the reward's experience line has no amount), `ability_points`,
  `coin` and `items` besides motes. `Engine::loot_stamp` moves with them.
- `CrawlReport` carries `now` and `week_start`, for filtering runs by time.

## 0.6.3 (2026-12-26)

- **The bestiary returns.** `norrlog_core::bestiary` (removed in 0.5.0) is
  back and fed by the engine: per creature, place and tier, its kills, the
  damage it took (health spread), its melee against you per level and
  stance, its spells, the levels considers showed, and deaths to it.
  Profiles now carry `drops` (`NpcDrop`), joined from what a reader holds of
  the loot by `norrlog_engine::attach_drops`. `Engine::bestiary_report`,
  `bestiary_health_samples` and `considers_seen` expose it;
  `norrlog_api` re-exports the types and `MAX_TIER`. `BestiaryReport`
  carries a `stamp` and `unchanged`, so a reader can ask again cheaply.

## 0.6.2 (2026-12-24)

- **Kunark raids count toward Void-Touched Potential** (Legends). Every raid
  pays it, three a week under one cap, but a Kunark raid writes no line for
  it, only its fragment task's update. That update now counts one, while the
  week is under three.

## 0.6.1 (2026-12-23)

- **Classes level together** (Legends, the player's word): a ding the
  loadout's classes are tied for is all of theirs, not only for a trio
  reincarnated together. A fresh character's three classes now follow its
  dings instead of leaving them unattributed. A class never seen played
  (the assumed starting level) is not taken as tied.
- **A race below its classes** (Legends): changing to a race not yet
  levelled writes nothing to the log, but the next `/who` gives its level,
  below the classes'. `ClassLevelTracker::on_who_as` keeps it as the race's
  level (`ClassLevelReport.race`), the classes keep theirs, the effective
  level (and the snapshot's) is the race's, and the dings after it are the
  race's until it reaches the classes.
- **Reincarnation tokens' weekly progress** (`LockoutReport.reincarnation`):
  five crawls a week in Guk, Sol B, Permafrost, Kedge Keep, Fear, Hate, the
  Hole or Nektropos Castle (`crawl::REINCARNATION_DUNGEONS`,
  `crawl::reincarnation_steps`) for the `DUNGEON_REINCARNATION_TOKEN`; five
  classic raids, or five Kunark raids, for the `REINCARNATION_TOKEN`, each
  raid counted once a week whatever its tier. Each kind has its token, the tokens
  held where the caller read an inventory dump, and when its task was
  taken and last updated this week.

## 0.6.0 (2026-12-19)

- **Loot, coin, motes and the Plane of Sky are tracked again.** Drops,
  loot taken and left, coin, Legends motes and Sky turn-ins come back
  through `loot_stamp()`, with accessors to merge another log's
  sightings, coin and Sky balances into the followed one (for a
  character's Legends aliases).
- **Dungeon crawl runs** (`crawl`). A run is one instance stay from
  entering to leaving after "You have completed the Dungeon Crawl"; a
  new instance of the same place abandons an open stay. Each run keeps
  its dungeon, tier, modifier, times, motes and level. The level is the
  last `/who`, ding or reincarnation before completion, over the merged
  level timelines of every log given (`level_runs`). `summarize` groups
  runs by dungeon and tier, with the range of levels they were done at. `CrawlReport.every` lists each run, newest first.
- **Fragments of Potential count as motes**, ordered after each tier's
  Motes.
- **Raid lockouts are back** (`lockout`), with Veeshan's Guardians and
  Drusella Sathir. `KUNARK_RAIDS` and `LockoutReport.kunark` say which
  raids pay Void Fragments. A raid's fragment counts once a week however
  many of its named update the task, and reports from several logs merge.
- **Legends' level cap is 55.** At 50 a class read as capped, so a
  level-up past it was not put down to any class.

## 0.5.2 (2026-12-14)

- **Legends spells have their categories again.** The December Legends
  spell file has 191 columns. The 17 new ones come after the category, but
  the category was read 18 columns along, where nearly every spell has 0.
  So every Legends spell came out as Other: slows, malos and DoTs were
  missing from the Shaman panel's targets, and nothing was coloured by
  kind. Column 147 agrees with live EverQuest's file on all 68,928 spells
  the two share.
- **Your `/who` row sets the level spell durations use.** Only a ding did
  before, so a log with no ding timed every spell at level 1: Turgur's
  Insects ran 6 s and vanished from On others at once.
- **Class panels list only what the character can have.** A watched buff
  or timer whose spell the loaded file gives the class above the
  character's level is left off, and so is one the file doesn't hold (an
  AA, or a spell the game lacks) until the log shows it used. A Legends or
  low-level shaman no longer sees a page of "not seen" and "Talisman of
  Unity missing".

## 0.5.1 (2026-12-14)

- **A long log's first read is fast again when no class is stated.** The
  ability timers asked which class is played on every line, and without a
  `/who`, class channel or spell set to go on that meant re-scoring all
  the class evidence each time: a 460 MB Legends log took over ten
  minutes. The timers now look again when a class is stated or a spell set
  loaded, and otherwise once a minute of log time; the same log reads in
  about 20 s. Scoring the evidence no longer copies each reason.
- **The fingerprint leaves out the project's own version numbers**, so a
  release that changes nothing else keeps the checkpoints made before it.

## 0.5.0 (2026-12-14)

- No engine changes. The version moves with Norrlog 0.5.0.

## 0.4.0 (2026-12-13)

- **The engine is a combat parser now.** Everything that only fed the
  non-combat views is removed:
  - lockouts and the void rewards (`lockout`); the raid-target list moved
    to `alert::raid_target` for the boss-killed alert;
  - experience, the XP bar, AA experience and AA potions (`experience`,
    `aa`), with the XP-bar setters, `Engine::set_utc_offset` and the
    snapshot's `exp`, `levelling` and mote fields;
  - loot tallies, drops, the bestiary, vendors and coin (`drops`,
    `bestiary`, `npc`, `collect`, the `record` module), with
    `Event::Pickup`, `Event::BagsChanged` and the totals' coin fields.
    A fight still lists its own loot and coin;
  - tradeskills, recipe books and forage (`tradeskill`, `recipe`), with
    the bundled recipe tools;
  - bags, the inventory dump, achievements and tells (`inventory`,
    `achievements`, `tells`, `Engine::read_tells`);
  - missions' replay timers (`replay`), motes, screenshot notices
    (`Event::ScreenshotTaken`) and `Hello::features`;
  - `feed` (`Feed`, `Observer`), which only drove the collectors;
  - spell creature-kind restrictions (`Spell::restricted_to`).

  `Engine::history_to_persist` returns the fights alone. The parser still
  reads every line it did, so its events stay.
- **Quest tracking is gone.** The step guides (`guide`), quest lines
  (`questline`), Plane of Sky quests (`skyquest`), the task list (`task`)
  and `QuestCollector` are removed, with their bundled quest data and the
  `sky` and `questlines` features. Lockouts and the void rewards still read
  the task lines. `kill_key` moved to `achievements`.
- **The contribution bundle is gone.** `bundle` and `preview`, the export
  for eqldb, are removed: eqldb and eqdb are being retired.
- **Nothing is taken from outside the log for AAs.** `Engine::set_aa_recasts`
  (fed from eqdb) and `Engine::set_game_aas` with `aa::KnownAa` (fed by the
  packet collector) are removed; AA recasts are learnt in play and the AA
  report is the `/alt list` dump's.
- **`Profile::item_site`, `Hello::collect` and `Event::CollectChanged` are
  removed**, and the item and spell cards' eqdb parts with them: an item
  card is the bundled copy, a spell card the spell file.
- **The item-id record is gone.** `itemids` (the id registry folded from
  inventory dumps and loot filters) is replaced by `inventory`, which reads
  an `/outputfile inventory` dump's names and grades and nothing else.
- **Say-markers are no longer read.** `MarkerCollector`, `Marker` and
  `MarkerKind` (the `--EQLCartographer--` and `-- EQLDB --` blocks) are
  removed, and the record's `carto` report with them.

- **A turn-in's offer and hand-in counts are reported.** The faction
  report looked them up under the game's spelling ("Crusader Vellin")
  while they were counted under the folded one ("crusader vellin"), so
  every turn-in said offered 0, handed in 0.
- **The incoming damage report shows one row per attacker.** A creature
  named at the start of a line in one fight ("A giant hits YOU") and
  mid-line in another ("You slash a giant") was two rows; they are now
  one, under the first spelling seen.
- **More tests.** Line coverage went from 90.6% to 93.6%: the reports
  (from 58% to 99%), the engine's snapshot and refusals, rare log lines,
  fight edges, the collectors and bundles.
- **A long log's whole read no longer slows down as it goes.** The class
  panel asked for the played class on every line, and with the spell
  file loaded that tallied every piece of class evidence seen so far,
  each time. It now reads the declared loadout first. 40 MB of Legends
  log read in 30 s instead of 206 s, with the same results, and a 380 MB
  log that took hours now reads at the same rate throughout.
- **AA recasts can come from outside the log.** `Engine::set_aa_recasts`
  takes a class's AA recasts by name (Norrlog reads them from eqdb), and
  the class panel times an AA from its first use with them, where before
  it knew an AA's recast only once the game had said "You can use the
  ability … again in" after a use. A recast learnt in play still wins.
  `Engine::played_class` says which class the panel is for.
- **`ObservedRecipe::from_report`** turns one tradeskill report into a
  bundle's observed recipes: costed rows, then a `combines` row for the
  rest made. It moved here from eqldb's export so Norrlog's bundles and
  eqldb build them the same way. Only what the log observed: a cost
  taken from the recipe book becomes a `combines` row with the book's
  skill and no components.

## 0.3.1 (2026-12-07)

- **Coin and bestiary reports can say they cover only a load window.**
  When a daemon follows a log from a window and has no stored history for
  it yet, its all-time coin and its bestiary count only what the window
  held, and nothing in `CoinReport` or `BestiaryReport` said so. Both now
  have `partial`, true when the figures cover only the window; it is
  false in JSON from daemons that predate it, and the engine's own
  bestiary report leaves it false.
- **Of several quest-line alternatives already done, the one leaving the
  shortest shopping list is taken.** The evaluator chose between done
  alternatives with an estimate made at each point on its own (the one
  whose items the rest of the quest line asks for least, the first on a
  tie), which could not see that a later line of alternatives would be
  satisfied another way: holding one amber and one beryl, "amber or
  beryl" followed by "amber, or two beryl" took the amber and listed both
  later alternatives as still to get. When the alternatives done combine
  in at most sixteen ways, every way is now tried and the one leaving the
  fewest items to get is taken, the first written on a tie; with more,
  the estimate still chooses. Zone lists (`needs_in`) choose the same way.
- **Every class's level and evidence time can be read, declared or not.**
  The class-level report lists only classes the character has declared or
  has loaded now, so a class with evidence in the log outside both (a
  proficiency achievement for a class never declared, say) had a level the
  engine held and no way for a caller to see it; a stored level older than
  that evidence could not be told apart from a newer one. The new
  `Engine::class_level(class)` (and `ClassLevelTracker::class_level`)
  returns the held level, its source and the log time of its evidence for
  any class, or `None` when nothing is held.
- **An engine moved to another settings directory takes up only that
  directory's settings.** Calling `Engine::with_settings_dir` on an engine
  that already had one loaded the new directory's files over what it held,
  so wherever the new directory had no file (or one that could not be
  read) the old directory's buff marks, actor marks and classes and
  switched-off class modules stayed in effect, task definitions were added
  to the old catalogue rather than replacing it, and the old directory's
  errors stayed listed. Each setting is now replaced by what a new engine
  opened on that directory would have, the built-in defaults where there
  is no file; its errors and unsaved edits are dropped, and nothing is
  written to either directory.
- **A settings edit that failed to save is saved with the next one.** When
  a setter (`set_buff_mark`, `set_actor_mark`, `set_actor_class`,
  `set_class_module`, `define_task`, `define_sky_quest`) could not save,
  its change stayed in effect, but the next edit of the same file that did
  save replaced the engine's copy with the file's, which never had it: the
  failed edit was gone, from memory and from disk. Edits that fail to save,
  removals included, are now kept and applied, in the order made, with the
  next edit of that file, over what the file then holds; for an entry the
  engine changed its edit wins, and every other entry keeps what the file
  holds. `Engine::with_settings_dir` documents the rule.
- **A Sky quest that lists an item twice needs two of it.** A quest
  definition can name the same item more than once. Before, every row
  for it was checked against the same held count, so one copy marked all
  of them held and the quest ready, and a turn-in with one copy recorded
  a completion. Readiness now hands what is held out to the rows in turn,
  and a turn-in completes the quest only when the quantities handed over,
  summed across stacks and offers, cover every row.
- **Sky turn-ins in the same second are kept apart, and the newest
  turn-in time no longer goes backwards.** `SkyTracker::turn_in_log`,
  `QuestCollector::turn_in_log` and `Engine::sky_turn_ins` now return
  `SkyTurnIn` records (quest, time and `occurrence`, which numbers the
  turn-ins of one quest within a second from 0) instead of
  `(quest, time)` pairs. Before, two complete turn-ins of a quest in one
  second counted two live but were recorded once, so history kept one.
  Parsing the same log again gives the same records, so a store keyed on
  all three still takes them idempotently; a record without an
  `occurrence` reads as 0. `Engine::apply_stored_turn_ins` now takes the
  higher count and the later time separately: before, a stored count
  higher than the log's replaced the log's newer time with the stored
  older one, and with equal counts a newer stored time was ignored.
- **A Sky item looted after a hand-in reads as held, even when the log
  starts with the hand-in.** A log that begins mid-session can show a
  turn-in of items looted before it started; held was looted less handed
  in, so a copy looted afterwards still read as 0 held. Held is now a
  running balance in log order that stops at zero on each hand-in, with
  the lifetime looted and turned-in counts kept as before. A saved tracker
  from an earlier version works its balance out from those counts. The
  quest-line estimate of what is held (without an inventory dump, or since
  the last one) is worked out the same way, where it used to net every
  move before stopping at zero.
- **A zone's quest shopping list keeps every row for an item.** `needs_in`
  sums rows by item and source as a quest report does, so two foraged and
  three dropped gems in the same zone are two rows, and two quest lines
  asking for the same item there add up. The top quest lines are gone
  through together, so what is held counts once toward all of them, and a
  quest line two of them include is asked for once. Before, the first row
  for an item name hid every later one, whatever its source or quest.
- **Quest alternatives use only what the one taken needs.** Each
  alternative ("any one of these") is now checked against the items there
  are before any of them, and only the one taken keeps the items it uses
  and its lines on the shopping list; of several done, the one whose items
  the rest of the quest line wants least is taken. Before, every
  alternative used up what it matched, so holding one of each of A and B
  for "A or B, then B" still asked for another B, and one alternative done
  removed every shopping row named like another alternative, including an
  earlier line's that still needed it.
- **Large quest item counts no longer overflow.** When several lines ask
  for the same item from the same place, their counts are summed wide and
  a `Need` row's `count` and `have` stay at `u32::MAX` when the total is
  larger; a report's `leaves` totals do the same. Before, the sum
  panicked in a debug build and wrapped to a small number in a release
  one.
- **The quest line budget holds after the depth limit.** `evaluate` and
  `evaluate_within` stop going through a quest line once `Limits::lines`
  lines are made, whichever limit was reached first. Before, a line cut
  for depth kept the walk going past the line budget, so the work and
  memory it was meant to bound were not; the error returned is still the
  first limit reached. Included quest lines are also gone through in place
  rather than copied whole first.
- **`ASSETS.md` says what the public history holds of the old recipe
  book.** It said the EQTraders-derived book was still in the commits
  before `dd20058`. It is not: those commits hold only the code that read
  `assets/recipes.json`, and neither that file nor its import script was
  ever in this repository's history. The passage now says so, in all four
  copies.
- **Recipe books load in time proportional to their size.** Merging a book
  compared each recipe with every one already loaded, so loading time grew
  with the square of the book: a quarter of a second for 2,400 recipes in
  a debug build, several seconds for tens of thousands. Recipes are now
  looked up by formula. The merged book is the same as before, in the same
  order.
- **A task step is not paired with a kill from the wrong side of a clock
  change.** The kill that explains a task update, and the dialogue taken
  into a task, were found by checking only how far back they were, so when
  the log's time went backwards (a clock change, two logs joined) a kill an
  hour earlier by the clock credited the step, and later dialogue was taken
  in. Both ends of each window are checked now.
- **`norrlog-report` counts loot and coin taken outside a fight.** Its
  whole-log totals summed only the fights' rows, and loot or corpse coin
  with no fight open (a corpse looted after the fight had closed, a chest)
  belongs to none, so a log of only such lines reported 0 items and 0
  platinum. The totals now count every loot and coin line once; the
  per-fight loot lists are as before.
- **The item database gives an item the skill of this log's game.** When
  no combine in the log showed an item's tradeskill, `Engine::item_database`
  took the skill of the first recipe listed for it, which could be the
  other game's (a Legends log told Baking for something Legends makes in
  Brewing) or one of several recipes that disagree. It now takes the one
  tradeskill this game's recipes agree on, and leaves the item without a
  skill when they do not. `made_by` still lists every game's recipes.
- **A garbled experience figure is not a gain.** A line such as
  `You gain experience! (1.2.3%)` was read as a 0% gain, which marked the
  last kill as paid, and a figure too long for a float was read as
  infinity, which went into the totals and made the next checkpoint
  unreadable. Such a line is now left unparsed, as other bad numbers are;
  a gain with no figure is still a gain of unknown size.
  `ExpTracker::on_experience` ignores a percentage that is not a finite
  number of zero or more, and `experience::is_gain` (new) says which are.

## 0.3.0 (2026-12-07)

- **The README's link to `ASSETS.md` works in the published crates.** Each
  crate's package now carries `ASSETS.md`, which says where the bundled
  data comes from, beside the shared README that links to it. Before, the
  link pointed at a file no package contained.
- **`Engine::moved_xp_bar` and `Engine::moved_xp_bar_saved`.** Look at a
  bar reading carried over a level-up without marking it saved, and mark it
  once the save has gone through, so a failed save is tried again.
  `take_moved_xp_bar` is unchanged.
- **An unreadable settings file is reported and kept.** A settings file
  that is there but cannot be read or parsed is no longer taken for an
  absent one: `Engine::settings_errors()` (new) lists it with the reason,
  and a setter that would save over it fails, leaving the file as it was,
  until it is repaired or removed. Before, the next edit replaced it with
  only that edit; an unreadable `tasks.json` was also replaced by the
  seeded table.
- **Engines sharing a settings directory keep each other's edits.** Each
  setter (`set_buff_mark`, `set_actor_mark`, `set_actor_class`,
  `set_class_module`, `define_task`, `define_sky_quest`,
  `set_questline_tick`) now applies its one change to the file as it
  stands, holding a lock on a `.<file>.lock` beside it, and the engine then
  takes up what the file holds. Before, each saved its whole in-memory
  catalogue, so of two engines (or processes) editing different entries
  the last to save discarded the other's.
- **A deleted definition stays deleted after a restore.** `Engine::adopt`
  replaces the checkpoint's task and Sky catalogues with the ones loaded
  now, instead of only adding and replacing, so a definition removed (or a
  catalogue emptied) since the checkpoint no longer comes back.
  `TaskTracker::set_definitions` is new: it keeps what was seen of a task
  whose definition is gone, with no completion placed on an objective.
- **Weekly tasks are judged at the engine's time.** `Engine::task_report`
  decides whether a task is still to do at `Engine::now()` rather than at
  the last task line, so a weekly reset passed with only other lines since
  is seen. `TaskTracker::report_at(now)` is new; `report` keeps its
  snapshot meaning.
- **Settings files are private.** On Unix every settings file is written
  owner-only (0600), whatever the umask; before, the atomic save replaced
  a 0600 file with one the umask opened to everyone (0644).
- **Quest-line evaluation is bounded.** `questline::evaluate` stops
  expanding past `Limits::DEFAULT` (64 lines deep, 20,000 lines in all,
  every occurrence of a shared include counted) and marks the line where
  it stopped, so a deep or heavily shared custom catalogue can no longer
  exhaust the stack or the memory. `evaluate_within` takes other `Limits`
  and returns `QuestlineError::TooDeep` or `TooLarge` (new variants) when
  one is reached.
- **Loot quantities and coordinates are checked.** A loot line whose
  quantity is present but past `MAX_AMOUNT` (or unreadable) is no longer
  read as a loot of one, and a `/loc` coordinate that is not a finite
  number is no longer read as 0.0: either line is left to the rules after
  it, as any other bad amount is. The Sky tracker's counts saturate at
  `u32::MAX` instead of truncating a large quantity, and the quest-line
  evidence's counts and moves saturate instead of wrapping.
- **`read_tells` reads what a full parse reads, and can be retried.** It
  recognised tells by a literal one-space delimiter after the timestamp,
  so a tell a full parse counted could be missed; it now uses the new
  `Parser::parse_tell`, the same split and grammar. A read failure part-way
  keeps nothing, so the same interval can be read again without doubling
  the tells before the failure.
- **A drop sold or transmuted on pickup is not held.** The Sky report and
  the quest-line evidence used to count every looted item as in the bags.
  Now an auto-sold drop is looted but not held, a stored one (depot, hoard)
  is held, and a transmuted one is replaced by one of what it became.
  New: `SkyTracker::on_looted` and `questline::Evidence::on_looted`, which
  take the `LootDisposition`.
- **A trade backed out of stays out of the next one.** Pending offers now
  carry their recipient: an offer to another NPC, a zone change or a login
  drops the ones still waiting, and a completed trade takes only what was
  offered to that NPC. `SkyTracker::on_offer`, `questline::Evidence::on_offer`
  and `NpcTracker::on_offer` take the NPC first;
  `Evidence::on_trade_complete` takes it too. Each has a new `clear_offers`.
- **The time zone for resets is not read from an idle backlog.** Going
  live still anchors the clock on the log's newest line, but the player's
  UTC offset for daily and weekly resets is now measured only from a line
  that arrives live, and only when it is a real time zone (UTC-12 to
  UTC+14, within five minutes of a quarter hour); a log last written
  weeks ago no longer installs that delay as the zone.
  `Engine::set_utc_offset` states the zone instead (it wins over the
  measured one and is kept across `adopt`; an offset outside
  `PLAUSIBLE_UTC_OFFSETS` is refused with `ImplausibleUtcOffset`), and
  `Engine::utc_offset` reports the zone in use.
- **Recipes are read for the game being played.** `TradeskillTracker::for_game`
  and `RecipeBook::embedded_for` / `RecipeBook::for_game` are new, and
  `TradeCollector::new(game)` (so every engine made `with_game`) attributes
  and prices combines from that game's recipes only: a classic EverQuest
  recipe no longer credits a Legends combine, and a product the two games
  make in different tradeskills is attributed in each. The game is kept
  in the tracker's checkpoint. `TradeskillTracker::new` still reads every
  game's recipes. When books are merged, a recipe already held (same game,
  product, skill, yield and components) is kept once, filling in what it
  lacked, so a recipe listed by two books is still priced from the book.
- **A recipe book read through Serde is a whole book.** Deserializing a
  `RecipeBook` (not only `RecipeBook::parse`) now lowercases its tools and
  builds the product index, so `skill_for` and `products` answer after a
  round trip. `RecipeBook::reindex` is new: call it after changing
  `tools` or `recipes` in place.
- **The pid file's start time is checked, not skipped.** On Linux,
  `pidfile::holder` returns a pid only when the process's start time can
  be read again and matches the one recorded; a start time it cannot read
  now, or a record without one, is refused instead of trusted.
  `pidfile::write` fails on Linux if this process's start time cannot be
  read, rather than writing a record that could never be verified. Other
  systems, which keep no start time, are unchanged.
- **Replay timers tell one run from the next.** A restatement that finds a
  mission's timer running after the last one ran out starts a new run, so
  it no longer carries the previous run's start; an older start line read
  late fills in a start only when it could have begun the run last seen.
- **A NaN or infinite experience bar reading is refused.**
  `Engine::set_xp_bar` now returns `Result<Option<XpBar>, NonFiniteXpBar>`
  and `Engine::restore_xp_bar` returns `Result<(), NonFiniteXpBar>`; a
  non-finite percentage is an error and leaves the current reading as it
  was. Before, a NaN was stored and the checkpoint written with it could
  not be read back.
- **Out-of-range item counts are refused.** A stat or other tooltip count
  past the `i64` range (for instance `9223372036854775808`) is an error
  when an `ItemFacts` is read, instead of being saturated to `i64::MAX`.
  A count written as a float is taken only below 2^53, where the float is
  exact.
- **`Event::Missed { count }`.** Sent on `/api/events` to a client that
  fell behind and lost `count` events, so it knows to read again what it
  keeps.
- **Recipe books from the game.** `RecipeBook::use_file` can be called
  more than once; every book named is merged, in order. A recipe's yield
  is also read from `yields`, as the item sites write it. The docs no
  longer point at EQTraders' listings, which are not read.
- **Clocks.** `Engine::now()` counts from the newest line by the monotonic
  clock, so a system clock correction no longer moves live timers. The
  lockout grid and weekly tasks place the server's reset (11:00 US
  Eastern) on the player's clock once the engine has measured its UTC
  offset (`lockout::day_start_at`, `week_start_at`); before that, 10:00 on
  the log's clock as before. An experience line stamped after a death
  (the clock stepped back) no longer pays for it.
- **The pid file is private.** `pidfile` keeps its record in this user's
  runtime directory (`$XDG_RUNTIME_DIR`, or a 0700 `norrlog-<uid>` in the
  temp directory) instead of the shared temp directory, writes it whole
  and moves it into place, and records the process's start time (Linux)
  so a reused pid is never taken for the daemon. `pidfile::path` now
  returns `io::Result<PathBuf>`; `runtime_dir` is new.
- **`/api/collect` types removed from norrlog-api.** `CollectState`,
  `CollectSeen`, `CollectSaving`, `CollectTotal`, `CollectRecording` and
  `CollectSettings` belong to the optional daemon extension that serves
  that endpoint, which now defines them itself. `Hello::collect` and
  `Event::CollectChanged` stay, so clients still learn whether it is there.
- **Rust 1.96 is the minimum** (`rust-version`), checked in CI with
  every target. CI also runs `cargo audit` and a rustdoc build that fails
  on broken, private or malformed links, and checks each package ships
  only sources, assets and its manifest.
- **Bounded input.** Log lines are cut at `lines::MAX_LINE` (64 KiB), the
  rest skipped without being buffered (`each_line_within` sets another
  limit). `bundle::read_identified` refuses a file over
  `MAX_BUNDLE_BYTES` (1 GiB); `read_identified_within` sets another.
  `statics::intern` and `statics::key_map` are gone: checkpoint fields
  that hold a `&'static str` are matched against their fixed sets
  (`statics::known`, `known_or_err`, `key_map_in`), so loading a
  checkpoint no longer leaks its strings for the life of the process.
  Limiting the size of a checkpoint itself is the caller's, who reads it.
- **One session rule.** `sessions()`, `session_start()`, the session's
  motes and `session_coin()` now move together: a logon line starts a
  session, and before the first logon so do the first line and any
  silence over 30 minutes. Idling after a logon no longer counts as a
  new session (it used to bump the count and clear the motes without
  moving the start). `session_coin()` reads every corpse-coin line in
  the session, not just coin that landed inside a closed fight.
- **Checkpoints leave out tells and raw lines.** A serialised `Engine`
  no longer holds private conversations or the recent raw lines, which
  were one more copy of them beside the log. After `adopt`, call
  `Engine::read_tells` over the part of the log the checkpoint covered to
  fill the tells back in; it reads only tell lines, so it is quick. An
  older checkpoint still loads (the fields are ignored), and since the
  fingerprint changes with this release a program keyed on
  `FINGERPRINT` replaces its old checkpoints on the next save.
- **Settings saves are atomic and report failure.** `set_buff_mark`,
  `set_actor_mark`, `set_actor_class`, `set_class_module`,
  `define_sky_quest` and `define_task` now return `anyhow::Result` (an
  API change): the change applies at once, and an error means it was not
  saved, with the file keeping its last good contents. Every settings
  file is written through a temporary of its own and renamed into place.
  `set_questline_tick` never writes over a ticks file it could not read,
  and keeps every other character's ticks.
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
