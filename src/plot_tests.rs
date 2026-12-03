use std::collections::{HashMap, HashSet};

use jiff::SignedDuration;
use jiff::tz::TimeZone;
use serde_json::Value;

use super::{Builder, Metric, Plot, heights, render};
use crate::enumerate::{self, Chain, Limits, Network, Step};
use crate::testkit::{self, at, embedded_json};
use crate::timetable::{CallIdx, FootpathIdx, StationIdx, Timetable, TripIdx, meters};
use crate::usable::Usable;
use crate::zone::berlin;

const MIN: SignedDuration = SignedDuration::from_mins(5);
const UTC: &TimeZone = &TimeZone::UTC;

fn ride(trip: TripIdx, board: usize, alight: usize) -> Step {
    Step::Ride { trip, board: CallIdx(board), alight: CallIdx(alight) }
}

fn station(tt: &Timetable, name: &str) -> StationIdx {
    StationIdx(tt.stations.iter().position(|s| s.name == name).unwrap())
}

/// A piece point: (unix minutes, station).
fn pt(tt: &Timetable, hhmm: &str, name: &str) -> (i64, StationIdx) {
    (at(hhmm).as_second().div_euclid(60), station(tt, name))
}

fn builder(tt: &Timetable) -> Builder<'_> {
    Builder {
        tt,
        zone: UTC,
        used: HashSet::from([tt.origin, tt.destination]),
        pieces: Vec::new(),
        index: HashMap::new(),
    }
}

fn close(a: Option<f64>, b: f64) -> bool {
    a.is_some_and(|a| (a - b).abs() < 1e-6)
}

/// A → B → C with a slow and a fast train on B → C, and D off the network.
fn network() -> Timetable {
    let mut b = testkit::Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00"), ("B", "09:00", "")]);
    b.trip("RE 2", &[("B", "", "10:00"), ("C", "10:30", "")]);
    b.trip("ICE 3", &[("B", "", "12:00"), ("C", "12:20", "")]);
    b.trip("Bus 4", &[("A", "", "08:00"), ("D", "08:30", "")]);
    b.build("A", "C")
}

#[test]
fn time_heights_are_remaining_minutes_with_and_without_waits() {
    let tt = network();
    let net = Network::new(&tt).unwrap();
    let (a, b, c, d) = (station(&tt, "A"), station(&tt, "B"), station(&tt, "C"), station(&tt, "D"));

    let remaining = heights(&net, Metric::RemainingTime).unwrap();
    // Fastest ride per stretch, waits ignored: 60 + 20. D only has the bus from
    // A, ridden back for its height: 30 + 80.
    assert!(close(remaining[a], 80.0) && close(remaining[b], 20.0) && close(remaining[c], 0.0), "{remaining:?}");
    assert!(close(remaining[d], 110.0), "{remaining:?}");

    let real = heights(&net, Metric::FastestReal).unwrap();
    // 08:00 → 10:30 including the hour at B; from B the 20-minute ICE.
    assert!(close(real[a], 150.0) && close(real[b], 20.0) && close(real[c], 0.0), "{real:?}");
    assert_eq!(real[d], None);
}

#[test]
fn geographic_heights_follow_their_geometry() {
    let mut b = testkit::Builder::new();
    for name in ["Start", "Mid", "Side", "Beyond", "Goal", "Nowhere"] {
        b.station(name);
    }
    let mut tt = b.build("Start", "Goal");
    let positions = [Some((0.0, 0.0)), Some((0.0, 0.5)), Some((0.5, 0.5)), Some((0.0, 1.5)), Some((0.0, 1.0)), None];
    for (s, p) in tt.stations.iter_mut().zip(positions) {
        s.position = p;
    }
    let net = Network::new(&tt).unwrap();
    let d = meters((0.0, 0.0), (0.0, 1.0)) / 1000.0;
    // (station, hyperbolic, axis, ratio)
    let cases = [
        ("Start", d, d, 100.0),
        ("Mid", d / 2.0, d / 2.0, 50.0),
        // Equally far from both ends: halfway in every metric.
        ("Side", d / 2.0, d / 2.0, 50.0),
        // Past the goal: hyperbolic stays 0, the axis goes negative.
        ("Beyond", 0.0, -d / 2.0, 25.0),
        ("Goal", 0.0, 0.0, 0.0),
    ];
    let hyperbolic = heights(&net, Metric::Hyperbolic).unwrap();
    let axis = heights(&net, Metric::Axis).unwrap();
    let ratio = heights(&net, Metric::Ratio).unwrap();
    for (name, h, x, r) in cases {
        let s = station(&tt, name);
        assert!(close(hyperbolic[s], h), "{name} hyperbolic {:?} != {h}", hyperbolic[s]);
        assert!((axis[s].unwrap() - x).abs() < 1e-3, "{name} axis {:?} != {x}", axis[s]);
        assert!(close(ratio[s], r), "{name} ratio {:?} != {r}", ratio[s]);
    }
    let nowhere = station(&tt, "Nowhere");
    assert_eq!((hyperbolic[nowhere], axis[nowhere], ratio[nowhere]), (None, None, None));
}

#[test]
fn geographic_heights_need_both_ends_located() {
    let mut tt = network();
    tt.stations[tt.destination.0].position = Some((0.0, 1.0));
    let net = Network::new(&tt).unwrap();
    for metric in [Metric::Hyperbolic, Metric::Axis, Metric::Ratio] {
        let err = heights(&net, metric).unwrap_err().to_string();
        assert!(err.contains(&format!("{metric:?}")) && err.contains("coordinates"), "{err}");
    }
    assert!(heights(&net, Metric::RemainingTime).is_ok_and(|h| h.into_iter().count() == tt.stations.len()));
}

#[test]
fn a_ride_has_a_point_per_arrival_and_departure_between_its_ends() {
    let mut b = testkit::Builder::new();
    let ice = b
        .trip("ICE 1", &[("A", "", "08:00"), ("B", "09:00", "09:02+5"), ("C", "10:00+4", "10:05"), ("D", "11:00", "")]);
    b.trip("RE 9", &[("B", "", "09:30"), ("D", "10:00", "")]);
    let mut tt = b.build("A", "D");
    tt.trips[ice.0].headsign = Some("D".to_owned());
    let mut plot = builder(&tt);
    let usable = Usable {
        rides: vec![crate::usable::RideRun { trip: ice, from: CallIdx(0), to: CallIdx(2) }],
        ..Default::default()
    };
    let pieces = super::network_pieces(&mut plot, &usable).unwrap();
    assert_eq!(pieces, [0]);
    let piece = &plot.pieces[0];
    assert_eq!((piece.kind, piece.trip, piece.warn), ("ride", Some(ice), false));
    // Actual times; nothing beyond the alighting stop.
    assert_eq!(piece.pts, [pt(&tt, "08:00", "A"), pt(&tt, "09:00", "B"), pt(&tt, "09:07", "B"), pt(&tt, "10:04", "C")]);
    assert_eq!(piece.info, "ICE 1 → D · 08:00 UTC A → 10:04 UTC (+4) C");
    // Rows for where one boards and alights, not for stops passed.
    let used: HashSet<StationIdx> = ["A", "C", "D"].iter().map(|n| station(&tt, n)).collect();
    assert_eq!(plot.used, used);
}

#[test]
fn rides_name_the_cancelled_calls_they_only_pass() {
    let mut b = testkit::Builder::new();
    let ice = b.trip(
        "ICE 1",
        &[("X", "", "08:00"), ("A", "08:10", "08:11"), ("X", "08:30", "08:32"), ("B", "", ""), ("C", "09:20", "")],
    );
    let mut tt = b.build("X", "C");
    // Only its second stop at X is cancelled: the train is boarded at the first.
    tt.trips[ice.0].calls[2].cancelled = true;
    // Passed without a time, so without a point to name.
    tt.trips[ice.0].calls[3].cancelled = true;
    let mut network = builder(&tt);
    let usable = Usable {
        rides: vec![crate::usable::RideRun { trip: ice, from: CallIdx(0), to: CallIdx(4) }],
        ..Default::default()
    };
    let pieces = super::network_pieces(&mut network, &usable).unwrap();
    let piece = &network.pieces[pieces[0]];
    // Drawn through X, but the page's search must neither board nor alight
    // there the second time: named by its first point, not by its station.
    // B has no point; the next one is C's, which is not passed.
    assert_eq!(piece.pts[3], pt(&tt, "08:30", "X"));
    assert_eq!(piece.pts[5], pt(&tt, "09:20", "C"));
    assert_eq!(piece.skips, [3]);
}

#[test]
fn rides_name_the_calls_they_have_no_departure_at() {
    // ICE 1 only sets down at B; A's arrival and departure are equal, as a stop's
    // may be; D has no time, so no point to name.
    let mut b = testkit::Builder::new();
    let ice = b.trip(
        "ICE 1",
        &[("X", "", "08:00"), ("A", "08:10", "08:10"), ("B", "08:30", ""), ("D", "", ""), ("C", "09:20", "")],
    );
    let tt = b.build("X", "C");
    let mut network = builder(&tt);
    let usable = Usable {
        rides: vec![crate::usable::RideRun { trip: ice, from: CallIdx(0), to: CallIdx(4) }],
        ..Default::default()
    };
    let pieces = super::network_pieces(&mut network, &usable).unwrap();
    let piece = &network.pieces[pieces[0]];
    // Drawn through B, but the page's search must not board there: named by its first point.
    assert_eq!(piece.pts[3], pt(&tt, "08:30", "B"));
    assert_eq!(piece.setdowns, [3]);
}

#[test]
fn rides_name_their_first_and_last_call_where_runs_of_the_train_meet() {
    // ICE 1 calls at A twice; the network splits it at the first and lacks B → A.
    let mut b = testkit::Builder::new();
    let ice = b.trip(
        "ICE 1",
        &[
            ("X", "", "08:00"),
            ("A", "08:10", "08:11"),
            ("B", "08:20", "08:22"),
            ("A", "08:30", "08:32"),
            ("C", "09:20", ""),
        ],
    );
    let tt = b.build("X", "C");
    let mut network = builder(&tt);
    let runs = [(0, 1), (1, 2), (3, 4)].map(|(from, to)| crate::usable::RideRun {
        trip: ice,
        from: CallIdx(from),
        to: CallIdx(to),
    });
    let usable = Usable { rides: runs.to_vec(), ..Default::default() };
    let pieces = super::network_pieces(&mut network, &usable).unwrap();
    let spans: Vec<_> = pieces.iter().map(|&i| network.pieces[i].span).collect();
    // Where one run ends and the next starts at the same call, the page counts that call once.
    assert_eq!(spans, [Some((CallIdx(0), CallIdx(1))), Some((CallIdx(1), CallIdx(2))), Some((CallIdx(3), CallIdx(4)))]);
}

/// Limits of a search from 07:00 to 09:00, five hours, three changes.
fn bounds() -> super::Bounds {
    super::Bounds {
        depart_from: at("07:00"),
        depart_until: at("09:00"),
        max_duration: SignedDuration::from_hours(5),
        max_changes: 3,
        missed_by: SignedDuration::from_mins(5),
        keep_detours: false,
        lower_bound: None,
    }
}

fn located() -> Timetable {
    let mut b = testkit::Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00"), ("B", "09:00", "")]);
    b.trip("RE 2", &[("B", "", "09:10"), ("C", "10:00", "")]);
    b.trip("RE 4", &[("B", "", "09:40"), ("C", "10:30", "")]);
    b.trip("Bus 3", &[("A", "", "08:30"), ("X", "09:30", "09:31"), ("C", "11:00", "")]);
    let mut tt = b.build("A", "C");
    for (s, p) in tt.stations.iter_mut().zip([(49.48, 8.47), (50.1, 8.66), (53.55, 10.0), (51.0, 9.0)]) {
        s.position = Some(p);
    }
    tt
}

/// Every connection the enumeration finds from 07:00 to 09:00.
fn chains(net: &Network<'_>) -> Vec<Chain> {
    let limits = Limits {
        origin: net.tt.origin,
        depart_from: at("07:00"),
        depart_until: at("09:00"),
        max_changes: 3,
        extra_time: SignedDuration::from_hours(5),
        min_transfer: MIN,
        missed_by: SignedDuration::ZERO,
        keep_detours: false,
        forward_only: false,
        max_nodes: 1_000_000,
    };
    enumerate::enumerate(net, &limits).unwrap().chains
}

/// The plot of `usable`, shown in Berlin; tests set what they vary.
fn plot(usable: &Usable) -> Plot<'_> {
    Plot {
        bounds: bounds(),
        usable,
        title: String::new(),
        subtitle: String::new(),
        about: Vec::new(),
        metric: Metric::RemainingTime,
        min_transfer: MIN,
        zone: berlin(),
        back: None,
    }
}

/// The page's data, drawing every connection of `tt`.
fn render_data(tt: &Timetable, metric: Metric) -> anyhow::Result<Value> {
    let net = Network::new(tt)?;
    let usable = crate::usable::of_chains(tt, &chains(&net));
    // Shown in Berlin, whatever the stations' zones (here none).
    let plot = Plot { title: "A → C".to_owned(), back: Some("/?from=A&to=C".to_owned()), metric, ..plot(&usable) };
    Ok(embedded_json(&render(&net, &plot)?, "data"))
}

fn idx(v: &Value) -> usize {
    usize::try_from(v.as_u64().unwrap()).unwrap()
}

#[test]
fn with_forward_only_the_page_gets_the_least_remaining_times_the_enumeration_kept_to() {
    let tt = located();
    let net = Network::new(&tt).unwrap();
    // A, B, C, X: here ICE 1 then RE 2, RE 2, there, Bus 3 on.
    let mins = |m: [i64; 4]| m.map(|m| Some(SignedDuration::from_mins(m))).to_vec();
    assert_eq!(net.lower_bound, mins([110, 50, 0, 89]).into_iter().collect());
    // Completing stops after the enumeration can lower the timetable's bounds;
    // the page keeps to those the enumeration used, as given, not to its own.
    let mut used = mins([120, 50, 0, 89]);
    used[3] = None;
    let usable = Usable::default();
    let plot = Plot {
        bounds: super::Bounds { lower_bound: Some(used.into_iter().collect()), ..bounds() },
        metric: Metric::Axis,
        ..plot(&usable)
    };
    let data = embedded_json(&render(&net, &plot).unwrap(), "data");
    assert_eq!(data["limits"]["lower_bound"], serde_json::json!([7200, 3000, 0, null]));
}

fn indexes(v: &Value) -> Vec<usize> {
    v.as_array().unwrap().iter().map(idx).collect()
}

#[test]
fn rendered_data_is_consistent() {
    let tt = located();
    let data = render_data(&tt, Metric::Axis).unwrap();
    assert_eq!(data["back"], "/?from=A&to=C");
    assert_eq!(data["title"], "A → C");
    assert_eq!(data["tz"], "Europe/Berlin", "the zone of the plot's time axis");
    // The page's own search keeps to the search's limits: unix minutes, minutes.
    let minutes = |hhmm: &str| at(hhmm).as_second().div_euclid(60);
    assert_eq!(
        data["limits"],
        serde_json::json!({
            "origin": tt.origin, "destination": tt.destination,
            "depart_from": minutes("07:00"), "depart_until": minutes("09:00"),
            "max_duration": 300, "max_changes": 3, "missed_by": 5, "min_transfer": 5, "keep_detours": false,
            "lower_bound": null,
        })
    );

    let ids: Vec<&str> = data["metrics"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["remaining-time", "fastest-real", "hyperbolic", "axis", "ratio"]);
    let units: Vec<&str> = data["metrics"].as_array().unwrap().iter().map(|m| m["unit"].as_str().unwrap()).collect();
    assert_eq!(units, ["min", "min", "km", "km", "%"]);
    let axis = &data["metrics"][3]["description"];
    assert_eq!(axis, "distance left along the start–goal axis", "the page's legend explains the metric");
    assert_eq!(data["metrics"][idx(&data["metric"])]["id"], "axis");
    for m in data["metrics"].as_array().unwrap() {
        assert_eq!(m["heights"].as_array().unwrap().len(), tt.stations.len());
        assert_eq!(m["heights"][tt.destination.0], 0.0, "{}", m["id"]);
    }

    let names = data["names"].as_array().unwrap();
    assert_eq!(names.len(), tt.stations.len());
    let stations = indexes(&data["stations"]);
    assert!(stations.is_sorted());
    // X is only passed through.
    let want: Vec<usize> = ["A", "B", "C"].iter().map(|n| station(&tt, n).0).collect();
    assert_eq!(stations, want);

    let pieces = data["pieces"].as_array().unwrap();
    for p in pieces {
        for point in p["pts"].as_array().unwrap() {
            assert!(idx(&point[1]) < names.len());
        }
        if !p["trip"].is_null() {
            assert!(idx(&p["trip"]) < data["trips"].as_array().unwrap().len());
        }
    }
    // ICE 1 with RE 2 or RE 4, and the bus: each stretch drawn once.
    let network = indexes(&data["network"]);
    let infos: Vec<&str> = network.iter().map(|&i| pieces[i]["info"].as_str().unwrap()).collect();
    for train in ["ICE 1", "RE 2", "RE 4", "Bus 3"] {
        assert_eq!(infos.iter().filter(|info| info.starts_with(&format!("{train} "))).count(), 1, "{infos:?}");
    }
}

#[test]
fn only_the_requested_metric_must_be_computable() {
    let mut tt = located();
    tt.stations[tt.origin.0].position = None;
    let err = render_data(&tt, Metric::Ratio).unwrap_err().to_string();
    assert!(err.contains("Ratio"), "{err}");
    let data = render_data(&tt, Metric::FastestReal).unwrap();
    let ids: Vec<&str> = data["metrics"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["remaining-time", "fastest-real"]);
    assert_eq!(data["metric"], 1);
}

#[test]
fn time_heights_are_rounded_to_hundredths() {
    let mut b = testkit::Builder::new();
    b.trip("ICE 1", &[("A", "", "08:00"), ("C", "08:10", "")]);
    let mut tt = b.build("A", "C");
    // 10 min 20 s.
    let arrival = tt.trips[0].calls[1].arrival.as_mut().unwrap();
    arrival.actual += SignedDuration::from_secs(20);
    arrival.planned += SignedDuration::from_secs(20);
    let data = render_data(&tt, Metric::FastestReal).unwrap();
    assert_eq!(data["metrics"][1]["heights"][tt.origin.0], 10.33);
    // Remaining ride time counts whole minutes, as the plot draws them.
    assert_eq!(data["metrics"][0]["heights"][tt.origin.0], 10.0);
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(300))]

    /// No drawn ride or walk changes height by more than it lasts (at most
    /// 45°), whatever delays, cancelled stops, missing times or walks: in the
    /// network the page draws. Every drawn
    /// station has a height.
    #[test]
    fn remaining_time_never_rises_or_falls_faster_than_the_clock(spec in testkit::spec(true, true)) {
        let tt = testkit::timetable(&spec);
        let data = render_data(&tt, Metric::RemainingTime).unwrap();
        let heights = &data["metrics"][0]["heights"];
        for piece in data["pieces"].as_array().unwrap().iter().filter(|p| p["kind"] != "wait") {
            for pair in piece["pts"].as_array().unwrap().windows(2) {
                let (a, b) = (&pair[0], &pair[1]);
                let height = |p: &Value| heights[idx(&p[1])].as_f64().unwrap_or_else(|| panic!("no height for {p}"));
                let minutes = b[0].as_i64().unwrap().saturating_sub(a[0].as_i64().unwrap()).max(0);
                let minutes = f64::from(i32::try_from(minutes).unwrap());
                let rise = (height(b) - height(a)).abs();
                proptest::prop_assert!(rise <= minutes, "{} {a} → {b}: {rise} in {minutes} min", piece["info"]);
            }
        }
    }
}

#[test]
fn the_network_is_drawn_from_what_the_connections_use() {
    // ICE 1 A–X–B ridden through X; RE 2 B–C; a wait at B; a walk B → B2, S 3 B2–C.
    let mut b = testkit::Builder::new();
    let ice = b.trip("ICE 1", &[("A", "", "08:00"), ("X", "08:30", "08:32"), ("B", "09:00", "")]);
    let re = b.trip("RE 2", &[("B", "", "09:10"), ("C", "10:00", "")]);
    let s = b.trip("S 3", &[("B2", "", "09:20"), ("C", "10:10", "")]);
    b.walk("B", "B2", 5);
    let tt = b.build("A", "C");
    let used = crate::usable::of_chains(
        &tt,
        &[
            Chain { steps: vec![ride(ice, 0, 2), ride(re, 0, 1)] },
            Chain { steps: vec![ride(ice, 0, 2), Step::Walk { footpath: FootpathIdx(0) }, ride(s, 0, 1)] },
        ],
    );
    let net = Network::new(&tt).unwrap();
    let data = embedded_json(&render(&net, &plot(&used)).unwrap(), "data");
    let drawn: Vec<(String, Vec<(i64, usize)>)> = indexes(&data["network"])
        .into_iter()
        .map(|i| {
            let p = &data["pieces"][i];
            let pts = p["pts"].as_array().unwrap().iter().map(|q| (q[0].as_i64().unwrap(), idx(&q[1]))).collect();
            (p["kind"].as_str().unwrap().to_owned(), pts)
        })
        .collect();
    let at_ = |hhmm: &str, name: &str| {
        let (t, s) = pt(&tt, hhmm, name);
        (t, s.0)
    };
    assert_eq!(
        drawn,
        [
            ("ride".to_owned(), vec![at_("08:00", "A"), at_("08:30", "X"), at_("08:32", "X"), at_("09:00", "B")]),
            ("ride".to_owned(), vec![at_("09:10", "B"), at_("10:00", "C")]),
            ("ride".to_owned(), vec![at_("09:20", "B2"), at_("10:10", "C")]),
            ("wait".to_owned(), vec![at_("09:00", "B"), at_("09:10", "B")]),
            ("wait".to_owned(), vec![at_("09:05", "B2"), at_("09:20", "B2")]),
            ("walk".to_owned(), vec![at_("09:00", "B"), at_("09:05", "B2")]),
        ]
    );
    // Rows where trains are boarded or left and walks go, not where they pass.
    let rows: Vec<usize> = indexes(&data["stations"]);
    assert_eq!(
        rows,
        ["A", "B", "C", "B2"]
            .map(|n| station(&tt, n).0)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    );
}
