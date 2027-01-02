use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;

use super::*;
use crate::testkit;

// Recorded 6 Dec 2026 at 17:55: Kolding St.'s departures and arrivals from
// 18:00 to 20:00 (trains only, as `visits` asks) and the whole run of every
// train they list, as JourneyDetails answered.
const KOLDING: &str = include_str!("../testdata/rejseplanen/kolding_261206_18.json");
// Recorded 6 Dec 2026: Odense St.'s boards for 7 Dec, 08:00 to 09:00, and the runs.
const ODENSE: &str = include_str!("../testdata/rejseplanen/odense_261207_08.json");
// Recorded 8 Dec 2026: JourneyDetails of Lokaltog 960R, Hillerød St. 07:04.
/// København H's boards of Sat 9 Jan 2027 10:00 (asked 2 Jan), cut to Öresundståg 1045 and 1050 and IC 116.
const KOEBENHAVN: &str = include_str!("../testdata/rejseplanen/koebenhavn_270109_10.json");
const LOKALTOG: &str = include_str!("../testdata/rejseplanen/lokaltog_960r_261208.json");

#[test]
fn bit_8_is_long_distance_abroad_regional_at_home_and_no_train_by_bus() {
    // Rejseplanen files all three under product bit 8 (hunter on #165): RJ
    // 382 Praha → København H (Kolding, 6 Dec 2026), Lokaltog 960R on
    // Zealand (8 Dec 2026), the replacement bus ORANGE (Odense, 7 Dec 2026).
    // Transitous has Lokaltog as regional rail.
    let lokaltog = serde_json::from_str::<serde_json::Value>(LOKALTOG).unwrap()["svcResL"][0]["res"].clone();
    let classes =
        [run_of(KOLDING, "RJ 382"), lokaltog, run_of(ODENSE, "Replacement bus ORANGE")].map(|res| parsed(res).class);
    assert_eq!(classes, [Some(ProductClass::LongDistance), Some(ProductClass::Regional), None]);
}

#[test]
fn a_run_calls_at_a_station_under_its_sub_stop_number() {
    // Lokaltog 960R (recorded 8 Dec 2026) starts at Hillerød St. as
    // 860068314, the station being 8600683 (hunter on #165): it is on
    // Hillerød's board, departing 07:04.
    let res = serde_json::from_str::<serde_json::Value>(LOKALTOG).unwrap()["svcResL"][0]["res"].clone();
    let visits = parsed(res).visits_at("8600683");
    let departure = visits.first().and_then(|v| v.departure.as_ref()).and_then(|d| d.planned);
    assert_eq!(departure, Some(t("2026-12-08T07:04:00+01:00")));
    // The whole run is known: Hillerød St. is where it starts.
    assert!(visits.first().is_some_and(|v| v.starts));
}

// Origin: bug — routes said "Berlin Hbf" and "Neumünster St.", those stations' DB idents "Berlin Hauptbahnhof" and "Neumünster" since 6b8fb7d
#[test]
fn german_stops_go_by_dbs_name_and_others_by_rejseplanens() {
    // Rejseplanen's names and numbers (recorded 6 Dec 2026). Its German
    // numbers aren't DB's: 8010101 is Erfurt Hbf there, 8001301 Burhafe.
    for (name, id, expected) in [
        ("Berlin Hbf", "8031922", "Berlin Hauptbahnhof"),
        ("Berlin Südkreuz", "8010101", "Berlin Südkreuz"),
        ("Dresden-Neustadt", "8001301", "Dresden-Neustadt"),
        ("Neumünster St.", "8024643", "Neumünster"),
        // Not in DB's table.
        ("Flensburg Weiche", "8070006", "Flensburg Weiche"),
        // Copenhagen's, not DB's Husum (its number invented).
        ("Husum St.", "8600999", "Husum St."),
        // Invented name: Danish bus stops' numbers may start with 80 too
        // (Hjallerup Busterminal N is 807040302), but are longer.
        ("Husum St.", "807040302", "Husum St."),
        ("Praha hl.n.", "5457076", "Praha hl.n."),
    ] {
        assert_eq!(route_name(name, Some(id)), expected, "{id}");
    }
}

// OpenBoards' Flensburg boards of the same evening, 18:00 to 20:00.
const FLENSBURG: [(&str, u8); 2] = [
    (include_str!("../testdata/openboards/departures_8000103_261206_18.json"), 18),
    (include_str!("../testdata/openboards/arrivals_8000103_261206_19.json"), 19),
];

#[derive(Deserialize)]
struct Recorded {
    boards: HashMap<String, String>,
    journeys: HashMap<String, String>,
}

/// Stand-in for the backend: the recorded answer to each request, by its
/// method and board type or run; "HAMM" for the first `refusals` requests.
#[derive(Default)]
struct Fake {
    refusals: Mutex<usize>,
}

async fn answer(State((recorded, fake)): State<(Arc<Recorded>, Arc<Fake>)>, request: Request) -> (StatusCode, String) {
    let body = axum::body::to_bytes(request.into_body(), usize::MAX).await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let call = &body["svcReqL"][0];
    let (meth, req) = (call["meth"].as_str().unwrap(), &call["req"]);
    let refused = {
        let mut refusals = fake.refusals.lock().unwrap();
        let refused = *refusals > 0;
        *refusals = refusals.saturating_sub(1);
        refused
    };
    if refused {
        return (StatusCode::OK, r#"{"err":"OK","svcResL":[{"meth":"x","err":"HAMM"}]}"#.to_owned());
    }
    let text = match meth {
        "StationBoard" => recorded.boards.get(req["type"].as_str().unwrap()),
        "JourneyDetails" => recorded.journeys.get(req["jid"].as_str().unwrap()),
        _ => None,
    };
    text.map_or((StatusCode::NOT_FOUND, String::new()), |t| (StatusCode::OK, t.clone()))
}

async fn client(fake: &Arc<Fake>) -> Rejseplanen {
    recorded_client(fake, KOLDING).await
}

async fn recorded_client(fake: &Arc<Fake>, recorded: &str) -> Rejseplanen {
    let recorded: Recorded = serde_json::from_str(recorded).unwrap();
    let state = (Arc::new(recorded), fake.clone());
    let base = testkit::serve(Router::new().fallback(answer).with_state(state)).await;
    Rejseplanen::new(&base, "umstieg-test").unwrap()
}

#[tokio::test]
async fn a_train_leaving_in_the_hour_is_on_its_board_though_it_arrived_before() {
    // IC 814 at Odense St., 7 Dec 2026: arrives 07:52, leaves 08:00 (hunter on #165).
    let fake = Arc::new(Fake::default());
    let rp = recorded_client(&fake, ODENSE).await;
    let hour = t("2026-12-07T08:00:00+01:00");
    let seen = Mutex::new(Vec::new());
    let Board { visits, coverage, .. } = rp
        .visits("8600512", &[hour], &|_, v: &[Visit]| seen.lock().unwrap().extend(v.iter().map(Visit::label)))
        .await
        .unwrap();
    let ic = visits.iter().find(|v| v.number == Some(814)).expect("IC 814 on the board");
    let planned = |e: &Option<Event>| e.as_ref().and_then(|e| e.planned);
    assert_eq!(
        (planned(&ic.arrival), planned(&ic.departure)),
        (Some(t("2026-12-07T07:52:00+01:00")), Some(t("2026-12-07T08:00:00+01:00")))
    );
    assert!(seen.into_inner().unwrap().contains(&"IC 814".to_owned()));
    assert!(coverage.covers(hour, ProductClass::LongDistance));
    // The same board: RA trains are regional; an IC's line is its number,
    // so none is kept; a replacement bus's (ORANGE, at Odense St. (togbus),
    // a stop of its own) is.
    assert!(visits.iter().any(|v| v.number == Some(2823) && v.class == Some(ProductClass::Regional)));
    assert_eq!(ic.line, None);
    let bus = parsed(run_of(ODENSE, "Replacement bus ORANGE"));
    assert_eq!(bus.line.as_deref(), Some("ORANGE"));
}

fn t(s: &str) -> Timestamp {
    s.parse().unwrap()
}

fn hours() -> [Timestamp; 2] {
    [t("2026-12-06T18:00:00+01:00"), t("2026-12-06T19:00:00+01:00")]
}

fn names(path: &[&str]) -> Vec<String> {
    path.iter().map(|&s| s.to_owned()).collect()
}

#[test]
fn transitous_stops_name_rejseplanens_rail_stations() {
    assert_eq!(station_id("dk-rejseplanen_000008600083").as_deref(), Some("8600083"), "Kolding St.");
    assert_eq!(station_id("dk-rejseplanen_000008650083"), None, "Kolding St. (togbus)");
    assert_eq!(station_id("dk-rejseplanen_000621400602"), None, "Strårup (Kolding), a bus stop");
    assert_eq!(station_id("dk-rejseplanen_000007400073"), None, "a Swedish station");
    assert_eq!(station_id("de-DELFI_de:01001:8000103"), None);
}

#[test]
fn danish_stations_by_any_feeds_id() {
    // Ids Transitous gave on Flensburg → Kolding St., 7 Dec 2026.
    assert!(danish(None, Some("de-DELFI_000008601318")), "Kolding st, DELFI's (DB's number)");
    assert!(danish(None, Some("se-Trafiklab_860000083")), "Kolding, Trafiklab's");
    assert!(danish(None, Some("dk-rejseplanen_000008600083")), "Kolding St., Rejseplanen's");
    assert!(danish(Some("8601318"), None), "DB's EVA number for Kolding st");
    assert!(!danish(Some("8000103"), Some("de-DELFI_de:01001:27253")), "Flensburg");
    assert!(!danish(None, Some("de-DELFI_000000980062")), "Krusau DK Ankunft, a bus stop");
    assert!(!danish(None, Some("dk-rejseplanen_000503001601")), "Kruså Busstation");
}

#[test]
fn times_past_midnight_carry_a_day_offset() {
    let date = Date::constant(2026, 12, 6);
    assert_eq!(time(date, "184600").unwrap(), t("2026-12-06T18:46:00+01:00"));
    assert_eq!(time(date, "01003000").unwrap(), t("2026-12-07T00:30:00+01:00"));
    assert!(time(date, "1846").is_err());
}

#[tokio::test]
async fn a_board_gives_its_trains_from_their_whole_runs_with_live_times() {
    let fake = Arc::new(Fake::default());
    let rp = client(&fake).await;
    let seen = Mutex::new(Vec::new());
    let record = |hour: Timestamp, visits: &[Visit]| {
        let mut labels: Vec<String> = visits.iter().map(Visit::label).collect();
        labels.sort();
        seen.lock().unwrap().push((hour, labels));
    };
    let Board { visits, coverage, .. } = rp.visits("8600083", &hours(), &record).await.unwrap();

    // IC 863 Østerport 16:23 → Esbjerg: at Kolding 18:46 (18:47 live) / 18:48.
    let ic = visits.iter().find(|v| v.number == Some(863)).unwrap();
    assert_eq!(ic.trip, "863@2612061623");
    assert_eq!((ic.label(), ic.class, ic.seq), ("IC 863".to_owned(), Some(ProductClass::LongDistance), 12));
    let arrival = ic.arrival.as_ref().unwrap();
    assert_eq!(
        (arrival.planned, arrival.changed),
        (Some(t("2026-12-06T18:46:00+01:00")), Some(t("2026-12-06T18:47:00+01:00")))
    );
    assert_eq!(arrival.path().first().map(String::as_str), Some("Østerport St."));
    assert_eq!(arrival.path().last().map(String::as_str), Some("Middelfart St."));
    assert_eq!(arrival.path().len(), 12);
    let departure = ic.departure.as_ref().unwrap();
    assert_eq!((departure.planned, departure.changed), (Some(t("2026-12-06T18:48:00+01:00")), None));
    assert_eq!(departure.path(), names(&["Vejen St.", "Bramming St.", "Esbjerg St."]));

    // Every train the boards list, each in the hour it calls in, but
    // Snälltåget 307 Stockholm C → Hamburg (Kolding 18:52): it runs in
    // Sweden, where Trafikverket has it. Its hour covers no long-distance
    // train then; the next hour's (RJ 382 Praha → København H) does.
    assert!(visits.iter().all(|v| v.number != Some(307)));
    assert_eq!(visits.len(), 13);
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.iter().map(|(h, _)| *h).collect::<Vec<_>>(), hours());
    assert!(seen[0].1.contains(&"IC 863".to_owned()) && !seen[1].1.contains(&"IC 863".to_owned()));
    assert!(seen[1].1.contains(&"IC 5762".to_owned()));
    assert!(!coverage.covers(t("2026-12-06T18:30:00+01:00"), ProductClass::LongDistance));
    assert!(coverage.covers(t("2026-12-06T19:30:00+01:00"), ProductClass::LongDistance));
    assert!(!coverage.covers(t("2026-12-06T20:30:00+01:00"), ProductClass::LongDistance), "after the hours asked");
    // Two boards and each run once.
    assert_eq!(rp.request_count(), 2 + 14);
}

#[tokio::test]
async fn a_cross_border_train_is_one_run_with_its_openboards_copy() {
    // IC 5762 Flensburg 18:05 → Fredericia and IC 5765 Fredericia 18:30 →
    // Flensburg: OpenBoards at Flensburg, Rejseplanen at Kolding name each alike.
    let fake = Arc::new(Fake::default());
    let Board { visits, .. } = client(&fake).await.visits("8600083", &hours(), &|_, _| {}).await.unwrap();
    let mut flensburg = Vec::new();
    for (json, h) in FLENSBURG {
        let hour = t(&format!("2026-12-06T{h}:00:00+01:00"));
        let board = if json.contains("\"departures\"") {
            crate::openboards::Board::Departures
        } else {
            crate::openboards::Board::Arrivals
        };
        let window = (hour, t(&format!("2026-12-06T{}:00:00+01:00", h + 1)));
        flensburg.extend(crate::openboards::parse(json, board, window).unwrap().visits);
    }
    for number in [5762, 5765] {
        let trip = |visits: &[Visit]| visits.iter().find(|v| v.number == Some(number)).map(|v| v.trip.clone());
        assert!(trip(&visits).is_some(), "IC {number} at Kolding");
        assert_eq!(trip(&visits), trip(&flensburg), "IC {number}");
    }
}

#[tokio::test]
async fn a_refusal_is_asked_again() {
    // The backend refused one of 41 requests with "HAMM" (Fredericia St.,
    // 6 Dec 2026) and answered it right after; the refusal here is invented.
    let fake = Arc::new(Fake { refusals: Mutex::new(1) });
    let rp = client(&fake).await;
    let Board { visits, .. } = rp.visits("8600083", &hours(), &|_, _| {}).await.unwrap();
    assert_eq!(visits.len(), 13);
    assert_eq!(rp.request_count(), 2 + 14 + 1);
}

#[tokio::test]
async fn a_board_refused_every_time_fails_and_no_refusal_is_cached() {
    // Invented: refused every time, as "HAMM" once was (Fredericia St., 6 Dec 2026).
    let fake = Arc::new(Fake { refusals: Mutex::new(usize::MAX) });
    let rp = client(&fake).await;
    let error = rp.visits("8600083", &hours(), &|_, _| {}).await.unwrap_err();
    assert!(format!("{error:#}").contains("HAMM"), "{error:#}");
    // One request, refused: asked three times in all.
    let before = rp.request_count();
    assert!(rp.ask::<BoardRes>(&serde_json::json!({ "type": "ARR", "x": 1 })).await.is_err());
    assert_eq!(rp.request_count() - before, 3);
    // Asked again, answered: the refusal isn't taken from the cache.
    *fake.refusals.lock().unwrap() = 0;
    assert_eq!(rp.visits("8600083", &hours(), &|_, _| {}).await.unwrap().visits.len(), 13);
}

/// The `JourneyDetails` result for the train named `name` in `recorded`.
fn run_of(recorded: &str, name: &str) -> serde_json::Value {
    let recorded: Recorded = serde_json::from_str(recorded).unwrap();
    recorded
        .journeys
        .values()
        .map(|raw| serde_json::from_str::<serde_json::Value>(raw).unwrap()["svcResL"][0]["res"].clone())
        .find(|res| {
            let prod = res["journey"]["prodX"].as_u64().unwrap();
            res["common"]["prodL"][usize::try_from(prod).unwrap()]["name"] == name
        })
        .unwrap_or_else(|| panic!("no {name} recorded"))
}

/// The run in a `JourneyDetails` result.
fn parsed(res: serde_json::Value) -> Run {
    parse_run(&serde_json::from_value(res).unwrap()).unwrap()
}

/// The id of the stop named `name` in `res`'s run.
fn stop_id(res: &serde_json::Value, name: &str) -> String {
    let locs = res["common"]["locL"].as_array().unwrap();
    let loc = locs.iter().find(|l| l["name"] == name).unwrap_or_else(|| panic!("no {name}"));
    loc["extId"].as_str().unwrap().to_owned()
}

#[test]
fn a_hidden_time_is_no_rule_but_a_way_closed_is() {
    // Kolding's runs, 6 Dec 2026 (hunter on #165): IC 2356 at Gørding St.
    // arrives and leaves at one minute, its arrival marked aHide, open both
    // ways. Snälltåget 307 lets no one off at Södertälje Syd (aOutS false)
    // and no one on at Neumünster (dInS false, and dHide), the ways it has no
    // time for there; the ways it has stay open.
    let ic = parsed(run_of(KOLDING, "IC 2356"));
    let gording = &ic.visits_at(&stop_id(&run_of(KOLDING, "IC 2356"), "Gørding St."))[0];
    let hidden = |e: &Option<Event>| e.as_ref().map(|e| e.hidden);
    assert_eq!((hidden(&gording.arrival), hidden(&gording.departure)), (Some(Some(false)), Some(Some(false))));
    // Passing through: only the run's first stop is where it starts.
    assert!(!gording.starts);
    let mut res = run_of(KOLDING, "Snälltåget 307");
    let (sodertalje, neumunster) = (stop_id(&res, "Södertälje Syd St."), stop_id(&res, "Neumünster St."));
    let night = parsed(res.clone());
    let at = |run: &Run, id: &str| run.visits_at(id).remove(0);
    let (south, north) = (at(&night, &sodertalje), at(&night, &neumunster));
    assert_eq!((hidden(&south.arrival), hidden(&south.departure)), (None, Some(Some(false))));
    assert_eq!((hidden(&north.arrival), hidden(&north.departure)), (Some(Some(false)), None));
    // Invented: a time for each closed way (its stop's other time), as no
    // recorded stop has a closed way with a time; the way stays closed.
    for stop in res["journey"]["stopL"].as_array_mut().unwrap() {
        if stop.get("aOutS") == Some(&false.into()) {
            stop["aTimeS"] = stop["dTimeS"].clone();
        }
        if stop.get("dInS") == Some(&false.into()) {
            stop["dTimeS"] = stop["aTimeS"].clone();
        }
    }
    let timed = parsed(res);
    assert_eq!(hidden(&at(&timed, &sodertalje).arrival), Some(Some(true)));
    assert_eq!(hidden(&at(&timed, &neumunster).departure), Some(Some(true)));
}

#[test]
fn a_stop_added_before_the_origin_keeps_the_runs_key() {
    // IC 5762 Flensburg 18:05 → Fredericia as recorded at Kolding, 6 Dec
    // 2026, keyed as OpenBoards keys it at Flensburg (by its planned start).
    // Invented (hunter on #165), as no recorded run has one: a stop added
    // (isAdd) before Flensburg, half an hour earlier; the key stays.
    let res = run_of(KOLDING, "IC 5762");
    let planned = parsed(res.clone()).trip;
    assert_eq!(planned, "5762@2612061805");
    let mut extended = res;
    let stops = extended["journey"]["stopL"].as_array_mut().unwrap();
    let mut added = stops[0].clone();
    added["dTimeS"] = "173500".into();
    added["isAdd"] = true.into();
    stops.insert(0, added);
    assert_eq!(parsed(extended.clone()).trip, planned);
    // A train added as a whole (every stop isAdd, hunter on #165) still
    // parses, keyed by its first stop: one such run doesn't fail the board.
    for stop in extended["journey"]["stopL"].as_array_mut().unwrap() {
        stop["isAdd"] = true.into();
    }
    assert_eq!(parsed(extended).trip, "5762@2612061735");
}

#[tokio::test]
async fn a_run_on_several_boards_is_asked_once() {
    // Kolding's recorded boards, served for two stations asked at once
    // (invented: the second station's boards are Kolding's, so every run is
    // on both, as an IC is on Fredericia's and Kolding's; hunter on #165).
    let fake = Arc::new(Fake::default());
    let rp = client(&fake).await;
    let hours = hours();
    let (kolding, fredericia) =
        tokio::join!(rp.visits("8600083", &hours, &|_, _| {}), rp.visits("8600079", &hours, &|_, _| {}));
    assert_eq!(kolding.unwrap().visits.len(), 13);
    assert!(fredericia.is_ok());
    // Two boards each, and each of the 14 runs once.
    assert_eq!(rp.request_count(), 2 * 2 + 14);
}

#[test]
fn a_stop_cancelled_both_ways_leaves_the_changed_path() {
    // IC 863 Østerport → Esbjerg as recorded at Kolding, 6 Dec 2026.
    // Invented: Middelfart St. cancelled both ways and Nyborg St. on arrival
    // only, as no recorded run had a cancellation; the changed path drops the
    // stop the train skips, the planned path keeps it.
    let mut res = run_of(KOLDING, "IC 863");
    let stops = res["journey"]["stopL"].as_array_mut().unwrap();
    let (nyborg, middelfart) = (9, 11);
    stops[middelfart]["aCncl"] = true.into();
    stops[middelfart]["dCncl"] = true.into();
    stops[nyborg]["aCncl"] = true.into();
    let run = parsed(res);
    let names: Vec<&str> = run.stops.iter().map(|s| s.name.as_str()).collect();
    let (skipped, kept) = (names[middelfart].to_owned(), names[nyborg].to_owned());
    let ic = &run.visits_at("8600083")[0];
    let arrival = ic.arrival.as_ref().unwrap();
    assert!(arrival.planned_path.contains(&skipped));
    let changed = arrival.changed_path.as_ref().expect("a changed path");
    assert!(!changed.contains(&skipped) && changed.contains(&kept), "{changed:?}");
}

#[tokio::test]
async fn a_sweden_bound_trains_hour_covers_neither_class() {
    // Kolding's boards, 6 Dec 2026: Snälltåget 307 calls at 18:52.
    // Rejseplanen classes it long-distance, Transitous (hunter on #165) its
    // copies of such trains regional. Invented: IC 863, in that hour, made
    // regional (cls 4), so a regional train is listed then; the hour still
    // covers no regional train, or Transitous' copy of 307 would lose Kolding.
    let mut recorded: serde_json::Value = serde_json::from_str(KOLDING).unwrap();
    for raw in recorded["journeys"].as_object_mut().unwrap().values_mut() {
        let text = raw.as_str().unwrap();
        if text.contains(r#""name":"IC 863""#) {
            *raw = text.replace(r#""cls":1,"#, r#""cls":4,"#).into();
        }
    }
    let fake = Arc::new(Fake::default());
    let rp = recorded_client(&fake, &recorded.to_string()).await;
    let Board { visits, coverage, .. } = rp.visits("8600083", &hours(), &|_, _| {}).await.unwrap();
    assert!(visits.iter().any(|v| v.number == Some(863) && v.class == Some(ProductClass::Regional)));
    assert!(!coverage.covers(t("2026-12-06T18:30:00+01:00"), ProductClass::Regional));
}

// Origin: bug — the user's search Göteborg C → Freiburg Littenweiler, 9 Jan 2027 06:00 (searched 2 Jan): Öresundståg 1045
// and most others ended in Hyllie, where Trafikverket's announcements do, unless Transitous's planner happened to ride
// them to København H. Recorded: København H's boards 10:00-11:00 that day, cut to 1045, 1050 and IC 116
// (testdata/rejseplanen/koebenhavn_270109_10.json).
#[tokio::test]
async fn a_train_running_on_into_sweden_comes_as_a_ride_of_its_whole_run() {
    let rp = recorded_client(&Arc::new(Fake::default()), KOEBENHAVN).await;
    let hour = [t("2027-01-09T10:00:00+01:00")];
    let board = rp.visits("8600626", &hour, &|_, _| {}).await.unwrap();
    assert_eq!(board.visits.iter().map(|v| v.number).collect::<Vec<_>>(), [Some(116)], "the Danish train's visits");
    let mut legs = board.legs;
    legs.sort_by_key(Leg::train_number);
    let numbers: Vec<_> = legs.iter().map(Leg::train_number).collect();
    assert_eq!(numbers, [Some(1045), Some(1050)]);
    let south = &legs[0];
    assert_eq!((south.label().as_str(), south.class()), ("Re 1045", Some(ProductClass::Regional)));
    assert_eq!((south.from.name.as_str(), south.to.name.as_str()), ("Karlskrona C", "Østerport St."));
    assert_eq!(south.intermediate_stops.len(), 21);
    let copenhagen = south.intermediate_stops.iter().find(|p| p.name == "København H").unwrap();
    assert_eq!(copenhagen.stop_id.as_deref(), Some("dk-rejseplanen_000008600626"), "as Transitous names it");
    assert_eq!((copenhagen.lat, copenhagen.lon), (Some(55.672_911), Some(12.565_472)));
    assert_eq!(copenhagen.scheduled_arrival, Some(t("2027-01-09T10:13:00+01:00")));
    assert_eq!(copenhagen.scheduled_departure, Some(t("2027-01-09T10:16:00+01:00")));
    // Its hour covers no regional train: Transitous's copies stay.
    assert!(!board.coverage.covers(hour[0], ProductClass::Regional));
    // Not at the station in the hour asked for.
    let later = rp.visits("8600626", &[t("2027-01-09T12:00:00+01:00")], &|_, _| {}).await.unwrap();
    assert_eq!(later.legs.len(), 0);
}

// Origin: feature — as above, on the same recorded run of Öresundståg 1045. Invented: the delay, the cancellations (at
// Tårnby, and arriving only at Malmö C), the closed way off at Lund C, and the run as a replacement bus.
#[test]
fn a_ride_has_its_stops_delays_cancellations_and_rules() {
    let recorded = run_of(KOEBENHAVN, "Re 1045");
    let edited = |name: &str, key: &str, value: serde_json::Value, res: &mut serde_json::Value| {
        let at = res["common"]["locL"].as_array().unwrap().iter().position(|l| l["name"] == name).unwrap();
        let stops = res["journey"]["stopL"].as_array_mut().unwrap();
        stops.iter_mut().find(|s| s["locX"] == at).unwrap()[key] = value;
    };
    let mut res = recorded.clone();
    edited("København H", "aTimeR", "101900".into(), &mut res);
    edited("Tårnby St.", "aCncl", true.into(), &mut res);
    edited("Tårnby St.", "dCncl", true.into(), &mut res);
    edited("Malmö C", "aCncl", true.into(), &mut res);
    edited("Lund C", "aOutS", false.into(), &mut res);
    let leg = parsed(res).leg().unwrap();
    let stop = |name: &str| leg.intermediate_stops.iter().find(|p| p.name == name).unwrap();
    assert_eq!(stop("København H").arrival, Some(t("2027-01-09T10:19:00+01:00")));
    assert!(stop("Tårnby St.").cancelled && stop("Tårnby St.").scheduled_arrival.is_some());
    let malmo = stop("Malmö C");
    assert_eq!((malmo.cancelled, malmo.scheduled_arrival.is_some()), (false, false));
    assert!(malmo.scheduled_departure.is_some());
    let rules = |name: &str| (stop(name).access().board, stop(name).access().alight);
    assert_eq!(rules("Lund C"), (Some(true), Some(false)));
    let mut bus = recorded;
    for product in bus["common"]["prodL"].as_array_mut().unwrap() {
        product["cls"] = 8.into();
        product["prodCtx"]["catOut"] = "Togbus".into();
    }
    assert!(parsed(bus).leg().is_none(), "no train");
}
