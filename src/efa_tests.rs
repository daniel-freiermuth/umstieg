#![expect(clippy::arithmetic_side_effects, reason = "fixture times")]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use serde_json::json;

use super::*;
use crate::testkit::{self, at};
use crate::timetable::ProductClass;

const TRIPS: &str = include_str!("../testdata/efa/trips_bad_duerkheim.json");

fn itineraries(text: &str) -> Vec<Itinerary> {
    parse(text).unwrap()
}

fn names(places: &[Place]) -> Vec<&str> {
    places.iter().map(|p| p.name.as_str()).collect()
}

// Origin: feature — no panic paths: windows past representable time end there, e51b80d; data invented
#[test]
fn request_times_past_representable_time_end_there() {
    let end = Timestamp::MAX;
    assert_eq!(starts(end - SignedDuration::from_mins(90), SignedDuration::MAX).len(), 2);
}

// Origin: bug — `--window 0` asked nothing, 7fc2b23 (PR #11, Flourish finding 6143); data invented
#[test]
fn a_zero_window_still_asks_at_its_time() {
    assert_eq!(starts(at("08:00"), SignedDuration::ZERO), vec![at("08:00")]);
}

// Origin: mutant — kills cargo-mutants misses in planner_number, ad45b65 (PR #24); data invented
#[test]
fn a_numberless_rail_train_is_numbered_by_its_name_but_never_0() {
    let named = |name: &str, mode: &str, number: Option<&str>| {
        let mut ride: Leg = serde_json::from_value(json!({
            "mode": mode,
            "from": { "name": "A" },
            "to": { "name": "B" },
            "startTime": "2026-10-24T08:00:00Z",
            "endTime": "2026-10-24T09:00:00Z",
            "displayName": name,
            "tripShortName": number,
        }))
        .unwrap();
        identify(&mut ride, "ddb:98X82:A:R:j26:110".to_owned());
        ride.named_number
    };
    let cases = [
        ("a train named by its category", named("ICE 273", "LONG_DISTANCE", None), Some(273)),
        ("a train named by its category and 0", named("Zug 0", "REGIONAL_RAIL", None), None),
        ("a train with a number of its own", named("RE 60", "REGIONAL_RAIL", Some("4711")), None),
        ("a bus: its number is a line", named("Bus 712", "BUS", None), None),
    ];
    for (what, number, expected) in cases {
        assert_eq!(number, expected, "{what}");
    }
}

// Origin: feature — EFA product classes map to MOTIS modes, aac781a; data invented
#[test]
fn product_classes_map_to_motis_modes() {
    let cases = [
        (0, Some(Mode::RegionalRail)),
        (13, Some(Mode::RegionalRail)),
        (14, Some(Mode::HighspeedRail)),
        (15, Some(Mode::HighspeedRail)),
        (16, Some(Mode::HighspeedRail)),
        (1, Some(Mode::Suburban)),
        (2, Some(Mode::Subway)),
        (3, Some(Mode::Tram)),
        (4, Some(Mode::Tram)),
        (9, Some(Mode::Ferry)),
        (5, Some(Mode::Bus)),
        (6, Some(Mode::Bus)),
        (7, Some(Mode::Bus)),
        (10, Some(Mode::Bus)),
        (17, Some(Mode::Bus)),
        (97, None),
        (98, None),
        (99, None),
        (100, None),
        (105, None),
        (106, None),
        (107, None),
    ];
    for (class, expected) in cases {
        assert_eq!(mode(class), expected, "class {class}");
    }
}

// Origin: recorded — Bad Dürkheim → Mannheim Hbf, VRN EFA trip request, 2026-10-24 (testdata/efa/trips_bad_duerkheim.json, aac781a)
#[test]
fn journeys_become_itineraries() {
    let all = itineraries(TRIPS);
    assert_eq!(all.len(), 4);

    // RNV 4 then RNV 6, changing at Ludwigshafen Berliner Platz.
    let [rnv4, rnv6] = &all[0].legs[..] else { panic!("two legs: {:?}", all[0].legs.len()) };
    assert_eq!((rnv4.mode.as_str(), rnv4.label(), rnv4.class()), ("TRAM", "RNV 4".to_owned(), None));
    assert_eq!((rnv4.start_time, rnv4.end_time), (at("02:13"), at("02:58")));
    assert_eq!(rnv4.trip_id.as_deref(), Some("efa:vrn:08004:s:H:j26:515:20261024"));
    assert_eq!(rnv4.headsign.as_deref(), Some("Waldhof, Waldfriedhof"));
    assert_eq!(rnv4.from.name, "Bad Dürkheim, Bahnhof");
    assert_eq!(rnv4.from.stop_id.as_deref(), Some("de:07332:116:2:Tram"));
    assert_eq!((rnv4.from.lat, rnv4.from.lon), (Some(49.461_452), Some(8.170_438)), "EFA coordinates are [lat, lon]");
    assert_eq!(names(&rnv4.intermediate_stops), ["Bad Dürkheim, Ost", "Friedelsheim, Bahnhof"], "ends excluded");
    assert_eq!(rnv4.intermediate_stops[0].departure, Some(at("02:16")));
    assert_eq!(rnv6.trip_id.as_deref(), Some("efa:vrn:08006:s:R:j26:125:20261024"));
    assert_eq!(names(&rnv6.intermediate_stops), ["Mannheim, Universität"]);

    // The same tram run in another journey gets the same id, so the timetable merges them.
    let [same_run, walk] = &all[1].legs[..] else { panic!("tram and walk") };
    assert_eq!(same_run.trip_id, rnv4.trip_id);
    assert!(!walk.is_transit());
    assert_eq!(walk.mode, Mode::Walk);
    assert_eq!((walk.from.name.as_str(), walk.to.name.as_str()), ("Mannheim, Universität", "Mannheim, Hauptbahnhof"));
    assert_eq!((walk.start_time, walk.end_time), (at("03:03"), at("03:13")));

    // A later run of the same line is another trip.
    let s6 = &all[2].legs[2];
    assert_ne!(all[2].legs[0].trip_id, rnv4.trip_id);
    assert_eq!((s6.mode.as_str(), s6.class(), s6.train_number()), ("SUBURBAN", Some(ProductClass::SBahn), Some(38617)));
    assert_eq!(s6.label(), "S6 (38617)");
    assert_eq!((all[2].legs[1].start_time, all[2].legs[1].end_time), (at("04:40"), at("04:47")));

    // Live times where EFA estimates them, planned ones kept as scheduled.
    let s3 = &all[3].legs[0];
    assert_eq!((s3.start_time, s3.end_time), (at("21:09"), at("21:26")));
    assert_eq!((s3.from.departure, s3.from.scheduled_departure), (Some(at("21:09")), Some(at("21:04"))));
    assert_eq!((s3.to.arrival, s3.to.scheduled_arrival), (Some(at("21:26")), Some(at("21:22"))));
    assert_eq!(s3.trip_id.as_deref(), Some("efa:ddb:920S3:D:H:j26:245:20261024"));
}

/// EFA itself carries Karlsruhe's S-lines twice: from KVV's data and from DB's,
/// as separate lines with their own run codes. Two requests for the same
/// journey, Karlsruhe Durlacher Tor → Pforzheim Hbf on 3 Dec 2026 (vrn.de,
/// recorded 2 Dec), returned the 07:24 S5 once as each: DB's copy
/// (`ddb:920S5:D:R:j26`, run 1454) to the station Karlsruhe-Durlach, KVV's
/// (`kvv:22305:E:R:s26`, run 3482) to the tram stop Durlach Bahnhof in front
/// of it, both at the same minutes at the five stops before.
#[tokio::test]
async fn efa_s_line_from_kvv_and_db_data_is_one_trip() {
    // Origin: recorded — Karlsruhe Durlacher Tor → Pforzheim Hbf, 3 Dec 2026 from 07:00 and from 07:20, EFA (vrn.de), queried 2 Dec 2026; test added cce845d (PR #150).
    let mut all = itineraries(include_str!("../testdata/efa/trips_durlacher_tor_0700.json"));
    all.extend(itineraries(include_str!("../testdata/efa/trips_durlacher_tor_0720.json")));
    let ids: Vec<_> = all.iter().filter_map(|i| i.legs[0].trip_id.as_deref()).collect();
    assert_eq!(
        ids,
        ["efa:ddb:920S5:D:R:j26:1454:20261203", "efa:kvv:22305:E:R:s26:3482:20261203"],
        "two copies of one run"
    );

    let motis = crate::motis::Motis::new("http://127.0.0.1:9", "umstieg-test").unwrap();
    let end = |id: &str, name: &str| Stop { id: id.to_owned(), name: name.to_owned(), position: None };
    let (from, to) = (end("de:08212:1001", "KA Durlacher Tor/KIT-Campus Süd (U)"), end("de:08231:11", "Pforzheim Hbf"));
    let built = crate::timetable::build(
        &motis,
        crate::timetable::Boarders::default(),
        &all,
        &[PlannerId::Efa, PlannerId::Transitous],
        &from,
        &to,
        false,
    )
    .await
    .unwrap();
    let labels: Vec<&str> = built.timetable.trips.iter().map(|t| t.label.as_str()).collect();
    assert_eq!(labels.iter().filter(|l| l.starts_with("S5")).count(), 1, "{labels:?}");
}

/// Bad Dürkheim → Mannheim Paradeplatz on 3 Dec 2026 from 07:00, asked of EFA
/// (vrn.de, `XML_TRIP_REQUEST2`), Transitous (`/api/v5/plan`) and DB (the
/// station lookups `build` makes; trams get no boards) on 2 Dec 2026.
/// Both name the trams alike ("RNV 4", Transitous's agency "RNV LU-MA
/// (Strab)"). Two journeys each, recorded: the RNV X from 07:06 with the RNV 4
/// at 07:33 from Oggersheim Comeniusstr. to Paradeplatz at 08:07, and the RNV 9
/// from 07:15 with the RNV 7 at 07:55 from Ludwigshafen Südwest-Stadion to
/// Paradeplatz at 08:08. EFA gives rides, Transitous rides elsewhere on the
/// same runs: its RNV X goes on to Ludwigshafen Hbf (the RNV 4 boarded there),
/// its RNV 9 to Mannheim Universität (the RNV 7 boarded there). The RNV 9 and
/// RNV 7 are both at Ludwigshafen Wittelsbachplatz at 07:56.
#[tokio::test]
async fn trams_from_efa_and_transitous_are_one_trip_each() {
    // Origin: recorded — Bad Dürkheim Bahnhof → Mannheim Paradeplatz, 3 Dec 2026 from 07:00, EFA (vrn.de) and Transitous, queried 2 Dec 2026; test added 1dd916f (PR #150).
    let built = timetables(
        include_str!("../testdata/efa/trips_bad_duerkheim_mannheim.json"),
        include_str!("../testdata/motis/plan_bad_duerkheim_mannheim.json"),
        ("de-DELFI_de:07332:116", "Bad Dürkheim, Bahnhof"),
        ("de-DELFI_de:08222:2451:1:C", "Mannheim, Paradeplatz"),
        include_str!("../testdata/db/answers_bad_duerkheim_mannheim.json"),
    )
    .await;
    let lines: Vec<(bool, Vec<&str>)> = built
        .iter()
        .map(|(db, trips)| {
            // Transitous numbers each tram run ("RNV 4 (2800010)"), EFA none.
            let mut lines: Vec<&str> = trips.iter().map(|t| t.label.split(" (").next().unwrap_or_default()).collect();
            lines.sort_unstable();
            (*db, lines)
        })
        .collect();
    let one_each = vec!["RNV 4", "RNV 7", "RNV 9", "RNV X"];
    assert_eq!(lines, [(false, one_each.clone()), (true, one_each)], "(DB asked, trips' lines)");

    // EFA's RNV X ends at Oggersheim Comeniusstr. (07:31) and its RNV 9 at
    // Ludwigshafen Südwest-Stadion (07:54), where Transitous's rides go on at
    // the same minute: one trip each, they can be boarded there too. With DB
    // asked they couldn't (hunter finding 6451; the copies were merged without
    // the departure their EFA ride lacks).
    let unboardable: Vec<_> = built
        .iter()
        .map(|(db, trips)| {
            let passed = trips.iter().flat_map(|t| {
                let mut calls: Vec<_> = t.calls.iter().collect();
                calls.sort_by_key(|c| c.arrival.or(c.departure).map(|e| e.planned));
                calls.pop();
                calls
                    .into_iter()
                    .filter(|c| c.departure.is_none())
                    .map(|c| (t.label.as_str(), c.arrival.map(|e| e.planned)))
            });
            let passed: Vec<(&str, Option<Timestamp>)> = passed.collect();
            (*db, passed)
        })
        .collect();
    assert_eq!(
        unboardable,
        [(false, vec![]), (true, vec![])],
        "(DB asked, stops before a trip's last without a departure)"
    );
}

/// The recording of `trams_from_efa_and_transitous_are_one_trip_each`:
/// Transitous's RNV X and RNV 9 have their `tripFrom` at Bad Dürkheim,
/// Bahnhof, where they are boarded; EFA's copies, whose times win, don't say
/// where a run starts.
#[tokio::test]
async fn a_tram_starting_where_transitous_says_starts_there_in_efas_copy_too() {
    // Origin: bug — merging dropped where Transitous's copy starts, since 3723270 (hunter finding 9536); recorded: Bad Dürkheim Bahnhof → Mannheim Paradeplatz, 3 Dec 2026 from 07:00, EFA (vrn.de) and Transitous, queried 2 Dec 2026.
    let built = timetables(
        include_str!("../testdata/efa/trips_bad_duerkheim_mannheim.json"),
        include_str!("../testdata/motis/plan_bad_duerkheim_mannheim.json"),
        ("de-DELFI_de:07332:116", "Bad Dürkheim, Bahnhof"),
        ("de-DELFI_de:08222:2451:1:C", "Mannheim, Paradeplatz"),
        include_str!("../testdata/db/answers_bad_duerkheim_mannheim.json"),
    )
    .await;
    let starting: Vec<_> = built
        .iter()
        .map(|(db, trips)| {
            let starts =
                trips.iter().flat_map(|t| t.calls.iter().filter(|c| c.starts == Some(true)).map(move |c| (t, c)));
            let mut starts: Vec<(&str, Option<Timestamp>)> = starts
                .map(|(t, c)| (t.label.split(" (").next().unwrap_or_default(), c.departure.map(|d| d.planned)))
                .collect();
            starts.sort_unstable();
            (*db, starts)
        })
        .collect();
    let at = |t: &str| Some(t.parse::<Timestamp>().unwrap());
    let two = vec![("RNV 9", at("2026-12-03T06:15:00Z")), ("RNV X", at("2026-12-03T06:06:00Z"))];
    assert_eq!(starting, [(false, two.clone()), (true, two)], "(DB asked, where trips start)");
}

/// Mannheim Paradeplatz → Vogelstang late on 3 Dec 2026, asked of EFA (vrn.de,
/// `XML_TRIP_REQUEST2` from 23:25), Transitous (`/api/v5/plan`, an hour from
/// 23:25) and DB (the station lookups `build` makes) on 2 Dec 2026. Line 7
/// runs to Vogelstang as a tram by day and as a bus at night: both answers
/// have the tram at 23:31 and the night bus at 00:00 and 01:00, all labelled
/// "RNV 7" by both, Transitous's agency "RNV LU-MA (Strab)" for both, along
/// the same stops from Paradeplatz (EFA: Straßenbahn `vrn:08007:s:H:j26` and
/// Bus `vrn:08007:b:H:j26`; Transitous: TRAM and BUS).
#[tokio::test]
async fn line_7s_tram_and_night_bus_stay_apart() {
    // Origin: recorded — Mannheim Paradeplatz → Vogelstang, 3 Dec 2026 from 23:25, EFA (vrn.de) and Transitous, queried 2 Dec 2026; test added 1dd916f (PR #150).
    let built = timetables(
        include_str!("../testdata/efa/trips_paradeplatz_vogelstang.json"),
        include_str!("../testdata/motis/plan_paradeplatz_vogelstang.json"),
        ("de-DELFI_de:08222:2451:1:C", "Mannheim, Paradeplatz"),
        ("de-DELFI_de:08222:2606:1:Tram", "Vogelstang"),
        include_str!("../testdata/db/answers_paradeplatz_vogelstang.json"),
    )
    .await;
    let runs: Vec<_> = built
        .iter()
        .map(|(db, trips)| {
            let mut runs: Vec<(&str, Option<Timestamp>)> = trips
                .iter()
                .map(|t| {
                    let leaves = t.calls.first().and_then(|c| c.departure).map(|d| d.planned);
                    (t.label.split(" (").next().unwrap_or_default(), leaves)
                })
                .collect();
            runs.sort_unstable();
            (*db, runs)
        })
        .collect();
    let leaving = |t: &str| Some(t.parse::<Timestamp>().unwrap());
    // From the station of Paradeplatz and Marktplatz (one station), boarded
    // up to Marktplatz's minute after Paradeplatz's (`leg_calls`).
    let three = vec![
        ("RNV 7", leaving("2026-12-03T22:32:00Z")),
        ("RNV 7", leaving("2026-12-03T23:01:00Z")),
        ("RNV 7", leaving("2026-12-04T00:01:00Z")),
    ];
    assert_eq!(runs, [(false, three.clone()), (true, three)], "(DB asked, trips' lines and first departures)");
}

/// Mannheim Wasserturm → Oggersheim Comeniusstr. on 7 Dec 2026 from 17:00,
/// asked of EFA (vrn.de, `XML_TRIP_REQUEST2`), Transitous (`/api/v5/plan`, an
/// hour) and DB (the station lookups `build` makes) on 5 Dec 2026. The tram
/// stops Tattersall and Hauptbahnhof, under 250 m apart, are one station for
/// us, and the RNV 9 calls at both: Tattersall 17:13, Hauptbahnhof 17:15.
/// EFA's ride boards it at Hauptbahnhof after the RNV 3 from Wasserturm (one
/// journey recorded), Transitous's at Tattersall after a walk and at
/// Hauptbahnhof after the RNV 3 (two itineraries recorded, one trip id).
#[tokio::test]
async fn a_tram_boarded_at_the_second_stop_of_a_station_is_one_trip() {
    // Origin: recorded — Mannheim Wasserturm → Oggersheim Comeniusstr., 7 Dec 2026 from 17:00, EFA (vrn.de) and Transitous, queried 5 Dec 2026; test added 1dd916f (PR #150).
    let built = timetables(
        include_str!("../testdata/efa/trips_wasserturm_oggersheim.json"),
        include_str!("../testdata/motis/plan_wasserturm_oggersheim.json"),
        ("de-DELFI_de:08222:2475:1:TrRiO", "Mannheim, Wasserturm"),
        ("de-DELFI_de:07314:5700:0:TrRIO", "Oggersheim, Comeniusstr."),
        include_str!("../testdata/db/answers_wasserturm_oggersheim.json"),
    )
    .await;
    let lines: Vec<(bool, Vec<&str>)> = built
        .iter()
        .map(|(db, trips)| {
            let mut lines: Vec<&str> = trips.iter().map(|t| t.label.split(" (").next().unwrap_or_default()).collect();
            lines.sort_unstable();
            (*db, lines)
        })
        .collect();
    let one_each = vec!["RNV 3", "RNV 9"];
    assert_eq!(lines, [(false, one_each.clone()), (true, one_each)], "(DB asked, trips' lines)");
}

/// The recording of `trams_from_efa_and_transitous_are_one_trip_each` the
/// other way round: EFA's RNV 7 passes Mannheim Universität (07:05) and
/// Schloss (07:06), one station for us, and Transitous's ride is made to
/// board it at Schloss instead of Universität.
#[tokio::test]
async fn a_tram_boarded_at_the_second_stop_of_a_station_its_copy_passes_is_one_trip() {
    // Origin: review — a copy boarding at the second stop of one station, 1dd916f (hunter review on PR #150); data invented: the recording of 2 Dec 2026 with Transitous's RNV 7 (1800026) boarding at Schloss.
    let mut plan: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/motis/plan_bad_duerkheim_mannheim.json")).unwrap();
    let rnv7 = &mut plan["itineraries"][1]["legs"][2];
    assert_eq!(rnv7["intermediateStops"][0]["name"], "Mannheim, Schloss");
    rnv7["from"] = rnv7["intermediateStops"][0].take();
    rnv7["intermediateStops"] = json!([]);
    let built = timetables(
        include_str!("../testdata/efa/trips_bad_duerkheim_mannheim.json"),
        &plan.to_string(),
        ("de-DELFI_de:07332:116", "Bad Dürkheim, Bahnhof"),
        ("de-DELFI_de:08222:2451:1:C", "Mannheim, Paradeplatz"),
        include_str!("../testdata/db/answers_bad_duerkheim_mannheim.json"),
    )
    .await;
    let sevens: Vec<(bool, usize)> =
        built.iter().map(|(db, trips)| (*db, trips.iter().filter(|t| t.label.starts_with("RNV 7")).count())).collect();
    assert_eq!(sevens, [(false, 1), (true, 1)], "(DB asked, RNV 7 trips)");
}

/// Chemnitz Roter Turm → Theaterplatz, one stop, on 5 Dec 2026 from 15:00,
/// asked of EFA (vrn.de, `XML_TRIP_REQUEST2`), Transitous (`/api/v5/plan`, an
/// hour) and DB (the station lookups `build` makes; trams get no boards) the
/// same day. EFA gives VMS's trams half minutes, Transitous whole ones: the
/// tram 4 leaves Roter Turm at 15:01:30 in EFA and 15:01 in Transitous and
/// reaches Theaterplatz at 15:02:30 and 15:02, the tram 3 half a minute apart
/// at both too (15:11:30 and 15:11, 15:12:30 and 15:12). One journey each
/// recorded (EFA: "Tram 4", `vms:31004`, and "Tram 3", `vms:31003`;
/// Transitous: "4" and "3", agency "SV Chemnitz Strab", runs 1100107 and
/// 3100031).
#[tokio::test]
async fn trams_half_a_minute_apart_in_efa_and_transitous_are_one_trip_each() {
    // Origin: recorded — Chemnitz Roter Turm → Theaterplatz, 5 Dec 2026 from 15:00, EFA (vrn.de) and Transitous, queried 5 Dec 2026; test added 1dd916f (PR #150).
    let built = timetables(
        include_str!("../testdata/efa/trips_roter_turm_theaterplatz.json"),
        include_str!("../testdata/motis/plan_roter_turm_theaterplatz.json"),
        ("de-DELFI_de:14511:30075:1:2A", "Chemnitz, Roter Turm"),
        ("de-DELFI_de:14511:30004:1:GN", "Chemnitz, Theaterplatz"),
        include_str!("../testdata/db/answers_roter_turm_theaterplatz.json"),
    )
    .await;
    let leaving: Vec<(bool, Vec<Option<Timestamp>>)> = built
        .iter()
        .map(|(db, trips)| {
            let mut leaving: Vec<_> =
                trips.iter().map(|t| t.calls.first().and_then(|c| c.departure).map(|d| d.planned)).collect();
            leaving.sort_unstable();
            (*db, leaving)
        })
        .collect();
    // EFA's copies go first: their times win.
    let at = |t: &str| Some(t.parse::<Timestamp>().unwrap());
    let two = vec![at("2026-12-05T14:01:30Z"), at("2026-12-05T14:11:30Z")];
    assert_eq!(leaving, [(false, two.clone()), (true, two)], "(DB asked, trips' first departures)");
}

/// Karlsruhe-Durlach → Karlsruhe Marktplatz on 16 Dec 2026 from 07:12, asked
/// on 15 Dec 2026 of EFA (vrn.de, `XML_TRIP_REQUEST2`), Transitous
/// (`/api/v5/plan`, 20 minutes) and DB as `build` asks it (the station
/// lookups on Timetables, Karlsruhe-Durlach's boards on OpenBoards).
/// Two S5 tram-trains leave Durlach a minute apart, 84708 at 07:16 to
/// Kaiserstraße and 85040 at 07:17 to the Pyramide, and pass the same stops a
/// minute or two apart (Tullastraße 07:21 and 07:22, Gottesauer Platz 07:22
/// and 07:24, Durlacher Tor 07:24 and 07:25). Each is in all three: EFA's
/// copy from DB's data (`ddb:920S5:D:H:j27`, S-Bahn, with the train number),
/// Transitous's from KVV's (`REGIONAL_RAIL`, numbered as well), and DB's
/// board (`CITY_TRAIN`, numbered).
#[tokio::test]
async fn s5_runs_a_minute_apart_are_one_trip_each() {
    // Origin: recorded — Karlsruhe-Durlach → Karlsruhe Marktplatz, 16 Dec 2026 from 07:12, EFA (vrn.de), Transitous, DB OpenBoards (boards) and Timetables (station lookups), queried 15 Dec 2026 (first recorded for 3 Dec with Timetables' boards, test added 3e9c1ab, PR #150; re-recorded when German boards came from OpenBoards alone).
    let built = timetables(
        include_str!("../testdata/efa/trips_durlach_marktplatz.json"),
        include_str!("../testdata/motis/plan_durlach_marktplatz.json"),
        ("de-DELFI_de:08212:801", "Karlsruhe-Durlach"),
        ("de-DELFI_de:08212:1003", "Karlsruhe Marktplatz"),
        include_str!("../testdata/db/answers_durlach_marktplatz.json"),
    )
    .await;
    let runs: Vec<_> = built
        .iter()
        .map(|(db, trips)| {
            // (label, numbers, whether DB's board is in it) of the two S5
            // runs; the recording holds other trains too.
            let mut runs: Vec<(String, Vec<u32>, bool)> = trips
                .iter()
                .filter(|t| t.label.contains("84708") || t.label.contains("85040"))
                .map(|t| (t.label.clone(), t.numbers.clone(), t.calls.iter().any(|c| c.from_board)))
                .collect();
            runs.sort_unstable();
            (*db, runs)
        })
        .collect();
    let two =
        |board| vec![("S5 (84708)".to_owned(), vec![84708], board), ("S5 (85040)".to_owned(), vec![85040], board)];
    assert_eq!(runs, [(false, two(false)), (true, two(true))], "(DB asked, trips' labels, numbers and board)");
}

/// Transitous's answer and DB's of `s5_runs_a_minute_apart_are_one_trip_each`,
/// edited: Transitous's S5 85040 is three minutes later at the Marktplatz than
/// EFA's and runs on two minutes to an invented stop, which only the rules for
/// the planners' trains alone keep; every OpenBoards answer is a 401.
fn s5_running_on_with_openboards_refused() -> (String, String) {
    let mut plan: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/motis/plan_durlach_marktplatz.json")).unwrap();
    let mut extended = 0;
    for leg in plan["itineraries"].as_array_mut().unwrap().iter_mut().flat_map(|i| i["legs"].as_array_mut().unwrap()) {
        if leg["tripShortName"] != "85040" || !leg["to"]["name"].as_str().unwrap().starts_with("KA Marktplatz") {
            continue;
        }
        // Three minutes later at the Marktplatz than EFA's copy, so the stop
        // past it is no anchored one.
        let shift = |t: &serde_json::Value, mins| {
            json!((t.as_str().unwrap().parse::<Timestamp>().unwrap() + SignedDuration::from_mins(mins)).to_string())
        };
        let mut marktplatz = leg["to"].clone();
        for field in ["arrival", "scheduledArrival"] {
            marktplatz[field] = shift(&marktplatz[field], 3);
        }
        marktplatz["departure"] = marktplatz["arrival"].clone();
        marktplatz["scheduledDeparture"] = marktplatz["scheduledArrival"].clone();
        let later = shift(&marktplatz["arrival"], 2);
        let mut beyond = leg["to"].clone();
        beyond["name"] = json!("Karlsruhe Invented");
        beyond["stopId"] = json!("de-DELFI_de:08212:99999");
        beyond["lat"] = json!(49.0);
        for field in ["arrival", "scheduledArrival"] {
            beyond[field] = later.clone();
        }
        leg["intermediateStops"].as_array_mut().unwrap().push(marktplatz);
        leg["to"] = beyond;
        leg["endTime"] = later.clone();
        leg["scheduledEndTime"] = later;
        extended += 1;
    }
    assert!(extended > 0);
    let mut recorded: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/db/answers_durlach_marktplatz.json")).unwrap();
    let answers = recorded.as_object_mut().unwrap();
    answers.retain(|key, _| !key.starts_with("/ob/"));
    answers.insert("/ob/*".to_owned(), json!({ "status": 401, "body": "{}" }));
    (plan.to_string(), recorded.to_string())
}

/// With OpenBoards refusing the credentials, German stations have no DB
/// boards: every train comes from the planners, so they merge as without
/// DB, by number and only where nothing is lost.
#[tokio::test]
async fn with_openboards_refused_the_planners_trains_merge_as_without_db() {
    // Origin: review — hunter's review of PR #177 (with OpenBoards refused, merge still ran with DB's rules); data in part invented: the recording of s5_runs_a_minute_apart_are_one_trip_each (Karlsruhe-Durlach → Marktplatz, 16 Dec 2026, queried 15 Dec), with Transitous's S5 85040 three minutes later at the Marktplatz than EFA's and running on two minutes to an invented stop, and every OpenBoards answer a 401, as DB answers an application not subscribed to it (review of PR #162). Invented because no recorded search builds other trips with DB refused than without DB: a copy with a stop of its own past the other copy's end, not anchored by it, loses nothing only by DB's rules. The point: with OpenBoards refused, the same trips as without DB.
    let (plan, recorded) = s5_running_on_with_openboards_refused();
    let built = timetables(
        include_str!("../testdata/efa/trips_durlach_marktplatz.json"),
        &plan,
        ("de-DELFI_de:08212:801", "Karlsruhe-Durlach"),
        ("de-DELFI_de:08212:1003", "Karlsruhe Marktplatz"),
        &recorded,
    )
    .await;
    let [(false, without), (true, refused)] = &built[..] else { panic!("without DB, then with") };
    assert_eq!(format!("{refused:?}"), format!("{without:?}"));
}

/// Trafikverket asked, but no board of its come: its station list has none of
/// a German search's stations, or can't be had. Every train comes from the
/// planners, so they merge as without Trafikverket, and with OpenBoards
/// refused too as without either.
#[tokio::test]
async fn with_no_board_of_trafikverkets_the_planners_trains_merge_as_without_it() {
    // Origin: review — hunter's finding on ca1126c (merge ran with the boards' rules whenever Trafikverket's key was set); data in part invented: as in with_openboards_refused_the_planners_trains_merge_as_without_db, with a stand-in Trafikverket knowing Göteborg C alone, or answering 404. The point: the same trips as without Trafikverket, DB asked or not.
    let (plan, recorded) = s5_running_on_with_openboards_refused();
    let world = testkit::TvWorld::new(vec![("G", "Göteborg C", "SE", 57.709, 11.974)], Vec::new());
    let elsewhere = testkit::serve_trafikverket(&world).await;
    let unavailable = testkit::serve(Router::new()).await;
    let client = |url: &str| crate::trafikverket::Trafikverket::new(url, "key", "umstieg-test").unwrap();
    let (elsewhere, unavailable) = (client(&elsewhere), client(&unavailable));
    let mut built = Vec::new();
    for tv in [None, Some(&elsewhere), Some(&unavailable)] {
        let trips = timetables_with(
            include_str!("../testdata/efa/trips_durlach_marktplatz.json"),
            &plan,
            ("de-DELFI_de:08212:801", "Karlsruhe-Durlach"),
            ("de-DELFI_de:08212:1003", "Karlsruhe Marktplatz"),
            &recorded,
            tv,
        )
        .await;
        built.push(trips);
    }
    let [neither, others @ ..] = &built[..] else { panic!("without Trafikverket first") };
    let (_, without) = &neither[0];
    for (stand_in, trips) in ["no station on the way", "no station list"].iter().zip(others) {
        for (db, trips) in trips {
            assert_eq!(trips.len(), without.len(), "{stand_in}, DB asked: {db}");
            assert_eq!(format!("{trips:?}"), format!("{without:?}"), "{stand_in}, DB asked: {db}");
        }
    }
}

/// The recording of `s5_runs_a_minute_apart_are_one_trip_each`: trams 1 and 2
/// (EFA's "Straßenbahn 1" and "2", Transitous's `Verkehrsbetriebe Karlsruhe
/// GmbH 1`) run from Durlach to the Marktplatz on the S5's and S4's tracks,
/// two minutes ahead of an S-Bahn (tram 2 leaves at 07:21, S4 85404 at 07:23).
/// Without a class they shared two times within two minutes with DB's board
/// trains, so with DB asked four of the five trams went into an S-Bahn: gone
/// as trams, and the S4 took tram 2's next two stops at 07:22 and 07:24,
/// one before it left Durlach.
#[tokio::test]
async fn trams_two_minutes_ahead_of_an_s_bahn_stay_trams_with_db() {
    // Origin: recorded — Karlsruhe-Durlach → Karlsruhe Marktplatz, 16 Dec 2026 from 07:12, EFA (vrn.de), Transitous, DB OpenBoards and Timetables, queried 15 Dec 2026; seen while re-recording it.
    let built = timetables(
        include_str!("../testdata/efa/trips_durlach_marktplatz.json"),
        include_str!("../testdata/motis/plan_durlach_marktplatz.json"),
        ("de-DELFI_de:08212:801", "Karlsruhe-Durlach"),
        ("de-DELFI_de:08212:1003", "Karlsruhe Marktplatz"),
        include_str!("../testdata/db/answers_durlach_marktplatz.json"),
    )
    .await;
    let trams = |trips: &[crate::timetable::Trip]| -> Vec<(String, Option<Timestamp>)> {
        let mut trams: Vec<_> = trips
            .iter()
            .filter(|t| t.class.is_none())
            .map(|t| (t.label.clone(), t.calls.first().and_then(|c| c.departure).map(|d| d.planned)))
            .collect();
        trams.sort_unstable();
        trams
    };
    let [(false, without), (true, with)] = &built[..] else { panic!("without DB, then with") };
    assert_eq!(trams(without).len(), 5);
    assert_eq!(trams(with), trams(without));
    // Each S-Bahn calls in time order.
    for t in with.iter().filter(|t| t.class.is_some()) {
        let times: Vec<_> =
            t.calls.iter().flat_map(|c| [c.arrival, c.departure]).flatten().map(|x| x.planned).collect();
        assert!(times.is_sorted(), "{}: {times:?}", t.label);
    }
}

/// Nürnberg Wacholderweg → Dianaplatz on 16 Dec 2026 from 07:45, asked on
/// 15 Dec 2026 of EFA (vrn.de, `XML_TRIP_REQUEST2`), Transitous
/// (`/api/v5/plan`, 30 minutes) and DB (the station lookups `build` makes;
/// buses get no boards). Two buses of VAG's line 58 leave Wacholderweg a
/// minute apart, at 07:47 to Dianaplatz and at 07:48 to Frankenstraße, and
/// pass the same six stops a minute apart. EFA calls both "Bus 58"
/// (class 5), Transitous's DELFI data "58" of agency "Bus Nürnberg", but the
/// 07:47 one is a `TRAM` there and the 07:48 one a `BUS`; its runs carry
/// numbers (2100006 and 2100072), EFA's none. A trip has no mode, so the
/// merge doesn't see this. Each copy matches both runs at every shared stop
/// within the minute allowed for trams and buses. With DB asked the two
/// counts tied and the lower index won, so each EFA run took the other's
/// Transitous copy and its number (hunter on #178); a tram's or bus's copy
/// now goes only into a run keeping its minute. A mode check would keep EFA's
/// bus apart from DELFI's "tram" and show the 07:47 run twice. Hunter's
/// finding 6497 (a tram and a bus whose labels share only the line, taken as
/// one) asked for such a check. The only tram–bus pairs sharing times in a
/// scan of Transitous around 54 tram cities (16 Dec 2026, 07:00–08:30) were
/// this one and Saarbrücken's SEV S1, which EFA calls "SEV S1", no line "1".
#[tokio::test]
async fn buses_of_a_line_a_minute_apart_one_a_tram_in_delfi_are_one_trip_each() {
    // Origin: recorded — Nürnberg Wacholderweg → Dianaplatz, 16 Dec 2026 from 07:45, EFA (vrn.de), Transitous and DB station lookups, queried 15 Dec 2026; probing hunter finding 6497.
    let efa = include_str!("../testdata/efa/trips_wacholderweg_dianaplatz.json");
    assert_eq!(
        line_58_runs(efa).await,
        line_58_six(),
        "(DB asked, trips' first departures, last arrivals and numbers)"
    );
}

/// The recording of `buses_of_a_line_a_minute_apart_one_a_tram_in_delfi_are_one_trip_each`
/// without EFA's 07:47 journey, as EFA's window or its pruning may leave one
/// run out. Transitous's copy of it (2100006) shared five times within the
/// minute with EFA's 07:48 run and went into it, with DB asked; Transitous's
/// own 07:48 copy then stood alone, and the 07:47 run was gone.
#[tokio::test]
async fn a_bus_copy_without_its_run_in_efa_stays_out_of_the_next_run_a_minute_off() {
    // Origin: review — hunter on #178; data invented: the Wacholderweg recording of 15 Dec 2026 without EFA's 07:47 journey (tripCode 48), since no recorded search lacks one run of the pair; it shows a copy a minute off its EFA twin's neighbour stays its own run.
    let mut efa: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/efa/trips_wacholderweg_dianaplatz.json")).unwrap();
    let journeys = efa["journeys"].as_array_mut().unwrap();
    let before = journeys.len();
    journeys
        .retain(|j| !j["legs"].as_array().unwrap().iter().any(|l| l["transportation"]["properties"]["tripCode"] == 48));
    assert_eq!(journeys.len(), before - 1, "EFA's 07:47 journey dropped");
    assert_eq!(
        line_58_runs(&efa.to_string()).await,
        line_58_six(),
        "(DB asked, trips' first departures, last arrivals and numbers)"
    );
}

/// Run (first departure, last arrival, numbers), sorted.
type Run = (Option<Timestamp>, Option<Timestamp>, Vec<u32>);

/// The line 58 runs built from EFA's journeys `efa` and the Wacholderweg
/// recording's plan and DB answers, without and with DB asked.
async fn line_58_runs(efa: &str) -> Vec<(bool, Vec<Run>)> {
    let built = timetables(
        efa,
        include_str!("../testdata/motis/plan_wacholderweg_dianaplatz.json"),
        ("de-DELFI_de:09564:1772:13:1", "Nürnberg Wacholderweg"),
        ("de-DELFI_de:09564:539:2:3", "Nürnberg Dianaplatz"),
        include_str!("../testdata/db/answers_wacholderweg_dianaplatz.json"),
    )
    .await;
    built
        .iter()
        .map(|(db, trips)| {
            let mut runs: Vec<Run> = trips
                .iter()
                .map(|t| {
                    let leaves = t.calls.first().and_then(|c| c.departure).map(|d| d.planned);
                    (leaves, t.calls.last().and_then(|c| c.arrival).map(|a| a.planned), t.numbers.clone())
                })
                .collect();
            runs.sort_unstable();
            (*db, runs)
        })
        .collect()
}

/// The six line 58 runs of the Wacholderweg recording, each one trip with
/// its own Transitous number, without and with DB asked.
fn line_58_six() -> Vec<(bool, Vec<Run>)> {
    let at = |t: &str| Some(format!("2026-12-16T{t}:00Z").parse::<Timestamp>().unwrap());
    // In UTC. The 07:28 CET run is EFA's alone: Transitous's half hour starts at 07:45 CET.
    // Wacholderweg and Akeleiweg, 270 m apart, are one station, boarded up to
    // Akeleiweg's minute after Wacholderweg's (`leg_calls`).
    let six: Vec<Run> = [
        ("06:29", "06:34", None),
        ("06:48", "06:53", Some(2_100_006)),
        ("06:49", "06:54", Some(2_100_072)),
        ("07:09", "07:14", Some(2_100_073)),
        ("07:29", "07:34", Some(2_100_074)),
        ("07:46", "07:51", Some(2_100_026)),
    ]
    .into_iter()
    .map(|(leaves, arrives, number)| (at(leaves), at(arrives), number.into_iter().collect()))
    .collect();
    vec![(false, six.clone()), (true, six)]
}

/// EFA's journeys `efa` and Transitous's `plan` from `from` to `to` (stop id,
/// name) through `timetable::build`: the trips without DB, and with DB asked.
/// DB answers as `recorded`: a JSON object from request (`recorded_key`) to
/// `{"status", "body"}`, "/ob/*" for every OpenBoards request it lacks; what
/// it lacks is 404.
async fn timetables(
    efa: &str,
    plan: &str,
    from: (&str, &str),
    to: (&str, &str),
    recorded: &str,
) -> Vec<(bool, Vec<crate::timetable::Trip>)> {
    timetables_with(efa, plan, from, to, recorded, None).await
}

/// `timetables`, with Trafikverket's boards asked too if `tv` is given.
async fn timetables_with(
    efa: &str,
    plan: &str,
    from: (&str, &str),
    to: (&str, &str),
    recorded: &str,
    tv: Option<&crate::trafikverket::Trafikverket>,
) -> Vec<(bool, Vec<crate::timetable::Trip>)> {
    let mut all = itineraries(efa);
    let plan: serde_json::Value = serde_json::from_str(plan).unwrap();
    // As the Transitous client parses them, identified as Transitous's.
    let mut answers: Vec<Itinerary> = serde_json::from_value(plan["itineraries"].clone()).unwrap();
    answers.iter_mut().flat_map(|i| &mut i.legs).for_each(crate::motis::identify);
    all.extend(answers);
    let end = |(id, name): (&str, &str)| Stop { id: id.to_owned(), name: name.to_owned(), position: None };
    let (from, to) = (end(from), end(to));
    let recorded: HashMap<String, serde_json::Value> = serde_json::from_str(recorded).unwrap();
    let recorded = Arc::new(recorded);
    let answer = move |request: axum::extract::Request| {
        let recorded = Arc::clone(&recorded);
        async move {
            let uri = request.uri().clone();
            let path = uri.path_and_query().map_or_else(|| uri.path().to_owned(), ToString::to_string);
            let body = axum::body::to_bytes(request.into_body(), usize::MAX).await.unwrap();
            let key = recorded_key(&path, &body);
            let every = key.starts_with("/ob/").then(|| recorded.get("/ob/*")).flatten();
            recorded.get(&key).or(every).map_or((StatusCode::NOT_FOUND, String::new()), |a| {
                let status = a["status"].as_u64().and_then(|s| u16::try_from(s).ok()).unwrap();
                (StatusCode::from_u16(status).unwrap(), a["body"].as_str().unwrap().to_owned())
            })
        }
    };
    let base = testkit::serve(Router::new().fallback(answer)).await;
    let motis = crate::motis::Motis::new(&base, "umstieg-test").unwrap();
    // The planners' precedence as a search has it: EFA's copies ahead of Transitous's.
    let efa = Efa::new(&base, "umstieg-test").unwrap();
    let precedence = crate::plan::Planners::new(&motis).ahead(Some(&efa)).precedence();
    let credentials = db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() };
    let db = db::Db::new(&base, credentials, "umstieg-test").unwrap();
    let mut built = Vec::new();
    for db in [None, Some(&db)] {
        let tv_boards = tv.map(|tv| crate::trafikverket::Boarding::new(tv, motis.sketch().clone()));
        let trips = crate::timetable::build(
            &motis,
            crate::timetable::Boarders::default().then(tv_boards.as_ref()).then(db),
            &all,
            &precedence,
            &from,
            &to,
            false,
        )
        .await
        .unwrap()
        .timetable
        .trips;
        built.push((db.is_some(), trips));
    }
    built
}

/// A recorded DB request's key: Timetables' path and query without
/// "/timetables/v1" ("/station/Durlach"); an OpenBoards board as "/ob/" and its
/// path, then the window asked ("/ob/departures 2026-12-16T07:00:00+01:00
/// 2026-12-16T08:00:00+01:00").
fn recorded_key(path: &str, body: &[u8]) -> String {
    if let Some(board) = path.strip_prefix("/open-boards/v1/") {
        let request: serde_json::Value = serde_json::from_slice(body).unwrap();
        let window = &request["timeWindow"];
        return format!(
            "/ob/{board} {} {}",
            window["timeStart"].as_str().unwrap(),
            window["timeEnd"].as_str().unwrap()
        );
    }
    path.strip_prefix("/timetables/v1").unwrap_or(path).to_owned()
}

/// A journey of `legs`, each (class, departure, arrival, extra leg fields).
fn journey(legs: &[(i64, Option<&str>, Option<&str>, serde_json::Value)]) -> String {
    let legs: Vec<serde_json::Value> = legs
        .iter()
        .enumerate()
        .map(|(i, (class, departure, arrival, extra))| {
            let mut leg = json!({
                "duration": 600,
                "origin": { "name": format!("S{i}"), "departureTimePlanned": departure },
                "destination": { "name": format!("S{}", i + 1), "arrivalTimePlanned": arrival },
                "transportation": { "id": "line", "number": "RE1", "product": { "class": class }, "properties": { "tripCode": 7 } },
            });
            for (key, value) in extra.as_object().unwrap() {
                leg[key] = value.clone();
            }
            leg
        })
        .collect();
    json!({ "journeys": [{ "legs": legs }] }).to_string()
}

// Origin: feature — walks without times follow the previous leg, aac781a; data invented
#[test]
fn walks_without_times_follow_the_previous_leg() {
    let text = journey(&[
        (0, Some("2026-10-24T08:00:00Z"), Some("2026-10-24T08:30:00Z"), json!({})),
        (100, None, None, json!({ "duration": 420 })),
        (0, Some("2026-10-24T08:45:00Z"), Some("2026-10-24T09:00:00Z"), json!({})),
        (99, None, None, json!({ "duration": 120 })),
    ]);
    let legs = &itineraries(&text)[0].legs;
    assert_eq!(legs.len(), 4);
    assert_eq!((legs[1].start_time, legs[1].end_time), (at("08:30"), at("08:37")));
    assert_eq!((legs[3].start_time, legs[3].end_time), (at("09:00"), at("09:02")));
    assert!(legs[1].trip_id.is_none() && legs[3].trip_id.is_none());
}

// Origin: feature — journeys without usable transit are dropped, aac781a; data invented
#[test]
fn journeys_without_usable_transit_are_dropped() {
    let cases = [
        ("walks only", journey(&[(99, Some("2026-10-24T08:00:00Z"), None, json!({}))])),
        ("no departure time", journey(&[(0, None, Some("2026-10-24T08:30:00Z"), json!({}))])),
        ("no arrival time", journey(&[(0, Some("2026-10-24T08:00:00Z"), None, json!({}))])),
        ("no legs", json!({ "journeys": [{}] }).to_string()),
    ];
    for (what, text) in cases {
        assert!(itineraries(&text).is_empty(), "{what}");
    }
}

// Origin: bug — rides without line id or trip code shared the ids "?" and 0, so different runs became one train, and legs without product class became walks, 421772c (hunter finding); data invented
#[test]
fn journeys_with_a_leg_that_cannot_be_identified_are_dropped() {
    let answer = |transportations: &[serde_json::Value]| {
        let journeys: Vec<serde_json::Value> = transportations
            .iter()
            .zip(8..)
            .map(|(transportation, hour)| {
                let text = journey(&[
                    (0, Some("2026-10-24T06:00:00Z"), Some("2026-10-24T06:30:00Z"), json!({})),
                    (
                        4,
                        Some(&format!("2026-10-24T{hour:02}:00:00Z")),
                        Some(&format!("2026-10-24T{hour:02}:30:00Z")),
                        json!({ "transportation": transportation }),
                    ),
                ]);
                serde_json::from_str::<serde_json::Value>(&text).unwrap()["journeys"][0].take()
            })
            .collect();
        itineraries(&json!({ "journeys": journeys }).to_string())
    };
    let tram = json!({ "class": 4 });
    let run = |code: i64| json!({ "id": "tram", "product": tram, "properties": { "tripCode": code } });
    let cases = [
        ("no trip code", json!({ "id": "tram", "product": tram, "properties": {} })),
        ("trip code 0, EFA's for no run", run(0)),
        ("no properties", json!({ "id": "tram", "product": tram })),
        ("no line id", json!({ "product": tram, "properties": { "tripCode": 7 } })),
        ("no product class", json!({ "id": "tram", "product": {}, "properties": { "tripCode": 7 } })),
        ("no product", json!({ "id": "tram", "properties": { "tripCode": 7 } })),
        ("no transportation", json!(null)),
    ];
    for (what, unidentified) in cases {
        // Two runs of the line, and one EFA identifies, which stays.
        let found = answer(&[unidentified.clone(), unidentified, run(9)]);
        let ids: Vec<_> = found.iter().map(|i| i.legs[1].trip_id.as_deref()).collect();
        assert_eq!(ids, [Some("efa:tram:9:20261024")], "{what}");
    }
}

// Origin: bug — staying aboard (class 97, without line id) was a bus "efa:?:0", one for all such stays of a day, 421772c (hunter finding); data real: bus 17 in Freiburg, 17 Dec 2026, VRN EFA, cut to the fields read
#[test]
fn staying_aboard_while_the_run_changes_is_no_ride() {
    let bus = |code: i64| json!({ "id": "frb:10017:I:R:j27", "number": "17", "product": { "class": 5 }, "properties": { "tripCode": code } });
    let text = journey(&[
        (5, Some("2026-12-17T04:05:00Z"), Some("2026-12-17T04:13:30Z"), json!({ "transportation": bus(3) })),
        (
            97,
            Some("2026-12-17T04:13:30Z"),
            Some("2026-12-17T04:16:00Z"),
            json!({
                "duration": 150,
                "transportation": { "product": { "class": 97, "name": "nicht umsteigen" }, "properties": { "tripCode": 0 } },
            }),
        ),
        (5, Some("2026-12-17T04:16:00Z"), Some("2026-12-17T04:17:00Z"), json!({ "transportation": bus(20) })),
    ]);
    let legs = &itineraries(&text)[0].legs;
    let ids: Vec<_> = legs.iter().map(|l| l.trip_id.as_deref()).collect();
    assert_eq!(ids, [Some("efa:frb:10017:I:R:j27:3:20261217"), None, Some("efa:frb:10017:I:R:j27:20:20261217")]);
    assert_eq!((legs[1].start_time, legs[1].end_time), (legs[0].end_time, legs[2].start_time));
}

// Origin: feature — no panic paths: overlong walks drop the journey, e51b80d; data invented
#[test]
fn walks_too_long_for_any_date_drop_the_journey() {
    for duration in [i64::MAX, 1_000_000_000_000_000] {
        let text = journey(&[
            (0, Some("2026-10-24T08:00:00Z"), Some("2026-10-24T08:30:00Z"), json!({})),
            (100, None, None, json!({ "duration": duration })),
        ]);
        assert!(itineraries(&text).is_empty(), "{duration} s");
    }
}

// Origin: feature — runs told apart by their scheduled day in Germany, aac781a; data invented
#[test]
fn runs_are_told_apart_by_scheduled_day_in_germany() {
    let at_time = |planned: &str, estimated: &str| {
        let text = journey(&[(
            0,
            Some(planned),
            Some("2026-10-25T03:00:00Z"),
            json!({ "origin": { "name": "A", "departureTimePlanned": planned, "departureTimeEstimated": estimated } }),
        )]);
        itineraries(&text)[0].legs[0].trip_id.clone().unwrap()
    };
    // 23:55 in Germany, ten minutes late: still the run of the 24th.
    assert_eq!(at_time("2026-10-24T21:55:00Z", "2026-10-24T22:05:00Z"), "efa:line:7:20261024");
    // 00:05 in Germany is the next day although UTC still says the 24th.
    assert_eq!(at_time("2026-10-24T22:05:00Z", "2026-10-24T22:05:00Z"), "efa:line:7:20261025");
}

// Origin: bug — VRN files ICE 273 under class "Zug" with a bare number, 08a75d8; data invented (ICE 273 observed in VRN EFA, the other cases hand-made)
#[test]
fn trains_are_labelled_with_the_category_in_their_name() {
    // (product class, name, number) → (label, DB class).
    let cases = [
        // VRN files ICEs under the generic class "Zug".
        (0, Some("ICE 273 InterCityExpress"), "273", "ICE 273", Some(ProductClass::LongDistance)),
        (0, Some("NJ 40420 nightjet"), "40420", "NJ 40420", Some(ProductClass::LongDistance)),
        (15, Some("IC 2023 InterCity"), "2023", "IC 2023", Some(ProductClass::LongDistance)),
        (0, Some("Zug 4711"), "4711", "Zug 4711", Some(ProductClass::Regional)),
        // The number is the line: kept as it is.
        (13, Some("R-Bahn RE2"), "RE2", "RE2", Some(ProductClass::Regional)),
        (0, Some("ICE InterCityExpress"), "273", "273", Some(ProductClass::Regional)),
        (0, None, "273", "273", Some(ProductClass::Regional)),
    ];
    for (class, name, number, label, db_class) in cases {
        let text = journey(&[(
            class,
            Some("2026-10-25T05:15:00Z"),
            Some("2026-10-25T07:00:00Z"),
            json!({ "transportation": {
                "id": "line", "name": name, "number": number,
                "product": { "class": class }, "properties": { "tripCode": 7 },
            } }),
        )]);
        let leg = &itineraries(&text)[0].legs[0];
        assert_eq!((leg.label(), leg.class()), (label.to_owned(), db_class), "{name:?}");
    }
}

// Origin: feature — unusable coordinates are dropped, aac781a (platforms dropped e5a0505, PR #140); data invented
#[test]
fn places_drop_unusable_coordinates() {
    let text = journey(&[(
        0,
        Some("2026-10-24T08:00:00Z"),
        Some("2026-10-24T08:30:00Z"),
        json!({
            "origin": { "name": "A", "departureTimePlanned": "2026-10-24T08:00:00Z", "coord": [1.0, 2.0, 3.0] },
        }),
    )]);
    let leg = &itineraries(&text)[0].legs[0];
    assert_eq!((leg.from.lat, leg.from.lon), (None, None));
    assert!(leg.is_transit());
}

// Origin: recorded — VRN EFA trip answers for 24 Oct 2026 (queried 25 Oct
// 2026), cut to the fields read: ICE 616 northwards may not be boarded at
// Hamburg-Harburg, RE70 11216 northwards not left at Hamburg Dammtor
// (`callType` `NOBOARDING`, `NOALIGHTING`).
#[test]
fn stops_say_where_passengers_may_not_board_or_alight() {
    let stop = |name: &str, arrival: Option<&str>, departure: Option<&str>, call_type: &[&str]| {
        json!({
            "name": name,
            "arrivalTimePlanned": arrival,
            "departureTimePlanned": departure,
            "properties": { "callType": call_type },
        })
    };
    let ride = |stops: [serde_json::Value; 3]| {
        let (from, to) = (stops[0]["departureTimePlanned"].as_str(), stops[2]["arrivalTimePlanned"].as_str());
        let text = journey(&[(0, from, to, json!({ "stopSequence": stops }))]);
        let access = itineraries(&text)[0].legs[0].intermediate_stops[0].access();
        (access.may_board(), access.may_alight())
    };
    let ice_616 = ride([
        stop("Bremen Hbf", Some("2026-10-24T09:14:00Z"), Some("2026-10-24T09:17:00Z"), &[]),
        stop("Hamburg-Harburg", Some("2026-10-24T10:02:00Z"), Some("2026-10-24T10:04:00Z"), &["NOBOARDING"]),
        stop("Hamburg Hbf", Some("2026-10-24T10:15:00Z"), None, &["NOBOARDING"]),
    ]);
    let re_70 = ride([
        stop("Hamburg Hbf", None, Some("2026-10-24T10:08:00Z"), &[]),
        stop("Hamburg Dammtor", Some("2026-10-24T10:11:00Z"), Some("2026-10-24T10:11:00Z"), &["NOALIGHTING"]),
        stop("Elmshorn", Some("2026-10-24T10:37:00Z"), Some("2026-10-24T10:38:00Z"), &[]),
    ]);
    assert_eq!((ice_616, re_70), ((false, true), (true, false)));
}

// ---- client ----

#[derive(Default)]
struct Fake {
    answers: Mutex<Vec<(StatusCode, String)>>,
    log: Mutex<Vec<HashMap<String, String>>>,
}

async fn answer(State(fake): State<Arc<Fake>>, Query(query): Query<HashMap<String, String>>) -> (StatusCode, String) {
    fake.log.lock().unwrap().push(query);
    let mut answers = fake.answers.lock().unwrap();
    if answers.len() > 1 { answers.remove(0) } else { answers[0].clone() }
}

async fn client(answers: &[(u16, &str)]) -> (Efa, Arc<Fake>) {
    let fake = Arc::new(Fake {
        answers: Mutex::new(answers.iter().map(|&(s, b)| (StatusCode::from_u16(s).unwrap(), b.to_owned())).collect()),
        log: Mutex::default(),
    });
    let router = Router::new().route("/vrn/XML_TRIP_REQUEST2", axum::routing::get(answer)).with_state(fake.clone());
    let base = testkit::serve(router).await;
    (Efa::new(&format!("{base}/vrn/"), "umstieg-test").unwrap(), fake)
}

// Origin: feature — trips asked in German local time and cached, aac781a; data real (testdata/efa/trips_bad_duerkheim.json)
#[tokio::test]
async fn trips_are_asked_in_german_local_time_and_cached() {
    let (efa, fake) = client(&[(200, TRIPS)]).await;
    let trips = efa.trips("de:07332:116", "de:08222:2417", at("22:30")).await.unwrap();
    assert_eq!(trips.len(), 4);
    let query = fake.log.lock().unwrap()[0].clone();
    let expected = [
        ("name_origin", "de:07332:116"),
        ("name_destination", "de:08222:2417"),
        ("itdDate", "20261025"),
        ("itdTime", "0030"),
        ("itdTripDateTimeDepArr", "dep"),
        ("outputFormat", "rapidJSON"),
    ];
    for (key, value) in expected {
        assert_eq!(query.get(key).map(String::as_str), Some(value), "{key}");
    }

    assert_eq!(efa.trips("de:07332:116", "de:08222:2417", at("22:30")).await.unwrap().len(), 4);
    assert_eq!(fake.log.lock().unwrap().len(), 1, "the same question is answered from the cache");
    efa.trips("de:07332:116", "de:08222:2417", at("06:00")).await.unwrap();
    let log = fake.log.lock().unwrap().clone();
    assert_eq!((log.len(), log[1]["itdDate"].as_str(), log[1]["itdTime"].as_str()), (2, "20261024", "0800"));
    assert_eq!(efa.request_count(), 2);
}

// Origin: bug — EFA was asked nothing for Mannheim Hbf → Heidelberg Hbf on 2 Jan 2027, as Transitous gave both the Austrian feed's ids; ids real (Transitous, 2 Jan 2027; København's from the recorded answers), EFA's answer that of Bad Dürkheim → Mannheim (testdata/efa/trips_bad_duerkheim.json), only to have one
#[tokio::test]
async fn german_stops_are_asked_about_whichever_feed_their_id_is_of() {
    let stop = |id: &str| Stop { id: id.to_owned(), name: String::new(), position: None };
    let mannheim = stop("at-Railway-Current-Reference-Data-2026_de:08222:2417:4:2");
    let heidelberg = stop("at-Railway-Current-Reference-Data-2026_de:08221:1160:1:1");
    let duerkheim = stop("de-DELFI_de:07332:116");
    let copenhagen = stop("dk-rejseplanen_000008600626");
    let hour = SignedDuration::from_hours(1);
    for (from, to, asked) in [
        (&mannheim, &heidelberg, ("de:08222:2417", "de:08221:1160")),
        (&duerkheim, &mannheim, ("de:07332:116", "de:08222:2417")),
    ] {
        let (efa, fake) = client(&[(200, TRIPS)]).await;
        let answer = efa.plan(from, to, at("22:30"), hour, None).unwrap().await;
        assert_eq!((answer.found.unwrap().len(), answer.notes), (4, Vec::new()));
        let log = fake.log.lock().unwrap().clone();
        assert_eq!(
            (log.len(), log[0]["name_origin"].as_str(), log[0]["name_destination"].as_str()),
            (1, asked.0, asked.1)
        );
    }
    let (efa, _) = client(&[(200, TRIPS)]).await;
    assert!(efa.plan(&mannheim, &copenhagen, at("22:30"), hour, None).is_none());
    assert!(efa.plan(&copenhagen, &mannheim, at("22:30"), hour, None).is_none());
}

// Origin: feature — failures are retried then reported, aac781a; data invented
#[tokio::test]
async fn failures_are_retried_then_reported() {
    let (efa, fake) = client(&[(500, "busy"), (503, "busy"), (200, r#"{"version":"10","systemMessages":[]}"#)]).await;
    assert!(efa.trips("a", "b", at("08:00")).await.unwrap().is_empty(), "no journeys is no error");
    assert_eq!(fake.log.lock().unwrap().len(), 3);

    let (efa, fake) = client(&[(500, "busy")]).await;
    let error = efa.trips("a", "b", at("08:00")).await.unwrap_err();
    assert!(format!("{error:#}").contains("500"), "{error:#}");
    assert_eq!(fake.log.lock().unwrap().len(), ATTEMPTS as usize);

    let (efa, _) = client(&[(200, "<html>maintenance</html>")]).await;
    let error = efa.trips("a", "b", at("08:00")).await.unwrap_err();
    assert!(format!("{error:#}").contains("decoding"), "{error:#}");
}

// Origin: feature — progress sketch draws EFA trains, d6caa8b (PR #115); data real (testdata/efa/trips_bad_duerkheim.json)
#[tokio::test]
async fn trips_draw_their_trains() {
    let (efa, _) = client(&[(200, TRIPS)]).await;
    let (sketch, drawn) = testkit::recording();
    let efa = efa.sketching(sketch);
    let trips = efa.trips("de:07332:116", "de:08222:2417", at("22:30")).await.unwrap();
    let trains = sketch::itineraries(&trips);
    let transit = trips.iter().flat_map(|i| &i.legs).filter(|l| l.is_transit()).count();
    assert_eq!((trains.len(), transit > 0), (transit, true), "one train per transit leg");
    assert_eq!(testkit::taken(&drawn), trains);
}
