//! Line parsing: raw EverQuest log text into [`LogEntry`] values.
//!
//! # Approach
//!
//! Every rule is a regex. Matching them one at a time over a 48 MB log would
//! mean ~40 scans per line, so we compile all patterns into a [`RegexSet`],
//! which finds every candidate rule in a single pass, then re-run only the
//! candidates to extract captures.
//!
//! Rule order encodes precedence: the first candidate that yields a complete
//! match wins. Ordering matters because the sentence forms genuinely overlap —
//! for example a spell hit ("... for 4 points of *magic* damage by Shallow
//! Breath") and a melee hit ("... for 33 points of damage") differ only by the
//! damage-type word, so the spell rule must be tried first.

use crate::event::*;
use regex::{Regex, RegexSet};
use std::sync::LazyLock;

/// Identifies which rule matched, so the extraction step knows how to read the
/// capture groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuleId {
    SpellDamage,
    DotTickYours,
    DotTickOther,
    DotTickUnattributed,
    DamageShieldYours,
    DamageShieldOther,
    NonMeleeGeneric,
    MeleeYou,
    MeleeOther,
    MissYou,
    MissOther,
    AbsorbBlow,
    AbsorbThorns,
    HealSelf,
    HealOther,
    SlainByYou,
    SlainByOther,
    YouWereSlain,
    LootMarked,
    LootLeft,
    LootSold,
    LootStored,
    LootTransmute,
    LootPlain,
    CoinFromCorpse,
    CoinSplit,
    MerchantSale,
    ZoneRuleNotice,
    ZoneEntered,
    CastStartYou,
    SingStartYou,
    CastStartOther,
    MelodyInterrupted,
    SpellInterrupted,
    SpellInterruptedNamed,
    SpellInterruptedOther,
    CastResumedOther,
    Experience,
    FactionAdjusted,
    FactionCapped,
    ChatChannel,
    ChatTellYou,
    ChatToldYou,
    ChatTellByYou,
    ChatSays,
    GroupJoined,
    GroupLeft,
    Activated,
    YouActivated,
    OthersLooted,
    LevelUp,
    WhoEntry,
    ChannelRoster,
    WhoAnonymous,
    AbilityPointsGained,
    AbilityFirstRank,
    AbilityPointsSpent,
    SpellSetLoaded,
    AbilityListEntry,
    AbilityListDescription,
    AbilityListCost,
    Avoided,
    AvoidedByYou,
    ResistedYours,
    ResistedGeneric,
    ResistedByYou,
    ResistedOthers,
    SkillUp,
    Stunned,
    StunEnded,
    StunAvoided,
    TaskAssigned,
    ReplayTimerSet,
    ReplayTimerLeft,
    ItemGranted,
    TaskUpdated,
    AchievementEarned,
    CraftSuccess,
    CraftFailure,
    ForageSuccess,
    ForageFailure,
    ComponentConsumed,
    ItemPurchased,
    MerchantQuotePer,
    MerchantQuoteOne,
    RecipeLearned,
    SongFizzle,
    SpellFizzle,
    SpellMemorized,
    StanceChanged,
    SpellForgotten,
    SpellGranted,
    PetAttack,
    PetLeader,
    EffectWoreOffTarget,
    PetEffectWoreOff,
    EffectLandedOnTarget,
    LoggedOn,
    TradeOffer,
    TradeComplete,
    SkillTrained,
    CharmImmune,
    TargetUnaffected,
    AbilityCooldown,
    ItemProc,
    EmoteWince,
    EmoteGeneric,
    Consider,
    ConsiderArmy,
    Targeted,
    CorpseDecayed,
    ServerVictory,
    Location,
    SystemAutoAttack,
    SystemMessage,
}

/// How a creature regards you, as the client words it.
///
/// Enumerated rather than matched loosely, because the attitude is what
/// separates the creature's name from the rest of the line and there is
/// nothing else to anchor on: "A woodland lion scowls at you" has no
/// punctuation between the name and the verb, so a lazy pattern would call
/// the creature "A".
///
/// Complete against 454 consider lines in a 151 MB log — every one matches
/// one of these eight. A ninth added by a patch does not corrupt anything: the
/// line stays [`Event::Unknown`], which is exactly what `eqldb-logscan
/// --census` exists to surface, rather than being parsed into a creature
/// called "A".
const ATTITUDES: &str = "scowls at you, ready to attack\
    |regards you indifferently\
    |glowers at you dubiously\
    |judges you amiably\
    |regards you as an ally\
    |looks upon you warmly\
    |glares at you threateningly\
    |looks your way apprehensively";

/// Rule table. **Order is precedence** — earlier rules win.
static RULES: &[(RuleId, &str)] = &[
    // ---- Spell / DoT damage -------------------------------------------------
    // Must precede melee: distinguished by the damage-type word before "damage".
    // "You hit a lesser mummy for 4 points of magic damage by Shallow Breath."
    // "a lesser mummy hit you for 4 points of disease damage by Rabies."
    (
        RuleId::SpellDamage,
        r"^(?P<src>.+?) hits? (?P<tgt>.+?) for (?P<amt>\d+) points? of (?P<dtype>[a-z]+) damage by (?P<spell>.+?)\.(?: \((?P<flags>[^)]*)\))?$",
    ),
    // "An imp protector has taken 37 damage from your Chords of Dissonance III."
    (
        RuleId::DotTickYours,
        r"^(?P<tgt>.+?) has taken (?P<amt>\d+) damage from your (?P<spell>.+?)\.(?: \((?P<flags>[^)]*)\))?$",
    ),
    // "A young kodiak has taken 8 damage from Clinging Darkness by Sticky."
    // "You have taken 1 damage from Rabies by a lesser mummy."
    (
        RuleId::DotTickOther,
        r"^(?P<tgt>.+?) ha[sv]e? taken (?P<amt>\d+) damage from (?P<spell>.+?) by (?P<src>.+?)\.(?: \((?P<flags>[^)]*)\))?$",
    ),
    // "A glare lord has taken 100 damage by Rotting Flesh."
    //
    // The same tick with no caster named. Note that `by` introduces the *spell*
    // here, where in the line above it introduces the caster — the client uses
    // the word for both and only the presence of `from` tells them apart, which
    // is why this rule has to sit after that one.
    //
    // 1,578 lines across the two logs on hand, every one of them previously
    // dropped, so the damage appeared in no total anywhere.
    (
        RuleId::DotTickUnattributed,
        r"^(?P<tgt>.+?) ha[sv]e? taken (?P<amt>\d+) damage by (?P<spell>.+?)\.(?: \((?P<flags>[^)]*)\))?$",
    ),
    // ---- Damage shields (thorns / flames) -----------------------------------
    // "A wan ghoul knight is pierced by YOUR thorns for 27 points of non-melee damage."
    (
        RuleId::DamageShieldYours,
        r"^(?P<tgt>.+?) (?:is|are) (?P<verb>\w+) by YOUR (?P<medium>thorns|flames) for (?P<amt>\d+) points? of non-melee damage[.!]$",
    ),
    // "YOU are burned by a lava guardian's flames for 48 points of non-melee damage!"
    (
        RuleId::DamageShieldOther,
        r"^(?P<tgt>.+?) (?:is|are) (?P<verb>\w+) by (?P<src>.+?)[`']s (?P<medium>thorns|flames) for (?P<amt>\d+) points? of non-melee damage[.!]$",
    ),
    // "Lord Nagafen was hit by non-melee for 500 points of damage."
    // "You were hit by non-melee for 118 damage."
    //
    // Both persons and both phrasings: the second person drops "points of"
    // entirely, and requiring it dropped every one of these on the floor — 229
    // hits and 4,421 damage across the logs on hand, incoming damage that
    // appeared in no total anywhere.
    (
        RuleId::NonMeleeGeneric,
        r"^(?P<tgt>.+?) (?:was|were) hit by non-melee for (?P<amt>\d+)(?: points? of)? damage\.$",
    ),
    // ---- Melee --------------------------------------------------------------
    // Second person uses the bare verb; third person uses the inflected form.
    // The verb alternation is substituted in at compile time (see `{VERB}`).
    // It must live *inside* the pattern rather than being checked afterwards:
    // with a bare `[a-z]+` the engine commits to the leftmost lazy split, so
    // "A giant fire beetle bites YOU" would yield verb="giant" and a later
    // rejection could not make it backtrack to the correct split.
    // One verb takes a preposition: you *frenzy on* something, where you
    // *slash* it. Without the optional `on` the lazy target capture keeps the
    // word — "Morgok frenzies on a cracked skeleton" files a creature called
    // "on a cracked skeleton", and every mob anyone ever frenzied on gets a
    // shadow twin. It cost 37 invented creatures in one log, including "on
    // YOU", before anybody noticed; the names are only visibly wrong if you
    // happen to read the bestiary.
    //
    // Optional rather than a second rule, and matched inside the pattern
    // rather than trimmed afterwards, for the reason above: the engine has to
    // be able to reach the right split by backtracking. A target genuinely
    // beginning with "on " does not exist, and would have to survive the same
    // ambiguity in the client's own output if it did.
    // "You slash Lord Nagafen for 160 points of damage. (Critical)"
    (
        RuleId::MeleeYou,
        r"^You (?P<verb>{VERB})(?: on)? (?P<tgt>.+?) for (?P<amt>\d+) points? of damage\.(?: \((?P<flags>[^)]*)\))?$",
    ),
    // "An imp protector hits YOU for 33 points of damage. (Riposte)"
    (
        RuleId::MeleeOther,
        r"^(?P<src>.+?) (?P<verb>{VERB})(?: on)? (?P<tgt>.+?) for (?P<amt>\d+) points? of damage\.(?: \((?P<flags>[^)]*)\))?$",
    ),
    // ---- Misses -------------------------------------------------------------
    (
        RuleId::MissYou,
        r"^You try to (?P<verb>[a-z]+)(?: on)? (?P<tgt>.+?), but miss!(?: \((?P<flags>[^)]*)\))?$",
    ),
    (
        RuleId::MissOther,
        r"^(?P<src>.+?) tries to (?P<verb>[a-z]+)(?: on)? (?P<tgt>.+?), but misses!(?: \((?P<flags>[^)]*)\))?$",
    ),
    // ---- Active avoidance ---------------------------------------------------
    // Distinct from a plain miss: the defender did something.
    // "An imp protector tries to hit YOU, but YOU block!"
    (
        RuleId::Avoided,
        r"^(?P<src>.+?) tries to {VERB}(?: on)? (?P<tgt>.+?), but (?P<defender>.+?) (?P<how>blocks?|parr(?:y|ies)|dodges?|ripostes?)!(?: \((?P<flags>[^)]*)\))?$",
    ),
    // The same line with you as the attacker. The client conjugates for the
    // second person — "You try to" against "X tries to" — exactly as it does
    // for a miss, which has had two rules from the start. This one did not,
    // so every swing of yours that was dodged, parried or blocked parsed as
    // Unknown: 21,889 lines in the reference log, and your own avoidance
    // figures had nothing in them.
    (
        RuleId::AvoidedByYou,
        r"^You try to {VERB}(?: on)? (?P<tgt>.+?), but (?P<defender>.+?) (?P<how>blocks?|parr(?:y|ies)|dodges?|ripostes?)!(?: \((?P<flags>[^)]*)\))?$",
    ),
    // ---- Resists ------------------------------------------------------------
    (
        RuleId::ResistedYours,
        r"^(?P<tgt>.+?) resisted your (?P<spell>.+?)!$",
    ),
    (
        RuleId::ResistedGeneric,
        r"^Your target resisted the (?P<spell>.+?) spell\.$",
    ),
    // "A forest giant greenwood resisted Tharn`s warder's Spirit of Inferno Strike!"
    //
    // The same happening as the rule above, but the caster is your pet or a
    // group member rather than you. Only matched after the "your" form, which
    // would otherwise never be reached — this pattern subsumes it.
    //
    // The caster is greedy, and has to be: a pet's own name carries a
    // possessive ("Tharn`s warder"), so a lazy match stops at the first one
    // and reports the caster as "Tharn" casting a spell called "warder's
    // Spirit of Inferno Strike". Taking the last possessive instead gets both
    // right.
    //
    // The cost is the mirror case, and it is accepted knowingly: a spell
    // whose *own* name contains a possessive, cast by somebody else —
    // "Gartik's Solon's Bewitching Bravura" — splits at the wrong one and
    // reports the spell as "Bewitching Bravura". Nothing in the line can tell
    // the two apart, both readings are wrong in one direction, and this one
    // is wrong about a spell's name rather than about who cast it. Your own
    // casts are unaffected: they take the "your" form above.
    (
        RuleId::ResistedOthers,
        r"^(?P<tgt>.+?) resisted (?P<src>.+)[`\u{2019}']s (?P<spell>.+?)!$",
    ),
    // "You resist a goblin soothsayer's Root!"
    //
    // The other direction: something cast at you and failed. The caster is
    // named but [`Event::Resisted`] has nowhere to put it, and for a resist
    // you made the spell is the part that matters.
    (
        RuleId::ResistedByYou,
        r"^You resist (?:a |an |the )?.+?[`\u{2019}']s (?P<spell>.+?)!$",
    ),
    // ---- Absorbs ------------------------------------------------------------
    // "A dar ghoul knight tries to cleave X, but X's magical skin absorbs the blow!"
    (
        RuleId::AbsorbBlow,
        r"^(?P<src>.+?) tries to [a-z]+(?: on)? (?P<tgt>.+?), but .+?[`']s magical skin absorbs the blow!$",
    ),
    // "A fire giant warrior's magical skin absorbs the damage of YOUR thorns."
    (
        RuleId::AbsorbThorns,
        r"^(?P<tgt>.+?)[`']s magical skin absorbs the damage of (?P<src>.+?) thorns\.$",
    ),
    // ---- Heals --------------------------------------------------------------
    // Reflexive form must precede the general one; "himself/herself/itself"
    // would otherwise be captured as a distinct target named "himself".
    //
    // Two optional pieces neither form had, both of which cost whole lines
    // rather than detail — a line that fails to match is not a heal with a
    // missing flag, it is a heal that never happened as far as any total is
    // concerned:
    //
    //   `(?P<full>\d+)` — "healed X for 47 (241) hit points". The second number
    //   is what the heal was worth before the target's missing health capped
    //   it; the first is what actually landed. 9,328 lines across the two logs.
    //
    //   the trailing flag group — "... by Efflorescing Heal. (Critical)".
    //   1,161 lines. Heals crit, and the client says so the same way it does
    //   for damage.
    //
    // "Persephone healed herself for 4 hit points by Blessing of the Knight."
    (
        RuleId::HealSelf,
        r"^(?P<src>.+?) healed (?:himself|herself|itself|yourself)(?P<hot> over time)? for (?P<amt>\d+)(?: \((?P<full>\d+)\))? hit points?(?: by (?P<spell>.+?))?\.(?: \((?P<flags>[^)]*)\))?$",
    ),
    // "You healed Tharn over time for 153 hit points by Efflorescing Heal."
    (
        RuleId::HealOther,
        r"^(?P<src>.+?) healed (?P<tgt>.+?)(?P<hot> over time)? for (?P<amt>\d+)(?: \((?P<full>\d+)\))? hit points?(?: by (?P<spell>.+?))?\.(?: \((?P<flags>[^)]*)\))?$",
    ),
    // ---- Deaths -------------------------------------------------------------
    (RuleId::SlainByYou, r"^You have slain (?P<victim>.+?)!$"),
    // Two wordings for one happening. "has been slain by" is what the client
    // writes when you are grouped with the killer; "was slain by" is the form
    // everything else gets, including your own pet and your own mercenary.
    // Only matching the first credited a pet class with none of its kills.
    (
        RuleId::SlainByOther,
        r"^(?P<victim>.+?) (?:has been|was) slain by (?P<killer>.+?)!$",
    ),
    (
        RuleId::YouWereSlain,
        r"^You have been slain by (?P<killer>.+?)!$",
    ),
    // ---- Loot ---------------------------------------------------------------
    // "--You have looted a Selo`s Drums of the March +3 from Lord Nagafen's corpse.--"
    (
        RuleId::LootMarked,
        r"^--You have looted (?:a |an |the )?(?P<qty>\d+ )?(?P<item>.+?) from (?P<corpse>.+?)\.--$",
    ),
    // "--You left a Rusty Two Handed Sword on a snow orc trooper.--"
    //
    // Deliberately not folded into the looted rules: the item was on the
    // corpse, which is what a drop table wants to know, but it never entered
    // your inventory.
    (
        RuleId::LootLeft,
        r"^--You left (?:a |an |the )?(?P<qty>\d+ )?(?P<item>.+?) on (?P<corpse>.+?)\.--$",
    ),
    // "You looted a Fire Beetle Eye from a fire beetle's corpse and sold it for 2 silver."
    (
        RuleId::LootSold,
        r"^You looted (?:a |an |the )?(?P<qty>\d+ )?(?P<item>.+?) from (?P<corpse>.+?) and sold it for (?P<coin>.+?)\.$",
    ),
    // "You looted 2 Spider Silk from a large spider's corpse and stored it in
    //  your tradeskill depot" — also "your currency", "your Dragon Hoard".
    // The destination is captured generically: an unmatched variant falls
    // through to the plain rule, which would absorb the whole trailing clause
    // into the corpse name and corrupt drop-source reporting.
    (
        RuleId::LootStored,
        r"^You looted (?:a |an |the )?(?P<qty>\d+ )?(?P<item>.+?) from (?P<corpse>.+?) and stored it in (?:your |the )?(?P<dest>.+?)\.?$",
    ),
    // "You looted a Cloak of Flames +3 from Lord Nagafen's corpse to create a Cloak of Flames +3"
    (
        RuleId::LootTransmute,
        r"^You looted (?:a |an |the )?(?P<qty>\d+ )?(?P<item>.+?) from (?P<corpse>.+?) to create (?:a |an |the )?(?P<into>.+?)\.?$",
    ),
    (
        RuleId::LootPlain,
        r"^You looted (?:a |an |the )?(?P<qty>\d+ )?(?P<item>.+?) from (?P<corpse>.+?)\.?$",
    ),
    (
        RuleId::CoinFromCorpse,
        r"^You receive (?P<coin>.+?) from the corpse\.$",
    ),
    // "You receive 2 gold, 1 silver and 9 copper as your split (with a bonus)."
    //
    // Grouped coin, already divided. It is still coin off a corpse, so it
    // counts the same way — the bonus clause is the server's own topping-up
    // and is part of what arrived.
    (
        RuleId::CoinSplit,
        r"^You receive (?P<coin>.+?) as your split(?: \(with a bonus\))?\.$",
    ),
    // "You receive 1 gold 9 copper from Klok Koglin for the Belt Pouch(s)."
    (
        RuleId::MerchantSale,
        r"^You receive (?P<coin>.+?) from (?P<merchant>.+?) for the (?P<item>.+?)\.$",
    ),
    // ---- World / progression ------------------------------------------------
    // The client reuses this sentence for things that are not places: rule
    // announcements ("You have entered an area where Bind Affinity is
    // allowed.", "You have entered a safe area.") and a monk's stance ("You
    // have entered the Drunken Monkey stance adequately.", mid-fight, every
    // use). Taking one as a zone files kills under somewhere that does not
    // exist, splits the real zone's tally in two, and ends the fight in
    // progress, so one creature became two encounters.
    // `zone::is_rule_notice` is the same test on a stored name.
    //
    // Caught by an earlier rule rather than by a negative lookahead, which
    // this regex engine does not have, and rather than by every reader
    // filtering the zone name in turn — which is what they were all doing.
    // Rule order is precedence, so this wins.
    (
        RuleId::ZoneRuleNotice,
        r"^You have entered (?:an? [^.]*|the [^.]* stance(?: [^ .]+)?)\.$",
    ),
    (RuleId::ZoneEntered, r"^You have entered (?P<zone>.+?)\.$"),
    (
        RuleId::CastStartYou,
        r"^You begin casting (?P<spell>.+?)\.$",
    ),
    (
        RuleId::SingStartYou,
        r"^You begin singing (?P<spell>.+?)\.$",
    ),
    (
        RuleId::CastStartOther,
        r"^(?P<src>.+?) begins (?:casting|singing) (?P<spell>.+?)\.$",
    ),
    (
        RuleId::MelodyInterrupted,
        r"^Your melody has been interrupted!$",
    ),
    (
        RuleId::SpellInterrupted,
        r"^Your (?:spell is interrupted|casting has been interrupted)\.?!?$",
    ),
    // "Your Touch of Night spell is interrupted." — same happening, but the
    // client names the spell, so the bare rule above never sees it.
    (
        RuleId::SpellInterruptedNamed,
        r"^Your (?P<spell>.+?) spell is interrupted\.$",
    ),
    // "a goblin soothsayer's Root spell is interrupted."
    (
        RuleId::SpellInterruptedOther,
        r"^(?P<src>.+?)[`\u{2019}']s (?P<spell>.+?) spell is interrupted\.$",
    ),
    // "A goblin soothsayer regains concentration and continues casting."
    // Recorded because it undoes the interrupt above: a cast counted as lost
    // and then resumed was never lost.
    (
        RuleId::CastResumedOther,
        r"^(?P<src>.+?) regains concentration and continues casting\.$",
    ),
    // `(with a bonus)` is the server saying a bonus event is running. It sits
    // between the noun and the exclamation mark, so an anchored pattern
    // without it does not match a weaker version of the line -- it does not
    // match at all, and every gain for the length of the event is dropped on
    // the floor. 2,129 of them were, across the two Freeport logs, before this
    // group was added.
    (
        RuleId::Experience,
        r"^You gain (?:party )?experience(?P<bonus> \(with a bonus\))?!+(?: \((?P<pct>[\d.]+)%\))?$",
    ),
    (
        RuleId::FactionAdjusted,
        r"^Your faction standing with (?P<faction>.+?) has been adjusted by (?P<adj>-?\d+)\.$",
    ),
    (
        RuleId::FactionCapped,
        r"^Your faction standing with (?P<faction>.+?) could not possibly get any (?:worse|better)\.$",
    ),
    // ---- Chat ---------------------------------------------------------------
    // "Seizure tells NewPlayers:1, 'none'"
    (
        RuleId::ChatChannel,
        r"^(?P<src>.+?) tells (?P<chan>[^,]+:\d+), '(?P<msg>.*)'$",
    ),
    (
        RuleId::ChatTellYou,
        r"^(?P<src>.+?) tells you, '(?P<msg>.*)'$",
    ),
    // "You told Exit, 'war 2hander'"
    //
    // The other half of a conversation. Without it a thread reads as though
    // the other person were talking to themselves.
    (
        RuleId::ChatTellByYou,
        r"^You told (?P<tgt>[^,]+), '(?P<msg>.*)'$",
    ),
    // "Xabarn says, 'My leader is Brennagh.'" — the reply to `/pet leader`.
    //
    // The only line that names a pet's owner outright, and the only way to
    // attribute one whose name carries no clue. Works for other people's pets
    // as well as your own, which is what makes a group meter add up.
    //
    // Must precede `ChatSays`: it is a say line, and the generic rule would
    // otherwise swallow it as ordinary conversation.
    (
        RuleId::PetLeader,
        r"^(?P<pet>.+?) says, 'My leader is (?P<leader>.+?)\.'$",
    ),
    (
        RuleId::ChatSays,
        r"^(?P<src>.+?) (?P<verb>say|says|shouts|auctions|says out of character), '(?P<msg>.*)'$",
    ),
    (
        RuleId::GroupJoined,
        r"^(?P<who>.+?) ha(?:s|ve) joined the group\.$",
    ),
    (
        RuleId::GroupLeft,
        r"^(?P<who>.+?) ha(?:s|ve) left the group\.$",
    ),
    // "Jabekn activates Mercenary Area Taunt." Others' abilities; yours are
    // "You activate ...". Read for who uses what: a mercenary is the only
    // thing that uses an ability named "Mercenary ...".
    (
        RuleId::Activated,
        r"^(?P<who>[^ ].*?) activates (?P<ability>.+?)\.$",
    ),
    // "You activate Drunken Monkey Style." Starts the ability's timer.
    (RuleId::YouActivated, r"^You activate (?P<ability>.+?)\.$"),
    // "--Garrow has looted a Riven Arcana Crystal from a magma snail's
    // corpse.--" Someone else's loot. Read for who loots: a player does, and
    // a mercenary or a pet never does.
    (
        RuleId::OthersLooted,
        r"^--(?P<who>.+?) has looted (?:a |an |the )?(?P<qty>\d+ )?(?P<item>.+?) from (?P<corpse>.+?)\.--$",
    ),
    // ---- Charm / pets -------------------------------------------------------
    // "Welcome to EverQuest Legends!", and live EverQuest's "Welcome to
    // EverQuest!"
    //
    // Written once per logon, so it marks the start of a play session
    // outright. Better than inferring one from a gap in the log: a quick
    // relog leaves almost no gap at all, and a long silence mid-session looks
    // identical to having logged off.
    (RuleId::LoggedOn, r"^Welcome to EverQuest(?: Legends)?!$"),
    // "You offered 1 Efreeti Scimitar to Strandar Pinemist."
    // "You complete the trade with Strandar Pinemist."
    //
    // A quest turn-in. The offers arrive first and the trade closes them, so
    // an offer that is never completed is a trade backed out of.
    (
        RuleId::TradeOffer,
        r"^You offered (?P<qty>\d+) (?P<item>.+?) to (?P<npc>.+?)\.$",
    ),
    (
        RuleId::TradeComplete,
        r"^You complete the trade with (?P<npc>.+?)\.$",
    ),
    // "Guntrik told you, 'You have increased your skill in Pottery.'"
    //
    // A skill point bought from an NPC trainer, not earned by doing the thing.
    // Six tradeskills on a real character went 2 -> 20 this way with not one
    // combine involved, which a skill-up count alone reports as progress you
    // made rather than progress you paid for.
    (
        RuleId::SkillTrained,
        r"^(?P<trainer>.+?) told you, 'You have increased your skill in (?P<skill>.+?)\.'$",
    ),
    // "An imp protector told you, 'Attacking an imp protector Master.'"
    // Only a creature under your control addresses you as Master, so this
    // identifies a pet of yours by name. It does *not* say which kind: a
    // charmed mob and a summoned pet answer identically, and telling them
    // apart is the caller's job.
    (
        RuleId::PetAttack,
        r"^(?P<pet>.+?) told you, 'Attacking (?P<target>.+?) Master\.'$",
    ),
    // "Your Solon's Bewitching Bravura spell has worn off of an imp protector."
    // Note the trailing "of <target>", which distinguishes a charm break from
    // a buff expiring on yourself.
    (
        RuleId::EffectWoreOffTarget,
        r"^Your (?P<spell>.+?) spell has worn off of (?P<target>.+?)\.$",
    ),
    // "Your pet's Sicken spell has worn off."
    //
    // Named only as "your pet", which is enough: whichever creature is yours
    // right now is the one it expired on.
    (
        RuleId::PetEffectWoreOff,
        r"^Your pet[`\u{2019}']s (?P<spell>.+?) spell has worn off\.$",
    ),
    // A spell landing on someone else, e.g. "an imp protector's eyes glaze
    // over." Which spell it was cannot be told from the line — eleven share
    // this text — so the raw text is carried and the caller resolves it
    // against what you actually cast. Listed here rather than as an emote
    // because it is the only signal that a charm took hold: the pet only
    // announces itself when ordered to attack, which routinely never happens.
    // Charm refused outright rather than resisted. Rare but decisive: no
    // amount of resinging will land it.
    (RuleId::CharmImmune, r"^This NPC cannot be charmed\.$"),
    // The generic "it did nothing" reply, seen when a spell fails to take.
    (
        RuleId::TargetUnaffected,
        r"^Your target looks unaffected\.$",
    ),
    (
        RuleId::EffectLandedOnTarget,
        r"^(?P<target>.+?)(?P<text>'s eyes glaze over)\.$",
    ),
    // ---- Spellbook ----------------------------------------------------------
    (
        RuleId::SpellMemorized,
        r"^You have finished memorizing (?P<spell>.+?)\.$",
    ),
    (RuleId::SpellForgotten, r"^You forget (?P<spell>.+?)\.$"),
    // "You assume a defensive stance." — the stance you fight in changes how
    // often a creature's swings land, so every melee observation is recorded
    // against the stance it was made in rather than pooled across all of them.
    (
        RuleId::StanceChanged,
        r"^You assume an? (?P<stance>[a-z]+) stance\.$",
    ),
    (
        RuleId::SpellGranted,
        r"^You have been granted the following spell: (?P<spell>.+?)\.$",
    ),
    // ---- Stuns --------------------------------------------------------------
    // Start and end are a matched pair in the log — 845 of each across the
    // reference log — so the two bound a span. Time stunned is time not
    // attacking, which is the one thing a damage meter cannot see any other
    // way.
    (RuleId::Stunned, r"^You are stunned!$"),
    (
        RuleId::StunEnded,
        r"^(?:You are no longer stunned\.|You overcome the stun!)$",
    ),
    (RuleId::StunAvoided, r"^You avoid the stunning blow\.$"),
    // ---- Tasks and achievements ---------------------------------------------
    (
        RuleId::TaskAssigned,
        r"^You have been assigned the task '(?P<task>.+)'\.$",
    ),
    // Missions and other replayable tasks, when the timer starts, and when
    // the game restates it (two spaces after the colon there).
    (
        RuleId::ReplayTimerSet,
        r"^You have received a replay timer for '(?P<task>.+)': (?P<d>\d+)d:(?P<h>\d+)h:(?P<m>\d+)m:(?P<s>\d+)s remaining\.$",
    ),
    (
        RuleId::ReplayTimerLeft,
        r"^'(?P<task>.+)' replay timer: +(?P<d>\d+)d:(?P<h>\d+)h:(?P<m>\d+)m:(?P<s>\d+)s remaining\.$",
    ),
    // No trailing period on this one, unlike almost every other line the
    // client writes.
    (
        RuleId::ItemGranted,
        r"^You have been given: (?P<item>.+?)\.?$",
    ),
    (
        RuleId::TaskUpdated,
        r"^Your task '(?P<task>.+)' has been updated\.$",
    ),
    (
        RuleId::AchievementEarned,
        r"^You have completed achievement: (?P<name>.+?)$",
    ),
    // ---- Tradeskills --------------------------------------------------------
    (
        RuleId::CraftSuccess,
        r"^You have fashioned the items together to create something new: (?P<item>.+?)\.$",
    ),
    (
        RuleId::CraftFailure,
        r"^You lacked the skills to fashion (?P<item>.+?)\.$",
    ),
    // ---- Forage -------------------------------------------------------------
    // "You have scrounged up Pod of Water."
    //
    // No article, on any of the 33 in this log: the client prints the item's
    // name exactly as the database holds it, which is what makes these worth
    // recording against a zone without a cleaning pass first.
    (
        RuleId::ForageSuccess,
        r"^You have scrounged up (?P<item>.+?)\.$",
    ),
    // "You fail to locate any food nearby." — the attempt that found nothing,
    // and the denominator for everything the success line says.
    (
        RuleId::ForageFailure,
        r"^You fail to locate any food nearby\.$",
    ),
    // "Consumed 1 x Fenugreek (leaving 314) from your personal depot."
    (
        RuleId::ComponentConsumed,
        r"^Consumed (?P<qty>\d+) x (?P<item>.+?) \(leaving (?P<left>\d+)\) from your .+?\.$",
    ),
    // "You purchased 20 Water Flask from Lheron Drast for  4 platinum."
    // Two spaces after "for" in every observed line; matched loosely in case
    // that is an accident of the client rather than a guarantee.
    (
        RuleId::ItemPurchased,
        r"^You purchased (?P<qty>\d+) (?P<item>.+?) from (?P<merchant>.+?) for\s+(?P<coin>.+?)\.$",
    ),
    // Clicking an item in a merchant's window makes them quote a price, with
    // no coin changing hands:
    //
    //   Blackeye told you, 'That'll be 7 copper per Muffin.'
    //   a clockwork jeweler told you, 'That'll be 1 platinum 4 silver 9 copper
    //     for the Jeweler's Kit.'
    //
    // Worth as much as a purchase and far cheaper to collect — one click per
    // item instead of buying the shop out. Both wordings give the price of a
    // single item: across 643 pairs seen quoted *and* bought, the quote
    // matched the unit price paid every single time.
    //
    // Two rules rather than one alternation because "per" and "for the" have
    // to be tried in that order. An item whose name begins with "the" would
    // otherwise let the looser pattern win and swallow the word.
    (
        RuleId::MerchantQuotePer,
        r"^(?P<merchant>.+?) told you, 'That'll be (?P<coin>.+?) per (?P<item>.+?)\.'$",
    ),
    (
        RuleId::MerchantQuoteOne,
        r"^(?P<merchant>.+?) told you, 'That'll be (?P<coin>.+?) for the (?P<item>.+?)\.'$",
    ),
    (
        RuleId::RecipeLearned,
        r"^You have learned the recipe (?P<recipe>.+?)!$",
    ),
    // "You have become better at 1H Slashing! (22)"
    (
        RuleId::SkillUp,
        r"^You have become better at (?P<skill>.+?)! \((?P<value>\d+)\)$",
    ),
    // "You miss a note, bringing your Solon's Bewitching Bravura to a close!"
    (
        RuleId::SongFizzle,
        r"^You miss a note, bringing your (?P<spell>.+?) to a close!$",
    ),
    // "Your Herikol's Soothing spell fizzles!" — the named form. The bare
    // "Your spell fizzles" is swept up as system noise further down, which is
    // why this has to come first: a fizzle that names its spell is a cast
    // that cost mana and produced nothing, and worth attributing.
    (RuleId::SpellFizzle, r"^Your (?P<spell>.+?) spell fizzles!$"),
    // ---- Alternate advancement ---------------------------------------------
    // "You have gained 2 ability point(s)!  You now have 5 ability point(s)."
    // "You have gained an ability point!  You now have 6 ability points."
    // Note the doubled space before "You now have".
    (
        RuleId::AbilityPointsGained,
        r"^You have gained (?:(?P<points>\d+) ability point\(s\)|an ability point)!\s+You now have (?P<unspent>\d+) ability point",
    ),
    // The *first* rank of an ability is announced differently from later ranks,
    // and quotes the name:
    // "You have gained the ability "Warriors Endurance" at a cost of 3 ability points."
    // Missing this form hides every rank-1 purchase — 32 of 67 in a real log.
    (
        RuleId::AbilityFirstRank,
        r#"^You have gained the ability "(?P<ability>[^"]+)" at a cost of (?P<cost>\d+) ability points?\.$"#,
    ),
    // "You have improved Symphonic Aura: Enabled 2 at a cost of 0 ability points."
    // Ability names may contain punctuation, so the trailing digits are the rank.
    (
        RuleId::AbilityPointsSpent,
        r"^You have improved (?P<ability>.+?) (?P<rank>\d+) at a cost of (?P<cost>\d+) ability points?\.$",
    ),
    // `/alt list` dumps the ability catalogue for your class combo, one entry
    // per rank:
    //   "Ability #3815: Destructive Cascade"
    //   "Description: ...increases the damage dealt by ... by 125%."
    //   "Cost per Level: 2"
    // The description can spill onto continuation lines carrying no timestamp,
    // so only the first line of it is captured — the rank's cost and identity
    // are what matter, and they are always on their own lines.
    // "Spell set WAR / BRD / DRU loaded."
    // "Spell set WAR / DRU / BRD - Buffs loaded."
    // "Spell set WAR / DRU / ZERK saved."
    // Player-authored set names, so not authoritative — but a character names
    // their spell sets after the classes they actually play, which is far
    // better evidence than inferring a class that casts nothing.
    //
    // Saving counts as much as loading: you save a set at the moment you have
    // finished assembling the build, which is often before it is ever loaded.
    // A new loadout otherwise goes unnoticed until the next zone-in.
    (
        RuleId::SpellSetLoaded,
        r"^Spell set (?P<name>.+?) (?:loaded|saved)\.$",
    ),
    (
        RuleId::AbilityListEntry,
        r"^Ability #(?P<id>\d+): (?P<ability>.+)$",
    ),
    (
        RuleId::AbilityListDescription,
        r"^Description: (?P<text>.*)$",
    ),
    (RuleId::AbilityListCost, r"^Cost per Level: (?P<cost>\d+)$"),
    // "You have gained a level! Welcome to level 42!"
    (
        RuleId::LevelUp,
        r"^You have gained a level!\s*Welcome to level (?P<level>\d+)!$",
    ),
    // "[50 WAR/BRD/SHM] Gorvan (Ogre) <Ember Watch> ZONE: The Plane of Sky (airplane)"
    // "[10 MNK/NEC] Kessil (Iksar)  ZONE: Befallen (befallen)"
    //
    // The only line in the log that states a level and a class loadout
    // together, and for the player's own row it is the game's own answer to
    // both. Everything else has to be inferred: level-up messages name no
    // class, and spell set names are whatever the player typed.
    //
    // Guild and zone are optional — the unguilded have neither the angle
    // brackets nor, in some client versions, the trailing zone.
    //
    // EverQuest writes the class out instead ("[30 Beastlord]"), and past
    // level 50 shows the level title with the class in brackets after it
    // ("[130 Imperator (Warrior)]"). Titles are per class and per rank, so
    // reading "Imperator" as a class would invent one for every rank. The LFG
    // marker sits inside the brackets and is not part of the class. From the
    // eqparser fork (cd8664b).
    (
        RuleId::WhoEntry,
        r"^(?:AFK +)?\[(?P<level>\d+) (?:(?P<classes>[A-Z]{2,3}(?:/[A-Z]{2,3})*)|(?P<title>[A-Za-z' -]+?) \((?P<class>[A-Za-z ]+)\)|(?P<plain>[A-Za-z ]+?))(?: LFG)?\] (?P<name>[A-Za-z`']+) \((?P<race>[^)]+)\)\s*(?:<(?P<guild>[^>]+)>)?\s*(?:ZONE: (?P<zone>.+?))?\s*$",
    ),
    // "Channels: 1=General(399), 2=Necromancer(26), 3=Antonica(33)"
    //
    // Printed on every zone-in: the only class evidence that arrives without
    // the player typing anything. See [`Event::ChannelRoster`].
    (RuleId::ChannelRoster, r"^Channels: (?P<list>\d+=.*)$"),
    // "[ANONYMOUS] Sneaky" — level, class and race withheld, name still
    // given. Still a WhoEntry, because the fact that matters is that this
    // name belongs to a player: the roster exists to keep people out of the
    // bestiary, and somebody hiding their level is exactly as much a person
    // as somebody who is not. Level 0 is "not stated", as it is elsewhere.
    //
    // Two of these in a 151 MB log, and both were lost.
    (
        RuleId::WhoAnonymous,
        r"^(?:AFK +)?\[ANONYMOUS\] (?P<name>[A-Za-z`']+)\s*(?:<(?P<guild>[^>]+)>)?\s*(?:ZONE: (?P<zone>.+?))?\s*$",
    ),
    // ---- Abilities / items --------------------------------------------------
    // "You can use the ability Rampage again in 8 minute(s) 54 seconds."
    (
        RuleId::AbilityCooldown,
        r"^You can use the ability (?P<ability>.+?) again in (?:(?P<h>\d+) hour\(s\) )?(?P<m>\d+) minute\(s\) (?P<s>\d+) seconds?\.$",
    ),
    // "Your Djarn's Amethyst Ring (Exaltation) shimmers briefly."
    //
    // The item must begin with a capital, which is what keeps this off other
    // sentences of the same shape. Guild achievements are written
    // "Your guildmate Joseywales has completed Brewing (100) achievement." and
    // were being read as the item "guildmate Joseywales has completed Brewing"
    // proccing an effect called "100" — harmless while nothing consumed the
    // event, and a row in the proc dashboard the moment something did.
    (
        RuleId::ItemProc,
        r"^Your (?P<item>[A-Z][^()]*?) \((?P<effect>[^)]+)\) .+\.$",
    ),
    // ---- Cosmetic combat feedback ------------------------------------------
    (RuleId::EmoteWince, r"^(?P<actor>.+?) winces\.$"),
    (
        RuleId::EmoteGeneric,
        r"^(?P<actor>.+?) (?P<text>is bound by strands of solid music|begins to chant|begins to choke|staggers|looks sick|has been (?:diseased|poisoned)|is (?:enveloped|engulfed) .+)\.$",
    ),
    // "a personal banker told you, 'Welcome to my bank!'"
    //
    // The catch-all for the "told you" shape, and therefore last of them.
    // Three earlier rules read the same shape for the message inside it — a
    // pet announcing its target, a pet naming its leader, and a merchant
    // quoting a price — and every one of them would be swallowed if this
    // came first. It sits here so that anything still unclaimed is what it
    // looks like: an NPC saying something.
    (
        RuleId::ChatToldYou,
        r"^(?P<src>.+?) told you, '(?P<msg>.*)'$",
    ),
    // ---- Consider and position ---------------------------------------------
    // "A noxious spider - a rare creature - scowls at you, ready to attack
    //  -- looks kind of dangerous. (Lvl: 24)"
    //
    // The name is lazy and the attitude is a fixed alternation, which is what
    // makes the split unambiguous — see [`ATTITUDES`]. The rare marker sits
    // between them and carries its own spaces, so it is optional here rather
    // than a second rule.
    (
        RuleId::Consider,
        r"^(?P<name>.+?)(?P<rare> - a rare creature -)? (?P<attitude>{ATTITUDE}) -- (?P<difficulty>.+?) \(Lvl: *(?P<level>\d+)\)(?: \(Encounter Lock: (?P<lock>[^)]*)\))?\s*$",
    ),
    (
        RuleId::ConsiderArmy,
        r"^This creature would take an army to defeat!\s*$",
    ),
    // "Targeted (Player): Dorrak"  "Targeted (NPC): a greater skeleton"
    // "Targeted (Banker): Dogle Pitt"
    (
        RuleId::Targeted,
        r"^Targeted \((?P<kind>[A-Za-z ]+)\): (?P<name>.+?)\s*$",
    ),
    // "A leaf drake's corpse collapses into a gory heap."
    // "A grove snake's corpse sinks to the ground, its scales dripping with
    //  rivulets of blood."
    //
    // A corpse rotting away, worded differently for every kind of creature —
    // an open set, so it is matched on the shape rather than enumerated. It
    // is not a death: the creature died earlier and this is the corpse going,
    // which is also the moment anything still on it is gone for good.
    (
        RuleId::CorpseDecayed,
        r"^(?P<npc>.+?)[`\u{2019}']s corpse [a-z].*\.$",
    ),
    // "Lord Yelinak has been defeated by a group of hardy adventurers! Please
    //  join us in congratulating Draken along with everyone else who
    //  participated in this achievement!"
    //
    // Must precede nothing in particular — no other rule matches it — but it
    // is worth a rule of its own rather than being left unknown, because the
    // shape is one keystroke away from a death line and somebody will
    // eventually be tempted to widen the death rule far enough to swallow it.
    (
        RuleId::ServerVictory,
        r"^(?P<target>.+?) has been defeated by a group of hardy adventurers! Please join us in congratulating (?P<who>.+?) along with .+$",
    ),
    (
        RuleId::Location,
        r"^Your Location is (?P<x>-?[\d.]+), (?P<y>-?[\d.]+), (?P<z>-?[\d.]+)\s*$",
    ),
    // ---- Client/system feedback --------------------------------------------
    (RuleId::SystemAutoAttack, r"^Auto attack is (?:on|off)\.$"),
    (
        RuleId::SystemMessage,
        r"^(?:You cannot see your target|Your target is too far away, get closer|You already have your target's attention|You must first select a target for this spell|You must first click on the being you wish to attack|You can't cast spells while stunned|Your attempt to disarm failed|You can't use that command right now\.\.\.|You regain your concentration and continue your casting|Your spell fizzles|Insufficient Mana to cast this spell|You cannot use this ability right now|LOADING, PLEASE WAIT\.\.\.|Making all existing corpses visible|It will take (?:you )?about \d+ (?:more )?seconds to prepare your camp|You abandon your preparations to camp)[.!]?$",
    ),
    // Client chatter with nothing in it.
    //
    // Swept up rather than left unknown so the unknown count keeps meaning
    // "a line the parser should have understood". Every one of these was read
    // off a real log; the list grows by reading, not by guessing, which is why
    // it is spelled out rather than reduced to a loose pattern that would
    // quietly swallow the next line worth having.
    (
        RuleId::SystemMessage,
        r"^(?:Taking a screenshot\.\.\.|Reading UI data from UIFiles\\[A-Za-z0-9_]+ directory\.\.\.|Outputfile Complete: .+|You are not currently assigned to an adventure|You no longer have a target|Right click on the NPC to consider it|Right click on yourself to bring up your own inspect window\..*|Logging to '[^']*' is now \*(?:ON|OFF)\*|Players in EverQuest(?: Legends)?:|-{5,}|There (?:is|are) \d+ players? in EverQuest(?: Legends)?|You are (?:now|no longer) roleplaying|You are (?:now|no longer) A\.F\.K\. \(Away From Keyboard\)|That is not a valid command\.  Please use /help|Attempting to auto-grant AAs\.\.\.|You have \d+ overflow items available\. Type /itemoverflow to view them|You cannot perform that action right now\. Please try again in a moment|You are encumbered|You are too far away from .+? to trade|You have enabled the spell auto-grant\..*|You already have scribed the Spell: .+? in your book|GUILD MOTD: .*|This land is saturated with unstable magic, .*|Channel .+? was too full to join|This item (?:is in your bank|does not have a stat buff))[.!]?$",
    ),
];

/// Compiled rule set: the dispatch [`RegexSet`] plus the individual regexes.
struct Compiled {
    set: RegexSet,
    regexes: Vec<Regex>,
    ids: Vec<RuleId>,
}

static COMPILED: LazyLock<Compiled> = LazyLock::new(|| {
    let verbs = melee_verb_alternation();
    let pats: Vec<String> = RULES
        .iter()
        .map(|(_, p)| p.replace("{VERB}", &verbs).replace("{ATTITUDE}", ATTITUDES))
        .collect();
    Compiled {
        // The set's lazy DFA outgrows regex's default 2 MiB cache: with the
        // rule table as it stands it is rebuilt over and over, and parsing
        // the 4.7M-line Legends test log took 22.7 s. At 8 MiB it takes 7.7 s
        // for 7 MiB more peak memory; 16 MiB buys only another 0.4 s.
        // Measured 2026-11-12 with norrlog-coverage.
        set: regex::RegexSetBuilder::new(&pats)
            .dfa_size_limit(8 << 20)
            .build()
            .expect("rule patterns must compile"),
        regexes: pats
            .iter()
            .map(|p| Regex::new(p).expect("rule patterns must compile"))
            .collect(),
        ids: RULES.iter().map(|(id, _)| *id).collect(),
    }
});

/// Verbs that appear in melee lines. Without this constraint the generic
/// third-person rule would match any sentence shaped
/// "<x> <word> <y> for <n> points of damage."
const MELEE_VERBS: &[&str] = &[
    "hit",
    "hits",
    "slash",
    "slashes",
    "kick",
    "kicks",
    "bash",
    "bashes",
    "cleave",
    "cleaves",
    "crush",
    "crushes",
    "pierce",
    "pierces",
    "punch",
    "punches",
    "bite",
    "bites",
    "claw",
    "claws",
    "slice",
    "slices",
    "sting",
    "stings",
    "maul",
    "mauls",
    "gore",
    "gores",
    "smash",
    "smashes",
    "rend",
    "rends",
    "burn",
    "burns",
    "shoot",
    "shoots",
    "strike",
    "strikes",
    "backstab",
    "backstabs",
    "frenzy",
    "frenzies",
    "slam",
    "slams",
    "tail rake",
    "tail rakes",
];

/// Fold the inflected avoidance verbs onto a single lowercase stem so
/// "blocks"/"block" and "parries"/"parry" aggregate together.
fn normalise_avoidance(raw: &str) -> String {
    match raw.to_lowercase().as_str() {
        "blocks" | "block" => "block",
        "parries" | "parry" => "parry",
        "dodges" | "dodge" => "dodge",
        "ripostes" | "riposte" => "riposte",
        other => return other.to_string(),
    }
    .to_string()
}

/// Build the `(?:a|b|c)` alternation, longest first. The regex crate uses
/// leftmost-first alternation semantics, so ordering by descending length keeps
/// "slashes" from being matched as "slash" with a stray "es" left over.
fn melee_verb_alternation() -> String {
    let mut v: Vec<&str> = MELEE_VERBS.to_vec();
    v.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    format!("(?:{})", v.join("|"))
}

/// Parses raw log lines. Holds the logging character's name so `You` can be
/// resolved for display, and so self-referential lines are attributed correctly.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Parser {
    player: String,
}

impl Parser {
    pub fn new(player: impl Into<String>) -> Self {
        Parser {
            player: player.into(),
        }
    }

    /// Infer the character name from an EverQuest log filename, which follows
    /// the convention `eqlog_<Character>_<server>.txt`.
    pub fn player_from_filename(path: &str) -> Option<String> {
        Self::identity_from_filename(path).map(|(name, _)| name)
    }

    /// The character and server a log belongs to.
    ///
    /// The client names its logs `eqlog_<Character>_<server>.txt`, which is
    /// the only place either appears — nothing inside the file states which
    /// server it came from. History is keyed on both, so an alt or a second
    /// server does not silently merge into the same records.
    pub fn identity_from_filename(path: &str) -> Option<(String, String)> {
        let base = path.rsplit(['/', '\\']).next()?;
        let rest = base.strip_prefix("eqlog_")?;
        let rest = rest.strip_suffix(".txt").unwrap_or(rest);
        let (name, server) = rest.split_once('_')?;
        if name.is_empty() {
            return None;
        }
        Some((
            name.to_string(),
            Self::server_without_rotation(server).to_string(),
        ))
    }

    /// A server name with a log rotation's date taken off.
    ///
    /// A rotated copy keeps the client's name and gains a date --
    /// `eqlog_Faul_rivervale-260808.txt` -- and reading the server straight
    /// off it put `rivervale-260808`, `rivervale-260831` and `rivervale-260908`
    /// on eqldb's server list as three servers. No EverQuest server name ends
    /// in `-` and digits, so the suffix is the rotation's and not the
    /// server's.
    pub fn server_without_rotation(server: &str) -> &str {
        match server.rsplit_once('-') {
            Some((base, date))
                if !base.is_empty()
                    && !date.is_empty()
                    && date.bytes().all(|b| b.is_ascii_digit()) =>
            {
                base
            }
            _ => server,
        }
    }

    pub fn player(&self) -> &str {
        &self.player
    }

    /// Build an actor, folding the logging character's own name onto
    /// [`Actor::You`].
    ///
    /// The client mixes both forms freely — "You healed Tharn", "Tharn goes into
    /// a berserker frenzy" — and treating them as different actors would split
    /// one character's stats across two rows, halving self-healing and hiding
    /// damage taken.
    fn actor(&self, raw: &str) -> Actor {
        let a = Actor::parse(raw);
        match &a {
            Actor::Named(n) if n.eq_ignore_ascii_case(&self.player) => Actor::You,
            _ => a,
        }
    }

    /// Parse one full log line, including the bracketed timestamp.
    ///
    /// Returns `None` only when the line has no parseable timestamp (blank
    /// lines and the occasional un-timestamped banner the client writes).
    pub fn parse_line(&self, line: &str) -> Option<LogEntry> {
        let (timestamp, body) = split_timestamp(line)?;
        Some(LogEntry {
            timestamp,
            event: self.parse_body(body),
            raw: line.to_string(),
        })
    }

    /// Classify the message portion of a line (timestamp already stripped).
    pub fn parse_body(&self, body: &str) -> Event {
        for idx in COMPILED.set.matches(body).into_iter() {
            let Some(caps) = COMPILED.regexes[idx].captures(body) else {
                continue;
            };
            let g = |n: &str| caps.name(n).map(|m| m.as_str());
            // Numbers. A capture the rule leaves out is 0; one that is there
            // but is not a number up to MAX_AMOUNT marks the whole match bad,
            // and a bad match is dropped below, as though the rule had not
            // matched: the line falls to the next rule and in the end to
            // `Unknown`, never into a tracker as a wrong 0 or a wrapped value.
            let bad = std::cell::Cell::new(false);
            let num = |n: &str| match g(n) {
                None => 0,
                Some(s) => match s.trim().parse::<u64>() {
                    Ok(v) if v <= MAX_AMOUNT => v,
                    _ => {
                        bad.set(true);
                        0
                    }
                },
            };
            let num32 = |n: &str| {
                u32::try_from(num(n)).unwrap_or_else(|_| {
                    bad.set(true);
                    0
                })
            };
            // Seconds from `(capture, seconds per unit)` parts, checked.
            let secs = |parts: &[(&str, u64)]| {
                parts
                    .iter()
                    .try_fold(0u64, |acc, &(n, unit)| {
                        num(n).checked_mul(unit).and_then(|v| acc.checked_add(v))
                    })
                    .unwrap_or_else(|| {
                        bad.set(true);
                        0
                    })
            };

            let ev = match COMPILED.ids[idx] {
                RuleId::SpellDamage => Event::Damage {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::DirectSpell,
                    ability: g("spell").map(str::to_string),
                    damage_type: g("dtype").map(str::to_string),
                    flags: Flags::parse(g("flags")),
                },
                RuleId::DotTickYours => Event::Damage {
                    source: Actor::You,
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::DamageOverTime,
                    ability: g("spell").map(str::to_string),
                    damage_type: None,
                    flags: Flags::parse(g("flags")),
                },
                RuleId::DotTickOther => Event::Damage {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::DamageOverTime,
                    ability: g("spell").map(str::to_string),
                    damage_type: None,
                    flags: Flags::parse(g("flags")),
                },
                // Nobody is named, and unlike `NonMeleeGeneric` there is no
                // arguing the damage back to you: the same sentence covers your
                // dots, a group member's, and a mob's dot ticking on your ally.
                // Checked rather than assumed — of the 35 distinct spells in
                // this form in the main log, 6 are ever seen as "from your", so
                // crediting you would be wrong most of the time. It goes down
                // as damage nobody can be shown to have dealt, which keeps it
                // in the encounter and out of anyone's output.
                RuleId::DotTickUnattributed => Event::Damage {
                    source: Actor::Named(UNSEEN_ATTACKER.to_string()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::DamageOverTime,
                    ability: g("spell").map(str::to_string),
                    damage_type: None,
                    flags: Flags::parse(g("flags")),
                },
                RuleId::DamageShieldYours => Event::Damage {
                    source: Actor::You,
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::DamageShield,
                    ability: g("medium").map(str::to_string),
                    damage_type: Some("non-melee".into()),
                    flags: Flags::default(),
                },
                RuleId::DamageShieldOther => Event::Damage {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::DamageShield,
                    ability: g("medium").map(str::to_string),
                    damage_type: Some("non-melee".into()),
                    flags: Flags::default(),
                },
                RuleId::NonMeleeGeneric => {
                    let target = self.actor(g("tgt").unwrap_or_default());
                    Event::Damage {
                        // The line names nobody. When a creature took the
                        // damage it was almost certainly yours — that is what
                        // this line is, a nuke of yours the client did not name.
                        // When *you* took it, that reasoning inverts: you did
                        // not hit yourself, and saying you did would add the
                        // damage to your own output and list you among your own
                        // attackers. There is nothing in the log to name the
                        // real one, so it is named as unknown instead.
                        source: if target.is_you() {
                            Actor::Named(UNSEEN_ATTACKER.to_string())
                        } else {
                            Actor::You
                        },
                        target,
                        amount: num("amt"),
                        kind: DamageKind::DirectSpell,
                        ability: None,
                        damage_type: Some("non-melee".into()),
                        flags: Flags::default(),
                    }
                }
                RuleId::MeleeYou => Event::Damage {
                    source: Actor::You,
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::Melee,
                    ability: g("verb").map(str::to_string),
                    damage_type: None,
                    flags: Flags::parse(g("flags")),
                },
                RuleId::MeleeOther => Event::Damage {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    kind: DamageKind::Melee,
                    ability: g("verb").map(str::to_string),
                    damage_type: None,
                    flags: Flags::parse(g("flags")),
                },
                RuleId::MissYou => Event::Miss {
                    source: Actor::You,
                    target: self.actor(g("tgt").unwrap_or_default()),
                    ability: g("verb").map(str::to_string),
                    flags: Flags::parse(g("flags")),
                },
                RuleId::MissOther => Event::Miss {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    ability: g("verb").map(str::to_string),
                    flags: Flags::parse(g("flags")),
                },
                RuleId::AbsorbBlow | RuleId::AbsorbThorns => Event::Absorbed {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                },
                RuleId::HealSelf => {
                    let src = self.actor(g("src").unwrap_or_default());
                    Event::Heal {
                        target: src.clone(),
                        source: src,
                        amount: num("amt"),
                        attempted: g("full").and_then(|s| s.parse().ok()),
                        spell: g("spell").map(str::to_string),
                        over_time: g("hot").is_some(),
                        flags: Flags::parse(g("flags")),
                    }
                }
                RuleId::HealOther => Event::Heal {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    amount: num("amt"),
                    attempted: g("full").and_then(|s| s.parse().ok()),
                    spell: g("spell").map(str::to_string),
                    over_time: g("hot").is_some(),
                    flags: Flags::parse(g("flags")),
                },
                RuleId::SlainByYou => Event::Death {
                    victim: self.actor(g("victim").unwrap_or_default()),
                    killer: Some(Actor::You),
                },
                RuleId::SlainByOther => Event::Death {
                    victim: self.actor(g("victim").unwrap_or_default()),
                    killer: Some(self.actor(g("killer").unwrap_or_default())),
                },
                RuleId::YouWereSlain => Event::Death {
                    victim: Actor::You,
                    killer: Some(self.actor(g("killer").unwrap_or_default())),
                },
                RuleId::LootLeft => Event::LootLeft {
                    item: g("item").unwrap_or_default().to_string(),
                    quantity: g("qty").and_then(|q| q.trim().parse().ok()).unwrap_or(1),
                    source: g("corpse").map(|c| self.actor(c)),
                },
                RuleId::LootMarked | RuleId::LootPlain => Event::Loot {
                    item: g("item").unwrap_or_default().to_string(),
                    quantity: g("qty").and_then(|q| q.trim().parse().ok()).unwrap_or(1),
                    source: g("corpse").map(|c| self.actor(c)),
                    disposition: LootDisposition::Kept,
                },
                RuleId::LootSold => Event::Loot {
                    item: g("item").unwrap_or_default().to_string(),
                    quantity: g("qty").and_then(|q| q.trim().parse().ok()).unwrap_or(1),
                    source: g("corpse").map(|c| self.actor(c)),
                    disposition: LootDisposition::Sold(Coin::parse(g("coin").unwrap_or_default())),
                },
                RuleId::LootStored => Event::Loot {
                    item: g("item").unwrap_or_default().to_string(),
                    quantity: g("qty").and_then(|q| q.trim().parse().ok()).unwrap_or(1),
                    source: g("corpse").map(|c| self.actor(c)),
                    disposition: LootDisposition::Stored {
                        destination: g("dest").unwrap_or_default().to_string(),
                    },
                },
                RuleId::LootTransmute => Event::Loot {
                    item: g("item").unwrap_or_default().to_string(),
                    quantity: g("qty").and_then(|q| q.trim().parse().ok()).unwrap_or(1),
                    source: g("corpse").map(|c| self.actor(c)),
                    disposition: LootDisposition::Transmuted {
                        into: g("into").unwrap_or_default().to_string(),
                    },
                },
                RuleId::CoinFromCorpse | RuleId::CoinSplit => Event::CoinLoot {
                    coin: Coin::parse(g("coin").unwrap_or_default()),
                },
                RuleId::MerchantSale => Event::MerchantSale {
                    coin: Coin::parse(g("coin").unwrap_or_default()),
                    item: g("item").unwrap_or_default().to_string(),
                },
                RuleId::ZoneEntered => Event::ZoneChange {
                    zone: g("zone").unwrap_or_default().to_string(),
                },
                RuleId::CastStartYou => Event::CastStart {
                    source: Actor::You,
                    spell: g("spell").unwrap_or_default().to_string(),
                    singing: false,
                },
                RuleId::SingStartYou => Event::CastStart {
                    source: Actor::You,
                    spell: g("spell").unwrap_or_default().to_string(),
                    singing: true,
                },
                RuleId::CastStartOther => Event::CastStart {
                    source: self.actor(g("src").unwrap_or_default()),
                    spell: g("spell").unwrap_or_default().to_string(),
                    singing: body.contains(" begins singing "),
                },
                RuleId::MelodyInterrupted | RuleId::SpellInterrupted => {
                    Event::CastInterrupted { source: Actor::You }
                }
                RuleId::Experience => Event::Experience {
                    percent: g("pct").and_then(|s| s.parse().ok()).unwrap_or(0.0),
                    bonus: g("bonus").is_some(),
                },
                RuleId::Consider => Event::Consider {
                    name: g("name").unwrap_or_default().trim().to_string(),
                    level: num32("level"),
                    rare: g("rare").is_some(),
                    attitude: g("attitude").unwrap_or_default().to_string(),
                    difficulty: g("difficulty").unwrap_or_default().trim().to_string(),
                },
                RuleId::ConsiderArmy => Event::ConsiderArmy,
                RuleId::CorpseDecayed => Event::CorpseDecayed {
                    npc: self.actor(g("npc").unwrap_or_default()),
                },
                RuleId::Targeted => Event::Targeted {
                    name: self.actor(g("name").unwrap_or_default()),
                    kind: g("kind").unwrap_or_default().to_string(),
                },
                RuleId::ServerVictory => Event::ServerVictory {
                    target: g("target").unwrap_or_default().to_string(),
                    credited: g("who").unwrap_or_default().to_string(),
                },
                RuleId::Location => Event::Location {
                    x: g("x").and_then(|s| s.parse().ok()).unwrap_or(0.0),
                    y: g("y").and_then(|s| s.parse().ok()).unwrap_or(0.0),
                    z: g("z").and_then(|s| s.parse().ok()).unwrap_or(0.0),
                },
                RuleId::FactionAdjusted => Event::Faction {
                    faction: g("faction").unwrap_or_default().to_string(),
                    adjustment: g("adj").and_then(|s| s.parse().ok()),
                },
                RuleId::FactionCapped => Event::Faction {
                    faction: g("faction").unwrap_or_default().to_string(),
                    adjustment: None,
                },
                RuleId::ChatChannel => Event::Chat {
                    speaker: self.actor(g("src").unwrap_or_default()),
                    channel: g("chan").unwrap_or_default().to_string(),
                    message: g("msg").unwrap_or_default().to_string(),
                },
                RuleId::ChatTellYou => Event::Tell {
                    from: self.actor(g("src").unwrap_or_default()),
                    to: Actor::You,
                    message: g("msg").unwrap_or_default().to_string(),
                },
                // "told you" is the client voicing an NPC or a pet; a
                // player's tell is "tells you". Read as a tell, the lines no
                // earlier rule claims put 5,274 NPC remarks into the Tells
                // tab on one Legends log. Chat on a channel of its own, which
                // quest and NPC tracking (say only) leave alone. The eqparser
                // fork has it as a tell.
                RuleId::ChatToldYou => Event::Chat {
                    speaker: self.actor(g("src").unwrap_or_default()),
                    channel: "told you".to_string(),
                    message: g("msg").unwrap_or_default().to_string(),
                },
                RuleId::ChatTellByYou => Event::Tell {
                    from: Actor::You,
                    to: self.actor(g("tgt").unwrap_or_default()),
                    message: g("msg").unwrap_or_default().to_string(),
                },
                RuleId::ChatSays => Event::Chat {
                    speaker: self.actor(g("src").unwrap_or_default()),
                    channel: g("verb").unwrap_or("says").to_string(),
                    message: g("msg").unwrap_or_default().to_string(),
                },
                RuleId::GroupJoined => Event::GroupChange {
                    who: self.actor(g("who").unwrap_or_default()),
                    joined: true,
                },
                RuleId::GroupLeft => Event::GroupChange {
                    who: self.actor(g("who").unwrap_or_default()),
                    joined: false,
                },
                RuleId::Activated => Event::Activated {
                    source: self.actor(g("who").unwrap_or_default()),
                    ability: g("ability").unwrap_or_default().to_string(),
                },
                RuleId::YouActivated => Event::Activated {
                    source: Actor::You,
                    ability: g("ability").unwrap_or_default().to_string(),
                },
                RuleId::OthersLooted => Event::OthersLooted {
                    looter: self.actor(g("who").unwrap_or_default()),
                    item: g("item").unwrap_or_default().to_string(),
                },
                RuleId::WhoAnonymous => Event::WhoEntry {
                    level: 0,
                    classes: String::new(),
                    title: String::new(),
                    name: g("name").unwrap_or_default().to_string(),
                    race: String::new(),
                    guild: g("guild").unwrap_or_default().to_string(),
                    zone: g("zone").unwrap_or_default().to_string(),
                },
                RuleId::WhoEntry => Event::WhoEntry {
                    level: num32("level"),
                    // Legends' abbreviations, else EverQuest's class: inside
                    // the brackets after a title past 50, the whole of it below.
                    classes: g("classes")
                        .or_else(|| g("class"))
                        .or_else(|| g("plain"))
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                    title: g("title").unwrap_or_default().trim().to_string(),
                    name: g("name").unwrap_or_default().to_string(),
                    race: g("race").unwrap_or_default().to_string(),
                    guild: g("guild").unwrap_or_default().to_string(),
                    zone: g("zone").unwrap_or_default().trim().to_string(),
                },
                RuleId::LevelUp => Event::LevelUp {
                    level: num32("level"),
                },
                RuleId::ChannelRoster => Event::ChannelRoster {
                    channels: g("list")
                        .unwrap_or_default()
                        .split(',')
                        .filter_map(|c| {
                            // "2=Necromancer(26)": drop the slot number and
                            // the occupant count, keep the name.
                            let (_, rest) = c.trim().split_once('=')?;
                            let name = rest.split('(').next()?.trim();
                            (!name.is_empty()).then(|| name.to_string())
                        })
                        .collect(),
                },
                RuleId::AbilityPointsGained => Event::AbilityPointsGained {
                    // The "an ability point" wording carries no number.
                    points: if g("points").is_some() {
                        num32("points")
                    } else {
                        1
                    },
                    unspent: num32("unspent"),
                },
                RuleId::AbilityFirstRank => Event::AbilityPointsSpent {
                    ability: g("ability").unwrap_or_default().to_string(),
                    rank: 1,
                    cost: num32("cost"),
                },
                RuleId::AbilityPointsSpent => Event::AbilityPointsSpent {
                    ability: g("ability").unwrap_or_default().to_string(),
                    rank: num32("rank"),
                    cost: num32("cost"),
                },
                RuleId::SpellSetLoaded => Event::SpellSetLoaded {
                    name: g("name").unwrap_or_default().to_string(),
                },
                RuleId::AbilityListEntry => Event::AbilityListEntry {
                    id: num32("id"),
                    ability: g("ability").unwrap_or_default().to_string(),
                },
                RuleId::AbilityListDescription => Event::AbilityListDescription {
                    text: g("text").unwrap_or_default().to_string(),
                },
                RuleId::AbilityListCost => Event::AbilityListCost {
                    cost: num32("cost"),
                },
                RuleId::Avoided => Event::Avoided {
                    source: self.actor(g("src").unwrap_or_default()),
                    target: self.actor(g("tgt").unwrap_or_default()),
                    how: normalise_avoidance(g("how").unwrap_or_default()),
                    flags: Flags::parse(g("flags")),
                },
                RuleId::AvoidedByYou => Event::Avoided {
                    source: Actor::You,
                    target: self.actor(g("tgt").unwrap_or_default()),
                    how: normalise_avoidance(g("how").unwrap_or_default()),
                    flags: Flags::parse(g("flags")),
                },
                RuleId::ResistedYours => Event::Resisted {
                    target: self.actor(g("tgt").unwrap_or_default()),
                    spell: g("spell").unwrap_or_default().to_string(),
                },
                RuleId::ResistedGeneric => Event::Resisted {
                    target: Actor::Named("your target".into()),
                    spell: g("spell").unwrap_or_default().to_string(),
                },
                RuleId::ResistedOthers => Event::ResistedOther {
                    target: self.actor(g("tgt").unwrap_or_default()),
                    caster: self.actor(g("src").unwrap_or_default()),
                    spell: g("spell").unwrap_or_default().to_string(),
                },
                RuleId::ResistedByYou => Event::Resisted {
                    target: Actor::You,
                    spell: g("spell").unwrap_or_default().to_string(),
                },
                RuleId::SkillUp => Event::SkillUp {
                    skill: g("skill").unwrap_or_default().to_string(),
                    value: num32("value"),
                },
                RuleId::Stunned => Event::Stunned,
                RuleId::StunEnded => Event::StunEnded,
                RuleId::StunAvoided => Event::StunAvoided,
                RuleId::TaskAssigned => Event::TaskAssigned {
                    task: g("task").unwrap_or_default().to_string(),
                },
                RuleId::ReplayTimerSet | RuleId::ReplayTimerLeft => Event::ReplayTimer {
                    task: g("task").unwrap_or_default().to_string(),
                    remaining: i64::try_from(secs(&[
                        ("d", 86_400),
                        ("h", 3_600),
                        ("m", 60),
                        ("s", 1),
                    ]))
                    .unwrap_or_else(|_| {
                        bad.set(true);
                        0
                    }),
                    set: COMPILED.ids[idx] == RuleId::ReplayTimerSet,
                },
                RuleId::ItemGranted => Event::ItemGranted {
                    item: g("item").unwrap_or_default().trim().to_string(),
                },
                RuleId::TaskUpdated => Event::TaskUpdated {
                    task: g("task").unwrap_or_default().to_string(),
                },
                RuleId::AchievementEarned => Event::AchievementEarned {
                    name: g("name").unwrap_or_default().trim().to_string(),
                },
                RuleId::CraftSuccess => Event::Craft {
                    item: g("item").unwrap_or_default().to_string(),
                    success: true,
                },
                RuleId::CraftFailure => Event::Craft {
                    item: g("item").unwrap_or_default().to_string(),
                    success: false,
                },
                RuleId::ForageSuccess => Event::Forage {
                    item: Some(g("item").unwrap_or_default().trim().to_string()),
                },
                RuleId::ForageFailure => Event::Forage { item: None },
                RuleId::ComponentConsumed => Event::ComponentConsumed {
                    item: g("item").unwrap_or_default().to_string(),
                    quantity: num("qty"),
                    remaining: num("left"),
                },
                RuleId::MerchantQuotePer | RuleId::MerchantQuoteOne => Event::ItemQuoted {
                    item: g("item").unwrap_or_default().to_string(),
                    merchant: g("merchant").unwrap_or_default().to_string(),
                    coin: Coin::parse(g("coin").unwrap_or_default()),
                },
                RuleId::ItemPurchased => Event::ItemPurchased {
                    item: g("item").unwrap_or_default().to_string(),
                    quantity: num("qty"),
                    merchant: g("merchant").unwrap_or_default().to_string(),
                    coin: Coin::parse(g("coin").unwrap_or_default()),
                },
                RuleId::RecipeLearned => Event::RecipeLearned {
                    recipe: g("recipe").unwrap_or_default().to_string(),
                },
                RuleId::SongFizzle | RuleId::SpellFizzle | RuleId::SpellInterruptedNamed => {
                    Event::CastInterrupted { source: Actor::You }
                }
                RuleId::SpellInterruptedOther => Event::CastInterrupted {
                    source: self.actor(g("src").unwrap_or_default()),
                },
                // Resuming is the opposite of interrupting, and the model has
                // no word for it. Reported as a start of the same cast, which
                // is what it is: the creature is casting again from here.
                RuleId::CastResumedOther => Event::CastStart {
                    source: self.actor(g("src").unwrap_or_default()),
                    spell: String::new(),
                    singing: false,
                },
                RuleId::SpellMemorized => Event::SpellbookChange {
                    spell: g("spell").unwrap_or_default().to_string(),
                    change: SpellbookChangeKind::Memorized,
                },
                RuleId::StanceChanged => Event::StanceChanged {
                    stance: g("stance").unwrap_or_default().to_string(),
                },
                RuleId::SpellForgotten => Event::SpellbookChange {
                    spell: g("spell").unwrap_or_default().to_string(),
                    change: SpellbookChangeKind::Forgotten,
                },
                RuleId::SpellGranted => Event::SpellbookChange {
                    spell: g("spell").unwrap_or_default().to_string(),
                    change: SpellbookChangeKind::Granted,
                },
                RuleId::PetAttack => Event::PetAttack {
                    pet: self.actor(g("pet").unwrap_or_default()),
                    target: self.actor(g("target").unwrap_or_default()),
                },
                RuleId::PetLeader => Event::PetLeader {
                    pet: self.actor(g("pet").unwrap_or_default()),
                    leader: self.actor(g("leader").unwrap_or_default()),
                },
                RuleId::LoggedOn => Event::LoggedOn,
                RuleId::TradeOffer => Event::TradeOffer {
                    quantity: num("qty"),
                    item: g("item").unwrap_or_default().to_string(),
                    npc: g("npc").unwrap_or_default().to_string(),
                },
                RuleId::TradeComplete => Event::TradeComplete {
                    npc: g("npc").unwrap_or_default().to_string(),
                },
                RuleId::SkillTrained => Event::SkillTrained {
                    trainer: g("trainer").unwrap_or_default().to_string(),
                    skill: g("skill").unwrap_or_default().to_string(),
                },
                RuleId::CharmImmune => Event::CharmImmune,
                RuleId::TargetUnaffected => Event::TargetUnaffected,
                RuleId::EffectLandedOnTarget => Event::EffectLandedOnTarget {
                    target: self.actor(g("target").unwrap_or_default()),
                    text: format!("{}.", g("text").unwrap_or_default()),
                },
                RuleId::EffectWoreOffTarget => Event::EffectWoreOffTarget {
                    spell: g("spell").unwrap_or_default().to_string(),
                    target: self.actor(g("target").unwrap_or_default()),
                },
                RuleId::PetEffectWoreOff => Event::EffectWoreOffTarget {
                    spell: g("spell").unwrap_or_default().to_string(),
                    target: Actor::Named("your pet".into()),
                },
                RuleId::AbilityCooldown => Event::AbilityCooldown {
                    ability: g("ability").unwrap_or_default().to_string(),
                    remaining: secs(&[("h", 3_600), ("m", 60), ("s", 1)]),
                },
                RuleId::ItemProc => Event::ItemProc {
                    item: g("item").unwrap_or_default().to_string(),
                    effect: g("effect").unwrap_or_default().to_string(),
                },
                RuleId::EmoteWince => Event::Emote {
                    actor: self.actor(g("actor").unwrap_or_default()),
                    text: "winces".to_string(),
                },
                RuleId::EmoteGeneric => Event::Emote {
                    actor: self.actor(g("actor").unwrap_or_default()),
                    text: g("text").unwrap_or_default().to_string(),
                },
                RuleId::ZoneRuleNotice | RuleId::SystemAutoAttack | RuleId::SystemMessage => {
                    Event::System {
                        text: body.to_string(),
                    }
                }
            };
            if bad.get() {
                continue;
            }
            return ev;
        }
        Event::Unknown
    }
}

/// The largest number a line may carry: 2^40, about 1.1 trillion.
///
/// It is the overflow policy for every total built from parsed amounts.
/// Live raid mechanics really do hit for over five billion (Assassination
/// of Zek, 5,309,999,698), so u32 is too small; with every amount at most
/// 2^40, a u64 total cannot overflow before 2^24 (16.7 million) maximal
/// amounts have been added into the same one. A larger number in a line
/// is taken as a corrupt line, not a hit.
pub const MAX_AMOUNT: u64 = 1 << 40;

/// Split `[Tue Jul 28 14:54:10 2026] message` into a unix timestamp and the
/// message body.
///
/// EverQuest timestamps carry no timezone. Rather than guess one, we interpret
/// them as UTC. Every downstream use is a difference or an ordering, both of
/// which are unaffected, and it keeps ingestion immune to DST discontinuities.
///
/// # The one rule this imposes
///
/// The result is not a real instant. It is the client's wall clock read as
/// though it were UTC, so it sits a whole timezone offset away from
/// `SystemTime::now()`. Comparing the two directly is wrong by hours and looks
/// plausible, which is the dangerous combination: every finished fight reads
/// as still running, every lockout as freshly reset.
///
/// Two bridges exist and one of them must be used:
///
/// * `Engine::now()` — wall clock carried into this domain by a calibrated
///   offset, which is also what makes timers keep counting during a lull.
/// * `nowLog()` in the renderer — the same conversion, using the browser's
///   timezone offset.
///
/// Formatting follows the same rule: the window prints these with
/// `toISOString()`, so what is on screen is the clock the player was looking
/// at when the line was written.
pub fn split_timestamp(line: &str) -> Option<(i64, &str)> {
    let rest = line.strip_prefix('[')?;
    let close = rest.find(']')?;
    let (ts, after) = rest.split_at(close);
    let body = after[1..].trim_start();
    Some((parse_eq_timestamp(ts)?, body))
}

/// Parse the fixed `Ddd Mmm DD HH:MM:SS YYYY` timestamp form.
fn parse_eq_timestamp(ts: &str) -> Option<i64> {
    // "Tue Jul 28 14:54:10 2026" — day-of-month may be space padded.
    let mut it = ts.split_whitespace();
    let _weekday = it.next()?;
    let month = month_from_abbrev(it.next()?)?;
    let day: i64 = it.next()?.parse().ok()?;
    let time = it.next()?;
    let year: i64 = it.next()?.parse().ok()?;

    let mut tp = time.split(':');
    let h: i64 = tp.next()?.parse().ok()?;
    let m: i64 = tp.next()?.parse().ok()?;
    let s: i64 = tp.next()?.parse().ok()?;
    if tp.next().is_some() {
        return None;
    }
    // A date that does not exist, or a clock past 23:59:59, is not a
    // timestamp: the line is treated as having none, like a banner.
    if !(1..=9999).contains(&year)
        || !(1..=days_in_month(year, month)).contains(&day)
        || !(0..24).contains(&h)
        || !(0..60).contains(&m)
        || !(0..60).contains(&s)
    {
        return None;
    }

    Some(days_from_civil(year, month, day) * 86_400 + h * 3_600 + m * 60 + s)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn month_from_abbrev(m: &str) -> Option<i64> {
    Some(match m {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    })
}

/// Howard Hinnant's `days_from_civil`: days since 1970-01-01 for a proleptic
/// Gregorian date. Cheap and branch-light, which matters at ~600k lines.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod consider_tests;

#[cfg(test)]
mod zone_notice_tests;

/// `/who` and the channel roster in both games' wordings. Live EverQuest's are
/// from the eqparser fork (cd8664b, a2d76c4).
#[cfg(test)]
mod who_tests;
