use super::*;
use crate::event::Event;

fn ev(body: &str) -> Event {
    Parser::new("Tharn").parse_body(body)
}

/// The plain case, and the point of the whole rule: the creature is named
/// in full rather than cut at its first word.
#[test]
fn a_consider_names_the_creature_not_its_first_word() {
    let e = ev("A woodland lion scowls at you, ready to attack -- \
                what would you like your tombstone to say? (Lvl: 12)");
    match e {
        Event::Consider {
            name,
            level,
            rare,
            attitude,
            difficulty,
        } => {
            assert_eq!(name, "A woodland lion");
            assert_eq!(level, 12);
            assert!(!rare);
            assert_eq!(attitude, "scowls at you, ready to attack");
            assert_eq!(difficulty, "what would you like your tombstone to say?");
        }
        other => panic!("{other:?}"),
    }
}

/// The rare marker is the client's own word, and it sits between the name
/// and the attitude rather than at either end.
#[test]
fn the_rare_marker_is_read_and_kept_out_of_the_name() {
    match ev(
        "a noxious spider - a rare creature - judges you amiably -- \
              You could probably win this fight. (Lvl: 24)",
    ) {
        Event::Consider {
            name, rare, level, ..
        } => {
            assert_eq!(name, "a noxious spider");
            assert!(rare);
            assert_eq!(level, 24);
        }
        other => panic!("{other:?}"),
    }
}

/// A hyphen in the creature's own name is not the rare marker.
#[test]
fn a_hyphenated_name_survives() {
    match ev("Cazic-Thule glares at you threateningly -- \
              looks like it would wipe the floor with you! (Lvl: 55)")
    {
        Event::Consider { name, rare, .. } => {
            assert_eq!(name, "Cazic-Thule");
            assert!(!rare, "the hyphen in the name is not a rare marker");
        }
        other => panic!("{other:?}"),
    }
}

/// The raid line names nothing, which is why it is its own event.
#[test]
fn the_army_line_is_its_own_event() {
    assert_eq!(
        ev("This creature would take an army to defeat!"),
        Event::ConsiderArmy
    );
}

/// Position, in the client's own order and sign.
#[test]
fn a_location_keeps_the_clients_own_numbers() {
    match ev("Your Location is 179.17, -144.70, -20.17") {
        Event::Location { x, y, z } => {
            assert!((x - 179.17).abs() < 1e-9);
            assert!((y + 144.70).abs() < 1e-9);
            assert!((z + 20.17).abs() < 1e-9);
        }
        other => panic!("{other:?}"),
    }
}

/// An attitude the table does not know leaves the line alone rather than
/// inventing a creature out of its first word.
///
/// The failure mode that matters. A patch adding a ninth attitude should
/// cost a consider, which a census of unknown lines will show, and not
/// produce a creature called "A".
#[test]
fn an_unknown_attitude_is_not_parsed_into_a_wrong_creature() {
    let e = ev("A woodland lion sneers at you contemptuously -- \
                looks kind of dangerous. (Lvl: 12)");
    assert_eq!(e, Event::Unknown, "{e:?}");
}
