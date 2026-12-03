use jiff::SignedDuration;
use jiff::civil::date;
use jiff::tz::TimeZone;

use super::{clock, duration, timed, window};
use crate::testkit::time;
use crate::zone::berlin;

const UTC: &TimeZone = &TimeZone::UTC;

fn zone(name: &str) -> TimeZone {
    TimeZone::get(name).unwrap()
}

#[test]
fn clock_is_in_the_zone_with_its_abbreviation_and_dst() {
    let utc = |m, d, h, mi| UTC.to_timestamp(date(2026, m, d).at(h, mi, 0, 0)).unwrap();
    let (london, new_york) = (zone("Europe/London"), zone("America/New_York"));
    let cases = [
        (utc(10, 24, 4, 39), &berlin(), "06:39 CEST"),
        (utc(10, 26, 4, 39), &berlin(), "05:39 CET"),
        (utc(10, 25, 0, 30), &berlin(), "02:30 CEST"), // first 02:30 of the night
        (utc(10, 25, 1, 30), &berlin(), "02:30 CET"),  // and the repeated one, told apart
        (utc(3, 29, 1, 0), &berlin(), "03:00 CEST"),   // 02:00 skipped
        (utc(10, 24, 4, 39), &london, "05:39 BST"),
        (utc(10, 24, 4, 39), &new_york, "00:39 EDT"),
        (utc(10, 24, 23, 59), UTC, "23:59 UTC"),
    ];
    for (t, zone, want) in cases {
        assert_eq!(clock(t, zone), want, "{t} in {zone:?}");
    }
}

#[test]
fn window_has_the_date_in_the_zone_and_the_end_date_only_when_it_differs() {
    let utc = |m, d, h, mi| UTC.to_timestamp(date(2026, m, d).at(h, mi, 0, 0)).unwrap();
    let new_york = zone("America/New_York");
    let cases = [
        (utc(10, 29, 5, 0), utc(10, 29, 7, 0), &berlin(), "Thu 29 Oct 2026, 06:00 CET–08:00 CET"),
        // 23:30 UTC is already the next day in Berlin.
        (utc(10, 29, 23, 30), utc(10, 30, 1, 0), &berlin(), "Fri 30 Oct 2026, 00:30 CET–02:00 CET"),
        (utc(10, 29, 22, 0), utc(10, 29, 23, 30), &berlin(), "Thu 29 Oct 2026, 23:00 CET – Fri 30 Oct, 00:30 CET"),
        (utc(10, 25, 0, 30), utc(10, 25, 1, 30), &berlin(), "Sun 25 Oct 2026, 02:30 CEST–02:30 CET"),
        (utc(10, 29, 5, 0), utc(10, 29, 7, 0), &new_york, "Thu 29 Oct 2026, 01:00 EDT–03:00 EDT"),
    ];
    for (from, until, zone, want) in cases {
        assert_eq!(window(from, until, zone), want, "{from}–{until} in {zone:?}");
    }
}

#[test]
fn duration_switches_to_hours_at_sixty_minutes_and_keeps_the_sign() {
    let cases = [
        (0, "0m"),
        (59, "59m"),
        (60, "1h00"),
        (61, "1h01"),
        (663, "11h03"),
        (1500, "25h00"),
        (-5, "-5m"),
        (-60, "-1h00"),
        (-90, "-1h30"),
    ];
    for (minutes, want) in cases {
        assert_eq!(duration(SignedDuration::from_mins(minutes)), want, "{minutes}");
    }
    // Whole minutes only, rounded towards zero.
    assert_eq!(duration(SignedDuration::from_secs(59 * 60 + 59)), "59m");
    assert_eq!(duration(SignedDuration::from_secs(-59)), "0m");
}

#[test]
fn timed_shows_the_actual_time_and_the_delay_sign() {
    let cases = [("", "--:--"), ("09:02", "09:02 UTC"), ("09:02+5", "09:07 UTC (+5)"), ("09:02-2", "09:00 UTC (-2)")];
    for (t, want) in cases {
        assert_eq!(timed(time(t), UTC), want, "{t}");
    }
    assert_eq!(timed(time("23:58+5"), &berlin()), "02:03 CEST (+5)");
}
