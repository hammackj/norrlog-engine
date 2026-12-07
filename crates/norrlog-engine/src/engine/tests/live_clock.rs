//! The engine's clock, going live, sessions and what only live lines do.

use super::*;

/// The task list judged a weekly task by the last task line it saw, so a
/// reset passed with only other lines since left it reading as to do.
#[test]
fn a_weekly_task_is_judged_at_the_engines_time() {
    let task = "Potential of the Void - Lord Nagafen - Weekly";
    let mut e = engine();
    let assigned = format!("[Mon Nov 30 20:00:00 2026] You have been assigned the task '{task}'.");
    feed(&mut e, &[&assigned]);
    let rec = |e: &Engine| {
        e.task_report()
            .tasks
            .into_iter()
            .find(|t| t.name == task)
            .unwrap()
    };
    assert!(rec(&e).still_to_do, "assigned this week, not done");

    // Wednesday, after Tuesday's reset: nothing about the task, only a cast.
    feed(
        &mut e,
        &["[Wed Dec 02 20:00:00 2026] You begin casting Spirit of Wolf."],
    );
    let r = rec(&e);
    assert_eq!(r.still_to_do, r.outstanding(e.now()));
    assert!(
        !r.still_to_do,
        "the reset has passed: last week's assignment is not this week's work"
    );
}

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

/// A quick relog is a boundary for everything at once: the start, the
/// count, and the session's motes. A first line that is itself a logon
/// starts one session, not two.
#[test]
fn a_relog_moves_start_count_and_motes_together() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] Welcome to EverQuest Legends!",
            "[Tue Jul 28 14:00:10 2026] --You have looted a Minor Mote of Potential from a rat's corpse.--",
        ],
    );
    assert_eq!(e.sessions(), 1);
    assert_eq!(e.snapshot(0).session_motes_total, 1);
    feed(
        &mut e,
        &["[Tue Jul 28 14:02:00 2026] Welcome to EverQuest Legends!"],
    );
    assert_eq!(e.sessions(), 2);
    assert_eq!(
        e.snapshot(0).session_motes_total,
        0,
        "a new session's tally"
    );
}

/// After a logon, two idle hours change nothing: not the start, not the
/// count, not the motes. Only time played leaves them out.
#[test]
fn idling_after_a_logon_keeps_the_session_whole() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:00:00 2026] Welcome to EverQuest Legends!",
            "[Tue Jul 28 14:00:10 2026] --You have looted a Minor Mote of Potential from a rat's corpse.--",
            "[Tue Jul 28 16:00:00 2026] You slash a rat for 10 points of damage.",
        ],
    );
    assert_eq!(e.sessions(), 1);
    assert_eq!(e.snapshot(0).session_motes_total, 1);
    assert_eq!(e.played_seconds(), 10);
}

/// Corpse coin counts in the session whether a fight was open, had
/// closed, or was never tracked; coin from before the session does not.
#[test]
fn session_coin_counts_every_corpse_coin_line_in_the_session() {
    let mut e = engine();
    feed(
        &mut e,
        &[
            "[Tue Jul 28 13:00:00 2026] Welcome to EverQuest Legends!",
            "[Tue Jul 28 13:00:05 2026] You receive 9 platinum from the corpse.",
            "[Tue Jul 28 14:00:00 2026] Welcome to EverQuest Legends!",
            // No fight at all.
            "[Tue Jul 28 14:00:05 2026] You receive 7 copper as your split.",
            // While one is open.
            "[Tue Jul 28 14:01:00 2026] You slash a rat for 10 points of damage.",
            "[Tue Jul 28 14:01:01 2026] You receive 2 silver from the corpse.",
        ],
    );
    assert_eq!(e.session_coin(), 27);
    // And after it has closed.
    feed(
        &mut e,
        &[
            "[Tue Jul 28 14:01:02 2026] You have slain a rat!",
            "[Tue Jul 28 14:01:20 2026] You receive 1 gold from the corpse.",
        ],
    );
    assert_eq!(e.session_coin(), 127);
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

    for l in [
        "[Tue Jul 28 12:01:00 2026] You have entered East Commonlands.",
        "[Tue Jul 28 12:01:05 2026] --You have looted a Rusty Dagger from a rat's corpse.--",
        "[Tue Jul 28 12:01:06 2026] Taking a screenshot...",
    ] {
        e.push_line(l);
    }
    let got = e.take_events();
    use norrlog_api::Event;
    assert!(
        matches!(&got[0], Event::ZoneChanged { zone: Some(z), .. } if z == "East Commonlands"),
        "{got:?}"
    );
    match &got[1] {
        Event::Pickup(p) => {
            assert_eq!(p.item, "Rusty Dagger");
            assert!(p.held);
            assert_eq!(p.zone.as_deref(), Some("East Commonlands"));
        }
        other => panic!("expected a pickup, got {other:?}"),
    }
    assert!(matches!(got[2], Event::ScreenshotTaken { .. }), "{got:?}");
    assert_eq!(got.len(), 3);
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

/// `at` as the client stamps a line: "[Tue Jul 28 14:00:00 2026]".
fn log_stamp(at: i64) -> String {
    let days = at.div_euclid(86_400);
    let secs = at.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let wd = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize];
    let mon = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][(m - 1) as usize];
    format!(
        "[{wd} {mon} {d:02} {:02}:{:02}:{:02} {y}]",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

/// The time zone for resets comes from a line that arrives live, or from
/// the caller; never from the backlog. Going live on a log last written
/// twenty days ago used to install twenty days as the player's zone.
#[test]
fn the_time_zone_is_not_taken_from_an_idle_backlog() {
    const EASTERN: i64 = -5 * 3600;
    let now = system_now();
    let line = |at: i64| format!("{} You slash a rat for 10 points of damage.", log_stamp(at));

    let mut e = engine();
    e.push_line(&line(now + EASTERN - 20 * 86_400));
    e.set_live(true);
    assert!(e.clock_offset().is_some(), "the clock is still anchored");
    assert_eq!(e.utc_offset(), None, "a stale line is no time zone");

    // A line written now, by a player on Eastern time.
    e.push_line(&line(now + EASTERN));
    assert_eq!(e.utc_offset(), Some(EASTERN));

    // A live line that cannot be a time zone (a catch-up read of an old
    // line) leaves the measured zone alone.
    e.push_line(&line(now + EASTERN - 3 * 86_400));
    assert_eq!(e.utc_offset(), Some(EASTERN));
    e.push_line(&line(now + EASTERN + 7 * 60));
    assert_eq!(
        e.utc_offset(),
        Some(EASTERN),
        "7 minutes off a quarter hour"
    );

    // The caller's word wins, survives a checkpoint being adopted, and
    // must be a time zone.
    e.set_utc_offset(Some(3600)).unwrap();
    assert_eq!(e.utc_offset(), Some(3600));
    assert_eq!(
        e.set_utc_offset(Some(20 * 86_400)),
        Err(ImplausibleUtcOffset(20 * 86_400))
    );
    assert_eq!(e.utc_offset(), Some(3600));
    let saved = round_trip(&e);
    e.adopt(saved);
    assert_eq!(e.utc_offset(), Some(3600));
    e.set_utc_offset(None).unwrap();
    assert_eq!(e.utc_offset(), Some(EASTERN), "back to the measured zone");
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
