//! Lines each rule family sees rarely: absorbs, stances, trainers, failed
//! combines, group changes, emotes, and numbers too large for their field.

use super::*;

/// A rune soaking a blow is neither a hit nor a miss, and the thorns form
/// names the attacker second.
#[test]
fn an_absorbed_blow_names_both_sides() {
    match p()
        .parse_body("A bone golem tries to crush Grix, but Grix's magical skin absorbs the blow!")
    {
        Event::Absorbed { source, target } => {
            assert_eq!(source.display("Tharn"), "A bone golem");
            assert_eq!(target.display("Tharn"), "Grix");
        }
        other => panic!("expected an absorb, got {other:?}"),
    }
    match p().parse_body("A fire beetle's magical skin absorbs the damage of YOUR thorns.") {
        Event::Absorbed { source, target } => {
            assert!(source.is_you(), "YOUR thorns are yours: {source:?}");
            assert_eq!(target.display("Tharn"), "A fire beetle");
        }
        other => panic!("expected an absorb, got {other:?}"),
    }
}

#[test]
fn a_target_unaffected_is_its_own_event() {
    assert!(matches!(
        p().parse_body("Your target looks unaffected."),
        Event::TargetUnaffected
    ));
}

/// Selling to a merchant is coin in, with the item it paid for.
#[test]
fn a_merchant_sale_carries_coin_and_item() {
    match p().parse_body("You receive 1 gold 9 copper from Vendor Pell for the Belt Pouch(s).") {
        Event::MerchantSale { coin, item } => {
            assert_eq!(coin.as_copper(), 109);
            assert_eq!(item, "Belt Pouch(s)");
        }
        other => panic!("expected a sale, got {other:?}"),
    }
}

/// Resuming a cast is reported as a start with no spell name, from the
/// creature that resumed.
#[test]
fn a_resumed_cast_is_a_nameless_start() {
    match p().parse_body("A goblin hexer regains concentration and continues casting.") {
        Event::CastStart {
            source,
            spell,
            singing,
        } => {
            assert_eq!(source.display("Tharn"), "A goblin hexer");
            assert!(spell.is_empty());
            assert!(!singing);
        }
        other => panic!("expected a cast start, got {other:?}"),
    }
}

#[test]
fn your_own_interruptions_are_yours() {
    for line in [
        "Your melody has been interrupted!",
        "Your casting has been interrupted!",
    ] {
        match p().parse_body(line) {
            Event::CastInterrupted { source } => assert!(source.is_you(), "{line}"),
            other => panic!("{line}: expected an interruption, got {other:?}"),
        }
    }
}

#[test]
fn stances_and_forgotten_spells() {
    match p().parse_body("You assume a defensive stance.") {
        Event::StanceChanged { stance } => assert_eq!(stance, "defensive"),
        other => panic!("expected a stance, got {other:?}"),
    }
    match p().parse_body("You assume an aggressive stance.") {
        Event::StanceChanged { stance } => assert_eq!(stance, "aggressive"),
        other => panic!("expected a stance, got {other:?}"),
    }
    match p().parse_body("You forget Ward of Embers.") {
        Event::SpellbookChange { spell, change } => {
            assert_eq!(spell, "Ward of Embers");
            assert_eq!(change, SpellbookChangeKind::Forgotten);
        }
        other => panic!("expected a spellbook change, got {other:?}"),
    }
}

/// A point bought from a trainer is told to you, and is not a skill-up.
#[test]
fn a_trained_skill_names_its_trainer() {
    match p().parse_body("Guildmaster Orvel told you, 'You have increased your skill in Pottery.'")
    {
        Event::SkillTrained { trainer, skill } => {
            assert_eq!(trainer, "Guildmaster Orvel");
            assert_eq!(skill, "Pottery");
        }
        other => panic!("expected a trained skill, got {other:?}"),
    }
}

/// A skill value is a u32. One that fits the line's number limit but not
/// the field makes the line bad, never a skill of zero.
#[test]
fn a_skill_value_too_big_for_its_field_is_refused() {
    match p().parse_body("You have become better at Baking! (4294967295)") {
        Event::SkillUp { value, .. } => assert_eq!(value, u32::MAX),
        other => panic!("expected a skill-up, got {other:?}"),
    }
    assert!(!matches!(
        p().parse_body("You have become better at Baking! (4294967296)"),
        Event::SkillUp { .. }
    ));
}

#[test]
fn failed_combines_and_forages_count_as_attempts() {
    match p().parse_body("You lacked the skills to fashion Fizzwick Ale.") {
        Event::Craft { item, success } => {
            assert_eq!(item, "Fizzwick Ale");
            assert!(!success);
        }
        other => panic!("expected a craft, got {other:?}"),
    }
    assert!(matches!(
        p().parse_body("You fail to locate any food nearby."),
        Event::Forage { item: None }
    ));
}

#[test]
fn a_consumed_component_says_how_many_are_left() {
    match p().parse_body("Consumed 3 x Fenugreek (leaving 314) from your personal depot.") {
        Event::ComponentConsumed {
            item,
            quantity,
            remaining,
        } => {
            assert_eq!(item, "Fenugreek");
            assert_eq!(quantity, 3);
            assert_eq!(remaining, 314);
        }
        other => panic!("expected a component, got {other:?}"),
    }
    // A count past the line limit is a corrupt line, not a huge stack.
    assert!(!matches!(
        p().parse_body(&format!(
            "Consumed 1 x Fenugreek (leaving {}) from your personal depot.",
            MAX_AMOUNT + 1
        )),
        Event::ComponentConsumed { .. }
    ));
}

/// Joining and leaving read the same way for you ("have") and others
/// ("has").
#[test]
fn group_changes_in_both_persons() {
    match p().parse_body("Grix has joined the group.") {
        Event::GroupChange { who, joined } => {
            assert_eq!(who.display("Tharn"), "Grix");
            assert!(joined);
        }
        other => panic!("expected a group change, got {other:?}"),
    }
    match p().parse_body("You have left the group.") {
        Event::GroupChange { who, joined } => {
            assert!(who.is_you());
            assert!(!joined);
        }
        other => panic!("expected a group change, got {other:?}"),
    }
}

#[test]
fn a_cosmetic_emote_keeps_its_text() {
    match p().parse_body("A moss snake looks sick.") {
        Event::Emote { actor, text } => {
            assert_eq!(actor.display("Tharn"), "A moss snake");
            assert_eq!(text, "looks sick");
        }
        other => panic!("expected an emote, got {other:?}"),
    }
    match p().parse_body("A moss snake is engulfed in flames.") {
        Event::Emote { text, .. } => assert_eq!(text, "is engulfed in flames"),
        other => panic!("expected an emote, got {other:?}"),
    }
}
