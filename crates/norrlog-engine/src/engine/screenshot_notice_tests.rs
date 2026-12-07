use super::*;
use norrlog_core::spell::SpellDb;

fn engine() -> Engine {
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    e.set_live(true);
    e
}

const SHOT: &str = "[Fri Sep 04 14:18:33 2026] Taking a screenshot...";

fn shots(e: &mut Engine) -> usize {
    e.take_events()
        .iter()
        .filter(|ev| matches!(ev, norrlog_api::Event::ScreenshotTaken { .. }))
        .count()
}

#[test]
fn the_client_saying_it_took_a_picture_is_an_event() {
    let mut e = engine();
    e.push_line(SHOT);
    assert_eq!(shots(&mut e), 1);
}

#[test]
fn a_shot_taken_before_we_caught_up_is_not_announced() {
    // The backlog is history: announcing it would have the collector
    // read every window photographed since the log began.
    let mut e = Engine::new("Tharn".to_string(), SpellDb::empty());
    e.push_line(SHOT);
    assert_eq!(shots(&mut e), 0, "a backlog shot was announced");
}

#[test]
fn an_ordinary_line_is_not_a_screenshot() {
    let mut e = engine();
    e.push_line("[Fri Sep 04 14:18:33 2026] You have entered Freeport.");
    // The phrase in somebody's mouth is not the client announcing a file.
    e.push_line("[Fri Sep 04 14:18:34 2026] Tharn tells you, 'Taking a screenshot...'");
    e.push_line("[Fri Sep 04 14:18:35 2026] You say, 'Taking a screenshot...");
    assert_eq!(shots(&mut e), 0, "a chat line was read as a shot");
}
