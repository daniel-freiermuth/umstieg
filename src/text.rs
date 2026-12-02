//! Text formatting shared by the terminal output and the HTML plot.

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

use crate::timetable::Time;

/// "HH:MM" in `zone`, with the zone's abbreviation: "06:39 CEST".
pub fn clock(t: Timestamp, zone: &TimeZone) -> String {
    t.to_zoned_datetime(zone.clone()).strftime("%H:%M %Z").to_string()
}

/// A moment with its date in `zone`: "Thu 29 Oct 2026, 06:00 CET".
pub fn moment(t: Timestamp, zone: &TimeZone) -> String {
    format!("{}, {}", t.to_zoned_datetime(zone.clone()).strftime("%a %-d %b %Y"), clock(t, zone))
}

/// `t` as [`clock`] shows it, with its date ("Fri 30 Oct, 05:57 CET") if it
/// falls on another day than `day` in `zone`.
pub fn clock_from(t: Timestamp, day: Timestamp, zone: &TimeZone) -> String {
    let at = t.to_zoned_datetime(zone.clone());
    if at.date() == day.to_zoned_datetime(zone.clone()).date() {
        clock(t, zone)
    } else {
        format!("{}, {}", at.strftime("%a %-d %b"), clock(t, zone))
    }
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
