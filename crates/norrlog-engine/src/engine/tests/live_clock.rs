//! The engine's clock, going live, sessions and what only live lines do.

use super::*;

/// The client announces each logon, so a session boundary is stated
/// rather than inferred.
///
/// Asserted as offsets: the engine reads the log's naive local time, so a
/// hardcoded epoch would only be right in one timezone.
#[test]
fn a_logon_starts_a_session() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage."],
    );
    let opened = e.session_start();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:05 2026] Welcome to EverQuest Legends!"],
    );
    assert_eq!(e.session_start(), opened + 5, "the logon moves it");
}

/// A relog two minutes later is still a new session: the marker says so,
/// and a gap that short would never have been noticed.
#[test]
fn a_quick_relog_starts_a_new_session() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] Welcome to EverQuest Legends!"],
    );
    let first = e.session_start();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:10 2026] You slash a rat for 10 points of damage.",
            "[Tue Jul 28 14:02:00 2026] Welcome to EverQuest Legends!",
        ],
    );
    assert_eq!(e.session_start(), first + 120, "the later logon wins");
}

/// A log that begins part-way through a session has no marker behind it,
/// so a long silence still has to serve.
#[test]
fn without_a_logon_a_long_gap_still_starts_a_session() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage."],
    );
    let opened = e.session_start();
    feed(
        &mut e,
        &["[Tue Jul 28 16:00:00 2026] You slash a rat for 10 points of damage."],
    );
    assert_eq!(e.session_start(), opened + 7200, "the gap starts a session");
}

/// After a logon, two idle hours change nothing: not the start, not the
/// count. Only time played leaves them out.
#[test]
fn idling_after_a_logon_keeps_the_session_whole() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] Welcome to EverQuest Legends!",
            "[Tue Jul 28 14:00:10 2026] You slash a rat for 10 points of damage.",
            "[Tue Jul 28 16:00:00 2026] You slash a rat for 10 points of damage.",
        ],
    );
    assert_eq!(e.sessions(), 1);
    assert_eq!(e.played_seconds(), 10);
}

/// Once a logon has been seen, a quiet stretch must not invent a boundary
/// the client never announced — idling is not logging out.
#[test]
fn after_a_logon_a_quiet_stretch_does_not_split_the_session() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] Welcome to EverQuest Legends!"],
    );
    let logon = e.session_start();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:10 2026] You slash a rat for 10 points of damage.",
            "[Tue Jul 28 16:00:00 2026] You slash a rat for 10 points of damage.",
        ],
    );
    assert_eq!(e.session_start(), logon, "still the logon");
}

/// A rate needs a denominator, and the log's span is not it: it counts the
/// days the game was closed. These count only the stretches being written.
#[test]
fn sessions_and_played_time_skip_the_gaps() {
    let mut e = engine();
    // Ten minutes of play.
    e.push_line("[Tue Jul 28 12:00:00 2026] You slash a rat for 1 point of damage.");
    e.push_line("[Tue Jul 28 12:10:00 2026] You slash a rat for 1 point of damage.");
    assert_eq!(e.sessions(), 1);
    assert_eq!(e.played_seconds(), 600);

    // A short pause is the same session; the gap threshold is 30 minutes.
    e.push_line("[Tue Jul 28 12:25:00 2026] You slash a rat for 1 point of damage.");
    assert_eq!(e.sessions(), 1);
    assert_eq!(e.played_seconds(), 1_500);

    // Two days off, then five more minutes: a second session, and none of
    // the two days counted.
    e.push_line("[Thu Jul 30 09:00:00 2026] You slash a rat for 1 point of damage.");
    e.push_line("[Thu Jul 30 09:05:00 2026] You slash a rat for 1 point of damage.");
    assert_eq!(e.sessions(), 2);
    assert_eq!(e.played_seconds(), 1_500 + 300, "the gap is not play");

    // And a logon partway through does not stop the accounting: the
    // client stating its own boundary is about where a session starts,
    // not about what counts as time played.
    e.push_line("[Thu Jul 30 09:06:00 2026] Welcome to EverQuest!");
    e.push_line("[Fri Jul 31 20:00:00 2026] You slash a rat for 1 point of damage.");
    e.push_line("[Fri Jul 31 20:02:00 2026] You slash a rat for 1 point of damage.");
    assert_eq!(e.sessions(), 3, "a day and a half off is another sitting");
    assert_eq!(
        e.played_seconds(),
        1_500 + 300 + 60 + 120,
        "still only the short gaps"
    );
}

/// Combat text is news, like events: the initial read adds none, and
/// what follows goes out in the snapshot with its sequence.
#[test]
fn only_live_hits_become_combat_text() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 12:00:00 2026] You slash a rat for 30 points of damage."],
    );
    e.set_live(true);
    let snap = e.snapshot(10);
    assert!(snap.combat_text.is_empty());
    assert_eq!(snap.combat_seq, 0);

    e.push_line("[Tue Jul 28 12:01:00 2026] You slash a rat for 45 points of damage.");
    e.push_line("[Tue Jul 28 12:01:01 2026] A rat bites YOU for 4 points of damage.");
    let snap = e.snapshot(10);
    let got: Vec<_> = snap.combat_text.iter().map(|c| (c.seq, c.amount)).collect();
    assert_eq!(got, [(1, 45), (2, 4)]);
    assert_eq!(snap.combat_seq, 2);
}

#[test]
fn only_live_lines_become_events() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 12:00:00 2026] You have entered West Commonlands.",
            "[Tue Jul 28 12:00:05 2026] --You have looted a Stale Bread from a rat's corpse.--",
            "[Tue Jul 28 12:00:06 2026] Taking a screenshot...",
        ],
    );
    e.set_live(true);
    assert!(
        e.take_events().is_empty(),
        "the backlog is history, not news"
    );

    e.push_line("[Tue Jul 28 12:01:00 2026] You have entered East Commonlands.");
    let got = e.take_events();
    use norrlog_api::Event;
    assert!(
        matches!(&got[0], Event::ZoneChanged { zone: Some(z), .. } if z == "East Commonlands"),
        "{got:?}"
    );
    assert_eq!(got.len(), 1);
    assert!(e.take_events().is_empty(), "taken once");
}

#[test]
fn now_uses_last_log_time_when_not_live() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage."],
    );
    assert_eq!(e.now(), e.snapshot(1).log_time);
    assert!(!e.snapshot(1).live);
}

/// Live, `now` is the newest line plus monotonic time since it came,
/// not the system clock; and when the log's clock steps back, it
/// follows the log.
#[test]
fn now_counts_from_the_newest_line_by_the_monotonic_clock() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Sun Nov 01 01:30:00 2026] You slash a rat for 10 points of damage."],
    );
    e.set_live(true);
    let t = e.last_timestamp();
    assert!((t..=t + 1).contains(&e.now()));
    // Pretend the line came a minute ago: the system clock is not read.
    e.newest_arrived = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(60));
    assert!((t + 60..=t + 61).contains(&e.now()));
    // Daylight saving ends: the next line is stamped an hour earlier.
    feed(
        &mut e,
        &["[Sun Nov 01 01:05:00 2026] You slash a rat for 10 points of damage."],
    );
    let back = e.last_timestamp();
    assert_eq!(back, t - 25 * 60);
    assert!((back..=back + 1).contains(&e.now()));
}

/// The live-session case: the app sits running for a while before play
/// starts, so the startup calibration is stale by that gap. Once new lines
/// arrive, `now()` must track them rather than staying pinned to the old
/// backlog — otherwise buff timers stop counting down between lines.
#[test]
fn clock_recalibrates_as_new_lines_arrive() {
    let mut e = engine();
    // Backlog ends well in the past relative to the eventual play session.
    feed(
        &mut e,
        &["[Tue Jul 28 10:00:00 2026] You slash a rat for 10 points of damage."],
    );
    e.set_live(true);
    let stale_offset = e.clock_offset.expect("calibrated at startup");

    // Play begins hours later; the game writes much newer timestamps.
    feed(
        &mut e,
        &["[Tue Jul 28 18:00:00 2026] You slash a giant for 10 points of damage."],
    );
    let fresh_offset = e.clock_offset.expect("recalibrated");
    assert_ne!(
        stale_offset, fresh_offset,
        "offset must follow the log's clock, not stay at the startup value"
    );

    // `now` should sit at the newest line, not behind it, and must never
    // resolve earlier than the last line seen.
    let now = e.now();
    assert!(
        now >= e.last_timestamp,
        "now ({now}) must not precede the newest line ({})",
        e.last_timestamp
    );
    assert!(
        now - e.last_timestamp < 5,
        "now should track the newest line closely, drifted {}s",
        now - e.last_timestamp
    );
}

#[test]
fn going_live_calibrates_the_clock_forward() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage."],
    );
    let before = e.now();
    e.set_live(true);
    // Once calibrated, `now` tracks the wall clock and never runs backwards.
    assert!(e.now() >= before);
    assert!(e.snapshot(1).live);
}

fn contains_rule(id: &str, text: &str) -> AlertRule {
    AlertRule {
        id: id.to_string(),
        name: id.to_string(),
        enabled: true,
        trigger: norrlog_core::alert::Trigger::Contains {
            text: text.to_string(),
        },
        sound: norrlog_core::alert::Sound::Chime,
        speak: false,
        say: None,
        cooldown: 0,
        timer: 0,
        group: Vec::new(),
        error: None,
    }
}

/// Reading the backlog must not set off every rule the player owns. This
/// is the difference between opening the app and being shouted at.
#[test]
fn the_backlog_fires_nothing_and_live_lines_do() {
    let mut e = engine();
    e.set_alert_rules(vec![contains_rule("r1", "hits YOU")]);
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] A giant hits YOU for 90 points of damage."],
    );
    assert!(e.snapshot(1).alerts.is_empty(), "backlog must be silent");

    e.set_live(true);
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:05 2026] A giant hits YOU for 95 points of damage."],
    );
    let s = e.snapshot(1);
    assert_eq!(s.alerts.len(), 1);
    assert_eq!(s.alerts[0].rule_id, "r1");
    assert_eq!(s.alert_seq, 1);
}

/// A charm break is a spell fading plus a creature the tracker knew was
/// yours. Neither half is enough, so this rides on a signal rather than on
/// text — and it must still reach the snapshot.
#[test]
fn charm_break_raises_its_signal() {
    let mut e = engine();
    e.set_alert_rules(vec![AlertRule {
        trigger: norrlog_core::alert::Trigger::Signal {
            kind: norrlog_core::alert::SignalKind::CharmResisted,
            name: None,
        },
        ..contains_rule("charm", "unused")
    }]);
    e.set_live(true);
    // Charm immunity names nobody; the engine supplies the target from the
    // charm it was last attempting.
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] This NPC cannot be charmed."],
    );
    let s = e.snapshot(1);
    assert_eq!(s.alerts.len(), 1, "charm failure should raise an alert");
    assert!(s.alerts[0].detail.contains("immune"));
}

/// The lines feed is what the "alert me about this" button reads, so it
/// must hold live lines only — and without the timestamp prefix.
#[test]
fn recent_lines_start_at_go_live() {
    let mut e = engine();
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:00 2026] You slash a rat for 10 points of damage."],
    );
    assert!(e.lines_since(0).is_empty(), "backlog is not recent");
    e.set_live(true);
    feed(
        &mut e,
        &["[Tue Jul 28 14:00:01 2026] You slash a rat for 12 points of damage."],
    );
    let lines = e.lines_since(0);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].text, "You slash a rat for 12 points of damage.");
    // Asking again with the sequence just seen returns nothing, so polling
    // a quiet log costs nothing.
    assert!(e.lines_since(lines[0].seq).is_empty());
}
