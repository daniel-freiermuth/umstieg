use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde_json::json;

use super::*;
use crate::testkit::{self, Fault, TV_DATE, TvRun, TvWorld, at, serve_faulty, tv_run, tv_stations};

fn announcement(ident: &str, sig: &str, activity: &str, hhmm: &str) -> serde_json::Value {
    json!({
        "AdvertisedTrainIdent": ident, "ScheduledDepartureDateTime": TV_DATE,
        "LocationSignature": sig, "ActivityType": activity,
        "AdvertisedTimeAtLocation": at(hhmm).to_string(),
        "ProductInformation": [{ "Description": "Öresundståg" }],
        "TypeOfTraffic": [{ "Description": "Tåg" }],
    })
}

fn answer_of(announcements: &[serde_json::Value]) -> String {
    json!({ "RESPONSE": { "RESULT": [{ "TrainAnnouncement": announcements }] } }).to_string()
}

fn runs_of(announcements: &[serde_json::Value]) -> Vec<Run> {
    group_runs(parse_announcements(&answer_of(announcements)).unwrap())
}

/// Stops as (signature, arrival, departure) in "HH:MM" ("" none).
fn stops(run: &Run) -> Vec<(String, String, String)> {
    let hhmm = |m: Option<Moment>| m.map(|m| m.planned.strftime("%H:%M").to_string()).unwrap_or_default();
    run.stops.iter().map(|s| (s.signature.clone(), hhmm(s.arrival), hhmm(s.departure))).collect()
}

fn triple(sig: &str, arr: &str, dep: &str) -> (String, String, String) {
    (sig.to_owned(), arr.to_owned(), dep.to_owned())
}

// ---- answers

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[test]
fn announcements_become_runs_with_one_stop_per_call() {
    // As the API lists them: by time, a departure sometimes before the
    // arrival at the same time (Lme), another train in between.
    let runs = runs_of(&[
        announcement("319", "G", "Avgang", "06:04"),
        announcement("319", "Lme", "Avgang", "07:28"),
        announcement("319", "Lme", "Ankomst", "07:28"),
        announcement("1036", "Hie", "Avgang", "09:18"),
        announcement("319", "Av", "Ankomst", "08:34"),
        announcement("319", "Av", "Avgang", "08:36"),
        announcement("319", "Kac", "Ankomst", "10:02"),
    ]);
    assert_eq!(runs.len(), 2);
    let ident = |r: &Run| r.key.ident.clone();
    let sj = runs.iter().find(|r| ident(r) == "319").unwrap();
    assert_eq!(
        stops(sj),
        [
            triple("G", "", "06:04"),
            triple("Lme", "07:28", "07:28"),
            triple("Av", "08:34", "08:36"),
            triple("Kac", "10:02", "")
        ]
    );
    assert_eq!(sj.key.date, TV_DATE);
    assert_eq!(stops(runs.iter().find(|r| ident(r) == "1036").unwrap()), [triple("Hie", "", "09:18")]);
}

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[test]
fn a_train_calling_twice_at_a_station_has_two_stops_there() {
    // A loop: Kristianstad, Hässleholm, back to Kristianstad.
    let runs = runs_of(&[
        announcement("9", "Cr", "Avgang", "08:00"),
        announcement("9", "Hm", "Ankomst", "08:20"),
        announcement("9", "Hm", "Avgang", "08:25"),
        announcement("9", "Cr", "Ankomst", "08:45"),
        announcement("9", "Cr", "Avgang", "08:50"),
    ]);
    assert_eq!(
        stops(&runs[0]),
        [triple("Cr", "", "08:00"), triple("Hm", "08:20", "08:25"), triple("Cr", "08:45", "08:50")]
    );
}

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[test]
fn only_a_departure_completes_a_stop() {
    // Odd but possible: two arrivals or two departures in a row at one station.
    let runs = runs_of(&[
        announcement("9", "A", "Avgang", "08:00"),
        announcement("9", "A", "Avgang", "08:05"),
        announcement("9", "B", "Ankomst", "08:30"),
        announcement("9", "B", "Ankomst", "08:35"),
        announcement("9", "B", "Avgang", "08:40"),
    ]);
    assert_eq!(
        stops(&runs[0]),
        [triple("A", "", "08:00"), triple("A", "", "08:05"), triple("B", "08:30", ""), triple("B", "08:35", "08:40")]
    );
}

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[test]
fn live_times_cancellations_and_deletions() {
    let mut late = announcement("1", "A", "Avgang", "08:00");
    late["EstimatedTimeAtLocation"] = json!(at("08:04").to_string());
    let mut passed = announcement("1", "B", "Ankomst", "09:00");
    passed["EstimatedTimeAtLocation"] = json!(at("09:04").to_string());
    passed["TimeAtLocation"] = json!(at("09:06").to_string());
    let mut cancelled = announcement("1", "B", "Avgang", "09:02");
    cancelled["Canceled"] = json!(true);
    let mut deleted = announcement("1", "C", "Ankomst", "10:00");
    deleted["Deleted"] = json!(true);
    let runs = runs_of(&[late, passed, cancelled, deleted]);
    let run = &runs[0];
    let a = run.stops[0].departure.unwrap();
    assert_eq!((a.live, a.cancelled), (Some(at("08:04")), false));
    let b = &run.stops[1];
    assert_eq!(b.arrival.unwrap().live, Some(at("09:06")), "the actual time wins over the forecast");
    assert_eq!((b.departure.unwrap().live, b.departure.unwrap().cancelled), (None, true));
    assert_eq!(run.stops.len(), 2, "deleted announcements don't count");
}

// Origin: review — a deleted first announcement made a published day unpublished (hunter on PR #160, the commit of the publication check); data invented: Trafikverket answering the publication question with one announcement, deleted, or none. Point: any announcement, a deleted one too, shows the day is loaded.
#[tokio::test]
async fn a_day_is_published_whatever_its_first_announcement() {
    let mut deleted = announcement("1", "A", "Avgang", "08:00");
    deleted["Deleted"] = json!(true);
    let day = jiff::civil::date(2026, 10, 24);
    for (answer, published) in [(answer_of(&[deleted]), true), (answer_of(&[]), false)] {
        let url = testkit::serve(axum::Router::new().fallback(move || async move { answer })).await;
        let tv = Trafikverket::new(&url, "key", "umstieg-test").unwrap();
        assert_eq!(tv.published(day).await.unwrap(), published);
    }
}

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[test]
fn products_give_label_number_and_class_and_buses_are_dropped() {
    let with = |ident: &str, product: Option<&str>, traffic: &str| {
        let mut a = announcement(ident, "A", "Avgang", "08:00");
        a["ProductInformation"] = product.map_or(json!([]), |p| json!([{ "Description": p }]));
        a["TypeOfTraffic"] = json!([{ "Description": traffic }]);
        a
    };
    let runs = runs_of(&[
        with("319", Some("SJ Regional"), "Tåg"),
        with("481", Some("SJ Snabbtåg"), "Tåg"),
        with("1036", Some("Öresundståg"), "Tåg"),
        with("2412", Some("SL Pendeltåg"), "Pendeltåg"),
        with("73724", Some("Västtågen"), "Buss"),
        with("8X", None, "Tåg"),
    ]);
    let mut got: Vec<(String, Option<u32>, ProductClass)> =
        runs.iter().map(|r| (r.label(), r.number(), r.class)).collect();
    got.sort();
    assert_eq!(
        got,
        [
            ("8X".to_owned(), None, ProductClass::Regional),
            ("SJ Regional 319".to_owned(), Some(319), ProductClass::LongDistance),
            ("SJ Snabbtåg 481".to_owned(), Some(481), ProductClass::LongDistance),
            ("SL Pendeltåg 2412".to_owned(), Some(2412), ProductClass::SBahn),
            ("Öresundståg 1036".to_owned(), Some(1036), ProductClass::Regional),
        ]
    );
}

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[test]
fn api_errors_fail_with_their_message() {
    let error = r#"{"RESPONSE":{"RESULT":[{"ERROR":{"SOURCE":"Security","MESSAGE":"Invalid authentication"}}]}}"#;
    let e = parse_announcements(error).unwrap_err().to_string();
    assert!(e.contains("Invalid authentication"), "{e}");
    assert!(parse_announcements(r#"{"RESPONSE":{"RESULT":[]}}"#).is_err());
    assert!(parse_announcements("not json").is_err());
}

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[test]
fn station_positions_from_wkt_points() {
    let cases = [
        ("POINT (14.866 56.177)", Some((56.177, 14.866))),
        ("  POINT(11.97 57.71)  ", Some((57.71, 11.97))),
        ("POINT (14.866)", None),
        ("POINT (1 2 3)", None),
        ("POINT (a b)", None),
        ("LINESTRING (1 2, 3 4)", None),
        ("", None),
    ];
    for (wkt, expected) in cases {
        assert_eq!(point(wkt), expected, "{wkt:?}");
    }
}

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[test]
fn attribute_values_are_escaped() {
    assert_eq!(attribute(r#"a"b<c>&d"#), "a&quot;b&lt;c&gt;&amp;d");
    assert_eq!(attribute("Väc"), "Väc");
}

// ---- client

fn world() -> Arc<TvWorld> {
    let run = |ident, product, traffic, stops| TvRun { ident, product, traffic, stops };
    TvWorld::new(
        vec![("G", "Göteborg C", "SE", 57.709, 11.974), ("Dk.kh", "Köpenhamn H", "DK", 55.672, 12.565)],
        vec![
            run("319", "SJ Regional", "Tåg", vec![("G", "", "06:04"), ("Av", "08:34", "08:36"), ("Kac", "10:02", "")]),
            run("1047", "Öresundståg", "Tåg", vec![("G", "", "06:55+3"), ("Lu", "09:36", "09:38")]),
            run("3027", "Västtågen", "Pendeltåg", vec![("G", "", "07:45"), ("Kb", "08:10", "")]),
            run("73724", "Västtågen", "Buss", vec![("G", "", "06:30"), ("X", "07:00", "")]),
            run("1", "Öresundståg", "Tåg", vec![("Lu", "", "06:30"), ("G", "09:00", "")]),
        ],
    )
}

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[tokio::test]
async fn boards_list_each_train_once_without_buses_in_the_asked_span() {
    let world = world();
    let tv = Trafikverket::new(&testkit::serve_trafikverket(&world).await, "key", "umstieg-test").unwrap();
    let seen = tv.board("G", at("06:00"), at("07:45")).await.unwrap();
    let got: Vec<(&str, Timestamp, ProductClass)> =
        seen.iter().map(|s| (s.run.ident.as_str(), s.planned, s.class)).collect();
    // 3027 leaves at 07:45, the end of the span; train 1 arrives at 09:00.
    assert_eq!(got, [("1047", at("06:55"), ProductClass::Regional), ("319", at("06:04"), ProductClass::LongDistance)]);
    assert_eq!(world.log(), ["board G"]);
    assert_eq!(tv.request_count(), 1);
}

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[tokio::test]
async fn runs_come_whole_in_batches() {
    let world = world();
    let tv = Trafikverket::new(&testkit::serve_trafikverket(&world).await, "key", "umstieg-test").unwrap();
    let key = |ident: &str| RunKey { ident: ident.to_owned(), date: TV_DATE.to_owned() };
    // Two real runs among unknown ones, more than fit into one request.
    let mut keys: Vec<RunKey> = (0..RUNS_PER_REQUEST).map(|n| key(&format!("9{n:04}"))).collect();
    keys.extend([key("319"), key("1047")]);
    let runs = tv.runs(&keys).await.unwrap();
    let mut got: Vec<(String, usize)> = runs.iter().map(|r| (r.key.ident.clone(), r.stops.len())).collect();
    got.sort();
    assert_eq!(got, [("1047".to_owned(), 2), ("319".to_owned(), 3)]);
    assert_eq!(tv.request_count(), 2);
    let late = runs.iter().find(|r| r.key.ident == "1047").unwrap().stops[0].departure.unwrap();
    assert_eq!((late.planned, late.live), (at("06:55"), Some(at("06:58"))));
    assert_eq!(tv.runs(&[]).await.unwrap(), Vec::<Run>::new());
    assert_eq!(tv.request_count(), 2, "nothing asked for, no request");
}

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[tokio::test]
async fn stations_are_fetched_once_and_cached_on_disk() {
    let world = world();
    let url = testkit::serve_trafikverket(&world).await;
    let tv = Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let list = tv.stations().await.unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(
        list[0],
        Station {
            signature: "G".to_owned(),
            name: "Göteborg C".to_owned(),
            country: "SE".to_owned(),
            position: Some((57.709, 11.974)),
        }
    );
    tv.stations().await.unwrap();
    // A new client (the next search) reads the cache.
    let next = Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    assert_eq!(next.stations().await.unwrap().len(), 2);
    assert_eq!(world.log(), ["stations"]);
}

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[tokio::test]
async fn a_wrong_key_fails() {
    let world = world();
    let tv = Trafikverket::new(&testkit::serve_trafikverket(&world).await, "wrong", "umstieg-test").unwrap();
    let e = tv.board("G", at("06:00"), at("08:00")).await.unwrap_err().to_string();
    assert!(e.contains("Invalid authentication"), "{e}");
}

// Origin: bug — station cache keyed per endpoint, errors never cached, a4fe2b0 (PR #37, Flourish finding 6266); data invented
#[tokio::test]
async fn an_error_answer_for_stations_is_not_cached() {
    let world = world();
    let url = testkit::serve_trafikverket(&world).await;
    let wrong = Trafikverket::new(&url, "wrong", "umstieg-test").unwrap();
    let e = wrong.stations().await.unwrap_err().to_string();
    assert!(e.contains("Invalid authentication"), "{e}");
    // With the key fixed, the next search asks again instead of reading the error.
    let fixed = Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    assert_eq!(fixed.stations().await.unwrap().len(), 2);
}

// Origin: bug — station cache keyed per endpoint, errors never cached, a4fe2b0 (PR #37, Flourish finding 6266); data invented
#[tokio::test]
async fn each_endpoint_has_its_own_cached_stations() {
    let world = world();
    let first = Trafikverket::new(&testkit::serve_trafikverket(&world).await, "key", "umstieg-test").unwrap();
    first.stations().await.unwrap();
    let other = Trafikverket::new(&testkit::serve_trafikverket(&world).await, "key", "umstieg-test").unwrap();
    other.stations().await.unwrap();
    assert_eq!(world.log(), ["stations", "stations"]);
}

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[tokio::test]
async fn dropped_connections_are_retried_then_given_up() {
    let body = r#"{"RESPONSE":{"RESULT":[{"TrainAnnouncement":[]}]}}"#;
    let (url, accepted) = serve_faulty(Fault::Drop, 2, "200 OK", body).await;
    let tv = Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    assert_eq!(tv.board("G", at("06:00"), at("08:00")).await.unwrap(), Vec::<Seen>::new());
    assert_eq!(accepted.load(Ordering::SeqCst), 3);

    let (url, _) = serve_faulty(Fault::Drop, 5, "200 OK", body).await;
    let tv = Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    assert!(tv.board("G", at("06:00"), at("08:00")).await.is_err());
    assert_eq!(tv.request_count(), MAX_ATTEMPTS as usize);
}

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[tokio::test]
async fn busy_servers_are_retried() {
    use axum::http::StatusCode;
    let answers = Arc::new(AtomicUsize::new(0));
    let count = answers.clone();
    let router = axum::Router::new().fallback(move || {
        let n = count.fetch_add(1, Ordering::SeqCst);
        async move {
            let empty = r#"{"RESPONSE":{"RESULT":[{"TrainAnnouncement":[]}]}}"#.to_owned();
            match n {
                0 => (StatusCode::SERVICE_UNAVAILABLE, String::new()),
                1 => (StatusCode::TOO_MANY_REQUESTS, String::new()),
                _ => (StatusCode::OK, empty),
            }
        }
    });
    let tv = Trafikverket::new(&testkit::serve(router).await, "key", "umstieg-test").unwrap();
    assert_eq!(tv.board("G", at("06:00"), at("08:00")).await.unwrap(), Vec::<Seen>::new());
    assert_eq!(answers.load(Ordering::SeqCst), 3);
}

// Origin: feature — Trafikverket source, 8148ecc; data invented
#[tokio::test]
async fn http_errors_fail_with_their_status() {
    let (url, _) = serve_faulty(Fault::Drop, 0, "400 Bad Request", "bad query").await;
    let tv = Trafikverket::new(&url, "key", "umstieg-test").unwrap();
    let e = tv.board("G", at("06:00"), at("08:00")).await.unwrap_err().to_string();
    assert!(e.contains("400") && e.contains("bad query"), "{e}");
}

// ---- stations and change points

/// Stand-in Göteborg C (position as on the map, roughly).
const GOTEBORG: (f64, f64) = (57.709, 11.974);

/// `p` moved `m` metres north.
fn north(p: (f64, f64), m: f64) -> (f64, f64) {
    (p.0 + m / 111_194.93, p.1)
}

// Origin: feature — Trafikverket stations match by position, then by name nearby, in Sweden only, 8148ecc (direct commit, no PR); data invented,
// except Husum and Landskrona: Trafikverket's Husum (Hum) and Transitous's Husum in Nordfriesland (de-DELFI_de:01054:44660), as both gave them
// 21 Dec 2026, when a search Husum → Mannheim Hbf took Hum's board for Husum and found no connection; Trafikverket's Landskrona (Lkö,
// testdata/trafikverket/stations_west_sweden.json) and Transitous's Landskrona St. (testdata/motis/plan_goteborg_malmo_20261221.json), 2.1 km apart.
// DB's Husum is 8000181 (DB, 21 Dec 2026); the Swedish 7400003 is made up, to show a 74 number keeps the name match.
#[test]
fn trafikverket_stations_match_by_position_then_by_name_nearby_in_sweden_only() {
    let st = |sig: &str, name: &str, country: &str, position| Station {
        signature: sig.to_owned(),
        name: name.to_owned(),
        country: country.to_owned(),
        position: Some(position),
    };
    let list = [
        st("G", "Göteborg C", "SE", GOTEBORG),
        st("Gsv", "Göteborg Sävenäs", "SE", north(GOTEBORG, 500.0)),
        st("Dk.kh", "Köpenhamn H", "DK", (55.672, 12.565)),
        st("Hum", "Husum", "SE", (63.344_363_899_121_824, 19.156_712_100_629_67)),
        st("Lkö", "Landskrona", "SE", (55.879_090_391_773_325, 12.857_361_709_696_729)),
    ];
    let sig = |position, name| station(&list, &Spot { position, ..Spot::named(name) }).map(|s| s.signature.as_str());
    assert_eq!(sig(Some(north(GOTEBORG, 100.0)), "Göteborg Centralstation"), Some("G"), "the nearest");
    assert_eq!(sig(Some(north(GOTEBORG, 400.0)), "x"), Some("Gsv"));
    assert_eq!(sig(Some(north(GOTEBORG, 1200.0)), "x"), None, "600 m at most");
    assert_eq!(sig(Some(north(GOTEBORG, 1200.0)), "Göteborg C"), Some("G"), "else by name");
    assert_eq!(sig(Some((55.867_397, 12.831_25)), "Landskrona St."), Some("Lkö"), "by name 2.1 km off");
    assert_eq!(sig(Some(north(GOTEBORG, 5100.0)), "Göteborg C"), None, "but not farther than 5 km");
    assert_eq!(sig(Some((54.472_084, 9.055_953)), "Husum"), None, "Husum in Germany");
    assert_eq!(sig(None, "Göteborg C"), Some("G"), "by name anywhere without a position");
    // A bus stop asked for as an end is no station near it (hunter on 36b9bd0).
    let trainless = |name| {
        let place = Spot { position: Some(north(GOTEBORG, 100.0)), rail: false, ..Spot::named(name) };
        station(&list, &place).map(|s| s.signature.as_str())
    };
    assert_eq!(trainless("Hållplats"), None, "not by position where no train is known to stop");
    assert_eq!(trainless("Göteborg Centralstation"), Some("G"), "but by name");
    // Review of PR #194: DB's route names Husum, which Transitous lacks a stop for.
    let db = |id: &str| Ident { source: crate::db::SOURCE, id: id.to_owned(), name: None };
    let numbered =
        |id| station(&list, &Spot { idents: &[db(id)], ..Spot::named("Husum") }).map(|s| s.signature.as_str());
    assert_eq!(numbered("8000181"), None, "DB's Husum in Germany, wherever it is");
    assert_eq!(numbered("7400003"), Some("Hum"), "a Swedish number says nothing against it");
    assert_eq!(sig(Some((55.672, 12.565)), "Köpenhamn H"), None, "Danish stations list only Swedish trains");
}

// Origin: feature — junctions are stations runs reach from three directions, 8148ecc (direct commit, no PR); data invented
#[test]
fn junctions_are_stations_runs_reach_from_three_directions() {
    // A star around J: north N, east E, south S, west W; T a through station
    // on the north–south line; F far off the line between O and D. The runs'
    // ends are boarded already: only junctions are left to find.
    let stations = tv_stations(&[
        ("J", (56.5, 15.0)),
        ("N", (56.8, 15.0)),
        ("NN", (56.9, 15.02)),
        ("E", (56.5, 15.5)),
        ("S", (56.2, 15.0)),
        ("W", (56.5, 14.5)),
        ("T", (56.65, 15.0)),
        ("F", (56.5, 19.0)),
        ("FE", (56.5, 19.5)),
        ("FN", (56.8, 19.0)),
        ("FS", (56.2, 19.0)),
    ]);
    let by_sig = stations.iter().map(|s| (s.signature.as_str(), s)).collect();
    let line = Some(((57.5, 15.0), (55.5, 15.0)));
    let ends = HashSet::from(["N", "NN", "E", "S", "W", "FE", "FN", "FS"]);
    let found = |runs: &[Run], boarded: &HashSet<&str>| {
        let mut sigs: Vec<String> = change_points(runs, &by_sig, line, boarded).into_keys().collect();
        sigs.sort();
        sigs
    };
    // North–south through T, plus an express skipping T: two directions at T.
    let line_runs = [
        tv_run("1", ProductClass::Regional, &["N", "T", "J", "S"]),
        tv_run("2", ProductClass::LongDistance, &["NN", "J", "S"]),
    ];
    assert_eq!(found(&line_runs, &ends), Vec::<String>::new(), "J and T: north and south only");
    let star = [
        tv_run("1", ProductClass::Regional, &["N", "T", "J", "S"]),
        tv_run("3", ProductClass::Regional, &["W", "J", "E"]),
    ];
    assert_eq!(found(&star, &ends), ["J"]);
    let commuter = [
        tv_run("1", ProductClass::Regional, &["N", "T", "J", "S"]),
        tv_run("3", ProductClass::SBahn, &["W", "J", "E"]),
    ];
    assert_eq!(found(&commuter, &ends), Vec::<String>::new(), "commuter trains don't count");
    let mut boarded = ends.clone();
    boarded.insert("J");
    assert_eq!(found(&star, &boarded), Vec::<String>::new(), "J's board is fetched already");
    let far =
        [tv_run("4", ProductClass::Regional, &["FN", "F", "FS"]), tv_run("5", ProductClass::Regional, &["F", "FE"])];
    assert_eq!(found(&far, &ends), Vec::<String>::new(), "F is far off the line");

    // The span: from the first run there to two hours after the last.
    let spans = change_points(&star, &by_sig, line, &ends);
    assert_eq!(spans["J"], (at("08:10"), at("10:20")));
}

// Origin: feature — termini of Trafikverket runs get boards after the junctions (from SJ's 06:04 Göteborg → Karlshamn via Emmaboda/Krösatåg, seen in a search), 8b6c23f (direct commit, no PR); data invented
#[test]
fn termini_nearest_the_destination_come_after_the_junctions() {
    // From O in the north to D in the south; runs end at stations along the way.
    let stations = tv_stations(&[
        ("O", (57.5, 15.0)),
        ("T1", (57.3, 15.0)),
        ("T2", (57.1, 15.0)),
        ("T3", (56.9, 15.0)),
        ("T4", (56.7, 15.0)),
        ("T5", (56.5, 15.0)),
        ("T6", (56.3, 15.0)),
        ("T7", (56.1, 15.0)),
        ("Far", (56.5, 19.0)),
        ("J", (56.0, 15.0)),
        ("JW", (56.0, 14.5)),
        ("JE", (56.0, 15.5)),
        ("JS", (55.8, 15.0)),
    ]);
    let by_sig = stations.iter().map(|s| (s.signature.as_str(), s)).collect();
    let line = Some(((57.5, 15.0), (55.5, 15.0)));
    let boarded = HashSet::from(["O"]);
    let mut runs: Vec<Run> = ["T1", "T2", "T3", "T4", "T5", "T6", "T7", "Far"]
        .iter()
        .map(|t| tv_run(t, ProductClass::Regional, &["O", t]))
        .collect();
    runs.push(tv_run("S", ProductClass::SBahn, &["O", "JS"]));
    // J: three directions (west, east, north), and an end too; as a junction
    // it takes none of the termini's places.
    runs.push(tv_run("j1", ProductClass::Regional, &["JW", "J", "JE"]));
    runs.push(tv_run("j2", ProductClass::Regional, &["T7", "J"]));
    let mut found: Vec<String> = change_points(&runs, &by_sig, line, &boarded).into_keys().collect();
    found.sort();
    // J; then six termini, nearest D first: JE, JW, T7, T6, T5, T4. Not Far
    // (off the line), not JS (only a commuter train ends there), not T1–T3.
    assert_eq!(found, ["J", "JE", "JW", "T4", "T5", "T6", "T7"]);
}

// Origin: feature — bearings and angles, 8148ecc (direct commit, no PR); data invented
#[test]
fn bearings_and_angles() {
    let o = (56.0, 15.0);
    let close = |a: f64, b: f64| (a - b).abs() < 0.5;
    assert!(close(bearing(o, (57.0, 15.0)), 0.0));
    assert!(close(bearing(o, (56.0, 16.0)), 89.6));
    assert!(close(bearing(o, (55.0, 15.0)), 180.0));
    assert!(close(bearing(o, (56.0, 14.0)), 270.4));
    assert!(close(bearing(o, (57.0, 16.0)), 28.5), "a degree of longitude is shorter up north");
    assert!(close(bearing(o, (55.0, 14.0)), 209.9));
    assert!(close(bearing(o, (57.0, 16.0)), 28.5), "a degree of longitude is shorter up north");
    assert!(close(bearing(o, (55.0, 14.0)), 209.9));
    assert_eq!(angle_between(10.0, 350.0), 20.0);
    assert_eq!(angle_between(350.0, 10.0), 20.0);
    assert_eq!(angle_between(90.0, 270.0), 180.0);
    assert_eq!(angle_between(45.0, 45.0), 0.0);
}

// Origin: feature — Trafikverket's horizon is decided per board since Trafikverket is a board source (it used to be one question for all of Sweden's boards: any past the horizon made all of Sweden Transitous's); data invented: `world`'s SJ Regional 319 at Göteborg C, Trafikverket's horizon put at 24 Oct. Point: a board within the horizon comes with its trains' runs and covers its hours; one past it is not published (for Transitous's departures to stand in), and asks for no board.
#[tokio::test]
async fn a_board_within_the_horizon_comes_with_its_runs_one_past_it_is_not_published() {
    let world = TvWorld::published_until(
        vec![("G", "Göteborg C", "SE", 57.709, 11.974), ("Av", "Alvesta", "SE", 56.899, 14.556)],
        vec![TvRun {
            ident: "319",
            product: "SJ Regional",
            traffic: "Tåg",
            stops: vec![("G", "", "06:04"), ("Av", "08:34", "")],
        }],
        Some("2026-10-24"),
    );
    let tv = Trafikverket::new(&testkit::serve_trafikverket(&world).await, "key", "umstieg-test").unwrap();
    let boarding = Boarding::new(&tv, Sketch::default());
    let station = timetable::Station {
        name: "Göteborg C".to_owned(),
        idents: vec![Ident { source: SOURCE, id: "G".to_owned(), name: Some("Göteborg C".to_owned()) }],
        dhid_eva: None,
        position: None,
        stops: Vec::new(),
    };
    let seen = |_: Timestamp, _: &[crate::board::Visit]| {};
    let today = [at("06:00")];
    let ask = Ask { station: &station, id: "G", hours: &today, seen: &seen, discovered: false };
    let board = boarding.board(&ask).await.unwrap();
    let labels: Vec<&str> = board.runs.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(labels, ["SJ Regional 319"]);
    assert!(board.coverage.covers(at("06:30"), ProductClass::Regional));

    let tomorrow = [at("30:00")];
    let ask = Ask { station: &station, id: "G", hours: &tomorrow, seen: &seen, discovered: false };
    assert!(matches!(boarding.board(&ask).await, Err(Unboarded::Unpublished)));
    let log = world.log();
    assert_eq!(log, ["stations", "published 2026-10-24", "board G", "runs 319", "published 2026-10-25"]);
}
