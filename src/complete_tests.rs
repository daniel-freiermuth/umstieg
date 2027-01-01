use serde_json::json;

use super::*;
use crate::plan::Leg;
use crate::testkit::{Builder, at, flx_1236, run};
use crate::timetable::{CallIdx, TripIdx, add_stops};
use crate::usable::RideRun;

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
    tt.trips[merged.0].from_planner = true; // its stops are known already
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
    let mut tt = flx_1236();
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

// Origin: review — hunter on the stations alike by name: the leg's "Husum", without DB's number here, was Copenhagen's "Husum St." where that came later in the list; the trains are invented, the positions rough
#[test]
fn an_added_german_stop_is_not_the_station_alike_abroad() {
    let mut b = Builder::new();
    b.trip("RE 60", &[("Husum", "", "08:00"), ("Heide (Holst)", "08:30", "")]);
    b.trip("S 1", &[("Husum St.", "", "08:00"), ("København H", "08:15", "")]);
    let re6 = b.trip("RE 6", &[("Hamburg-Altona", "", "12:00"), ("Westerland (Sylt)", "14:52", "")]);
    let mut tt = b.build("Hamburg-Altona", "Westerland (Sylt)");
    let index = |tt: &Timetable, name: &str| tt.stations.iter().position(|s| s.name == name).unwrap();
    let (german, copenhagens) = (index(&tt, "Husum"), index(&tt, "Husum St."));
    assert!(german < copenhagens, "the name is the later one's");
    for (station, position) in [(german, (54.47, 9.06)), (copenhagens, (55.71, 12.48))] {
        tt.stations[station].position = Some(position);
        tt.stations[station].stops = vec![position];
    }
    let leg: Leg = serde_json::from_value(json!({
        "mode": "REGIONAL_RAIL",
        "tripId": "t",
        "startTime": "2026-10-24T12:00:00Z",
        "endTime": "2026-10-24T14:52:00Z",
        "from": { "name": "Hamburg-Altona", "scheduledDeparture": "2026-10-24T12:00:00Z" },
        "intermediateStops": [{ "name": "Husum", "stopId": "de-DELFI_de:01054:44660", "lat": 54.47, "lon": 9.06,
                                "scheduledArrival": "2026-10-24T13:50:00Z",
                                "scheduledDeparture": "2026-10-24T13:52:00Z" }],
        "to": { "name": "Westerland (Sylt)", "scheduledArrival": "2026-10-24T14:52:00Z" },
    }))
    .unwrap();
    add_stops(&mut tt, re6, &leg).unwrap();
    assert_eq!(tt.trips[re6.0].calls[1].station.0, german);
}

// Origin: bug — added stops kept live times under --planned, 4187a73 (PR #20, Flourish finding 6179); data invented
#[test]
fn with_delays_ignored_added_stops_keep_planned_times() {
    // --planned: Transitous' copy of FLX 1236 is 40 minutes late at Berlin Hbf.
    let mut tt = flx_1236();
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
