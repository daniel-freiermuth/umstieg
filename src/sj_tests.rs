use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use jiff::SignedDuration;
use jiff::civil::date;

use super::*;
use crate::plan::Stop;
use crate::testkit;

const DEPARTURES: &str = include_str!("../testdata/sj/departures.json");

/// 2026-10-30 at "HH:MM" Swedish (winter) time.
fn swedish(hhmm: &str) -> Timestamp {
    format!("2026-10-30T{hhmm}:00+01:00").parse().unwrap()
}

fn fixture() -> Vec<Departure> {
    let answer: Answer = serde_json::from_str(DEPARTURES).unwrap();
    answer.travels.into_iter().flat_map(|t| t.departures).collect()
}

fn station(name: &str, position: (f64, f64)) -> trafikverket::Station {
    trafikverket::Station {
        signature: name.to_owned(),
        name: name.to_owned(),
        country: "SE".to_owned(),
        position: Some(position),
    }
}

/// Per leg: mode, label, train number, from → to stop ids, times.
fn legs(itinerary: &Itinerary) -> Vec<String> {
    itinerary
        .legs
        .iter()
        .map(|l| {
            let id = |p: &Place| p.stop_id.clone().unwrap_or_default().replace("se-Trafiklab_", "");
            let local = |t: Timestamp| zone::stockholm().to_datetime(t).strftime("%H:%M").to_string();
            format!(
                "{} {} #{} {}→{} {}–{}",
                l.mode.as_str(),
                if l.is_transit() { l.label() } else { "-".to_owned() },
                l.train_number().map(|n| n.to_string()).unwrap_or_default(),
                id(&l.from),
                id(&l.to),
                local(l.start_time),
                local(l.end_time)
            )
        })
        .collect()
}

// Origin: recorded — Göteborg C → Bad Dürkheim, 21 Dec 2026 06:00 (searched 6 Dec 2026): SJ refused the search with 422 for "740001585", made of Rejseplanen's Hyllie St. Transitous (6 Dec): Rejseplanen's 7401585 Hyllie St. and 7401586 Triangeln St. are Trafiklab's 740001586 Malmö Hyllie station and 740001587 Malmö Triangeln station, at the same places; its 7415362 Kalmar S St. would be Trafiklab's 740015362, the bus stop Överhörnäs.
#[test]
fn rejseplanens_own_numbers_are_not_taken_for_uic_codes() {
    let cases = [
        ("dk-rejseplanen_000007401585", Some("740001586")),
        ("dk-rejseplanen_000007401586", Some("740001587")),
        ("dk-rejseplanen_000007415362", None),
        // Landskrona, as for most: the same number.
        ("dk-rejseplanen_000007401554", Some("740001554")),
    ];
    for (id, expected) in cases {
        assert_eq!(uic(id).as_deref(), expected, "{id}");
    }
}

// Origin: feature — SJ source, 776d177; data invented
#[test]
fn uic_codes_from_transitous_stop_ids() {
    let cases = [
        ("se-Trafiklab_740000073", Some("740000073")),
        ("se-Trafiklab_740001537", Some("740001537")),
        ("dk-rejseplanen_000007400073", Some("740000073")),
        ("dk-rejseplanen_000008600626", None),
        ("se-Trafiklab_9022050000001", None),
        ("se-Trafiklab_74000007x", None),
        ("se-Trafiklab_640000073", None),
        ("no-Entur_NSR:Quay:623", None),
        ("de-DELFI_de:08222:2417", None),
        ("dk-rejseplanen_0000074000", None),
    ];
    for (id, expected) in cases {
        assert_eq!(uic(id).as_deref(), expected, "{id}");
    }
}

// Origin: recorded — Göteborg C departures 30 Oct 2026, SJ (testdata/sj/departures.json); test added 776d177
#[test]
fn connections_leaving_in_the_span_become_itineraries() {
    let stations = [station("Emmaboda", (56.63, 15.535)), station("Göteborg C", (57.709, 11.974))];
    let found = itineraries_of(&fixture(), swedish("06:00"), swedish("07:00"), &stations);
    let got: Vec<Vec<String>> = found.iter().map(legs).collect();
    assert_eq!(
        got,
        [
            vec![
                "REGIONAL_RAIL SJ Regional 319 #319 740000002→740000096 06:04–09:27",
                "REGIONAL_RAIL Krösatågen Öst 8625 #8625 740000096→740001537 09:34–10:12",
                "REGIONAL_RAIL Öresundståg 1077 #1077 740001537→740000073 10:51–11:36",
            ],
            vec![
                // From Göteborg Central to the bus terminal, then the bus.
                "WALK - # 740000002→740020483 06:55–07:00",
                "COACH Vy Bus4You 654 # 740020483→740072050 07:00–10:25",
                // Malmö C Norra Vallgatan to Malmö Central: the change (an hour), walked in 10 minutes.
                "WALK - # 740072050→740000003 10:25–10:35",
                "REGIONAL_RAIL Öresundståg 1052 #1052 740000003→740000073 11:27–13:21",
            ],
        ]
    );
    let sj = &found[0].legs[0];
    assert_eq!((sj.from.lat, sj.from.lon), (Some(57.709), Some(11.974)), "Trafikverket's position by name");
    assert_eq!((sj.to.lat, sj.to.lon), (Some(56.63), Some(15.535)));
    assert_eq!(found[0].legs[2].to.lat, None, "Karlshamn isn't in this station list");
    assert_eq!((sj.from.tz.as_deref(), sj.agency_name.as_deref()), (Some("Europe/Stockholm"), Some("SJ")));
    assert_eq!(sj.trip_id.as_deref().map(|t| t.starts_with("sj:")), Some(true));
    assert_ne!(sj.trip_id, found[0].legs[1].trip_id);
    assert_eq!(
        (sj.from.scheduled_departure, sj.to.scheduled_arrival),
        (Some(swedish("06:04")), Some(swedish("09:27")))
    );
}

// Origin: recorded — Göteborg C departures 30 Oct 2026, SJ (testdata/sj/departures.json); test added 776d177
#[test]
fn replacement_buses_trams_and_night_connections() {
    let all = itineraries_of(&fixture(), swedish("00:00"), swedish("23:59"), &[]);
    let modes: Vec<Vec<&str>> = all.iter().map(|i| i.legs.iter().map(|l| l.mode.as_str()).collect()).collect();
    assert_eq!(
        modes,
        [
            vec!["REGIONAL_RAIL", "BUS", "REGIONAL_RAIL", "REGIONAL_RAIL"],
            vec!["REGIONAL_RAIL", "REGIONAL_RAIL", "REGIONAL_RAIL"],
            vec!["WALK", "COACH", "WALK", "REGIONAL_RAIL"],
            vec!["WALK", "TRAM", "BUS", "COACH", "WALK", "REGIONAL_RAIL"],
        ]
    );
    // A bus's number is its line, not a train number to merge on.
    let bus = &all[0].legs[1];
    assert_eq!((bus.label(), bus.train_number()), ("Öresundståg 6804".to_owned(), None));
}

/// From Lund C towards Göteborg C, SJ's best answer a train to Malmö C,
/// eight minutes to Norra Vallgatan, and Vy's bus to Nils Ericsonterminalen.
fn towards_goteborg() -> Departure {
    let station = |code: &str, name: &str| serde_json::json!({ "uicStationCode": code, "name": name });
    let leg = |from: &serde_json::Value, to: &serde_json::Value, times: (&str, &str), method: &str, name: &str| {
        serde_json::json!({
            "origin": from,
            "destination": to,
            "departureDateTime": format!("2026-10-30T{}:00+01:00", times.0),
            "arrivalDateTime": format!("2026-10-30T{}:00+01:00", times.1),
            "serviceName": name,
            "serviceIdentifier": format!("{name}|{}", times.0),
            "transportMethod": method,
        })
    };
    let (lund, malmo) = (station("740000120", "Lund C"), station("740000003", "Malmö C"));
    let vallgatan = station("740072050", "Malmö C Norra Vallgatan");
    let terminal = station("740020483", "Göteborg Nils Ericsonterminalen");
    let goteborg = station("740000002", "Göteborg C");
    serde_json::from_value(serde_json::json!({
        "origin": lund,
        "destination": goteborg,
        "legs": [
            leg(&lund, &malmo, ("06:00", "06:12"), "TRAIN", "1063"),
            leg(&vallgatan, &terminal, ("06:20", "09:35"), "EXPRESSBUS", "654"),
        ],
    }))
    .unwrap()
}

// Origin: feature — SJ connection ending next to the destination walks there, a9053f6 (PR #72, Flourish finding 6305); data invented (real names, hand-made times)
#[test]
fn a_connection_ending_next_to_the_destination_walks_there() {
    let stations = [station("Göteborg C", (57.709, 11.974))];
    let found = itineraries_of(&[towards_goteborg()], swedish("06:00"), swedish("06:00"), &stations);
    let got: Vec<Vec<String>> = found.iter().map(legs).collect();
    assert_eq!(
        got,
        [vec![
            "REGIONAL_RAIL 1063 #1063 740000120→740000003 06:00–06:12",
            // Eight minutes to change, under MAX_WALK: walked whole.
            "WALK - # 740000003→740072050 06:12–06:20",
            "COACH 654 # 740072050→740020483 06:20–09:35",
            // From the bus terminal to the station asked about: END_WALK.
            "WALK - # 740020483→740000002 09:35–09:40",
        ]]
    );
    let walk = &found[0].legs[3].to;
    assert_eq!((walk.name.as_str(), walk.lat, walk.lon), ("Göteborg C", Some(57.709), Some(11.974)));
}

// Origin: bug — legs without serviceIdentifier got a trip id of service name and date, so different runs of a tram line would become one, 776d177 (hunter finding); data invented: no recorded leg lacks it
#[test]
fn connections_with_a_leg_sj_does_not_identify_are_dropped() {
    let connection = |start: &str, end: &str, identifier: Option<&str>| -> Departure {
        let stop = |code: &str, name: &str| serde_json::json!({ "uicStationCode": code, "name": name });
        let (lund, goteborg) = (stop("740000120", "Lund C"), stop("740000002", "Göteborg C"));
        let angered = stop("740025606", "Angered centrum");
        serde_json::from_value(serde_json::json!({
            "origin": lund,
            "destination": angered,
            "legs": [
                {
                    "origin": lund,
                    "destination": goteborg,
                    "departureDateTime": swedish("06:00"),
                    "arrivalDateTime": swedish("08:30"),
                    "serviceName": "1052",
                    "serviceIdentifier": "train",
                    "transportMethod": "TRAIN",
                },
                {
                    "origin": goteborg,
                    "destination": angered,
                    "departureDateTime": swedish(start),
                    "arrivalDateTime": swedish(end),
                    "serviceName": "8",
                    "serviceIdentifier": identifier,
                    "serviceScheduleDate": "2026-10-30",
                    "transportMethod": "TRAM",
                },
            ],
        }))
        .unwrap()
    };
    // Two runs of tram 8, and one SJ identifies, which stays.
    let departures = [
        connection("08:40", "09:05", None),
        connection("08:50", "09:15", None),
        connection("09:00", "09:25", Some("tram")),
    ];
    let found = itineraries_of(&departures, swedish("06:00"), swedish("06:00"), &[]);
    let ids: Vec<Vec<_>> = found.iter().map(|i| i.legs.iter().map(|l| l.trip_id.as_deref()).collect()).collect();
    assert_eq!(ids, [[Some("sj:train"), Some("sj:tram")]]);
}

// Origin: feature — SJ source, 776d177; data invented
#[test]
fn dates_cover_the_span_in_swedish_time() {
    let day = |d: i8| date(2026, 10, d);
    assert_eq!(dates(swedish("06:00"), swedish("08:00")), [day(30)]);
    // 23:30 UTC is already the next day in Sweden.
    assert_eq!(dates(swedish("22:00"), swedish("22:00") + SignedDuration::from_hours(3)), [day(30), day(31)]);
    assert_eq!(
        dates(swedish("06:00"), swedish("06:00") + SignedDuration::from_hours(240)),
        [day(30), day(31), date(2026, 11, 1)]
    );
    assert_eq!(dates(swedish("06:00") + SignedDuration::from_hours(24), swedish("06:00")), Vec::<Date>::new());
}

fn query(from: &str, to: &str) -> Query {
    let stop = |id: &str| Stop { id: id.to_owned(), name: id.to_owned(), position: None };
    Query {
        origin: stop(from),
        destination: stop(to),
        time: swedish("06:00"),
        span: SignedDuration::from_hours(2),
        auto_hubs: 0,
    }
}

/// A rough route calling at `stops` (stop id, departure "HH:MM" Swedish).
fn route(stops: &[(&str, &str)]) -> Itinerary {
    let place = |&(id, hhmm): &(&str, &str)| Place {
        name: id.to_owned(),
        stop_id: Some(id.to_owned()),
        parent_id: None,
        tz: None,
        lat: None,
        lon: None,
        arrival: None,
        departure: None,
        scheduled_arrival: None,
        scheduled_departure: (!hhmm.is_empty()).then(|| swedish(hhmm)),
        cancelled: false,
        pickup_type: None,
        dropoff_type: None,
    };
    let places: Vec<Place> = stops.iter().map(place).collect();
    let leg = Leg {
        trip_from: None,
        mode: Mode::RegionalRail,
        from: places[0].clone(),
        to: places[places.len().saturating_sub(1)].clone(),
        start_time: swedish("06:00"),
        end_time: swedish("10:00"),
        display_name: None,
        route_short_name: None,
        route_long_name: None,
        trip_id: Some("t".to_owned()),
        trip_short_name: None,
        headsign: None,
        agency_name: None,
        intermediate_stops: places[1..places.len().saturating_sub(1)].to_vec(),
        planner: None,
        run: None,
        named_number: None,
    };
    Itinerary { legs: vec![leg] }
}

// Origin: feature — SJ source, 776d177; data invented
#[test]
fn the_swedish_ends_are_the_search_s_or_where_its_routes_cross_the_border() {
    let (g, kh) = ("se-Trafiklab_740000002", "se-Trafiklab_740000073");
    // Both ends Swedish: the departures the rough routes cover.
    let ends = swedish_ends(&query(g, kh), &[]).unwrap();
    assert_eq!(ends, (("740000002".to_owned(), swedish("06:00"), swedish("08:00")), "740000073".to_owned()));

    // From Hamburg: where the routes enter Sweden, mostly Malmö (Rejseplanen's
    // id), when they leave there; to Kalmar, the search's destination.
    let hamburg = "de-DELFI_de:02000:10950";
    let malmo = "dk-rejseplanen_000007400003";
    let routes = [
        route(&[(hamburg, "01:00"), ("dk-x", "04:00"), (malmo, "06:30"), ("se-Trafiklab_740000096", "09:00")]),
        route(&[(hamburg, "02:00"), (malmo, "07:15")]),
        route(&[(hamburg, "03:00"), ("se-Trafiklab_740000120", "07:40")]),
    ];
    let ends = swedish_ends(&query(hamburg, "se-Trafiklab_740000077"), &routes).unwrap();
    assert_eq!(ends, (("740000003".to_owned(), swedish("06:30"), swedish("07:15")), "740000077".to_owned()));
    // To Hamburg: where they leave Sweden.
    let back = [route(&[(g, "06:10"), ("se-Trafiklab_740000003", "09:00"), ("dk-x", "10:00"), (hamburg, "")])];
    let ends = swedish_ends(&query(g, hamburg), &back).unwrap();
    assert_eq!(ends.1, "740000003");

    // Not through Sweden, or only one Swedish stop: SJ isn't asked.
    let german = [route(&[(hamburg, "06:10"), ("de-DELFI_x", "08:00")])];
    assert_eq!(swedish_ends(&query(hamburg, "de-DELFI_x"), &german), None);
    assert_eq!(swedish_ends(&query(g, hamburg), &[route(&[(g, "06:10"), (hamburg, "")])]), None);
}

/// Stand-in for SJ's API: a search id for every search, the fixture for it;
/// what it was asked, and whether with SJ's key.
#[derive(Clone, Default)]
struct Fake {
    log: Arc<Mutex<Vec<String>>>,
}

async fn fake(log: Arc<Mutex<Vec<String>>>, fail: bool) -> String {
    async fn search(State(fake): State<Fake>, headers: HeaderMap, body: String) -> (StatusCode, String) {
        let key = headers.get("ocp-apim-subscription-key").and_then(|v| v.to_str().ok()) == Some(KEY);
        fake.log.lock().unwrap().push(format!("search {body} key={key}"));
        (StatusCode::OK, r#"{"departureSearchId":"abc"}"#.to_owned())
    }
    async fn departures(State(fake): State<Fake>, Path(id): Path<String>) -> String {
        fake.log.lock().unwrap().push(format!("departures {id}"));
        DEPARTURES.to_owned()
    }
    let state = Fake { log };
    let router = if fail {
        Router::new().fallback(|| async { (StatusCode::FORBIDDEN, "blocked".to_owned()) })
    } else {
        Router::new().route("/search", post(search)).route("/departures/search/{id}", get(departures))
    };
    testkit::serve(router.with_state(state)).await
}

// Origin: feature — SJ asked once per day and route, 776d177; data real (testdata/sj/departures.json)
#[tokio::test]
async fn sj_is_asked_once_per_day_and_route_with_its_key() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let sj = Sj::new(&fake(log.clone(), false).await, "umstieg-test").unwrap();
    let day = date(2026, 10, 30);
    assert_eq!(sj.departures("740000002", "740000073", day).await.unwrap().len(), 4);
    let asked = log.lock().unwrap().clone();
    assert_eq!(asked.len(), 2);
    let search: serde_json::Value =
        serde_json::from_str(asked[0].strip_prefix("search ").unwrap().strip_suffix(" key=true").unwrap()).unwrap();
    assert_eq!(
        (&search["origin"], &search["destination"], &search["departureDate"]),
        (&serde_json::json!("740000002"), &serde_json::json!("740000073"), &serde_json::json!("2026-10-30"))
    );
    assert_eq!(asked[1], "departures abc");
    // Cached: the same search again asks nothing; another day does.
    sj.departures("740000002", "740000073", day).await.unwrap();
    assert_eq!((log.lock().unwrap().len(), sj.request_count()), (2, 2));
    sj.departures("740000002", "740000073", day.tomorrow().unwrap()).await.unwrap();
    assert_eq!(log.lock().unwrap().len(), 4);
}

// Origin: feature — rough routes only through Sweden, 776d177; data real (testdata/sj/departures.json)
#[tokio::test]
async fn rough_routes_from_sj_only_through_sweden() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let sj = Sj::new(&fake(log.clone(), false).await, "umstieg-test").unwrap();
    let mut warnings = Vec::new();
    let sweden = query("se-Trafiklab_740000002", "se-Trafiklab_740000073");
    let found = rough(&sj, None, &sweden, &[], &mut warnings).await.unwrap();
    // 06:00–08:00: the 06:04 and the 07:00.
    assert_eq!(found.len(), 2);
    let german = rough(&sj, None, &query("de-DELFI_a", "de-DELFI_b"), &[], &mut warnings).await.unwrap();
    assert!(german.is_empty() && sj.request_count() == 2, "not asked");
    assert!(warnings.is_empty(), "{warnings:?}");
}

// Origin: feature — SJ source, 776d177; data invented
#[tokio::test]
async fn a_refusal_is_an_error() {
    let sj = Sj::new(&fake(Arc::default(), true).await, "umstieg-test").unwrap();
    let sweden = query("se-Trafiklab_740000002", "se-Trafiklab_740000073");
    let e = rough(&sj, None, &sweden, &[], &mut Vec::new()).await.unwrap_err();
    assert!(format!("{e:#}").contains("403"), "{e:#}");
}

// Origin: bug — failed Trafikverket station list silently unplaced SJ stops, fa30a95 (PR #117, Flourish finding 8405); data real (testdata/sj/departures.json), failure simulated
#[tokio::test]
async fn without_trafikverket_s_stations_the_routes_come_unplaced_with_a_warning() {
    let sj = Sj::new(&fake(Arc::default(), false).await, "umstieg-test").unwrap();
    let refusing = Router::new().fallback(|| async { (StatusCode::FORBIDDEN, "no") });
    let tv = trafikverket::Trafikverket::new(&testkit::serve(refusing).await, "key", "umstieg-test").unwrap();
    let mut warnings = Vec::new();
    let sweden = query("se-Trafiklab_740000002", "se-Trafiklab_740000073");
    let found = rough(&sj, Some(&tv), &sweden, &[], &mut warnings).await.unwrap();
    assert_eq!(found.len(), 2);
    let places = found.iter().flat_map(|i| &i.legs).flat_map(|l| [&l.from, &l.to]);
    assert!(places.clone().all(|p| p.lat.is_none() && p.lon.is_none()));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].starts_with("Trafikverket stations for SJ positions: ") && warnings[0].contains("403"));
}

// Origin: feature — SJ source, 776d177; data invented
#[test]
fn modes_follow_sj_s_transport_methods() {
    let leg = |method: &str, modality: &str| -> SjLeg {
        serde_json::from_value(serde_json::json!({
            "origin": { "uicStationCode": "740000002", "name": "A" },
            "destination": { "uicStationCode": "740000003", "name": "B" },
            "departureDateTime": "2026-10-30T06:00:00+01:00",
            "arrivalDateTime": "2026-10-30T07:00:00+01:00",
            "serviceName": "483",
            "serviceIdentifier": "run",
            "transportMethod": method,
            "serviceType": { "modality": modality, "description": "x" },
        }))
        .unwrap()
    };
    let cases = [
        ("TRAIN", "HIGHSPEED_RAIL", "HIGHSPEED_RAIL"),
        ("TRAIN", "REGIONAL_RAIL_SERVICE", "REGIONAL_RAIL"),
        ("EXPRESSBUS", "EXPRESS_BUS_SERVICE", "COACH"),
        ("TRAM", "TRAM_SERVICE", "TRAM"),
        ("FERRY", "FERRY_SERVICE", "FERRY"),
        ("BUS", "HIGHSPEED_RAIL", "BUS"),
        ("TAXI", "", "BUS"),
    ];
    for (method, modality, mode) in cases {
        assert_eq!(ride(&leg(method, modality), &[]).unwrap().mode.as_str(), mode, "{method} {modality}");
    }
}

// Origin: mutant — `<impl Planner for Motis>::name` → "" survived cargo-mutants on PR #190 (Transitous's place in the planners' precedence untested). Recorded: SJ's SJ Regional 319 Göteborg C 06:04 → Emmaboda 09:27, 30 Oct 2026 (testdata/sj/departures.json). Invented: Transitous's copy of it, the same stops and planned times, 8 minutes late at Emmaboda, as no recorded search has both copies. The point: SJ answers planned times only, so where SJ's and Transitous's copies of a train meet, Transitous's live times stand.
#[tokio::test]
async fn where_sj_and_transitous_copies_of_a_train_meet_transitous_s_live_times_stand() {
    let found = itineraries_of(&fixture(), swedish("06:00"), swedish("07:00"), &[]);
    let sj_319 = found[0].legs[0].clone();
    assert_eq!((sj_319.label(), sj_319.to.arrival), ("SJ Regional 319".to_owned(), Some(swedish("09:27"))));
    let place = |p: &Place, (field, scheduled): (&str, &str), planned: &str, live: &str| serde_json::json!({ "name": p.name, "stopId": p.stop_id, field: swedish(live), scheduled: swedish(planned) });
    let mut transitous: Leg = serde_json::from_value(serde_json::json!({
        "mode": "REGIONAL_RAIL",
        "from": place(&sj_319.from, ("departure", "scheduledDeparture"), "06:04", "06:04"),
        "to": place(&sj_319.to, ("arrival", "scheduledArrival"), "09:27", "09:35"),
        "startTime": swedish("06:04"),
        "endTime": swedish("09:35"),
        "tripId": "20261030_05:04_se-Trafiklab_14010000000319",
        "tripShortName": "319",
        "displayName": "SJ Regional",
    }))
    .unwrap();
    crate::motis::identify(&mut transitous);

    let motis = crate::motis::Motis::new("http://127.0.0.1:9", "umstieg-test").unwrap();
    let sj = Sj::new("http://127.0.0.1:9", "umstieg-test").unwrap();
    let through = Through::new(&sj, None);
    // The precedence a search has: Transitous's copies ahead of SJ's.
    let precedence = plan::Planners::new(&motis).then(Some(&through)).precedence();
    let end = |p: &Place| Stop { id: p.stop_id.clone().unwrap(), name: p.name.clone(), position: None };
    let itineraries = [Itinerary { legs: vec![sj_319.clone()] }, Itinerary { legs: vec![transitous] }];
    let built = crate::timetable::build(
        &motis,
        crate::timetable::Boarders::default(),
        &itineraries,
        &precedence,
        &end(&sj_319.from),
        &end(&sj_319.to),
        false,
    )
    .await
    .unwrap();
    let trains: Vec<_> = built.timetable.trips.iter().filter(|t| t.numbers.contains(&319)).collect();
    let arrives = |t: &crate::timetable::Trip| t.calls.last().and_then(|c| c.arrival).map(|a| (a.planned, a.actual));
    assert_eq!(
        trains.iter().map(|t| arrives(t)).collect::<Vec<_>>(),
        [Some((swedish("09:27"), swedish("09:35")))],
        "one train, late at Emmaboda"
    );
}

// Origin: bug — SJ's serviceIdentifier, which names a leg, was taken for the run, 776d177 (hunter finding); data invented: every recorded leg has all of it
#[test]
fn a_train_s_run_is_its_number_service_and_day_any_other_s_what_sj_identifies() {
    let run = |method: &str, name: &str, service: Option<&str>, date: Option<&str>| {
        let leg: SjLeg = serde_json::from_value(serde_json::json!({
            "origin": { "uicStationCode": "740000002", "name": "A" },
            "destination": { "uicStationCode": "740000003", "name": "B" },
            "departureDateTime": swedish("06:00"),
            "arrivalDateTime": swedish("07:00"),
            "serviceName": name,
            "serviceIdentifier": "leg",
            "serviceScheduleDate": date,
            "transportMethod": method,
            "serviceType": { "code": service },
        }))
        .unwrap();
        run_of(&leg).unwrap()
    };
    let (service, date) = (Some("SJHIGH"), Some("2026-10-30"));
    // Boarded on the 30th, whichever day its run started.
    assert_eq!(run("TRAIN", "481", service, date), "481|SJHIGH|2026-10-30");
    assert_eq!(run("TRAIN", "481", service, Some("2026-10-29")), "481|SJHIGH|2026-10-29");
    // A line's runs on a day are told apart by the identifier only.
    assert_eq!(run("TRAM", "8", service, date), "leg");
    // A train SJ says less of: not one with every other lacking the same.
    assert_eq!(run("TRAIN", "", service, date), "leg");
    assert_eq!(run("TRAIN", "481", None, date), "leg");
    assert_eq!(run("TRAIN", "481", service, None), "leg");
}

// Origin: bug — SJ's serviceIdentifier, which names a leg, was taken for the run, so a train ridden to different stops became several, 776d177 (hunter finding). Recorded: SJ Snabbtåg 481's legs in SJ's answer for Göteborg C → Malmö Hyllie, 9 Jan 2027, without their connections' onward trains.
#[tokio::test]
async fn a_train_s_legs_to_different_stops_are_one_train() {
    let stop = |(code, name): (&str, &str)| serde_json::json!({ "uicStationCode": code, "name": name });
    let goteborg = ("740000002", "Göteborg Central");
    let departure = |to: (&str, &str), arrives: &str, identifier: &str| -> Departure {
        serde_json::from_value(serde_json::json!({
            "origin": stop(goteborg),
            "destination": stop(to),
            "legs": [{
                "origin": stop(goteborg),
                "destination": stop(to),
                "departureDateTime": "2027-01-09T06:39:00+01:00",
                "arrivalDateTime": format!("2027-01-09T{arrives}:00+01:00"),
                "serviceName": "481",
                "serviceIdentifier": identifier,
                "serviceScheduleDate": "2027-01-09",
                "transportMethod": "TRAIN",
                "serviceType": { "code": "SJHIGH", "modality": "HIGHSPEED_RAIL", "description": "SJ Snabbtåg", "operatorName": "SJ" },
            }],
        }))
        .unwrap()
    };
    let departures = [
        departure(
            ("740000120", "Lund Central"),
            "08:44",
            "GA5FERCBJ5CHYNBYGF6FGSSIJFDUQ7BSGAZDOLJQGEWTAOL4GIYDENZNGAYS2MBZKQYDMORTHF6DEMBSG4WTAMJNGA4VIMBYHI2DI7BXGQYDAMBQGAYDE7BXGQYDAMBQGEZDA",
        ),
        departure(
            ("740000003", "Malmö Central"),
            "08:57",
            "GA5FERCBJ5CHYNBYGF6FGSSIJFDUQ7BSGAZDOLJQGEWTAOL4GIYDENZNGAYS2MBZKQYDMORTHF6DEMBSG4WTAMJNGA4VIMBYHI2TO7BXGQYDAMBQGAYDE7BXGQYDAMBQGAYDG",
        ),
        departure(
            ("740000044", "Helsingborg Central"),
            "08:19",
            "GA5FERCBJ5CHYNBYGF6FGSSIJFDUQ7BSGAZDOLJQGEWTAOL4GIYDENZNGAYS2MBZKQYDMORTHF6DEMBSG4WTAMJNGA4VIMBYHIYTS7BXGQYDAMBQGAYDE7BXGQYDAMBQGA2DI",
        ),
    ];
    let leaves = "2027-01-09T06:39:00+01:00".parse().unwrap();
    let itineraries = itineraries_of(&departures, leaves, leaves, &[]);
    let end = |p: &Place| Stop { id: p.stop_id.clone().unwrap(), name: p.name.clone(), position: None };
    // No boards, as without Trafikverket's key.
    let built = crate::timetable::build(
        &crate::motis::Motis::new("http://127.0.0.1:9", "umstieg-test").unwrap(),
        crate::timetable::Boarders::default(),
        &itineraries,
        &[PlannerId::Sj],
        &end(&itineraries[0].legs[0].from),
        &end(&itineraries[1].legs[0].to),
        false,
    )
    .await
    .unwrap();
    let timetable = &built.timetable;
    let trains: Vec<Vec<&str>> = timetable
        .trips
        .iter()
        .map(|t| t.calls.iter().map(|c| timetable.stations[c.station.0].name.as_str()).collect())
        .collect();
    assert_eq!(trains, [["Göteborg Central", "Helsingborg Central", "Lund Central", "Malmö Central"]]);
}
