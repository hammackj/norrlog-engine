//! Encounter tests: fight lifecycle, attribution and timelines.

use super::*;
use crate::parser::Parser;

mod attribution;
mod edges;
mod lifecycle;
mod timelines;

/// Build entries from raw log bodies at given offsets from a base time.
fn entries(lines: &[(i64, &str)]) -> Vec<LogEntry> {
    let p = Parser::new("Tharn");
    lines
        .iter()
        .map(|(ts, body)| LogEntry {
            timestamp: *ts,
            event: p.parse_body(body),
            raw: body.to_string(),
        })
        .collect()
}

fn run(lines: &[(i64, &str)]) -> Vec<Encounter> {
    let mut t = EncounterTracker::new("Tharn");
    let mut out = Vec::new();
    for e in entries(lines) {
        if let Some(enc) = t.push(&e) {
            out.push(enc);
        }
    }
    if let Some(enc) = t.flush() {
        out.push(enc);
    }
    out
}
