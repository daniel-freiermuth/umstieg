//! Text formatting shared by the terminal output and the HTML plot.

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

use crate::timetable::Time;

/// "HH:MM" in `zone`, with the zone's abbreviation: "06:39 CEST".
pub fn clock(t: Timestamp, zone: &TimeZone) -> String {
    t.to_zoned_datetime(zone.clone()).strftime("%H:%M %Z").to_string()
}

/// A departure window with its date in `zone`: "Thu 29 Oct 2026, 06:00 CET–08:00 CET",
/// the end's date too if it falls on another day.
pub fn window(from: Timestamp, until: Timestamp, zone: &TimeZone) -> String {
    let (a, b) = (from.to_zoned_datetime(zone.clone()), until.to_zoned_datetime(zone.clone()));
    // Spaced when the end has its own date, so the dash doesn't read as part of a date.
    let end = if a.date() == b.date() {
        format!("–{}", clock(until, zone))
    } else {
        format!(" – {}, {}", b.strftime("%a %-d %b"), clock(until, zone))
    };
    format!("{}, {}{end}", a.strftime("%a %-d %b %Y"), clock(from, zone))
}

pub fn duration(d: SignedDuration) -> String {
    let m = d.as_mins();
    let (hours, rest) = (m.checked_div(60).unwrap_or_default(), m.checked_rem(60).unwrap_or_default());
    if m.abs() >= 60 { format!("{hours}h{:02}", rest.abs()) } else { format!("{m}m") }
}

/// Time plus live delay, e.g. "11:51 CET" or "11:55 CET (+4)".
pub fn timed(t: Option<Time>, zone: &TimeZone) -> String {
    let Some(t) = t else { return "--:--".to_owned() };
    let delay = t.delay().as_mins();
    if delay != 0 { format!("{} ({delay:+})", clock(t.actual, zone)) } else { clock(t.actual, zone) }
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
