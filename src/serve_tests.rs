use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{Request, StatusCode, header};
use axum::routing::get;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::{ADVANCED, App, FieldKind, Form, Job, JobOutcome, KEEP_JOBS, NOT_IN_FORM, admit, fields, parse, router};
use crate::search::Endpoints;
use crate::sync::lock;
use crate::testkit::{self, embedded_json};

fn params(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|&(k, v)| (k.to_owned(), v.to_owned())).collect()
}

fn plotted(html: &str) -> JobOutcome {
    JobOutcome::Plot(html.to_owned())
}

fn job(result: Option<JobOutcome>) -> Job {
    Job {
        query: String::new(),
        key: String::new(),
        started: Instant::now(),
        log: Vec::new(),
        now: None,
        result,
        sketch: Vec::new(),
    }
}

// Origin: feature — form fields are the search options minus text-only ones, aac781a (exhaustive tests, no PR); data invented
#[test]
fn form_fields_are_the_search_options_minus_text_only_ones() {
    let fields = fields();
    let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "from",
            "to",
            "at",
            "arrive_by",
            "time_zone",
            "extra_hours",
            "min_transfer",
            "missed_by",
            "via",
            "hubs",
            "no_db",
            "no_trafikverket",
            "all_stops",
            "planned"
        ]
    );
    let field = |name: &str| fields.iter().find(|f| f.name == name).unwrap();
    let cases = [
        ("from", FieldKind::Station, ""),
        ("to", FieldKind::Station, ""),
        ("via", FieldKind::Stations, ""),
        ("at", FieldKind::Time, ""),
        ("time_zone", FieldKind::Zone, ""),
        ("arrive_by", FieldKind::Flag, ""),
        ("extra_hours", FieldKind::Number, "3"),
        ("hubs", FieldKind::Number, "6"),
        ("no_db", FieldKind::Flag, ""),
    ];
    for (name, kind, default) in cases {
        assert_eq!((field(name).kind, field(name).default.as_str()), (kind, default), "{name}");
    }
    // Switches are checkboxes, not true/false choices.
    assert!(fields.iter().all(|f| f.choices.is_empty()), "no option with choices is left in the form");
    assert!(field("extra_hours").help.contains("earliest possible arrival"));
    let advanced: BTreeSet<&str> = fields.iter().filter(|f| f.advanced).map(|f| f.name.as_str()).collect();
    assert_eq!(advanced, BTreeSet::from(ADVANCED));
}

// Origin: mutant — kills surviving mutants of `fields_of` (field kinds) (afbfda2, no PR); data invented
#[test]
fn options_with_choices_or_free_text_get_their_own_kinds() {
    use clap::Arg;
    let command = clap::Command::new("t")
        .arg(Arg::new("sort").long("sort").value_parser(["fastest", "fewest"]).default_value("fastest"))
        .arg(Arg::new("name").long("name").default_value("Fulda"))
        .arg(Arg::new("label").long("label"))
        .arg(Arg::new("count").long("count").default_value("3"));
    let fields = super::fields_of(&command);
    let kinds: Vec<(&str, FieldKind, &str)> =
        fields.iter().map(|f| (f.name.as_str(), f.kind, f.default.as_str())).collect();
    assert_eq!(
        kinds,
        [
            ("sort", FieldKind::Choice, "fastest"),
            ("name", FieldKind::Text, "Fulda"),
            ("label", FieldKind::Text, ""),
            ("count", FieldKind::Number, "3")
        ]
    );
    assert_eq!(fields[0].choices, ["fastest", "fewest"]);
    assert!(fields[1..].iter().all(|f| f.choices.is_empty()));
}

// Origin: feature — excluded/advanced lists name real options, aac781a (exhaustive tests, no PR); data invented
#[test]
fn excluded_and_advanced_names_still_name_options() {
    // A renamed option would silently drop out of these lists (and into the form).
    use clap::CommandFactory;
    let command = Form::command();
    let ids: BTreeSet<&str> = command.get_arguments().map(|a| a.get_id().as_str()).collect();
    // `help` and `version` are clap's own.
    for name in NOT_IN_FORM.iter().chain(&ADVANCED).filter(|n| !["help", "version"].contains(n)) {
        assert!(ids.contains(name), "{name} is no option");
    }
}

// Origin: feature — parse builds the search from form values, aac781a (exhaustive tests, no PR); data invented
#[test]
fn parse_builds_the_search_from_form_values() {
    let args = parse(&params(&[
        ("from", " Mannheim Hbf "),
        ("to", "København H"),
        ("via", "Hamburg Hbf; Fulda ;; "),
        ("at", "2026-10-24T06:30"),
        ("arrive_by", "on"),
        ("extra_hours", "1.5"),
        ("all_stops", ""), // empty: unchecked
        ("hubs", " "),     // blank: the default
    ]))
    .unwrap();
    assert_eq!((args.from.as_str(), args.to.as_str()), ("Mannheim Hbf", "København H"));
    assert_eq!(args.via, ["Hamburg Hbf", "Fulda"]);
    assert_eq!(args.at.as_deref(), Some("2026-10-24T06:30"));
    assert_eq!(args.extra_hours, 1.5);
    assert!(args.arrive_by && !args.all_stops && !args.planned);
    assert_eq!((args.hubs, args.missed_by, args.min_transfer), (6, 5, 5));
}

// Origin: feature — picked stations searched by Transitous id, 8c732f6 (no PR); data invented
#[test]
fn picked_stations_carry_their_transitous_ids() {
    let args = parse(&params(&[
        ("from", "Mannheim Hbf"),
        ("from_id", "de-DELFI_de:08222:2417_G"),
        ("to", "København H"),
        ("via", "Hamburg Hbf;Fulda"),
        ("via_id", "hh; fd ;"),
    ]))
    .unwrap();
    assert_eq!((args.from_id.as_deref(), args.to_id.as_deref()), (Some("de-DELFI_de:08222:2417_G"), None));
    assert_eq!(args.via_id, ["hh", "fd"]);
    // Ids look like nothing else in the form, and don't become fields.
    let names: Vec<String> = fields().into_iter().map(|f| f.name).collect();
    assert!(!names.iter().any(|n| n.ends_with("_id")), "{names:?}");
}

// Origin: feature — form values taken literally, not as options, aac781a (exhaustive tests, no PR); data invented
#[test]
fn parse_takes_values_literally_even_if_they_look_like_options() {
    let args =
        parse(&params(&[("from", "-Nord"), ("to", "--arrive-by"), ("via", "--all;-x"), ("at", "--planned")])).unwrap();
    assert_eq!((args.from.as_str(), args.to.as_str()), ("-Nord", "--arrive-by"));
    assert_eq!(args.via, ["--all", "-x"]);
    assert_eq!(args.at.as_deref(), Some("--planned"));
    assert!(!args.arrive_by && !args.planned);
}

// Origin: feature — options the form doesn't offer are ignored, aac781a (exhaustive tests, no PR); data invented
#[test]
fn parse_ignores_options_the_form_does_not_offer() {
    let args = parse(&params(&[
        ("from", "A"),
        ("to", "B"),
        ("html", "/tmp/plot.html"),
        ("api", "http://evil.example"),
        ("contact", "x"),
        ("help", "on"),
        ("bogus", "1"),
    ]))
    .unwrap();
    assert_eq!((args.from.as_str(), args.to.as_str()), ("A", "B"));
}

// Origin: bug — form errors named the command-line option, not the field, 13e5952 (PR #145); data invented
#[test]
fn parse_reports_invalid_values_in_one_paragraph_naming_the_field() {
    let cases = [
        ("min_transfer", "abc", "Min transfer"),
        ("missed_by", "-1", "Missed by"),
        ("extra_hours", "lots", "Extra hours"),
    ];
    for (name, value, label) in cases {
        let Err(err) = parse(&params(&[("from", "A"), ("to", "B"), (name, value)])) else { panic!("{name} accepted") };
        assert!(err.contains(&format!("\"{label}\"")) && err.contains(value), "{name}: {err}");
        // The form has no command line: no option names, nor clap's pointers to one.
        assert!(!err.contains("--") && !err.contains('<'), "{name}: {err}");
        assert!(!err.starts_with("error:") && !err.contains("\n\n") && !err.contains("--help"), "{name}: {err:?}");
    }
}

// Origin: feature — finished jobs beyond the limit forgotten oldest first, aac781a (exhaustive tests, no PR); data invented
#[test]
fn admit_forgets_the_oldest_finished_jobs_beyond_the_limit() {
    let mut jobs = HashMap::new();
    let finished = KEEP_JOBS as u64 + 5;
    for id in 1..=finished {
        admit(&mut jobs, id, job(Some(plotted(""))));
    }
    // A long-running search older than all of them is never dropped.
    jobs.insert(0, job(None));
    admit(&mut jobs, finished + 1, job(None));
    let mut ids: Vec<u64> = jobs.keys().copied().collect();
    ids.sort_unstable();
    let mut want = vec![0];
    want.extend(6..=finished + 1);
    assert_eq!(ids, want);

    // At the limit, nothing goes.
    let mut jobs: HashMap<u64, Job> =
        (1..=KEEP_JOBS as u64).map(|id| (id, job(Some(JobOutcome::Failed(String::new()))))).collect();
    admit(&mut jobs, 100, job(None));
    assert_eq!(jobs.len(), KEEP_JOBS + 1);
}

/// A stand-in Transitous: geocode answers from `stops`, counting requests and
/// remembering the texts asked for.
#[derive(Clone, Default)]
struct StandIn {
    asked: Arc<Mutex<Vec<String>>>,
    requests: Arc<AtomicUsize>,
}

async fn stand_in(stops: Value) -> (String, StandIn) {
    let state = StandIn::default();
    let route = get(|State(s): State<StandIn>, Query(q): Query<HashMap<String, String>>| async move {
        s.requests.fetch_add(1, Ordering::SeqCst);
        lock(&s.asked).push(q.get("text").cloned().unwrap_or_default());
        if stops.is_null() {
            return (StatusCode::INTERNAL_SERVER_ERROR, "down".to_owned());
        }
        (StatusCode::OK, stops.to_string())
    });
    let router = axum::Router::new().route("/api/v1/geocode", route).with_state(state.clone());
    (testkit::serve(router).await, state)
}

fn app(api: &str) -> Arc<App> {
    let endpoints = Endpoints {
        efa: String::new(),
        api: api.to_owned(),
        db_api: "http://127.0.0.1:9".to_owned(),
        openboards_api: "http://127.0.0.1:9".to_owned(),
        trafikverket_api: "http://127.0.0.1:9".to_owned(),
        sj: String::new(),
        rejseplanen: String::new(),
        contact: "test".to_owned(),
    };
    Arc::new(App::new(1, endpoints, || Ok(crate::keys::Keys::default()), 1).unwrap())
}

/// `app`, dropping a finished search's unfetched sketch after `kept`.
fn app_keeping_sketch(api: &str, kept: Duration) -> Arc<App> {
    let mut app = Arc::into_inner(app(api)).unwrap();
    app.sketch_kept = kept;
    Arc::new(app)
}

async fn get_page(app: &Arc<App>, uri: &str) -> (StatusCode, HashMap<String, String>, String) {
    let response = router(app.clone()).oneshot(Request::get(uri).body(Body::empty()).unwrap()).await.unwrap();
    let status = response.status();
    let headers = response
        .headers()
        .iter()
        .map(|(k, v)| (k.as_str().to_owned(), v.to_str().unwrap_or_default().to_owned()))
        .collect();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, headers, String::from_utf8(body.to_vec()).unwrap())
}

// Origin: feature — form page embeds fields and given values, aac781a (exhaustive tests, no PR); data invented
#[tokio::test]
async fn form_page_embeds_fields_and_given_values() {
    let app = app("http://127.0.0.1:9");
    let (status, _, html) = get_page(&app, "/?from=Mannheim%20Hbf&extra_hours=1&metric=ratio").await;
    assert_eq!(status, StatusCode::OK);
    let spec = embedded_json(&html, "spec");
    assert_eq!(spec["values"], json!({"from": "Mannheim Hbf", "extra_hours": "1", "metric": "ratio"}));
    assert_eq!(spec["error"], Value::Null);
    let names: Vec<&str> = spec["fields"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(names.len(), fields().len());
    assert!(names.contains(&"from") && !names.contains(&"metric"));
}

// Origin: feature — pages are sent compressed, brotli or gzip as the browser accepts, 19758c7 (PR #153); data invented
#[tokio::test]
async fn pages_come_compressed_when_the_browser_accepts_it() {
    use std::io::Read;
    let app = app("http://127.0.0.1:9");
    let (_, plain_headers, plain) = get_page(&app, "/").await;
    assert_eq!(plain_headers.get("content-encoding"), None);
    let request = Request::get("/").header(header::ACCEPT_ENCODING, "gzip").body(Body::empty()).unwrap();
    let response = router(app.clone()).oneshot(request).await.unwrap();
    assert_eq!(response.headers().get(header::CONTENT_ENCODING).map(|v| v.to_str().unwrap()), Some("gzip"));
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let mut page = String::new();
    flate2::read::GzDecoder::new(&body[..]).read_to_string(&mut page).unwrap();
    assert_eq!(page, plain);
    // The form page is mostly script and the fields' help: a third or less of it is sent.
    assert!(body.len() * 3 < plain.len(), "{} of {} bytes", body.len(), plain.len());
}

// Origin: feature — invalid search shows the form again with the error, aac781a (exhaustive tests, no PR); data invented
#[tokio::test]
async fn invalid_search_shows_the_form_again_with_the_error() {
    let (api, transitous) = stand_in(json!([])).await;
    let app = app(&api);
    let (status, _, html) = get_page(&app, "/search?from=A&to=B&extra_hours=soon").await;
    assert_eq!(status, StatusCode::OK);
    let spec = embedded_json(&html, "spec");
    assert!(spec["error"].as_str().unwrap().contains("\"Extra hours\""), "{}", spec["error"]);
    assert_eq!(spec["values"]["extra_hours"], "soon");
    assert!(lock(&app.jobs).is_empty());
    assert_eq!(transitous.requests.load(Ordering::SeqCst), 0);
}

// Origin: feature — out-of-range values rejected on the form, e51b80d (no-panic refactor, no PR); data invented
#[tokio::test]
async fn out_of_range_values_show_the_form_again_with_the_error() {
    let (api, transitous) = stand_in(json!([])).await;
    let app = app(&api);
    for (name, value, label) in [
        ("missed_by", "99999999999999", "Missed by"),
        ("extra_hours", "1e300", "Extra hours"),
        ("min_transfer", "-1", "Min transfer"),
    ] {
        let (status, _, html) = get_page(&app, &format!("/search?from=A&to=B&{name}={value}")).await;
        assert_eq!(status, StatusCode::OK);
        let spec = embedded_json(&html, "spec");
        let error = spec["error"].as_str().unwrap();
        assert!(error.contains(&format!("\"{label}\"")) && !error.contains("--"), "{error}");
        assert_eq!(spec["values"][name], value);
    }
    assert!(lock(&app.jobs).is_empty());
    assert_eq!(transitous.requests.load(Ordering::SeqCst), 0);
}

/// The status of job `id` once it's done. These jobs fail within a second;
/// giving up after 10 s fails a job that never finishes well within the
/// mutation tests' 20 s timeout.
async fn finished(app: &Arc<App>, id: u64) -> Value {
    let deadline = Instant::now().checked_add(Duration::from_secs(10)).unwrap();
    loop {
        let (code, _, body) = get_page(app, &format!("/job/{id}/status")).await;
        assert_eq!(code, StatusCode::OK);
        let status: Value = serde_json::from_str(&body).unwrap();
        if status["done"] == true {
            return status;
        }
        assert!(Instant::now() < deadline, "search did not finish: {status}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn log(status: &Value) -> Vec<&str> {
    status["log"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect()
}

// Origin: feature — search runs as a job reporting progress and failure, aac781a (exhaustive tests, no PR); data invented
#[tokio::test(flavor = "multi_thread")]
async fn search_runs_as_a_job_reporting_progress_and_failure() {
    // No stop matches: the search fails right after asking for the stations.
    let (api, transitous) = stand_in(json!([])).await;
    let app = app(&api);
    // The search's link is its page: progress first, told where to poll.
    let (status, headers, page) = get_page(&app, "/search?from=Nowhere&to=B&at=2026-11-03T08:00").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL.as_str()], "no-cache");
    assert_eq!(embedded_json(&page, "data"), json!({"status": "/job/1/status"}));

    let status = finished(&app, 1).await;
    // Both stations are looked up at once; whichever fails first is reported.
    let error = status["error"].as_str().unwrap();
    assert!(error.contains("no stop named like \"Nowhere\"") || error.contains("no stop named like \"B\""), "{status}");
    assert_eq!(status["back"], "/?from=Nowhere&to=B&at=2026-11-03T08:00");
    let log = log(&status);
    assert!(!log.iter().any(|l| l.contains("Waiting")), "nothing else running: {log:?}");
    assert!(
        log.iter().any(|l| l.ends_with(
            "warning: no DB_CLIENT_ID/DB_API_KEY (env or ~/.config/umstieg/keys.env); using Transitous only"
        )),
        "{log:?}"
    );
    assert!(log.last().unwrap().ends_with("Failed"), "{log:?}");
    assert!(lock(&transitous.asked).contains(&"Nowhere".to_owned()));

    // A failed search runs again when its link is opened again.
    let (_, _, page) = get_page(&app, "/search?from=Nowhere&to=B&at=2026-11-03T08:00").await;
    assert_eq!(embedded_json(&page, "data"), json!({"status": "/job/2/status"}));
    finished(&app, 2).await;
}

// Origin: mutant — kills surviving mutants of the parallel-search limit (afbfda2, no PR); data invented
#[tokio::test(flavor = "multi_thread")]
async fn searches_beyond_the_parallel_limit_wait_their_turn() {
    let (api, _) = stand_in(json!([])).await;
    let app = app(&api);
    let running = app.permits.acquire().await.unwrap();
    let (status, _, _) = get_page(&app, "/search?from=Nowhere&to=B&at=2026-11-03T08:00").await;
    assert_eq!(status, StatusCode::OK);
    let deadline = Instant::now().checked_add(Duration::from_secs(10)).unwrap();
    let waiting = loop {
        let (_, _, body) = get_page(&app, "/job/1/status").await;
        let status: Value = serde_json::from_str(&body).unwrap();
        if !log(&status).is_empty() {
            break status;
        }
        assert!(Instant::now() < deadline, "no progress noted: {status}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(waiting["done"], false, "{waiting}");
    assert_eq!(log(&waiting).len(), 1, "{waiting}");
    assert!(log(&waiting)[0].ends_with("Waiting for another search to finish"), "{waiting}");

    drop(running);
    let status = finished(&app, 1).await;
    assert!(log(&status).last().unwrap().ends_with("Failed"), "{status}");
}

// Origin: feature — the search's link is its permalink, bdaf82f (no PR); data invented
#[tokio::test]
async fn a_search_link_finds_its_search_again_and_shows_its_plot_once_done() {
    let app = app("http://127.0.0.1:9");
    assert_eq!(get_page(&app, "/job/7/status").await.0, StatusCode::NOT_FOUND);
    let key = |query: &str| {
        super::search_key(&params(&query.split('&').map(|kv| kv.split_once('=').unwrap()).collect::<Vec<_>>()))
    };
    // Order and blank values don't make another search; other values do.
    assert_eq!(key("from=A&to=B&extra_hours=2"), key("extra_hours=2&to=B&hubs=&from=A"));
    assert_ne!(key("from=A&to=B&extra_hours=2"), key("from=A&to=B&extra_hours=3"));
    // The plot's switch for boarding and alighting restrictions, its picks,
    // its selection, its metric, how much it draws and its list's order are no search values.
    assert_eq!(key("from=A&to=B&extra_hours=2"), key("from=A&to=B&extra_hours=2&restrictions=off"));
    assert_eq!(
        key("from=A&to=B&extra_hours=2"),
        key(
            "from=A&to=B&extra_hours=2&pick=%5B%22station%22%2C%22A%22%5D&select=%5B%5D&metric=hyperbolic&show=all&order=buffer"
        )
    );
    let mut running = job(None);
    running.key = key("from=A&to=B&at=2026-11-03T08:00");
    let mut done = job(Some(plotted("<html>plot</html>")));
    done.key = key("from=A&to=C&at=2026-11-03T08:00");
    let mut nothing = job(Some(JobOutcome::NoConnection { report: "No connection found.".to_owned() }));
    nothing.key = key("from=A&to=C&at=2026-11-03T08:00");
    let mut failed = job(Some(JobOutcome::Failed("no stop named like \"C\"".to_owned())));
    failed.key = key("from=A&to=C&at=2026-11-03T08:00");
    lock(&app.jobs).insert(1, running);
    lock(&app.jobs).insert(2, done);
    lock(&app.jobs).insert(3, nothing);
    lock(&app.jobs).insert(4, failed);
    let (_, _, page) = get_page(&app, "/search?at=2026-11-03T08:00&to=B&from=A").await;
    assert_eq!(embedded_json(&page, "data"), json!({"status": "/job/1/status"}), "still running: its progress");
    let (code, headers, page) = get_page(&app, "/search?from=A&to=C&at=2026-11-03T08:00").await;
    assert_eq!((code, page.as_str()), (StatusCode::OK, "<html>plot</html>"), "done: its plot, not the later failure");
    assert_eq!(headers[header::CACHE_CONTROL.as_str()], "no-cache");
    assert_eq!(lock(&app.jobs).len(), 4, "nothing started");

    let (_, _, body) = get_page(&app, "/job/1/status").await;
    let status: Value = serde_json::from_str(&body).unwrap();
    let ending = |status: &Value| (status["done"].clone(), status["error"].clone(), status["no_connection"].clone());
    assert_eq!(ending(&status), (json!(false), Value::Null, Value::Null));
    // Finding nothing and failing to search are told apart.
    let (_, _, body) = get_page(&app, "/job/3/status").await;
    let status: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(ending(&status), (json!(true), Value::Null, json!("No connection found.")));
    let (_, _, body) = get_page(&app, "/job/4/status").await;
    let status: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(ending(&status), (json!(true), json!("no stop named like \"C\""), Value::Null));
}

// Origin: feature — fresh search replaces the kept one under its link, 1a0936f (PR #127); data invented
#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_search_replaces_the_kept_one_under_its_own_link() {
    let app = app("http://127.0.0.1:9");
    let query = "from=A&to=C&at=2026-11-03T08:00";
    let mut done = job(Some(plotted("<html>old plot</html>")));
    done.key = super::search_key(&params(&query.split('&').map(|kv| kv.split_once('=').unwrap()).collect::<Vec<_>>()));
    let key = done.key.clone();
    lock(&app.jobs).insert(0, done);
    let (code, headers, page) = get_page(&app, &format!("/search?{query}&fresh=1")).await;
    assert_ne!(page, "<html>old plot</html>");
    assert_eq!(code, StatusCode::SEE_OTHER);
    assert_eq!(headers[header::LOCATION.as_str()], format!("/search?{query}"), "reloading it doesn't search again");
    let started: Vec<u64> = lock(&app.jobs).iter().filter(|(_, j)| j.key == key).map(|(&id, _)| id).collect();
    let [fresh] = started[..] else { panic!("one search under the link, the fresh one: {started:?}") };
    // It fails (no Transitous here): the link searches again, never showing the old plot.
    finished(&app, fresh).await;
    let (_, _, page) = get_page(&app, &format!("/search?{query}")).await;
    assert_ne!(page, "<html>old plot</html>");
    // Once a fresh search has its plot, the link shows that one.
    {
        let mut jobs = lock(&app.jobs);
        jobs.retain(|_, j| j.key != key);
        let mut newer = job(Some(plotted("<html>new plot</html>")));
        newer.key.clone_from(&key);
        jobs.insert(fresh, newer);
    }
    let (_, _, page) = get_page(&app, &format!("/search?{query}")).await;
    assert_eq!(page, "<html>new plot</html>");
}

// Origin: feature — fresh search while one runs follows that one, 1a0936f (PR #127); data invented
#[tokio::test]
async fn a_fresh_search_while_one_runs_under_the_link_follows_that_one() {
    // Pressed twice, or while the link's search still runs: no second search
    // behind it, and the running one's page keeps its progress.
    let app = app("http://127.0.0.1:9");
    let query = "from=A&to=C&at=2026-11-03T08:00";
    let mut running = job(None);
    running.key =
        super::search_key(&params(&query.split('&').map(|kv| kv.split_once('=').unwrap()).collect::<Vec<_>>()));
    lock(&app.jobs).insert(0, running);
    let (code, headers, _) = get_page(&app, &format!("/search?{query}&fresh=1")).await;
    assert_eq!((code, &headers[header::LOCATION.as_str()]), (StatusCode::SEE_OTHER, &format!("/search?{query}")));
    assert_eq!(lock(&app.jobs).keys().copied().collect::<Vec<_>>(), [0], "nothing started, nothing dropped");
    assert_eq!(get_page(&app, "/job/0/status").await.0, StatusCode::OK);
}

/// The sketch items in a status answer.
async fn sketch_from(app: &Arc<App>, uri: &str) -> Value {
    let (code, _, body) = get_page(app, uri).await;
    assert_eq!(code, StatusCode::OK);
    serde_json::from_str::<Value>(&body).unwrap()["sketch"].clone()
}

// Origin: feature — status tells the progress sketch from the item asked for, d6caa8b (PR #115); data invented
#[tokio::test]
async fn status_tells_the_sketch_from_the_item_asked_for_on() {
    let app = app("http://127.0.0.1:9");
    let mut running = job(None);
    running.sketch = (0..3).map(|trip| crate::sketch::Item::AskedTrain { trip }).collect();
    lock(&app.jobs).insert(1, running);
    let trips = |from: usize| -> Value {
        (from..3).map(|trip| json!({"kind": "asked_train", "trip": trip})).collect::<Vec<_>>().into()
    };
    assert_eq!(sketch_from(&app, "/job/1/status").await, trips(0), "all of it at first");
    assert_eq!(sketch_from(&app, "/job/1/status?sketch=0").await, trips(0));
    assert_eq!(sketch_from(&app, "/job/1/status?sketch=2").await, trips(2));
    assert_eq!(sketch_from(&app, "/job/1/status?sketch=3").await, json!([]));
    assert_eq!(sketch_from(&app, "/job/1/status?sketch=9").await, json!([]), "past the end");
    assert_eq!(sketch_from(&app, "/job/1/status?sketch=two").await, trips(0), "not a number: from the start");
}

// Origin: feature — finished search's sketch goes with the first status saying so, d6caa8b (PR #115); data invented
#[tokio::test(flavor = "multi_thread")]
async fn a_finished_searchs_sketch_goes_with_the_first_status_saying_so() {
    let (api, _) = stand_in(json!([])).await;
    let app = app(&api);
    let mut running = job(None);
    running.sketch = (0..2).map(|trip| crate::sketch::Item::AskedTrain { trip }).collect();
    lock(&app.jobs).insert(1, running);
    let args = parse(&params(&[("from", "Nowhere"), ("to", "B"), ("at", "2026-11-03T08:00")])).unwrap();
    crate::cache::TEST_ROOT.scope(app.cache_root.clone(), super::run(app.clone(), 1, args)).await;
    assert_eq!(lock(&app.jobs)[&1].sketch.len(), 2, "kept until the page hears the search is done");
    let (_, _, body) = get_page(&app, "/job/1/status?sketch=1").await;
    let status: Value = serde_json::from_str(&body).unwrap();
    assert_eq!((&status["done"], &status["sketch"]), (&json!(true), &json!([{"kind": "asked_train", "trip": 1}])));
    assert_eq!(sketch_from(&app, "/job/1/status?sketch=0").await, json!([]), "handed out: gone");
    assert_eq!(lock(&app.jobs)[&1].sketch, []);
}

// Origin: bug — review: unfetched sketches of finished searches kept forever, 03f1247 (PR #115 review); data invented
#[tokio::test]
async fn a_finished_searchs_sketch_nobody_fetches_is_dropped_after_a_while() {
    let (api, _) = stand_in(json!([])).await;
    let app = app_keeping_sketch(&api, Duration::from_millis(50));
    let mut running = job(None);
    running.sketch = vec![crate::sketch::Item::AskedTrain { trip: 0 }];
    lock(&app.jobs).insert(1, running);
    let args = parse(&params(&[("from", "Nowhere"), ("to", "B"), ("at", "2026-11-03T08:00")])).unwrap();
    crate::cache::TEST_ROOT.scope(app.cache_root.clone(), super::run(app.clone(), 1, args)).await;
    assert_eq!(lock(&app.jobs)[&1].sketch.len(), 1, "kept for the page a while");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(lock(&app.jobs)[&1].sketch, []);
    assert!(lock(&app.jobs)[&1].result.is_some(), "the result stays");
}

// Origin: bug — link with a relative time answered by a days-old search, d16e0a6 (PR #21, Flourish finding 6180); data invented
#[tokio::test]
async fn a_search_link_with_a_relative_time_is_not_answered_by_an_older_search() {
    let app = app("http://127.0.0.1:9");
    let key = |query: &str| {
        super::search_key(&params(&query.split('&').map(|kv| kv.split_once('=').unwrap()).collect::<Vec<_>>()))
    };
    // The same links opened days ago: "now" and "08:00 today" were then.
    let zone = "time_zone=Europe/Berlin";
    for (id, query) in [(1, format!("from=A&to=C&{zone}")), (2, format!("from=A&to=C&{zone}&at=08:00"))] {
        let mut old = job(Some(plotted("<html>old plot</html>")));
        old.key = key(&query);
        lock(&app.jobs).insert(id, old);
    }
    let today = || jiff::Timestamp::now().to_zoned_datetime(crate::zone::berlin());
    let link_at = |location: &str| {
        let url = reqwest::Url::parse(&format!("http://umstieg{location}")).unwrap();
        let pairs: Vec<(String, String)> = url.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
        let at = pairs.iter().find(|(k, _)| k == "at").map(|(_, v)| v.clone()).unwrap_or_default();
        (url.path().to_owned(), pairs.into_iter().filter(|(k, _)| k != "at").collect::<Vec<_>>(), at)
    };
    let same = params(&[("from", "A"), ("to", "C"), ("time_zone", "Europe/Berlin")]);

    // No time is now: the search's own link has today's date and time.
    let before = today();
    let (code, headers, page) = get_page(&app, &format!("/search?from=A&to=C&{zone}")).await;
    let after = today();
    assert_ne!(page, "<html>old plot</html>", "an old search's plot for \"now\"");
    assert_eq!(code, StatusCode::SEE_OTHER);
    let (path, rest, at) = link_at(&headers[header::LOCATION.as_str()]);
    assert_eq!((path.as_str(), &rest), ("/search", &same));
    let minute = |t: &jiff::ZonedDateTime| t.strftime("%Y-%m-%dT%H:%M").to_string();
    // In the second of a repeated hour, with the offset that tells it from the first.
    let exact = |t: &jiff::ZonedDateTime| t.strftime("%Y-%m-%dT%H:%M%:z").to_string();
    assert!([minute(&before), minute(&after), exact(&before), exact(&after)].contains(&at), "{at} is not now");

    // "HH:MM" is today.
    let (code, headers, page) = get_page(&app, &format!("/search?from=A&to=C&{zone}&at=08:00")).await;
    assert_ne!(page, "<html>old plot</html>", "an old search's plot for \"08:00 today\"");
    assert_eq!(code, StatusCode::SEE_OTHER);
    let (path, rest, at) = link_at(&headers[header::LOCATION.as_str()]);
    assert_eq!((path.as_str(), &rest), ("/search", &same));
    assert_eq!(at, format!("{}T08:00", today().date()));
    assert_eq!(lock(&app.jobs).len(), 2, "the dated link starts the search, not this one");
}

// Origin: feature — stop completion from Transitous after three characters, aac781a (exhaustive tests, no PR); data invented
#[tokio::test]
async fn stops_completes_from_transitous_after_three_characters() {
    let stops = json!([
        {"type": "STOP", "name": "Mannheim Hbf", "id": "a"},
        {"type": "ADDRESS", "name": "Mannheimer Str. 1", "id": "b"},
        {"type": "STOP", "name": "Mannheim Hbf", "id": "c"},
        {"type": "STOP", "name": "Mannheim-Neckarau", "id": "d"},
    ]);
    let (api, transitous) = stand_in(stops).await;
    let app = app(&api);
    let (code, _, body) = get_page(&app, "/stops?q=%20Ma%20").await;
    assert_eq!((code, body.as_str()), (StatusCode::OK, "[]"));
    assert_eq!(transitous.requests.load(Ordering::SeqCst), 0);

    let (code, _, body) = get_page(&app, "/stops?q=%20Man%20").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        json!([{"name": "Mannheim Hbf", "id": "a", "area": null}, {"name": "Mannheim-Neckarau", "id": "d", "area": null}])
    );
    assert_eq!(*lock(&transitous.asked), ["Man"]);

    let (api, _) = stand_in(Value::Null).await;
    let (code, _, _) = get_page(&self::app(&api), "/stops?q=Mannheim").await;
    assert_eq!(code, StatusCode::BAD_GATEWAY);
}

// Origin: feature — job ids continue from the clock across restarts, a1d7ddd (no PR); data invented
#[test]
fn job_ids_continue_from_the_clock_across_restarts() {
    let before = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() * 1000;
    let first = super::first_job();
    assert!(first >= before && first < before + 2000, "{first} vs {before}");
}

// Origin: feature — progress replaces progress until the next stage, 15283f3 (no PR); data invented
#[tokio::test]
async fn progress_replaces_progress_until_the_next_stage() {
    let mut j = job(None);
    j.note("Asking Transitous and EFA for rough routes", false);
    j.note("10 requests to Transitous", true);
    j.note("99 requests to Transitous", true);
    assert_eq!((j.log.len(), j.now.as_deref()), (1, Some("  0s  99 requests to Transitous")));
    let app = app("http://127.0.0.1:9");
    lock(&app.jobs).insert(1, j);
    let (_, _, body) = get_page(&app, "/job/1/status").await;
    let status: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(status["now"], "  0s  99 requests to Transitous");
    let mut j = lock(&app.jobs).remove(&1).unwrap();
    j.note("Drawing the plot", false);
    assert_eq!((j.log.len(), j.now), (2, None));
}
