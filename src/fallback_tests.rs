use jiff::SignedDuration;

use super::*;
use crate::testkit::{Builder, at, run};
use crate::timetable::{FootpathIdx, StationIdx};
use crate::usable::{RideRun, Walk};

/// Hamburg Hbf around RJ 384 (12:00), which plans change to.
fn hamburg() -> Timetable {
    let mut b = Builder::new();
    b.trip("ICE 2", &[("Frankfurt", "", "08:00"), ("Hamburg", "11:51", "")]);
    b.trip("IC 5", &[("Kiel", "", "10:30"), ("Hamburg", "11:40", "")]);
    b.trip(
        "RJ 384",
        &[
            ("Hamburg", "", "12:00"),
            ("Altona", "12:20", "12:25"),
            ("Schleswig", "13:30", "13:32"),
            ("København", "17:00", ""),
        ],
    );
    b.trip("S 1", &[("Hamburg", "", "12:05"), ("Altona", "12:15", "")]);
    b.trip("S 3", &[("Hamburg", "", "12:10"), ("Altona", "12:26", "")]); // RJ 384 gone by a minute
    b.trip("RE 7", &[("Hamburg", "", "12:01"), ("Schleswig", "13:00", "")]);
    b.trip("RE 9", &[("Schleswig", "", "13:40"), ("København", "17:30", "")]);
    b.trip("IC 1", &[("Hamburg", "", "12:00"), ("København", "16:00", "")]); // leaves with the missed train
    b.trip("RJ 386", &[("Hamburg", "", "14:01"), ("København", "19:00", "")]);
    b.trip("RJ 388", &[("Hamburg", "", "14:02"), ("København", "18:10", "")]);
    // A plan changing at Altona at 12:00 too.
    b.trip("RB 10", &[("Kiel", "", "10:00"), ("Altona", "11:45", "")]);
    b.trip("RE 11", &[("Altona", "", "12:00"), ("København", "16:50", "")]);
    b.build("Frankfurt", "København")
}

/// The network of one connection: its rides and walks.
fn network(rides: &[RideRun], walks: &[Walk]) -> Usable {
    Usable { rides: rides.to_vec(), waits: Vec::new(), walks: walks.to_vec() }
}

fn station(tt: &Timetable, name: &str) -> StationIdx {
    StationIdx(tt.stations.iter().position(|s| s.name == name).unwrap())
}

/// The trains the fallbacks of every change on `network` use, as "RE 1 A-C" per run.
fn fallback_rides(tt: &Timetable, network: &Usable, missed_by: SignedDuration, extra: SignedDuration) -> Vec<String> {
    let pieces = drawn(&Network::new(tt).unwrap(), network, missed_by, extra).unwrap();
    crate::testkit::drawn(tt, &pieces.usable()).into_iter().filter(|d| !d.starts_with('w')).collect()
}

const HOUR: SignedDuration = SignedDuration::from_hours(1);

/// From the change station, leaving after the missed train (not with it),
/// only what still works, arriving at most the tolerance after the earliest
/// arrival from there (17:00, S 1 and RJ 384 from Altona): within an hour
/// RE 7 and RE 9 (17:30) too; within 75 minutes also RJ 388 (18:10), which
/// leaves 14:02, more than two hours after the missed train, where the old
/// fallback window ended. RJ 386 arrives after either.
// Origin: feature — time box replaces the departure window for fallbacks, 7e560a4 (PR #148); data invented
#[test]
fn fallbacks_leave_after_the_missed_train_and_arrive_within_the_tolerance_of_the_earliest_from_there() {
    let tt = hamburg();
    let plan = network(&[run(&tt, "ICE 2", "Frankfurt", "Hamburg"), run(&tt, "IC 1", "Hamburg", "København")], &[]);
    let within_an_hour =
        ["RE 7 Hamburg-Schleswig", "RE 9 Schleswig-København", "RJ 384 Altona-København", "S 1 Hamburg-Altona"];
    assert_eq!(fallback_rides(&tt, &plan, SignedDuration::ZERO, HOUR), within_an_hour);
    let within_75 = [
        "RE 7 Hamburg-Schleswig",
        "RE 9 Schleswig-København",
        "RJ 384 Altona-København",
        "RJ 388 Hamburg-København",
        "S 1 Hamburg-Altona",
    ];
    assert_eq!(fallback_rides(&tt, &plan, SignedDuration::ZERO, SignedDuration::from_mins(75)), within_75);
}

/// STR 4 from Dorf arriving at Zentrum at `str4_arrives`, the 8-minute walk
/// to Hbf, ICE 1 from there: the timetable `walked_change` rides.
fn walked_change_world(str4_arrives: &str) -> Builder {
    let mut b = Builder::new();
    b.trip("STR 4", &[("Dorf", "", "08:00"), ("Zentrum", str4_arrives, "")]);
    b.walk("Zentrum", "Hbf", 8);
    b.trip("ICE 1", &[("Hbf", "", "09:00"), ("Ziel", "10:00", "")]);
    b
}

/// STR 4 to Zentrum, the walk to Hbf (from `walk_starts`), ICE 1 from there.
fn walked_change(tt: &Timetable, walk_starts: &str) -> Usable {
    let walk = Walk { footpath: FootpathIdx(0), start: at(walk_starts) };
    network(&[run(tt, "STR 4", "Dorf", "Zentrum"), run(tt, "ICE 1", "Hbf", "Ziel")], &[walk])
}

/// The network the page gets holds a missed walked change's fallbacks that
/// leave where the train arrived before the walk would have ended.
// Origin: bug — missed change with a walk lacked fallbacks from the arrival, aa33358 (PR #46, Flourish finding 6314); data invented
#[test]
fn the_network_of_a_missed_change_with_a_walk_holds_its_fallbacks_from_the_arrival() {
    let mut b = walked_change_world("08:55+10"); // STR 4 at 09:05, at Hbf 09:13
    b.trip("RE 5", &[("Zentrum", "", "09:07"), ("Ziel", "10:20", "")]);
    let tt = b.build("Dorf", "Ziel");
    let rides = fallback_rides(&tt, &walked_change(&tt, "09:05"), SignedDuration::from_mins(15), HOUR);
    assert!(rides.iter().any(|s| s == "RE 5 Zentrum-Ziel"), "{rides:?}");
}

/// Every change a connection on the network can make: at Hamburg after ICE
/// 2, and wherever RJ 384 stands (Altona, Schleswig), from a minute after the
/// train missed, also when arriving a little late (missed by up to
/// `missed_by`); nothing at the origin, where nothing arrives.
// Origin: feature — every change on the network gets its fallbacks, 71076a5 (no PR); data invented
#[test]
fn every_change_on_the_network_gets_its_fallbacks() {
    let tt = hamburg();
    let plan = network(&[run(&tt, "ICE 2", "Frankfurt", "Hamburg"), run(&tt, "RJ 384", "Hamburg", "København")], &[]);
    let expected = [
        (station(&tt, "Hamburg"), at("12:01")),
        (station(&tt, "Altona"), at("12:26")),
        (station(&tt, "Schleswig"), at("13:33")),
    ];
    assert_eq!(sources(&tt, &plan, SignedDuration::from_mins(5)).unwrap(), expected);

    // ICE 2 arriving at 12:04, four minutes after RJ 384 left: still a change, the fallbacks from then.
    let mut b = Builder::new();
    b.trip("ICE 2", &[("Frankfurt", "", "08:00"), ("Hamburg", "12:04", "")]);
    b.trip("RJ 384", &[("Hamburg", "", "12:00"), ("København", "17:00", "")]);
    b.trip("S 1", &[("Hamburg", "", "12:05"), ("København", "17:20", "")]);
    let late = b.build("Frankfurt", "København");
    let plan =
        network(&[run(&late, "ICE 2", "Frankfurt", "Hamburg"), run(&late, "RJ 384", "Hamburg", "København")], &[]);
    assert_eq!(
        sources(&late, &plan, SignedDuration::from_mins(5)).unwrap(),
        [(station(&late, "Hamburg"), at("12:04"))]
    );
    assert_eq!(fallback_rides(&late, &plan, SignedDuration::from_mins(5), HOUR), ["S 1 Hamburg-København"]);
    assert!(sources(&late, &plan, SignedDuration::from_mins(3)).unwrap().is_empty(), "missed by more than allowed");
}

/// After a walked change also from where the next train leaves: ICE 2 leaves
/// Hbf within the walk's length after ICE 1, so only the fallbacks from Hbf hold it.
// Origin: bug — walked change lacked fallbacks from where the missed train left, afad3e6 (PR #52, Flourish finding 6448); data invented
#[test]
fn a_change_with_a_walk_gets_the_fallbacks_from_both_stations() {
    let mut b = walked_change_world("08:30");
    b.trip("ICE 2", &[("Hbf", "", "09:05"), ("Ziel", "10:05", "")]);
    b.trip("ICE 3", &[("Hbf", "", "09:30"), ("Ziel", "10:30", "")]);
    let tt = b.build("Dorf", "Ziel");
    let plan = walked_change(&tt, "08:30");
    let expected = [(station(&tt, "Zentrum"), at("09:01")), (station(&tt, "Hbf"), at("09:01"))];
    assert_eq!(sources(&tt, &plan, SignedDuration::from_mins(5)).unwrap(), expected);
    assert_eq!(fallback_rides(&tt, &plan, SignedDuration::from_mins(5), HOUR), ["ICE 2 Hbf-Ziel", "ICE 3 Hbf-Ziel"]);
}

/// The page ends the box it lists from Hbf at the earliest arrival from
/// there, walking first or not: the network holds the walks first too.
// Origin: bug — walked change lacked fallbacks walking first from where the train leaves, afad3e6 (PR #52, Flourish finding 6448); data invented
#[test]
fn a_change_with_a_walk_sends_from_where_the_train_leaves_what_walks_first_too() {
    let mut b = walked_change_world("08:30");
    b.walk("Hbf", "W", 3);
    b.trip("BUS F", &[("W", "", "09:10"), ("Ziel", "09:40", "")]);
    b.trip("RE S", &[("Hbf", "", "09:20"), ("Ziel", "11:00", "")]);
    let tt = b.build("Dorf", "Ziel");
    let pieces =
        drawn(&Network::new(&tt).unwrap(), &walked_change(&tt, "08:30"), SignedDuration::from_mins(5), HOUR).unwrap();
    let all = crate::testkit::drawn(&tt, &pieces.usable());
    assert!(all.iter().any(|s| s == "BUS F W-Ziel") && all.iter().any(|s| s == "walk Hbf-W 09:07"), "{all:?}");
}

/// The fallbacks' box ends an hour after the earliest arrival with any
/// number of changes: from B that changes four times (09:40), so RB 6
/// (10:20) is drawn and BUS 1 (10:50) not. The page bounds them the same:
/// the network holds that earliest arrival.
// Origin: feature — fallbacks bounded by the earliest arrival with any number of changes, f19a1de (PR #148); data invented
#[test]
fn fallbacks_are_bounded_by_the_earliest_arrival_with_any_number_of_changes() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:50", "")]);
    b.trip("RE 2", &[("B", "", "09:00"), ("D", "09:30", "")]);
    for (label, from, dep, to, arr) in [
        ("H 1", "B", "09:05", "C", "09:10"),
        ("H 2", "C", "09:12", "E", "09:17"),
        ("H 3", "E", "09:19", "F", "09:24"),
        ("H 4", "F", "09:26", "G", "09:31"),
        ("H 5", "G", "09:33", "D", "09:40"),
    ] {
        b.trip(label, &[(from, "", dep), (to, arr, "")]);
    }
    b.trip("RB 6", &[("B", "", "09:10"), ("D", "10:20", "")]);
    b.trip("BUS 1", &[("B", "", "09:05"), ("D", "10:50", "")]);
    let tt = b.build("A", "D");
    let plan = network(&[run(&tt, "RE 1", "A", "B"), run(&tt, "RE 2", "B", "D")], &[]);
    let expected = ["H 1 B-C", "H 2 C-E", "H 3 E-F", "H 4 F-G", "H 5 G-D", "RB 6 B-D"];
    assert_eq!(fallback_rides(&tt, &plan, SignedDuration::ZERO, HOUR), expected);
}

/// A change with a walk over two footpaths (Zentrum to Mitte to Hbf) gets its
/// fallbacks too: from both ends of the walk, as with one footpath.
// Origin: bug — change with a walk over two footpaths got no fallbacks, 1302795 (PR #144); data invented
#[test]
fn a_change_with_a_two_footpath_walk_gets_its_fallbacks() {
    let mut b = Builder::new();
    b.trip("STR 4", &[("Dorf", "", "08:00"), ("Zentrum", "08:30", "")]);
    b.walk("Zentrum", "Mitte", 3);
    b.walk("Mitte", "Hbf", 5);
    b.trip("ICE 1", &[("Hbf", "", "09:00"), ("Ziel", "10:00", "")]);
    b.trip("ICE 2", &[("Hbf", "", "09:05"), ("Ziel", "10:05", "")]);
    let tt = b.build("Dorf", "Ziel");
    let walks =
        [Walk { footpath: FootpathIdx(0), start: at("08:30") }, Walk { footpath: FootpathIdx(1), start: at("08:33") }];
    let plan = network(&[run(&tt, "STR 4", "Dorf", "Zentrum"), run(&tt, "ICE 1", "Hbf", "Ziel")], &walks);
    let expected = [(station(&tt, "Zentrum"), at("09:01")), (station(&tt, "Hbf"), at("09:01"))];
    assert_eq!(sources(&tt, &plan, SignedDuration::from_mins(5)).unwrap(), expected);
    assert_eq!(fallback_rides(&tt, &plan, SignedDuration::from_mins(5), HOUR), ["ICE 2 Hbf-Ziel"]);
}
