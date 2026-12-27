use jiff::Timestamp;

use super::*;

// Recorded OpenBoards answers to `request` (the hour, the station alone, all
// via stops), Frankfurt(Main)Hbf on 6 Dec 2026 between 16:00 and 18:00, Köln
// Hbf and Mannheim Hbf from 17:00 that day. Recorded without "languages":
// their names came in German only anyway.
const DEPARTURES_16: &str = include_str!("../testdata/openboards/departures_8000105_261206_16.json");
const ARRIVALS_16: &str = include_str!("../testdata/openboards/arrivals_8000105_261206_16.json");
const DEPARTURES_17: &str = include_str!("../testdata/openboards/departures_8000105_261206_17.json");
const ARRIVALS_17: &str = include_str!("../testdata/openboards/arrivals_8000105_261206_17.json");
const KOELN_17: &str = include_str!("../testdata/openboards/departures_8000207_261206_17.json");
const MANNHEIM_17: &str = include_str!("../testdata/openboards/departures_8000244_261206_17.json");

/// A time as the API writes it.
fn t(s: &str) -> Timestamp {
    s.parse().unwrap()
}

fn hour(h: u8) -> Timestamp {
    t(&format!("2026-12-06T{h}:00:00+01:00"))
}

fn window(h: u8) -> (Timestamp, Timestamp) {
    hour_window(hour(h)).unwrap()
}

/// The hour's departures and arrivals at Frankfurt Hbf, paired.
fn frankfurt(h: u8, departures: &str, arrivals: &str) -> Vec<Visit> {
    let mut halves = parse(departures, Board::Departures, window(h)).unwrap().visits;
    halves.extend(parse(arrivals, Board::Arrivals, window(h)).unwrap().visits);
    pair(halves)
}

fn train(visits: &[Visit], number: u32) -> Vec<&Visit> {
    visits.iter().filter(|v| v.number == Some(number)).collect()
}

fn names(path: &[&str]) -> Vec<String> {
    path.iter().map(|&s| s.to_owned()).collect()
}

#[test]
fn the_request_asks_for_the_stations_area_for_the_window_with_all_via_stops_in_german() {
    let (start, end) = window(16);
    let body: serde_json::Value = serde_json::from_str(&request("8000105", start, end)).unwrap();
    assert_eq!(
        body,
        serde_json::json!({
            "stopPlaceOrStation": { "evaNumbers": ["8000105"] },
            "timeWindow": { "timeStart": "2026-12-06T16:00:00+01:00", "timeEnd": "2026-12-06T17:00:00+01:00" },
            "maxViaStops": 100,
            "maxEntriesPerTransportType": 50,
            "languages": ["deu"],
        })
    );
}

#[test]
fn a_train_turned_short_ends_its_changed_path_at_its_new_destination() {
    // ICE 104 leaving Mannheim Hbf 17:33 for Hamburg-Altona ends at Hamburg
    // Hbf instead (differingDestination); Hamburg Dammtor, the last via stop,
    // is cancelled and Hamburg Hbf isn't a via stop.
    let visits = parse(MANNHEIM_17, Board::Departures, window(17)).unwrap().visits;
    let [ice] = train(&visits, 104)[..] else { panic!("ICE 104 once") };
    let departure = ice.departure.as_ref().unwrap();
    assert_eq!(departure.planned_path.last().map(String::as_str), Some("Hamburg-Altona"));
    let path = departure.path();
    assert_eq!(path.len(), 13, "the 12 via stops that run, then Hamburg Hbf: {path:?}");
    assert_eq!((path[0].as_str(), path[12].as_str()), ("Frankfurt am Main Flughafen Fernbahnhof", "Hamburg Hbf"));
}

#[test]
fn a_trains_arrival_and_departure_become_one_visit_with_live_times_and_paths() {
    // ICE 7 Hamburg-Altona → Karlsruhe, 16:14/16:20 at Frankfurt; Timetables'
    // plan for that hour has the same paths (ppth), the run started 12:21.
    let visits = frankfurt(16, DEPARTURES_16, ARRIVALS_16);
    let [ice] = train(&visits, 7)[..] else { panic!("ICE 7 once") };
    assert_eq!(ice.trip, "7@2612061221");
    assert_eq!(
        (ice.class, ice.category.as_deref(), ice.line.as_deref(), ice.label().as_str()),
        (Some(ProductClass::LongDistance), Some("ICE"), None, "ICE 7")
    );
    let arrival = ice.arrival.as_ref().unwrap();
    assert_eq!(
        (arrival.planned, arrival.changed),
        (Some(t("2026-12-06T16:14:00+01:00")), Some(t("2026-12-06T16:13:14+01:00")))
    );
    assert_eq!(
        arrival.path(),
        names(&["Hamburg Dammtor", "Hamburg Hbf", "Uelzen", "Hannover Hbf", "Göttingen", "Kassel-Wilhelmshöhe"]),
        "from the origin on: the API lists the stops before nearest first"
    );
    assert_eq!(ice.seq, 6, "the stops before");
    let departure = ice.departure.as_ref().unwrap();
    assert_eq!(
        (departure.planned, departure.changed),
        (Some(t("2026-12-06T16:20:00+01:00")), Some(t("2026-12-06T16:20:58+01:00")))
    );
    assert_eq!(departure.path(), names(&["Mannheim Hbf", "Karlsruhe Hbf"]));
    assert!(!arrival.cancelled && !departure.cancelled && arrival.changed_path.is_none());
    // Passing through; ICE 1291, whose origin is Frankfurt Hbf, starts there.
    let [starting] = train(&visits, 1291)[..] else { panic!("ICE 1291 once") };
    assert_eq!((ice.starts, starting.starts, starting.arrival.is_none()), (false, true, true));
}

#[test]
fn diversions_and_new_starts_give_changed_paths() {
    let visits = frankfurt(16, DEPARTURES_16, ARRIVALS_16);
    // ICE 125 from Amsterdam, diverted via Venlo: the planned path lacks the
    // added stops, the changed one the cancelled ones. (Timetables' planned
    // path also has Emmerich, which OpenBoards doesn't list.)
    let ice = train(&visits, 125)[0].arrival.as_ref().unwrap();
    assert_eq!(
        ice.planned_path,
        names(&[
            "Amsterdam Centraal",
            "Utrecht Centraal",
            "Arnhem Centraal",
            "Oberhausen Hbf",
            "Duisburg Hbf",
            "Düsseldorf Hbf",
            "Köln Hbf",
            "Siegburg/Bonn",
            "Frankfurt am Main Flughafen Fernbahnhof",
        ])
    );
    assert_eq!(
        ice.path(),
        names(&[
            "Amsterdam Centraal",
            "Utrecht Centraal",
            "'s-Hertogenbosch",
            "Venlo",
            "Mönchengladbach Hbf",
            "Köln Hbf",
            "Siegburg/Bonn",
            "Frankfurt am Main Flughafen Fernbahnhof",
        ])
    );
    // RB 15527 starts at Wirtheim instead of Wächtersbach.
    let rb = train(&visits, 15527)[0].arrival.as_ref().unwrap();
    assert_eq!(rb.planned_path.first().map(String::as_str), Some("Wächtersbach"));
    assert_eq!(rb.path().first().map(String::as_str), Some("Wirtheim"));
    assert_eq!(rb.path().len(), 11);

    // ICE 1655 from Wiesbaden starts at Frankfurt instead: its arrival is
    // cancelled and nothing runs before.
    let visits = frankfurt(17, DEPARTURES_17, ARRIVALS_17);
    let [ice] = train(&visits, 1655)[..] else { panic!("ICE 1655 once") };
    let arrival = ice.arrival.as_ref().unwrap();
    assert!(arrival.cancelled);
    assert_eq!(arrival.planned_path, names(&["Wiesbaden Hbf", "Frankfurt am Main Flughafen Fernbahnhof"]));
    assert_eq!(arrival.changed_path, Some(Vec::new()));
    let departure = ice.departure.as_ref().unwrap();
    assert!(!departure.cancelled);
    assert_eq!(departure.path().last().map(String::as_str), Some("Dresden Hbf"));
    // Starting here now, as its changed origin says (review of PR #174: lost in `pair`).
    assert!(ice.starts);
}

#[test]
fn trains_count_in_the_hour_they_are_planned_in() {
    // The API's window also lists trains running late into it: ICE 125
    // (planned 16:27) in the 17:00 answer, ICE 123 (14:27) in the 16:00 one.
    let listed = |h: u8, arrivals: &str, number: u32| {
        parse(arrivals, Board::Arrivals, window(h)).unwrap().visits.iter().any(|v| v.number == Some(number))
    };
    assert!(ARRIVALS_17.contains("\"journeyNumber\":125"));
    assert!(!listed(17, ARRIVALS_17, 125));
    assert!(listed(16, ARRIVALS_16, 125));
    assert!(ARRIVALS_16.contains("\"journeyNumber\":123"));
    assert!(!listed(16, ARRIVALS_16, 123));
}

#[test]
fn transport_types_give_classes_and_replacement_buses_are_left_out() {
    let visits = parse(KOELN_17, Board::Departures, window(17)).unwrap().visits;
    let class = |category: &str| {
        let mut classes: Vec<_> =
            visits.iter().filter(|v| v.category.as_deref() == Some(category)).map(|v| v.class).collect();
        classes.dedup();
        classes
    };
    let one = |class: ProductClass| vec![Some(class)];
    assert_eq!(class("ICE"), one(ProductClass::LongDistance));
    assert_eq!(class("IC"), one(ProductClass::LongDistance));
    assert_eq!(class("FLX"), one(ProductClass::LongDistance), "INTER_REGIONAL_TRAIN");
    assert_eq!(class("RE"), one(ProductClass::Regional));
    assert_eq!(class("S"), one(ProductClass::SBahn));
    // Bus 316111 replaces S 31611, listed as a regional train of real type BUS.
    assert!(KOELN_17.contains("\"journeyNumber\":316111"));
    assert!(visits.iter().all(|v| v.number != Some(316_111)));

    // Timetables gives private regional trains no class (HLB: "D"); OpenBoards does.
    let frankfurt = parse(DEPARTURES_16, Board::Departures, window(16)).unwrap().visits;
    let hlb = frankfurt.iter().find(|v| v.category.as_deref() == Some("HLB")).unwrap();
    assert_eq!(hlb.class, Some(ProductClass::Regional));
}

// Origin: feature — route stations without Timetables' lookup; board recorded
// (Frankfurt Hbf, 6 Dec 2026)
#[test]
fn an_answer_gives_the_stations_the_table_lacks_with_their_numbers() {
    let stations = parse(DEPARTURES_16, Board::Departures, window(16)).unwrap().stations;
    let number = |name: &str| stations.iter().find(|(n, _)| n == name).map(|(_, eva)| eva.as_str());
    assert_eq!(number("Basel Bad Bf"), Some("8000026"));
    assert_eq!(number("Basel SBB"), Some("8500010"));
    assert!(stations.iter().all(|(_, eva)| db_stations::by_eva(eva).is_none()), "{stations:?}");
}

#[test]
fn a_cut_board_names_the_classes_cut() {
    // Invented: no recorded hour reached the API's 50 trains of a type (Frankfurt's
    // S-Bahn station had 39); only `meta` is changed, to the form the API uses
    // for longer windows (Frankfurt Hbf over 8 hours: ["CITY_TRAIN", "HIGH_SPEED_TRAIN",
    // "REGIONAL_TRAIN"]). The point: a cut type names its class.
    let cut = DEPARTURES_16.replace(
        r#""meta":{"consideredStopPlaces":["8000105"]}"#,
        r#""meta":{"consideredStopPlaces":["8000105"],"truncatedTransportTypes":["CITY_TRAIN","INTERCITY_TRAIN"]}"#,
    );
    assert_ne!(cut, DEPARTURES_16);
    let answer = parse(&cut, Board::Departures, window(16)).unwrap();
    assert_eq!(answer.cut, [ProductClass::SBahn, ProductClass::LongDistance]);
    assert_eq!(parse(DEPARTURES_16, Board::Departures, window(16)).unwrap().cut, []);
}

#[test]
fn an_empty_board_has_no_trains() {
    // Seen in Ramelsloh on a Sunday evening (homelab-gitops#204): no `departures` at all.
    let answer =
        parse(r#"{"messages":{},"meta":{"consideredStopPlaces":["693577"]}}"#, Board::Departures, window(16)).unwrap();
    assert!(answer.visits.is_empty() && answer.cut.is_empty());
}
