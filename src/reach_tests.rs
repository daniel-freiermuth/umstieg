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

/// Generous limits departing `from`–`until`; tests narrow what they check.
fn limits(tt: &Timetable, from: &str, until: &str) -> Limits {
    Limits {
        origin: tt.origin,
        depart_from: at(from),
        depart_until: at(until),
        max_changes: 5,
        extra_time: SignedDuration::from_hours(12),
        missed_by: SignedDuration::ZERO,
        forward_only: false,
    }
}

fn station(tt: &Timetable, name: &str) -> StationIdx {
    StationIdx(tt.stations.iter().position(|s| s.name == name).unwrap_or_else(|| panic!("no station {name}")))
}

/// The fastest connection in minutes, and everything drawn (see [`drawn`]).
fn found(tt: &Timetable, limits: &Limits) -> (Option<i64>, Vec<String>) {
    match connections(&Network::new(tt).unwrap(), limits).unwrap() {
        Some(found) => (Some(found.fastest.as_mins()), drawn(tt, &found.pieces.usable())),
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

#[test]
fn departure_window_includes_both_ends() {
    let mut b = Builder::new();
    for (label, dep, arr) in
        [("RE 1", "07:59", "08:59"), ("RE 2", "08:00", "09:00"), ("RE 3", "09:00", "10:00"), ("RE 4", "09:01", "10:01")]
    {
        b.trip(label, &[("A", "", dep), ("D", arr, "")]);
    }
    let tt = b.build("A", "D");
    assert_eq!(rides(&tt, &limits(&tt, "08:00", "09:00")), ["RE 2 A-D", "RE 3 A-D"]);
}

#[test]
fn travel_time_is_at_most_fastest_in_window_plus_extra() {
    let mut b = Builder::new();
    // Faster, but leaving before the window: doesn't set the limit.
    b.trip("ICE 1", &[("A", "", "07:50"), ("D", "08:20", "")]);
    b.trip("RE 2", &[("A", "", "08:00"), ("D", "09:00", "")]); // 1h, the fastest
    b.trip("RE 3", &[("A", "", "08:30"), ("D", "09:45", "")]); // 1h15
    b.trip("RE 4", &[("A", "", "08:40"), ("D", "09:56", "")]); // 1h16
    // 1h15 from its own departure, ending an hour after the window.
    b.trip("RE 5", &[("A", "", "09:00"), ("B", "09:30", "")]);
    b.trip("RB 6", &[("B", "", "09:40"), ("D", "10:15", "")]);
    let tt = b.build("A", "D");
    let cases: [(i64, &[&str]); 3] = [
        (0, &["RE 2 A-D"]),
        (15, &["RB 6 B-D", "RE 2 A-D", "RE 3 A-D", "RE 5 A-B"]),
        (16, &["RB 6 B-D", "RE 2 A-D", "RE 3 A-D", "RE 4 A-D", "RE 5 A-B"]),
    ];
    for (extra, expected) in cases {
        let limits = Limits { extra_time: min(extra), ..limits(&tt, "08:00", "09:00") };
        assert_eq!(found(&tt, &limits).0, Some(60));
        assert_eq!(rides(&tt, &limits), expected, "extra {extra} min");
    }
}

/// `fastest` is a connection leaving inside the window; a walk to a train
/// first leaves when the walk starts, and walks may follow walks.
#[test]
fn fastest_is_a_connection_leaving_in_the_window() {
    let mut wait_for_later_train = Builder::new();
    wait_for_later_train.trip("RE 1", &[("A", "", "08:00"), ("D", "10:00", "")]);
    wait_for_later_train.trip("ICE 2", &[("A", "", "08:30"), ("D", "09:00", "")]); // after the window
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
    let cases: [(Builder, i64, &[&str]); 4] = [
        (wait_for_later_train, 120, &["RE 1 A-D"]),
        (walk_first, 31, &["RE 5 A2-D", "wait A2 08:01-08:01", "walk A-A2 08:00"]),
        (walk_too_late, 60, &["RE 1 A-D"]),
        (two_walks, 40, &["RE 1 A-B", "RE 2 C2-D", "wait C2 08:24-08:30", "walk B-C 08:20", "walk C-C2 08:22"]),
    ];
    for (b, fastest, drawn) in cases {
        let tt = b.build("A", "D");
        let limits = Limits { extra_time: SignedDuration::ZERO, ..limits(&tt, "08:00", "08:00") };
        assert_eq!(found(&tt, &limits), (Some(fastest), strings(drawn)));
    }
}

/// ICE 2 leaves 10 min late and makes up 6: its live times count.
#[test]
fn a_train_catching_up_its_delay_counts() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("C", "08:30", "")]);
    b.trip("ICE 2", &[("C", "", "08:21+10"), ("D", "09:21+4", "")]);
    let tt = b.build("A", "D");
    let limits = Limits { extra_time: SignedDuration::ZERO, ..limits(&tt, "08:00", "08:00") };
    assert_eq!(found(&tt, &limits), (Some(85), strings(&["ICE 2 C-D", "RE 1 A-C", "wait C 08:30-08:31"])));
}

/// Merged data can lack a departure time at a stop in the middle: the train
/// is ridden through it (and can be left there), but not boarded there.
#[test]
fn a_stop_without_departure_time_is_ridden_through() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:30", ""), ("D", "09:00", "")]);
    b.walk("B", "W", 1);
    let tt = b.build("A", "D");
    assert_eq!(rides(&tt, &limits(&tt, "08:00", "08:00")), ["RE 1 A-D"]);
    let net = Network::new(&tt).unwrap();
    let (a, bb) = (station(&tt, "A"), station(&tt, "B"));
    assert_eq!(net.lower_bound[a], Some(min(60)));
    let fastest = fastest_journeys(&tt).unwrap();
    assert_eq!((fastest[a], fastest[bb]), (Some(min(60)), None));
}

fn three_ways() -> Timetable {
    let mut b = Builder::new();
    b.trip("RB 1", &[("A", "", "08:00"), ("B", "08:30", "")]);
    b.trip("RB 2", &[("B", "", "08:40"), ("C", "09:10", "")]);
    b.trip("RB 3", &[("C", "", "09:20"), ("D", "09:50", "")]);
    b.trip("IC 4", &[("A", "", "08:05"), ("C", "08:50", "")]);
    b.trip("ICE 5", &[("A", "", "08:10"), ("D", "09:40", "")]);
    b.build("A", "D")
}

#[test]
fn max_changes_bounds_the_rides() {
    let tt = three_ways();
    let cases: [(usize, &[&str]); 3] = [
        (0, &["ICE 5 A-D"]),
        (1, &["IC 4 A-C", "ICE 5 A-D", "RB 3 C-D"]),
        (2, &["IC 4 A-C", "ICE 5 A-D", "RB 1 A-B", "RB 2 B-C", "RB 3 C-D"]),
    ];
    for (max_changes, expected) in cases {
        let limits = Limits { max_changes, ..limits(&tt, "08:00", "08:10") };
        assert_eq!(rides(&tt, &limits), expected, "max {max_changes} changes");
    }
}

#[test]
fn no_connection_means_nothing_found() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("D", "", "08:00"), ("A", "09:00", "")]);
    let tt = b.build("A", "D");
    assert!(connections(&Network::new(&tt).unwrap(), &limits(&tt, "08:00", "09:00")).unwrap().is_none());
}

/// A change missed by up to `missed_by` counts: its wait runs back from the
/// arrival to the departure.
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
        let limits = Limits { missed_by: min(missed_by), ..limits(&tt, "08:00", "08:00") };
        assert_eq!(found(&tt, &limits).1, expected, "missed by {missed_by}");
    }
}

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
    let limits = Limits { missed_by: min(5), ..limits(&tt, "08:00", "08:30") };
    assert_eq!(rides(&tt, &limits), ["ICE 1 A-B", "RB 2 B-C", "RE 4 C-D"]);
}

/// RB 2 and RB 5 both get to C at 08:38 on the second train, but over B the
/// connection has been at 08:40 already (ICE 1, then RB 2 missed by 4): RE 6
/// at 08:34 is gone for it. Over E it hasn't, and catches RE 6, missed by 4.
/// Having reached an earlier time is better, so that way to C is kept.
#[test]
fn of_two_ways_to_a_place_with_the_same_trains_the_one_that_reached_an_earlier_time_catches_more() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00"), ("B", "08:40", "")]);
    b.trip("RB 2", &[("B", "", "08:36"), ("C", "08:38", "")]);
    b.trip("RE 4", &[("A", "", "08:00"), ("E", "08:10", "")]);
    b.trip("RB 5", &[("E", "", "08:12"), ("C", "08:38", "")]);
    b.trip("RE 6", &[("C", "", "08:34"), ("D", "09:00", "")]);
    let tt = b.build("A", "D");
    let limits = Limits { missed_by: min(5), ..limits(&tt, "08:00", "08:00") };
    assert_eq!(rides(&tt, &limits), ["RB 5 E-C", "RE 4 A-E", "RE 6 C-D"]);
}

/// A connection may pass a station twice (RB 2 back through B, which RB 1
/// passed), but never comes back to the origin (RB 3).
#[test]
fn a_connection_may_pass_a_station_twice_but_never_the_origin() {
    let mut b = Builder::new();
    b.trip("RB 1", &[("A", "", "08:00"), ("B", "08:30", "08:31"), ("C", "09:00", "")]);
    b.trip("RB 2", &[("C", "", "09:10"), ("B", "09:40", "09:41"), ("D", "10:10", "")]);
    b.trip("RB 3", &[("B", "", "08:40"), ("A", "09:00", "09:01"), ("D", "09:30", "")]);
    let tt = b.build("A", "D");
    let expected = ["RB 1 A-C", "RB 2 C-D", "wait B 08:30-09:41", "wait C 09:00-09:10"];
    assert_eq!(found(&tt, &limits(&tt, "08:00", "08:00")).1, expected);
}

/// A walk may take several footpaths in a row, the shortest way: B to B4
/// over B3 (5 min), not over B2 (6 min). Never one taking less than no time.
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
    assert_eq!(found(&tt, &limits(&tt, "08:00", "08:10")), (Some(33), strings(&expected)));
}

/// RE 1 straight to D in 60 min, or RE 2 to C and a 21-minute walk: one minute slower.
fn direct_or_walk() -> Timetable {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("D", "09:00", "")]);
    b.trip("RE 2", &[("A", "", "08:00"), ("C", "08:40", "")]);
    b.walk("C", "D", 21);
    b.build("A", "D")
}

#[test]
fn walk_into_the_destination_counts_towards_travel_time() {
    let tt = direct_or_walk();
    for (extra, expected) in [(0, &["RE 1 A-D"][..]), (1, &["RE 1 A-D", "RE 2 A-C", "walk C-D 08:40"])] {
        let limits = Limits { extra_time: min(extra), ..limits(&tt, "08:00", "08:00") };
        assert_eq!(found(&tt, &limits).1, expected, "extra {extra}");
    }
}

#[test]
fn extreme_limits_saturate_instead_of_overflowing() {
    let tt = direct_or_walk();
    let limits = Limits {
        depart_until: Timestamp::MAX,
        max_changes: usize::MAX,
        extra_time: SignedDuration::MAX,
        missed_by: SignedDuration::MAX,
        ..limits(&tt, "08:00", "08:00")
    };
    assert_eq!(found(&tt, &limits), (Some(60), strings(&["RE 1 A-D", "RE 2 A-C", "walk C-D 08:40"])));
}

#[test]
fn a_walk_too_long_to_end_is_never_taken() {
    let mut tt = direct_or_walk();
    for fp in &mut tt.footpaths {
        fp.duration = SignedDuration::MAX;
    }
    assert_eq!(found(&tt, &limits(&tt, "08:00", "08:00")).1, ["RE 1 A-D"]);
    // Walking all the way: as long as the walk.
    assert_eq!(fastest_journeys(&tt).unwrap()[station(&tt, "C")], Some(SignedDuration::MAX));
}

#[test]
fn a_timetable_referring_to_a_missing_station_is_an_error() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("D", "09:00", "")]);
    let mut tt = b.build("A", "D");
    tt.trips[0].calls[0].station = StationIdx(99);
    assert_eq!(Network::new(&tt).err().map(|e| e.to_string()), Some("no station 99 in the timetable".to_owned()));
}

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
    assert_eq!(found(&tt, &limits(&tt, "08:00", "08:10")), (Some(90), strings(&["ICE 1 A-D"])));
}

/// S-Bahn Mannheim → Heidelberg for an ECE that skips Mannheim: riding away
/// from the goal (Heidelberg is farther than Mannheim by the best case) pays
/// off here, and `forward_only` drops it.
#[test]
fn forward_only_drops_rides_that_do_not_reduce_the_best_case() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("Mannheim", "", "09:00"), ("Frankfurt", "09:30", "")]);
    b.trip("S 2", &[("Mannheim", "", "08:00"), ("Heidelberg", "08:15", "")]);
    b.trip("ECE 3", &[("Heidelberg", "", "08:30"), ("Frankfurt", "09:20", "")]);
    let tt = b.build("Mannheim", "Frankfurt");
    let all = ["ECE 3 Heidelberg-Frankfurt", "ICE 1 Mannheim-Frankfurt", "S 2 Mannheim-Heidelberg"];
    for (forward_only, expected) in [(false, &all[..]), (true, &all[1..2])] {
        let limits = Limits { forward_only, ..limits(&tt, "08:00", "09:00") };
        assert_eq!(rides(&tt, &limits), expected, "forward only {forward_only}");
    }
}

/// No detour rule: ICE 774 to Frankfurt or Kassel and on with ICE 772, which
/// could have been boarded at the start, counts too.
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
    let limits = limits(&tt, "08:00", "08:30");
    assert_eq!(rides(&tt, &limits), ["ICE 770 Kassel-Hamburg", "ICE 772 Mannheim-Hamburg", "ICE 774 Mannheim-Kassel"]);
    assert_eq!(waits(&tt, &limits), ["wait Frankfurt 08:40-09:15", "wait Kassel 10:00-10:32"]);
}

/// RNV 4 → S 1 changing at Ludwigshafen Hbf or at Ludwigshafen Mitte: both drawn.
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
    assert_eq!(found(&tt, &limits(&tt, "08:00", "08:00")).1, expected);
}

/// RE 2 gets to C at 08:30 too, as RE 1 does: changing onto it there is a
/// change like any other, its wait drawn, though for those on RE 2 it is
/// staying on.
#[test]
fn changing_onto_a_train_arriving_with_the_one_left_draws_the_wait() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("C", "08:30", "")]);
    b.trip("RE 2", &[("B", "", "08:05"), ("C", "08:30", "08:35"), ("D", "09:00", "")]);
    let tt = b.build("A", "D");
    let expected = ["RE 1 A-C", "RE 2 C-D", "wait C 08:30-08:35"];
    assert_eq!(found(&tt, &limits(&tt, "08:00", "08:00")), (Some(60), strings(&expected)));
}

/// Staying on RE 2 at C is no change, so no wait is drawn there, although
/// RE 3 gets to C at the same time: only after stopping at the destination,
/// where every connection on it ends.
#[test]
fn staying_on_a_train_is_no_change_even_where_a_train_past_the_destination_arrives() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:05", "")]);
    b.trip("RE 2", &[("B", "", "08:10"), ("C", "08:50", "08:52"), ("D", "09:20", "")]);
    b.trip("RE 3", &[("A", "", "08:00"), ("D", "08:30", "08:31"), ("C", "08:50", "")]);
    let tt = b.build("A", "D");
    let expected = ["RE 1 A-B", "RE 2 B-D", "RE 3 A-D", "wait B 08:05-08:10"];
    assert_eq!(found(&tt, &limits(&tt, "08:00", "08:00")), (Some(30), strings(&expected)));
}

/// Missed connections count even when nothing else gets there.
#[test]
fn missed_connections_count_when_they_are_all_there_is() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00"), ("B", "08:57+3", "")]);
    b.trip("RE 2", &[("B", "", "08:58"), ("D", "09:30", "")]);
    let tt = b.build("A", "D");
    for (missed_by, expected) in [(0, (None, &[][..])), (2, (Some(90), &["ICE 1 A-B", "RE 2 B-D"]))] {
        let limits =
            Limits { missed_by: min(missed_by), extra_time: SignedDuration::ZERO, ..limits(&tt, "08:00", "08:00") };
        assert_eq!((found(&tt, &limits).0, rides(&tt, &limits)), (expected.0, strings(expected.1)), "{missed_by}");
    }
}

/// When only missed connections exist, the fastest is the fastest of those,
/// not a trip that reaches D, leaves it again (on through, on foot, on
/// another train) to C and comes back on RB 3, "earlier": nothing leaves the
/// destination. Passing it where the train doesn't stop, it comes back for
/// real (RB 4 in 50 min, no change missed).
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
        let limits = Limits { missed_by: min(7), extra_time: SignedDuration::ZERO, ..limits(&tt, "08:30", "08:30") };
        let expected = if how == "through a cancelled stop" {
            (Some(50), strings(&["RB 3 C-D", "RB 4 B-C", "RE 1 A-B"]))
        } else {
            (Some(54), strings(&["RB 2 B-D", "RE 1 A-B"]))
        };
        assert_eq!((found(&tt, &limits).0, rides(&tt, &limits)), expected, "{how}");
    }
}

/// RE 1, RB 3 and RB 2 get to D at 08:40, RB 2 back through X, where it
/// doesn't stop (cancelled) and where RE 1 left the connection: a station
/// passed is no station visited, so that is the fastest, not RE 4 and a walk
/// in 60. With missed changes going back in time, RB 6, RB 7 and RB 5 would
/// get to D in 7 min, back through C; but RB 5 leaves B 11 min before the
/// latest time reached, more than the 7 a change may be missed by.
#[test]
fn the_fastest_may_pass_a_station_twice() {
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
    // (timetable, missed by, extra time, fastest, drawn trains)
    let cases = [
        (back_through_a_cancelled_stop(), 0, 0, Some(40), &["RB 2 Y-D", "RB 3 X-Y", "RE 1 A-X"][..]),
        (back_through_a_cancelled_stop(), 0, 20, Some(40), &["RB 2 Y-D", "RB 3 X-Y", "RE 1 A-X", "RE 4 A-B"]),
        (back_in_time(), 7, 0, None, &[]),
    ];
    for (b, missed_by, extra, fastest, expected) in cases {
        let tt = b.build("A", "D");
        let limits = Limits { missed_by: min(missed_by), extra_time: min(extra), ..limits(&tt, "08:00", "08:34") };
        assert_eq!((found(&tt, &limits).0, rides(&tt, &limits)), (fastest, strings(expected)), "{expected:?}");
    }
}

/// The fastest counts connections the limits on what is drawn leave out
/// (RE 1 to B, away from D: ICE 9 is faster from A, then RE 2), but not
/// those with more changes than allowed.
#[test]
fn the_fastest_counts_connections_forward_only_leaves_out() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:10", "")]);
    b.trip("RE 2", &[("B", "", "08:15"), ("D", "08:40", "")]);
    b.trip("RE 3", &[("A", "", "08:00"), ("D", "09:00", "")]);
    b.trip("ICE 9", &[("A", "", "10:00"), ("D", "10:20", "")]);
    let tt = b.build("A", "D");
    // (max changes, forward only, fastest, drawn trains)
    let cases = [
        (5, false, 40, &["RE 1 A-B", "RE 2 B-D", "RE 3 A-D"][..]),
        (0, false, 60, &["RE 3 A-D"]),
        (5, true, 40, &["RE 3 A-D"]),
    ];
    for (max_changes, forward_only, fastest, expected) in cases {
        let limits = Limits { max_changes, forward_only, extra_time: min(20), ..limits(&tt, "08:00", "08:00") };
        assert_eq!((found(&tt, &limits).0, rides(&tt, &limits)), (Some(fastest), strings(expected)), "{expected:?}");
    }
}

#[test]
fn lower_bounds_take_the_fastest_planned_ride_per_stretch() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00+10"), ("B", "09:00-5", "")]); // planned 60, live 45
    b.trip("RE 2", &[("A", "", "09:00"), ("B", "09:50", "")]); // 50
    let re3 = b.trip("RE 3", &[("B", "", "10:00"), ("X", "10:10", "10:10"), ("D", "10:30", "")]);
    b.cancel(re3, "X");
    b.trip("RE 4", &[("X", "", "11:00"), ("D", "11:01", "")]);
    b.trip("RE 5", &[("D", "", "12:00"), ("Q", "12:10", "")]);
    b.walk("W", "A", 3);
    let tt = b.build("A", "D");
    let net = Network::new(&tt).unwrap();
    // B → D 30 min on RE 3: X is skipped, not 10 + 1 via RE 4.
    let cases = [("D", Some(0)), ("X", Some(1)), ("B", Some(30)), ("A", Some(80)), ("W", Some(83)), ("Q", None)];
    for (name, planned) in cases {
        assert_eq!(net.lower_bound[station(&tt, name)], planned.map(min), "{name}");
    }
}

/// The last train may leave right at the deadline when its live times are
/// squeezed (+10/+6): RE 2 leaves and arrives 08:30, the fastest arrival.
#[test]
fn a_train_leaving_at_the_deadline_still_counts() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:30", "")]);
    b.trip("RE 2", &[("B", "", "08:20+10"), ("D", "08:24+6", "")]);
    let tt = b.build("A", "D");
    let limits = Limits { extra_time: SignedDuration::ZERO, ..limits(&tt, "08:00", "08:00") };
    assert_eq!(found(&tt, &limits), (Some(30), strings(&["RE 1 A-B", "RE 2 B-D", "wait B 08:30-08:30"])));
}

/// The walk to W ends right at the deadline (ICE 1's 30 min and 30 extra):
/// RB 3, left 3 minutes before, still gets to D by then, missed by 3.
#[test]
fn a_walk_ending_at_the_deadline_still_counts() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00"), ("D", "08:30", "")]);
    b.trip("RE 2", &[("A", "", "08:00"), ("B", "08:50", "")]);
    b.walk("B", "W", 10);
    b.trip("RB 3", &[("W", "", "08:57"), ("D", "09:00", "")]);
    let tt = b.build("A", "D");
    let limits = Limits { missed_by: min(5), extra_time: min(30), ..limits(&tt, "08:00", "08:00") };
    let expected = ["ICE 1 A-D", "RB 3 W-D", "RE 2 A-B", "wait W 08:57-09:00", "walk B-W 08:50"];
    assert_eq!(found(&tt, &limits), (Some(30), strings(&expected)));
}

/// From Q, RB 4 at 09:00 arrives after ICE 3 at 09:10: waiting is faster,
/// so arriving at Q 08:50 (RE 5 from V) the best is 09:40.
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
// Origin: bug — fastest_journeys took one footpath at a time, hunter review round 790 on PR #144; data invented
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
// Origin: mutant — kills `< → >` in improve (cargo-mutants on PR #144), which otherwise only hangs a property test; data invented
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
// Origin: mutant — kills `< → >` in shortest_walks (cargo-mutants on PR #144), which otherwise only hangs on cycles; data invented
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
/// Central to the bus terminal next door. It leaves when the walk starts, so
/// the window and the duration count from then. Walks may follow walks from
/// the origin too, but a walk straight to the destination is no connection.
#[test]
fn connections_can_start_with_a_walk() {
    let mut b = Builder::new();
    b.walk("A", "T", 5);
    b.trip("Bus 1", &[("T", "", "08:05"), ("D", "09:00", "")]);
    b.trip("Bus 2", &[("T", "", "08:04"), ("D", "08:59", "")]); // leaving A at 07:59
    b.trip("RE 3", &[("A", "", "08:10"), ("T", "08:15", "08:16"), ("D", "09:10", "")]);
    let tt = b.build("A", "D");
    // Walking to RE 3's stop at T: 08:11 to 09:10, the fastest.
    let expected =
        ["Bus 1 T-D", "RE 3 A-D", "wait T 08:05-08:05", "wait T 08:16-08:16", "walk A-T 08:00", "walk A-T 08:11"];
    assert_eq!(found(&tt, &limits(&tt, "08:00", "08:30")), (Some(59), strings(&expected)));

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
    assert_eq!(found(&tt, &limits(&tt, "08:00", "08:30")), (Some(57), strings(&expected)));

    // A walk straight to the destination is no connection, nor two.
    let mut b = Builder::new();
    b.walk("A", "D", 5);
    b.walk("A", "M", 1);
    b.walk("M", "D", 1);
    b.trip("RE 1", &[("A", "", "08:05"), ("D", "09:00", "")]);
    let tt = b.build("A", "D");
    assert_eq!(found(&tt, &limits(&tt, "08:00", "08:30")), (Some(55), strings(&["RE 1 A-D"])));
}

/// Fallbacks from two places at once, each with its own fastest: from B
/// after 08:30, RE 2 (20 min) is the fastest and RE 3 (an hour above it)
/// counts, RE 7 doesn't; from C after 08:00, RB 4, RB 5 and RB 6 (three
/// trains, and back through C, where RB 5 only sets down) are the fastest
/// and RE 8 is within an hour above them.
#[test]
fn from_each_bounds_each_source_by_its_own_fastest() {
    let mut b = Builder::new();
    b.trip("RE 2", &[("B", "", "08:40"), ("D", "09:00", "")]);
    b.trip("RE 3", &[("B", "", "08:50"), ("D", "10:10", "")]);
    b.trip("RE 7", &[("B", "", "08:45"), ("D", "10:30", "")]); // too slow
    b.trip("RB 4", &[("C", "", "08:10"), ("E", "08:20", "")]);
    b.trip("RB 5", &[("E", "", "08:25"), ("C", "08:30", ""), ("F", "08:40", "")]);
    b.trip("RB 6", &[("F", "", "08:45"), ("D", "08:50", "")]);
    b.trip("RE 8", &[("C", "", "09:00"), ("D", "10:00", "")]);
    let tt = b.build("A", "D");
    let net = Network::new(&tt).unwrap();
    let (bs, cs) = (station(&tt, "B"), station(&tt, "C"));
    let spread = Spread { window: min(60), extra: min(60), rides: usize::MAX, missed_by: min(0) };
    // The train missed there: needed by no fastest.
    let missed = TripIdx(0);
    let pieces = from_each(&net, &[(bs, at("08:30"), missed), (cs, at("08:00"), missed)], &spread).unwrap();
    let expected = [
        "RB 4 C-E",
        "RB 5 E-F",
        "RB 6 F-D",
        "RE 2 B-D",
        "RE 3 B-D",
        "RE 8 C-D",
        "wait E 08:20-08:25",
        "wait F 08:40-08:45",
    ];
    assert_eq!(drawn(&tt, &pieces.usable()), expected);
}

/// Fallbacks may miss changes like the list: from B after 08:30, X to C and
/// Z on, missing it by 2 minutes, takes 20 min and is drawn; Y (85 min, every
/// change made) is the fastest the hour counts from, as for the list, so it
/// isn't lost to the faster missed one.
// Origin: feature — fallbacks may miss changes like the list, decided with the user; data invented.
#[test]
fn from_each_draws_missed_changes_and_counts_the_hour_from_the_fastest_made() {
    let mut b = Builder::new();
    b.trip("X", &[("B", "", "08:40"), ("C", "08:50", "")]);
    b.trip("Z", &[("C", "", "08:48"), ("D", "09:00", "")]);
    b.trip("Y", &[("B", "", "08:45"), ("D", "10:10", "")]);
    let tt = b.build("A", "D");
    let net = Network::new(&tt).unwrap();
    let spread = Spread { window: min(60), extra: min(60), rides: usize::MAX, missed_by: min(5) };
    // The train missed there: needed by no fastest.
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
/// pruning, no indexes, no rounds. What they use, and how long they take.
struct Brute<'a> {
    tt: &'a Timetable,
    /// Never back here.
    origin: Option<StationIdx>,
    missed_by: SignedDuration,
    /// Never caught: see [`Missed`].
    missed: Option<Missed>,
    rides: usize,
    forward_only: bool,
    lower_bound: &'a PerStation<Option<SignedDuration>>,
    /// Shortest walks between stations (Floyd–Warshall).
    walk: Vec<Vec<Option<SignedDuration>>>,
    stack: Vec<Piece>,
    pieces: Pieces,
    durations: Vec<SignedDuration>,
}

impl<'a> Brute<'a> {
    fn new(
        tt: &'a Timetable,
        origin: Option<StationIdx>,
        (missed_by, rides, forward_only, missed): (SignedDuration, usize, bool, Option<Missed>),
        lower_bound: &'a PerStation<Option<SignedDuration>>,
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
            rides,
            forward_only,
            lower_bound,
            walk,
            stack: Vec::new(),
            pieces: Pieces::default(),
            durations: Vec::new(),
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

    /// The connections from `from` leaving it within `window`, taking at most `limit` (none: any).
    fn from(&mut self, from: StationIdx, window: (Timestamp, Timestamp), limit: Option<SignedDuration>) {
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
                        if !(window.0..=window.1).contains(&leaves) {
                            continue;
                        }
                        let mark = self.stack.len();
                        if !path.is_empty() {
                            self.stack.extend(path.iter().map(|&(fp, after)| Piece::Walk(fp, leaves + after)));
                            self.stack.push(Piece::Wait(to, departure, departure));
                        }
                        let deadline = limit.map(|l| leaves.checked_add(l).unwrap_or(Timestamp::MAX));
                        self.ride(TripIdx(t), b, departure, deadline, 0, leaves);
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
    fn ride(
        &mut self,
        trip: TripIdx,
        b: usize,
        now: Timestamp,
        deadline: Option<Timestamp>,
        rides: usize,
        leaves: Timestamp,
    ) {
        let tt = self.tt;
        let calls = &tt.trips[trip.0].calls;
        let (from, departure) = (calls[b].station, calls[b].departure_time().unwrap());
        for (a, call) in calls.iter().enumerate().skip(b + 1) {
            let Some(arrival) = call.arrival_time() else { break };
            if Some(call.station) == self.origin || arrival < departure || deadline.is_some_and(|d| arrival > d) {
                break;
            }
            let onward = !self.forward_only || self.lower_bound[call.station] < self.lower_bound[from];
            if !call.cancelled && onward {
                self.stack.push(Piece::Ride(trip, b, a));
                self.at(call.station, arrival, now.max(arrival), deadline, rides + 1, Some((trip, a)), leaves);
                self.stack.pop();
            }
            if call.station == tt.destination && !call.cancelled {
                break;
            }
        }
    }

    /// At `station`, ready at `ready`, having left the train `came` by (at
    /// that call), or walked there.
    #[expect(clippy::too_many_arguments, reason = "the search state, spelled out")]
    fn at(
        &mut self,
        station: StationIdx,
        ready: Timestamp,
        now: Timestamp,
        deadline: Option<Timestamp>,
        rides: usize,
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
            self.durations.push(ready - leaves);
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
                    self.at(to, end, now.max(end), deadline, rides, None, leaves);
                    self.stack.truncate(mark);
                }
            }
        }
        if rides >= self.rides {
            return;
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
                self.ride(TripIdx(t), b, now, deadline, rides, leaves);
                self.stack.pop();
            }
        }
    }
}

/// The brute force's fastest connection from `from` in `window`, and what
/// those within `limit` of their departure use.
fn brute(
    tt: &Timetable,
    lower_bound: &PerStation<Option<SignedDuration>>,
    origin: Option<StationIdx>,
    (missed_by, rides, forward_only, missed): (SignedDuration, usize, bool, Option<Missed>),
    from: StationIdx,
    window: (Timestamp, Timestamp),
    limit: Option<SignedDuration>,
) -> (Option<SignedDuration>, Pieces) {
    let mut b = Brute::new(tt, origin, (missed_by, rides, forward_only, missed), lower_bound);
    b.from(from, window, limit);
    (b.durations.iter().min().copied(), b.pieces)
}

fn arb_limits() -> impl Strategy<Value = (i64, i64, usize, i64, i64, bool)> {
    (0i64..=60, 0i64..=90, 0usize..=3, 0i64..=90, 0i64..=10, any::<bool>())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    /// The passes draw exactly what the connections within the limits use,
    /// found one by one without path rules, and the fastest is theirs.
    #[test]
    fn the_passes_draw_what_every_connection_uses(
        spec in spec(true, true),
        (from, window, max_changes, extra, missed_by, forward_only) in arb_limits(),
    ) {
        let tt = timetable(&spec);
        let net = Network::new(&tt).unwrap();
        let depart_from = at("08:00") + min(from);
        let limits = Limits {
            origin: tt.origin,
            depart_from,
            depart_until: depart_from + min(window),
            max_changes,
            extra_time: min(extra),
            missed_by: min(missed_by),
            forward_only,
        };
        let rides = max_changes + 1;
        let window = (limits.depart_from, limits.depart_until);
        let origin = Some(tt.origin);
        let fastest = |missed_by| brute(&tt, &net.lower_bound, origin, (missed_by, rides, false, None), tt.origin, window, None).0;
        let fastest = fastest(SignedDuration::ZERO).or_else(|| fastest(limits.missed_by));
        let expected = fastest.map(|f| {
            let rules = (limits.missed_by, rides, forward_only, None);
            (f, brute(&tt, &net.lower_bound, origin, rules, tt.origin, window, Some(f + limits.extra_time)).1.usable())
        });
        let got = connections(&net, &limits).unwrap().map(|found| (found.fastest, found.pieces.usable()));
        let show = |found: Option<(SignedDuration, Usable)>| found.map(|(f, u)| (f, drawn(&tt, &u)));
        prop_assert_eq!(show(got), show(expected));
    }

    /// The same for the connections from several places at once, each bounded by its own fastest,
    /// which never catches the train missed there.
    #[test]
    fn from_each_draws_what_every_connection_uses(
        spec in spec(true, true),
        // Every timetable has at least three stations; the missed train left before (one of the
        // 2–14 trains, or none there).
        sources in prop::collection::vec((0usize..3, 0i64..=60, 0usize..14, 1i64..=30), 1..=3),
        (window, extra, rides) in (0i64..=60, 0i64..=60, 1usize..=4),
        missed_by in 0i64..=10,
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
        let spread = Spread { window: min(window), extra: min(extra), rides, missed_by: min(missed_by) };
        let mut expected = Pieces::default();
        for &(station, after, missed) in &sources {
            let window = (after, after + spread.window);
            let at_most = |missed_by, missed, limit| {
                brute(&tt, &net.lower_bound, None, (missed_by, rides, false, missed), station, window, limit)
            };
            // With every change made; only if none, with missed ones; never catching the missed train.
            let fastest = at_most(SignedDuration::ZERO, Some(missed), None)
                .0
                .or_else(|| at_most(spread.missed_by, Some(missed), None).0);
            if let Some(fastest) = fastest {
                expected.extend(at_most(spread.missed_by, None, Some(fastest + spread.extra)).1);
            }
        }
        let sources: Vec<(StationIdx, Timestamp, TripIdx)> =
            sources.into_iter().map(|(station, after, (trip, _))| (station, after, trip)).collect();
        let got = from_each(&net, &sources, &spread).unwrap();
        prop_assert_eq!(drawn(&tt, &got.usable()), drawn(&tt, &expected.usable()));
    }

    /// `fastest_journeys` is the fastest real journey from each station; the
    /// lower bounds never exceed the planned time spent moving on any journey.
    #[test]
    fn per_station_bounds_match_brute_force(spec in spec(true, true)) {
        let tt = timetable(&spec);
        let net = Network::new(&tt).unwrap();
        let fastest = fastest_journeys(&tt).unwrap();
        for (s, fastest) in fastest.into_iter().enumerate() {
            let station = StationIdx(s);
            let [duration, planned] = journeys(&tt, station);
            prop_assert_eq!(fastest, duration, "fastest from S{}", s);
            if let Some(planned) = planned {
                prop_assert!(net.lower_bound[station].is_some_and(|lb| lb <= planned), "planned bound at S{}", s);
            }
        }
    }
}

/// Fastest journey from each station by brute force: any trains, waits and
/// walks (one or more footpaths in a row, never through a station twice),
/// revisits by train allowed.
/// Returns (duration, planned ride and walk time), each minimised on its own.
fn journeys(tt: &Timetable, from: StationIdx) -> [Option<SignedDuration>; 2] {
    struct Best {
        tt_destination: StationIdx,
        best: [Option<SignedDuration>; 2],
    }
    impl Best {
        fn offer(&mut self, values: [SignedDuration; 2]) {
            for (b, v) in self.best.iter_mut().zip(values) {
                *b = Some(b.map_or(v, |b| b.min(v)));
            }
        }
    }
    /// At `station` at `ready` (`None` before the first train), having left at
    /// `start` after walking `lead` first; `rode` is the planned time moving;
    /// `on_foot` the stations walked through since the last train.
    #[expect(clippy::too_many_arguments, reason = "the search state, spelled out")]
    fn go(
        tt: &Timetable,
        b: &mut Best,
        used: &mut [bool],
        station: StationIdx,
        ready: Option<Timestamp>,
        start: Option<Timestamp>,
        lead: SignedDuration,
        rode: SignedDuration,
        on_foot: &[StationIdx],
    ) {
        if station == b.tt_destination {
            let duration = match (start, ready) {
                (Some(start), Some(ready)) => ready - start,
                _ => lead,
            };
            b.offer([duration, rode]);
            return;
        }
        for fp in tt.footpaths.iter().filter(|fp| fp.from == station && fp.duration >= SignedDuration::ZERO) {
            if fp.to == station || on_foot.contains(&fp.to) {
                continue;
            }
            let lead = if start.is_none() { lead + fp.duration } else { lead };
            let on_foot = [on_foot, &[station]].concat();
            go(tt, b, used, fp.to, ready.map(|r| r + fp.duration), start, lead, rode + fp.duration, &on_foot);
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
                    let rode = rode + (arrival.planned - departure.planned);
                    go(tt, b, used, c.station, Some(arrival.actual), start, lead, rode, &[]);
                }
                used[trip] = false;
            }
        }
    }
    let mut b = Best { tt_destination: tt.destination, best: [None; 2] };
    let zero = SignedDuration::ZERO;
    go(tt, &mut b, &mut vec![false; tt.trips.len()], from, None, None, zero, zero, &[]);
    b.best
}
