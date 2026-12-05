#![expect(clippy::arithmetic_side_effects, reason = "fixture times")]

use jiff::{SignedDuration, Timestamp};
use proptest::prelude::*;

use super::*;
use crate::testkit::{Builder, at, drawn, spec, timetable};
use crate::timetable::{FootpathIdx, StationIdx};
use crate::usable::{Usable, Wait, Walk};

const fn min(m: i64) -> SignedDuration {
    SignedDuration::from_mins(m)
}

/// Connections leaving at `after` or later, arriving by `extra` minutes after the earliest arrival.
fn departing(tt: &Timetable, after: &str, extra: i64) -> Limits {
    Limits { origin: tt.origin, at: At::Departure(at(after)), extra: min(extra), missed_by: SignedDuration::ZERO }
}

/// Connections arriving by `by`, leaving at most `extra` minutes before the latest departure.
fn arriving(tt: &Timetable, by: &str, extra: i64) -> Limits {
    Limits { origin: tt.origin, at: At::Arrival(at(by)), extra: min(extra), missed_by: SignedDuration::ZERO }
}

/// Leaving at `after` or later, in a generous box (twelve hours after the
/// earliest arrival); tests narrow what they check.
fn limits(tt: &Timetable, after: &str) -> Limits {
    departing(tt, after, 12 * 60)
}

fn station(tt: &Timetable, name: &str) -> StationIdx {
    StationIdx(tt.stations.iter().position(|s| s.name == name).unwrap_or_else(|| panic!("no station {name}")))
}

fn hm(t: Timestamp) -> String {
    t.strftime("%H:%M").to_string()
}

/// The earliest arrival (or latest departure) as "HH:MM", and everything drawn (see [`drawn`]).
fn found(tt: &Timetable, limits: &Limits) -> (Option<String>, Vec<String>) {
    match connections(&Network::new(tt).unwrap(), limits).unwrap() {
        Some(found) => (Some(hm(found.pivot)), drawn(tt, &found.pieces.usable())),
        None => (None, Vec::new()),
    }
}

/// The trains drawn, as "RE 1 A-C" per run.
fn rides(tt: &Timetable, limits: &Limits) -> Vec<String> {
    found(tt, limits).1.into_iter().filter(|d| !d.starts_with("walk ") && !d.starts_with("wait ")).collect()
}

/// The waits drawn, as "wait B 08:30-08:40".
fn waits(tt: &Timetable, limits: &Limits) -> Vec<String> {
    found(tt, limits).1.into_iter().filter(|d| d.starts_with("wait ")).collect()
}

fn strings(expected: &[&str]) -> Vec<String> {
    expected.iter().map(|&s| s.to_owned()).collect()
}

/// "HH:MM" as [`found`] reports a time.
#[expect(clippy::unnecessary_wraps, reason = "compared with what `found` returns")]
fn some(hhmm: &str) -> Option<String> {
    Some(hhmm.to_owned())
}

/// The earliest arrival (or latest departure) found, the box as "HH:MM–HH:MM", and the trains drawn.
fn boxed(tt: &Timetable, limits: &Limits) -> Option<(String, String, Vec<String>)> {
    let found = connections(&Network::new(tt).unwrap(), limits).unwrap()?;
    let trains = drawn(tt, &found.pieces.usable())
        .into_iter()
        .filter(|d| !d.starts_with("walk ") && !d.starts_with("wait "))
        .collect();
    Some((hm(found.pivot), format!("{}–{}", hm(found.time_box.start), hm(found.time_box.end)), trains))
}

/// ICE 2 leaves two and a half hours after 08:00, past what a two-hour
/// departure window held, but arrives first: the box ends an hour after it,
/// and it is drawn, as is RE 1 arriving right at the box's end. RE 3 arrives
/// after it.
// Origin: feature — the time box replaces the departure window, 027e6bb (PR #148); data invented
#[test]
fn a_late_fast_connection_sets_the_box_and_is_in_it() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("D", "12:00", "")]);
    b.trip("ICE 2", &[("A", "", "10:30"), ("D", "11:00", "")]);
    b.trip("RE 3", &[("A", "", "09:00"), ("D", "12:01", "")]);
    let tt = b.build("A", "D");
    let expected = ("11:00".to_owned(), "08:00–12:00".to_owned(), strings(&["ICE 2 A-D", "RE 1 A-D"]));
    assert_eq!(boxed(&tt, &departing(&tt, "08:00", 60)), Some(expected));
}

/// No window: RE 2 leaves almost three hours after 08:00 and counts, as it
/// arrives within three hours of the earliest arrival (ICE 1, 09:00); RE 3
/// arrives a minute after that, and nothing leaving before 08:00 counts.
// Origin: feature — the time box replaces the departure window, 027e6bb (PR #148); data invented
#[test]
fn a_connection_leaving_long_after_the_time_given_counts_if_it_arrives_in_the_box() {
    let mut b = Builder::new();
    b.trip("RE 0", &[("A", "", "07:59"), ("D", "09:30", "")]);
    b.trip("ICE 1", &[("A", "", "08:00"), ("D", "09:00", "")]);
    b.trip("RE 2", &[("A", "", "10:45"), ("D", "11:59", "")]);
    b.trip("RE 3", &[("A", "", "11:00"), ("D", "12:01", "")]);
    let tt = b.build("A", "D");
    let expected = ("09:00".to_owned(), "08:00–12:00".to_owned(), strings(&["ICE 1 A-D", "RE 2 A-D"]));
    assert_eq!(boxed(&tt, &departing(&tt, "08:00", 180)), Some(expected));
}

/// Arriving by 12:00: RE 2 is the latest departure still getting there by
/// then (10:30), so the box is 09:30–12:00: RE 4 leaves right at its start,
/// RB 3 before it, RE 5 arrives after 12:00.
// Origin: feature — the time box replaces the departure window, 027e6bb (PR #148); data invented
#[test]
fn arriving_by_a_time_the_box_runs_from_the_latest_departure_less_the_tolerance() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "10:00"), ("D", "11:00", "")]);
    b.trip("RE 2", &[("A", "", "10:30"), ("D", "11:55", "")]);
    b.trip("RB 3", &[("A", "", "09:20"), ("D", "10:50", "")]);
    b.trip("RE 4", &[("A", "", "09:30"), ("D", "11:30", "")]);
    b.trip("RE 5", &[("A", "", "11:00"), ("D", "12:05", "")]);
    let tt = b.build("A", "D");
    let expected = ("10:30".to_owned(), "09:30–12:00".to_owned(), strings(&["ICE 1 A-D", "RE 2 A-D", "RE 4 A-D"]));
    assert_eq!(boxed(&tt, &arriving(&tt, "12:00", 60)), Some(expected));
}

/// The latest departure misses no change where one such connection gets
/// there in time (RE 3 at 08:30, not RE 1 at 08:40 missing RE 2 by a
/// minute); only where none does, the one missing a change counts.
// Origin: feature — the time box replaces the departure window, 027e6bb (PR #148); data invented
#[test]
fn arriving_by_a_time_the_latest_departure_misses_a_change_only_if_nothing_else_gets_there() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:40"), ("B", "09:01", "")]);
    b.trip("RE 2", &[("B", "", "09:00"), ("D", "09:30", "")]);
    b.trip("RE 3", &[("A", "", "08:30"), ("D", "09:45", "")]);
    let tt = b.build("A", "D");
    let limits = Limits { missed_by: min(5), ..arriving(&tt, "10:00", 0) };
    let expected = ("08:30".to_owned(), "08:30–10:00".to_owned(), strings(&["RE 1 A-B", "RE 2 B-D", "RE 3 A-D"]));
    assert_eq!(boxed(&tt, &limits), Some(expected));
    let limits = Limits { missed_by: min(5), ..arriving(&tt, "09:40", 0) };
    let expected = ("08:40".to_owned(), "08:40–09:40".to_owned(), strings(&["RE 1 A-B", "RE 2 B-D"]));
    assert_eq!(boxed(&tt, &limits), Some(expected));
}

// Origin: feature — connections bounded by a time box built from the time given, 027e6bb (PR #148); data invented
#[test]
fn the_box_includes_both_ends() {
    let mut b = Builder::new();
    for (label, dep, arr) in
        [("RE 1", "07:59", "08:59"), ("RE 2", "08:00", "09:00"), ("RE 3", "09:00", "10:00"), ("RE 4", "09:01", "10:01")]
    {
        b.trip(label, &[("A", "", dep), ("D", arr, "")]);
    }
    let tt = b.build("A", "D");
    assert_eq!(rides(&tt, &departing(&tt, "08:00", 60)), ["RE 2 A-D", "RE 3 A-D"]);
}

/// Every arrival on the way counts, not only the last: RE 5 and RB 6 get to
/// D at 10:15, so they need 75 minutes above the earliest arrival (RE 2 at
/// 09:00). ICE 1, faster, leaves before 08:00 and sets nothing.
// Origin: feature — connections bounded by a time box built from the time given, 027e6bb (PR #148); data invented
#[test]
fn arrivals_are_at_most_the_tolerance_after_the_earliest_arrival() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "07:50"), ("D", "08:20", "")]);
    b.trip("RE 2", &[("A", "", "08:00"), ("D", "09:00", "")]);
    b.trip("RE 3", &[("A", "", "08:30"), ("D", "09:45", "")]);
    b.trip("RE 4", &[("A", "", "08:40"), ("D", "09:56", "")]);
    b.trip("RE 5", &[("A", "", "09:00"), ("B", "09:30", "")]);
    b.trip("RB 6", &[("B", "", "09:40"), ("D", "10:15", "")]);
    let tt = b.build("A", "D");
    let cases: [(i64, &[&str]); 4] = [
        (0, &["RE 2 A-D"]),
        (45, &["RE 2 A-D", "RE 3 A-D"]),
        (56, &["RE 2 A-D", "RE 3 A-D", "RE 4 A-D"]),
        (75, &["RB 6 B-D", "RE 2 A-D", "RE 3 A-D", "RE 4 A-D", "RE 5 A-B"]),
    ];
    for (extra, expected) in cases {
        let limits = departing(&tt, "08:00", extra);
        assert_eq!(found(&tt, &limits).0, some("09:00"));
        assert_eq!(rides(&tt, &limits), expected, "extra {extra} min");
    }
}

/// The earliest arrival is over connections leaving at the time given or
/// later, ICE 2 too, which leaves later than RE 1; a walk to a train first
/// leaves when the walk starts, and walks may follow walks.
// Origin: feature — connections bounded by a time box built from the time given, 027e6bb (PR #148); data invented
#[test]
fn the_earliest_arrival_counts_connections_leaving_at_the_time_given_or_later() {
    let mut wait_for_later_train = Builder::new();
    wait_for_later_train.trip("RE 1", &[("A", "", "08:00"), ("D", "10:00", "")]);
    wait_for_later_train.trip("ICE 2", &[("A", "", "08:30"), ("D", "09:00", "")]);
    let mut walk_first = Builder::new();
    walk_first.trip("RE 1", &[("A", "", "08:00"), ("D", "09:00", "")]);
    walk_first.walk("A", "A2", 1);
    walk_first.trip("RE 5", &[("A2", "", "08:01"), ("D", "08:31", "")]);
    let mut two_walks = Builder::new();
    two_walks.trip("RE 1", &[("A", "", "08:00"), ("B", "08:20", "")]);
    two_walks.walk("B", "C", 2);
    two_walks.walk("C", "C2", 2);
    two_walks.trip("RE 2", &[("C2", "", "08:30"), ("D", "08:40", "")]);
    two_walks.trip("RE 3", &[("B", "", "08:30"), ("D", "09:00", "")]);
    let mut walk_too_late = Builder::new();
    walk_too_late.trip("RE 1", &[("A", "", "08:00"), ("D", "09:00", "")]);
    walk_too_late.walk("A", "A2", 2);
    walk_too_late.trip("RE 5", &[("A2", "", "08:01"), ("D", "08:31", "")]); // leaving A at 07:59
    let cases: [(Builder, &str, &[&str]); 4] = [
        (wait_for_later_train, "09:00", &["ICE 2 A-D"]),
        (walk_first, "08:31", &["RE 5 A2-D", "wait A2 08:01-08:01", "walk A-A2 08:00"]),
        (walk_too_late, "09:00", &["RE 1 A-D"]),
        (two_walks, "08:40", &["RE 1 A-B", "RE 2 C2-D", "wait C2 08:24-08:30", "walk B-C 08:20", "walk C-C2 08:22"]),
    ];
    for (b, earliest, drawn) in cases {
        let tt = b.build("A", "D");
        assert_eq!(found(&tt, &departing(&tt, "08:00", 0)), (some(earliest), strings(drawn)));
    }
}

/// ICE 2 leaves 10 min late and makes up 6: its live times count.
// Origin: feature — round-based reachability passes replace the enumeration, 30421c0 (PR #144); data invented
#[test]
fn a_train_catching_up_its_delay_counts() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("C", "08:30", "")]);
    b.trip("ICE 2", &[("C", "", "08:21+10"), ("D", "09:21+4", "")]);
    let tt = b.build("A", "D");
    let expected = strings(&["ICE 2 C-D", "RE 1 A-C", "wait C 08:30-08:31"]);
    assert_eq!(found(&tt, &departing(&tt, "08:00", 0)), (some("09:25"), expected));
}

/// Merged data can lack a departure time at a stop in the middle: the train
/// is ridden through it (and can be left there), but not boarded there.
// Origin: feature — written with the exhaustive Rust and web tests, aac781a (no PR); data invented
#[test]
fn a_stop_without_departure_time_is_ridden_through() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:30", ""), ("D", "09:00", "")]);
    b.walk("B", "W", 1);
    let tt = b.build("A", "D");
    assert_eq!(rides(&tt, &limits(&tt, "08:00")), ["RE 1 A-D"]);
    let (a, bb) = (station(&tt, "A"), station(&tt, "B"));
    let fastest = fastest_journeys(&tt).unwrap();
    assert_eq!((fastest[a], fastest[bb]), (Some(min(60)), None));
}

/// Hamburg-Harburg → Hamburg Hbf: ICE 686 may not be boarded at Harburg
/// (IRIS hides its departure there, `hi="1"`), the others may.
// Origin: recorded — IRIS plan boards of Hamburg-Harburg and Hamburg Hbf,
// 24 Oct 2026, 10:00–11:00 (queried 24 Oct 2026); Berlin times.
fn harburg_to_hamburg() -> (Timetable, TripIdx) {
    let mut b = Builder::new();
    let re = b.trip("RE 14508", &[("Harburg", "", "10:43"), ("Hamburg Hbf", "10:56", "")]);
    let ice = b.trip("ICE 686", &[("Harburg", "10:44", "10:46"), ("Hamburg Hbf", "10:57", "")]);
    b.trip("ME 82116", &[("Harburg", "", "10:53"), ("Hamburg Hbf", "11:05", "")]);
    b.access(ice, "Harburg", Access { board: Some(false), alight: Some(true) });
    (b.build("Harburg", "Hamburg Hbf"), re)
}

#[test]
fn the_box_boards_trains_only_where_passengers_may_the_network_anywhere() {
    let (tt, re) = harburg_to_hamburg();
    // Leaving after 10:44 (RE 14508 gone): ICE 686 would arrive first, at
    // 10:57, but may not be boarded at Harburg: the box is built on ME
    // 82116's 11:05. ICE 686 is drawn in it all the same: the page may be
    // told to ignore the rule.
    let both = strings(&["ICE 686 Harburg-Hamburg Hbf", "ME 82116 Harburg-Hamburg Hbf"]);
    assert_eq!(
        boxed(&tt, &departing(&tt, "10:44", 0)),
        Some(("11:05".to_owned(), "10:44–11:05".to_owned(), both.clone()))
    );
    // Arriving by 11:00, the latest departure is RE 14508's 10:43, not ICE 686's 10:46.
    let by_eleven = strings(&["ICE 686 Harburg-Hamburg Hbf", "RE 14508 Harburg-Hamburg Hbf"]);
    assert_eq!(boxed(&tt, &arriving(&tt, "11:00", 0)), Some(("10:43".to_owned(), "10:43–11:00".to_owned(), by_eleven)));
    // So for fallbacks: from Harburg after RE 14508 left.
    let (net, harburg) = (Network::new(&tt).unwrap(), station(&tt, "Harburg"));
    let spread = Spread { extra: min(0), missed_by: min(0) };
    let pieces = from_each(&net, &[(harburg, at("10:44"), re)], &spread).unwrap();
    assert_eq!(drawn(&tt, &pieces.usable()), both);
}

// Origin: recorded — ICE 619, Transitous plan answers for 5 Dec 2026
// (queried 5 Dec 2026): Hamburg Hbf 18:45, Hamburg-Harburg 18:55 with
// drop-off not allowed (southwards it serves Hamburg only for boarding).
// Times UTC.
#[test]
fn the_box_leaves_trains_only_where_passengers_may() {
    let mut b = Builder::new();
    let ice =
        b.trip("ICE 619", &[("Hamburg Hbf", "", "18:45"), ("Harburg", "18:55", "18:57"), ("Bremen Hbf", "19:41", "")]);
    b.access(ice, "Harburg", Access { board: Some(true), alight: Some(false) });
    let tt = b.build("Hamburg Hbf", "Harburg");
    // The only train can't be left at Harburg: no connection.
    assert_eq!(found(&tt, &limits(&tt, "18:40")), (None, Vec::new()));
}

/// A train that may not be left at the destination is ridden past it, to come
/// back on another: the box and the heights agree.
// Origin: recorded — IRIS plan boards of Hamburg Hbf, Hamburg-Harburg and
// Lüneburg, 6 Dec 2026 17:00–19:00 (queried 6 Dec 2026), Berlin time: ICE 683
// Hamburg Hbf 17:01, Harburg 17:11 (arrival hidden: southwards it serves
// Hamburg only for boarding) / 17:13, Lüneburg 17:28 / 17:30; ME 82130
// Lüneburg 17:31, Harburg 17:52. The S-Bahn and the other trains between Hamburg
// Hbf and Harburg are left out: with them the loop is never the fastest.
// Review of PR #157 (comment 4816383870).
#[test]
fn a_train_not_to_be_left_at_the_destination_is_ridden_past_it_and_back() {
    let mut b = Builder::new();
    let ice = b.trip(
        "ICE 683",
        &[
            ("Hamburg Hbf", "", "17:01"),
            ("Harburg", "17:11", "17:13"),
            ("Lüneburg", "17:28", "17:30"),
            ("Hannover Hbf", "18:05", ""),
        ],
    );
    b.access(ice, "Harburg", Access { board: Some(true), alight: Some(false) });
    b.trip("ME 82130", &[("Lüneburg", "", "17:31"), ("Harburg", "17:52", "")]);
    let tt = b.build("Hamburg Hbf", "Harburg");
    assert_eq!(fastest_journeys(&tt).unwrap()[station(&tt, "Hamburg Hbf")], Some(min(51)));
    assert_eq!(
        boxed(&tt, &departing(&tt, "17:00", 0)),
        Some((
            "17:52".to_owned(),
            "17:00–17:52".to_owned(),
            strings(&["ICE 683 Hamburg Hbf-Lüneburg", "ME 82130 Lüneburg-Harburg"])
        ))
    );
}

/// The fastest real remaining journey (the height metric) keeps to the
/// restrictions as the box does.
// Origin: recorded — ICE 686 and RE 14508 Hamburg-Harburg → Hamburg Hbf,
// IRIS plan boards of 24 Oct 2026 (queried 24 Oct 2026), ICE 686's departure
// at Harburg hidden; ICE 619 Hamburg Hbf → Harburg, Transitous for 5 Dec
// 2026 (queried 5 Dec 2026), not to be left at Harburg. Review of PR #157.
#[test]
fn fastest_journeys_board_and_leave_trains_only_where_passengers_may() {
    let mut b = Builder::new();
    let ice = b.trip("ICE 686", &[("Harburg", "10:44", "10:46"), ("Hamburg Hbf", "10:57", "")]);
    b.trip("RE 14508", &[("Harburg", "", "10:43"), ("Hamburg Hbf", "10:56", "")]);
    b.access(ice, "Harburg", Access { board: Some(false), alight: Some(true) });
    let tt = b.build("Harburg", "Hamburg Hbf");
    // Harburg's height from RE 14508's 13 minutes, not ICE 686's 11.
    assert_eq!(fastest_journeys(&tt).unwrap()[station(&tt, "Harburg")], Some(min(13)));

    let mut b = Builder::new();
    let ice =
        b.trip("ICE 619", &[("Hamburg Hbf", "", "18:45"), ("Harburg", "18:55", "18:57"), ("Bremen Hbf", "19:41", "")]);
    b.access(ice, "Harburg", Access { board: Some(true), alight: Some(false) });
    let tt = b.build("Hamburg Hbf", "Harburg");
    // It can't be left at Harburg: from Hamburg Hbf there is no journey.
    assert_eq!(fastest_journeys(&tt).unwrap()[station(&tt, "Hamburg Hbf")], None);
}

/// No limit on changes: the box bounds the time, the page compares changes.
/// RB 1, RB 2 and RB 3 change twice and arrive within ten minutes of ICE 5.
// Origin: feature — connections bounded by a time box built from the time given, 027e6bb (PR #148); data invented
#[test]
fn any_number_of_changes_counts() {
    let mut b = Builder::new();
    b.trip("RB 1", &[("A", "", "08:00"), ("B", "08:30", "")]);
    b.trip("RB 2", &[("B", "", "08:40"), ("C", "09:10", "")]);
    b.trip("RB 3", &[("C", "", "09:20"), ("D", "09:50", "")]);
    b.trip("IC 4", &[("A", "", "08:05"), ("C", "08:50", "")]);
    b.trip("ICE 5", &[("A", "", "08:10"), ("D", "09:40", "")]);
    let tt = b.build("A", "D");
    let expected = ["IC 4 A-C", "ICE 5 A-D", "RB 1 A-B", "RB 2 B-C", "RB 3 C-D"];
    assert_eq!(rides(&tt, &departing(&tt, "08:00", 10)), expected);
}

// Origin: feature — round-based reachability passes replace the enumeration, 30421c0 (PR #144); data invented
#[test]
fn no_connection_means_nothing_found() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("D", "", "08:00"), ("A", "09:00", "")]);
    let tt = b.build("A", "D");
    assert!(connections(&Network::new(&tt).unwrap(), &limits(&tt, "08:00")).unwrap().is_none());
    assert!(connections(&Network::new(&tt).unwrap(), &arriving(&tt, "12:00", 60)).unwrap().is_none());
}

/// A change missed by up to `missed_by` counts: its wait runs back from the
/// arrival to the departure.
// Origin: feature — round-based reachability passes replace the enumeration, 30421c0 (PR #144); data invented
#[test]
fn changes_missed_by_up_to_missed_by_count() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00"), ("B", "08:57+3", "")]); // arrives 09:00
    b.trip("RE 54", &[("B", "", "08:54"), ("D", "09:54", "")]);
    b.trip("RE 55", &[("B", "", "08:55"), ("D", "09:55", "")]);
    b.trip("RE 56", &[("B", "", "08:50+6"), ("D", "09:50+6", "")]); // leaves 08:56
    b.trip("RE 60", &[("B", "", "09:00"), ("D", "10:00", "")]);
    b.trip("RE 61", &[("B", "", "09:01"), ("D", "10:01", "")]);
    let tt = b.build("A", "D");
    let cases: [(i64, &[&str]); 3] = [
        // Any change that works counts, however short.
        (0, &["ICE 1 A-B", "RE 60 B-D", "RE 61 B-D", "wait B 09:00-09:01"]),
        (5, &["ICE 1 A-B", "RE 55 B-D", "RE 56 B-D", "RE 60 B-D", "RE 61 B-D", "wait B 08:55-09:01"]),
        (6, &["ICE 1 A-B", "RE 54 B-D", "RE 55 B-D", "RE 56 B-D", "RE 60 B-D", "RE 61 B-D", "wait B 08:54-09:01"]),
    ];
    for (missed_by, expected) in cases {
        let limits = Limits { missed_by: min(missed_by), ..limits(&tt, "08:00") };
        assert_eq!(found(&tt, &limits).1, expected, "missed by {missed_by}");
    }
}

// Origin: feature — missed changes don't add up on the server either, as in the page, 29123e9 (PR #142); data invented
#[test]
fn missed_changes_dont_add_up_a_train_is_caught_at_most_missed_by_before_the_latest_time_reached() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "08:10"), ("B", "08:20", "")]);
    // Each change missed by 4, but RE 3 leaves C 6 minutes before the connection was at B.
    b.trip("RB 2", &[("B", "", "08:16"), ("C", "08:18", "")]);
    b.trip("RE 3", &[("C", "", "08:14"), ("D", "08:30", "")]);
    // Left 4 minutes before the latest time reached (08:20 at B): still caught.
    b.trip("RE 4", &[("C", "", "08:16"), ("D", "08:40", "")]);
    let tt = b.build("A", "D");
    let limits = Limits { missed_by: min(5), ..limits(&tt, "08:00") };
    assert_eq!(rides(&tt, &limits), ["ICE 1 A-B", "RB 2 B-C", "RE 4 C-D"]);
}

/// RB 2 and RB 5 both get to C at 08:38 on the second train, but over B the
/// connection has been at 08:40 already (ICE 1, then RB 2 missed by 4): RE 6
/// at 08:34 is gone for it. Over E it hasn't, and catches RE 6, missed by 4.
/// Having reached an earlier time is better, so that way to C is kept.
// Origin: mutant — kills `Head::beats` survivor in reach, 30421c0 (PR #144); data invented
#[test]
fn of_two_ways_to_a_place_with_the_same_trains_the_one_that_reached_an_earlier_time_catches_more() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00"), ("B", "08:40", "")]);
    b.trip("RB 2", &[("B", "", "08:36"), ("C", "08:38", "")]);
    b.trip("RE 4", &[("A", "", "08:00"), ("E", "08:10", "")]);
    b.trip("RB 5", &[("E", "", "08:12"), ("C", "08:38", "")]);
    b.trip("RE 6", &[("C", "", "08:34"), ("D", "09:00", "")]);
    let tt = b.build("A", "D");
    let limits = Limits { missed_by: min(5), ..limits(&tt, "08:00") };
    assert_eq!(rides(&tt, &limits), ["RB 5 E-C", "RE 4 A-E", "RE 6 C-D"]);
}

/// A connection may pass a station twice (RB 2 back through B, which RB 1
/// passed), but never comes back to the origin (RB 3, which only sets down
/// there).
// Origin: feature — round-based reachability passes replace the enumeration, 30421c0 (PR #144); data invented
#[test]
fn a_connection_may_pass_a_station_twice_but_never_the_origin() {
    let mut b = Builder::new();
    b.trip("RB 1", &[("A", "", "08:00"), ("B", "08:30", "08:31"), ("C", "09:00", "")]);
    b.trip("RB 2", &[("C", "", "09:10"), ("B", "09:40", "09:41"), ("D", "10:10", "")]);
    b.trip("RB 3", &[("B", "", "08:40"), ("A", "09:00", ""), ("D", "09:30", "")]);
    let tt = b.build("A", "D");
    let expected = ["RB 1 A-C", "RB 2 C-D", "wait B 08:30-09:41", "wait C 09:00-09:10"];
    assert_eq!(found(&tt, &limits(&tt, "08:00")).1, expected);
}

/// A walk may take several footpaths in a row, the shortest way: B to B4
/// over B3 (5 min), not over B2 (6 min). Never one taking less than no time.
// Origin: feature — round-based reachability passes replace the enumeration, 30421c0 (PR #144); data invented
#[test]
fn walks_may_follow_walks_the_shortest_way() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:30", "")]);
    b.walk("B", "B2", 5);
    b.trip("RE 2", &[("B2", "", "08:40"), ("D", "09:10", "")]);
    b.walk("B", "B3", 3);
    b.walk("B3", "B4", 2);
    b.walk("B2", "B4", 1);
    b.walk("B4", "B5", -1);
    b.trip("RE 3", &[("B4", "", "08:45"), ("D", "09:05", "")]);
    b.trip("RE 6", &[("B5", "", "08:34"), ("D", "08:50", "")]);
    b.trip("RE 4", &[("A", "", "08:02"), ("C", "08:20", "")]);
    b.walk("C", "D", 15);
    let tt = b.build("A", "D");
    let expected = [
        "RE 1 A-B",
        "RE 2 B2-D",
        "RE 3 B4-D",
        "RE 4 A-C",
        "wait B2 08:35-08:40",
        "wait B4 08:35-08:45",
        "walk B-B2 08:30",
        "walk B-B3 08:30",
        "walk B3-B4 08:33",
        "walk C-D 08:20",
    ];
    assert_eq!(found(&tt, &limits(&tt, "08:00")), (some("08:35"), strings(&expected)));
}

/// RE 1 straight to D in 60 min, or RE 2 to C and a 21-minute walk: one minute later.
fn direct_or_walk() -> Timetable {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("D", "09:00", "")]);
    b.trip("RE 2", &[("A", "", "08:00"), ("C", "08:40", "")]);
    b.walk("C", "D", 21);
    b.build("A", "D")
}

// Origin: feature — connections bounded by a time box built from the time given, 027e6bb (PR #148); data invented
#[test]
fn a_walk_into_the_destination_arrives_when_it_ends() {
    let tt = direct_or_walk();
    for (extra, expected) in [(0, &["RE 1 A-D"][..]), (1, &["RE 1 A-D", "RE 2 A-C", "walk C-D 08:40"])] {
        assert_eq!(found(&tt, &departing(&tt, "08:00", extra)).1, expected, "extra {extra}");
    }
}

// Origin: feature — no panic paths outside tests, e51b80d (no PR); data invented
#[test]
fn extreme_limits_saturate_instead_of_overflowing() {
    let tt = direct_or_walk();
    let all = strings(&["RE 1 A-D", "RE 2 A-C", "walk C-D 08:40"]);
    let extreme =
        |at| Limits { at, extra: SignedDuration::MAX, missed_by: SignedDuration::MAX, ..limits(&tt, "08:00") };
    assert_eq!(found(&tt, &extreme(At::Departure(at("08:00")))), (some("09:00"), all.clone()));
    assert_eq!(found(&tt, &extreme(At::Departure(Timestamp::MIN))), (some("09:00"), all.clone()));
    assert_eq!(found(&tt, &extreme(At::Arrival(Timestamp::MAX))), (some("08:00"), all));
}

// Origin: feature — no panic paths outside tests, e51b80d (no PR); data invented
#[test]
fn a_walk_too_long_to_end_is_never_taken() {
    let mut tt = direct_or_walk();
    for fp in &mut tt.footpaths {
        fp.duration = SignedDuration::MAX;
    }
    assert_eq!(found(&tt, &limits(&tt, "08:00")).1, ["RE 1 A-D"]);
    // Walking all the way: as long as the walk.
    assert_eq!(fastest_journeys(&tt).unwrap()[station(&tt, "C")], Some(SignedDuration::MAX));
}

// Origin: feature — no panic paths outside tests, e51b80d (no PR); data invented
#[test]
fn a_timetable_referring_to_a_missing_station_is_an_error() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("D", "09:00", "")]);
    let mut tt = b.build("A", "D");
    tt.trips[0].calls[0].station = StationIdx(99);
    assert_eq!(Network::new(&tt).err().map(|e| e.to_string()), Some("no station 99 in the timetable".to_owned()));
}

// Origin: feature — written with the exhaustive Rust and web tests, aac781a (no PR); data invented
#[test]
fn cancelled_stops_are_ridden_through_but_not_boarded_or_left() {
    let mut b = Builder::new();
    let ice =
        b.trip("ICE 1", &[("A", "", "08:00"), ("B", "08:30", "08:31"), ("C", "09:00", "09:01"), ("D", "09:30", "")]);
    b.cancel(ice, "B");
    b.trip("RE 2", &[("B", "", "08:45"), ("D", "09:20", "")]);
    let re3 = b.trip("RE 3", &[("A", "", "08:01"), ("D", "09:00", "")]);
    b.cancel(re3, "A");
    let re7 = b.trip("RE 7", &[("A", "", "08:03"), ("D", "08:50", "")]);
    b.cancel(re7, "D");
    let tt = b.build("A", "D");
    assert_eq!(found(&tt, &limits(&tt, "08:00")), (some("09:30"), strings(&["ICE 1 A-D"])));
}

/// No detour rule: ICE 774 to Frankfurt or Kassel and on with ICE 772, which
/// could have been boarded at the start, counts too.
// Origin: feature — round-based reachability passes replace the enumeration, 30421c0 (PR #144); data invented (real line names Mannheim–Hamburg, hand-made times)
#[test]
fn detours_count() {
    type Stop = (&'static str, &'static str);
    let mut b = Builder::new();
    let stops = |dep, fra: Stop, kassel: Stop, end: (&'static str, &'static str, &'static str)| {
        [("Mannheim", "", dep), ("Frankfurt", fra.0, fra.1), ("Kassel", kassel.0, kassel.1), end]
    };
    b.trip("ICE 774", &stops("08:00", ("08:40", "08:45"), ("10:00", "10:02"), ("Berlin", "12:00", "")));
    b.trip("ICE 772", &stops("08:30", ("09:10", "09:15"), ("10:30", "10:32"), ("Hamburg", "12:00", "")));
    b.trip("ICE 770", &stops("07:50", ("08:30", "08:35"), ("10:20", "10:22"), ("Hamburg", "12:10", "")));
    let tt = b.build("Mannheim", "Hamburg");
    let limits = limits(&tt, "08:00");
    assert_eq!(rides(&tt, &limits), ["ICE 770 Kassel-Hamburg", "ICE 772 Mannheim-Hamburg", "ICE 774 Mannheim-Kassel"]);
    assert_eq!(waits(&tt, &limits), ["wait Frankfurt 08:40-09:15", "wait Kassel 10:00-10:32"]);
}

/// RNV 4 → S 1 changing at Ludwigshafen Hbf or at Ludwigshafen Mitte: both drawn.
// Origin: feature — round-based reachability passes replace the enumeration, 30421c0 (PR #144); data invented
#[test]
fn same_trains_changing_at_different_stations_are_all_drawn() {
    let mut b = Builder::new();
    b.trip(
        "RNV 4",
        &[
            ("Bad Dürkheim", "", "08:00"),
            ("Lu Hbf", "08:20", "08:21"),
            ("Lu Mitte", "08:24", "08:25"),
            ("Mannheim", "08:30", ""),
        ],
    );
    b.trip("S 1", &[("Lu Hbf", "", "08:30"), ("Lu Mitte", "08:33", "08:34"), ("Heidelberg", "09:00", "")]);
    let tt = b.build("Bad Dürkheim", "Heidelberg");
    let expected = [
        "RNV 4 Bad Dürkheim-Lu Mitte",
        "S 1 Lu Hbf-Heidelberg",
        "wait Lu Hbf 08:20-08:30",
        "wait Lu Mitte 08:24-08:34",
    ];
    assert_eq!(found(&tt, &limits(&tt, "08:00")).1, expected);
}

/// RE 2 gets to C at 08:30 too, as RE 1 does: changing onto it there is a
/// change like any other, its wait drawn, though for those on RE 2 it is
/// staying on.
// Origin: mutant — kills `left_at -> Ok(vec![])`, 30421c0 (PR #144); data invented
#[test]
fn changing_onto_a_train_arriving_with_the_one_left_draws_the_wait() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("C", "08:30", "")]);
    b.trip("RE 2", &[("B", "", "08:05"), ("C", "08:30", "08:35"), ("D", "09:00", "")]);
    let tt = b.build("A", "D");
    let expected = ["RE 1 A-C", "RE 2 C-D", "wait C 08:30-08:35"];
    assert_eq!(found(&tt, &limits(&tt, "08:00")), (some("09:00"), strings(&expected)));
}

/// Staying on RE 2 at C is no change, so no wait is drawn there, although
/// RE 3 gets to C at the same time: only after stopping at the destination,
/// where every connection on it ends.
// Origin: mutant — kills `left_at`'s ride-end mutant, 30421c0 (PR #144); data invented
#[test]
fn staying_on_a_train_is_no_change_even_where_a_train_past_the_destination_arrives() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:05", "")]);
    b.trip("RE 2", &[("B", "", "08:10"), ("C", "08:50", "08:52"), ("D", "09:20", "")]);
    b.trip("RE 3", &[("A", "", "08:00"), ("D", "08:30", "08:31"), ("C", "08:50", "")]);
    let tt = b.build("A", "D");
    let expected = ["RE 1 A-B", "RE 2 B-D", "RE 3 A-D", "wait B 08:05-08:10"];
    assert_eq!(found(&tt, &limits(&tt, "08:00")), (some("08:30"), strings(&expected)));
}

/// Missed connections count even when nothing else gets there.
// Origin: feature — round-based reachability passes replace the enumeration, 30421c0 (PR #144); data invented
#[test]
fn missed_connections_count_when_they_are_all_there_is() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00"), ("B", "08:57+3", "")]);
    b.trip("RE 2", &[("B", "", "08:58"), ("D", "09:30", "")]);
    let tt = b.build("A", "D");
    for (missed_by, expected) in [(0, (None, &[][..])), (2, (some("09:30"), &["ICE 1 A-B", "RE 2 B-D"]))] {
        let limits = Limits { missed_by: min(missed_by), ..departing(&tt, "08:00", 0) };
        assert_eq!((found(&tt, &limits).0, rides(&tt, &limits)), (expected.0, strings(expected.1)), "{missed_by}");
    }
}

/// Missing a change, a connection can get to the destination before it
/// leaves: RE 1 leaves A at 09:05 and gets to B then (times squeezed by
/// delays), RB 2 left B at 08:59 (missed by 6) and gets to D at 08:59. The
/// box is built on when a connection has arrived everywhere on the way (here
/// at B, 09:05), as it holds only those that have: leaving after 09:00 it is
/// 09:00–09:05, which holds both trains, not 09:00–08:59, which holds
/// nothing. Arriving by 08:59, the connection leaving at 09:05 is none.
// Origin: bug — proptest seed in proptest-regressions/reach_tests.txt,
// inverted time box (09:05–08:59), 027e6bb; data generated.
#[test]
fn the_box_is_built_on_when_a_connection_has_arrived_everywhere_also_missing_a_change() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:52+13"), ("B", "08:52+13", "")]);
    b.trip("RB 2", &[("B", "", "08:44+15"), ("D", "08:44+15", "")]);
    let tt = b.build("A", "D");
    let leaving = Limits { missed_by: min(6), ..departing(&tt, "09:00", 0) };
    let expected = ("09:05".to_owned(), "09:00–09:05".to_owned(), strings(&["RB 2 B-D", "RE 1 A-B"]));
    assert_eq!(boxed(&tt, &leaving), Some(expected));
    let arriving = Limits { missed_by: min(6), ..arriving(&tt, "08:59", 0) };
    assert_eq!(boxed(&tt, &arriving), None);
}

/// When only missed connections exist, the earliest arrival is the earliest
/// of those, not a trip that reaches D, leaves it again (on through, on foot,
/// on another train) to C and comes back on RB 3, "earlier": nothing leaves
/// the destination. Passing it where the train doesn't stop, it comes back
/// for real (RB 4, at 09:20, no change missed).
// Origin: feature — round-based reachability passes replace the enumeration, 30421c0 (PR #144); data invented
#[test]
fn nothing_leaves_the_destination() {
    for how in ["on through", "on foot", "on another train", "through a cancelled stop"] {
        let mut b = Builder::new();
        b.trip("RE 1", &[("A", "", "08:30"), ("B", "08:50", "")]);
        // RB 2 is missed by 2 at B.
        if how == "on through" {
            b.trip("RB 2", &[("B", "", "08:48"), ("D", "09:24", "09:24"), ("C", "09:25", "")]);
        } else {
            b.trip("RB 2", &[("B", "", "08:48"), ("D", "09:24", "")]);
        }
        if how == "on foot" {
            b.walk("D", "C", 1);
        }
        if how == "on another train" {
            b.trip("RB 4", &[("D", "", "09:24"), ("C", "09:25", "")]);
        }
        if how == "through a cancelled stop" {
            let rb4 = b.trip("RB 4", &[("B", "", "08:50"), ("D", "09:00", "09:00"), ("C", "09:05", "")]);
            b.cancel(rb4, "D");
        }
        b.trip("RB 3", &[("C", "", "09:19"), ("D", "09:20", "")]);
        let tt = b.build("A", "D");
        let limits = Limits { missed_by: min(7), ..departing(&tt, "08:30", 0) };
        let expected = if how == "through a cancelled stop" {
            (some("09:20"), strings(&["RB 3 C-D", "RB 4 B-C", "RE 1 A-B"]))
        } else {
            (some("09:24"), strings(&["RB 2 B-D", "RE 1 A-B"]))
        };
        assert_eq!((found(&tt, &limits).0, rides(&tt, &limits)), expected, "{how}");
    }
}

/// RE 1, RB 3 and RB 2 get to D at 08:40, RB 2 back through X, where it
/// doesn't stop (cancelled) and where RE 1 left the connection: a station
/// passed is no station visited, so that is the earliest arrival, not RE 4
/// and a walk at 09:00. With missed changes going back in time, RB 6, RB 7
/// and RB 5 would get to D at 08:41, back through C; but RB 5 leaves B 11 min
/// before the latest time reached, more than the 7 a change may be missed by.
// Origin: feature — connections bounded by a time box built from the time given, 027e6bb (PR #148); data invented
#[test]
fn the_earliest_arrival_may_pass_a_station_twice() {
    let back_through_a_cancelled_stop = || {
        let mut b = Builder::new();
        b.trip("RE 1", &[("A", "", "08:00"), ("X", "08:10", "")]);
        b.trip("RB 3", &[("X", "", "08:15"), ("Y", "08:20", "")]);
        let rb2 = b.trip("RB 2", &[("Y", "", "08:25"), ("X", "08:30", "08:30"), ("D", "08:40", "")]);
        b.cancel(rb2, "X");
        b.trip("RE 4", &[("A", "", "08:00"), ("B", "08:50", "")]);
        b.walk("B", "D", 10);
        b
    };
    let back_in_time = || {
        let mut b = Builder::new();
        b.trip("RB 6", &[("A", "", "08:34"), ("C", "08:52", "")]);
        b.trip("RB 7", &[("C", "", "08:45"), ("B", "08:45", "")]);
        b.trip("RB 5", &[("B", "", "08:41"), ("C", "08:41", "08:41"), ("D", "08:41", "")]);
        b
    };
    // (timetable, missed by, extra time, earliest arrival, drawn trains)
    let cases = [
        (back_through_a_cancelled_stop(), 0, 0, some("08:40"), &["RB 2 Y-D", "RB 3 X-Y", "RE 1 A-X"][..]),
        (back_through_a_cancelled_stop(), 0, 20, some("08:40"), &["RB 2 Y-D", "RB 3 X-Y", "RE 1 A-X", "RE 4 A-B"]),
        (back_in_time(), 7, 0, None, &[]),
    ];
    for (b, missed_by, extra, earliest, expected) in cases {
        let tt = b.build("A", "D");
        let limits = Limits { missed_by: min(missed_by), ..departing(&tt, "08:00", extra) };
        assert_eq!((found(&tt, &limits).0, rides(&tt, &limits)), (earliest, strings(expected)), "{expected:?}");
    }
}

/// The last train may leave right at the box's end when its live times are
/// squeezed (+10/+6): RE 2 leaves and arrives 08:30, the earliest arrival.
// Origin: feature — connections bounded by a time box built from the time given, 027e6bb (PR #148); data invented
#[test]
fn a_train_leaving_at_the_end_of_the_box_still_counts() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:30", "")]);
    b.trip("RE 2", &[("B", "", "08:20+10"), ("D", "08:24+6", "")]);
    let tt = b.build("A", "D");
    let expected = strings(&["RE 1 A-B", "RE 2 B-D", "wait B 08:30-08:30"]);
    assert_eq!(found(&tt, &departing(&tt, "08:00", 0)), (some("08:30"), expected));
}

/// The walk to W ends right at the box's end (ICE 1 at 08:30, and 30
/// minutes): RB 3, left 3 minutes before, still gets to D by then, missed by 3.
// Origin: feature — connections bounded by a time box built from the time given, 027e6bb (PR #148); data invented
#[test]
fn a_walk_ending_at_the_end_of_the_box_still_counts() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00"), ("D", "08:30", "")]);
    b.trip("RE 2", &[("A", "", "08:00"), ("B", "08:50", "")]);
    b.walk("B", "W", 10);
    b.trip("RB 3", &[("W", "", "08:57"), ("D", "09:00", "")]);
    let tt = b.build("A", "D");
    let limits = Limits { missed_by: min(5), ..departing(&tt, "08:00", 30) };
    let expected = ["ICE 1 A-D", "RB 3 W-D", "RE 2 A-B", "wait W 08:57-09:00", "walk B-W 08:50"];
    assert_eq!(found(&tt, &limits), (some("08:30"), strings(&expected)));
}

/// From Q, RB 4 at 09:00 arrives after ICE 3 at 09:10: waiting is faster,
/// so arriving at Q 08:50 (RE 5 from V) the best is 09:40.
// Origin: mutant — kills a surviving reach mutant (not named in the commit), afbfda22 (pre-PR); data invented
#[test]
fn fastest_journeys_wait_for_a_later_faster_train() {
    let mut b = Builder::new();
    b.trip("ICE 3", &[("Q", "", "09:10"), ("D", "09:40", "")]);
    b.trip("RB 4", &[("Q", "", "09:00"), ("D", "10:00", "")]);
    b.trip("RE 5", &[("V", "", "08:20"), ("Q", "08:50", "")]);
    let tt = b.build("V", "D");
    let fastest = fastest_journeys(&tt).unwrap();
    assert_eq!((fastest[station(&tt, "V")], fastest[station(&tt, "Q")]), (Some(min(80)), Some(min(30))));
}

/// Rides taking no time at 09:00, scanned in an order where ICE 1 passing P
/// → Q comes before RE 2 Q → D that it leads onto: a second pass finds that
/// ICE 1 from V gets to D at 09:00, not by RB 3 at 09:40.
// Origin: mutant — kills a surviving reach mutant (not named in the commit), afbfda22 (pre-PR); data invented
#[test]
fn fastest_journeys_settle_rides_taking_no_time() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("V", "", "08:30"), ("P", "09:00", ""), ("Q", "09:00", "")]);
    b.trip("RE 2", &[("Q", "", "08:50+10"), ("D", "08:55+5", "")]);
    b.trip("RB 3", &[("Q", "", "09:10"), ("D", "09:40", "")]);
    let tt = b.build("V", "D");
    let fastest = fastest_journeys(&tt).unwrap();
    let at_station = |name| fastest[station(&tt, name)];
    assert_eq!((at_station("V"), at_station("P"), at_station("Q")), (Some(min(30)), None, Some(SignedDuration::ZERO)));
}

/// Walks of more than one footpath count as connections do: RE 1 to Z, a walk
/// over M to H, ICE 2 from there is faster than RB 3 straight; from W, the
/// only way is a walk over M to H and ICE 2.
// Origin: bug — fastest_journeys took one footpath at a time, hunter review round 790 on PR #144, 30421c0; data invented
#[test]
fn fastest_journeys_walk_over_more_than_one_footpath() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("V", "", "08:00"), ("Z", "08:30", "")]);
    b.trip("ICE 2", &[("H", "", "08:45"), ("D", "09:45", "")]);
    b.trip("RB 3", &[("V", "", "08:00"), ("D", "11:00", "")]);
    b.walk("Z", "M", 5);
    b.walk("M", "H", 5);
    b.walk("W", "M", 3);
    let tt = b.build("V", "D");
    let fastest = fastest_journeys(&tt).unwrap();
    assert_eq!((fastest[station(&tt, "V")], fastest[station(&tt, "W")]), (Some(min(105)), Some(min(68))));
}

/// The smaller value wins, and only a smaller one counts as better.
// Origin: mutant — kills `< → >` in improve (cargo-mutants on PR #144), which otherwise only hangs a property test, 30421c0; data invented
#[test]
fn improve_keeps_the_smaller_value() {
    let mut slot = Some(5);
    assert_eq!((improve(&mut slot, 7), slot), (false, Some(5)));
    assert_eq!((improve(&mut slot, 5), slot), (false, Some(5)));
    assert_eq!((improve(&mut slot, 3), slot), (true, Some(3)));
    let mut empty = None;
    assert_eq!((improve(&mut empty, 9), empty), (true, Some(9)));
}

/// The shortest walk takes the detour over two footpaths when it is shorter.
// Origin: mutant — kills `< → >` in shortest_walks (cargo-mutants on PR #144), which otherwise only hangs on cycles, 30421c0; data invented
#[test]
fn shortest_walks_take_the_shorter_detour() {
    let mut b = Builder::new();
    b.walk("A", "B", 5);
    b.walk("A", "C", 1);
    b.walk("C", "B", 1);
    let tt = b.build("A", "B");
    let mut out: PerStation<Vec<(FootpathIdx, StationIdx, SignedDuration)>> = tt.per_station(Vec::new());
    for (i, fp) in tt.footpaths.iter().enumerate() {
        out.get_mut(fp.from).unwrap().push((FootpathIdx(i), fp.to, fp.duration));
    }
    let walks = shortest_walks(&out, station(&tt, "A")).unwrap();
    assert_eq!(
        (walks.get(&station(&tt, "A")), walks.get(&station(&tt, "B")), walks.get(&station(&tt, "C"))),
        (Some(&SignedDuration::ZERO), Some(&min(2)), Some(&min(1)))
    );
}

/// A walk from the origin to a nearby stop and a train from there: Göteborg
/// Central to the bus terminal next door. It leaves when the walk starts,
/// and counts in the box from then. Walks may follow walks from the origin
/// too, but a walk straight to the destination is no connection.
// Origin: feature — connections may start with a walk, 5b4a1b8 (no PR); data invented
#[test]
fn connections_can_start_with_a_walk() {
    let mut b = Builder::new();
    b.walk("A", "T", 5);
    b.trip("Bus 1", &[("T", "", "08:05"), ("D", "09:00", "")]);
    b.trip("Bus 2", &[("T", "", "08:04"), ("D", "08:59", "")]); // leaving A at 07:59
    b.trip("RE 3", &[("A", "", "08:10"), ("T", "08:15", "08:16"), ("D", "09:10", "")]);
    let tt = b.build("A", "D");
    // Bus 1 arrives first; walking to RE 3's stop at T leaves at 08:11.
    let expected =
        ["Bus 1 T-D", "RE 3 A-D", "wait T 08:05-08:05", "wait T 08:16-08:16", "walk A-T 08:00", "walk A-T 08:11"];
    assert_eq!(found(&tt, &limits(&tt, "08:00")), (some("09:00"), strings(&expected)));

    // Bus 5 is two walks away (A-T-U), Bus 4 too (A-T-T2); after RE 3 reaches
    // T at 08:20 a walk doesn't start the clock again (Bus 4 has left by then).
    let mut b = Builder::new();
    b.walk("A", "T", 5);
    b.walk("T", "U", 2);
    b.trip("Bus 5", &[("U", "", "08:10"), ("D", "09:00", "")]);
    b.trip("RE 3", &[("A", "", "08:10"), ("T", "08:20", ""), ("D2", "09:20", "")]);
    b.walk("T", "T2", 2);
    b.trip("Bus 4", &[("T2", "", "08:15"), ("D", "09:05", "")]);
    b.trip("RE 9", &[("A", "", "08:00"), ("D", "10:00", "")]);
    let tt = b.build("A", "D");
    let expected = [
        "Bus 4 T2-D",
        "Bus 5 U-D",
        "RE 9 A-D",
        "wait T2 08:15-08:15",
        "wait U 08:10-08:10",
        "walk A-T 08:03",
        "walk A-T 08:08",
        "walk T-T2 08:13",
        "walk T-U 08:08",
    ];
    assert_eq!(found(&tt, &limits(&tt, "08:00")), (some("09:00"), strings(&expected)));

    // A walk straight to the destination is no connection, nor two.
    let mut b = Builder::new();
    b.walk("A", "D", 5);
    b.walk("A", "M", 1);
    b.walk("M", "D", 1);
    b.trip("RE 1", &[("A", "", "08:05"), ("D", "09:00", "")]);
    let tt = b.build("A", "D");
    assert_eq!(found(&tt, &limits(&tt, "08:00")), (some("09:00"), strings(&["RE 1 A-D"])));
}

/// Fallbacks from two places at once, each in its own box: from B after
/// 08:30, RE 2 arrives first (09:00) and RE 3, 70 minutes after it, counts,
/// RE 7 doesn't; from C after 08:00, RB 4, RB 5 and RB 6 (three trains, back
/// through C, where RB 5 only sets down) arrive first (08:50), and RE 8 by
/// 70 minutes after that, also after RB 4 and RB 5 back to C (a fallback
/// may come back to where it started).
// Origin: feature — connections bounded by a time box built from the time given, 027e6bb (PR #148); data invented
#[test]
fn from_each_bounds_each_source_by_its_own_earliest_arrival() {
    let mut b = Builder::new();
    b.trip("RE 2", &[("B", "", "08:40"), ("D", "09:00", "")]);
    b.trip("RE 3", &[("B", "", "08:50"), ("D", "10:10", "")]);
    b.trip("RE 7", &[("B", "", "08:45"), ("D", "10:30", "")]); // too late
    b.trip("RB 4", &[("C", "", "08:10"), ("E", "08:20", "")]);
    b.trip("RB 5", &[("E", "", "08:25"), ("C", "08:30", ""), ("F", "08:40", "")]);
    b.trip("RB 6", &[("F", "", "08:45"), ("D", "08:50", "")]);
    b.trip("RE 8", &[("C", "", "09:00"), ("D", "10:00", "")]);
    let tt = b.build("A", "D");
    let net = Network::new(&tt).unwrap();
    let (bs, cs) = (station(&tt, "B"), station(&tt, "C"));
    let spread = Spread { extra: min(70), missed_by: min(0) };
    // The train missed there: needed by no earliest arrival.
    let missed = TripIdx(0);
    let pieces = from_each(&net, &[(bs, at("08:30"), missed), (cs, at("08:00"), missed)], &spread).unwrap();
    let expected = [
        "RB 4 C-E",
        "RB 5 E-F",
        "RB 6 F-D",
        "RE 2 B-D",
        "RE 3 B-D",
        "RE 8 C-D",
        "wait C 08:30-09:00",
        "wait E 08:20-08:25",
        "wait F 08:40-08:45",
    ];
    assert_eq!(drawn(&tt, &pieces.usable()), expected);
}

/// Two sources at one station: a departure counts in the box of each source
/// leaving before it, the latest end of those. From A after 08:00 RE 1
/// arrives first (09:00), so RE 3 (09:40) is out of that box; from A after
/// 08:20 RE 2 does (09:30), and RE 3, leaving after 08:20, is in its box.
// Origin: feature — connections bounded by a time box built from the time given, 027e6bb (PR #148); data invented
#[test]
fn from_each_holds_a_departure_in_the_boxes_of_the_sources_before_it() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:10"), ("D", "09:00", "")]);
    b.trip("RE 2", &[("A", "", "08:25"), ("D", "09:30", "")]);
    b.trip("RE 3", &[("A", "", "08:30"), ("D", "09:40", "")]);
    b.trip("RE 4", &[("A", "", "08:05"), ("D", "09:35", "")]);
    let tt = b.build("A", "D");
    let net = Network::new(&tt).unwrap();
    let a = station(&tt, "A");
    let spread = Spread { extra: min(10), missed_by: min(0) };
    // The train missed there: needed by no earliest arrival.
    let missed = TripIdx(0);
    let both = from_each(&net, &[(a, at("08:00"), missed), (a, at("08:20"), missed)], &spread).unwrap();
    assert_eq!(drawn(&tt, &both.usable()), ["RE 1 A-D", "RE 2 A-D", "RE 3 A-D"]);
    let first = from_each(&net, &[(a, at("08:00"), missed)], &spread).unwrap();
    assert_eq!(drawn(&tt, &first.usable()), ["RE 1 A-D"]);
}

/// Fallbacks may miss changes like the list: from B after 08:30, X to C and
/// Z on, missing it by 2 minutes, arrives at 09:00 and is drawn; Y (10:10,
/// every change made) is the earliest arrival the box is built on, as for
/// the list, so it isn't lost to the earlier missed one.
// Origin: feature — fallbacks may miss changes like the list, decided with the user, 2910f79; data invented.
#[test]
fn from_each_draws_missed_changes_and_builds_the_box_on_the_earliest_made() {
    let mut b = Builder::new();
    b.trip("X", &[("B", "", "08:40"), ("C", "08:50", "")]);
    b.trip("Z", &[("C", "", "08:48"), ("D", "09:00", "")]);
    b.trip("Y", &[("B", "", "08:45"), ("D", "10:10", "")]);
    let tt = b.build("A", "D");
    let net = Network::new(&tt).unwrap();
    let spread = Spread { extra: min(60), missed_by: min(5) };
    // The train missed there: needed by no earliest arrival.
    let pieces = from_each(&net, &[(station(&tt, "B"), at("08:30"), TripIdx(0))], &spread).unwrap();
    assert_eq!(drawn(&tt, &pieces.usable()), ["X B-C", "Y B-D", "Z C-D", "wait C 08:48-08:50"]);
}

// ---------------------------------------------------------------------------
// The reference: every connection, by brute force

/// A piece of the connection being built.
#[derive(Clone, Copy)]
enum Piece {
    Ride(TripIdx, usize, usize),
    Wait(StationIdx, Timestamp, Timestamp),
    Walk(FootpathIdx, Timestamp),
}

/// The train a change missed, and its departure where the plan boards it:
/// never caught, as the page's search has it (`missed` in web/raptor.ts):
/// never boarded there or at a stop before, nor further on as a missed
/// change; further on by its departure there, having overtaken it, it may be.
type Missed = (TripIdx, Timestamp);

/// Every connection the rules allow, by plain depth-first search: no
/// indexes, no rounds, no dominance. What they use, and when each leaves and
/// arrives. Boarding the same call of a train again with the same latest
/// time reached repeats a state: what follows is what followed the first
/// time, so a connection repeating a state twice adds nothing one repeating
/// it once doesn't (whose loop is drawn); it is cut there, which keeps the
/// search finite without a limit on changes.
struct Brute<'a> {
    tt: &'a Timetable,
    /// Never back here.
    origin: Option<StationIdx>,
    missed_by: SignedDuration,
    /// Never caught: see [`Missed`].
    missed: Option<Missed>,
    /// Shortest walks between stations (Floyd–Warshall).
    walk: Vec<Vec<Option<SignedDuration>>>,
    stack: Vec<Piece>,
    /// The boardings on the way so far, with the latest time reached.
    boarded: Vec<(TripIdx, usize, Timestamp)>,
    pieces: Pieces,
    /// Per connection: when it leaves, the latest time it has reached at the
    /// destination, by which it has arrived everywhere on the way (the
    /// generated trains never run backwards, so a stop passed is reached no
    /// later than the next), and when it arrives there (earlier than the
    /// latest time reached only after a missed change).
    journeys: Vec<(Timestamp, Timestamp, Timestamp)>,
}

impl<'a> Brute<'a> {
    fn new(
        tt: &'a Timetable,
        origin: Option<StationIdx>,
        (missed_by, missed): (SignedDuration, Option<Missed>),
    ) -> Self {
        let n = tt.stations.len();
        let mut walk = vec![vec![None; n]; n];
        for (s, row) in walk.iter_mut().enumerate() {
            row[s] = Some(SignedDuration::ZERO);
        }
        for fp in tt.footpaths.iter().filter(|fp| Self::walkable(tt, origin, fp)) {
            let w = &mut walk[fp.from.0][fp.to.0];
            *w = Some(w.map_or(fp.duration, |d: SignedDuration| d.min(fp.duration)));
        }
        for k in 0..n {
            for i in 0..n {
                for j in 0..n {
                    if let (Some(a), Some(b)) = (walk[i][k], walk[k][j]) {
                        walk[i][j] = Some(walk[i][j].map_or(a + b, |d| d.min(a + b)));
                    }
                }
            }
        }
        Self {
            tt,
            origin,
            missed_by,
            missed,
            walk,
            stack: Vec::new(),
            boarded: Vec::new(),
            pieces: Pieces::default(),
            journeys: Vec::new(),
        }
    }

    fn walkable(tt: &Timetable, origin: Option<StationIdx>, fp: &crate::timetable::Footpath) -> bool {
        fp.from != tt.destination && Some(fp.to) != origin && fp.duration >= SignedDuration::ZERO
    }

    /// Every shortest walk from `a` to `b`, as footpaths with when each starts after leaving `a`.
    fn walks(&self, a: StationIdx, b: StationIdx) -> Vec<Vec<(FootpathIdx, SignedDuration)>> {
        let Some(total) = self.walk[a.0][b.0] else { return Vec::new() };
        let mut out = Vec::new();
        let mut path = Vec::new();
        self.walks_on(a, b, total, SignedDuration::ZERO, &mut path, &mut out);
        out
    }

    fn walks_on(
        &self,
        at: StationIdx,
        b: StationIdx,
        total: SignedDuration,
        so_far: SignedDuration,
        path: &mut Vec<(FootpathIdx, SignedDuration)>,
        out: &mut Vec<Vec<(FootpathIdx, SignedDuration)>>,
    ) {
        if at == b && so_far == total && !path.is_empty() {
            out.push(path.clone());
            return;
        }
        for (i, fp) in self.tt.footpaths.iter().enumerate() {
            if fp.from != at || !Self::walkable(self.tt, self.origin, fp) {
                continue;
            }
            if self.walk[fp.to.0][b.0].is_some_and(|rest| so_far + fp.duration + rest == total) {
                path.push((FootpathIdx(i), so_far));
                self.walks_on(fp.to, b, total, so_far + fp.duration, path, out);
                path.pop();
            }
        }
    }

    /// The connections from `from` leaving it within `leaving`, every arrival by `until` (if any).
    fn from(&mut self, from: StationIdx, leaving: (Timestamp, Timestamp), until: Option<Timestamp>) {
        let tt = self.tt;
        for to in (0..tt.stations.len()).map(StationIdx) {
            if to == tt.destination {
                continue;
            }
            let Some(lead) = self.walk[from.0][to.0] else { continue };
            let leads = if to == from { vec![Vec::new()] } else { self.walks(from, to) };
            for path in leads {
                for (t, trip) in tt.trips.iter().enumerate() {
                    for (b, call) in trip.calls.iter().enumerate() {
                        let Some(departure) = self.boardable(call, b, trip.calls.len(), to) else { continue };
                        let leaves = departure - lead;
                        if self.missed.is_some_and(|(trip, left)| trip == TripIdx(t) && departure <= left) {
                            continue;
                        }
                        if !(leaving.0..=leaving.1).contains(&leaves) {
                            continue;
                        }
                        let mark = self.stack.len();
                        if !path.is_empty() {
                            self.stack.extend(path.iter().map(|&(fp, after)| Piece::Walk(fp, leaves + after)));
                            self.stack.push(Piece::Wait(to, departure, departure));
                        }
                        self.ride(TripIdx(t), b, departure, until, leaves);
                        self.stack.truncate(mark);
                    }
                }
            }
        }
    }

    /// The departure of a call a train can be boarded at, at `station`.
    fn boardable(&self, call: &Call, k: usize, calls: usize, station: StationIdx) -> Option<Timestamp> {
        (call.station == station && station != self.tt.destination && !call.cancelled && k + 1 < calls)
            .then(|| call.departure_time())
            .flatten()
    }

    /// On `trip`, boarded at call `b`, the latest time reached `now`.
    fn ride(&mut self, trip: TripIdx, b: usize, now: Timestamp, deadline: Option<Timestamp>, leaves: Timestamp) {
        let state = (trip, b, now);
        if self.boarded.iter().filter(|&&s| s == state).count() >= 2 {
            return;
        }
        self.boarded.push(state);
        let tt = self.tt;
        let calls = &tt.trips[trip.0].calls;
        let departure = calls[b].departure_time().unwrap();
        for (a, call) in calls.iter().enumerate().skip(b + 1) {
            let Some(arrival) = call.arrival_time() else { break };
            if Some(call.station) == self.origin || arrival < departure || deadline.is_some_and(|d| arrival > d) {
                break;
            }
            if !call.cancelled {
                self.stack.push(Piece::Ride(trip, b, a));
                self.at(call.station, arrival, now.max(arrival), deadline, Some((trip, a)), leaves);
                self.stack.pop();
            }
            if call.station == tt.destination && !call.cancelled {
                break;
            }
        }
        self.boarded.pop();
    }

    /// At `station`, ready at `ready`, having left the train `came` by (at
    /// that call), or walked there.
    fn at(
        &mut self,
        station: StationIdx,
        ready: Timestamp,
        now: Timestamp,
        deadline: Option<Timestamp>,
        came: Option<(TripIdx, usize)>,
        leaves: Timestamp,
    ) {
        let tt = self.tt;
        if station == tt.destination {
            for piece in &self.stack {
                match *piece {
                    Piece::Ride(trip, b, a) => {
                        self.pieces.stretches.extend((b..a).map(|k| (trip, CallIdx(k))));
                        self.pieces.through.extend((b + 1..a).map(|k| (trip, CallIdx(k))));
                    }
                    Piece::Wait(station, from, to) => self.pieces.waits.push(Wait { station, from, to }),
                    Piece::Walk(footpath, start) => self.pieces.walks.push(Walk { footpath, start }),
                }
            }
            self.journeys.push((leaves, now, ready));
            return;
        }
        if came.is_some() {
            for to in (0..tt.stations.len()).map(StationIdx) {
                if to == station {
                    continue;
                }
                for path in self.walks(station, to) {
                    let end = ready + self.walk[station.0][to.0].unwrap();
                    if deadline.is_some_and(|d| end > d) {
                        continue;
                    }
                    let mark = self.stack.len();
                    self.stack.extend(path.iter().map(|&(fp, after)| Piece::Walk(fp, ready + after)));
                    self.at(to, end, now.max(end), deadline, None, leaves);
                    self.stack.truncate(mark);
                }
            }
        }
        for (t, trip) in tt.trips.iter().enumerate() {
            for (b, call) in trip.calls.iter().enumerate() {
                let Some(departure) = self.boardable(call, b, trip.calls.len(), station) else { continue };
                // Staying on the train is no change.
                if departure < now - self.missed_by || came == Some((TripIdx(t), b)) {
                    continue;
                }
                // The missed train only further on, by its departure there.
                if self.missed.is_some_and(|(trip, left)| trip == TripIdx(t) && (departure <= left || departure < now))
                {
                    continue;
                }
                self.stack.push(Piece::Wait(station, ready.min(departure), ready.max(departure)));
                self.ride(TripIdx(t), b, now, deadline, leaves);
                self.stack.pop();
            }
        }
    }
}

/// The brute force's connections from `from` leaving within `leaving`, every
/// arrival by `until` (if any), catching trains missed by up to `missed_by`, never
/// `missed`: when each leaves, has reached its latest and arrives, and what
/// they use.
fn brute(
    tt: &Timetable,
    origin: Option<StationIdx>,
    rules: (SignedDuration, Option<Missed>),
    from: StationIdx,
    leaving: (Timestamp, Timestamp),
    until: Option<Timestamp>,
) -> (Vec<(Timestamp, Timestamp, Timestamp)>, Pieces) {
    let mut b = Brute::new(tt, origin, rules);
    b.from(from, leaving, until);
    (b.journeys, b.pieces)
}

/// The box by brute force: E (or L) over every connection making every
/// change, else over those missing one by up to `missed_by`, each counted
/// when it has arrived everywhere on the way.
fn brute_box(tt: &Timetable, limits: &Limits) -> Option<(Timestamp, TimeBox)> {
    let pivot = |missed_by| {
        let (from, until) = match limits.at {
            At::Departure(after) => (after, Timestamp::MAX),
            At::Arrival(_) => (Timestamp::MIN, Timestamp::MAX),
        };
        let journeys = brute(tt, Some(tt.origin), (missed_by, None), tt.origin, (from, until), None).0;
        match limits.at {
            At::Departure(_) => journeys.iter().map(|j| j.1).min(),
            At::Arrival(by) => journeys.iter().filter(|j| j.1 <= by).map(|j| j.0).max(),
        }
    };
    let pivot = pivot(SignedDuration::ZERO).or_else(|| pivot(limits.missed_by))?;
    let time_box = match limits.at {
        At::Departure(after) => TimeBox { start: after, end: pivot + limits.extra },
        At::Arrival(by) => TimeBox { start: pivot - limits.extra, end: by },
    };
    Some((pivot, time_box))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    /// The passes find the box and draw exactly what the connections in it
    /// use, found one by one without path rules, leaving after a time or
    /// arriving by one.
    // Origin: feature — property test: the passes draw what every connection uses, against brute-force enumeration, 30421c0 (PR #144)
    #[test]
    fn the_passes_draw_what_every_connection_uses(
        spec in spec(true, true),
        (time, extra, missed_by, arrive) in (0i64..=150, 0i64..=90, 0i64..=10, any::<bool>()),
    ) {
        let tt = timetable(&spec);
        let net = Network::new(&tt).unwrap();
        let time = at("08:00") + min(time);
        let limits = Limits {
            origin: tt.origin,
            at: if arrive { At::Arrival(time) } else { At::Departure(time) },
            extra: min(extra),
            missed_by: min(missed_by),
        };
        let expected = brute_box(&tt, &limits).map(|(pivot, time_box)| {
            let leaving = (time_box.start, time_box.end);
            let rules = (limits.missed_by, None);
            let drawn = brute(&tt, Some(tt.origin), rules, tt.origin, leaving, Some(time_box.end)).1;
            (pivot, time_box, drawn.usable())
        });
        let got = connections(&net, &limits).unwrap().map(|f| (f.pivot, f.time_box, f.pieces.usable()));
        let show = |found: Option<(Timestamp, TimeBox, Usable)>| found.map(|(p, b, u)| (p, b, drawn(&tt, &u)));
        prop_assert_eq!(show(got), show(expected));
    }

    /// The same for the connections from several places at once, each in its own box, built on the
    /// earliest arrival from there, which never catches the train missed there.
    // Origin: feature — property test: from_each draws what every connection uses, against brute-force enumeration, 30421c0 (PR #144)
    #[test]
    fn from_each_draws_what_every_connection_uses(
        spec in spec(true, true),
        // Every timetable has at least three stations; the missed train left before (one of the
        // 2–14 trains, or none there).
        sources in prop::collection::vec((0usize..3, 0i64..=60, 0usize..14, 1i64..=30), 1..=3),
        (extra, missed_by) in (0i64..=60, 0i64..=10),
    ) {
        let tt = timetable(&spec);
        let net = Network::new(&tt).unwrap();
        // Each source with the train missed and where it left, before the source leaves.
        let sources: Vec<(StationIdx, Timestamp, Missed)> = sources
            .into_iter()
            .map(|(s, after, trip, before)| {
                let after = at("08:00") + min(after);
                (StationIdx(s), after, (TripIdx(trip), after - min(before)))
            })
            .collect();
        let spread = Spread { extra: min(extra), missed_by: min(missed_by) };
        let mut expected = Pieces::default();
        for &(station, after, missed) in &sources {
            let leaving = (after, Timestamp::MAX);
            let from = |missed_by, missed, until| brute(&tt, None, (missed_by, missed), station, leaving, until);
            // With every change made; only if none, with missed ones; never catching the missed train.
            let earliest = |missed_by| from(missed_by, Some(missed), None).0.iter().map(|j| j.2).min();
            if let Some(earliest) = earliest(SignedDuration::ZERO).or_else(|| earliest(spread.missed_by)) {
                expected.extend(from(spread.missed_by, None, Some(earliest + spread.extra)).1);
            }
        }
        let sources: Vec<(StationIdx, Timestamp, TripIdx)> =
            sources.into_iter().map(|(station, after, (trip, _))| (station, after, trip)).collect();
        let got = from_each(&net, &sources, &spread).unwrap();
        prop_assert_eq!(drawn(&tt, &got.usable()), drawn(&tt, &expected.usable()));
    }

    /// `fastest_journeys` is the fastest real journey from each station.
    // Origin: feature — property test: fastest journeys against brute force, 027e6bb (PR #148)
    #[test]
    fn fastest_journeys_match_brute_force(spec in spec(true, true)) {
        let tt = timetable(&spec);
        let fastest = fastest_journeys(&tt).unwrap();
        for (s, fastest) in fastest.into_iter().enumerate() {
            prop_assert_eq!(fastest, journeys(&tt, StationIdx(s)), "fastest from S{}", s);
        }
    }
}

/// Fastest journey from each station by brute force: any trains, waits and
/// walks (one or more footpaths in a row, never through a station twice),
/// revisits by train allowed.
fn journeys(tt: &Timetable, from: StationIdx) -> Option<SignedDuration> {
    /// At `station` at `ready` (`None` before the first train), having left at
    /// `start` after walking `lead` first; `on_foot` the stations walked
    /// through since the last train.
    #[expect(clippy::too_many_arguments, reason = "the search state, spelled out")]
    fn go(
        tt: &Timetable,
        best: &mut Option<SignedDuration>,
        used: &mut [bool],
        station: StationIdx,
        ready: Option<Timestamp>,
        start: Option<Timestamp>,
        lead: SignedDuration,
        on_foot: &[StationIdx],
    ) {
        if station == tt.destination {
            let duration = match (start, ready) {
                (Some(start), Some(ready)) => ready - start,
                _ => lead,
            };
            *best = Some(best.map_or(duration, |b| b.min(duration)));
            return;
        }
        for fp in tt.footpaths.iter().filter(|fp| fp.from == station && fp.duration >= SignedDuration::ZERO) {
            if fp.to == station || on_foot.contains(&fp.to) {
                continue;
            }
            let lead = if start.is_none() { lead + fp.duration } else { lead };
            let on_foot = [on_foot, &[station]].concat();
            go(tt, best, used, fp.to, ready.map(|r| r + fp.duration), start, lead, &on_foot);
        }
        for (trip, t) in tt.trips.iter().enumerate() {
            if used[trip] {
                continue;
            }
            for (board, call) in t.calls.iter().enumerate() {
                let Some(departure) = call.departure.filter(|_| call.station == station && !call.cancelled) else {
                    continue;
                };
                if ready.is_some_and(|r| departure.actual < r) {
                    continue;
                }
                used[trip] = true;
                let start = start.or(Some(departure.actual - lead));
                for c in t.calls.iter().skip(board + 1).filter(|c| !c.cancelled) {
                    let Some(arrival) = c.arrival.or(c.departure) else { continue };
                    go(tt, best, used, c.station, Some(arrival.actual), start, lead, &[]);
                }
                used[trip] = false;
            }
        }
    }
    let mut best = None;
    go(tt, &mut best, &mut vec![false; tt.trips.len()], from, None, None, SignedDuration::ZERO, &[]);
    best
}
