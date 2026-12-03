use jiff::SignedDuration;

use super::*;
use crate::enumerate::Step;
use crate::testkit::{Builder, at, ride, show};
use crate::timetable::{FootpathIdx, StationIdx, Timetable};

const MIN_TRANSFER: SignedDuration = SignedDuration::from_mins(5);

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

fn plan(tt: &Timetable, rides: &[(&str, &str, &str)]) -> Chain {
    Chain { steps: rides.iter().map(|&(label, from, to)| ride(tt, label, from, to)).collect() }
}

/// From the change station, leaving after the missed train (not with it)
/// up to two hours later, only what still works; detours pruned.
#[test]
fn candidates_leave_after_the_missed_train_within_the_window() {
    let tt = hamburg();
    let net = Network::new(&tt).unwrap();
    let mut fallbacks = Fallbacks::new(&net, MIN_TRANSFER);
    let hamburg = StationIdx(tt.stations.iter().position(|s| s.name == "Hamburg").unwrap());
    let mut got: Vec<String> =
        fallbacks.searched(hamburg, at("12:00"), at("11:51")).unwrap().0.iter().map(|c| show(&tt, &c.steps)).collect();
    got.sort();
    let mut expected = vec![
        "RE 7 Hamburg-Schleswig / RJ 384 Schleswig-København",
        "RE 7 Hamburg-Schleswig / RE 9 Schleswig-København",
        "S 1 Hamburg-Altona / RJ 384 Altona-København",
        "S 1 Hamburg-Altona / RJ 384 Altona-Schleswig / RE 9 Schleswig-København",
        "RJ 386 Hamburg-København", // 14:01, the window's end
    ];
    expected.sort_unstable();
    assert_eq!(got, expected);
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

/// STR 4 to Zentrum, the walk to Hbf, ICE 1 from there.
fn walked_change(tt: &Timetable) -> Chain {
    let named = |s: StationIdx, name: &str| tt.stations[s.0].name == name;
    let walk = FootpathIdx(tt.footpaths.iter().position(|f| named(f.from, "Zentrum") && named(f.to, "Hbf")).unwrap());
    Chain {
        steps: vec![
            ride(tt, "STR 4", "Dorf", "Zentrum"),
            Step::Walk { footpath: walk },
            ride(tt, "ICE 1", "Hbf", "Ziel"),
        ],
    }
}

/// The network the page gets holds a missed walked change's fallbacks that
/// leave where the train arrived before the walk would have ended.
#[test]
fn the_network_of_a_missed_change_with_a_walk_holds_its_fallbacks_from_the_arrival() {
    let mut b = walked_change_world("08:55+10"); // STR 4 at 09:05, at Hbf 09:13
    b.trip("RE 5", &[("Zentrum", "", "09:07"), ("Ziel", "10:20", "")]);
    let tt = b.build("Dorf", "Ziel");
    let net = Network::new(&tt).unwrap();
    let chain = walked_change(&tt);
    let mut fallbacks = Fallbacks::new(&net, MIN_TRANSFER);
    let all = fallbacks.for_network(&crate::usable::of_chains(&tt, [&chain]), SignedDuration::from_mins(15)).unwrap();
    let shown: Vec<String> = all.iter().map(|c| show(&tt, &c.steps)).collect();
    assert!(shown.iter().any(|s| s == "RE 5 Zentrum-Ziel"), "{shown:?}");
}

/// The fallbacks of every change a connection on the network can make: at
/// Hamburg after ICE 2, and wherever RJ 384 stands (Altona, Schleswig), also
/// when arriving a little late (missed by up to `missed_by`); nothing at the
/// origin, where nothing arrives.
#[test]
fn every_change_on_the_network_gets_its_fallbacks() {
    let tt = hamburg();
    let net = Network::new(&tt).unwrap();
    let p = plan(&tt, &[("ICE 2", "Frankfurt", "Hamburg"), ("RJ 384", "Hamburg", "København")]);
    let network = crate::usable::of_chains(&tt, [&p]);
    let station = |name: &str| StationIdx(tt.stations.iter().position(|s| s.name == name).unwrap());
    let shows = |chains: &[Chain]| {
        let mut out: Vec<String> = chains.iter().map(|c| show(&tt, &c.steps)).collect();
        out.sort();
        out.dedup();
        out
    };
    let mut fallbacks = Fallbacks::new(&net, MIN_TRANSFER);
    let all = fallbacks.for_network(&network, SignedDuration::from_mins(5)).unwrap();
    let mut expected = Vec::new();
    for (name, missed, ready) in
        [("Hamburg", "12:00", "11:51"), ("Altona", "12:25", "12:20"), ("Schleswig", "13:32", "13:30")]
    {
        let (chains, fastest_beyond) = fallbacks.searched(station(name), at(missed), at(ready)).unwrap();
        expected.extend(chains.iter().chain(fastest_beyond).cloned());
    }
    assert!(!expected.is_empty());
    assert_eq!(shows(&all), shows(&expected));

    // ICE 2 arriving at 12:04, four minutes after RJ 384 left: still a change, the fallbacks from then.
    let mut b = Builder::new();
    b.trip("ICE 2", &[("Frankfurt", "", "08:00"), ("Hamburg", "12:04", "")]);
    b.trip("RJ 384", &[("Hamburg", "", "12:00"), ("København", "17:00", "")]);
    b.trip("S 1", &[("Hamburg", "", "12:05"), ("København", "17:20", "")]);
    let late = b.build("Frankfurt", "København");
    let net = Network::new(&late).unwrap();
    let p = plan(&late, &[("ICE 2", "Frankfurt", "Hamburg"), ("RJ 384", "Hamburg", "København")]);
    let mut fallbacks = Fallbacks::new(&net, MIN_TRANSFER);
    let missed = fallbacks.for_network(&crate::usable::of_chains(&late, [&p]), SignedDuration::from_mins(5)).unwrap();
    assert_eq!(missed.iter().map(|c| show(&late, &c.steps)).collect::<Vec<_>>(), ["S 1 Hamburg-København"]);
    let strict = fallbacks.for_network(&crate::usable::of_chains(&late, [&p]), SignedDuration::from_mins(3)).unwrap();
    assert!(strict.is_empty(), "missed by more than allowed: no change there");
}

/// After a walked change also from where the next train leaves: ICE 2 leaves
/// Hbf within the walk's length after ICE 1, so only the search from Hbf finds it.
#[test]
fn a_change_with_a_walk_gets_the_fallbacks_from_both_stations() {
    let mut b = walked_change_world("08:30");
    b.trip("ICE 2", &[("Hbf", "", "09:05"), ("Ziel", "10:05", "")]);
    b.trip("ICE 3", &[("Hbf", "", "09:30"), ("Ziel", "10:30", "")]);
    let tt = b.build("Dorf", "Ziel");
    let net = Network::new(&tt).unwrap();
    let chain = walked_change(&tt);
    let mut fallbacks = Fallbacks::new(&net, MIN_TRANSFER);
    let all = fallbacks.for_network(&crate::usable::of_chains(&tt, [&chain]), SignedDuration::from_mins(5)).unwrap();
    let shown: Vec<String> = all.iter().map(|c| show(&tt, &c.steps)).collect();
    assert!(shown.iter().any(|s| s.contains("ICE 3")), "{shown:?}");
    assert!(shown.iter().any(|s| s == "ICE 2 Hbf-Ziel"), "{shown:?}");
}

/// The page bounds what it lists from Hbf by the fastest from there, walking
/// first or not: the network holds the walks first too.
#[test]
fn a_change_with_a_walk_sends_from_where_the_train_leaves_what_walks_first_too() {
    let mut b = walked_change_world("08:30");
    b.walk("Hbf", "W", 3);
    b.trip("BUS F", &[("W", "", "09:10"), ("Ziel", "09:40", "")]);
    b.trip("RE S", &[("Hbf", "", "09:20"), ("Ziel", "11:00", "")]);
    let tt = b.build("Dorf", "Ziel");
    let net = Network::new(&tt).unwrap();
    let mut fallbacks = Fallbacks::new(&net, MIN_TRANSFER);
    let chain = walked_change(&tt);
    let all = fallbacks.for_network(&crate::usable::of_chains(&tt, [&chain]), SignedDuration::from_mins(5)).unwrap();
    let shown: Vec<String> = all.iter().map(|c| show(&tt, &c.steps)).collect();
    assert!(shown.iter().any(|s| s == "walk Hbf-W / BUS F W-Ziel"), "{shown:?}");
}

/// The fallbacks are bounded by the fastest with any number of changes: from B
/// the fastest changes four times (35m), so RB 6 (70m) is sent and BUS 1
/// (105m) not, though it is within an hour of the fastest with at most three
/// changes (RB 6). The page bounds them the same: the network holds that fastest.
#[test]
fn fallbacks_are_bounded_by_the_fastest_with_any_number_of_changes() {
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
    let net = Network::new(&tt).unwrap();
    let p = plan(&tt, &[("RE 1", "A", "B"), ("RE 2", "B", "D")]);
    let mut fallbacks = Fallbacks::new(&net, MIN_TRANSFER);
    let all = fallbacks.for_network(&crate::usable::of_chains(&tt, [&p]), SignedDuration::ZERO).unwrap();
    let shown: Vec<String> = all.iter().map(|c| show(&tt, &c.steps)).collect();
    assert!(shown.iter().any(|s| s == "RB 6 B-D"), "{shown:?}");
    assert!(!shown.iter().any(|s| s.contains("BUS 1")), "{shown:?}");
    assert!(shown.iter().any(|s| s == "H 1 B-C / H 2 C-E / H 3 E-F / H 4 F-G / H 5 G-D"), "{shown:?}");
}
