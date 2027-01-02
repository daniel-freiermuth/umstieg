use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::Router;
use axum::extract::{Query, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::{Value, json};

use super::*;
use crate::sketch::{Item, Place};
use crate::testkit::{self, at};
use crate::timetable::{CallIdx, ProductClass, TripIdx, add_stops};

const PLAN: &str = include_str!("../testdata/motis/plan_neustadt_goeteborg.json");

// Origin: recorded — Snälltåget's night train from Stockholm (Entur's
// ServiceJourney fae5d39f), Transitous departures at Lund C for 21 Dec 2026
// (queried 4 Dec 2026), the places cut to the fields read.
#[test]
fn places_say_where_passengers_may_board_and_alight() {
    let place = |name: &str, at: &str, pickup: &str, dropoff: &str| json!({ "name": name, "arrival": at, "departure": at, "pickupType": pickup, "dropoffType": dropoff });
    let departure: StopTime = serde_json::from_value(json!({
        "place": place("Lund Centralstation", "2026-12-21T20:15:00Z", "NORMAL", "NOT_ALLOWED"),
        "mode": "NIGHT_RAIL",
        "tripId": "20261221_16:25_no-Entur_SNT:ServiceJourney:fae5d39f-76c0-50f5-9a77-ad7e858f6497",
        "nextStops": [
            place("Malmö Centralstation", "2026-12-21T20:55:00Z", "NOT_ALLOWED", "NOT_ALLOWED"),
            place("København syd station", "2026-12-21T21:37:00Z", "NOT_ALLOWED", "NORMAL"),
        ],
    }))
    .unwrap();
    let leg = departure.onward().unwrap();
    let access = |p: &crate::plan::Place| (p.access().board, p.access().alight);
    let stops: Vec<_> = [&leg.from, &leg.intermediate_stops[0], &leg.to].map(access).to_vec();
    assert_eq!(stops, [(Some(true), Some(false)), (Some(false), Some(false)), (Some(false), Some(true))]);
    // Places saying nothing (SJ's) say nothing: another copy's rules count then.
    let bare: crate::plan::Place = serde_json::from_value(json!({ "name": "Lund Centralstation" })).unwrap();
    assert_eq!(access(&bare), (None, None));
}

// Origin: mutant — kills cargo-mutants misses in planner_number, ad45b65 (PR #24); data invented
#[test]
fn a_numberless_flixtrain_is_numbered_by_its_trip_id_but_never_0() {
    let flixtrain = |number: u32| {
        let mut leg: Leg = serde_json::from_value(json!({
            "mode": "LONG_DISTANCE",
            "from": { "name": "A" },
            "to": { "name": "B" },
            "startTime": "2026-11-02T07:44:00Z",
            "endTime": "2026-11-02T09:00:00Z",
            "displayName": "FlixTrain FLX10",
            "tripId": format!("20261102_07:44_eu-flixbus_FLX10-{number}-0744112026-RB#HH-00"),
        }))
        .unwrap();
        identify(&mut leg);
        leg.named_number
    };
    assert_eq!(flixtrain(1240), Some(1240), "a FlixTrain numbered in its id");
    assert_eq!(flixtrain(0), None, "a FlixTrain numbered 0 in its id");
}

// Origin: recorded — Neustadt (Weinstr) → Göteborg C, Transitous plan, 2026-10-24 (testdata/motis/plan_neustadt_goeteborg.json, aac781a)
#[test]
fn legs_and_places_from_a_real_answer() {
    let plan: PlanResponse = serde_json::from_str(PLAN).unwrap();
    assert_eq!(plan.itineraries.len(), 6);
    let legs = &plan.itineraries[0].legs;
    let walks: Vec<&Leg> = legs.iter().filter(|l| !l.is_transit()).collect();
    assert!(walks.iter().all(|l| l.mode == Mode::Walk), "only walks lack a trip");
    let ice = legs.iter().find(|l| l.label() == "ICE 772").unwrap();
    assert_eq!((ice.class(), ice.train_number()), (Some(ProductClass::LongDistance), Some(772)));
    assert_eq!(ice.duration(), ice.end_time - ice.start_time);
    assert!(ice.duration() > SignedDuration::from_hours(4));
    // Station ids: the parent station where the feed has one, else the stop.
    assert_eq!(ice.from.station_id(), Some("de-DELFI_de:08222:2417"));
    assert_ne!(ice.from.stop_id.as_deref(), ice.from.station_id());
    let ece = legs.iter().find(|l| l.label() == "ECE (394)").unwrap();
    assert_eq!(ece.from.station_id(), Some("dk-rejseplanen_000008020400"));
    assert_eq!(ece.from.parent_id, None);
}

// ---- client ----

type Answer = (StatusCode, Option<&'static str>, String);

/// Stand-in MOTIS: answers by path, in turn (the last one repeats); logs
/// every request's path and query.
#[derive(Default)]
struct Fake {
    answers: Mutex<HashMap<String, Vec<Answer>>>,
    geocode: Mutex<HashMap<String, Value>>,
    log: Mutex<Vec<(String, HashMap<String, String>)>>,
}

impl Fake {
    fn on(&self, path: &str, status: u16, retry_after: Option<&'static str>, body: &str) -> &Self {
        self.answers.lock().unwrap().entry(path.to_owned()).or_default().push((
            StatusCode::from_u16(status).unwrap(),
            retry_after,
            body.to_owned(),
        ));
        self
    }

    /// Geocoder answer for the query text `text`; other texts find nothing.
    fn geocode(&self, text: &str, matches: Value) -> &Self {
        self.geocode.lock().unwrap().insert(text.to_owned(), matches);
        self
    }

    fn texts(&self) -> Vec<String> {
        self.log.lock().unwrap().iter().filter_map(|(_, q)| q.get("text").cloned()).collect()
    }

    fn requests(&self) -> usize {
        self.log.lock().unwrap().len()
    }
}

async fn answer(
    State(fake): State<Arc<Fake>>,
    Query(query): Query<HashMap<String, String>>,
    request: Request,
) -> Response {
    let path = request.uri().path().to_owned();
    fake.log.lock().unwrap().push((path.clone(), query.clone()));
    if path == "/api/v1/geocode" && fake.answers.lock().unwrap().get(&path).is_none() {
        let matches = fake.geocode.lock().unwrap().get(&query["text"]).cloned().unwrap_or_else(|| json!([]));
        return axum::Json(matches).into_response();
    }
    let (status, retry_after, body) = {
        let mut answers = fake.answers.lock().unwrap();
        match answers.get_mut(&path) {
            Some(queue) if queue.len() > 1 => queue.remove(0),
            Some(queue) => queue[0].clone(),
            None => (StatusCode::NOT_FOUND, None, String::new()),
        }
    };
    match retry_after {
        Some(seconds) => (status, [(header::RETRY_AFTER, seconds)], body).into_response(),
        None => (status, body).into_response(),
    }
}

async fn client(fake: &Arc<Fake>) -> Motis {
    let base = testkit::serve(Router::new().fallback(answer).with_state(fake.clone())).await;
    Motis::new(&base, "umstieg-test").unwrap()
}

fn stop(kind: &str, name: &str, id: &str) -> Value {
    json!({ "type": kind, "name": name, "id": id, "lat": 49.46, "lon": 8.17 })
}

fn with_modes(name: &str, id: &str, modes: &[&str]) -> Value {
    let mut s = stop("STOP", name, id);
    s["modes"] = json!(modes);
    s
}

// Origin: feature — stop resolution retries station-word spellings, aac781a; data invented (Bad Dürkheim names, hand-made answer)
#[tokio::test]
async fn stop_retries_spellings_until_the_place_words_match() {
    let fake = Arc::new(Fake::default());
    fake.geocode("Bad Dürkheim Hbf", json!([stop("STOP", "Hauptbahnhof", "de-DELFI_de:08111:6115")])).geocode(
        "Bad Dürkheim Bahnhof",
        json!([
            stop("ADDRESS", "Bad Dürkheim Bahnhof", "address"),
            stop("STOP", "Bad Dürkheim Bahnhofstraße", "de-DELFI_de:07332:120"),
            stop("STOP", "Bad Dürkheim, Bahnhof", "de-DELFI_de:07332:116_G"),
        ]),
    );
    let motis = client(&fake).await;
    let found = motis.stop("Bad Dürkheim Hbf").await.unwrap();
    assert_eq!((found.id.as_str(), found.name.as_str()), ("de-DELFI_de:07332:116_G", "Bad Dürkheim, Bahnhof"));
    assert_eq!(found.position, Some((49.46, 8.17)));
    assert_eq!(fake.texts(), ["Bad Dürkheim Hbf", "Bad Dürkheim Bahnhof"], "original spelling, station words swapped");
}

// Origin: feature — geocoder order wins among matching stations, aac781a; data invented
#[tokio::test]
async fn stop_prefers_stations_in_geocoder_order() {
    let fake = Arc::new(Fake::default());
    fake.geocode(
        "Mannheim",
        json!([
            stop("STOP", "Mannheim Paradeplatz", "p"),
            stop("STOP", "Mannheim Hbf", "hbf"),
            stop("STOP", "Mannheim-Neckarau Bahnhof", "neckarau"),
        ]),
    )
    .geocode("Malmö", json!([stop("STOP", "Malmö Triangeln", "t"), stop("STOP", "Malmö C", "c")]))
    .geocode(
        "Neustadt Weinstr",
        json!([stop("STOP", "Neustadt (Holst)", "holst"), stop("STOP", "Neustadt (Weinstr) Hbf", "w")]),
    )
    .geocode("Koebenhavn H", json!([stop("STOP", "København H", "kh")]))
    .geocode("Paradeplatz", json!([stop("STOP", "Mannheim Paradeplatz", "p")]));
    let motis = client(&fake).await;
    let cases =
        [("Mannheim", "hbf"), ("Malmö", "c"), ("Neustadt Weinstr", "w"), ("Koebenhavn H", "kh"), ("Paradeplatz", "p")];
    for (text, id) in cases {
        assert_eq!(motis.stop(text).await.unwrap().id, id, "{text}");
    }
}

// Origin: bug — "Koln Hbf" found no "Köln Hbf", c723cdc (PR #6, Flourish finding 6005); data invented
#[tokio::test]
async fn stop_matches_place_words_typed_without_accents() {
    let fake = Arc::new(Fake::default());
    fake.geocode("Koln Hbf", json!([stop("STOP", "Kiel Hbf", "kiel"), stop("STOP", "Köln Hbf", "koeln")]))
        .geocode("Zurich HB", json!([stop("STOP", "Zürich HB", "zh")]))
        .geocode("Geneve", json!([stop("STOP", "Genève", "ge")]))
        .geocode("Koln Sued", json!([stop("STOP", "Köln Süd", "sued")]));
    let motis = client(&fake).await;
    let cases = [("Koln Hbf", "koeln"), ("Zurich HB", "zh"), ("Geneve", "ge"), ("Koln Sued", "sued")];
    for (text, id) in cases {
        assert_eq!(motis.stop(text).await.unwrap().id, id, "{text}");
    }
}

// Origin: bug — every accent dropped, ß still folded, b870e28 (PR #6, Flourish finding 6005); data invented (real station names, no recorded answer)
#[test]
fn unaccented_drops_accents_and_folds_the_rest() {
    let cases = [
        ("Köln Hbf", "koln hbf"),
        ("Ålesund", "alesund"),
        ("Besançon-Viotte", "besancon viotte"),
        ("Saint-Étienne", "saint etienne"),
        ("Ïle", "ile"),
        ("Kraków Główny", "krakow glowny"),
        ("Plzeň", "plzen"),
        ("Přerov", "prerov"),
        ("Košice", "kosice"),
        ("Zürich HB", "zurich hb"),
        ("Vysoké Mýto", "vysoke myto"),
        ("Žilina", "zilina"),
        ("Gießen", "giessen"),
    ];
    for (input, expected) in cases {
        assert_eq!(unaccented(input), expected, "{input:?}");
    }
}

// Origin: feature — the geocoder prefers stops with trains over a coach stop named "train station", 221767b; data invented
#[tokio::test]
async fn stop_prefers_where_trains_call_over_a_coach_stop_named_train_station() {
    let fake = Arc::new(Fake::default());
    fake.geocode(
        "Berlin Südkreuz",
        json!([
            with_modes("Berlin Südkreuz train station", "coach", &["COACH"]),
            with_modes("Berlin Südkreuz", "rail", &["LONG_DISTANCE", "BUS"]),
        ]),
    )
    .geocode(
        "Hamburg Hbf",
        json!([
            with_modes("Hamburg Hbf", "bus", &["BUS"]),
            with_modes("Hamburg Hbf", "s", &["SUBURBAN"]),
            with_modes("Hamburg Hbf", "ice", &["HIGHSPEED_RAIL"]),
        ]),
    );
    let motis = client(&fake).await;
    assert_eq!(motis.stop("Berlin Südkreuz").await.unwrap().id, "rail");
    assert_eq!(motis.stop("Hamburg Hbf").await.unwrap().id, "s", "any trains count, in the geocoder's order");
}

// Origin: recorded — Celle's stop, Transitous geocoder, 26 Dec 2026 (its modes invented)
#[tokio::test]
async fn a_passenger_station_is_found_under_its_places_name() {
    let fake = Arc::new(Fake::default());
    fake.geocode("Celle Pbf", json!([with_modes("Celle Bahnhof", "de-DELFI_de:03351:50", &["REGIONAL_RAIL"])]));
    let motis = client(&fake).await;
    assert_eq!(motis.stop("Celle Pbf").await.unwrap().id, "de-DELFI_de:03351:50");
}

// Origin: recorded — Frankfurt am Main / an der Oder, Transitous geocoder, 2026-10-30 (abridged; 83c0b20, PR #30, Flourish finding 6246)
#[tokio::test]
async fn stop_ignores_connecting_words_missing_from_stop_names() {
    // Transitous' answers of 2026-10-30, abridged: the geocoder ranks queries with "am", "an der" badly.
    let fake = Arc::new(Fake::default());
    let main_hbf = |name: &str| with_modes(name, "main-hbf", &["LONG_DISTANCE", "SUBURBAN"]);
    let main_sued = || with_modes("Frankfurt (Main) Süd", "main-sued", &["LONG_DISTANCE", "SUBURBAN"]);
    for text in ["Frankfurt am Main Hbf", "Frankfurt am Main Hauptbahnhof"] {
        fake.geocode(text, json!([main_hbf("Frankfurt Hauptbahnhof"), main_sued()]));
    }
    fake.geocode(
        "Frankfurt am Main Bahnhof",
        json!([with_modes("Frankfurt (Main) Höchst Bahnhof", "hoechst", &["REGIONAL_RAIL"])]),
    )
    .geocode(
        "Frankfurt am Main",
        json!([
            with_modes("Frankfurt am Main, P+R", "p+r", &["RIDE_SHARING"]),
            main_hbf("Frankfurt (M) Hbf"),
            with_modes("Frankfurt (Main) Am Riedsteg", "riedsteg", &["BUS"]),
        ]),
    )
    .geocode("Frankfurt Main Hbf", json!([main_hbf("Frankfurt(Main) Hbf"), main_sued()]))
    .geocode(
        "Frankfurt an der Oder",
        json!([
            with_modes("Frankfurt (Oder), An den Seefichten", "seefichten", &["BUS"]),
            with_modes("Frankfurt (Main) An der Bornhohl", "bornhohl", &["BUS"]),
        ]),
    )
    .geocode(
        "Frankfurt Oder Hbf",
        json!([
            main_hbf("Frankfurt (M) Hbf"),
            with_modes("Frankfurt (Oder), Bahnhof", "oder", &["LONG_DISTANCE", "REGIONAL_RAIL"]),
        ]),
    );
    let motis = client(&fake).await;
    assert_eq!(motis.stop("Frankfurt am Main Hbf").await.unwrap().id, "main-hbf");
    assert_eq!(motis.stop("Frankfurt an der Oder Hbf").await.unwrap().id, "oder");
}

// Origin: recorded — Transitous geocoder for "Hamburg-Sternschanze", "Bad Dürkheim Hbf" and "Bad Dürkheim Bahnhof", queried 15 Dec 2026 (testdata/motis/geocode_hamburg_sternschanze_bad_duerkheim.json). "Hamburg-Sternschanze", DB's name, found no stop in a search Reinbek → Hamburg-Sternschanze that day.
#[tokio::test]
async fn stop_finds_a_stop_named_without_its_town() {
    // Hamburg's stops go without the town: "Sternschanze (Messe)", in
    // Hamburg. "Hamburg Hbf", next, is the town without the place. For
    // "Bad Dürkheim Hbf", "Bad Ems Hauptbahnhof" names "Bad" only, in Bad Ems.
    let answers: Value =
        serde_json::from_str(include_str!("../testdata/motis/geocode_hamburg_sternschanze_bad_duerkheim.json"))
            .unwrap();
    let fake = Arc::new(Fake::default());
    for (text, matches) in answers.as_object().unwrap() {
        fake.geocode(text, matches.clone());
    }
    let motis = client(&fake).await;
    let cases = [("Hamburg-Sternschanze", "Sternschanze (Messe)"), ("Bad Dürkheim Hbf", "Bad Dürkheim, Bahnhof")];
    for (text, name) in cases {
        assert_eq!(motis.stop(text).await.unwrap().name, name, "{text}");
    }
}

// Origin: hunter's review of PR #177; data partly invented: Transitous geocoder for "Hamburg Altona", recorded 15 Dec 2026 (testdata/motis/geocode_hamburg_altona.json), answered "Hamburg-Altona" (the station's long-distance stop) first, then "Altona" (the S-Bahn stop, in Hamburg). Here the two are swapped, as the geocoder's order isn't promised: both have trains and neither is named a station, so only the whole name decides. The point: a stop matched through its town alone ("Altona" in Hamburg) comes after one naming every word.
#[tokio::test]
async fn a_stop_naming_every_word_comes_before_one_found_through_its_town() {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../testdata/motis/geocode_hamburg_altona.json")).unwrap();
    let mut swapped = recorded.clone();
    swapped.swap(0, 1);
    for answer in [recorded, swapped] {
        let fake = Arc::new(Fake::default());
        fake.geocode("Hamburg Altona", Value::Array(answer));
        let motis = client(&fake).await;
        assert_eq!(motis.stop("Hamburg Altona").await.unwrap().name, "Hamburg-Altona");
    }
}

// Origin: recorded — Mülheim an der Ruhr, Frankfurt am Main West, Immenstadt, Freiburg, Transitous geocoder, 2026-10-31 (abridged; 83c0b20, PR #30, Flourish finding 6246)
#[tokio::test]
async fn only_a_station_may_leave_out_the_connecting_words() {
    // Transitous' answers of 2026-10-31, abridged: without "an der", "am", "im" the
    // qualifier fits bus, U-Bahn and ride-sharing stops that name it by chance.
    let fake = Arc::new(Fake::default());
    let rrz = || with_modes("Mülheim Rhein-Ruhr-Zentrum", "rrz", &["SUBWAY", "BUS"]);
    let immenstadt = || with_modes("Immenstadt i. Allgäu,", "amarillo", &[]);
    fake.geocode("Mülheim Ruhr Hbf", json!([with_modes("Mülheim Hauptbahnhof", "hbf", &["REGIONAL_RAIL"])]))
        .geocode("Mülheim Ruhr Bahnhof", json!([rrz()]))
        .geocode("Mülheim Ruhr", json!([rrz(), with_modes("Mülheim Hochschule Ruhr West", "hrw", &["TRAM"])]))
        .geocode("Frankfurt Main West", json!([with_modes("Frankfurt (Main) Atzelberg West", "bus", &["BUS"])]))
        .geocode("Immenstadt Allgäu", json!([immenstadt()]))
        .geocode(
            "Immenstadt Allgäu Bahnhof",
            json!([with_modes("Immenstadt, Bahnhof", "bf", &["REGIONAL_RAIL"]), immenstadt()]),
        )
        .geocode("Freiburg im Breisgau Faigle", json!([with_modes("Freiburg im Breisgau, Faigle", "faigle", &[])]));
    let motis = client(&fake).await;
    for text in ["Mülheim an der Ruhr Hbf", "Frankfurt am Main West", "Immenstadt im Allgäu"] {
        let found = motis.stop(text).await.map(|s| s.id);
        assert!(found.is_err(), "{text}: found {found:?}");
    }
    assert_eq!(motis.stop("Freiburg im Breisgau Faigle").await.unwrap().id, "faigle", "named with \"im\"");
}

// Origin: recorded — Prien am Chiemsee, Hanau am Main, Transitous geocoder, 2026-10-31 (abridged; 83c0b20, PR #30, Flourish finding 6246)
#[tokio::test]
async fn a_station_without_the_connecting_words_names_only_the_place() {
    // Transitous' answers of 2026-10-31, abridged: other stations name the qualifier too.
    let fake = Arc::new(Fake::default());
    let steinheim = || with_modes("Hanau-Steinheim (Main) Bahnhof", "steinheim", &["SUBURBAN"]);
    let hanau = || json!([with_modes("Hanau Hauptbahnhof", "hanau", &["LONG_DISTANCE"]), steinheim()]);
    fake.geocode(
        "Prien Chiemsee",
        json!([
            with_modes("Prien am Chiemsee", "prien", &["HIGHSPEED_RAIL", "REGIONAL_RAIL"]),
            with_modes("Stock Hafen Bahnhof, Prien a. Chiemsee", "stock", &["REGIONAL_RAIL"]),
        ]),
    )
    .geocode("Hanau Main Hbf", hanau())
    .geocode("Hanau Main Bahnhof", json!([steinheim()]))
    .geocode("Hanau Main Hauptbahnhof", hanau())
    .geocode("Hanau Main", json!([with_modes("Hanau Mainstraße", "bus", &["BUS"])]));
    let motis = client(&fake).await;
    let prien = motis.stop("Prien am Chiemsee").await.ok().map(|s| s.id);
    let hanau = motis.stop("Hanau am Main Hbf").await.ok().map(|s| s.id);
    assert_eq!((prien, hanau), (Some("prien".to_owned()), None), "Hanau's own station doesn't name \"Main\"");
}

// Origin: recorded — Rottenburg, Biberach, Lauffen, Esslingen, Transitous geocoder, 2026-10-31 (abridged; 83c0b20, PR #30, Flourish finding 6246)
#[tokio::test]
async fn a_stop_the_typed_name_finds_is_kept() {
    // Transitous' answers of 2026-10-31, abridged: without the connecting words the
    // geocoder names the same stops differently ("Rottenburg (Neckar)").
    let fake = Arc::new(Fake::default());
    let biberach = &["HIGHSPEED_RAIL", "REGIONAL_RAIL"];
    fake.geocode(
        "Rottenburg am Neckar",
        json!([
            with_modes("Rottenburg am Neckar, P+R", "p+r", &[]),
            with_modes("Rottenburg am Neckar, Bahnhof", "rottenburg", &["RIDE_SHARING"]),
        ]),
    )
    .geocode(
        "Rottenburg Neckar",
        json!([
            with_modes("Rottenburg (Neckar)", "rottenburg", &["RIDE_SHARING"]),
            with_modes("Rottenburg am Neckar, P+R", "p+r", &[]),
        ]),
    )
    .geocode(
        "Biberach an der Riß",
        json!([
            with_modes("Biberach an der Riß, Süd", "sued", &[]),
            with_modes("Biberach an der Riß, ZOB/Bahnhof", "biberach", biberach),
        ]),
    )
    .geocode(
        "Biberach Riß",
        json!([
            with_modes("Biberach (Riss), Bahnhof/ZOB", "biberach", biberach),
            with_modes("Biberach an der Riß, Süd", "sued", &[]),
        ]),
    )
    .geocode(
        "Lauffen am Neckar",
        json!([with_modes("Lauffen am Neckar,", "lauffen", &[]), with_modes("Lauffen am Neckar, P+R", "p+r", &[])]),
    )
    .geocode(
        "Lauffen Neckar",
        json!([with_modes("Lauffen (Neckar)", "lauffen", &[]), with_modes("Lauffen am Neckar, P+R", "p+r", &[])]),
    )
    .geocode("Esslingen am Neckar", json!([with_modes("Esslingen am Neckar,", "esslingen", &[])]))
    .geocode("Esslingen Neckar", json!([with_modes("Esslingen (Neckar)", "esslingen", &[])]))
    .geocode(
        "Esslingen Neckar Bahnhof",
        json!([
            with_modes("Esslingen am Neckar, Oberessl. Bahnhof (Süd)", "oberesslingen", &[]),
            with_modes("Esslingen (N)", "n", &["REGIONAL_RAIL"]),
        ]),
    );
    let motis = client(&fake).await;
    let mut found = Vec::new();
    for text in ["Rottenburg am Neckar", "Biberach an der Riß", "Lauffen am Neckar", "Esslingen am Neckar"] {
        found.push(motis.stop(text).await.ok().map(|s| s.id));
    }
    let expected = ["rottenburg", "biberach", "lauffen", "esslingen"].map(|id| Some(id.to_owned()));
    assert_eq!(found, expected);
}

// Origin: recorded — Königstein im Taunus, Transitous geocoder, 2026-10-31 (abridged; 83c0b20, PR #30, Flourish finding 6246)
#[tokio::test]
async fn a_station_found_on_asking_again_may_be_typed_without_accents() {
    // Transitous' answer of 2026-10-31, abridged: "Konigstein im Taunus" finds no stop naming "im".
    let fake = Arc::new(Fake::default());
    let mut station = stop("STOP", "Königstein (Taunus) Bahnhof", "koenigstein");
    station["modes"] = json!(["REGIONAL_RAIL", "BUS"]);
    fake.geocode("Konigstein Taunus", json!([station]));
    let motis = client(&fake).await;
    assert_eq!(motis.stop("Konigstein im Taunus").await.unwrap().id, "koenigstein");
}

// Origin: bug — text without connecting words is asked once, 83c0b20 (PR #30, Flourish finding 6246); data invented
#[tokio::test]
async fn text_without_connecting_words_is_asked_once() {
    let fake = Arc::new(Fake::default());
    let motis = client(&fake).await;
    let error = motis.stop("Atlantis Hbf").await.unwrap_err().to_string();
    assert_eq!(fake.texts().len(), 4, "{error}");
}

// Origin: feature — the bare place is asked last and errors list every query, aac781a; data invented
#[tokio::test]
async fn stop_tries_bare_place_last_and_reports_all_queries() {
    let fake = Arc::new(Fake::default());
    fake.geocode("Altona", json!([stop("STOP", "Hamburg-Altona", "altona")]));
    let motis = client(&fake).await;
    assert_eq!(motis.stop("Altona Bahnhof").await.unwrap().id, "altona");
    assert_eq!(fake.texts().last().map(String::as_str), Some("Altona"));
    assert!(fake.texts().contains(&"Altona Hauptbahnhof".to_owned()));

    let error = motis.stop("Atlantis Hbf").await.unwrap_err().to_string();
    assert!(error.contains("Atlantis Hbf") && error.contains("Atlantis Hauptbahnhof"), "{error}");
}

// Origin: feature — suggestions: unique names, at most eight, stops with trains first, 8c732f6; data invented
#[tokio::test]
async fn suggestions_are_unique_stop_names_at_most_eight_stops_with_trains_first() {
    let fake = Arc::new(Fake::default());
    let mut matches = vec![stop("ADDRESS", "Hamburg Straße", "a"), stop("STOP", "Hamburg Hbf", "1")];
    matches.push(stop("STOP", "Hamburg Hbf", "2"));
    matches.extend((0..10).map(|i| stop("STOP", &format!("Hamburg {i}"), &format!("x{i}"))));
    matches[5]["modes"] = json!(["REGIONAL_RAIL"]); // "Hamburg 2"
    fake.geocode("Hamb", Value::Array(matches));
    let motis = client(&fake).await;
    let found: Vec<(String, String)> =
        motis.suggest("Hamb").await.unwrap().into_iter().map(|s| (s.name, s.id)).collect();
    let expected = [
        ("Hamburg 2", "x2"),
        ("Hamburg Hbf", "1"),
        ("Hamburg 0", "x0"),
        ("Hamburg 1", "x1"),
        ("Hamburg 3", "x3"),
        ("Hamburg 4", "x4"),
        ("Hamburg 5", "x5"),
        ("Hamburg 6", "x6"),
    ];
    assert_eq!(found, expected.map(|(n, i)| (n.to_owned(), i.to_owned())));
    assert_eq!(motis.suggest("nothing").await.unwrap(), Vec::<Suggestion>::new());
}

// Origin: feature — suggestions carry the area marked for display (Markaryd bus stop in Ödeshögs kommun, observed), 7e041db; data invented (hand-built answer)
#[tokio::test]
async fn suggestions_say_where_a_stop_lies() {
    let fake = Arc::new(Fake::default());
    let area = |name: &str, default: bool| json!({ "name": name, "adminLevel": 7.0, "default": default });
    let mut hamlet = stop("STOP", "Markaryd", "bus");
    hamlet["areas"] = json!([area("Sverige", false), area("Ödeshögs kommun", true), area("Ödeshög", false)]);
    let mut town = stop("STOP", "Markaryd station", "rail");
    town["areas"] = json!([area("Markaryds kommun", false)]);
    // The same name elsewhere is another stop; another feed's name for one
    // station in the same place is that station.
    let mut namesake = stop("STOP", "Markaryd", "elsewhere");
    namesake["areas"] = json!([area("Markaryds kommun", true)]);
    let mut again = stop("STOP", "Markaryd St.", "copy");
    again["areas"] = json!([area("Markaryds kommun", true)]);
    fake.geocode("Markaryd", json!([hamlet, town, namesake, again]));
    let motis = client(&fake).await;
    let found: Vec<(String, Option<String>)> =
        motis.suggest("Markaryd").await.unwrap().into_iter().map(|s| (s.id, s.area)).collect();
    // The area to show is the one marked so; none marked, none.
    let expected = [("bus", Some("Ödeshögs kommun")), ("rail", None), ("elsewhere", Some("Markaryds kommun"))];
    assert_eq!(found, expected.map(|(id, area)| (id.to_owned(), area.map(str::to_owned))));
}

// Origin: feature — a picked stop is found by its id, 8c732f6; data invented
#[tokio::test]
async fn a_picked_stop_is_found_by_its_id_among_those_of_its_name() {
    let fake = Arc::new(Fake::default());
    let mut second = stop("STOP", "Hamburg Hbf", "s");
    second["lat"] = json!(53.55);
    fake.geocode("Hamburg Hbf", json!([stop("STOP", "Hamburg Hbf", "bus"), second]));
    let motis = client(&fake).await;
    let found = motis.stop_by_id("Hamburg Hbf", "s").await.unwrap();
    assert_eq!((found.id.as_str(), found.position), ("s", Some((53.55, 8.17))));
    let error = motis.stop_by_id("Hamburg Hbf", "gone").await.unwrap_err().to_string();
    assert!(error.contains("no longer knows the station \"Hamburg Hbf\" (gone)"), "{error}");
}

// Origin: feature — remembered stations outlive their ids; ids, names and order recorded (Transitous geocoder, "Mannheim Hbf", 2 Jan 2027, abridged), Mannheim's earlier id is the one in 8c732f6 (Oct 2026). Invented: the earlier years of the Austrian feed's ids for Wien and Köln (today's answer has that feed as 2026 and as 2027 side by side) and the ids that are another stop's, to show what isn't taken for the same.
#[tokio::test]
async fn a_picked_stop_is_found_after_its_id_changed() {
    let fake = Arc::new(Fake::default());
    let (mannheim, wien, koeln) = (
        "at-Railway-Current-Reference-Data-2026_de:08222:2417:4:2",
        "at-Railway-Current-Reference-Data-2026_Pat:49:1349",
        "at-Railway-Current-Reference-Data-2027_de:05315:11201:7:72",
    );
    fake.geocode(
        "Mannheim Hbf",
        json!([
            stop("STOP", "Lindenhof, MA Hauptbahnhof Süd", "de-DELFI_de:08222:2383:1:TrRiN"),
            stop("STOP", "MANNHEIM HBF", mannheim),
            stop("STOP", "Wien Hauptbahnhof", wien),
            stop("STOP", "Köln Hauptbahnhof", koeln),
        ]),
    );
    let motis = client(&fake).await;
    for (picked, now) in [
        ("de-DELFI_de:08222:2417_G", Some(mannheim)),
        ("at-Railway-Current-Reference-Data-2025_Pat:49:1349", Some(wien)),
        ("at-Railway-Current-Reference-Data-2026_de:05315:11201:7:72", Some(koeln)),
        // Another feed's number may be another stop's, unless it is a DHID.
        ("hu-other_Pat:49:1349", None),
        ("at-Railway-Current-Reference-Data-2025_Pat:49:1350", None),
        ("de-DELFI_de:08222:2418", None),
        ("gone", None),
    ] {
        assert_eq!(motis.stop_by_id("Mannheim Hbf", picked).await.ok().map(|s| s.id).as_deref(), now, "{picked}");
    }
}

// Origin: review — hunter on #224: Marseille's feeds 39601 and 39602 number different stops alike; feed names real (Transitous's feed list, 2 Jan 2027), stop numbers real for the first, Singen's and Marseille's, the other years and "1" invented
#[test]
fn only_the_year_in_a_feeds_name_may_change() {
    let marseille =
        "fr-reseaux-de-transports-en-commun-de-la-metropole-daix-marseille-provence-et-des-bouches-du-rhone-";
    let grand_est = "fr-offre-de-transport-du-reseau-fluo-grand-est";
    for (a, b, same) in [
        (
            "at-Railway-Current-Reference-Data-2026_Pat:49:1349".to_owned(),
            "at-Railway-Current-Reference-Data-2027_Pat:49:1349".to_owned(),
            true,
        ),
        (
            "ch-opentransportdataswiss26_Parent8014558".to_owned(),
            "ch-opentransportdataswiss27_Parent8014558".to_owned(),
            true,
        ),
        (format!("{marseille}-39601_MAMP-20013"), format!("{marseille}-39602_MAMP-20013"), false),
        (format!("{grand_est}-haut-rhin-68_1"), format!("{grand_est}-haut-rhin-67_1"), false),
        ("si-greengo-1451_1".to_owned(), "si-greengo-1452_1".to_owned(), false),
        (
            "au-nsw-Transport-for-New-South-Wales-northcoast2_1".to_owned(),
            "au-nsw-Transport-for-New-South-Wales-northcoast3_1".to_owned(),
            false,
        ),
    ] {
        assert_eq!(same_stop(&a, &b), same, "{a} {b}");
    }
}

// Origin: bug avoided — the stop picked itself, not another of its station; data invented (platforms of Mannheim Hbf as two stops), as no recorded answer lists one station twice
#[tokio::test]
async fn a_picked_stop_still_known_is_taken_before_another_of_its_station() {
    let fake = Arc::new(Fake::default());
    let (first, second) = ("de-DELFI_de:08222:2417:1:1", "de-DELFI_de:08222:2417:4:2");
    fake.geocode("Mannheim Hbf", json!([stop("STOP", "Mannheim Hbf", first), stop("STOP", "Mannheim Hbf", second)]));
    assert_eq!(client(&fake).await.stop_by_id("Mannheim Hbf", second).await.unwrap().id, second);
}

// Origin: feature — plans cached on disk, aac781a (in-memory cache dropped 024818d, PR #96, Flourish finding 7509); data real (testdata/motis/plan_neustadt_goeteborg.json)
#[tokio::test]
async fn plans_are_asked_once_then_cached_on_disk() {
    let fake = Arc::new(Fake::default());
    fake.on("/api/v5/plan", 200, None, PLAN);
    let motis = client(&fake).await;
    let window = SignedDuration::from_hours(1);
    let first = motis.plan("from", "to", at("06:00"), window).await.unwrap();
    assert_eq!(first.len(), 6);
    let (_, query) = fake.log.lock().unwrap()[0].clone();
    let expected =
        [("fromPlace", "from"), ("toPlace", "to"), ("time", "2026-10-24T06:00:00Z"), ("searchWindow", "3600")];
    for (key, value) in expected {
        assert_eq!(query.get(key).map(String::as_str), Some(value), "{key}");
    }
    assert_eq!(motis.plan("from", "to", at("06:00"), window).await.unwrap().len(), 6);
    assert_eq!(fake.requests(), 1);
    assert_eq!(motis.request_count(), 1);

    motis.plan("from", "to", at("07:00"), window).await.unwrap();
    motis.plan("from", "to", at("06:00"), SignedDuration::from_hours(2)).await.unwrap();
    assert_eq!(fake.requests(), 3, "other times and windows are other queries");
    assert!(!fake.log.lock().unwrap().iter().any(|(_, q)| q.contains_key("arriveBy")), "leaving after a time");

    // Arriving by a time is another query, asked with arriveBy.
    motis.plan_arriving("from", "to", at("06:00"), window).await.unwrap();
    motis.plan_arriving("from", "to", at("06:00"), window).await.unwrap();
    assert_eq!(fake.requests(), 4);
    let (_, query) = fake.log.lock().unwrap()[3].clone();
    assert_eq!(
        (query.get("arriveBy").map(String::as_str), query.get("time").map(String::as_str)),
        (Some("true"), Some("2026-10-24T06:00:00Z"))
    );

    // A new client (another run) against the same server reads the disk cache.
    let again = Motis::new(&format!("{}/", motis.base), "umstieg-test").unwrap();
    assert_eq!(again.plan("from", "to", at("06:00"), window).await.unwrap().len(), 6);
    assert_eq!((fake.requests(), again.request_count()), (4, 0));

    // Another server is asked itself: cache keys include the base URL.
    let other = Arc::new(Fake::default());
    other.on("/api/v5/plan", 200, None, r#"{"itineraries":[]}"#);
    let elsewhere = client(&other).await;
    assert!(elsewhere.plan("from", "to", at("06:00"), window).await.unwrap().is_empty());
    assert_eq!(other.requests(), 1);
}

// Origin: bug — answers cached before they were decoded (hunter finding 9883); data real (testdata/motis/plan_neustadt_goeteborg.json), the maintenance page invented
#[tokio::test]
async fn an_undecodable_plan_is_asked_again() {
    let fake = Arc::new(Fake::default());
    fake.on("/api/v5/plan", 200, None, "<html>maintenance</html>").on("/api/v5/plan", 200, None, PLAN);
    let motis = client(&fake).await;
    let window = SignedDuration::from_hours(1);
    let error = motis.plan("from", "to", at("06:00"), window).await.unwrap_err();
    assert!(format!("{error:#}").contains("decoding plan"), "{error:#}");
    assert_eq!(motis.plan("from", "to", at("06:00"), window).await.unwrap().len(), 6);
    assert_eq!(motis.plan("from", "to", at("06:00"), window).await.unwrap().len(), 6);
    assert_eq!(fake.requests(), 2, "the plan that decoded is cached");
}

// Origin: feature — 429s retried honouring Retry-After, aac781a; data invented
#[tokio::test]
async fn too_many_requests_are_retried_honouring_retry_after() {
    let fake = Arc::new(Fake::default());
    fake.on("/api/v1/geocode", 429, Some("1"), "").on("/api/v1/geocode", 200, None, "[]");
    let motis = client(&fake).await;
    let started = Instant::now();
    assert_eq!(motis.suggest("x").await.unwrap(), Vec::<Suggestion>::new());
    assert!(started.elapsed() >= std::time::Duration::from_secs(1), "waited as told");
    assert_eq!(fake.requests(), 2);

    let fake = Arc::new(Fake::default());
    for _ in 1..MAX_ATTEMPTS {
        fake.on("/api/v1/geocode", 429, None, "");
    }
    fake.on("/api/v1/geocode", 200, None, "[]");
    let motis = client(&fake).await;
    assert_eq!(motis.suggest("x").await.unwrap(), Vec::<Suggestion>::new());
    assert_eq!(fake.requests(), MAX_ATTEMPTS as usize, "every attempt but the last may be a 429");

    let fake = Arc::new(Fake::default());
    fake.on("/api/v1/geocode", 429, Some("0"), "");
    let motis = client(&fake).await;
    let error = motis.suggest("x").await.unwrap_err().to_string();
    assert!(error.contains("429"), "{error}");
    assert_eq!(fake.requests(), MAX_ATTEMPTS as usize);
}

// Origin: feature — server errors aren't retried or cached, aac781a; the 500 invented, the answer after it recorded (Neustadt → Göteborg plan, Transitous, testdata/motis/plan_neustadt_goeteborg.json)
#[tokio::test]
async fn server_errors_are_not_retried() {
    let fake = Arc::new(Fake::default());
    fake.on("/api/v5/plan", 500, None, "boom").on("/api/v5/plan", 200, None, PLAN);
    let motis = client(&fake).await;
    let error = motis.plan("a", "b", at("06:00"), SignedDuration::from_hours(1)).await.unwrap_err().to_string();
    assert!(error.contains("500"), "{error}");
    assert_eq!(fake.requests(), 1);
    // The failure isn't cached: asking again reaches the (now working) server.
    assert_eq!(motis.plan("a", "b", at("06:00"), SignedDuration::from_hours(1)).await.unwrap().len(), 6);
}

// Origin: feature — transport errors are retried, aac781a; data invented
#[tokio::test]
async fn transport_errors_are_retried() {
    let (base, accepted) = testkit::serve_dropping(2, "200 OK", r#"[{"type":"STOP","name":"Fulda","id":"f"}]"#).await;
    let motis = Motis::new(&base, "umstieg-test").unwrap();
    assert_eq!(motis.suggest("Fulda").await.unwrap()[0].name, "Fulda");
    assert_eq!(accepted.load(Ordering::SeqCst), 3);

    let (base, _) = testkit::serve_dropping(usize::MAX, "200 OK", "").await;
    let motis = Motis::new(&base, "umstieg-test").unwrap();
    let error = motis.suggest("Fulda").await.unwrap_err();
    assert_eq!(error.to_string(), format!("GET {base}/api/v1/geocode"), "the last attempt's error: {error:#}");
    assert_eq!(motis.request_count(), MAX_ATTEMPTS as usize);
}

// Origin: mutant — kills a surviving mutant in the retry of truncated bodies in Motis' requests (afbfda2); data invented
#[tokio::test]
async fn bodies_cut_short_are_retried() {
    let body = r#"[{"type":"STOP","name":"Fulda","id":"f"}]"#;
    let (base, accepted) = testkit::serve_faulty(testkit::Fault::Truncate, 2, "200 OK", body).await;
    let motis = Motis::new(&base, "umstieg-test").unwrap();
    assert_eq!(motis.suggest("Fulda").await.unwrap()[0].name, "Fulda");
    assert_eq!(accepted.load(Ordering::SeqCst), 3);

    let (base, _) = testkit::serve_faulty(testkit::Fault::Truncate, usize::MAX, "200 OK", body).await;
    let motis = Motis::new(&base, "umstieg-test").unwrap();
    let error = motis.suggest("Fulda").await.unwrap_err();
    assert_eq!(error.to_string(), format!("reading {base}/api/v1/geocode"), "the last attempt's error: {error:#}");
    assert_eq!(motis.request_count(), MAX_ATTEMPTS as usize);
}

// ---- sketch ----

// Origin: feature — progress sketch draws plan trains, also cached ones, d6caa8b (PR #115); data real (testdata/motis/plan_neustadt_goeteborg.json)
#[tokio::test]
async fn plans_draw_their_trains_also_from_the_cache() {
    let fake = Arc::new(Fake::default());
    fake.on("/api/v5/plan", 200, None, PLAN);
    let (sketch, drawn) = testkit::recording();
    let motis = client(&fake).await.sketching(sketch);
    let answer = motis.plan("from", "to", at("06:00"), SignedDuration::from_hours(1)).await.unwrap();
    let trains = sketch::itineraries(&answer);
    let transit = answer.iter().flat_map(|i| &i.legs).filter(|l| l.is_transit()).count();
    assert_eq!((trains.len(), transit > 0), (transit, true), "one train per transit leg");
    assert_eq!(testkit::taken(&drawn), trains);
    motis.plan("from", "to", at("06:00"), SignedDuration::from_hours(1)).await.unwrap();
    assert_eq!(fake.requests(), 1);
    assert_eq!(testkit::taken(&drawn), trains, "a cached answer is drawn again");
}

/// A stop time at `name` (lat, lon) departing at `departure`, with `next` stops.
fn stop_time(trip: &str, name: &str, at_: (f64, f64), departure: &str, next: &[(&str, (f64, f64), &str)]) -> Value {
    let place = |name: &str, p: (f64, f64), arrival: Option<&str>, departure: Option<&str>| {
        json!({ "name": name, "lat": p.0, "lon": p.1,
                "scheduledArrival": arrival.map(|t| at(t).to_string()),
                "scheduledDeparture": departure.map(|t| at(t).to_string()) })
    };
    json!({
        "place": place(name, at_, None, Some(departure)),
        "mode": "REGIONAL_RAIL",
        "tripId": trip,
        "nextStops": next.iter().map(|&(n, p, t)| place(n, p, Some(t), None)).collect::<Vec<_>>(),
    })
}

// Origin: feature — progress sketch draws the asked station and departing trains, d6caa8b (PR #115); data invented (Alvesta times hand-made)
#[tokio::test]
async fn onward_draws_the_station_asked_and_the_trains_leaving() {
    let answer = json!({ "stopTimes": [
        stop_time("t1", "Alvesta", (56.9, 14.55), "08:00", &[("Växjö", (56.88, 14.81), "08:15")]),
        stop_time("t2", "Alvesta", (56.9, 14.55), "08:30", &[("Lund", (55.7, 13.19), "10:00")]),
    ]});
    let fake = Arc::new(Fake::default());
    fake.on("/api/v5/stoptimes", 200, None, &answer.to_string());
    let (sketch, drawn) = testkit::recording();
    let motis = client(&fake).await.sketching(sketch);
    let legs = motis.onward(Some("stop"), None, at("07:30"), at("10:30")).await.unwrap();
    let place = Place { name: "Alvesta".to_owned(), at: (56.9, 14.55) };
    let asked = Item::Asked { place, span: Some((at("07:30").as_second(), at("10:30").as_second())), seen: Vec::new() };
    let mut expected = vec![asked];
    expected.extend(legs.iter().filter_map(sketch::train));
    assert_eq!(expected.len(), 3);
    assert_eq!(testkit::taken(&drawn), expected);
}

// Origin: feature — progress sketch draws an asked trip, d6caa8b (PR #115); data invented
#[tokio::test]
async fn a_trip_asked_for_draws_its_train() {
    let leg = json!({
        "mode": "REGIONAL_RAIL", "tripId": "t9",
        "startTime": at("08:00").to_string(), "endTime": at("09:00").to_string(),
        "from": { "name": "A", "lat": 50.0, "lon": 8.0, "departure": at("08:00").to_string() },
        "to": { "name": "B", "lat": 51.0, "lon": 9.0, "arrival": at("09:00").to_string() },
    });
    let fake = Arc::new(Fake::default());
    fake.on("/api/v5/trip", 200, None, &json!({ "legs": [leg] }).to_string());
    let (sketch, drawn) = testkit::recording();
    let motis = client(&fake).await.sketching(sketch);
    motis.trip("t9").await.unwrap();
    let stops = vec![
        sketch::Stop(50.0, 8.0, None, Some(at("08:00").as_second())),
        sketch::Stop(51.0, 9.0, Some(at("09:00").as_second()), None),
    ];
    assert_eq!(testkit::taken(&drawn), [Item::Train { id: "t9".to_owned(), stops }]);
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
struct Runs {
    stoptimes: AtomicUsize,
    trips: Mutex<Vec<String>>,
    asked: Mutex<Vec<HashMap<String, String>>>,
}

/// A Transitous stand-in for looking runs up, answering departures at Frankfurt Süd and FLX 1236's trip.
async fn runs(fake: &Arc<Runs>, scope: &str) -> Motis {
    async fn stoptimes(State(fake): State<Arc<Runs>>, Query(q): Query<HashMap<String, String>>) -> axum::Json<Value> {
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
    async fn trip(State(fake): State<Arc<Runs>>, Query(q): Query<HashMap<String, String>>) -> axum::Json<Value> {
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
    Motis::new(&format!("{}/{scope}", testkit::serve(router).await), "umstieg-test").unwrap()
}

// Origin: feature — FLX 1236 (Frankfurt Süd → Hamburg, observed only on DB boards) found in Transitous' departures, 221767b; data invented (times hand-made)
#[tokio::test]
async fn lookup_finds_the_train_by_time_and_number_in_its_trip_id() {
    let fake = Arc::new(Runs::default());
    let motis = runs(&fake, "complete-found").await;
    let tt = testkit::flx_1236();
    let leg = motis.whole_run(&tt, TripIdx(0)).await.unwrap().unwrap();
    assert_eq!(leg.trip_id.as_deref(), Some("20261024_eu-flixbus_FLX10-1236-0515"));
    let asked = fake.asked.lock().unwrap();
    assert_eq!(asked[0]["stopId"], "de-DELFI_de:06412:912_G");
    assert_eq!(asked[0]["time"], "2026-10-24T06:56:00Z", "from two minutes before the departure");
}

// Origin: feature — lookup needs a Transitous station and the train there, 221767b; data invented
#[tokio::test]
async fn lookup_needs_a_station_transitous_knows_and_the_train_there() {
    let fake = Arc::new(Runs::default());
    let motis = runs(&fake, "complete-missing").await;
    // No Transitous id at the only station the train departs from.
    let mut tt = testkit::flx_1236();
    tt.stations[0].idents.retain(|i| i.source != SOURCE);
    assert!(motis.whole_run(&tt, TripIdx(0)).await.unwrap().is_none());
    assert_eq!(fake.stoptimes.load(Ordering::SeqCst), 0, "nothing asked");
    // Known there, but Transitous has no such train at that time.
    let mut b = testkit::Builder::new();
    b.trip("FLX 1236", &[("Frankfurt Süd", "", "07:30"), ("Hamburg Hbf", "13:21", "")]);
    let mut tt = b.build("Frankfurt Süd", "Hamburg Hbf");
    tt.stations[0].idents.push(testkit::transitous_id("x"));
    assert!(motis.whole_run(&tt, TripIdx(0)).await.unwrap().is_none());
    assert!(fake.trips.lock().unwrap().is_empty(), "no trip asked for");
}

// Origin: feature — found stops fill the gap between known calls, 221767b (renamed 30421c0, PR #144); data invented (FLX 1236 shape, times hand-made)
#[tokio::test]
async fn found_stops_fill_the_gap() {
    let fake = Arc::new(Runs::default());
    let motis = runs(&fake, "complete-fill").await;
    let mut tt = testkit::flx_1236();
    let leg = motis.whole_run(&tt, TripIdx(0)).await.unwrap().unwrap();
    let moved = add_stops(&mut tt, TripIdx(0), &leg).unwrap();
    let names: Vec<&str> = tt.trips[0].calls.iter().map(|c| tt.stations[c.station.0].name.as_str()).collect();
    // Only between the known calls; Stuttgart is before Frankfurt Süd.
    assert_eq!(names, ["Frankfurt Süd", "Fulda (FlixTrain)", "Berlin Hbf (FlixTrain)", "Hamburg Hbf"]);
    assert_eq!(moved, [CallIdx(0), CallIdx(3)]);
}
