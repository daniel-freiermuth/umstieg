use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use jiff::Timestamp;
use jiff::civil::date;
use jiff::tz::TimeZone;

use super::*;
use crate::testkit::{self, at};

const PLAN: &str = include_str!("../testdata/db/plan_8000244_261024_08.xml");
const CHANGES: &str = include_str!("../testdata/db/fchg_8000244.xml");
// Recorded 6 Dec 2026: Frankfurt(Main)Hbf's boards from both APIs, and Kolding
// st's Timetables plans for 7 Dec with Flensburg's OpenBoards boards then.
const FRANKFURT_PLAN_16: &str = include_str!("../testdata/db/plan_8000105_261206_16.xml");
const FRANKFURT_PLAN_17: &str = include_str!("../testdata/db/plan_8000105_261206_17.xml");
const FRANKFURT_DEPARTURES: [&str; 3] = [
    include_str!("../testdata/openboards/departures_8000105_261206_15.json"),
    include_str!("../testdata/openboards/departures_8000105_261206_16.json"),
    include_str!("../testdata/openboards/departures_8000105_261206_17.json"),
];
const FRANKFURT_ARRIVALS: [&str; 3] = [
    include_str!("../testdata/openboards/arrivals_8000105_261206_15.json"),
    include_str!("../testdata/openboards/arrivals_8000105_261206_16.json"),
    include_str!("../testdata/openboards/arrivals_8000105_261206_17.json"),
];
const KOLDING_PLANS: [&str; 2] = [
    include_str!("../testdata/db/plan_8601318_261207_08.xml"),
    include_str!("../testdata/db/plan_8601318_261207_09.xml"),
];
const FLENSBURG_DEPARTURES: [&str; 2] = [
    include_str!("../testdata/openboards/departures_8000103_261207_08.json"),
    include_str!("../testdata/openboards/departures_8000103_261207_09.json"),
];
const FLENSBURG_ARRIVALS: [&str; 2] = [
    include_str!("../testdata/openboards/arrivals_8000103_261207_08.json"),
    include_str!("../testdata/openboards/arrivals_8000103_261207_09.json"),
];

fn utc(y: i16, mo: i8, d: i8, h: i8, mi: i8) -> Timestamp {
    TimeZone::UTC.to_timestamp(date(y, mo, d).at(h, mi, 0, 0)).unwrap()
}

fn stations_xml(stations: &[(&str, &str)]) -> String {
    let body = stations
        .iter()
        .map(|(name, eva)| format!(r#"<station p="" meta="" name="{name}" eva="{eva}" ds100="X" db="true"/>"#))
        .collect::<Vec<_>>()
        .concat();
    format!("<stations>{body}</stations>")
}

/// Stand-in for the DB APIs: answers by request path (percent-encoded, as
/// sent), each path's answers in turn with the last one repeating; 404 for
/// unknown paths, 401 without the test credentials.
#[derive(Default)]
struct Fake {
    answers: Mutex<HashMap<String, Vec<(StatusCode, String)>>>,
    log: Mutex<Vec<String>>,
    bodies: Mutex<Vec<String>>,
}

impl Fake {
    fn on(&self, path: &str, status: u16, body: &str) -> &Self {
        self.answers
            .lock()
            .unwrap()
            .entry(path.to_owned())
            .or_default()
            .push((StatusCode::from_u16(status).unwrap(), body.to_owned()));
        self
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn count(&self, prefix: &str) -> usize {
        self.log().iter().filter(|p| p.starts_with(prefix)).count()
    }
}

async fn answer(State(fake): State<Arc<Fake>>, request: Request) -> (StatusCode, String) {
    let (parts, body) = request.into_parts();
    let header = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
    if header("DB-Client-Id").as_deref() != Some("id") || header("DB-Api-Key").as_deref() != Some("key") {
        return (StatusCode::UNAUTHORIZED, "credentials missing".to_owned());
    }
    let body = String::from_utf8(axum::body::to_bytes(body, usize::MAX).await.unwrap().to_vec()).unwrap();
    // Timetables' paths as they go ("/plan/…"), OpenBoards' as "/ob/…".
    let path = parts.uri.path();
    let path = path
        .strip_prefix("/timetables/v1")
        .map(str::to_owned)
        .or_else(|| path.strip_prefix("/open-boards/v1").map(|p| format!("/ob{p}")))
        .unwrap_or_else(|| path.to_owned());
    fake.log.lock().unwrap().push(path.clone());
    // OpenBoards' boards by the window's start ("/ob/arrivals@15:30", else
    // "/ob/arrivals@15" for any start in that hour, else "/ob/arrivals" for
    // any window): windows go out at once. A board asked for the station
    // alone (boardConfigurations NONE) is "/ob/arrivals+none…", as the API
    // answers it with the station's trains alone.
    let json = serde_json::from_str::<serde_json::Value>(&body).ok();
    let start = json
        .as_ref()
        .and_then(|json| json["timeWindow"]["timeStart"].as_str().and_then(|s| s.get(11..16)).map(str::to_owned));
    let alone =
        json.is_some_and(|json| json["stopPlaceOrStation"]["boardConfigurations"] == serde_json::json!(["NONE"]));
    let path = if alone { format!("{path}+none") } else { path };
    if !body.is_empty() {
        fake.bodies.lock().unwrap().push(body);
    }
    let mut answers = fake.answers.lock().unwrap();
    let mut keys = Vec::new();
    if let Some(start) = &start {
        keys.extend([format!("{path}@{start}"), format!("{path}@{}", start.get(..2).unwrap())]);
    }
    keys.push(path);
    let key = keys.iter().find(|k| answers.contains_key(*k)).cloned().unwrap_or_default();
    match answers.get_mut(&key) {
        Some(queue) if queue.len() > 1 => queue.remove(0),
        Some(queue) => queue[0].clone(),
        None => (StatusCode::NOT_FOUND, String::new()),
    }
}

async fn serve(fake: &Arc<Fake>) -> String {
    testkit::serve(Router::new().fallback(answer).with_state(fake.clone())).await
}

fn credentials() -> Credentials {
    Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() }
}

/// OpenBoards for German stations, Timetables for the others.
async fn client(fake: &Arc<Fake>) -> Db {
    Db::new(&serve(fake).await, credentials(), "umstieg-test").unwrap()
}

/// Answers OpenBoards' departures and arrivals of each hour from `first` on;
/// other hours have no board (404).
fn openboards_hours(fake: &Fake, first: u8, departures: &[&str], arrivals: &[&str]) {
    for ((departures, arrivals), hour) in departures.iter().zip(arrivals).zip(first..) {
        fake.on(&format!("/ob/departures@{hour:02}"), 200, departures).on(
            &format!("/ob/arrivals@{hour:02}"),
            200,
            arrivals,
        );
    }
}

fn berlin_hour(y: i16, mo: i8, d: i8, h: i8) -> Timestamp {
    zone::berlin().to_timestamp(date(y, mo, d).at(h, 0, 0, 0)).unwrap()
}

fn by_label(visits: &[Visit]) -> HashMap<String, &Visit> {
    visits.iter().map(|v| (v.label(), v)).collect()
}

// ---- parsing ----

// Origin: recorded — Mannheim Hbf plan board 24 Oct 2026 08:00, DB Timetables (testdata/db/plan_8000244_261024_08.xml); test added aac781a
#[test]
fn plan_board_parses_trains_times_and_paths() {
    let visits = parse_visits(PLAN).unwrap();
    assert_eq!(visits.len(), 6);
    for (id, visit) in &visits {
        assert!(id.ends_with(&format!("-{}", visit.seq)), "the id ends in the position: {id}");
    }
    let visits: Vec<Visit> = visits.into_iter().map(|(_, v)| v).collect();
    let labels = by_label(&visits);

    let ice = labels["ICE 591"];
    assert_eq!(ice.trip, "591@2610240529", "number and start of the run, as OpenBoards names it too");
    assert_eq!(ice.seq, 5);
    assert_eq!(
        (ice.number, ice.class, ice.category.as_deref(), ice.line.as_deref()),
        (Some(591), Some(ProductClass::LongDistance), Some("ICE"), None)
    );
    let arrival = ice.arrival.as_ref().unwrap();
    assert_eq!(arrival.planned, Some(at("06:30")), "08:30 CEST");
    assert_eq!(arrival.changed, None);
    assert_eq!(arrival.path(), ["Erfurt Hbf", "Eisenach Hbf", "Fulda", "Frankfurt (Main) Süd"]);
    assert_eq!(ice.departure.as_ref().unwrap().planned, Some(at("06:33")));

    // The run's start comes from the id, negative run ids too; the line comes from the events.
    let s1 = labels["S1 (38114)"];
    assert_eq!(s1.trip, "38114@2610240636");
    assert_eq!((s1.seq, s1.class), (32, Some(ProductClass::SBahn)));

    // Trains ending here have no departure, trains starting here no arrival.
    let ending = labels["RE70 (4557)"];
    assert!(ending.arrival.is_some() && ending.departure.is_none());
    let starting = labels["S3 (38314)"];
    assert!(starting.arrival.is_none() && starting.departure.is_some());
    // Only a train without arrival starts its run here: a board's word for it.
    assert_eq!((starting.starts, ending.starts, ice.starts), (true, false, false));

    // Foreign trains may lack the product class: long-distance categories give it.
    let ece = labels["ECE 151"];
    assert_eq!((ece.class, ece.number), (Some(ProductClass::LongDistance), Some(151)));
}

// Origin: bug — FlixTrain labelled "FLX 1236" and classed long distance, 220a4c6 (straight to main, no PR; Flourish finding 6141, its bug fixed in PR #9); data invented
#[test]
fn trains_without_class_or_with_a_bare_line_number_get_category_labels() {
    let board = |tl: &str, line: &str| {
        let xml = format!(r#"<timetable><s id="7-2610260615-4">{tl}<dp pt="2610260758" l="{line}"/></s></timetable>"#);
        parse_visits(&xml).unwrap().remove(0).1
    };
    // FlixTrain: no class, the line is "10".
    let flx = board(r#"<tl t="p" o="FLX10" c="FLX" n="1236"/>"#, "10");
    assert_eq!((flx.label(), flx.class), ("FLX 1236".to_owned(), Some(ProductClass::LongDistance)));
    // A line with letters names the train as before; an unknown category stays without class.
    let re = board(r#"<tl f="N" t="p" o="800" c="RE" n="17005"/>"#, "RE7");
    assert_eq!((re.label(), re.class), ("RE7 (17005)".to_owned(), Some(ProductClass::Regional)));
    // S-Bahn lines also come as bare numbers: S1 keeps its line, not just its run number.
    let s1 = board(r#"<tl f="S" t="p" o="800244" c="S" n="34459"/>"#, "1");
    assert_eq!((s1.label(), s1.class), ("1 (34459)".to_owned(), Some(ProductClass::SBahn)));
    let bus = board(r#"<tl t="p" o="X" c="Bus" n="4711"/>"#, "");
    assert_eq!((bus.label(), bus.class), ("Bus 4711".to_owned(), None));
    // F is long-distance even for a category the fallback doesn't know.
    let est = board(r#"<tl f="F" t="p" o="80" c="EST" n="9425"/>"#, "");
    assert_eq!(est.class, Some(ProductClass::LongDistance));
    // Codes other than F, N and S are no class: the category decides.
    let unknown = board(r#"<tl f="D" t="p" o="80" c="ICE" n="1"/>"#, "");
    assert_eq!(unknown.class, Some(ProductClass::LongDistance));
    let unknown = board(r#"<tl f="D" t="p" o="80" c="RE" n="2"/>"#, "");
    assert_eq!(unknown.class, None);
}

// Origin: recorded — IRIS plan board of Hamburg-Harburg, 24 Oct 2026 10:00
// (queried 24 Oct 2026): ICE 686 from München stops, but may not be
// boarded there for Hamburg Hbf.
#[test]
fn hidden_events_are_those_travellers_may_not_use() {
    let xml = r#"<timetable station='Hamburg-Harburg'><s id="-3171428142048177713-2610240511-9"><tl f="F" t="p" o="80" c="ICE" n="686"/><ar pt="2610241044" pp="1" fb="ICE 686" ppth="München Hbf|Nürnberg Hbf|Würzburg Hbf|Fulda|Kassel-Wilhelmshöhe|Göttingen|Hannover Hbf|Lüneburg"/><dp pt="2610241046" pp="1" fb="ICE 686" hi="1" ppth="Hamburg Hbf"/></s></timetable>"#;
    let ice = parse_visits(xml).unwrap().remove(0).1;
    let hidden = |e: Option<&Event>| e.unwrap().hidden;
    assert_eq!((hidden(ice.arrival.as_ref()), hidden(ice.departure.as_ref())), (Some(false), Some(true)));
}

// Origin: feature — planned vs changed event data, aac781a; data invented
#[test]
fn events_distinguish_planned_and_changed_data() {
    let doc = roxmltree::Document::parse(
        r#"<x>
            <ar pt="2610240830" ct="2610240842" ppth="A||B" cpth="" cs="c"/>
            <dp pt="2610240833" ppth="C|D" cs="p"/>
            <ar/>
        </x>"#,
    )
    .unwrap();
    let events: Vec<Event> =
        doc.root_element().children().filter(roxmltree::Node::is_element).map(parse_event).collect();

    let changed = &events[0];
    assert_eq!((changed.planned, changed.changed), (Some(at("06:30")), Some(at("06:42"))));
    assert_eq!(changed.planned_path, ["A", "B"], "empty path entries dropped");
    assert_eq!(changed.changed_path, Some(Vec::new()), "a changed path can be empty");
    assert!(changed.path().is_empty(), "the changed path wins even when empty");
    assert!(changed.cancelled);

    let planned = &events[1];
    assert!(!planned.cancelled, "only cs=c cancels");
    assert_eq!(planned.path(), ["C", "D"]);

    let bare = &events[2];
    assert_eq!((bare.planned, bare.changed), (None, None));
    assert_eq!(bare.path(), Vec::<String>::new());
}

// Origin: feature — Berlin local times across DST, aac781a; data invented
#[test]
fn times_are_berlin_local_across_daylight_saving_changes() {
    let cases = [
        ("2610240830", Some(utc(2026, 10, 24, 6, 30))), // CEST, UTC+2
        ("2610260830", Some(utc(2026, 10, 26, 7, 30))), // CET, UTC+1
        ("2610250159", Some(utc(2026, 10, 24, 23, 59))),
        // 02:30 happens twice on 25 October: the earlier (CEST) one.
        ("2610250230", Some(utc(2026, 10, 25, 0, 30))),
        ("2610250300", Some(utc(2026, 10, 25, 2, 0))),
        ("2603290130", Some(utc(2026, 3, 29, 0, 30))),
        ("2603290330", Some(utc(2026, 3, 29, 1, 30))),
        ("2612312359", Some(utc(2026, 12, 31, 22, 59))),
        ("", None),
        ("26102408", None),
        ("2613240830", None),
    ];
    for (text, expected) in cases {
        assert_eq!(parse_time(text), expected, "{text:?}");
    }
}

// Origin: feature — Berlin local hour slots, aac781a; data invented
#[test]
fn hour_slots_are_berlin_local_hours() {
    let cases = [
        (utc(2026, 10, 24, 6, 0), "261024/08"),
        (utc(2026, 10, 24, 5, 59), "261024/07"),
        (utc(2026, 10, 24, 22, 0), "261025/00"),
        // Both 02:xx hours of the DST change night share one slot.
        (utc(2026, 10, 25, 0, 30), "261025/02"),
        (utc(2026, 10, 25, 1, 30), "261025/02"),
        (utc(2026, 10, 25, 2, 0), "261025/03"),
        (utc(2026, 10, 26, 7, 0), "261026/08"),
    ];
    for (t, expected) in cases {
        assert_eq!(slot(t), expected, "{t}");
    }
}

// Origin: feature — merging plan and changes, aac781a; data invented
#[test]
fn merging_a_change_keeps_the_plan_and_applies_live_data() {
    let mut plan = Visit {
        starts: false,
        trip: "1-2610240529".to_owned(),
        seq: 5,
        number: Some(591),
        class: Some(ProductClass::LongDistance),
        category: Some("ICE".to_owned()),
        line: None,
        arrival: Some(Event { planned: Some(at("06:30")), planned_path: vec!["Fulda".to_owned()], ..Event::default() }),
        departure: None,
        stop: None,
    };
    let change = Visit {
        starts: false,
        trip: "1-2610240529".to_owned(),
        seq: 5,
        number: Some(1),
        class: Some(ProductClass::Regional),
        category: Some("RE".to_owned()),
        line: Some("RE7".to_owned()),
        arrival: Some(Event {
            planned: Some(at("06:31")),
            changed: Some(at("06:42")),
            cancelled: true,
            changed_path: Some(vec!["Kassel".to_owned()]),
            ..Event::default()
        }),
        departure: Some(Event { changed: Some(at("06:45")), ..Event::default() }),
        stop: None,
    };
    plan.merge(&change);

    assert_eq!(
        (plan.number, plan.class, plan.category.as_deref()),
        (Some(591), Some(ProductClass::LongDistance), Some("ICE")),
        "plan wins"
    );
    assert_eq!(plan.line.as_deref(), Some("RE7"), "missing fields are filled in");
    let arrival = plan.arrival.as_ref().unwrap();
    assert_eq!(arrival.planned, Some(at("06:30")), "planned time from the plan");
    assert_eq!(arrival.changed, Some(at("06:42")));
    assert!(arrival.cancelled);
    assert_eq!(arrival.planned_path, ["Fulda"]);
    assert_eq!(arrival.path(), ["Kassel"]);
    let departure = plan.departure.as_ref().unwrap();
    assert_eq!((departure.planned, departure.changed), (None, Some(at("06:45"))), "events the plan lacks are added");

    // A later change without new data keeps the earlier live data.
    let mut event = arrival.clone();
    event.merge(&Event::default());
    assert_eq!((event.changed, event.cancelled), (Some(at("06:42")), true));
    assert_eq!(event.path(), ["Kassel"]);
}

/// A change's "hi" survives merging, as a cancellation does: also on an event
/// the plan lacks.
// Origin: recorded — Hamburg Hbf's plan for 6 Dec 2026 13:00 and its change
// document (both queried 6 Dec 2026 12:03), ICE 1022's visit: its departure to
// Hamburg-Altona hidden in both.
// A hidden event only in the change was not seen (2 hidden events in Hamburg
// Hbf's changes, 1 in Dammtor's, none at Harburg or Lüneburg, each hidden in the
// plan too); the plan's visit without its departure (constructed: as for a
// departure the change adds) stands for it. Excerpts: the change's messages
// left out, the arrival's path shortened. Review of PR #157 (round 942).
#[test]
fn a_changes_hidden_event_stays_hidden_when_merged() {
    let plan = r#"<timetable station="Hamburg Hbf"><s id="2719650558248378196-2612060743-10"><tl f="F" t="p" o="80" c="ICE" n="1022"/><ar pt="2612061349" pp="11" fb="ICE 1022" ppth="Frankfurt(Main)Hbf|Essen Hbf"/><dp pt="2612061352" pp="11" fb="ICE 1022" hi="1" ppth="Hamburg-Altona"/></s></timetable>"#;
    let change_xml = r#"<timetable station="Hamburg Hbf" eva="8002549"><s id="2719650558248378196-2612060743-10" eva="8002549"><ar ppth="Frankfurt(Main)Hbf|Essen Hbf" pp="11" ct="2612061424" pt="2612061349" fb="ICE 1022"/><dp ppth="Hamburg-Altona" pp="11" ct="2612061428" pt="2612061352" hi="1" fb="ICE 1022"/><tl f="F" t="p" o="80" c="ICE" n="1022"/></s></timetable>"#;
    let one = |xml: &str| parse_visits(xml).unwrap().into_iter().next().unwrap().1;
    let (mut planned, change) = (one(plan), one(change_xml));
    let hidden = |v: &Visit| (v.arrival.as_ref().and_then(|e| e.hidden), v.departure.as_ref().and_then(|e| e.hidden));
    let mut lacking = Visit { departure: None, ..planned.clone() };
    planned.merge(&change);
    assert_eq!(hidden(&planned), (Some(false), Some(true)));
    lacking.merge(&change);
    assert_eq!(hidden(&lacking), (Some(false), Some(true)));
    // A change without "hi" (invented: the recorded change with "hi" left out,
    // as IRIS sends a change of time alone) keeps the plan's hidden departure
    // hidden: Event.hidden became an Option for OpenBoards (review of PR #162),
    // and merging must still treat "hi" as a cancellation is.
    let (mut planned, quiet) = (one(plan), one(&change_xml.replace(r#" hi="1""#, "")));
    planned.merge(&quiet);
    assert_eq!(hidden(&quiet), (Some(false), Some(false)));
    assert_eq!(hidden(&planned), (Some(false), Some(true)));
}

// ---- station names ----

// Origin: feature — station search pattern order, aac781a; data invented
#[test]
fn station_patterns_try_db_spellings_first() {
    let cases: [(&str, Option<&str>, &[&str]); 11] = [
        ("Mannheim Hauptbahnhof", None, &["Mannheim Hbf", "Mannheim Hauptbahnhof"]),
        ("Hamburg, Hauptbahnhof", None, &["Hamburg Hbf", "Hamburg, Hauptbahnhof"]),
        ("Fulda Bahnhof", None, &["Fulda", "Fulda Bahnhof"]),
        ("Bad Dürkheim, Bahnhof", None, &["Bad Dürkheim", "Bad Dürkheim, Bahnhof"]),
        (
            "Frankfurt (Main) Südbahnhof",
            None,
            &["Frankfurt(Main)Süd", "Frankfurt(M) Süd", "Frankfurt (Main) Südbahnhof"],
        ),
        (
            "Frankfurt (Main) Flughafen Fernbahnhof",
            None,
            &[
                "Frankfurt(Main)Flughafen Fernbahnhof",
                "Frankfurt(M) Flughafen Fernbf",
                "Frankfurt (Main) Flughafen Fernbahnhof",
            ],
        ),
        ("Hamburg Hbf", Some("de-DELFI_de:02000:10950"), &["Hamburg Hbf"]),
        ("København H", Some("dk-rejseplanen_000008600626"), &["8600626", "København H"]),
        ("Malmö C", Some("se-Trafiklab_740000003"), &["Malmö C"]),
        // DB spells the station word differently, or only a bus stop with it.
        ("Kolding St.", Some("dk-rejseplanen_000008600083"), &["8600083", "Kolding St.", "Kolding"]),
        ("Emmaboda station", None, &["Emmaboda station", "Emmaboda"]),
    ];
    for (name, stop_id, expected) in cases {
        assert_eq!(station_patterns(name, stop_id), expected, "{name} / {stop_id:?}");
    }
}

// Origin: review — hunter on #225: EFA was asked nothing for Singen, Waldshut, Lörrach Hbf and Aachen Hbf; names, ids and positions real (Transitous, 2 Jan 2027), Mannheim's name too. Invented: Zürich's stop named as a German station, a German number for a name DB's table lacks, and one for Bürstadt (Ried), which the table has without DHID (8098360)
#[test]
fn a_german_stations_dhid_whichever_feed_numbers_it() {
    for (name, id, position, expected) in [
        ("MANNHEIM HBF", "at-Railway-Current-Reference-Data-2026_de:08222:2417:4:2", None, Some("de:08222:2417")),
        (
            "Singen (Hohentwiel)",
            "ch-opentransportdataswiss27_Parent8014558",
            Some((47.758_877, 8.841_273)),
            Some("de:08335:6588"),
        ),
        ("Waldshut", "ch-opentransportdataswiss27_Parent8014474", Some((47.621_372, 8.219_521)), Some("de:08337:6575")),
        (
            "Lörrach, Hauptbahnhof",
            "ch-opentransportdataswiss27_Parent8014441",
            Some((47.614_056, 7.665_423)),
            Some("de:08336:6600"),
        ),
        ("Aachen, Hbf", "be-sncb_8015345", Some((50.767_76, 6.091_39)), Some("de:05334:1008")),
        ("Waldshut", "ch-opentransportdataswiss27_Parent8503000", Some((47.378, 8.54)), None),
        ("Nirgendwo", "ch-opentransportdataswiss27_Parent8014474", None, None),
        ("Bürstadt (Ried)", "be-sncb_8098360", None, None),
        ("Waldshut", "x_1", None, None),
    ] {
        let stop = Stop { id: id.to_owned(), name: name.to_owned(), position };
        assert_eq!(dhid(&stop), expected, "{name} {id}");
    }
}

// Origin: feature — EVA numbers in stop ids, aac781a; data invented
#[test]
fn eva_numbers_in_stop_ids() {
    let cases = [
        ("dk-rejseplanen_000008600626", Some("8600626")),
        ("dk-rejseplanen_000008020400", Some("8020400")),
        ("8000244", Some("8000244")),
        ("de-DELFI_000008601770", Some("8601770")),
        // Swedish ids (74…), too long, too short, digits not at the end.
        ("dk-rejseplanen_000007400002", None),
        ("se-Trafiklab_740000002", None),
        ("x_80002440", None),
        ("de-DELFI_de:02000:10950", None),
        ("de-DELFI_de:08222:2417:5:5", None),
        ("8000244_G", None),
        ("", None),
    ];
    for (id, expected) in cases {
        assert_eq!(embedded_eva(id).as_deref(), expected, "{id:?}");
    }
}

// Origin: feature — rail EVA shape, aac781a; data invented
#[test]
fn rail_evas_have_seven_digits_starting_with_8() {
    let cases = [
        ("8000244", true),
        ("8600626", true),
        ("210303", false),
        ("7400002", false),
        ("80002445", false),
        ("800024a", false),
        ("", false),
    ];
    for (eva, expected) in cases {
        assert_eq!(is_rail_eva(eva), expected, "{eva:?}");
    }
}

// Origin: feature — URL encoding, aac781a; data invented
#[test]
fn urlencode_keeps_names_in_one_path_segment() {
    let cases = [
        ("Frankfurt(Main)Süd", "Frankfurt(Main)S%C3%BCd"),
        ("Frankfurt(M) Süd", "Frankfurt(M)%20S%C3%BCd"),
        ("Köln Messe/Deutz", "K%C3%B6ln%20Messe%2FDeutz"),
        ("a?b#c&d%e+f", "a%3Fb%23c%26d%25e%2Bf"),
        ("Halle(Saale)Hbf-Gl._1", "Halle(Saale)Hbf-Gl._1"),
    ];
    for (input, expected) in cases {
        assert_eq!(urlencode(input), expected, "{input:?}");
    }
}

// Origin: feature — rail-only station search answers, aac781a; data invented
#[test]
fn station_search_answers_keep_rail_stations_only() {
    let xml = stations_xml(&[("Altona Bahnhof (McDonald), Hamburg", "210303"), ("Hamburg-Altona", "8002553")]);
    let stations = parse_stations(&xml).unwrap();
    assert_eq!(stations.len(), 1);
    assert_eq!((stations[0].eva.as_str(), stations[0].name.as_str()), ("8002553", "Hamburg-Altona"));
    assert!(parse_stations("<stations><station").is_err());
}

// Origin: feature — station cache line format, aac781a; data invented
#[test]
fn station_cache_lines() {
    let text = "Jungfernstieg\t\t\n\
                Schleswig\t8005362\tSchleswig\n\
                Altona\t210303\tAltona Bahnhof (McDonald), Hamburg\n\
                not a cache line\n\
                Kassel\t\t\n\
                Kassel\t8000193\tKassel Hbf\n";
    let cache = parse_station_cache(text);
    assert!(matches!(cache.get("Jungfernstieg"), Some(None)), "negative entries are kept");
    let schleswig = cache["Schleswig"].as_ref().unwrap();
    assert_eq!((schleswig.eva.as_str(), schleswig.name.as_str()), ("8005362", "Schleswig"));
    assert!(!cache.contains_key("Altona"), "bus stops from older versions are looked up again");
    assert!(!cache.contains_key("not a cache line"));
    assert_eq!(cache["Kassel"].as_ref().map(|s| s.eva.as_str()), Some("8000193"), "the latest line wins");
    assert_eq!(cache.len(), 3);
}

// ---- client ----

// Origin: feature — exact-name resolve, aac781a; data invented
#[tokio::test]
async fn resolve_prefers_the_exact_name() {
    let fake = Arc::new(Fake::default());
    fake.on("/station/Testheim", 200, &stations_xml(&[("Testheim-Horas", "8000998"), ("Testheim", "8000999")]));
    let db = client(&fake).await;
    let station = db.resolve("Testheim Bahnhof", None, None).await.unwrap().unwrap();
    assert_eq!((station.eva.as_str(), station.name.as_str()), ("8000999", "Testheim"));
    assert_eq!(fake.log(), ["/station/Testheim"]);
}

// Origin: feature — DB places are rail stops in Germany plus the ends, aac781a (direct commit, no PR), moved into DB's `identify`; data invented. A planner's stop in another time zone isn't DB's and isn't looked up; one DB lacks is no warning, a name on a train's route DB lacks is.
#[tokio::test]
async fn db_identifies_stops_in_germany_and_names_on_routes() {
    use crate::timetable::{BoardSource, Spot};
    let fake = Arc::new(Fake::default());
    let db = client(&fake).await;
    let stop = |name, tz| Spot { stop_id: Some("x"), tz, ..Spot::named(name) };
    let found = Identified::Found(Ident { source: SOURCE, id: "8000115".to_owned(), name: Some("Fulda".to_owned()) });
    assert_eq!(db.identify(stop("Fulda", Some("Europe/Berlin"))).await, found);
    assert_eq!(db.identify(stop("Fulda", None)).await, found);
    assert_eq!(db.identify(stop("København H", Some("Europe/Copenhagen"))).await, Identified::Not);
    assert_eq!(db.identify(stop("Testheim", Some("Europe/Berlin"))).await, Identified::Not);
    assert_eq!(
        db.identify(Spot::named("Testheim")).await,
        Identified::Missing("DB has no station named Testheim".to_owned())
    );
    assert!(fake.log().iter().all(|path| !path.contains("K%C3%B8benhavn")), "{:?}", fake.log());
}

// Origin: bug — routes said "Berlin Hbf" and "Planegg", their stations' idents
// "Berlin Hauptbahnhof" and "Planegg (Krailling)"; the answers are invented
#[tokio::test]
async fn routes_of_both_apis_name_stations_as_their_idents_do() {
    use crate::timetable::{BoardSource, Spot};
    let fake = Arc::new(Fake::default());
    // Timetables' search finds what the table has under another name.
    fake.on("/station/Planegg", 200, &stations_xml(&[("Planegg", "8004827")]));
    let db = client(&fake).await;
    let ident = async |name: &str| match db.identify(Spot::named(name)).await {
        Identified::Found(ident) => ident.name.unwrap(),
        other => panic!("{name}: {other:?}"),
    };
    let (berlin, planegg) = (ident("Berlin Hbf").await, ident("Planegg").await);
    assert_eq!((berlin.as_str(), planegg.as_str()), ("Berlin Hauptbahnhof", "Planegg (Krailling)"));

    let plan = r#"<timetable><s id="1-2612161300-1"><tl c="EC" n="1"/><dp pt="2612161300" ppth="Kolding st|Berlin Hbf"/></s></timetable>"#;
    let visits = parse_visits(plan).unwrap();
    assert_eq!(visits[0].1.departure.as_ref().unwrap().path(), ["Kolding st", berlin.as_str()]);

    let board = serde_json::json!({
        "departures": [{
            "evaNumber": "8000152",
            "timeSchedule": "2026-12-16T13:00:00+01:00",
            "time": "2026-12-16T13:00:00+01:00",
            "timeType": "SCHEDULE",
            "journeyInfo": {
                "origin": { "evaNumber": "8000152" },
                "destination": { "evaNumber": "8011160" },
                "scheduledStartTime": "2026-12-16T13:00:00+01:00",
            },
            "transport": {
                "type": "INTERCITY_TRAIN", "category": "IC", "journeyNumber": 1,
                "via": [{ "evaNumber": "8004827" }, { "evaNumber": "8601318" }],
            },
        }],
        "stopPlaces": [
            { "evaNumber": "8004827", "localizedNames": [{ "name": "Planegg" }] },
            { "evaNumber": "8601318", "localizedNames": [{ "name": "Kolding st" }] },
            { "evaNumber": "8011160", "localizedNames": [{ "name": "Berlin Hbf" }] },
        ],
    });
    let window = openboards::hour_window("2026-12-16T13:00:00+01:00".parse().unwrap()).unwrap();
    let answer = openboards::parse(&board.to_string(), openboards::Board::Departures, window).unwrap();
    assert_eq!(answer.visits[0].departure.as_ref().unwrap().path(), [planegg.as_str(), "Kolding st", berlin.as_str()]);
}

// Origin: bug — Timetables gives no numbers, and its routes kept names the
// station table spells otherwise; Köln's, Munich's and Ludwigshafen's recorded
// (Graz Hbf, 14 Dec 2026; Mannheim Hbf, 24 Oct; OpenBoards), the train invented
#[tokio::test]
async fn timetables_routes_name_stations_as_planners_stops_there_are_identified() {
    use crate::timetable::{BoardSource, Spot};
    let db = client(&Arc::new(Fake::default())).await;
    for (on_route, name, stop_id) in [
        ("Köln Messe/Deutz Gl.11-12", "Köln Messe/Deutz Bf", "de-DELFI_de:05315:11901"),
        ("München Hbf Gl.27-36", "München Hauptbahnhof", "de-DELFI_de:09162:100"),
        ("München Hbf Gl.5-10", "München Hauptbahnhof", "de-DELFI_de:09162:100"),
        ("Ludwigshafen(Rh)Hbf", "Ludwigshafen (Rhein) Hauptbahnhof", "de-DELFI_de:07314:2080"),
        ("Celle", "Celle Bahnhof", "de-DELFI_de:03351:50"),
    ] {
        let Identified::Found(ident) = db.identify(Spot { stop_id: Some(stop_id), ..Spot::named(name) }).await else {
            panic!("DB has {name}");
        };
        let plan = format!(
            r#"<timetable><s id="1-2612141300-2"><tl c="ICE" n="1"/><ar pt="2612141955" ppth="{on_route}|Salzburg Hbf" cpth="{on_route}"/></s></timetable>"#
        );
        let visits = parse_visits(&plan).unwrap();
        let arrival = visits[0].1.arrival.as_ref().unwrap();
        let station = ident.name.unwrap();
        assert_eq!(arrival.planned_path, [station.as_str(), "Salzburg Hbf"]);
        assert_eq!(arrival.changed_path.as_deref(), Some([station].as_slice()));
    }
}

// Origin: bug — Timetables' search took Munich's "Laim" for Laimach
// Regionalmuseum (Austria) and knew no "Donnersbergerbrücke"; stops as
// Transitous has them, the wrong pick as stations-2.tsv held it, Dec 2026
#[tokio::test]
async fn stations_the_table_knows_are_not_looked_up() {
    let fake = Arc::new(Fake::default());
    let db = client(&fake).await;
    let wrong = Station { eva: "8102044".to_owned(), name: "Laimach Regionalmuseum".to_owned() };
    lock(&db.stations).insert("Laim".to_owned(), Some(wrong));
    let cases = [
        ("Laim", Some("de-DELFI_de:09162:9:1:1"), "München-Laim Pbf"),
        ("Donnersbergerbrücke", Some("de-DELFI_de:09162:8"), "München Donnersbergerbrücke"),
        ("Fulda", Some("dk-rejseplanen_000008000115"), "Fulda"),
        ("Frankfurt (Main) Hauptbahnhof", None, "Frankfurt (Main) Hbf"),
        ("Frankfurt (Main) Flughafen Fernbahnhof", None, "Frankfurt am Main Flughafen Fernbahnhof"),
        ("Königstraße", Some("de-DELFI_de:02000:80952"), "Königstraße"),
        // As boards name them on trains' routes.
        ("Kassel-Wilhelmshöhe", None, "Kassel-Wilhelmshöhe"),
        ("Berlin Hbf", None, "Berlin Hauptbahnhof"),
    ];
    for (name, stop_id, expected) in cases {
        let station = db.resolve(name, stop_id, None).await.unwrap();
        assert_eq!(station.map(|s| s.name).as_deref(), Some(expected), "{name}");
    }
    assert_eq!(fake.log(), Vec::<String>::new(), "nothing asked");
    // A number that isn't of the stop's place is no answer (Fulda's here).
    assert!(db.resolve("Testheim", Some("dk-rejseplanen_000008000115"), None).await.unwrap().is_none());
    assert!(fake.count("/station/") > 0);
}

// Origin: feature — OpenStation names Hamburg's S-Bahn stations without the
// city; the stops elsewhere are invented
#[tokio::test]
async fn a_stop_elsewhere_is_not_the_tables_station_of_its_name() {
    let fake = Arc::new(Fake::default());
    let db = client(&fake).await;
    // By its DHID (Karlsruhe's district), or lying in Sweden.
    let karlsruhe = db.resolve("Königstraße", Some("de-KVV_de:08212:99999"), None).await.unwrap();
    assert!(karlsruhe.is_none(), "{karlsruhe:?}");
    let sweden = db.resolve("Königstraße", Some("x"), Some((56.92, 12.5))).await.unwrap();
    assert!(sweden.is_none(), "{sweden:?}");
    assert_eq!(fake.count("/station/"), 2, "Timetables is asked: {:?}", fake.log());
}

// Origin: feature — DB takes no new Timetables subscriptions (Nov 2026) and
// switches it off around mid-2027; its refusal is invented (401 as for wrong
// keys), the boards recorded (Flensburg, 7 Dec 2026)
#[tokio::test]
async fn german_stations_get_boards_without_timetables() {
    use crate::timetable::{BoardSource, Spot};
    let fake = Arc::new(Fake::default());
    fake.on("/station/Unbekannt", 401, "not subscribed");
    openboards_hours(&fake, 8, &FLENSBURG_DEPARTURES, &FLENSBURG_ARRIVALS);
    let db = client(&fake).await;
    let stop = Spot { stop_id: Some("de-DELFI_de:01001:27253"), ..Spot::named("Flensburg Bahnhof") };
    let Identified::Found(ident) = db.identify(stop).await else { panic!("Flensburg") };
    let (visits, _) = db.visits(&ident.id, &[berlin_hour(2026, 12, 7, 8)], &|_, _| {}).await.unwrap();
    assert!(!visits.is_empty() && db.boarded());
    assert!(fake.log().iter().all(|path| path.starts_with("/ob/")), "{:?}", fake.log());
    // A station the table lacks isn't found, and the refusal is said.
    let refused = Identified::Unavailable(TIMETABLES_REFUSED.to_owned());
    assert_eq!(db.identify(Spot::named("Unbekannt")).await, refused);
}

// Origin: review — of the fix for Timetables' refusal blocking Rejseplanen's boards: a search looks its stations up all at once, so each still sent a request refused already; data invented (401 as for a missing subscription). The point: only the requests out when the first refusal comes are sent, and none waits for the quota.
#[tokio::test]
async fn lookups_waiting_when_timetables_refuses_the_credentials_are_not_sent() {
    use crate::timetable::{BoardSource, Spot};
    let names: Vec<String> = (0..=REQUESTS_PER_MINUTE).map(|n| format!("Unbekannt {n}")).collect();
    let fake = Arc::new(Fake::default());
    for name in &names {
        fake.on(&format!("/station/{}", urlencode(name)), 401, "not subscribed");
    }
    let db = client(&fake).await;
    let found = futures::future::join_all(names.iter().map(|name| db.identify(Spot::named(name)))).await;
    let refused = Identified::Unavailable(TIMETABLES_REFUSED.to_owned());
    assert!(found.iter().all(|f| *f == refused), "{found:?}");
    let sent = fake.count("/station/");
    assert!((1..=MAX_CONCURRENT_REQUESTS).contains(&sent), "{sent} requests");
    assert_eq!(db.waited(), Duration::ZERO);
}

// Origin: feature — same-place resolve fallback, aac781a; data invented
#[tokio::test]
async fn resolve_falls_back_to_the_same_place_skipping_bus_stops_and_other_places() {
    let fake = Arc::new(Fake::default());
    fake.on(
        "/station/Testheim",
        200,
        &stations_xml(&[("Testheim ZOB", "123456"), ("Neustadt(Weinstr)Hbf", "8000276"), ("Testheim-Nord", "8000998")]),
    );
    let db = client(&fake).await;
    let station = db.resolve("Testheim Bahnhof", None, None).await.unwrap().unwrap();
    assert_eq!(station.eva, "8000998");
}

// Origin: bug — stations got replacement bus stops' EVA numbers (Padborg/Kolding; RJ 385 9 min late at Hamburg-Altona), c3817dc (PR #126); data real (Nykøbing F names/EVAs from DB station search)
#[tokio::test]
async fn resolve_takes_the_station_the_stop_ids_eva_names_whatever_its_name() {
    let fake = Arc::new(Fake::default());
    fake.on("/station/8600551", 200, &stations_xml(&[("Nykøbing (Falster)", "8600551")])).on(
        "/station/Nyk%C3%B8bing%20F%20St.",
        200,
        &stations_xml(&[("Nykøbing F St", "8650551")]),
    );
    let db = client(&fake).await;
    let station = db.resolve("Nykøbing F St.", Some("dk-rejseplanen_000008600551"), None).await.unwrap().unwrap();
    assert_eq!(station.eva, "8600551");
    assert_eq!(fake.log(), ["/station/8600551"]);
}

// Origin: bug — Padborg St. resolved to its replacement bus stop, c3817dc (PR #126); data real (DB station search for Padborg)
#[tokio::test]
async fn resolve_prefers_the_station_under_another_spelling_to_a_bus_stop_named_like_it() {
    let fake = Arc::new(Fake::default());
    // DB's search for "Padborg St." finds only the replacement bus stop; the
    // station is "Padborg st", and its board is the one with the trains.
    fake.on("/station/Padborg%20St.", 200, &stations_xml(&[("Padborg St. (togbus)", "8650100")])).on(
        "/station/Padborg",
        200,
        &stations_xml(&[("Padborg st", "8601899")]),
    );
    let db = client(&fake).await;
    let station = db.resolve("Padborg St.", None, None).await.unwrap().unwrap();
    assert_eq!((station.eva.as_str(), station.name.as_str()), ("8601899", "Padborg st"));
}

// Origin: bug — Padborg St. resolve with a failing later pattern, c3817dc (PR #126); data invented (real names, simulated failure)
#[tokio::test]
async fn a_later_pattern_failing_keeps_the_station_of_the_same_place_found_before_uncached() {
    let fake = Arc::new(Fake::default());
    fake.on("/station/Padborg%20St.", 200, &stations_xml(&[("Padborg St. (togbus)", "8650100")]));
    for _ in 0..MAX_ATTEMPTS {
        fake.on("/station/Padborg", 500, "upstream down");
    }
    fake.on("/station/Padborg%20St.", 200, &stations_xml(&[("Padborg St. (togbus)", "8650100")])).on(
        "/station/Padborg",
        200,
        &stations_xml(&[("Padborg st", "8601899")]),
    );
    let db = client(&fake).await;
    let station = db.resolve("Padborg St.", None, None).await.unwrap().unwrap();
    assert_eq!(station.eva, "8650100", "the lookup doesn't fail for the pattern after it");
    // Not kept: once DB answers again, the next lookup finds the station.
    let again = db.resolve("Padborg St.", None, None).await.unwrap().unwrap();
    assert_eq!(again.eva, "8601899");
}

// Origin: recorded — Transitous, 7 Dec 2026: Entur's copy of Öresundståg
// Göteborg → Köpenhamn on 8 Dec (trip ...ServiceJourney:121120000398364706)
// calls at Falkenberg station, no-Entur_NSR:Quay:109089, at 56.9196° N
// 12.5081° E with tz Europe/Berlin, so asked at DB (hunter on #167). DB's
// answers the same day: "Falkenberg station" none, "Falkenberg" only
// Falkenberg(Elster) 8010103. DELFI's Falkenberg stop in Bavaria
// (de-DELFI_de:09175:4155:0:1, 48.0351° N 11.8912° E) still gets it. A
// lookup of the name with no id nor position takes it too, as
// stations-2.tsv here holds "Falkenberg station → Falkenberg(Elster)": the
// stop outside Germany doesn't get that answer.
#[tokio::test]
async fn a_stop_outside_germany_whose_id_names_no_country_gets_no_german_station() {
    let fake = Arc::new(Fake::default());
    for _ in 0..2 {
        fake.on("/station/Falkenberg%20station", 200, &stations_xml(&[]));
    }
    for _ in 0..3 {
        fake.on("/station/Falkenberg", 200, &stations_xml(&[("Falkenberg(Elster)", "8010103")]));
    }
    let db = client(&fake).await;
    let unplaced = db.resolve("Falkenberg station", None, None).await.unwrap();
    assert_eq!(unplaced.map(|s| s.eva).as_deref(), Some("8010103"));
    let swedish = db
        .resolve("Falkenberg station", Some("no-Entur_NSR:Quay:109089"), Some((56.919_647, 12.508_104)))
        .await
        .unwrap();
    assert_eq!(swedish.map(|s| s.eva), None);
    let bavarian = db.resolve("Falkenberg", Some("de-DELFI_de:09175:4155:0:1"), Some((48.035_13, 11.891_224)));
    assert_eq!(bavarian.await.unwrap().map(|s| s.eva).as_deref(), Some("8010103"));
    // A new client reads them back from the station cache file, the stop
    // outside Germany apart from the unplaced name, without asking.
    let empty = Arc::new(Fake::default());
    let again = client(&empty).await;
    let unplaced = again.resolve("Falkenberg station", None, None).await.unwrap();
    assert_eq!(unplaced.map(|s| s.eva).as_deref(), Some("8010103"));
    let swedish = again.resolve("Falkenberg station", Some("no-Entur_NSR:Quay:109089"), Some((56.919_647, 12.508_104)));
    assert_eq!(swedish.await.unwrap().map(|s| s.eva), None);
    assert_eq!(empty.log(), Vec::<String>::new(), "nothing asked");
}

// Origin: review — hunter on this fix: Copenhagen's "Husum St.", the end of a search, was DB's Husum in Nordfriesland, as DB's search finds only that one under "Husum"; answers and Husum St.'s number invented, its position rough
#[tokio::test]
async fn a_stop_outside_germany_gets_no_german_station_of_its_very_name() {
    let fake = Arc::new(Fake::default());
    fake.on("/station/Husum", 200, &stations_xml(&[("Husum", "8000181")]));
    // Not in the station table, so searched for wherever the stop lies.
    fake.on("/station/Testheim", 200, &stations_xml(&[("Testheim", "8000999")]));
    fake.on("/station/Beidheim", 200, &stations_xml(&[("Beidheim", "8000998"), ("Beidheim st", "8600998")]));
    let copenhagen = Some((55.71, 12.48));
    let danish = Some("dk-rejseplanen_000008600999");
    let cases = [
        ("Husum St.", danish, copenhagen, None),
        ("Husum St.", Some("no-Entur_NSR:Quay:1"), copenhagen, None),
        // Without a position the name's match stands: DB may number a station
        // across the border otherwise. Each keeps its own answer.
        ("Testheim St.", danish, None, Some("8000999")),
        ("Testheim St.", danish, copenhagen, None),
        ("Beidheim St.", danish, copenhagen, Some("8600998")),
    ];
    let db = client(&fake).await;
    for (name, stop_id, position, expected) in cases {
        let station = db.resolve(name, stop_id, position).await.unwrap();
        assert_eq!(station.map(|s| s.eva).as_deref(), expected, "{name} {stop_id:?} {position:?}");
    }
    // A new client reads them back from the station cache file.
    let empty = Arc::new(Fake::default());
    let again = client(&empty).await;
    for (name, stop_id, position, expected) in cases {
        let station = again.resolve(name, stop_id, position).await.unwrap();
        assert_eq!(station.map(|s| s.eva).as_deref(), expected, "{name} {stop_id:?} {position:?}, cached");
    }
    assert_eq!(empty.log(), Vec::<String>::new(), "nothing asked");
}

// Origin: review — hunter on #214: Tirol's Westendorf, the end of a search, was DB's Westendorf near Augsburg, as it lies in the box around Germany. Ids and positions as Transitous has them (1 Jan 2027), but Falkenberg's, invented, as are DB's answers
#[tokio::test]
async fn a_stop_whose_id_names_another_country_gets_no_station_of_the_table() {
    let fake = Arc::new(Fake::default());
    fake.on("/station/Westendorf", 200, &stations_xml(&[("Westendorf", "8006363")]));
    for _ in 0..2 {
        fake.on("/station/Falkenberg", 200, &stations_xml(&[("Falkenberg(Elster)", "8010103")]));
    }
    fake.on("/station/Basel%20Bad%20Bf", 200, &stations_xml(&[("Basel Bad Bf", "8000026")]));
    let tirol = Some("at-Railway-Current-Reference-Data-2026_Pat:47:1165");
    let cases = [
        ("Westendorf Bahnhof", tirol, Some((47.441_303, 12.2229)), None),
        ("Westendorf", Some("de-DELFI_de:09772:4450"), Some((48.571_846, 10.843_37)), Some("8006363")),
        // Each keeps its own answer.
        ("Falkenberg", None, None, Some("8010103")),
        ("Falkenberg", Some("at-Railway-Current-Reference-Data-2026_Pat:47:1"), Some((47.5, 12.2)), None),
        // DB's own station in Switzerland, numbered as a German one.
        ("Basel Bad Bf", Some("de-DELFI_ch:23005:6"), Some((47.567_795, 7.606_924)), Some("8000026")),
        // Swiss numbers don't tell the country, nor do Rejseplanen's.
        (
            "Konstanz, Bahnhof",
            Some("ch-opentransportdataswiss27_ch:1:sloid:1101535"),
            Some((47.659, 9.177)),
            Some("8003400"),
        ),
        ("Flensburg St.", Some("dk-rejseplanen_000008600313"), Some((54.77, 9.44)), Some("8000103")),
    ];
    let db = client(&fake).await;
    for (name, stop_id, position, expected) in cases {
        let station = db.resolve(name, stop_id, position).await.unwrap();
        assert_eq!(station.map(|s| s.eva).as_deref(), expected, "{name} {stop_id:?}");
    }
    // A new client reads them back from the station cache file.
    let empty = Arc::new(Fake::default());
    let again = client(&empty).await;
    for (name, stop_id, position, expected) in cases {
        let station = again.resolve(name, stop_id, position).await.unwrap();
        assert_eq!(station.map(|s| s.eva).as_deref(), expected, "{name} {stop_id:?}, cached");
    }
    assert_eq!(empty.log(), Vec::<String>::new(), "nothing asked");
}

// Origin: review — hunter on #167: no test sent the same-place fallback a
// stop whose id names a country. Data real but the failure: DB's answers (7
// Dec 2026) for 8600100 (none), "Padborg St." (only the bus stop "Padborg
// St. (togbus)", 8650100) and Rejseplanen's id for Padborg St.
// (dk-rejseplanen_000008600100, its LocMatch the same day); "Padborg"
// failing is invented, as above, so the fallback is all there is. A Danish
// stop takes a Danish station of the same place.
#[tokio::test]
async fn a_stop_naming_its_country_takes_a_station_of_the_same_place_there() {
    let fake = Arc::new(Fake::default());
    fake.on("/station/8600100", 200, &stations_xml(&[]));
    fake.on("/station/Padborg%20St.", 200, &stations_xml(&[("Padborg St. (togbus)", "8650100")]));
    for _ in 0..MAX_ATTEMPTS {
        fake.on("/station/Padborg", 500, "upstream down");
    }
    let db = client(&fake).await;
    let station = db.resolve("Padborg St.", Some("dk-rejseplanen_000008600100"), None).await.unwrap().unwrap();
    assert_eq!(station.eva, "8650100");
}

// Origin: feature — resolve pattern order, aac781a; data invented
#[tokio::test]
async fn resolve_tries_patterns_in_order_starting_with_the_embedded_eva() {
    let fake = Arc::new(Fake::default());
    fake.on("/station/Testheim(M)%20S%C3%BCd", 200, &stations_xml(&[("Testheim(M) Süd", "8000999")]));
    fake.on("/station/8600626", 200, &stations_xml(&[("København H", "8600626")]));
    let db = client(&fake).await;

    let sued = db.resolve("Testheim (Main) Südbahnhof", None, None).await.unwrap().unwrap();
    assert_eq!(sued.eva, "8000999");
    let koebenhavn = db.resolve("København H", Some("dk-rejseplanen_000008600626"), None).await.unwrap().unwrap();
    assert_eq!(koebenhavn.eva, "8600626");

    let log = fake.log();
    let sued_requests: Vec<&str> = log.iter().map(String::as_str).filter(|p| p.contains("Main")).collect();
    assert_eq!(sued_requests, ["/station/Testheim(Main)S%C3%BCd"], "stops at the first pattern that finds it");
    assert!(log.contains(&"/station/Testheim(M)%20S%C3%BCd".to_owned()));
    assert_eq!(log.last().map(String::as_str), Some("/station/8600626"), "the EVA alone is enough");
}

// Origin: recorded — Göteborg C → Bad Dürkheim, 21 Dec 2026, searched 7 Dec
// 2026: Transitous's copy of Öresundståg 1043 from Rejseplanen's feed calls
// at Falkenberg (dk-rejseplanen_000007401579, tz Europe/Berlin, so asked at
// DB), which got DB's Falkenberg(Elster). DB's station search for
// "Falkenberg" (7 Dec 2026) finds only that one, 8010103. Trafiklab's id for
// the same station (Transitous's geocoder, 7 Dec) is se-Trafiklab_740001579
// (hunter on #167).
#[tokio::test]
async fn a_station_of_the_same_place_is_of_the_stops_country() {
    let fake = Arc::new(Fake::default());
    fake.on("/station/Falkenberg", 200, &stations_xml(&[("Falkenberg(Elster)", "8010103")]));
    let db = client(&fake).await;
    // A German stop of that name (no UIC number in its id) still gets it.
    let german = db.resolve("Falkenberg", Some("de-DELFI_de:09175:4155:0:1"), None).await.unwrap();
    assert_eq!(german.map(|s| s.eva).as_deref(), Some("8010103"));
    // The Swedish one gets none, although DB's answer for the name is known.
    for id in ["dk-rejseplanen_000007401579", "se-Trafiklab_740001579"] {
        let swedish = db.resolve("Falkenberg", Some(id), None).await.unwrap();
        assert_eq!(swedish.map(|s| s.eva), None, "{id}");
    }
    // A new client reads the answers back from the station cache file, each
    // under its own country, without asking (hunter on #168).
    let empty = Arc::new(Fake::default());
    let again = client(&empty).await;
    let german = again.resolve("Falkenberg", Some("de-DELFI_de:09175:4155:0:1"), None).await.unwrap();
    assert_eq!(german.map(|s| s.eva).as_deref(), Some("8010103"));
    let swedish = again.resolve("Falkenberg", Some("dk-rejseplanen_000007401579"), None).await.unwrap();
    assert_eq!(swedish.map(|s| s.eva), None);
    assert_eq!(empty.log(), Vec::<String>::new(), "nothing asked");
}

// Origin: feature — DB takes no new Timetables subscriptions (Nov 2026) and
// switches it off around mid-2027; its refusal and the cached miss are
// invented, the boards recorded (Frankfurt Hbf, 6 Dec 2026, Flensburg, 7 Dec)
#[tokio::test]
async fn stations_on_openboards_routes_are_known_without_timetables() {
    use crate::timetable::{BoardSource, Spot};
    let fake = Arc::new(Fake::default());
    fake.on("/station/Basel%20Bad%20Bf", 401, "not subscribed");
    openboards_hours(&fake, 15, &FRANKFURT_DEPARTURES, &FRANKFURT_ARRIVALS);
    openboards_hours(&fake, 8, &FLENSBURG_DEPARTURES, &FLENSBURG_ARRIVALS);
    let db = client(&fake).await;
    let refused = Identified::Unavailable(TIMETABLES_REFUSED.to_owned());
    assert_eq!(db.identify(Spot::named("Basel Bad Bf")).await, refused, "before any board");
    assert_eq!(fake.count("/station/"), 1);
    // A miss kept from when Timetables answered 404.
    lock(&db.stations).insert("Kolding st".to_owned(), None);

    let mut on_routes = std::collections::BTreeSet::new();
    for (eva, hour) in [("8000105", berlin_hour(2026, 12, 6, 16)), ("8000103", berlin_hour(2026, 12, 7, 8))] {
        let (visits, _) = db.visits(eva, &[hour], &|_, _| {}).await.unwrap();
        let long_distance = visits.iter().filter(|v| v.class == Some(ProductClass::LongDistance));
        on_routes.extend(long_distance.filter_map(|v| v.departure.as_ref()).flat_map(|e| e.path().iter().cloned()));
    }
    let mut found = HashMap::new();
    for name in &on_routes {
        let Identified::Found(ident) = db.identify(Spot::named(name)).await else { panic!("{name}") };
        assert_eq!(ident.name.as_ref(), Some(name), "as the route names it");
        found.insert(name.as_str(), ident.id);
    }
    for (name, eva) in [
        ("Basel Bad Bf", "8000026"),
        ("Basel SBB", "8500010"),
        ("Kolding st", "8601318"),
        // "Köln Messe/Deutz Gl.11-12" (8073368) by the table's name: its station.
        ("Köln Messe/Deutz", "8003368"),
    ] {
        assert_eq!(found.get(name).map(String::as_str), Some(eva), "{name}");
    }
    assert_eq!(fake.count("/station/"), 1, "nothing more asked: {:?}", fake.log());
}

// Origin: feature — a route's name is OpenBoards', a planner's stop of that
// name may be elsewhere; the board is recorded (Flensburg, 7 Dec 2026), the
// stops and the numbers other than Kolding's invented
#[tokio::test]
async fn only_a_bare_name_with_a_station_number_is_a_station_on_openboards_routes() {
    let fake = Arc::new(Fake::default());
    // Hungary's numbers start with 55, which the station search leaves out too.
    let departures = FLENSBURG_DEPARTURES[0].replace("8601899", "5500017");
    fake.on("/ob/departures", 200, &departures).on("/ob/arrivals", 404, "");
    let db = client(&fake).await;
    db.visits("8000103", &[berlin_hour(2026, 12, 7, 8)], &|_, _| {}).await.unwrap();
    assert_eq!(db.resolve("Kolding st", None, None).await.unwrap().map(|s| s.eva), Some("8601318".to_owned()));
    assert_eq!(fake.count("/station/"), 0);
    for (name, stop_id, position) in
        [("Kolding st", Some("x"), None), ("Kolding st", None, Some((55.490_84, 9.481_53))), ("Padborg st", None, None)]
    {
        let asked = fake.count("/station/");
        assert!(db.resolve(name, stop_id, position).await.unwrap().is_none(), "{name} {stop_id:?} {position:?}");
        assert!(fake.count("/station/") > asked, "Timetables is asked: {name} {stop_id:?} {position:?}");
    }
}

// Origin: feature — disk cache of lookups, aac781a; data invented
#[tokio::test]
async fn resolve_caches_hits_and_misses_on_disk() {
    let fake = Arc::new(Fake::default());
    fake.on("/station/Cacheort", 200, &stations_xml(&[("Cacheort", "8000901")]));
    let db = client(&fake).await;
    assert_eq!(db.resolve("Cacheort", None, None).await.unwrap().map(|s| s.eva), Some("8000901".to_owned()));
    assert!(db.resolve("Nirgendwo Bahnhof", None, None).await.unwrap().is_none());
    let asked = fake.log().len();
    assert_eq!(asked, 3, "Cacheort, then both patterns of Nirgendwo");
    assert!(db.resolve("Nirgendwo Bahnhof", None, None).await.unwrap().is_none());
    assert_eq!(fake.log().len(), asked, "known in memory");

    // A new client reads them back from the station cache file.
    let empty = Arc::new(Fake::default());
    let again = client(&empty).await;
    let hit = again.resolve("Cacheort", None, None).await.unwrap().unwrap();
    assert_eq!((hit.eva.as_str(), hit.name.as_str()), ("8000901", "Cacheort"));
    assert!(again.resolve("Nirgendwo Bahnhof", None, None).await.unwrap().is_none());
    assert_eq!(empty.log(), Vec::<String>::new(), "nothing asked");
    assert_eq!(again.request_count(), 0);
}

// Origin: feature — failed lookups uncached, aac781a; data invented
#[tokio::test]
async fn failed_lookups_are_not_cached() {
    let fake = Arc::new(Fake::default());
    fake.on("/station/Pannenstadt", 500, "upstream down")
        .on("/station/Pannenstadt", 500, "upstream down")
        .on("/station/Pannenstadt", 500, "upstream down")
        .on("/station/Pannenstadt", 200, &stations_xml(&[("Pannenstadt", "8000902")]));
    let db = client(&fake).await;
    let error = db.resolve("Pannenstadt", None, None).await.unwrap_err();
    assert!(format!("{error:#}").contains("500"), "{error:#}");
    assert_eq!(fake.log().len(), MAX_ATTEMPTS as usize, "5xx is retried");
    assert_eq!(db.resolve("Pannenstadt", None, None).await.unwrap().map(|s| s.eva), Some("8000902".to_owned()));
}

// Origin: feature — 429 retry, aac781a; data invented
#[tokio::test]
async fn too_many_requests_is_retried() {
    let fake = Arc::new(Fake::default());
    fake.on("/fchg/8000903", 429, "slow down").on("/fchg/8000903", 200, "<timetable/>");
    let db = client(&fake).await;
    assert_eq!(db.get("/fchg/8000903").await.unwrap().as_deref(), Some("<timetable/>"));
    assert_eq!(fake.log().len(), 2);
    assert_eq!(db.request_count(), 2);
}

// Origin: feature — client errors and 404, aac781a; data invented
#[tokio::test]
async fn client_errors_fail_at_once_and_404_means_no_data() {
    let fake = Arc::new(Fake::default());
    fake.on("/plan/8000904/261024/08", 403, "Not registered to plan");
    let db = client(&fake).await;
    let error = db.get("/plan/8000904/261024/08").await.unwrap_err();
    assert!(format!("{error:#}").contains("Not registered to plan"), "{error:#}");
    assert_eq!(db.get("/plan/8000905/261024/08").await.unwrap(), None);
    assert_eq!(fake.log().len(), 2, "neither is retried");

    // Without the right credentials the stand-in refuses; they are sent along.
    let wrong = Db::new(
        &testkit::serve(Router::new().fallback(answer).with_state(fake.clone())).await,
        Credentials { client_id: "id".to_owned(), api_key: "other".to_owned() },
        "umstieg-test",
    )
    .unwrap();
    assert!(wrong.get("/plan/8000905/261024/08").await.is_err());
}

// Origin: feature — transport error retry, aac781a; data invented
#[tokio::test]
async fn transport_errors_are_retried() {
    let (base, accepted) = testkit::serve_dropping(1, "200 OK", "<timetable/>").await;
    let db = Db::new(&base, Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() }, "t").unwrap();
    assert_eq!(db.get("/fchg/8000906").await.unwrap().as_deref(), Some("<timetable/>"));
    assert_eq!(accepted.load(Ordering::SeqCst), 2);

    let (base, _) = testkit::serve_dropping(usize::MAX, "200 OK", "").await;
    let db = Db::new(&base, Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() }, "t").unwrap();
    assert!(db.get("/fchg/8000906").await.is_err());
    assert_eq!(db.request_count(), MAX_ATTEMPTS as usize);
}

// Origin: recorded — Mannheim Hbf board 24 Oct 2026 08:00, DB Timetables (testdata/db/plan_8000244_261024_08.xml, fchg_8000244.xml); test added aac781a. Since German stations' boards come from OpenBoards, Timetables boards only foreign stations: the recorded plan and changes are served as those of an invented Austrian EVA (8100910), so the test goes the way production reads Timetables.
#[tokio::test]
async fn visits_apply_live_changes_to_the_planned_board() {
    let fake = Arc::new(Fake::default());
    fake.on("/plan/8100910/261024/08", 200, PLAN).on("/fchg/8100910", 200, CHANGES);
    let db = client(&fake).await;
    let (visits, coverage) = db.visits("8100910", &[at("06:00")], &|_, _| {}).await.unwrap();
    let labels = by_label(&visits);
    let mut names: Vec<&str> = labels.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["ECE 151", "ICE 591", "ICE 9999", "RE70 (4557)", "RE70 (4558)", "S1 (38114)", "S3 (38314)"],
        "planned trains plus the added one of this hour"
    );
    assert_eq!(visits.len(), 7, "a change without train data for an unknown train is dropped");

    let ice = labels["ICE 591"];
    let (arrival, departure) = (ice.arrival.as_ref().unwrap(), ice.departure.as_ref().unwrap());
    assert_eq!((arrival.planned, arrival.changed), (Some(at("06:30")), Some(at("06:42"))));
    assert_eq!((departure.planned, departure.changed), (Some(at("06:33")), Some(at("06:45"))));

    let cancelled = labels["RE70 (4557)"].arrival.as_ref().unwrap();
    assert!(cancelled.cancelled);
    assert_eq!(cancelled.path(), ["Mörfelden", "Groß Gerau-Dornberg", "Riedstadt-Goddelau"]);
    assert_eq!(cancelled.planned_path.len(), 10);
    assert!(!labels["RE70 (4558)"].departure.as_ref().unwrap().cancelled);

    let ece = labels["ECE 151"].departure.as_ref().unwrap();
    assert_eq!((ece.planned, ece.changed), (Some(at("06:27")), Some(at("06:29"))));
    let s3 = labels["S3 (38314)"].departure.as_ref().unwrap();
    assert_eq!(s3.changed, None);

    let added = labels["ICE 9999"];
    assert_eq!(added.class, Some(ProductClass::LongDistance));
    assert_eq!(added.departure.as_ref().unwrap().changed, Some(at("06:53")));

    // Coverage: a board abroad covers no class, its trains listed or not.
    for class in ProductClass::ALL {
        assert!(!coverage.covers(at("06:00"), class), "{class:?}");
        assert!(!coverage.covers(at("06:59"), class), "{class:?}");
    }
}

// Origin: feature — each hour's board reported as it comes for the progress sketch, d6caa8b (PR #115); data real (recorded Mannheim Hbf board, testdata/db), served as an invented Austrian EVA's (8100914) since German stations now come from OpenBoards and Timetables boards only foreign ones
#[tokio::test]
async fn each_hours_board_is_seen_as_it_comes_with_live_changes() {
    let fake = Arc::new(Fake::default());
    fake.on("/plan/8100914/261024/08", 200, PLAN).on("/fchg/8100914", 200, CHANGES);
    let db = client(&fake).await;
    let seen = Mutex::new(Vec::new());
    let record = |hour: Timestamp, visits: &[Visit]| {
        let mut labels: Vec<String> = visits.iter().map(Visit::label).collect();
        labels.sort_unstable();
        let ice = visits.iter().find(|v| v.label() == "ICE 591").and_then(|v| v.arrival.as_ref()?.changed);
        seen.lock().unwrap().push((hour, labels, ice));
    };
    db.visits("8100914", &[at("06:00"), at("07:00")], &record).await.unwrap();
    let planned = ["ECE 151", "ICE 591", "RE70 (4557)", "RE70 (4558)", "S1 (38114)", "S3 (38314)"].map(str::to_owned);
    assert_eq!(
        seen.into_inner().unwrap(),
        [(at("06:00"), planned.to_vec(), Some(at("06:42"))), (at("07:00"), Vec::new(), None)],
        "each hour's planned trains, changes applied; trains added later aren't on a planned board"
    );
}

// Origin: mutant — kills surviving mutant in Db::visits' dropping of number-less changes for unknown trains (afbfda2); data invented, served as an invented Austrian EVA's (8100913) changes since Timetables boards only foreign stations now
#[tokio::test]
async fn changes_without_train_data_for_unknown_trains_are_dropped_even_within_the_hours() {
    let fake = Arc::new(Fake::default());
    let changes = r#"<timetable station="Mannheim Hbf" eva="8000244">
<s id="1311239876543210-2610241102-4" eva="8000244"><tl f="F" t="p" o="80" c="ICE" n="9998"/><dp pt="2610241250" pp="2"/></s>
<s id="4242424242-2610241130-5" eva="8000244"><ar pt="2610241240" ct="2610241245"/><dp pt="2610241242" ct="2610241247"/></s>
</timetable>"#;
    fake.on("/fchg/8100913", 200, changes);
    let db = client(&fake).await;
    let (visits, _) = db.visits("8100913", &[at("10:00")], &|_, _| {}).await.unwrap();
    let labels: Vec<String> = visits.iter().map(Visit::label).collect();
    assert_eq!(labels, ["ICE 9998"], "no number: not a train to ride");
}

// Origin: mutant — kills surviving mutant in Db::pace quota per minute (afbfda2); data invented
#[tokio::test(start_paused = true)]
async fn requests_keep_to_the_quota_per_minute() {
    let db = Db::new("http://unused.test", Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() }, "t")
        .unwrap();
    let start = Instant::now();
    for _ in 0..REQUESTS_PER_MINUTE {
        db.pace(&db.timetables_limits).await;
    }
    assert_eq!(start.elapsed(), Duration::ZERO, "a window's quota goes at once");
    db.pace(&db.timetables_limits).await;
    let waited = start.elapsed();
    assert!(waited >= QUOTA_WINDOW && waited < QUOTA_WINDOW.saturating_mul(2), "{waited:?}");
    for _ in 1..REQUESTS_PER_MINUTE {
        db.pace(&db.timetables_limits).await;
    }
    assert_eq!(start.elapsed(), waited, "the old requests aged out, a new window's quota is free");
    db.pace(&db.timetables_limits).await;
    assert!(start.elapsed() >= waited.saturating_add(QUOTA_WINDOW));
    assert_eq!(db.waited(), start.elapsed(), "all the time went into waiting for the quota");
    assert_eq!(db.waiting(), None, "not waiting once a request went out");
}

// Origin: feature — added trains only within asked hours, aac781a; data real (recorded fchg_8000244.xml), served as an invented Austrian EVA's (8100911) since Timetables boards only foreign stations now
#[tokio::test]
async fn added_trains_only_within_the_asked_hours() {
    let fake = Arc::new(Fake::default());
    fake.on("/fchg/8100911", 200, CHANGES);
    let db = client(&fake).await;
    let (visits, coverage) = db.visits("8100911", &[at("10:00")], &|_, _| {}).await.unwrap();
    let labels: Vec<String> = visits.iter().map(Visit::label).collect();
    assert_eq!(labels, ["ICE 9998"], "12:50 CEST is in the 12 o'clock board, 08:50 is not");
    assert!(
        !coverage.covers(at("10:30"), ProductClass::LongDistance),
        "no board, no coverage: added trains don't count"
    );

    let (visits, _) = db.visits("8100911", &[at("07:00"), at("08:00")], &|_, _| {}).await.unwrap();
    assert!(visits.is_empty());
}

// Origin: feature — plan disk cache, aac781a (in-memory plan and change caches dropped); data real (recorded Mannheim Hbf board), served as an invented Austrian EVA's (8100912) since Timetables boards only foreign stations now
#[tokio::test]
async fn plans_are_cached_on_disk() {
    let fake = Arc::new(Fake::default());
    fake.on("/plan/8100912/261024/08", 200, PLAN).on("/fchg/8100912", 200, "<timetable/>");
    let db = client(&fake).await;
    let (first, _) = db.visits("8100912", &[at("06:00"), at("07:00")], &|_, _| {}).await.unwrap();
    let (second, _) = db.visits("8100912", &[at("06:00")], &|_, _| {}).await.unwrap();
    assert_eq!((first.len(), second.len()), (6, 6));
    assert_eq!(fake.count("/plan/8100912/261024/08"), 1);

    // Another client (another run): planned boards come from disk, changes are live.
    let other = Arc::new(Fake::default());
    other.on("/fchg/8100912", 200, CHANGES);
    let again = client(&other).await;
    let (visits, _) = again.visits("8100912", &[at("06:00")], &|_, _| {}).await.unwrap();
    assert_eq!(other.log(), ["/fchg/8100912"]);
    assert_eq!(visits.len(), 7);
    assert_eq!(by_label(&visits)["ICE 591"].arrival.as_ref().unwrap().changed, Some(at("06:42")));
}

// Origin: bug — plans cached, for good, before they were parsed (hunter finding 9883); data real (recorded Mannheim Hbf board), served as an invented Austrian EVA's (8100915) since Timetables boards only foreign stations now, the maintenance page invented
#[tokio::test]
async fn a_malformed_plan_is_asked_again() {
    const MALFORMED: &str = "<html>maintenance";
    let fake = Arc::new(Fake::default());
    fake.on("/plan/8100915/261024/08", 200, MALFORMED).on("/plan/8100915/261024/08", 200, PLAN);
    fake.on("/fchg/8100915", 200, "<timetable/>");
    let db = client(&fake).await;
    let error = db.visits("8100915", &[at("06:00")], &|_, _| {}).await.unwrap_err();
    assert!(format!("{error:#}").contains("parsing timetable XML"), "{error:#}");
    let (visits, _) = db.visits("8100915", &[at("06:00")], &|_, _| {}).await.unwrap();
    assert_eq!((visits.len(), fake.count("/plan/")), (6, 2));

    // One kept by an earlier version is asked again, and replaced.
    let file = db.cache_dir.as_ref().unwrap().join("db-plan/8100915_261024_08.xml");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), PLAN);
    std::fs::write(&file, MALFORMED).unwrap();
    for _ in 0..2 {
        let (visits, _) = db.visits("8100915", &[at("06:00")], &|_, _| {}).await.unwrap();
        assert_eq!((visits.len(), fake.count("/plan/")), (6, 3));
    }
}

// Origin: bug — unwritable disk cache failed the request, test added 873a66a (no PR), fix e84229e (PR #3, Flourish finding 6007); data real (recorded Mannheim Hbf board), served as an invented Austrian station's (Schreibschutz, 8100913) since Timetables boards only foreign stations now
#[tokio::test]
async fn an_unwritable_cache_still_answers() {
    // A file where the cache directory should be: storing answers fails.
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("not-a-dir");
    std::fs::write(&blocked, "").unwrap();
    let fake = Arc::new(Fake::default());
    fake.on("/station/Schreibschutz", 200, &stations_xml(&[("Schreibschutz", "8100913")]))
        .on("/plan/8100913/261024/08", 200, PLAN)
        .on("/fchg/8100913", 200, "<timetable/>");
    let mut db = client(&fake).await;
    db.cache_dir = Some(blocked);
    let station = db.resolve("Schreibschutz", None, None).await.unwrap().unwrap();
    assert_eq!(station.eva, "8100913");
    let (visits, _) = db.visits("8100913", &[at("06:00")], &|_, _| {}).await.unwrap();
    assert_eq!(visits.len(), 6);
}

// Origin: feature — concurrent cache writes, aac781a; data invented
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_lookups_leave_one_intact_cache_line_each() {
    let fake = Arc::new(Fake::default());
    let names: Vec<String> = (0..40).map(|i| format!("Parallelort {i}")).collect();
    for (i, name) in names.iter().enumerate() {
        let eva = format!("80010{i:02}");
        fake.on(&format!("/station/{}", urlencode(name)), 200, &stations_xml(&[(name.as_str(), eva.as_str())]));
    }
    let clients = [Arc::new(client(&fake).await), Arc::new(client(&fake).await)];
    let lookups: Vec<_> = names
        .iter()
        .zip(clients.iter().cycle())
        .map(|(name, db)| {
            let (db, name) = (db.clone(), name.clone());
            tokio::spawn(async move { db.resolve(&name, None, None).await })
        })
        .collect();
    for lookup in lookups {
        assert!(lookup.await.unwrap().unwrap().is_some());
    }
    let text = std::fs::read_to_string(crate::cache::root().unwrap().join(STATION_CACHE)).unwrap();
    let cache = parse_station_cache(&text);
    for (i, name) in names.iter().enumerate() {
        assert_eq!(cache.get(name).cloned().flatten().map(|s| s.eva), Some(format!("80010{i:02}")), "{name}");
    }
}

// Origin: feature — quota wait reported in progress, 15283f3; data invented
#[tokio::test(start_paused = true)]
async fn a_quota_wait_says_how_long_it_has_left() {
    let db = Arc::new(
        Db::new("http://unused.test", Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() }, "t")
            .unwrap(),
    );
    for _ in 0..REQUESTS_PER_MINUTE {
        db.pace(&db.timetables_limits).await;
    }
    assert_eq!(db.waiting(), None);
    let paced = tokio::spawn({
        let db = db.clone();
        async move { db.pace(&db.timetables_limits).await }
    });
    // Let it reach the wait, then let a quarter of the window pass.
    tokio::task::yield_now().await;
    tokio::time::advance(QUOTA_WINDOW / 4).await;
    assert_eq!(db.waiting(), QUOTA_WINDOW.checked_sub(QUOTA_WINDOW / 4));
    paced.await.unwrap();
    assert_eq!(db.waiting(), None);
}

#[tokio::test]
async fn a_board_abroad_lists_its_trains_but_covers_none() {
    // Kolding st's plan for 7 Dec 2026, 08:00, recorded 6 Dec: RJ 383 and IC
    // 5755, DB's own trains only. DSB's ICs calling there that hour aren't
    // on it, so it mustn't say which long-distance trains call.
    let fake = Arc::new(Fake::default());
    fake.on("/plan/8601318/261207/08", 200, include_str!("../testdata/db/plan_8601318_261207_08.xml"));
    let db = client(&fake).await;
    let hour = utc(2026, 12, 7, 7, 0);
    let (visits, coverage) = db.visits("8601318", &[hour], &|_, _| {}).await.unwrap();
    let mut labels: Vec<String> = visits.iter().map(Visit::label).collect();
    labels.sort_unstable();
    assert_eq!(labels, ["IC 5755", "RJ 383"]);
    for class in ProductClass::ALL {
        assert!(!coverage.covers(utc(2026, 12, 7, 7, 30), class), "{class:?}");
    }
}

// ---- OpenBoards ----

fn trips(visits: impl IntoIterator<Item = Visit>) -> std::collections::BTreeSet<String> {
    visits.into_iter().map(|v| v.trip).collect()
}

#[test]
fn timetables_and_openboards_name_trains_alike() {
    // Frankfurt(Main)Hbf, 6 Dec 2026, the same hours from both APIs: the
    // Timetables plan's trains are OpenBoards' trains. OpenBoards also has
    // ICE 2810 at 17:xx, a train Timetables' plan lacks.
    let hours = [(16, FRANKFURT_PLAN_16, 1, 54, Vec::new()), (17, FRANKFURT_PLAN_17, 2, 56, vec!["2810@2612061602"])];
    for (h, plan, i, count, extra) in hours {
        let timetables = trips(parse_visits(plan).unwrap().into_iter().map(|(_, v)| v));
        let hour = berlin_hour(2026, 12, 6, h);
        let mut boards = trips(
            openboards::parse(
                FRANKFURT_DEPARTURES[i],
                openboards::Board::Departures,
                openboards::hour_window(hour).unwrap(),
            )
            .unwrap()
            .visits,
        );
        boards.extend(trips(
            openboards::parse(
                FRANKFURT_ARRIVALS[i],
                openboards::Board::Arrivals,
                openboards::hour_window(hour).unwrap(),
            )
            .unwrap()
            .visits,
        ));
        assert_eq!(timetables.len(), count, "{h}:00");
        assert_eq!(boards.difference(&timetables).map(String::as_str).collect::<Vec<_>>(), extra, "{h}:00");
        assert!(timetables.is_subset(&boards), "{h}:00");
    }
}

#[tokio::test]
async fn german_stations_ask_openboards_foreign_ones_timetables_and_trains_join_across() {
    // Recorded 6 Dec 2026 for 7 Dec, 08:00 to 10:00: Kolding st on Timetables
    // (OpenBoards refuses it: "Only German EVA numbers are supported"),
    // Flensburg on OpenBoards. IC 5752 runs Flensburg 08:05 → Kolding 09:16,
    // IC 5755 Kolding 08:40 → Flensburg 09:53.
    let fake = Arc::new(Fake::default());
    fake.on("/plan/8601318/261207/08", 200, KOLDING_PLANS[0]).on("/plan/8601318/261207/09", 200, KOLDING_PLANS[1]);
    openboards_hours(&fake, 8, &FLENSBURG_DEPARTURES, &FLENSBURG_ARRIVALS);
    let db = client(&fake).await;
    let hours = [berlin_hour(2026, 12, 7, 8), berlin_hour(2026, 12, 7, 9)];
    let (kolding, _) = db.visits("8601318", &hours, &|_, _| {}).await.unwrap();
    let (flensburg, coverage) = db.visits("8000103", &hours, &|_, _| {}).await.unwrap();
    for number in [5752, 5755] {
        let trip = |visits: &[Visit]| visits.iter().find(|v| v.number == Some(number)).map(|v| v.trip.clone());
        assert!(trip(&kolding).is_some(), "IC {number}");
        assert_eq!(trip(&kolding), trip(&flensburg), "IC {number}: one run");
    }
    let ic = by_label(&flensburg)["IC 5755"];
    let path = ic.arrival.as_ref().unwrap().path();
    assert!(path.iter().any(|s| s == "Kolding st"), "{path:?}");
    assert_eq!(path.last().map(String::as_str), Some("Padborg st"));
    assert!(coverage.covers(berlin_hour(2026, 12, 7, 9), ProductClass::LongDistance));
    assert!(coverage.covers(berlin_hour(2026, 12, 7, 8), ProductClass::Regional));

    let log = fake.log();
    assert_eq!(
        log.iter().filter(|p| p.starts_with("/ob/")).count(),
        6,
        "departures and arrivals each hour, arrivals the hour before, departures the hour after: {log:?}"
    );
    assert!(log.iter().all(|p| !p.contains("8000103")), "Flensburg isn't asked on Timetables: {log:?}");
    assert_eq!(fake.count("/plan/8601318/"), 2);
    let bodies = fake.bodies.lock().unwrap().clone();
    let mut starts: Vec<String> = bodies
        .iter()
        .map(|b| serde_json::from_str::<serde_json::Value>(b).unwrap())
        .inspect(|b| assert_eq!(b["stopPlaceOrStation"]["evaNumbers"], serde_json::json!(["8000103"])))
        .map(|b| b["timeWindow"]["timeStart"].as_str().unwrap().to_owned())
        .collect();
    starts.sort_unstable();
    starts.dedup();
    assert_eq!(starts, ["07", "08", "09", "10"].map(|h| format!("2026-12-07T{h}:00:00+01:00")));
}

#[tokio::test]
async fn windows_openboards_keeps_no_more_have_no_board() {
    // OpenBoards' answer to a window more than 7 days back, recorded on 6 Dec
    // 2026 (Frankfurt Hbf, timeStart 7 Nov). Review of PR #162: it failed the
    // whole station with a warning, also when only the hour-before ask was past
    // the limit. Here the 15:00 arrivals asked for the edge are past it
    // (invented: on 6 Dec they weren't); the 16:00 boards are recorded.
    let too_old = r#"{"detail":"'timeStart' must not be more than 7 days in the past","errorCode":"400","instanceId":"ribae-open-boards-v1-674bb5c776-xpr25","status":"400","title":"INVALID_REQUEST_PARAMETER"}"#;
    let fake = Arc::new(Fake::default());
    openboards_hours(&fake, 16, &[FRANKFURT_DEPARTURES[1]], &[FRANKFURT_ARRIVALS[1]]);
    fake.on("/ob/arrivals@15", 400, too_old);
    let db = client(&fake).await;
    let hour = berlin_hour(2026, 12, 6, 16);
    let (visits, coverage) = db.visits("8000105", &[hour], &|_, _| {}).await.unwrap();
    assert!(visits.iter().any(|v| v.number == Some(7)), "the hour's own boards stay");
    assert!(coverage.covers(hour, ProductClass::LongDistance));

    // Every window past it: no board, as Timetables' 404 was.
    let fake = Arc::new(Fake::default());
    fake.on("/ob/departures", 400, too_old).on("/ob/arrivals", 400, too_old);
    let db = client(&fake).await;
    let (visits, coverage) = db.visits("8000105", &[hour], &|_, _| {}).await.unwrap();
    assert!(visits.is_empty());
    assert!(!coverage.covers(hour, ProductClass::LongDistance));
    assert!(!db.boarded(), "no board came (hunter's review of PR #177)");
}

// Origin: recorded — OpenBoards' München Hbf (8000261) departures 08:00–10:00, 16 Dec 2026, asked for its interchange area and for 8000261 alone (boardConfigurations NONE), queried 15 Dec 2026. A search München Hbf → Tutzing that day found no connection: the board asked for 8000261 alone lacked every train to Tutzing.
#[tokio::test]
async fn a_german_stations_board_is_its_interchange_areas() {
    // The stand-in answers as OpenBoards did: the area's trains, or, asked
    // with NONE, the main hall's alone. RB60 5512, RB65 59511 and RB6 5415
    // leave from "München Hbf Gl.27-36", the S6 6630 and 6636 from "(tief)".
    let fake = Arc::new(Fake::default());
    for (hour, area, alone) in [
        (
            8,
            include_str!("../testdata/openboards/departures_8000261_261216_08.json"),
            include_str!("../testdata/openboards/departures_8000261_261216_08_none.json"),
        ),
        (
            9,
            include_str!("../testdata/openboards/departures_8000261_261216_09.json"),
            include_str!("../testdata/openboards/departures_8000261_261216_09_none.json"),
        ),
    ] {
        fake.on(&format!("/ob/departures@{hour:02}"), 200, area).on(
            &format!("/ob/departures+none@{hour:02}"),
            200,
            alone,
        );
    }
    let db = client(&fake).await;
    let hours = [berlin_hour(2026, 12, 16, 8), berlin_hour(2026, 12, 16, 9)];
    let (visits, _) = db.visits("8000261", &hours, &|_, _| {}).await.unwrap();
    for number in [5512, 59511, 5415, 6630, 6636] {
        assert!(visits.iter().any(|v| v.number == Some(number)), "{number}");
    }
    assert!(db.boarded(), "a German station's board came");
}

#[tokio::test]
async fn credentials_openboards_refuses_leave_german_stations_without_boards() {
    // An application subscribed to Timetables alone (review of PR #162): DB
    // answers 401 to products it isn't subscribed to (TrainRadar#97 saw it
    // the other way round, Timetables refusing an OpenBoards-only key). The
    // refusal is invented; Frankfurt(Main)Hbf's Timetables plan for 6 Dec
    // 2026 16:00 is recorded. Timetables would board 8000105 alone, without
    // its interchange area (review of PR #177): no stand-in, so the board
    // fails as refused, and OpenBoards isn't asked again.
    let fake = Arc::new(Fake::default());
    for board in ["departures", "arrivals"] {
        fake.on(&format!("/ob/{board}"), 401, r#"{"httpCode":"401","moreInformation":"not subscribed"}"#);
    }
    fake.on("/plan/8000105/261206/16", 200, FRANKFURT_PLAN_16);
    let db = client(&fake).await;
    let hour = berlin_hour(2026, 12, 6, 16);
    let error = db.visits("8000105", &[hour], &|_, _| {}).await.unwrap_err();
    assert!(error.downcast_ref::<OpenBoardsRefused>().is_some(), "{error:#}");
    let asked = fake.count("/ob/");
    assert!(asked > 0);
    let error = db.visits("8000244", &[hour], &|_, _| {}).await.unwrap_err();
    assert!(error.downcast_ref::<OpenBoardsRefused>().is_some(), "{error:#}");
    assert_eq!(fake.count("/ob/"), asked, "OpenBoards isn't asked again");
    assert_eq!(fake.count("/plan/"), 0, "nor Timetables");
    assert!(!db.boarded(), "no German station's board came");
    // A foreign station's board (Kolding st, recorded 7 Dec 2026) still
    // comes from Timetables, and still leaves German stations without.
    fake.on("/plan/8601318/261207/08", 200, include_str!("../testdata/db/plan_8601318_261207_08.xml"));
    let (kolding, _) = db.visits("8601318", &[berlin_hour(2026, 12, 7, 8)], &|_, _| {}).await.unwrap();
    assert!(!kolding.is_empty());
    assert!(!db.boarded(), "a foreign board doesn't count");

    // Other failures stay failures: a bad request isn't a missing
    // subscription, and OpenBoards is asked again for the next station.
    let fake = Arc::new(Fake::default());
    fake.on("/ob/departures", 400, r#"{"title":"INVALID_REQUEST_PARAMETER"}"#);
    fake.on("/plan/8000105/261206/16", 200, FRANKFURT_PLAN_16);
    let db = client(&fake).await;
    let error = db.visits("8000105", &[hour], &|_, _| {}).await.unwrap_err();
    assert!(error.downcast_ref::<OpenBoardsRefused>().is_none(), "{error:#}");
    let asked = fake.count("/ob/");
    assert!(db.visits("8000244", &[hour], &|_, _| {}).await.is_err());
    assert!(fake.count("/ob/") > asked, "OpenBoards is asked again");
    assert_eq!(fake.count("/plan/"), 0);
}

#[tokio::test]
async fn a_visit_at_the_edge_of_the_hours_asked_gets_its_other_half_from_the_hour_beyond() {
    // ICE 626 at Frankfurt(Main)Hbf, 6 Dec 2026: arrives 15:58, departs 16:08.
    // Asked for 16:00 alone (review of PR #162: it came out departure-only,
    // as if starting there, while Timetables' 16:00 plan has both halves).
    let fake = Arc::new(Fake::default());
    openboards_hours(&fake, 15, &FRANKFURT_DEPARTURES, &FRANKFURT_ARRIVALS);
    let db = client(&fake).await;
    let seen = Mutex::new(Vec::new());
    let record = |hour: Timestamp, visits: &[Visit]| {
        let ice = visits.iter().find(|v| v.number == Some(626)).map(|v| (v.arrival.is_some(), v.departure.is_some()));
        seen.lock().unwrap().push((hour, ice));
    };
    let hour = berlin_hour(2026, 12, 6, 16);
    let (visits, _) = db.visits("8000105", &[hour], &record).await.unwrap();
    assert_eq!(seen.into_inner().unwrap(), [(hour, Some((true, true)))]);
    let ice: Vec<&Visit> = visits.iter().filter(|v| v.number == Some(626)).collect();
    assert_eq!(ice.len(), 1);
    let planned = |e: &Option<Event>| e.as_ref().and_then(|e| e.planned);
    assert_eq!(
        (planned(&ice[0].arrival), planned(&ice[0].departure)),
        (Some(utc(2026, 12, 6, 14, 58)), Some(utc(2026, 12, 6, 15, 8)))
    );
    // Trains wholly in the hours beyond aren't this board's: the S-Bahn and
    // regional trains arriving in the 15:00 hour and leaving before 16:00.
    let beyond = |e: &Option<Event>| planned(e).is_some_and(|t| t < hour || t >= utc(2026, 12, 6, 16, 0));
    assert!(visits.iter().all(|v| !(beyond(&v.arrival) && (v.departure.is_none() || beyond(&v.departure)))));
    assert!(visits.iter().all(|v| v.arrival.as_ref().and_then(|e| e.hidden).is_none()), "OpenBoards doesn't say");
}

#[tokio::test]
async fn a_board_cut_short_is_asked_again_in_halves_and_a_class_still_cut_is_not_covered() {
    // Frankfurt(Main)Hbf, 6 Dec 2026, 16:00. Invented: the departures' `meta`
    // says CITY_TRAIN was cut (no recorded hour reached the API's 50 trains of
    // a type); the rest is as recorded. The points (review of PR #162): a cut
    // hour is asked again in halves, which aren't cut, so no train loses its
    // departure; a window still cut at 15 minutes doesn't say a missing S-Bahn
    // doesn't call there, while its other classes still do.
    let cut = FRANKFURT_DEPARTURES[1].replace(
        r#""meta":{"consideredStopPlaces":["8000105"]}"#,
        r#""meta":{"consideredStopPlaces":["8000105"],"truncatedTransportTypes":["CITY_TRAIN"]}"#,
    );
    let hour = berlin_hour(2026, 12, 6, 16);
    let whole = {
        let fake = Arc::new(Fake::default());
        openboards_hours(&fake, 16, &[FRANKFURT_DEPARTURES[1]], &[FRANKFURT_ARRIVALS[1]]);
        let (visits, coverage) = client(&fake).await.visits("8000105", &[hour], &|_, _| {}).await.unwrap();
        assert!(coverage.covers(hour, ProductClass::SBahn));
        trips(visits)
    };

    // Cut for the hour only: its halves complete it.
    let fake = Arc::new(Fake::default());
    openboards_hours(&fake, 16, &[FRANKFURT_DEPARTURES[1]], &[FRANKFURT_ARRIVALS[1]]);
    fake.on("/ob/departures@16:00", 200, &cut).on("/ob/departures@16:00", 200, FRANKFURT_DEPARTURES[1]);
    let (visits, coverage) = client(&fake).await.visits("8000105", &[hour], &|_, _| {}).await.unwrap();
    assert_eq!(trips(visits), whole);
    assert!(coverage.covers(hour, ProductClass::SBahn));
    assert_eq!(fake.count("/ob/departures"), 4, "the hour, its halves, and the hour after");

    // Cut however short: asked down to quarters, then not covered.
    let fake = Arc::new(Fake::default());
    openboards_hours(&fake, 16, &[cut.as_str()], &[FRANKFURT_ARRIVALS[1]]);
    let (visits, coverage) = client(&fake).await.visits("8000105", &[hour], &|_, _| {}).await.unwrap();
    assert_eq!(trips(visits), whole);
    assert!(!coverage.covers(hour, ProductClass::SBahn));
    assert!(coverage.covers(hour, ProductClass::Regional) && coverage.covers(hour, ProductClass::LongDistance));
    assert_eq!(fake.count("/ob/departures"), 1 + 2 + 4 + 1, "hour, halves, quarters, and the hour after");
}

// Origin: review — an unknown cut type was dropped, its class still covered; board recorded
// (Frankfurt(Main)Hbf, 6 Dec 2026, 16:00), the type "NIGHT_TRAIN" and `meta` invented
#[tokio::test]
async fn a_board_cut_in_an_unknown_transport_type_covers_no_class() {
    // The ICEs have a type the API may add: their category still says they are
    // long-distance trains, but some may be missing from the board.
    let unknown = FRANKFURT_DEPARTURES[1].replace(r#""type":"HIGH_SPEED_TRAIN""#, r#""type":"NIGHT_TRAIN""#);
    assert_ne!(unknown, FRANKFURT_DEPARTURES[1]);
    let cut = unknown.replace(
        r#""meta":{"consideredStopPlaces":["8000105"]}"#,
        r#""meta":{"consideredStopPlaces":["8000105"],"truncatedTransportTypes":["NIGHT_TRAIN"]}"#,
    );
    assert_ne!(cut, unknown);
    let hour = berlin_hour(2026, 12, 6, 16);
    for (board, covered) in [(&unknown, true), (&cut, false)] {
        let fake = Arc::new(Fake::default());
        openboards_hours(&fake, 16, &[board.as_str()], &[FRANKFURT_ARRIVALS[1]]);
        let (visits, coverage) = client(&fake).await.visits("8000105", &[hour], &|_, _| {}).await.unwrap();
        assert!(visits.iter().any(|v| v.class == Some(ProductClass::LongDistance) && v.departure.is_some()));
        for class in ProductClass::ALL {
            assert_eq!(coverage.covers(hour, class), covered, "{class:?}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn openboards_requests_keep_to_its_burst_limit_without_counting_as_quota_waits() {
    let db = Db::new("http://unused.test", credentials(), "t").unwrap();
    let start = Instant::now();
    for _ in 0..OPENBOARDS_BURST {
        db.pace(&db.openboards_limits).await;
    }
    assert_eq!(start.elapsed(), Duration::ZERO, "a burst goes at once");
    db.pace(&db.openboards_limits).await;
    let waited = start.elapsed();
    assert!(waited >= BURST_WINDOW && waited < QUOTA_WINDOW, "{waited:?}");
    assert_eq!(db.waited(), Duration::ZERO, "Timetables' quota wasn't waited for");
    db.pace(&db.timetables_limits).await;
    assert_eq!(start.elapsed(), waited, "each API has its own limit");
}
