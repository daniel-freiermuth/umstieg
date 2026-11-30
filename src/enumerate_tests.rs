#![expect(clippy::arithmetic_side_effects, reason = "fixture times")]

use std::collections::HashSet;

use jiff::{SignedDuration, Timestamp};
use proptest::prelude::*;

use super::*;
use crate::testkit::{Builder, at, ride, show, spec, timetable};
use crate::timetable::{CallIdx, FootpathIdx, PerStation, StationIdx, TripIdx};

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
        min_transfer: min(5),
        missed_by: SignedDuration::ZERO,
        keep_detours: false,
        forward_only: false,
        max_nodes: 1_000_000,
    }
}

fn station(tt: &Timetable, name: &str) -> StationIdx {
    StationIdx(tt.stations.iter().position(|s| s.name == name).unwrap_or_else(|| panic!("no station {name}")))
}

fn walk(tt: &Timetable, from: &str, to: &str) -> Step {
    let (from, to) = (station(tt, from), station(tt, to));
    Step::Walk { footpath: FootpathIdx(tt.footpaths.iter().position(|f| f.from == from && f.to == to).unwrap()) }
}

/// The connections found, sorted; each must be listed once.
fn shown(tt: &Timetable, result: &Enumeration) -> Vec<String> {
    let mut out: Vec<String> = result.chains.iter().map(|c| show(tt, &c.steps)).collect();
    out.sort();
    let unique: HashSet<&String> = out.iter().collect();
    assert_eq!(unique.len(), out.len(), "a connection is listed twice: {out:#?}");
    out
}

fn listed(tt: &Timetable, limits: &Limits) -> Vec<String> {
    shown(tt, &enumerate(&Network::new(tt).unwrap(), limits).unwrap())
}

fn sorted(expected: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = expected.iter().map(|&s| s.to_owned()).collect();
    v.sort();
    v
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
    assert_eq!(listed(&tt, &limits(&tt, "08:00", "09:00")), sorted(&["RE 2 A-D", "RE 3 A-D"]));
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
        (15, &["RE 2 A-D", "RE 3 A-D", "RE 5 A-B / RB 6 B-D"]),
        (16, &["RE 2 A-D", "RE 3 A-D", "RE 4 A-D", "RE 5 A-B / RB 6 B-D"]),
    ];
    for (extra, expected) in cases {
        let limits = Limits { extra_time: min(extra), ..limits(&tt, "08:00", "09:00") };
        let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
        assert_eq!(result.fastest, Some(min(60)));
        assert_eq!(shown(&tt, &result), sorted(expected), "extra {extra} min");
    }
}

/// `fastest` is a connection the enumeration can list: it leaves inside the
/// window and never walks twice in a row. Otherwise the limit is cut below
/// every real connection and nothing is listed. A walk to a train first is
/// such a connection: it leaves when the walk starts.
#[test]
fn fastest_is_a_connection_the_search_can_list() {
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
    let cases = [
        (wait_for_later_train, 120, "RE 1 A-D"),
        (walk_first, 31, "walk A-A2 / RE 5 A2-D"),
        (walk_too_late, 60, "RE 1 A-D"),
        (two_walks, 60, "RE 1 A-B / RE 3 B-D"),
    ];
    for (b, fastest, only) in cases {
        let tt = b.build("A", "D");
        let limits = Limits { extra_time: SignedDuration::ZERO, ..limits(&tt, "08:00", "08:00") };
        let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
        assert_eq!((result.fastest, shown(&tt, &result)), (Some(min(fastest)), vec![only.to_owned()]));
    }
}

/// Pruning by remaining travel time must not use planned ride times where the
/// train runs faster live: ICE 2 leaves 10 min late and makes up 6.
#[test]
fn a_train_catching_up_its_delay_is_not_pruned() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("C", "08:30", "")]);
    b.trip("ICE 2", &[("C", "", "08:21+10"), ("D", "09:21+4", "")]);
    let tt = b.build("A", "D");
    let limits = Limits { extra_time: SignedDuration::ZERO, ..limits(&tt, "08:00", "08:00") };
    let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
    assert_eq!((result.fastest, shown(&tt, &result)), (Some(min(85)), vec!["RE 1 A-C / ICE 2 C-D".to_owned()]));
}

/// Merged data can lack a departure time at a stop in the middle: the train
/// is ridden through it (and can be left there), but not boarded there.
#[test]
fn a_stop_without_departure_time_is_ridden_through() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:30", ""), ("D", "09:00", "")]);
    b.walk("B", "W", 1);
    let tt = b.build("A", "D");
    assert_eq!(listed(&tt, &limits(&tt, "08:00", "08:00")), ["RE 1 A-D"]);
    let net = Network::new(&tt).unwrap();
    let (a, bb) = (station(&tt, "A"), station(&tt, "B"));
    assert_eq!((net.lower_bound[a], net.bound[a]), (Some(min(60)), Some(min(60))));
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
fn max_changes_bounds_the_rides_and_deepening_lists_each_connection_once() {
    let tt = three_ways();
    let cases: [(usize, &[&str]); 3] = [
        (0, &["ICE 5 A-D"]),
        (1, &["ICE 5 A-D", "IC 4 A-C / RB 3 C-D"]),
        (2, &["ICE 5 A-D", "IC 4 A-C / RB 3 C-D", "RB 1 A-B / RB 2 B-C / RB 3 C-D"]),
    ];
    for (max_changes, expected) in cases {
        let limits = Limits { max_changes, ..limits(&tt, "08:00", "08:10") };
        let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
        assert_eq!(shown(&tt, &result), sorted(expected), "max {max_changes} changes");
        assert_eq!(result.complete_up_to, Some(max_changes));
    }
}

#[test]
fn hitting_the_effort_cap_keeps_fewer_changes_complete() {
    let tt = three_ways();
    let net = Network::new(&tt).unwrap();
    let direct_only = enumerate(&net, &Limits { max_changes: 0, ..limits(&tt, "08:00", "08:10") }).unwrap().nodes;
    // (cap, complete up to)
    let cases = [(direct_only - 1, None), (direct_only, Some(0)), (1_000_000, Some(2))];
    for (max_nodes, complete) in cases {
        let limits = Limits { max_changes: 2, max_nodes, ..limits(&tt, "08:00", "08:10") };
        let result = enumerate(&net, &limits).unwrap();
        assert_eq!(result.complete_up_to, complete, "cap {max_nodes}");
        if complete == Some(0) {
            let direct: Vec<String> =
                result.chains.iter().filter(|c| c.changes() == 0).map(|c| show(&tt, &c.steps)).collect();
            assert_eq!(direct, ["ICE 5 A-D"]);
        }
    }
}

#[test]
fn no_connections_means_no_fastest_and_nothing_cut() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("D", "", "08:00"), ("A", "09:00", "")]);
    let tt = b.build("A", "D");
    let result = enumerate(&Network::new(&tt).unwrap(), &limits(&tt, "08:00", "09:00")).unwrap();
    assert!(result.chains.is_empty());
    assert_eq!((result.fastest, result.complete_up_to), (None, Some(5)));
}

#[test]
fn changes_missed_by_up_to_missed_by_are_listed_with_negative_buffer() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00"), ("B", "08:57+3", "")]); // arrives 09:00
    b.trip("RE 54", &[("B", "", "08:54"), ("D", "09:54", "")]);
    b.trip("RE 55", &[("B", "", "08:55"), ("D", "09:55", "")]);
    b.trip("RE 56", &[("B", "", "08:50+6"), ("D", "09:50+6", "")]); // leaves 08:56
    b.trip("RE 60", &[("B", "", "09:00"), ("D", "10:00", "")]);
    b.trip("RE 61", &[("B", "", "09:01"), ("D", "10:01", "")]);
    let tt = b.build("A", "D");
    let cases: [(i64, &[(&str, i64)]); 3] = [
        // Any change that works is listed, however short.
        (0, &[("RE 60", 0), ("RE 61", 1)]),
        (5, &[("RE 55", -5), ("RE 56", -4), ("RE 60", 0), ("RE 61", 1)]),
        (6, &[("RE 54", -6), ("RE 55", -5), ("RE 56", -4), ("RE 60", 0), ("RE 61", 1)]),
    ];
    for (missed_by, expected) in cases {
        let limits = Limits { missed_by: min(missed_by), ..limits(&tt, "08:00", "08:00") };
        let mut found: Vec<(String, i64)> = enumerate(&Network::new(&tt).unwrap(), &limits)
            .unwrap()
            .chains
            .iter()
            .map(|c| {
                let second = c.rides().nth(1).unwrap().trip;
                (tt.trips[second.0].label.clone(), c.min_slack(&tt).unwrap().unwrap().as_mins())
            })
            .collect();
        found.sort();
        let expected: Vec<(String, i64)> = expected.iter().map(|&(l, s)| (l.to_owned(), s)).collect();
        assert_eq!(found, expected, "missed by {missed_by}");
    }
}

#[test]
fn no_station_is_visited_twice_not_even_passing_through() {
    let mut b = Builder::new();
    b.trip("RB 1", &[("A", "", "08:00"), ("B", "08:30", "08:31"), ("C", "09:00", "")]);
    // From C back through B (passed on RB 1): only boardable at B.
    b.trip("RB 2", &[("C", "", "09:10"), ("B", "09:40", "09:41"), ("D", "10:10", "")]);
    // Through the origin.
    b.trip("RB 3", &[("B", "", "08:40"), ("A", "09:00", "09:01"), ("D", "09:30", "")]);
    let tt = b.build("A", "D");
    assert_eq!(listed(&tt, &limits(&tt, "08:00", "08:00")), ["RB 1 A-B / RB 2 B-D"]);
}

#[test]
fn walks_between_and_after_trains_but_never_two_in_a_row() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:30", "")]);
    b.walk("B", "B2", 5);
    b.trip("RE 2", &[("B2", "", "08:40"), ("D", "09:10", "")]);
    b.walk("B", "B3", 3);
    b.walk("B3", "B4", 2);
    b.trip("RE 3", &[("B4", "", "08:45"), ("D", "09:05", "")]);
    b.trip("RE 4", &[("A", "", "08:02"), ("C", "08:20", "")]);
    b.walk("C", "D", 15);
    let tt = b.build("A", "D");
    assert_eq!(
        listed(&tt, &limits(&tt, "08:00", "08:10")),
        sorted(&["RE 1 A-B / walk B-B2 / RE 2 B2-D", "RE 4 A-C / walk C-D"])
    );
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
    for (extra, expected) in [(0, &["RE 1 A-D"][..]), (1, &["RE 1 A-D", "RE 2 A-C / walk C-D"])] {
        let limits = Limits { extra_time: min(extra), ..limits(&tt, "08:00", "08:00") };
        assert_eq!(listed(&tt, &limits), sorted(expected), "extra {extra}");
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
        max_nodes: 1000,
        ..limits(&tt, "08:00", "08:00")
    };
    let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
    assert_eq!(shown(&tt, &result), sorted(&["RE 1 A-D", "RE 2 A-C / walk C-D"]));
    assert_eq!(result.fastest, Some(min(60)));
}

#[test]
fn a_walk_too_long_to_end_is_never_taken() {
    let mut tt = direct_or_walk();
    for fp in &mut tt.footpaths {
        fp.duration = SignedDuration::MAX;
    }
    assert_eq!(listed(&tt, &limits(&tt, "08:00", "08:00")), ["RE 1 A-D"]);
    // Walking all the way: as long as the walk.
    assert_eq!(fastest_journeys(&tt).unwrap()[station(&tt, "C")], Some(SignedDuration::MAX));
    let chain = Chain { steps: vec![ride(&tt, "RE 2", "A", "C"), walk(&tt, "C", "D")] };
    let err = chain.arrival(&tt).unwrap_err().to_string();
    assert!(err.contains("arrival after the last walk") && err.contains("out of range"), "{err}");
}

#[test]
fn a_timetable_referring_to_a_missing_station_is_an_error() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("D", "09:00", "")]);
    let mut tt = b.build("A", "D");
    tt.trips[0].calls[0].station = StationIdx(99);
    assert_eq!(Network::new(&tt).err().map(|e| e.to_string()), Some("no station 99 in the timetable".to_owned()));
    let chain = Chain { steps: vec![Step::Ride { trip: TripIdx(7), board: CallIdx(0), alight: CallIdx(1) }] };
    assert!(chain.departure(&tt).is_err() && chain.arrival(&tt).is_err() && chain.transfers(&tt).is_err());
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
    assert_eq!(listed(&tt, &limits(&tt, "08:00", "08:10")), ["ICE 1 A-D"]);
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
    let all = ["ICE 1 Mannheim-Frankfurt", "S 2 Mannheim-Heidelberg / ECE 3 Heidelberg-Frankfurt"];
    for (forward_only, expected) in [(false, &all[..]), (true, &all[..1])] {
        let limits = Limits { forward_only, ..limits(&tt, "08:00", "09:00") };
        assert_eq!(listed(&tt, &limits), sorted(expected), "forward only {forward_only}");
    }
}

/// ICE 774 to Kassel, then ICE 772, which also left Mannheim: pointless, as
/// 772 could have been taken from the start. ICE 770 left Mannheim before the
/// chain did, so changing to it is fine.
#[test]
fn trains_leaving_the_origin_after_the_chain_are_not_boarded_later() {
    type Stop = (&'static str, &'static str);
    let mut b = Builder::new();
    let stops = |dep, fra: Stop, kassel: Stop, end: (&'static str, &'static str, &'static str)| {
        [("Mannheim", "", dep), ("Frankfurt", fra.0, fra.1), ("Kassel", kassel.0, kassel.1), end]
    };
    b.trip("ICE 774", &stops("08:00", ("08:40", "08:45"), ("10:00", "10:02"), ("Berlin", "12:00", "")));
    b.trip("ICE 772", &stops("08:30", ("09:10", "09:15"), ("10:30", "10:32"), ("Hamburg", "12:00", "")));
    b.trip("ICE 770", &stops("07:50", ("08:30", "08:35"), ("10:20", "10:22"), ("Hamburg", "12:10", "")));
    let tt = b.build("Mannheim", "Hamburg");
    let kept = ["ICE 772 Mannheim-Hamburg", "ICE 774 Mannheim-Kassel / ICE 770 Kassel-Hamburg"];
    let detours =
        ["ICE 774 Mannheim-Frankfurt / ICE 772 Frankfurt-Hamburg", "ICE 774 Mannheim-Kassel / ICE 772 Kassel-Hamburg"];
    let limits = |keep_detours| Limits { keep_detours, ..limits(&tt, "08:00", "08:30") };
    assert_eq!(listed(&tt, &limits(false)), sorted(&kept));
    assert_eq!(listed(&tt, &limits(true)), sorted(&[kept, detours].concat()));
}

/// Hamburg Hbf: ICE 2 arrives `arrive`, RJ 384 leaves 12:50 for Altona
/// (13:15/13:20) and København; S 1 leaves `s1` and reaches Altona 10 min later.
fn hamburg(arrive: &str, s1: (&str, &str)) -> Timetable {
    let mut b = Builder::new();
    b.trip("ICE 2", &[("Frankfurt", "", "08:00"), ("Hamburg", arrive, "")]);
    b.trip("RJ 384", &[("Hamburg", "", "12:50"), ("Altona", "13:15", "13:20"), ("København", "17:40", "")]);
    b.trip("S 1", &[("Hamburg", "", s1.0), ("Altona", s1.1, "")]);
    b.build("Frankfurt", "København")
}

/// Changing to a train that called at an earlier stop of the chain is a
/// detour if it was catchable there comfortably (≥ min transfer) and with at
/// least the worst buffer the detour leaves.
#[test]
fn detours_are_pruned_unless_they_raise_the_worst_buffer() {
    let direct = "ICE 2 Frankfurt-Hamburg / RJ 384 Hamburg-København";
    let detour = "ICE 2 Frankfurt-Hamburg / S 1 Hamburg-Altona / RJ 384 Altona-København";
    // (ICE arrival, S 1, min transfer, detour kept)
    let cases = [
        // 14 min direct vs 16 and 18 on the detour: kept.
        ("12:36", ("12:52", "13:02"), 5, true),
        // 14 min direct vs 14 and 20: no better, pruned.
        ("12:36", ("12:50", "13:00"), 5, false),
        // 3 min direct is no comfortable change, even against a 1 min one.
        ("12:47", ("12:48", "12:58"), 5, true),
        // … unless the minimum transfer is 3 min.
        ("12:47", ("12:48", "12:58"), 3, false),
    ];
    for (arrive, s1, min_transfer, kept) in cases {
        let tt = hamburg(arrive, s1);
        let limits = Limits { min_transfer: min(min_transfer), ..limits(&tt, "08:00", "08:00") };
        let expected = if kept { sorted(&[direct, detour]) } else { vec![direct.to_owned()] };
        assert_eq!(listed(&tt, &limits), expected, "{arrive} {s1:?} min transfer {min_transfer}");
        let keep = Limits { keep_detours: true, ..limits };
        assert_eq!(listed(&tt, &keep), sorted(&[direct, detour]), "keep detours");
    }
}

/// Arriving at Hamburg Hbf 11:51 and taking the RE 7 to Schleswig (11 min
/// change) for the RJ that leaves Hamburg Hbf at 12:38 is pruned.
#[test]
fn detour_to_a_later_stop_of_the_same_train_is_pruned() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("Frankfurt", "", "07:00"), ("Hamburg", "11:51", "")]);
    b.trip("RE 7", &[("Hamburg", "", "12:02"), ("Schleswig", "12:50", "")]);
    b.trip("RJ 384", &[("Hamburg", "", "12:38"), ("Schleswig", "13:20", "13:22"), ("København", "16:00", "")]);
    let tt = b.build("Frankfurt", "København");
    let direct = "ICE 1 Frankfurt-Hamburg / RJ 384 Hamburg-København";
    let detour = "ICE 1 Frankfurt-Hamburg / RE 7 Hamburg-Schleswig / RJ 384 Schleswig-København";
    assert_eq!(listed(&tt, &limits(&tt, "07:00", "07:00")), [direct]);
    let keep = Limits { keep_detours: true, ..limits(&tt, "07:00", "07:00") };
    assert_eq!(listed(&tt, &keep), sorted(&[direct, detour]));
}

/// Arriving at Hamburg 12:00, the RJ leaves 12:10 (10 min). The detour via
/// Harburg and Lüneburg changes 20 min at Hamburg and 20 at Lüneburg; its
/// worst buffer is the change at Harburg in between.
#[test]
fn detour_worst_buffer_counts_every_change_since_the_earlier_stop() {
    let direct = "ICE 1 Frankfurt-Hamburg / RJ 384 Hamburg-København";
    let detour = "ICE 1 Frankfurt-Hamburg / S 3 Hamburg-Harburg / RB 31 Harburg-Lüneburg / RJ 384 Lüneburg-København";
    // (RB 31 leaves Harburg, detour kept)
    let cases = [
        // 2 min at Harburg: the 10 min direct change is better, pruned.
        ("12:32", false),
        // 15 min at Harburg: every change of the detour beats 10 min, kept.
        ("12:45", true),
    ];
    for (rb, kept) in cases {
        let mut b = Builder::new();
        b.trip("ICE 1", &[("Frankfurt", "", "08:00"), ("Hamburg", "12:00", "")]);
        b.trip("S 3", &[("Hamburg", "", "12:20"), ("Harburg", "12:30", "")]);
        b.trip("RB 31", &[("Harburg", "", rb), ("Lüneburg", "12:55", "")]);
        b.trip("RJ 384", &[("Hamburg", "", "12:10"), ("Lüneburg", "13:15", "13:15"), ("København", "17:40", "")]);
        let tt = b.build("Frankfurt", "København");
        let limits = limits(&tt, "08:00", "08:00");
        let expected = if kept { sorted(&[direct, detour]) } else { vec![direct.to_owned()] };
        assert_eq!(listed(&tt, &limits), expected, "RB 31 at {rb}");
        let keep = Limits { keep_detours: true, ..limits };
        assert_eq!(listed(&tt, &keep), sorted(&[direct, detour]), "keep detours");
    }
}

/// Boarding the train at an earlier stop is the alternative only if the train
/// gets from there to where the chain boards it without passing a station
/// the chain had visited by then. RB 3 calls at P, but from P it passes V,
/// which RE 1 ran through (cancelled there): RE 1, RB 2 and RB 3, the only
/// connection, is no detour. The RJ passes Harburg, which only RE 7 of the
/// detour ran through: pruned.
#[test]
fn detour_counts_only_a_boarding_the_chain_could_have_made() {
    let mut b = Builder::new();
    let re1 = b.trip("RE 1", &[("A", "", "08:00"), ("V", "08:05", "08:05"), ("P", "08:10", "")]);
    b.cancel(re1, "V");
    b.trip("RB 2", &[("P", "", "08:12"), ("H", "08:20", "")]);
    b.trip("RB 3", &[("P", "", "08:15"), ("V", "08:18", "08:18"), ("H", "08:30", "08:30"), ("D", "08:50", "")]);
    let tt = b.build("A", "D");
    let result = enumerate(&Network::new(&tt).unwrap(), &limits(&tt, "08:00", "08:00")).unwrap();
    assert_eq!((result.fastest, shown(&tt, &result)), (Some(min(50)), sorted(&["RE 1 A-P / RB 2 P-H / RB 3 H-D"])));

    let mut b = Builder::new();
    b.trip("ICE 1", &[("Frankfurt", "", "07:00"), ("Hamburg", "11:51", "")]);
    b.trip("RE 7", &[("Hamburg", "", "12:02"), ("Harburg", "12:10", "12:10"), ("Schleswig", "12:50", "")]);
    b.trip(
        "RJ 384",
        &[
            ("Hamburg", "", "12:38"),
            ("Harburg", "12:48", "12:48"),
            ("Schleswig", "13:20", "13:22"),
            ("København", "16:00", ""),
        ],
    );
    let tt = b.build("Frankfurt", "København");
    assert_eq!(listed(&tt, &limits(&tt, "07:00", "07:00")), ["ICE 1 Frankfurt-Hamburg / RJ 384 Hamburg-København"]);
}

/// RB 3 is cancelled at P, so the chain cannot board it there: RE 1, RB 2
/// and RB 3, the only connection, is no detour.
#[test]
fn detour_counts_no_boarding_at_a_cancelled_stop() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("P", "08:10", "")]);
    b.trip("RB 2", &[("P", "", "08:12"), ("H", "08:20", "")]);
    let rb3 =
        b.trip("RB 3", &[("Q", "", "08:05"), ("P", "08:15", "08:15"), ("H", "08:30", "08:30"), ("D", "08:50", "")]);
    b.cancel(rb3, "P");
    let tt = b.build("A", "D");
    let result = enumerate(&Network::new(&tt).unwrap(), &limits(&tt, "08:00", "08:00")).unwrap();
    assert_eq!((result.fastest, shown(&tt, &result)), (Some(min(50)), sorted(&["RE 1 A-P / RB 2 P-H / RB 3 H-D"])));
}

/// Boarding RB 3 at P instead of H, the chain also passes S (cancelled
/// there), so onward rides through S rule that alternative out: RE 1, RB 2,
/// RB 3 and RB 4 via S is the only connection. Onward rides around S leave
/// it, and the detour is pruned.
#[test]
fn detour_counts_only_an_alternative_the_onward_rides_allow() {
    // (RB 4 passes S, listed)
    let cases =
        [(true, &["RE 1 A-P / RB 2 P-H / RB 3 H-X / RB 4 X-D"][..]), (false, &["RE 1 A-P / RB 3 P-X / RB 4 X-D"])];
    for (via_s, expected) in cases {
        let mut b = Builder::new();
        b.trip("RE 1", &[("A", "", "08:00"), ("P", "08:10", "")]);
        b.trip("RB 2", &[("P", "", "08:12"), ("H", "08:18", "")]);
        let rb3 =
            b.trip("RB 3", &[("P", "", "08:20"), ("S", "08:25", "08:25"), ("H", "08:30", "08:30"), ("X", "08:40", "")]);
        b.cancel(rb3, "S");
        let via = if via_s { "S" } else { "T" };
        b.trip("RB 4", &[("X", "", "08:45"), (via, "08:50", "08:50"), ("D", "09:00", "")]);
        let tt = b.build("A", "D");
        let result = enumerate(&Network::new(&tt).unwrap(), &limits(&tt, "08:00", "08:00")).unwrap();
        assert_eq!((result.fastest, shown(&tt, &result)), (Some(min(60)), sorted(expected)), "RB 4 via {via}");
    }
}

/// Walking from A to B for Bus 1 leaves A at 08:25 and takes 35 min.
/// Boarding Bus 1 at A instead counts as the alternative only if it is
/// listed: leaving A at 08:00 it takes 60 min, within the travel time limit
/// only from 25 min extra on. Otherwise the walk is the only connection.
#[test]
fn detour_from_the_origin_after_a_walk_counts_only_a_listed_alternative() {
    // (Bus 1 leaves A, extra minutes, listed)
    let cases = [
        ("08:00", 0, "walk A-B / Bus 1 B-D"),
        ("08:00", 24, "walk A-B / Bus 1 B-D"),
        ("08:00", 25, "Bus 1 A-D"),
        ("08:25", 0, "Bus 1 A-D"),
    ];
    for (leaves_a, extra, only) in cases {
        let mut b = Builder::new();
        b.trip("Bus 1", &[("A", "", leaves_a), ("B", "08:30", "08:35"), ("D", "09:00", "")]);
        b.walk("A", "B", 10);
        let tt = b.build("A", "D");
        let limits = Limits { extra_time: min(extra), ..limits(&tt, "08:00", "08:30") };
        let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
        let expected = (Some(min(35)), vec![only.to_owned()]);
        assert_eq!((result.fastest, shown(&tt, &result)), expected, "Bus 1 at {leaves_a}, {extra} min extra");
    }
}

/// Walking from A to T at 08:59 for T1 and changing at X to T2 takes 31 min.
/// Walking to T2 at T instead leaves A at 08:29 and takes 61 min: the
/// alternative only from 30 min extra on, as at the origin itself.
#[test]
fn detour_from_where_a_walk_from_the_origin_led_counts_only_a_listed_alternative() {
    // (extra minutes, listed)
    let cases = [(0, "walk A-T / T1 T-X / T2 X-D"), (29, "walk A-T / T1 T-X / T2 X-D"), (30, "walk A-T / T2 T-D")];
    for (extra, only) in cases {
        let mut b = Builder::new();
        b.walk("A", "T", 1);
        b.trip("T1", &[("T", "", "09:00"), ("X", "09:10", "")]);
        b.trip("T2", &[("T", "", "08:30"), ("X", "09:20", "09:20"), ("D", "09:30", "")]);
        let tt = b.build("A", "D");
        let limits = Limits { extra_time: min(extra), ..limits(&tt, "08:00", "09:00") };
        let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
        let expected = (Some(min(31)), vec![only.to_owned()]);
        assert_eq!((result.fastest, shown(&tt, &result)), expected, "{extra} min extra");
    }
}

/// Boarding the train where it starts the connection (the origin, or where a
/// walk from it led) counts as the alternative only if that leaves the origin
/// within the window: the search lists no connection leaving after it.
#[test]
fn detour_from_the_origin_counts_no_alternative_leaving_after_the_window() {
    // (scenario, window end, fastest minutes, listed)
    let cases = [
        ("train", "08:30", 45, "X A-B / Y B-D"),
        ("train", "08:35", 35, "Y A-D"),
        ("walk", "08:30", 30, "walk A-B / Bus 1 B-D"),
        ("walk", "08:35", 25, "Bus 1 A-D"),
        ("walked", "08:30", 32, "walk A-T / T1 T-X / T2 X-D"),
        ("walked", "08:44", 16, "walk A-T / T2 T-D"),
        ("boarded", "08:00", 30, "walk A-T / T2 T-D"),
    ];
    for (scenario, until, fastest, only) in cases {
        let mut b = Builder::new();
        match scenario {
            // X to B for Y, which leaves A after the window.
            "train" => {
                b.trip("X", &[("A", "", "08:25"), ("B", "08:40", "")]);
                b.trip("Y", &[("A", "", "08:35"), ("B", "08:45", "08:50"), ("D", "09:10", "")]);
            }
            // Walking to B for Bus 1, which leaves A after the window.
            "walk" => {
                b.trip("Bus 1", &[("A", "", "08:35"), ("B", "08:45", "08:45"), ("D", "09:00", "")]);
                b.walk("A", "B", 15);
            }
            // Walking to T for T1 and changing at X to T2, which leaves T as T1 does: a walk
            // after leaving A, at the window's end.
            "boarded" => {
                b.walk("A", "T", 5);
                b.trip("T1", &[("T", "", "08:05"), ("X", "08:10", "")]);
                b.trip("T2", &[("T", "", "08:05"), ("X", "08:20", "08:20"), ("D", "08:30", "")]);
            }
            // Walking to T for T1 and changing at X to T2, which leaves T a walk after the window.
            _ => {
                b.walk("A", "T", 1);
                b.trip("T1", &[("T", "", "08:29"), ("X", "08:40", "")]);
                b.trip("T2", &[("T", "", "08:45"), ("X", "08:50", "08:50"), ("D", "09:00", "")]);
            }
        }
        let tt = b.build("A", "D");
        let limits = Limits { extra_time: SignedDuration::ZERO, ..limits(&tt, "08:00", until) };
        let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
        let expected = (Some(min(fastest)), vec![only.to_owned()]);
        assert_eq!((result.fastest, shown(&tt, &result)), expected, "{scenario} until {until}");
    }
}

/// Boarding T at A instead of walking to B for it is the alternative only if
/// it reaches every stop within the limit, not just D: after the change at X
/// missed by 3 min, D is reached before X, and T's ride ends at a stop
/// arriving after the deadline.
#[test]
fn detour_from_the_origin_counts_an_alternative_reaching_every_stop_in_time() {
    let mut b = Builder::new();
    b.walk("A", "B", 10);
    b.trip("T", &[("A", "", "08:00"), ("B", "08:20", "08:20"), ("X", "09:00", "")]);
    b.trip("U", &[("X", "", "08:57"), ("D", "08:59", "")]);
    let tt = b.build("A", "D");
    // (extra minutes, listed): T from A takes 59 min, but reaches X 60 min after leaving.
    let cases = [(9, "walk A-B / T B-X / U X-D"), (10, "walk A-B / T B-X / U X-D"), (11, "T A-X / U X-D")];
    for (extra, only) in cases {
        let limits = Limits { missed_by: min(5), extra_time: min(extra), ..limits(&tt, "08:00", "08:30") };
        let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
        assert_eq!((result.fastest, shown(&tt, &result)), (Some(min(49)), vec![only.to_owned()]), "extra {extra}");
    }
}

/// With `--forward-only`, boarding T at the earlier stop P (the origin, or
/// where the chain changed) instead of where the walk from it led counts as
/// the alternative only if that ride reduces the best case too. V, outside
/// the window, makes P as close to D as X by the best case: T from P to X is
/// no progress, never listed, and the walk to T stays the only connection.
#[test]
fn with_forward_only_detour_counts_only_an_alternative_reducing_the_best_case() {
    // (P is the origin, V's shortcut, listed)
    let cases = [
        (true, true, "walk P-W / T W-X / U X-D"),
        (true, false, "T P-X / U X-D"),
        (false, true, "R A-P / walk P-W / T W-X / U X-D"),
        (false, false, "R A-P / T P-X / U X-D"),
    ];
    for (at_origin, shortcut, only) in cases {
        let mut b = Builder::new();
        if !at_origin {
            b.trip("R", &[("A", "", "08:00"), ("P", "08:05", "")]);
        }
        b.walk("P", "W", 5);
        b.trip("T", &[("P", "", "08:15"), ("W", "08:20", "08:20"), ("X", "08:35", "")]);
        b.trip("U", &[("X", "", "08:40"), ("D", "09:00", "")]);
        if shortcut {
            b.trip("V", &[("P", "", "07:00"), ("D", "07:20", "")]);
        }
        let tt = b.build(if at_origin { "P" } else { "A" }, "D");
        let limits = Limits { forward_only: true, ..limits(&tt, "08:00", "09:00") };
        let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
        let fastest = if at_origin { 45 } else { 60 };
        let expected = (Some(min(fastest)), vec![only.to_owned()]);
        assert_eq!((result.fastest, shown(&tt, &result)), expected, "at origin {at_origin}, shortcut {shortcut}");
    }
}

/// With `--forward-only`, after the walk from P to W (which raises the best
/// case), boarding T at P instead counts per stop the chain leaves it at:
/// leaving at X, as close to D as P by the best case, the alternative is no
/// progress and the walk stays; leaving at Y, it is, and the walk is pruned.
#[test]
fn with_forward_only_detour_counts_the_alternative_where_the_chain_leaves_the_train() {
    let mut b = Builder::new();
    b.walk("P", "W", 5);
    b.trip("T", &[("P", "", "08:15"), ("W", "08:20", "08:20"), ("X", "08:35", "08:35"), ("Y", "08:50", "")]);
    b.trip("U", &[("X", "", "08:40"), ("D", "09:00", "")]);
    b.trip("Z", &[("Y", "", "08:52"), ("D", "08:57", "")]);
    b.trip("V", &[("P", "", "07:00"), ("D", "07:20", "")]);
    let tt = b.build("P", "D");
    let limits = Limits { forward_only: true, ..limits(&tt, "08:00", "09:00") };
    let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
    let expected = (Some(min(42)), sorted(&["T P-Y / Z Y-D", "walk P-W / T W-X / U X-D"]));
    assert_eq!((result.fastest, shown(&tt, &result)), expected);
}
/// RNV 4 → S 1 changing at Ludwigshafen Hbf or at Ludwigshafen Mitte: both listed.
#[test]
fn same_trains_changing_at_different_stations_are_all_kept() {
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
    assert_eq!(
        listed(&tt, &limits(&tt, "08:00", "08:00")),
        sorted(&[
            "RNV 4 Bad Dürkheim-Lu Hbf / S 1 Lu Hbf-Heidelberg",
            "RNV 4 Bad Dürkheim-Lu Mitte / S 1 Lu Mitte-Heidelberg"
        ])
    );
}

#[test]
fn groups_by_first_and_last_train_feasible_first_then_arrival_changes_buffer() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00"), ("B", "08:30", "08:31"), ("C", "08:36+20", "")]);
    b.trip("RE 3", &[("B", "", "08:40"), ("C", "08:50", "08:51"), ("E", "09:00", "09:01"), ("D", "09:30", "")]);
    b.trip("S 6", &[("B", "", "08:32"), ("E", "08:55", "")]);
    b.walk("B", "E", 10);
    b.trip("ICE 2", &[("A", "", "08:10"), ("F", "08:40", "")]);
    b.trip("RE 4", &[("F", "", "08:45"), ("D", "09:20", "")]);
    b.trip("RE 5", &[("F", "", "08:40"), ("D", "09:25", "")]); // no buffer, but caught
    b.trip("RE 8", &[("F", "", "08:39"), ("D", "09:10", "")]);
    b.trip("ICE 9", &[("A", "", "08:20"), ("D", "09:20", "")]);
    b.trip("IC 10", &[("A", "", "08:25"), ("D", "09:20", "")]);
    let tt = b.build("A", "D");
    let r = |label, from, to| ride(&tt, label, from, to);
    let chains = [
        vec![r("ICE 2", "A", "F"), r("RE 8", "F", "D")], // missed by 1, arrives 09:10
        vec![r("ICE 1", "A", "C"), r("RE 3", "C", "D")], // missed by 5
        vec![r("ICE 1", "A", "B"), r("S 6", "B", "E"), r("RE 3", "E", "D")], // 2 changes, min 2
        vec![r("ICE 1", "A", "B"), r("RE 3", "B", "D")], // 10 min
        vec![r("ICE 1", "A", "B"), walk(&tt, "B", "E"), r("RE 3", "E", "D")], // 21 min
        vec![r("ICE 2", "A", "F"), r("RE 4", "F", "D")], // 09:20, one change
        vec![r("ICE 2", "A", "F"), r("RE 5", "F", "D")], // 09:25, zero buffer
        vec![r("IC 10", "A", "D")],                      // 09:20 direct, leaves 08:25
        vec![r("ICE 9", "A", "D")],                      // 09:20 direct, leaves 08:20
    ];
    let groups = group(&tt, chains.into_iter().map(|steps| Chain { steps }).collect()).unwrap();
    let got: Vec<Vec<String>> = groups.iter().map(|g| g.chains.iter().map(|c| show(&tt, &c.steps)).collect()).collect();
    let expected = [
        &["ICE 9 A-D"][..],
        &["IC 10 A-D"],
        &["ICE 2 A-F / RE 4 F-D"],
        &["ICE 2 A-F / RE 5 F-D"],
        &[
            "ICE 1 A-B / walk B-E / RE 3 E-D",
            "ICE 1 A-B / RE 3 B-D",
            "ICE 1 A-B / S 6 B-E / RE 3 E-D",
            "ICE 1 A-C / RE 3 C-D",
        ],
        &["ICE 2 A-F / RE 8 F-D"],
    ];
    assert_eq!(got, expected);
    for g in &groups {
        let trips: Vec<TripIdx> = g.chains[0].rides().map(|ride| ride.trip).collect();
        assert_eq!((g.first, g.last), (trips[0], trips[trips.len() - 1]));
    }
}

#[test]
fn chain_times_transfers_and_buffers() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00+2"), ("B", "08:30+4", "")]);
    b.walk("B", "B2", 5);
    b.trip("RE 2", &[("B2", "", "08:40"), ("C", "09:00", "09:02")]);
    b.trip("RE 3", &[("C", "", "09:05"), ("D", "09:30+1", "")]);
    b.walk("D", "Z", 7);
    let tt = b.build("A", "Z");
    let chain = Chain {
        steps: vec![
            ride(&tt, "ICE 1", "A", "B"),
            walk(&tt, "B", "B2"),
            ride(&tt, "RE 2", "B2", "C"),
            ride(&tt, "RE 3", "C", "D"),
            walk(&tt, "D", "Z"),
        ],
    };
    assert_eq!((chain.departure(&tt).unwrap(), chain.arrival(&tt).unwrap()), (at("08:02"), at("09:38")));
    assert_eq!(chain.changes(), 2);
    let transfers: Vec<_> = chain
        .transfers(&tt)
        .unwrap()
        .iter()
        .map(|t| (tt.stations[t.station.0].name.as_str(), t.departure, t.walk, t.slack))
        .collect();
    // At B: arrives 08:34, walks 5 min, RE 2 leaves 08:40.
    assert_eq!(transfers, [("B", at("08:40"), min(5), min(1)), ("C", at("09:05"), min(0), min(5))]);
    assert_eq!(chain.min_slack(&tt).unwrap(), Some(min(1)));

    let direct = Chain { steps: vec![ride(&tt, "RE 3", "C", "D")] };
    assert!(direct.transfers(&tt).unwrap().is_empty());
    assert_eq!((direct.min_slack(&tt).unwrap(), direct.arrival(&tt).unwrap()), (None, at("09:31")));
}

#[test]
fn earliest_arrival_by_train_from_a_start_time() {
    let mut b = Builder::new();
    // Listed before the train that reaches B: needs another pass.
    b.trip("RB 2", &[("B", "", "09:00"), ("C", "09:30", "")]);
    b.trip("RB 1", &[("A", "", "08:00"), ("B", "08:30+5", "")]);
    b.trip("RB 0", &[("A", "", "07:59"), ("G", "08:10", "")]);
    let rb4 = b.trip("RB 4", &[("A", "", "08:05"), ("X", "08:20", "08:21"), ("Y", "08:40", "")]);
    b.cancel(rb4, "X");
    let rb6 = b.trip("RB 6", &[("A", "", "08:10"), ("H", "08:30", "")]);
    b.cancel(rb6, "A");
    b.trip("RB 7", &[("A", "", "08:50"), ("K", "09:00", "")]); // after the latest departure
    b.trip("RB 8", &[("B", "", "08:31"), ("M", "08:50", "")]); // gone before RB 1 arrives
    b.trip("RB 9", &[("B", "", "08:35"), ("N", "08:50", "")]); // leaves as RB 1 arrives
    b.walk("C", "E", 5);
    b.walk("E", "F", 5); // a second walk
    b.walk("A", "W", 1); // a walk before any train
    let tt = b.build("A", "F");
    let ea = earliest_arrival(&tt, station(&tt, "A"), at("08:00"), at("08:45"), SignedDuration::ZERO).unwrap();
    let cases = [
        ("A", Some("08:00")),
        ("B", Some("08:35")),
        ("C", Some("09:30")),
        ("E", Some("09:35")),
        ("F", None),
        ("G", None),
        ("X", None),
        ("Y", Some("08:40")),
        ("H", None),
        ("K", None),
        ("M", None),
        ("N", Some("08:50")),
        ("W", None),
    ];
    for (name, expected) in cases {
        assert_eq!(ea[station(&tt, name)], expected.map(at), "{name}");
    }
    // RB 8 is missed by 4 min.
    let ea = earliest_arrival(&tt, station(&tt, "A"), at("08:00"), at("08:45"), min(4)).unwrap();
    assert_eq!(ea[station(&tt, "M")], Some(at("08:50")));
}

/// A pass can improve trains but no walks; only a pass improving nothing
/// at all ends the scan. RB 3 is listed before RB 2, which reaches its start.
#[test]
fn earliest_arrival_scans_until_nothing_improves() {
    let mut b = Builder::new();
    b.trip("RB 3", &[("D", "", "09:00"), ("E", "09:30", "")]);
    b.trip("RB 2", &[("C", "", "08:40"), ("D", "08:50", "")]);
    b.trip("RB 1", &[("A", "", "08:00"), ("B", "08:30", "")]);
    b.walk("B", "C", 5);
    let tt = b.build("A", "E");
    let ea = earliest_arrival(&tt, station(&tt, "A"), at("08:00"), at("08:00"), SignedDuration::ZERO).unwrap();
    assert_eq!(ea[station(&tt, "E")], Some(at("09:30")));
}

/// Missed connections are listed even when nothing else gets there.
#[test]
fn missed_connections_are_listed_when_they_are_all_there_is() {
    let mut b = Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00"), ("B", "08:57+3", "")]);
    b.trip("RE 2", &[("B", "", "08:58"), ("D", "09:30", "")]);
    let tt = b.build("A", "D");
    for (missed_by, fastest, expected) in [(0, None, &[][..]), (2, Some(90), &["ICE 1 A-B / RE 2 B-D"])] {
        let limits =
            Limits { missed_by: min(missed_by), extra_time: SignedDuration::ZERO, ..limits(&tt, "08:00", "08:00") };
        let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
        assert_eq!(
            (result.fastest, shown(&tt, &result)),
            (fastest.map(min), sorted(expected)),
            "missed by {missed_by}"
        );
    }
}

/// When only missed connections exist, `fastest` is the fastest of those, not
/// a trip that reaches D, leaves it again (on through, on foot, on another
/// train, or on a train through its cancelled stop there) to C and comes back
/// on RB 3, "earlier": the search stops at D, and a train passing it marks it
/// visited, so no listed connection does that.
#[test]
fn fastest_missed_connection_never_leaves_the_destination() {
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
        let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
        assert_eq!((result.fastest, shown(&tt, &result)), (Some(min(54)), sorted(&["RE 1 A-B / RB 2 B-D"])), "{how}");
    }
}

/// RE 1, RB 3 and RB 2 get to D at 08:40, but RB 2 goes back through X,
/// where it doesn't stop (cancelled) and where RE 1 left the chain.
fn back_through_a_cancelled_stop() -> Builder {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("X", "08:10", "")]);
    b.trip("RB 3", &[("X", "", "08:15"), ("Y", "08:20", "")]);
    let rb2 = b.trip("RB 2", &[("Y", "", "08:25"), ("X", "08:30", "08:30"), ("D", "08:40", "")]);
    b.cancel(rb2, "X");
    b
}

/// `fastest` is a connection the search can list, which never passes a
/// station twice: not RE 1, RB 3 and RB 2 in 40 min, but RE 4 and a walk in
/// 60, which a 40 min limit would cut (also missing the change to RE 10 by
/// 2, a connection as fast as earliest arrival's). Without that walk only
/// RE 8, missed by 2, gets there. With missed changes going back in time,
/// RB 6, RB 7 and RB 5 get to D in 7 min, back through C; nothing else does.
#[test]
fn fastest_never_passes_a_station_twice() {
    let walk_on = || {
        let mut b = back_through_a_cancelled_stop();
        b.trip("RE 4", &[("A", "", "08:00"), ("B", "08:50", "")]);
        b.walk("B", "D", 10);
        b.trip("RE 9", &[("A", "", "08:00"), ("Q", "08:20", "")]);
        b.trip("RE 10", &[("Q", "", "08:18"), ("D", "08:40", "")]);
        b
    };
    let missed_only = || {
        let mut b = back_through_a_cancelled_stop();
        b.trip("RE 4", &[("A", "", "08:00"), ("B", "08:50", "")]);
        b.trip("RE 8", &[("B", "", "08:48"), ("D", "09:10", "")]);
        b
    };
    let back_in_time = || {
        let mut b = Builder::new();
        b.trip("RB 6", &[("A", "", "08:34"), ("C", "08:52", "")]);
        b.trip("RB 7", &[("C", "", "08:45"), ("B", "08:45", "")]);
        b.trip("RB 5", &[("B", "", "08:41"), ("C", "08:41", "08:41"), ("D", "08:41", "")]);
        b
    };
    // (timetable, missed by, extra time, fastest, listed)
    let cases = [
        (walk_on(), 0, 0, Some(60), &["RE 4 A-B / walk B-D"][..]),
        (walk_on(), 0, 20, Some(60), &["RE 4 A-B / walk B-D"]),
        (walk_on(), 5, 0, Some(60), &["RE 4 A-B / walk B-D", "RE 9 A-Q / RE 10 Q-D"]),
        (missed_only(), 0, 0, None, &[]),
        (missed_only(), 5, 0, Some(70), &["RE 4 A-B / RE 8 B-D"]),
        (back_in_time(), 7, 0, None, &[]),
    ];
    for (b, missed_by, extra, fastest, expected) in cases {
        let tt = b.build("A", "D");
        let limits = Limits { missed_by: min(missed_by), extra_time: min(extra), ..limits(&tt, "08:00", "08:34") };
        let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
        assert_eq!(
            (result.fastest, shown(&tt, &result)),
            (fastest.map(min), sorted(expected)),
            "{expected:?} missed by {missed_by}, {extra} min extra"
        );
        assert_eq!(result.complete_up_to, Some(limits.max_changes));
    }
}

/// Where earliest arrival's 40 min (back through X) isn't a connection, the
/// search for the fastest goes on until it finds connections, here RE 4 and
/// RE 5 in 55 min and RE 6 and RE 7 in 50 at once, and the fastest of them
/// bounds the list and comes along: with no change allowed, it isn't listed.
/// Found connections come in hash order, new with each search: repeated, the
/// 50 min come after the 55 in some, so keeping the first found fails.
#[test]
fn the_fastest_found_beyond_the_listed_comes_along() {
    let mut b = back_through_a_cancelled_stop();
    b.trip("RE 4", &[("A", "", "08:00"), ("B", "08:20", "")]);
    b.trip("RE 5", &[("B", "", "08:30"), ("D", "08:55", "")]);
    b.trip("RE 6", &[("A", "", "08:00"), ("C", "08:20", "")]);
    b.trip("RE 7", &[("C", "", "08:30"), ("D", "08:50", "")]);
    let tt = b.build("A", "D");
    let limits = Limits { max_changes: 0, extra_time: SignedDuration::ZERO, ..limits(&tt, "08:00", "08:00") };
    let net = Network::new(&tt).unwrap();
    for _ in 0..32 {
        let result = enumerate(&net, &limits).unwrap();
        let beyond = result.fastest_beyond.as_ref().map(|c| show(&tt, &c.steps));
        assert_eq!(
            (result.fastest, shown(&tt, &result), beyond.as_deref()),
            (Some(min(50)), sorted(&[]), Some("RE 6 A-C / RE 7 C-D"))
        );
    }
}

/// 17 states list what takes up to earliest arrival's 40 min (nothing);
/// finding that RE 4's 60 min are the fastest takes more. Cut short there,
/// `fastest` is 40 min and the list may lack connections with any changes.
#[test]
fn a_search_for_the_fastest_cut_short_leaves_the_list_incomplete() {
    let mut b = back_through_a_cancelled_stop();
    b.trip("RE 4", &[("A", "", "08:00"), ("D", "09:00", "")]);
    let tt = b.build("A", "D");
    // (cap, fastest, listed, complete up to)
    let cases: [(usize, i64, &[&str], Option<usize>); 2] =
        [(20, 40, &[], None), (1_000_000, 60, &["RE 4 A-D"], Some(5))];
    for (max_nodes, fastest, expected, complete) in cases {
        let limits = Limits { extra_time: SignedDuration::ZERO, max_nodes, ..limits(&tt, "08:00", "08:00") };
        let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
        assert_eq!(
            (result.fastest, shown(&tt, &result), result.complete_up_to),
            (Some(min(fastest)), sorted(expected), complete),
            "cap {max_nodes}"
        );
    }
}

/// Like earliest arrival, `fastest` counts connections the limits leave out,
/// none listed as fast: RE 1 to B, away from D (ICE 9 is faster from A),
/// then RE 2.
#[test]
fn fastest_counts_connections_the_limits_leave_out() {
    let away_and_back = || {
        let mut b = Builder::new();
        b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:10", "")]);
        b.trip("RE 2", &[("B", "", "08:15"), ("D", "08:40", "")]);
        b.trip("RE 3", &[("A", "", "08:00"), ("D", "09:00", "")]);
        b.trip("ICE 9", &[("A", "", "10:00"), ("D", "10:20", "")]);
        b
    };
    // (timetable, max changes, forward only, extra time, fastest, listed)
    let cases = [
        (away_and_back(), 5, false, 20, 40, &["RE 1 A-B / RE 2 B-D", "RE 3 A-D"][..]),
        (away_and_back(), 0, false, 20, 40, &["RE 3 A-D"]),
        (away_and_back(), 5, true, 20, 40, &["RE 3 A-D"]),
    ];
    for (b, max_changes, forward_only, extra, fastest, expected) in cases {
        let tt = b.build("A", "D");
        let limits = Limits { max_changes, forward_only, extra_time: min(extra), ..limits(&tt, "08:00", "08:00") };
        let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
        assert_eq!((result.fastest, shown(&tt, &result)), (Some(min(fastest)), sorted(expected)), "{expected:?}");
    }
}

#[test]
fn lower_bounds_take_the_fastest_ride_per_stretch() {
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
    // (station, planned, never above live)
    let cases = [
        ("D", Some(0), Some(0)),
        ("X", Some(1), Some(1)),
        // B → D 30 min on RE 3: X is skipped, not 10 + 1 via RE 4.
        ("B", Some(30), Some(30)),
        ("A", Some(80), Some(75)),
        ("W", Some(83), Some(78)),
        ("Q", None, None),
    ];
    for (name, planned, live) in cases {
        let s = station(&tt, name);
        assert_eq!((net.lower_bound[s], net.bound[s]), (planned.map(min), live.map(min)), "{name}");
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
    let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
    assert_eq!((result.fastest, shown(&tt, &result)), (Some(min(30)), vec!["RE 1 A-B / RE 2 B-D".to_owned()]));
}

/// RE 2 runs to X, from where nothing leads to D: the search doesn't stop
/// there, so the effort is the origin and the destination only.
#[test]
fn stations_that_cannot_reach_the_destination_are_not_explored() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("D", "09:00", "")]);
    b.trip("RE 2", &[("A", "", "08:00"), ("X", "08:30", "")]);
    b.trip("RE 3", &[("X", "", "08:40"), ("Y", "09:00", "")]);
    let tt = b.build("A", "D");
    let limits = Limits { max_changes: 0, ..limits(&tt, "08:00", "08:00") };
    let result = enumerate(&Network::new(&tt).unwrap(), &limits).unwrap();
    assert_eq!((shown(&tt, &result), result.nodes), (vec!["RE 1 A-D".to_owned()], 2));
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

#[test]
fn a_running_search_reports_rounds_states_and_finds() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:30", "")]);
    b.trip("RE 2", &[("B", "", "08:40"), ("C", "09:10", "")]);
    b.trip("RE 3", &[("A", "", "08:10"), ("C", "09:30", "")]);
    let tt = b.build("A", "C");
    let reports = std::sync::Mutex::new(Vec::new());
    let result = enumerate_reporting(&Network::new(&tt).unwrap(), &limits(&tt, "07:00", "09:00"), &|p| {
        reports.lock().unwrap().push(p);
    })
    .unwrap();
    let reports = reports.into_inner().unwrap();
    // Tests report at every state.
    assert_eq!(reports.len(), result.nodes);
    assert!(
        reports.windows(2).all(|w| w[0].nodes < w[1].nodes && w[0].changes <= w[1].changes && w[0].found <= w[1].found)
    );
    let last = reports.last().unwrap();
    assert_eq!((last.nodes, last.changes), (result.nodes, 5));
    // Counted when a state is entered, before it may record one more.
    assert!(last.found <= result.chains.len() && reports.iter().any(|p| p.changes == 1 && p.found >= 1));
}

/// Every connection the rules allow, by plain depth-first search without
/// pruning, indexes or deepening; detours kept.
struct Oracle<'a> {
    tt: &'a Timetable,
    limits: &'a Limits,
    max_duration: SignedDuration,
    lower_bound: &'a PerStation<Option<SignedDuration>>,
    visited: Vec<bool>,
    used: Vec<bool>,
    steps: Vec<Step>,
    found: HashSet<Vec<Step>>,
}

impl Oracle<'_> {
    fn chains(
        tt: &Timetable,
        limits: &Limits,
        max_duration: SignedDuration,
        lower_bound: &PerStation<Option<SignedDuration>>,
    ) -> HashSet<Vec<Step>> {
        let mut o = Oracle {
            tt,
            limits,
            max_duration,
            lower_bound,
            visited: vec![false; tt.stations.len()],
            used: vec![false; tt.trips.len()],
            steps: Vec::new(),
            found: HashSet::new(),
        };
        o.visited[limits.origin.0] = true;
        o.go(limits.origin, limits.depart_from, None, 0, false, SignedDuration::ZERO);
        o.found
    }

    fn go(
        &mut self,
        station: StationIdx,
        ready: Timestamp,
        deadline: Option<Timestamp>,
        rides: usize,
        walked: bool,
        // The walk from the origin before the first train.
        lead: SignedDuration,
    ) {
        let tt = self.tt;
        if station == tt.destination {
            self.found.insert(self.steps.clone());
            return;
        }
        if deadline.is_none() && !walked {
            for (i, fp) in tt.footpaths.iter().enumerate().filter(|(_, fp)| fp.from == station) {
                if self.visited[fp.to.0] || fp.to == tt.destination {
                    continue;
                }
                self.visited[fp.to.0] = true;
                self.steps.push(Step::Walk { footpath: FootpathIdx(i) });
                self.go(fp.to, ready + fp.duration, None, rides, true, fp.duration);
                self.steps.pop();
                self.visited[fp.to.0] = false;
            }
        }
        if let Some(deadline) = deadline.filter(|_| !walked) {
            for (i, fp) in tt.footpaths.iter().enumerate().filter(|(_, fp)| fp.from == station) {
                if self.visited[fp.to.0] || ready + fp.duration > deadline {
                    continue;
                }
                self.visited[fp.to.0] = true;
                self.steps.push(Step::Walk { footpath: FootpathIdx(i) });
                self.go(fp.to, ready + fp.duration, Some(deadline), rides, true, lead);
                self.steps.pop();
                self.visited[fp.to.0] = false;
            }
        }
        if rides > self.limits.max_changes {
            return;
        }
        for (trip, t) in tt.trips.iter().enumerate() {
            if self.used[trip] {
                continue;
            }
            for (board, call) in t.calls.iter().enumerate() {
                let Some(departure) = call.departure_time().filter(|_| call.station == station && !call.cancelled)
                else {
                    continue;
                };
                let deadline = match deadline {
                    None if (self.limits.depart_from..=self.limits.depart_until).contains(&(departure - lead)) => {
                        departure - lead + self.max_duration
                    }
                    Some(d) if departure >= ready - self.limits.missed_by => d,
                    _ => continue,
                };
                self.used[trip] = true;
                let mut passed = Vec::new();
                for (alight, c) in t.calls.iter().enumerate().skip(board + 1) {
                    let Some(arrival) = c.arrival_time() else { break };
                    if self.visited[c.station.0] || arrival < departure || arrival > deadline {
                        break;
                    }
                    self.visited[c.station.0] = true;
                    passed.push(c.station);
                    let progress = !self.limits.forward_only || self.lower_bound[c.station] < self.lower_bound[station];
                    if !c.cancelled && progress {
                        self.steps.push(Step::Ride {
                            trip: TripIdx(trip),
                            board: CallIdx(board),
                            alight: CallIdx(alight),
                        });
                        self.go(c.station, arrival, Some(deadline), rides + 1, false, lead);
                        self.steps.pop();
                    }
                }
                for s in passed {
                    self.visited[s.0] = false;
                }
                self.used[trip] = false;
            }
        }
    }
}

/// Fastest journey from each station by brute force: any trains, waits and
/// walks (one before the first train, never two in a row), revisits allowed.
/// Returns (duration, planned ride and walk time, live ride and walk time),
/// each minimised on its own.
fn journeys(tt: &Timetable, from: StationIdx) -> [Option<SignedDuration>; 3] {
    struct Best {
        tt_destination: StationIdx,
        best: [Option<SignedDuration>; 3],
    }
    impl Best {
        fn offer(&mut self, values: [SignedDuration; 3]) {
            for (b, v) in self.best.iter_mut().zip(values) {
                *b = Some(b.map_or(v, |b| b.min(v)));
            }
        }
    }
    /// At `station` at `ready` (`None` before the first train), having left at
    /// `start` after walking `lead` first; `rode` is (planned, live) time moving.
    #[expect(clippy::too_many_arguments, reason = "the search state, spelled out")]
    fn go(
        tt: &Timetable,
        b: &mut Best,
        used: &mut [bool],
        station: StationIdx,
        ready: Option<Timestamp>,
        start: Option<Timestamp>,
        lead: SignedDuration,
        rode: (SignedDuration, SignedDuration),
        walked: bool,
    ) {
        if station == b.tt_destination {
            let duration = match (start, ready) {
                (Some(start), Some(ready)) => ready - start,
                _ => lead,
            };
            b.offer([duration, rode.0, rode.1]);
            return;
        }
        if !walked {
            for fp in tt.footpaths.iter().filter(|fp| fp.from == station) {
                let lead = if start.is_none() { lead + fp.duration } else { lead };
                let rode = (rode.0 + fp.duration, rode.1 + fp.duration);
                go(tt, b, used, fp.to, ready.map(|r| r + fp.duration), start, lead, rode, true);
            }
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
                    let rode =
                        (rode.0 + (arrival.planned - departure.planned), rode.1 + (arrival.actual - departure.actual));
                    go(tt, b, used, c.station, Some(arrival.actual), start, lead, rode, false);
                }
                used[trip] = false;
            }
        }
    }
    let mut b = Best { tt_destination: tt.destination, best: [None; 3] };
    let zero = SignedDuration::ZERO;
    go(tt, &mut b, &mut vec![false; tt.trips.len()], from, None, None, zero, (zero, zero), false);
    b.best
}

fn arb_limits() -> impl Strategy<Value = (i64, i64, usize, i64, i64, bool)> {
    (0i64..=60, 0i64..=90, 0usize..=4, 0i64..=90, 0i64..=10, any::<bool>())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// Exactly the connections within the limits, each once; pruning detours
    /// only removes connections.
    #[test]
    fn enumeration_matches_brute_force(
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
            min_transfer: min(5),
            missed_by: min(missed_by),
            keep_detours: true,
            forward_only,
            max_nodes: usize::MAX,
        };
        let result = enumerate(&net, &limits).unwrap();
        let got: Vec<Vec<Step>> = result.chains.iter().map(|c| c.steps.clone()).collect();
        let unique: HashSet<Vec<Step>> = got.iter().cloned().collect();
        prop_assert_eq!(unique.len(), got.len(), "listed twice");
        prop_assert_eq!(result.complete_up_to, Some(max_changes));
        // Without a fastest connection there is none at all, whatever the duration.
        let max_duration = result.fastest.map_or(SignedDuration::from_hours(240), |f| f + limits.extra_time);
        let expected = Oracle::chains(&tt, &limits, max_duration, &net.lower_bound);
        let show_all = |set: &HashSet<Vec<Step>>| {
            let mut v: Vec<String> = set.iter().map(|s| show(&tt, s)).collect();
            v.sort();
            v
        };
        prop_assert_eq!(show_all(&unique), show_all(&expected));

        let pruned = enumerate(&net, &Limits { keep_detours: false, ..limits }).unwrap();
        prop_assert!(pruned.chains.iter().all(|c| unique.contains(&c.steps)));
    }

    /// `fastest` is the fastest connection that can be listed with any number
    /// of changes; if only missed ones exist, the fastest of those. Earliest
    /// arrival only bounds it: it doesn't see that no connection passes a
    /// station twice, going back through one where a train doesn't stop or
    /// over changes missed going back in time.
    #[test]
    fn fastest_is_the_fastest_listed_connection(
        spec in spec(true, true),
        (from, window, _, _, missed_by, _) in arb_limits(),
    ) {
        let tt = timetable(&spec);
        let net = Network::new(&tt).unwrap();
        let depart_from = at("08:00") + min(from);
        let limits = Limits {
            depart_from,
            depart_until: depart_from + min(window),
            max_changes: 20,
            keep_detours: true,
            ..limits(&tt, "08:00", "08:00")
        };
        let fastest = |limits: &Limits| {
            Oracle::chains(&tt, limits, SignedDuration::from_hours(240), &net.lower_bound).into_iter().map(|steps| {
                let chain = Chain { steps };
                chain.arrival(&tt).unwrap() - chain.departure(&tt).unwrap()
            }).min()
        };
        let missed = Limits { missed_by: min(missed_by), ..limits };
        let expected = fastest(&limits).or_else(|| fastest(&missed));
        prop_assert_eq!(enumerate(&net, &missed).unwrap().fastest, expected);
    }

    /// Cutting the search short leaves the connections with up to
    /// `complete_up_to` changes complete, and lists nothing extra.
    #[test]
    fn truncated_search_is_complete_up_to_what_it_says(spec in spec(true, true), cap in 0usize..400) {
        let tt = timetable(&spec);
        let net = Network::new(&tt).unwrap();
        let limits = Limits { max_changes: 4, keep_detours: true, ..limits(&tt, "08:00", "09:30") };
        let full = enumerate(&net, &limits).unwrap();
        let cut = enumerate(&net, &Limits { max_nodes: cap, ..limits }).unwrap();
        let full_set: HashSet<Vec<Step>> = full.chains.iter().map(|c| c.steps.clone()).collect();
        prop_assert!(cut.chains.iter().all(|c| full_set.contains(&c.steps)));
        if let Some(k) = cut.complete_up_to {
            let upto = |chains: &[Chain]| {
                chains.iter().filter(|c| c.changes() <= k).map(|c| c.steps.clone()).collect::<HashSet<_>>()
            };
            prop_assert_eq!(upto(&cut.chains), upto(&full.chains));
        }
    }

    /// `fastest_journeys` is the fastest real journey from each station; the
    /// lower bounds never exceed the time spent moving on any journey.
    #[test]
    fn per_station_bounds_match_brute_force(spec in spec(true, true)) {
        let tt = timetable(&spec);
        let net = Network::new(&tt).unwrap();
        let fastest = fastest_journeys(&tt).unwrap();
        for (s, fastest) in fastest.into_iter().enumerate() {
            let station = StationIdx(s);
            let [duration, planned, live] = journeys(&tt, station);
            prop_assert_eq!(fastest, duration, "fastest from S{}", s);
            if let Some(planned) = planned {
                prop_assert!(net.lower_bound[station].is_some_and(|lb| lb <= planned), "planned bound at S{}", s);
            }
            if let Some(live) = live {
                prop_assert!(net.bound[station].is_some_and(|lb| lb <= live), "live bound at S{}", s);
            }
            prop_assert!(net.bound[station] <= net.lower_bound[station]);
        }
    }
}

/// A walk from the origin to a nearby stop and a train from there: Göteborg
/// Central to the bus terminal next door. It leaves when the walk starts, so
/// the window and the duration count from then; a train that also calls at
/// the origin is boarded there instead (unless detours are kept).
#[test]
fn connections_can_start_with_a_walk() {
    let mut b = Builder::new();
    b.walk("A", "T", 5);
    b.trip("Bus 1", &[("T", "", "08:05"), ("D", "09:00", "")]);
    b.trip("Bus 2", &[("T", "", "08:04"), ("D", "08:59", "")]); // leaving A at 07:59
    b.trip("RE 3", &[("A", "", "08:10"), ("T", "08:15", "08:16"), ("D", "09:10", "")]);
    let tt = b.build("A", "D");
    let pruned = Limits { keep_detours: false, ..limits(&tt, "08:00", "08:30") };
    let result = enumerate(&Network::new(&tt).unwrap(), &pruned).unwrap();
    assert_eq!(shown(&tt, &result), ["RE 3 A-D", "walk A-T / Bus 1 T-D"]);
    // Walking to RE 3's stop at T: 08:11 to 09:10, a detour, but listable.
    assert_eq!(result.fastest, Some(min(59)));
    let walked = result.chains.iter().find(|c| matches!(c.steps[0], Step::Walk { .. })).unwrap();
    assert_eq!(walked.departure(&tt).unwrap(), at("08:00"));

    // Kept: walking to RE 3's second stop.
    let kept = enumerate(&Network::new(&tt).unwrap(), &Limits { keep_detours: true, ..pruned }).unwrap();
    assert_eq!(shown(&tt, &kept), ["RE 3 A-D", "walk A-T / Bus 1 T-D", "walk A-T / RE 3 T-D"]);

    // Only one walk before the first train, and only from the origin: Bus 5
    // is two walks away (A-T-U), and after RE 3 reaches T at 08:20 a walk
    // doesn't start the clock again (Bus 5 and Bus 4 have left by then).
    let mut b = Builder::new();
    b.walk("A", "T", 5);
    b.walk("T", "U", 2);
    b.trip("Bus 5", &[("U", "", "08:10"), ("D", "09:00", "")]);
    b.trip("RE 3", &[("A", "", "08:10"), ("T", "08:20", ""), ("D2", "09:20", "")]);
    b.walk("T", "T2", 2);
    b.trip("Bus 4", &[("T2", "", "08:15"), ("D", "09:05", "")]);
    b.trip("RE 9", &[("A", "", "08:00"), ("D", "10:00", "")]);
    let tt = b.build("A", "D");
    let result = enumerate(&Network::new(&tt).unwrap(), &limits(&tt, "08:00", "08:30")).unwrap();
    assert_eq!(shown(&tt, &result), ["RE 9 A-D"]);

    // A walk straight to the destination is no connection.
    let mut b = Builder::new();
    b.walk("A", "D", 5);
    b.trip("RE 1", &[("A", "", "08:05"), ("D", "09:00", "")]);
    let tt = b.build("A", "D");
    let result = enumerate(&Network::new(&tt).unwrap(), &limits(&tt, "08:00", "08:30")).unwrap();
    assert_eq!(shown(&tt, &result), ["RE 1 A-D"]);
}

/// The best: none beaten on departure, arrival, changes and worst buffer, a
/// buffer above `ENOUGH_BUFFER` counting as just enough.
#[test]
fn best_keeps_the_connections_no_other_beats() {
    let mut b = Builder::new();
    let ice = b.trip("ICE 1", &[("A", "", "08:00"), ("B", "09:00", "")]); // fast, 2 min change
    let re = b.trip("RE 2", &[("A", "", "07:00"), ("B", "08:50", "")]); // earlier, 12 min change
    let slow = b.trip("RB 3", &[("A", "", "06:00"), ("B", "06:55", "")]); // 2 h 07 change
    let early = b.trip("RB 4", &[("A", "", "05:50"), ("B", "06:50", "")]); // 2 h 12 change
    let on = b.trip("IC 5", &[("B", "", "09:02"), ("C", "10:00", "")]);
    let direct = b.trip("ICE 6", &[("A", "", "08:30"), ("C", "10:20", "")]);
    let late = b.trip("ICE 7", &[("A", "", "08:00"), ("C", "10:30", "")]); // beaten by ICE 6
    let tt = b.build("A", "C");
    let chain = |steps: Vec<Step>| Chain { steps };
    let two = |first| {
        chain(vec![
            Step::Ride { trip: first, board: CallIdx(0), alight: CallIdx(1) },
            Step::Ride { trip: on, board: CallIdx(0), alight: CallIdx(1) },
        ])
    };
    let one = |trip| chain(vec![Step::Ride { trip, board: CallIdx(0), alight: CallIdx(1) }]);
    let all = vec![two(ice), two(re), two(slow), two(early), one(direct), one(late)];
    let kept: Vec<String> =
        best(&tt, all).unwrap().iter().map(|c| tt.trips[c.rides().next().unwrap().trip.0].label.clone()).collect();
    // ICE 6: latest, direct (enough buffer), beats ICE 7. ICE 1 arrives first;
    // RE 2 leaves earlier for a bigger buffer; RB 3 and RB 4 both have enough
    // (above 90 minutes), so the later RB 3 beats RB 4.
    assert_eq!(kept, ["ICE 6", "ICE 1", "RE 2", "RB 3"]);
}
