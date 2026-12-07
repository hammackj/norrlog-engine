use super::*;
use crate::event::Event;

fn ev(body: &str) -> Event {
    Parser::new("Tharn").parse_body(body)
}

/// A place is a place.
#[test]
fn entering_a_zone_is_a_zone_change() {
    match ev("You have entered The Oasis of Marr.") {
        Event::ZoneChange { zone } => assert_eq!(zone, "The Oasis of Marr"),
        other => panic!("{other:?}"),
    }
}

/// And a rule announcement is not, however much it reads like one.
///
/// Two of these are in the log. Read as zones they file kills under a
/// place that does not exist, and split the real zone's tally in two.
#[test]
fn entering_an_area_rule_is_not_a_place() {
    for line in [
        "You have entered an area where Bind Affinity is allowed.",
        "You have entered an area where levitation effects do not function.",
        "You have entered a safe area.",
        "You have entered the Drunken Monkey stance adequately.",
    ] {
        assert!(
            matches!(ev(line), Event::System { .. }),
            "{line} became {:?}",
            ev(line)
        );
    }
}

/// A zone whose own name starts with "area" would still be one, but none
/// do; the guard is deliberately narrow to the client's two sentences.
#[test]
fn the_guard_does_not_swallow_an_ordinary_name() {
    assert!(matches!(
        ev("You have entered Areana."),
        Event::ZoneChange { .. }
    ));
}
