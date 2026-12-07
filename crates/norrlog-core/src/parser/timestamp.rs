//! The log's timestamps: `[Tue Jul 28 14:54:10 2026]`, read and checked.

/// Split `[Tue Jul 28 14:54:10 2026] message` into a unix timestamp and the
/// message body.
///
/// EverQuest timestamps carry no timezone. Rather than guess one, we interpret
/// them as UTC. Every downstream use is a difference or an ordering, both of
/// which are unaffected, and it keeps ingestion immune to DST discontinuities.
///
/// # The one rule this imposes
///
/// The result is not a real instant. It is the client's wall clock read as
/// though it were UTC, so it sits a whole timezone offset away from
/// `SystemTime::now()`. Comparing the two directly is wrong by hours and looks
/// plausible, which is the dangerous combination: every finished fight reads
/// as still running, every lockout as freshly reset.
///
/// Two bridges exist and one of them must be used:
///
/// * `Engine::now()` — the newest line's stamp plus the time since it
///   arrived, which is also what makes timers keep counting during a lull.
/// * `nowLog()` in the renderer — the same conversion, using the browser's
///   timezone offset.
///
/// Formatting follows the same rule: the window prints these with
/// `toISOString()`, so what is on screen is the clock the player was looking
/// at when the line was written.
pub fn split_timestamp(line: &str) -> Option<(i64, &str)> {
    let rest = line.strip_prefix('[')?;
    let close = rest.find(']')?;
    let (ts, after) = rest.split_at(close);
    let body = after[1..].trim_start();
    Some((parse_eq_timestamp(ts)?, body))
}

/// Parse the fixed `Ddd Mmm DD HH:MM:SS YYYY` timestamp form.
pub(super) fn parse_eq_timestamp(ts: &str) -> Option<i64> {
    // "Tue Jul 28 14:54:10 2026" — day-of-month may be space padded.
    let mut it = ts.split_whitespace();
    let _weekday = it.next()?;
    let month = month_from_abbrev(it.next()?)?;
    let day: i64 = it.next()?.parse().ok()?;
    let time = it.next()?;
    let year: i64 = it.next()?.parse().ok()?;

    let mut tp = time.split(':');
    let h: i64 = tp.next()?.parse().ok()?;
    let m: i64 = tp.next()?.parse().ok()?;
    let s: i64 = tp.next()?.parse().ok()?;
    if tp.next().is_some() {
        return None;
    }
    // A date that does not exist, or a clock past 23:59:59, is not a
    // timestamp: the line is treated as having none, like a banner.
    if !(1..=9999).contains(&year)
        || !(1..=days_in_month(year, month)).contains(&day)
        || !(0..24).contains(&h)
        || !(0..60).contains(&m)
        || !(0..60).contains(&s)
    {
        return None;
    }

    Some(days_from_civil(year, month, day) * 86_400 + h * 3_600 + m * 60 + s)
}

pub(super) fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

pub(super) fn month_from_abbrev(m: &str) -> Option<i64> {
    Some(match m {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    })
}

/// Howard Hinnant's `days_from_civil`: days since 1970-01-01 for a proleptic
/// Gregorian date. Cheap and branch-light, which matters at ~600k lines.
pub(crate) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
