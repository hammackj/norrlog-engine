//! Parser tests, by event family, with malformed input apart.

use super::*;

mod character;
mod chat_and_targeting;
mod combat;
mod lines;
mod loot;
mod malformed;
mod rare_lines;

fn p() -> Parser {
    Parser::new("Tharn")
}
