//! Chat, tells, pet leader lines, targeting and considering.

use super::*;

/// The live client appends who holds the encounter. The consider is the
/// same consider, and the level still has to come out of it.
#[test]
fn an_encounter_lock_does_not_hide_the_consider() {
    match p().parse_body(
        "A large heartsting scorpion scowls at you, ready to attack -- \
         You could probably win this fight. (Lvl: 17) (Encounter Lock: Tharn)",
    ) {
        Event::Consider { name, level, .. } => {
            assert_eq!(name, "A large heartsting scorpion");
            assert_eq!(level, 17);
        }
        other => panic!("expected a consider, got {other:?}"),
    }
}

/// The only line that says outright whether a name is a person. The kind
/// is carried verbatim because the client writes more than two of them.
#[test]
fn targeting_says_what_kind_of_thing_it_is() {
    match p().parse_body("Targeted (Player): Dorrak") {
        Event::Targeted { name, kind } => {
            assert_eq!(name, Actor::Named("Dorrak".into()));
            assert_eq!(kind, "Player");
        }
        other => panic!("expected a target, got {other:?}"),
    }
    match p().parse_body("Targeted (Banker): Dogle Pitt") {
        Event::Targeted { kind, .. } => assert_eq!(kind, "Banker"),
        other => panic!("expected a target, got {other:?}"),
    }
}

/// Four rules read "X told you, '...'". Precedence is the only thing
/// keeping them apart, and getting it wrong is silent: the pet rules feed
/// charm tracking and the quote rule feeds every price on file, so a
/// catch-all placed first would empty all three without failing anything.
#[test]
fn the_catch_all_tell_yields_to_every_specific_one() {
    match p().parse_body("An imp protector told you, 'Attacking a fire beetle Master.'") {
        Event::PetAttack { pet, .. } => {
            assert_eq!(pet, Actor::Named("An imp protector".into()));
        }
        other => panic!("expected a pet announcement, got {other:?}"),
    }
    match p().parse_body("Blackeye told you, 'That'll be 7 copper per Muffin.'") {
        Event::ItemQuoted { .. } => {}
        other => panic!("expected a price quote, got {other:?}"),
    }
    // What is left over really is just an NPC talking: chat, not a tell.
    match p().parse_body("a personal banker told you, 'Welcome to my bank!'") {
        Event::Chat {
            speaker,
            channel,
            message,
        } => {
            assert_eq!(speaker, Actor::Named("a personal banker".into()));
            assert_eq!(channel, "told you");
            assert_eq!(message, "Welcome to my bank!");
        }
        other => panic!("expected NPC chat, got {other:?}"),
    }
}

#[test]
fn chat_channel_form() {
    match p().parse_body("Seizure tells NewPlayers:1, 'none'") {
        Event::Chat {
            speaker,
            channel,
            message,
        } => {
            assert_eq!(speaker, Actor::Named("Seizure".into()));
            assert_eq!(channel, "NewPlayers:1");
            assert_eq!(message, "none");
        }
        other => panic!("expected chat, got {other:?}"),
    }
}

/// `/pet leader` is a say line, so it has to beat the generic chat rule to
/// the match or it arrives as ordinary conversation.
#[test]
fn pet_leader_beats_the_chat_rule() {
    match p().parse_body("Xabarn says, 'My leader is Brennagh.'") {
        Event::PetLeader { pet, leader } => {
            assert_eq!(pet.display("Tharn"), "Xabarn");
            assert_eq!(leader.display("Tharn"), "Brennagh");
        }
        other => panic!("expected a pet leader line, got {other:?}"),
    }
}

/// An ordinary say that merely mentions a leader is still conversation.
#[test]
fn ordinary_say_is_not_a_pet_leader_line() {
    match p().parse_body("Trux says, 'need to be in a town no to guild leader'") {
        Event::Chat { .. } => {}
        other => panic!("expected chat, got {other:?}"),
    }
}

#[test]
fn parse_tell_matches_parse_line() {
    let p = Parser::new("Tharn");
    for line in [
        "[Mon Nov 16 12:00:00 2026] Orrin tells you, 'one'",
        "[Mon Nov 16 12:00:01 2026]  You told Orrin, 'two spaces'",
        "[Mon Nov 16 12:00:02 2026] You told Garrow, 'four'",
        "[Mon Nov 16 12:00:03 2026] You slash a gnoll for 120 points of damage.",
    ] {
        let full = p
            .parse_line(line)
            .filter(|e| matches!(e.event, Event::Tell { .. }))
            .map(|e| format!("{} {:?}", e.timestamp, e.event));
        let tell = p
            .parse_tell(line)
            .map(|e| format!("{} {:?}", e.timestamp, e.event));
        assert_eq!(tell, full, "{line}");
    }
}
