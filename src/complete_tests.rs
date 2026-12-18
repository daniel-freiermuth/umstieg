use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Query, State};
use axum::routing::get;
use serde_json::{Value, json};

use super::*;
use crate::testkit::{Builder, at, run};
use crate::timetable::{CallIdx, TripIdx, add_stops};
use crate::usable::RideRun;

/// Transitous's ident for a station, by its stop id.
fn transitous_id(id: &str) -> crate::timetable::Ident {
    crate::timetable::Ident { source: motis::SOURCE, id: id.to_owned(), name: None }
}

/// FLX 1236 as DB boards know it: Frankfurt Süd and Hamburg Hbf only.
fn flx() -> Timetable {
    let mut b = Builder::new();
    b.trip("FLX 1236", &[("Frankfurt Süd", "06:55", "06:58"), ("Hamburg Hbf", "13:21", "")]);
    b.trip("ICE 76", &[("Frankfurt Süd", "", "06:54"), ("Hamburg Hbf", "10:31", "")]);
    let mut tt = b.build("Frankfurt Süd", "Hamburg Hbf");
    tt.stations[0].idents.push(transitous_id("de-DELFI_de:06412:912_G"));
    tt
}

// Origin: feature — DB-only trains of the connections looked up, widest gap first, 221767b; data invented
#[test]
fn wanted_are_db_only_trains_of_the_connections_widest_gap_first() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:30", "")]); // 30-minute gap
    b.trip("ICE 2", &[("A", "", "08:00"), ("B", "09:00", "")]); // 60
    b.trip("S 3", &[("A", "", "08:00"), ("B", "08:19", "")]); // too short a gap
    b.trip("IC 4", &[("A", "", "08:00"), ("B", "10:00", "")]); // not ridden
    let merged = b.trip("EC 5", &[("A", "", "08:00"), ("B", "10:00", "")]);
    let mut tt = b.build("A", "B");
    tt.trips[merged.0].transitous = true; // its stops are known already
    let rides: Vec<RideRun> =
        ["RE 1", "ICE 2", "S 3", "EC 5", "RE 1"].iter().map(|&train| run(&tt, train, "A", "B")).collect();
    assert_eq!(wanted(&tt, &rides), [TripIdx(1), TripIdx(0)]);
}

// Origin: feature — lookups capped at MAX_TRAINS, 221767b; data invented
#[test]
fn wanted_are_capped() {
    let mut b = Builder::new();
    let trips: Vec<TripIdx> =
        (0..MAX_TRAINS + 5).map(|i| b.trip(&format!("RE {i}"), &[("A", "", "08:00"), ("B", "09:00", "")])).collect();
    let tt = b.build("A", "B");
    let rides: Vec<RideRun> = trips.iter().map(|&trip| RideRun { trip, from: CallIdx(0), to: CallIdx(1) }).collect();
    assert_eq!(wanted(&tt, &rides).len(), MAX_TRAINS);
}

// Origin: feature — train numbers match whole runs of digits, 221767b; data invented (trip id modelled on Transitous' FLX 1236, not recorded)
#[test]
fn numbers_are_whole_runs_of_digits() {
    assert!(mentions("ICE 614", 614));
    assert!(mentions("20261026_05:15_eu-flixbus_FLX10-1236-0515102026-TS#HH-00", 1236));
    assert!(mentions("011174", 11174));
    assert!(!mentions("ICE 6140", 614));
    assert!(!mentions("FLX10-1236", 123));
}

#[derive(Default)]
struct Fake {
    stoptimes: AtomicUsize,
    trips: Mutex<Vec<String>>,
    asked: Mutex<Vec<HashMap<String, String>>>,
}

/// A Transitous stand-in answering departures at Frankfurt Süd and FLX 1236's trip.
async fn transitous(fake: &Arc<Fake>, scope: &str) -> Motis {
    async fn stoptimes(State(fake): State<Arc<Fake>>, Query(q): Query<HashMap<String, String>>) -> axum::Json<Value> {
        fake.stoptimes.fetch_add(1, Ordering::SeqCst);
        fake.asked.lock().unwrap().push(q);
        let stop = |name: &str, time: &str, trip: &str, short: &str| {
            json!({
                "place": { "name": "Frankfurt (Main) Süd", "scheduledDeparture": time, "departure": time },
                "mode": "LONG_DISTANCE",
                "tripId": trip,
                "displayName": name,
                "tripShortName": short,
            })
        };
        axum::Json(json!({ "stopTimes": [
            stop("ICE 76", "2026-10-24T06:54:00Z", "20261024_de-DELFI_3448", "ICE 76"),
            // A FlixTrain at the same minute, but another number.
            stop("FlixTrain FLX10", "2026-10-24T06:58:00Z", "20261024_eu-flixbus_FLX10-1999-0515", ""),
            stop("FlixTrain FLX10", "2026-10-24T06:59:00Z", "20261024_eu-flixbus_FLX10-1236-0515", ""),
        ]}))
    }
    async fn trip(State(fake): State<Arc<Fake>>, Query(q): Query<HashMap<String, String>>) -> axum::Json<Value> {
        fake.trips.lock().unwrap().push(q["tripId"].clone());
        let place = |name: &str, lat: f64, arrival: Option<&str>, departure: Option<&str>| {
            json!({ "name": name, "lat": lat, "lon": 9.0, "scheduledArrival": arrival, "arrival": arrival,
                    "scheduledDeparture": departure, "departure": departure })
        };
        axum::Json(json!({ "legs": [{
            "mode": "LONG_DISTANCE",
            "tripId": q["tripId"],
            "startTime": "2026-10-24T05:15:00Z",
            "endTime": "2026-10-24T13:21:00Z",
            "from": place("Stuttgart (FlixTrain)", 48.0, None, Some("2026-10-24T05:15:00Z")),
            "intermediateStops": [
                place("Frankfurt Süd", 50.1, Some("2026-10-24T06:55:00Z"), Some("2026-10-24T06:58:00Z")),
                place("Fulda (FlixTrain)", 50.5, Some("2026-10-24T07:54:00Z"), Some("2026-10-24T07:56:00Z")),
                place("Berlin Hbf (FlixTrain)", 52.5, Some("2026-10-24T11:01:00Z"), Some("2026-10-24T11:18:00Z")),
            ],
            "to": place("Hamburg Hbf", 53.5, Some("2026-10-24T13:21:00Z"), None),
        }]}))
    }
    let router = Router::new()
        .route(&format!("/{scope}/api/v5/stoptimes"), get(stoptimes))
        .route(&format!("/{scope}/api/v5/trip"), get(trip))
        .with_state(fake.clone());
    // Answers are cached by URL, and ports get reused: a scope per test.
    Motis::new(&format!("{}/{scope}", crate::testkit::serve(router).await), "umstieg-test").unwrap()
}

// Origin: feature — FLX 1236 (Frankfurt Süd → Hamburg, observed only on DB boards) found in Transitous' departures, 221767b; data invented (times hand-made)
#[tokio::test]
async fn lookup_finds_the_train_by_time_and_number_in_its_trip_id() {
    let fake = Arc::new(Fake::default());
    let motis = transitous(&fake, "complete-found").await;
    let tt = flx();
    let leg = lookup(&motis, &tt, TripIdx(0)).await.unwrap().unwrap();
    assert_eq!(leg.trip_id.as_deref(), Some("20261024_eu-flixbus_FLX10-1236-0515"));
    let asked = fake.asked.lock().unwrap();
    assert_eq!(asked[0]["stopId"], "de-DELFI_de:06412:912_G");
    assert_eq!(asked[0]["time"], "2026-10-24T06:56:00Z", "from two minutes before the departure");
}

// Origin: feature — lookup needs a Transitous station and the train there, 221767b; data invented
#[tokio::test]
async fn lookup_needs_a_station_transitous_knows_and_the_train_there() {
    let fake = Arc::new(Fake::default());
    let motis = transitous(&fake, "complete-missing").await;
    // No Transitous id at the only station the train departs from.
    let mut tt = flx();
    tt.stations[0].idents.retain(|i| i.source != motis::SOURCE);
    assert!(lookup(&motis, &tt, TripIdx(0)).await.unwrap().is_none());
    assert_eq!(fake.stoptimes.load(Ordering::SeqCst), 0, "nothing asked");
    // Known there, but Transitous has no such train at that time.
    let mut b = Builder::new();
    b.trip("FLX 1236", &[("Frankfurt Süd", "", "07:30"), ("Hamburg Hbf", "13:21", "")]);
    let mut tt = b.build("Frankfurt Süd", "Hamburg Hbf");
    tt.stations[0].idents.push(transitous_id("x"));
    assert!(lookup(&motis, &tt, TripIdx(0)).await.unwrap().is_none());
    assert!(fake.trips.lock().unwrap().is_empty(), "no trip asked for");
}

// Origin: feature — found stops fill the gap between known calls, 221767b (renamed 30421c0, PR #144); data invented (FLX 1236 shape, times hand-made)
#[tokio::test]
async fn found_stops_fill_the_gap() {
    let fake = Arc::new(Fake::default());
    let motis = transitous(&fake, "complete-fill").await;
    let mut tt = flx();
    let leg = lookup(&motis, &tt, TripIdx(0)).await.unwrap().unwrap();
    let moved = add_stops(&mut tt, TripIdx(0), &leg).unwrap();
    let names: Vec<&str> = tt.trips[0].calls.iter().map(|c| tt.stations[c.station.0].name.as_str()).collect();
    // Only between the known calls; Stuttgart is before Frankfurt Süd.
    assert_eq!(names, ["Frankfurt Süd", "Fulda (FlixTrain)", "Berlin Hbf (FlixTrain)", "Hamburg Hbf"]);
    assert_eq!(moved, [CallIdx(0), CallIdx(3)]);
}

// Origin: feature — a copy disagreeing where both stop adds nothing, 221767b; data invented
#[test]
fn a_copy_disagreeing_where_both_stop_adds_nothing() {
    let leg = |frankfurt: &str| -> Leg {
        serde_json::from_value(json!({
            "mode": "LONG_DISTANCE",
            "tripId": "t",
            "startTime": frankfurt,
            "endTime": "2026-10-24T13:21:00Z",
            "from": { "name": "Frankfurt Süd", "scheduledDeparture": frankfurt },
            "intermediateStops": [{ "name": "Fulda", "scheduledArrival": "2026-10-24T07:54:00Z",
                                    "scheduledDeparture": "2026-10-24T07:56:00Z" }],
            "to": { "name": "Hamburg Hbf", "scheduledArrival": "2026-10-24T13:21:00Z" },
        }))
        .unwrap()
    };
    // Twelve minutes off at Frankfurt Süd: another train, or one of the feeds is wrong.
    let mut tt = flx();
    assert!(add_stops(&mut tt, TripIdx(0), &leg("2026-10-24T07:10:00Z")).is_none());
    assert_eq!(tt.trips[0].calls.len(), 2);
    // Within two minutes: the same train.
    assert_eq!(add_stops(&mut tt, TripIdx(0), &leg("2026-10-24T07:00:00Z")), Some(vec![CallIdx(0), CallIdx(2)]));
    // Nothing new the second time.
    assert!(add_stops(&mut tt, TripIdx(0), &leg("2026-10-24T07:00:00Z")).is_none());
}

// Origin: bug — inconsistent live times (RE7 Schleswig → Jübek, observed), 70fa85e; data invented (times hand-made)
#[test]
fn added_stops_take_on_the_trains_delay() {
    // RE7 (11172): DB has it 5 minutes late at Schleswig and Flensburg;
    // Transitous's copy, planned times only, adds Jübek in between.
    let mut b = Builder::new();
    b.trip("RE7 (11172)", &[("Schleswig", "16:16+4", "16:17+5"), ("Flensburg", "16:41+5", "")]);
    let mut tt = b.build("Schleswig", "Flensburg");
    let leg: Leg = serde_json::from_value(json!({
        "mode": "REGIONAL_RAIL",
        "tripId": "t",
        "startTime": "2026-10-24T16:17:00Z",
        "endTime": "2026-10-24T16:41:00Z",
        "from": { "name": "Schleswig", "scheduledDeparture": "2026-10-24T16:17:00Z" },
        "intermediateStops": [{ "name": "Jübek", "scheduledArrival": "2026-10-24T16:23:00Z",
                                "scheduledDeparture": "2026-10-24T16:24:00Z" }],
        "to": { "name": "Flensburg", "scheduledArrival": "2026-10-24T16:41:00Z" },
    }))
    .unwrap();
    add_stops(&mut tt, TripIdx(0), &leg).unwrap();
    let jubek = &tt.trips[0].calls[1];
    assert_eq!(tt.stations[jubek.station.0].name, "Jübek");
    let actual = |t: Option<crate::timetable::Time>| t.map(|t| t.actual);
    assert_eq!((actual(jubek.arrival), actual(jubek.departure)), (Some(at("16:28")), Some(at("16:29"))));
}

// Origin: bug — added stops kept live times under --planned, 4187a73 (PR #20, Flourish finding 6179); data invented
#[test]
fn with_delays_ignored_added_stops_keep_planned_times() {
    // --planned: Transitous' copy of FLX 1236 is 40 minutes late at Berlin Hbf.
    let mut tt = flx();
    tt.ignore_delays();
    let leg: Leg = serde_json::from_value(json!({
        "mode": "LONG_DISTANCE",
        "tripId": "t",
        "startTime": "2026-10-24T06:58:00Z",
        "endTime": "2026-10-24T13:21:00Z",
        "from": { "name": "Frankfurt Süd", "scheduledDeparture": "2026-10-24T06:58:00Z" },
        "intermediateStops": [{ "name": "Berlin Hbf",
                                "scheduledArrival": "2026-10-24T11:01:00Z", "arrival": "2026-10-24T11:41:00Z",
                                "scheduledDeparture": "2026-10-24T11:18:00Z", "departure": "2026-10-24T11:58:00Z" }],
        "to": { "name": "Hamburg Hbf", "scheduledArrival": "2026-10-24T13:21:00Z" },
    }))
    .unwrap();
    add_stops(&mut tt, TripIdx(0), &leg).unwrap();
    let actual: Vec<_> =
        tt.trips[0].calls.iter().flat_map(|c| [c.arrival, c.departure]).flatten().map(|t| t.actual).collect();
    let planned: Vec<_> = ["06:55", "06:58", "11:01", "11:18", "13:21"].into_iter().map(at).collect();
    assert_eq!(actual, planned);
}

// Origin: bug — filling in stops pushed known calls' times, bf7d68f (PR #27, Flourish finding 6177); data invented
#[test]
fn added_stops_leave_the_known_calls_times_alone() {
    // FLX 1236 leaves Frankfurt Süd 40 minutes late and is on time in Hamburg,
    // where the search had it make a change; Transitous' copy, planned times
    // only, adds Berlin Hbf in between, which takes on the 40 minutes.
    let mut b = Builder::new();
    b.trip("FLX 1236", &[("Frankfurt Süd", "06:55+40", "06:58+40"), ("Hamburg Hbf", "13:21", "")]);
    let mut tt = b.build("Frankfurt Süd", "Hamburg Hbf");
    let leg: Leg = serde_json::from_value(json!({
        "mode": "LONG_DISTANCE",
        "tripId": "t",
        "startTime": "2026-10-24T06:58:00Z",
        "endTime": "2026-10-24T13:21:00Z",
        "from": { "name": "Frankfurt Süd", "scheduledDeparture": "2026-10-24T06:58:00Z" },
        "intermediateStops": [{ "name": "Berlin Hbf", "scheduledArrival": "2026-10-24T11:01:00Z",
                                "scheduledDeparture": "2026-10-24T11:18:00Z" }],
        "to": { "name": "Hamburg Hbf", "scheduledArrival": "2026-10-24T13:21:00Z" },
    }))
    .unwrap();
    add_stops(&mut tt, TripIdx(0), &leg).unwrap();
    let actual: Vec<_> =
        tt.trips[0].calls.iter().flat_map(|c| [c.arrival, c.departure]).flatten().map(|t| t.actual).collect();
    let expected: Vec<_> = ["07:35", "07:38", "11:41", "11:58", "13:21"].into_iter().map(at).collect();
    assert_eq!(actual, expected);
}
