//! Out-of-range numbers, impossible dates and other malformed input.

use super::*;

#[test]
fn a_number_too_big_to_hold_is_never_a_wrong_amount() {
    // A real raid mechanic: well past u32.
    match p().parse_body("You slash Lord Nagafen for 5309999698 points of damage.") {
        Event::Damage { amount, .. } => assert_eq!(amount, 5_309_999_698),
        other => panic!("{other:?}"),
    }
    match p().parse_body(&format!(
        "You slash Lord Nagafen for {MAX_AMOUNT} points of damage."
    )) {
        Event::Damage { amount, .. } => assert_eq!(amount, MAX_AMOUNT),
        other => panic!("{other:?}"),
    }
    for line in [
        &format!(
            "You slash Lord Nagafen for {} points of damage.",
            MAX_AMOUNT + 1
        )[..],
        "You slash Lord Nagafen for 99999999999999999999999 points of damage.",
    ] {
        assert!(
            !matches!(p().parse_body(line), Event::Damage { .. }),
            "{line}"
        );
    }
}

#[test]
fn both_duration_grammars_parse_and_overflow_is_refused() {
    let replay = |d: &str| {
        p().parse_body(&format!(
            "You have received a replay timer for 'Shar Vahl': {d} remaining."
        ))
    };
    match replay("1d:2h:3m:4s") {
        Event::ReplayTimer { remaining, .. } => {
            assert_eq!(remaining, 86_400 + 2 * 3_600 + 3 * 60 + 4)
        }
        other => panic!("{other:?}"),
    }
    // The largest part allowed; the sum in seconds still fits an i64.
    match replay(&format!("{MAX_AMOUNT}d:0h:0m:0s")) {
        Event::ReplayTimer { remaining, .. } => {
            assert_eq!(remaining as u64, MAX_AMOUNT * 86_400)
        }
        other => panic!("{other:?}"),
    }
    assert!(!matches!(
        replay(&format!("{}d:0h:0m:0s", MAX_AMOUNT + 1)),
        Event::ReplayTimer { .. }
    ));
}

#[test]
fn coin_totals_cannot_overflow() {
    let c = Coin::parse(&format!(
        "{MAX_AMOUNT} platinum, {MAX_AMOUNT} gold, {MAX_AMOUNT} copper"
    ));
    assert_eq!(c.as_copper(), MAX_AMOUNT * 1_101);
    assert_eq!(Coin::parse("99999999999999 platinum").platinum, 0);
    let huge = Coin {
        platinum: u64::MAX,
        ..Coin::default()
    };
    assert_eq!(huge.as_copper(), u64::MAX);
}

#[test]
fn impossible_dates_and_clocks_are_not_timestamps() {
    assert!(split_timestamp("[Sat Feb 29 12:00:00 2028] x").is_some());
    for bad in [
        "[Fri Feb 29 12:00:00 2027] x",
        "[Mon Apr 31 12:00:00 2026] x",
        "[Mon Nov 00 12:00:00 2026] x",
        "[Mon Nov 16 24:00:00 2026] x",
        "[Mon Nov 16 12:60:00 2026] x",
        "[Mon Nov 16 12:00:60 2026] x",
        "[Mon Nov 16 12:00:00:00 2026] x",
        "[Mon Nov 16 99999999999999999999:00:00 2026] x",
        "[Mon Nov 16 12:00:00 99999] x",
    ] {
        assert_eq!(split_timestamp(bad), None, "{bad}");
    }
}

/// A loot quantity is checked like any other amount: one when the line has
/// none, the number up to `MAX_AMOUNT`, and past it not a loot at all rather
/// than a loot of one.
#[test]
fn a_loot_quantity_past_the_cap_is_not_a_loot_of_one() {
    let qty = |line: &str| match p().parse_body(line) {
        Event::Loot { quantity, .. } | Event::LootLeft { quantity, .. } => Some(quantity),
        _ => None,
    };
    let forms = [
        "--You have looted {} Bone Chip from a gnoll's corpse.--",
        "--You left {} Bone Chip on a gnoll.--",
        "You looted {} Bone Chip from a gnoll's corpse and sold it for 2 silver.",
        "You looted {} Bone Chip from a gnoll's corpse and stored it in your tradeskill depot.",
        "You looted {} Bone Chip from a gnoll's corpse to create a Bone Charm",
        "You looted {} Bone Chip from a gnoll's corpse.",
    ];
    for f in forms {
        assert_eq!(qty(&f.replace("{} ", "a ")), Some(1), "{f}");
        assert_eq!(
            qty(&f.replace("{}", &MAX_AMOUNT.to_string())),
            Some(MAX_AMOUNT),
            "{f}"
        );
        for big in [
            (MAX_AMOUNT + 1).to_string(),
            "99999999999999999999999".to_string(),
        ] {
            assert_eq!(qty(&f.replace("{}", &big)), None, "{f} {big}");
        }
    }
}

/// A coordinate that is not a number is not a location at the origin.
#[test]
fn a_location_that_is_not_a_number_is_not_the_origin() {
    match p().parse_body("Your Location is -120.50, 3.25, 0.00") {
        Event::Location { x, y, z } => assert_eq!((x, y, z), (-120.5, 3.25, 0.0)),
        other => panic!("{other:?}"),
    }
    let huge = "9".repeat(400);
    for line in [
        "Your Location is 1.2.3, 4.00, 5.00".to_string(),
        "Your Location is ., 4.00, 5.00".to_string(),
        format!("Your Location is {huge}, 4.00, 5.00"),
    ] {
        assert!(
            !matches!(p().parse_body(&line), Event::Location { .. }),
            "{line}"
        );
    }
}

/// A gain's figure is a decimal or the line is not a gain. "1.2.3" read as
/// 0, and so as a real gain that paid a kill nothing; a run of digits too
/// long for an `f64` read as infinity. A line with no figure is still a
/// gain of unknown size, read as 0.
#[test]
fn a_malformed_experience_figure_is_not_a_gain() {
    let huge = format!("You gain experience! ({}%)", "9".repeat(400));
    for line in [
        "You gain experience! (1.2.3%)",
        "You gain experience! (.%)",
        "You gain party experience (with a bonus)! (1..5%)",
        &huge[..],
    ] {
        assert!(
            !matches!(p().parse_body(line), Event::Experience { .. }),
            "{line}"
        );
    }
    for (line, want) in [
        ("You gain experience!", 0.0),
        ("You gain experience! (0.5%)", 0.5),
        ("You gain experience! (.25%)", 0.25),
        ("You gain experience! (12%)", 12.0),
    ] {
        match p().parse_body(line) {
            Event::Experience { percent, .. } => assert_eq!(percent, want, "{line}"),
            other => panic!("{line}: {other:?}"),
        }
    }
}
