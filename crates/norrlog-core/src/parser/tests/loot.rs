//! Loot, coin and merchants.

use super::*;

/// An item on the corpse you chose not to take. It is a drop sighting,
/// not a piece of loot, and the two are kept apart deliberately.
#[test]
fn an_item_left_behind_is_not_looted() {
    match p().parse_body("--You left a Rusty Two Handed Sword on a snow orc trooper.--") {
        Event::LootLeft {
            item,
            quantity,
            source,
        } => {
            assert_eq!(item, "Rusty Two Handed Sword");
            assert_eq!(quantity, 1);
            assert_eq!(source, Some(Actor::Named("a snow orc trooper".into())));
        }
        other => panic!("expected an item left behind, got {other:?}"),
    }
}

/// Grouped coin arrives already divided, and the bonus clause is part of
/// what arrived rather than a separate payment.
#[test]
fn a_coin_split_is_coin() {
    match p().parse_body("You receive 2 gold, 1 silver and 9 copper as your split (with a bonus).")
    {
        Event::CoinLoot { coin } => assert_eq!(coin.as_copper(), 219),
        other => panic!("expected coin, got {other:?}"),
    }
    match p().parse_body("You receive 3 silver as your split.") {
        Event::CoinLoot { coin } => assert_eq!(coin.as_copper(), 30),
        other => panic!("expected coin, got {other:?}"),
    }
}

/// Clicking an item in a merchant's window, which prices a whole shop
/// without buying anything. Both wordings give the price of one item.
#[test]
fn a_merchant_quote_is_a_price_without_a_sale() {
    match p().parse_body("Blackeye told you, 'That'll be 7 copper per Muffin.'") {
        Event::ItemQuoted {
            item,
            merchant,
            coin,
        } => {
            assert_eq!(item, "Muffin");
            assert_eq!(merchant, "Blackeye");
            assert_eq!(coin.as_copper(), 7);
        }
        other => panic!("expected a quote, got {other:?}"),
    }
    // The other wording, and a merchant whose name is several lowercase
    // words rather than a proper noun.
    match p().parse_body(
        "a clockwork jeweler told you, 'That'll be 1 platinum 4 silver 9 copper \
         for the Jeweler's Kit.'",
    ) {
        Event::ItemQuoted {
            item,
            merchant,
            coin,
        } => {
            assert_eq!(item, "Jeweler's Kit");
            assert_eq!(merchant, "a clockwork jeweler");
            assert_eq!(coin.as_copper(), 1049);
        }
        other => panic!("expected a quote, got {other:?}"),
    }
}

/// A merchant offering to buy is quoting a different number, and must not
/// be read as what they sell for.
#[test]
fn an_offer_to_buy_is_not_an_asking_price() {
    let e = p().parse_body("Blackeye told you, 'I'll give you 1 copper for the Blackburrow Cask.'");
    assert!(
        !matches!(e, Event::ItemQuoted { .. }),
        "an offer to buy was read as an asking price: {e:?}"
    );
}

/// The only line that says what anything costs. Note the two spaces after
/// "for", which the client writes every time.
#[test]
fn purchase_captures_quantity_and_price() {
    match p().parse_body("You purchased 20 Water Flask from Lheron Drast for  4 platinum.") {
        Event::ItemPurchased {
            item,
            quantity,
            merchant,
            coin,
        } => {
            assert_eq!(item, "Water Flask");
            assert_eq!(quantity, 20);
            assert_eq!(merchant, "Lheron Drast");
            assert_eq!(coin.as_copper(), 4000);
        }
        other => panic!("expected a purchase, got {other:?}"),
    }
}

/// A merchant whose name is several words, and a price in every
/// denomination — the shape most purchases actually take.
#[test]
fn purchase_handles_multi_word_merchant_and_mixed_coin() {
    match p().parse_body(
        "You purchased 1 Backpack from a clockwork merchant for  9 gold 5 silver 2 copper.",
    ) {
        Event::ItemPurchased {
            item,
            quantity,
            merchant,
            coin,
        } => {
            assert_eq!(item, "Backpack");
            assert_eq!(quantity, 1);
            assert_eq!(merchant, "a clockwork merchant");
            assert_eq!(coin.as_copper(), 952);
        }
        other => panic!("expected a purchase, got {other:?}"),
    }
}

#[test]
fn loot_sold_captures_proceeds() {
    let e = p().parse_body(
        "You looted a Fire Beetle Eye from a fire beetle's corpse and sold it for 2 silver.",
    );
    match e {
        Event::Loot {
            item,
            quantity,
            source,
            disposition,
        } => {
            assert_eq!(item, "Fire Beetle Eye");
            assert_eq!(quantity, 1);
            assert_eq!(source, Some(Actor::Named("a fire beetle".into())));
            assert_eq!(disposition, LootDisposition::Sold(Coin::parse("2 silver")));
        }
        other => panic!("expected loot, got {other:?}"),
    }
}

#[test]
fn loot_depot_with_quantity() {
    let e = p().parse_body(
        "You looted 2 Spider Silk from a large spider's corpse and stored it in your tradeskill depot",
    );
    match e {
        Event::Loot {
            item,
            quantity,
            disposition,
            ..
        } => {
            assert_eq!(item, "Spider Silk");
            assert_eq!(quantity, 2);
            assert_eq!(
                disposition,
                LootDisposition::Stored {
                    destination: "tradeskill depot".into()
                }
            );
        }
        other => panic!("expected loot, got {other:?}"),
    }
}

/// Regression: an unhandled "stored it in …" destination used to fall
/// through to the plain rule, which swallowed the whole trailing clause
/// into the corpse name — so drop sources read
/// "a wan ghoul knight's corpse and stored it in your currency".
#[test]
fn stored_destinations_do_not_leak_into_the_corpse_name() {
    for (line, item, corpse, dest) in [
        (
            "You looted a Mote of Potential from a wan ghoul knight's corpse and stored it in your currency",
            "Mote of Potential",
            "a wan ghoul knight",
            "currency",
        ),
        (
            "You looted a Bracelet of Exertion +2 from Protector of Sky's corpse and stored it in your Dragon Hoard",
            "Bracelet of Exertion +2",
            "Protector of Sky",
            "Dragon Hoard",
        ),
    ] {
        match p().parse_body(line) {
            Event::Loot {
                item: got_item,
                source,
                disposition,
                ..
            } => {
                assert_eq!(got_item, item);
                assert_eq!(
                    source,
                    Some(Actor::Named(corpse.into())),
                    "corpse name must not absorb the trailing clause"
                );
                assert_eq!(
                    disposition,
                    LootDisposition::Stored {
                        destination: dest.into()
                    }
                );
            }
            other => panic!("expected loot for {line:?}, got {other:?}"),
        }
    }
}

/// The client reports zero-value auto-sales as "for free".
#[test]
fn sold_for_free_parses_as_zero_coin() {
    match p().parse_body("You looted a Rusty Dagger from a rat's corpse and sold it for free.") {
        Event::Loot {
            disposition,
            source,
            ..
        } => {
            assert_eq!(disposition, LootDisposition::Sold(Coin::default()));
            assert_eq!(source, Some(Actor::Named("a rat".into())));
        }
        other => panic!("expected loot, got {other:?}"),
    }
}

#[test]
fn loot_marked_form() {
    let e = p().parse_body(
        "--You have looted a Selo`s Drums of the March +3 from Lord Nagafen's corpse.--",
    );
    match e {
        Event::Loot { item, source, .. } => {
            assert_eq!(item, "Selo`s Drums of the March +3");
            assert_eq!(source, Some(Actor::Named("Lord Nagafen".into())));
        }
        other => panic!("expected loot, got {other:?}"),
    }
}

#[test]
fn loot_transmute_form() {
    let e = p().parse_body(
        "You looted a Cloak of Flames +3 from Lord Nagafen's corpse to create a Cloak of Flames +3",
    );
    match e {
        Event::Loot { disposition, .. } => {
            assert_eq!(
                disposition,
                LootDisposition::Transmuted {
                    into: "Cloak of Flames +3".into()
                }
            );
        }
        other => panic!("expected loot, got {other:?}"),
    }
}

#[test]
fn coin_from_corpse() {
    let e = p().parse_body("You receive 12 platinum, 3 silver and 4 copper from the corpse.");
    match e {
        Event::CoinLoot { coin } => assert_eq!(coin.as_copper(), 12_034),
        other => panic!("expected coin, got {other:?}"),
    }
}
