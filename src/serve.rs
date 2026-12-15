//! `umstieg serve`: the route planner in the browser. A form generated from
//! the command-line options, a progress page while the search runs, and the
//! plot as result, linking back to the form with the same settings.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::Result;
use axum::Router;
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::get;
use clap::{ArgAction, CommandFactory, Parser};
use jiff::Timestamp;
use serde::Serialize;
use tokio::sync::Semaphore;

use crate::keys::Keys;
use crate::motis::Motis;
use crate::page;
use crate::search::{self, Endpoints, Event, PlotPage, SearchArgs};
use crate::sketch::{self, Sketch};
use crate::sync::lock;

/// Finished searches kept for their result pages.
const KEEP_JOBS: usize = 20;
/// How long a finished search's sketch waits for its progress page to fetch
/// the rest (it polls every second) before it is dropped unfetched.
const SKETCH_KEPT: std::time::Duration = std::time::Duration::from_secs(60);
/// Options not in the form: clap's own, and the stop ids the form sets itself
/// for picked stations. The services (`Endpoints`) aren't search options at all.
/// `fresh` is the form's second submit button, not a field.
const NOT_IN_FORM: [&str; 6] = ["help", "version", "from_id", "to_id", "via_id", "fresh"];
/// Options shown folded under "Advanced".
const ADVANCED: [&str; 4] = ["hubs", "no_db", "no_trafikverket", "all_stops"];

/// The search options as a command line, for validation and defaults.
#[derive(Parser)]
#[command(name = "umstieg")]
struct Form {
    #[command(flatten)]
    args: SearchArgs,
}

struct Job {
    /// The form's query string, for the link back to it.
    query: String,
    /// The search, whatever the order of its values: the same link finds the job again.
    key: String,
    started: Instant,
    log: Vec<String>,
    /// How the current stage is getting on, as the last progress said.
    now: Option<String>,
    /// How the search ended; `None` while it runs.
    result: Option<JobOutcome>,
    /// What the search has seen, for the progress page to draw; dropped
    /// once a status answer saying the search is done has handed out the rest.
    sketch: Vec<sketch::Item>,
}

/// How a finished search ended.
enum JobOutcome {
    /// The plot page.
    Plot(String),
    /// The search ran but found nothing: its report, which says so.
    NoConnection { report: String },
    /// The search could not run (no such stop, a service unreachable, …): why.
    Failed(String),
}

impl Job {
    /// A stage or warning goes into the log; progress replaces the last
    /// progress, which the next stage ends.
    fn note(&mut self, line: &str, progress: bool) {
        let line = format!("{:>3}s  {line}", self.started.elapsed().as_secs());
        if progress {
            self.now = Some(line);
        } else {
            self.now = None;
            self.log.push(line);
        }
    }
}

struct App {
    jobs: Mutex<HashMap<u64, Job>>,
    next: AtomicU64,
    permits: Semaphore,
    motis: Motis,
    /// Used by every search, whatever the form says.
    endpoints: Endpoints,
    /// The API keys, read when a search starts.
    keys: fn() -> Result<Keys>,
    /// See [`SKETCH_KEPT`].
    sketch_kept: std::time::Duration,
    /// The cache root of the test that made the app, for its searches.
    #[cfg(test)]
    cache_root: std::path::PathBuf,
}

impl App {
    /// `first_job`: the first search's id; see [`first_job`].
    fn new(parallel: usize, endpoints: Endpoints, keys: fn() -> Result<Keys>, first_job: u64) -> Result<Self> {
        Ok(Self {
            jobs: Mutex::new(HashMap::new()),
            next: AtomicU64::new(first_job),
            permits: Semaphore::new(parallel.max(1)),
            motis: Motis::new(&endpoints.api, &endpoints.user_agent())?,
            endpoints,
            keys,
            sketch_kept: SKETCH_KEPT,
            #[cfg(test)]
            cache_root: crate::cache::root().unwrap_or_default(),
        })
    }
}

/// Job ids continue from the clock, not from 1, so a restarted server doesn't
/// hand out an id whose plot a browser still has cached from before.
fn first_job() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_secs().saturating_mul(1000))
}

pub async fn serve(addr: SocketAddr, parallel: usize, endpoints: Endpoints) -> Result<()> {
    let app = Arc::new(App::new(parallel, endpoints, Keys::load, first_job())?);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("route planner on http://{}/", listener.local_addr()?);
    axum::serve(listener, router(app)).await?;
    Ok(())
}

/// The server's routes with `keys` instead of the user's, for tests
/// against stand-in services.
#[cfg(test)]
pub fn test_router(parallel: usize, endpoints: Endpoints, keys: fn() -> Result<Keys>) -> Result<Router> {
    Ok(router(Arc::new(App::new(parallel, endpoints, keys, 1)?)))
}

fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(form))
        .route("/stops", get(stops))
        .route("/search", get(search))
        .route("/job/{id}/status", get(status))
        .with_state(app)
        // Pages carry their script and the plot its data: brotli or gzip
        // shrinks them to a fraction, where the browser accepts it.
        .layer(tower_http::compression::CompressionLayer::new())
        // Every request at debug: the progress page polls its status each second.
        .layer(tower_http::trace::TraceLayer::new_for_http())
}

/// How the form shows a field and turns its value back into arguments.
#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
enum FieldKind {
    Text,
    Number,
    Flag,
    Choice,
    Time,
    Zone,
    /// A positional station.
    Station,
    /// Several stations, separated by ";".
    Stations,
}

/// One form field, described from the command-line option.
#[derive(Serialize)]
struct Field {
    name: String,
    help: String,
    kind: FieldKind,
    default: String,
    choices: Vec<String>,
    advanced: bool,
}

fn fields() -> Vec<Field> {
    fields_of(&Form::command())
}

/// The form fields for `command`'s options.
fn fields_of(command: &clap::Command) -> Vec<Field> {
    command
        .get_arguments()
        .filter(|a| !NOT_IN_FORM.contains(&a.get_id().as_str()))
        .map(|a| {
            let name = a.get_id().as_str().to_owned();
            let default = a.get_default_values().first().map(|v| v.to_string_lossy().into_owned()).unwrap_or_default();
            let choices: Vec<String> = a.get_possible_values().iter().map(|v| v.get_name().to_owned()).collect();
            let kind = match name.as_str() {
                "from" | "to" => FieldKind::Station,
                "via" => FieldKind::Stations,
                "at" => FieldKind::Time,
                "time_zone" => FieldKind::Zone,
                _ if matches!(a.get_action(), ArgAction::SetTrue) => FieldKind::Flag,
                _ if !choices.is_empty() => FieldKind::Choice,
                _ if default.parse::<f64>().is_ok() => FieldKind::Number,
                _ => FieldKind::Text,
            };
            let choices = if kind == FieldKind::Flag { Vec::new() } else { choices };
            Field {
                help: a.get_help().map(ToString::to_string).unwrap_or_default(),
                advanced: ADVANCED.contains(&name.as_str()),
                name,
                kind,
                default,
                choices,
            }
        })
        .collect()
}

/// The form's values as a command line: validated and completed by clap.
fn parse(params: &[(String, String)]) -> Result<SearchArgs, String> {
    let get = |name: &str| params.iter().find(|(k, _)| k == name).map(|(_, v)| v.trim()).filter(|v| !v.is_empty());
    let mut argv = vec!["umstieg".to_owned()];
    // After `--`, so that names starting with "-" aren't taken for options.
    let mut stations = Vec::new();
    for f in fields() {
        let option = format!("--{}", f.name.replace('_', "-"));
        match f.kind {
            FieldKind::Station => stations.push(get(&f.name).unwrap_or_default().to_owned()),
            FieldKind::Stations => {
                for v in get(&f.name).unwrap_or_default().split(';').map(str::trim).filter(|v| !v.is_empty()) {
                    argv.push(format!("{option}={v}"));
                }
            }
            FieldKind::Flag => {
                if get(&f.name).is_some() {
                    argv.push(option);
                }
            }
            FieldKind::Text | FieldKind::Number | FieldKind::Choice | FieldKind::Time | FieldKind::Zone => {
                if let Some(v) = get(&f.name) {
                    argv.push(format!("{option}={v}"));
                }
            }
        }
    }
    // Stations as picked in the form: exactly those, not the best match for the name.
    for (name, option) in [("from_id", "--from-id"), ("to_id", "--to-id")] {
        if let Some(id) = get(name) {
            argv.push(format!("{option}={id}"));
        }
    }
    for id in get("via_id").unwrap_or_default().split(';').map(str::trim).filter(|v| !v.is_empty()) {
        argv.push(format!("--via-id={id}"));
    }
    argv.push("--".to_owned());
    argv.extend(stations);
    Form::try_parse_from(argv).map(|f| f.args).map_err(|e| {
        // The first paragraph; the rest points to `--help`.
        let first = e.render().to_string();
        let first = first.split("\n\n").next().unwrap_or_default().trim_start_matches("error: ");
        named_as_in_form(first)
    })
}

/// `message` with clap's option names (`'--extra-hours <EXTRA_HOURS>'`, `'--arrive-by'`)
/// as the form labels its fields ("Extra hours", "Arrive by"): the form has no command line.
fn named_as_in_form(message: &str) -> String {
    let mut out = message.to_owned();
    for f in fields() {
        let option = format!("--{}", f.name.replace('_', "-"));
        let label = format!("\"{}\"", label(&f.name));
        out = out
            .replace(&format!("'{option} <{}>'", f.name.to_uppercase()), &label)
            .replace(&format!("'{option}'"), &label);
    }
    out
}

/// A field's name as the form shows it (`web/fields.ts::label`): `extra_hours` → "Extra hours";
/// the time field is "Time" (a departure, or an arrival when arriving by it).
fn label(name: &str) -> String {
    if name == "at" {
        return "Time".to_owned();
    }
    let spaced = name.replace('_', " ");
    let mut chars = spaced.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

fn form_page(params: &[(String, String)], error: Option<&str>) -> Html<String> {
    #[derive(Serialize)]
    struct Spec<'a> {
        fields: Vec<Field>,
        values: HashMap<&'a str, &'a str>,
        error: Option<&'a str>,
    }
    let spec = Spec { fields: fields(), values: params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect(), error };
    Html(page::FORM.render(&spec).unwrap_or_else(|e| format!("{e:#}")))
}

async fn form(Query(params): Query<Vec<(String, String)>>) -> Html<String> {
    form_page(&params, None)
}

async fn stops(State(app): State<Arc<App>>, Query(params): Query<HashMap<String, String>>) -> Response {
    let q = params.get("q").map(|q| q.trim()).unwrap_or_default();
    if q.chars().count() < 3 {
        return axum::Json(Vec::<String>::new()).into_response();
    }
    match app.motis.suggest(q).await {
        Ok(names) => axum::Json(names).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
    }
}

/// What the progress page is told.
#[derive(Serialize)]
struct Progress {
    /// Where the page polls the search's status.
    status: String,
}

/// The search's own page, so its link is a permalink: its progress while it
/// runs, then its plot. A finished search is kept for a while; after that, or
/// if it failed, the link runs it again (cached answers make that quick). A
/// time relative to today (none for now, "HH:MM") is dated first: opened
/// tomorrow, the link means another search. `fresh=1` runs it again whatever
/// is kept, asking the services anew, and then shows the link without it, so
/// reloading the page doesn't start another one.
async fn search(
    State(app): State<Arc<App>>,
    RawQuery(raw): RawQuery,
    Query(params): Query<Vec<(String, String)>>,
) -> Response {
    let mut args = match parse(&params) {
        Ok(args) => args,
        Err(error) => return form_page(&params, Some(&error)).into_response(),
    };
    if let Some(link) = search::dated_at(&args, Timestamp::now()).and_then(|at| dated_link(&params, &at)) {
        return Redirect::to(&link).into_response();
    }
    let fresh = params.iter().any(|(k, v)| k == "fresh" && !v.trim().is_empty());
    let params: Vec<(String, String)> = params.into_iter().filter(|(k, _)| k != "fresh").collect();
    // The link as given, without `fresh`.
    let raw = raw.unwrap_or_default();
    let query = raw.split('&').filter(|kv| kv.split('=').next() != Some("fresh")).collect::<Vec<_>>().join("&");
    let key = search_key(&params);
    let mut jobs = lock(&app.jobs);
    // A fresh search replaces the finished ones kept under its link: should
    // it fail or find nothing, the link searches again instead of showing an
    // old plot. One still running under the link is followed instead (the
    // button pressed twice): no second search queued behind it.
    if fresh {
        jobs.retain(|_, j| j.key != key || j.result.is_none());
    }
    // A search that found nothing runs again too: the trains may have changed.
    let found = jobs
        .iter()
        .filter(|(_, j)| {
            j.key == key && !matches!(j.result, Some(JobOutcome::Failed(_) | JobOutcome::NoConnection { .. }))
        })
        .map(|(&id, _)| id)
        .max();
    let id = found.unwrap_or_else(|| {
        let id = app.next.fetch_add(1, Ordering::Relaxed);
        let job = Job {
            query: query.clone(),
            key,
            started: Instant::now(),
            log: Vec::new(),
            now: None,
            result: None,
            sketch: Vec::new(),
        };
        admit(&mut jobs, id, job);
        args.fresh = fresh;
        let job = run(app.clone(), id, args);
        #[cfg(test)]
        let job = crate::cache::TEST_ROOT.scope(app.cache_root.clone(), job);
        tokio::spawn(job);
        id
    });
    if fresh {
        drop(jobs);
        return Redirect::to(&format!("/search?{query}")).into_response();
    }
    let page = if let Some(JobOutcome::Plot(html)) = jobs.get(&id).and_then(|j| j.result.as_ref()) {
        html.clone()
    } else {
        let progress = Progress { status: format!("/job/{id}/status") };
        page::PROGRESS.render(&progress).unwrap_or_else(|e| format!("{e:#}"))
    };
    drop(jobs);
    // The same link shows progress first, the plot later.
    ([(header::CACHE_CONTROL, "no-cache")], Html(page)).into_response()
}

/// The search's link with `at` in place of whatever time it had.
fn dated_link(params: &[(String, String)], at: &str) -> Option<String> {
    let mut link = reqwest::Url::parse("http://umstieg/search").ok()?;
    link.query_pairs_mut().extend_pairs(params.iter().filter(|(k, _)| k != "at")).append_pair("at", at);
    Some(format!("/search?{}", link.query()?))
}

/// The plot page's own link parameters: `restrictions=off`, its switch for
/// boarding and alighting restrictions, `pick` and `select`, what is picked
/// and selected in it, `metric`, the heights it shows, `show`, how much it
/// draws, and `order`, the list's order. No search values: the plot holds the
/// trains either way, so flipping the switch, picking, selecting, switching
/// the heights, what is drawn or the order shows the same search.
const PAGE_ONLY: [&str; 6] = ["restrictions", "pick", "select", "metric", "show", "order"];

/// The search's values without blanks, in a fixed order; not the page's own.
fn search_key(params: &[(String, String)]) -> String {
    let mut kept: Vec<(&str, &str)> = params
        .iter()
        .map(|(k, v)| (k.as_str(), v.trim()))
        .filter(|&(k, v)| !v.is_empty() && !PAGE_ONLY.contains(&k))
        .collect();
    kept.sort_unstable();
    format!("{kept:?}")
}

/// Adds a job, forgetting the oldest finished ones beyond `KEEP_JOBS`.
fn admit(jobs: &mut HashMap<u64, Job>, id: u64, job: Job) {
    let mut done: Vec<u64> = jobs.iter().filter(|(_, j)| j.result.is_some()).map(|(&i, _)| i).collect();
    done.sort_unstable();
    for old in done.iter().take(done.len().saturating_sub(KEEP_JOBS)) {
        jobs.remove(old);
    }
    jobs.insert(id, job);
}

#[tracing::instrument(name = "job", skip_all, fields(id = id))]
async fn run(app: Arc<App>, id: u64, args: SearchArgs) {
    let note = |line: &str, progress: bool| {
        if let Some(job) = lock(&app.jobs).get_mut(&id) {
            job.note(line, progress);
        }
    };
    let query = lock(&app.jobs).get(&id).map(|j| j.query.clone()).unwrap_or_default();
    tracing::info!(query, "search asked");
    if app.permits.available_permits() == 0 {
        tracing::info!("waiting for another search to finish");
        note("Waiting for another search to finish", false);
    }
    let Ok(_permit) = app.permits.acquire().await else { return };
    let started = Instant::now();
    let back = Some(format!("/?{query}"));
    let sketch = {
        let app = app.clone();
        Sketch::new(move |item| {
            if let Some(job) = lock(&app.jobs).get_mut(&id) {
                job.sketch.push(item);
            }
        })
    };
    let events = |event: Event<'_>| match event {
        Event::Stage(stage) => note(stage, false),
        Event::Warning(warning) => note(&format!("warning: {warning}"), false),
        Event::Progress(line) => note(line, true),
    };
    // The server's services and keys, whatever the URL says.
    let result = match (app.keys)() {
        Ok(keys) => search::run(&args, &app.endpoints, keys, PlotPage { back, sketch }, &events).await,
        Err(e) => Err(e),
    };
    let secs = started.elapsed().as_secs();
    let result = match result {
        Ok(outcome) => {
            tracing::info!(secs, "search done");
            match outcome {
                search::Outcome::Plot(html) => JobOutcome::Plot(html),
                search::Outcome::NoConnection { report } => JobOutcome::NoConnection { report },
            }
        }
        Err(e) => {
            tracing::error!(secs, "search failed: {e:#}");
            JobOutcome::Failed(format!("{e:#}"))
        }
    };
    note(if matches!(result, JobOutcome::Failed(_)) { "Failed" } else { "Done" }, false);
    if let Some(job) = lock(&app.jobs).get_mut(&id) {
        job.result = Some(result);
    }
    // A page closed during the search never fetches the rest of its sketch.
    let (app, kept) = (app.clone(), app.sketch_kept);
    tokio::spawn(async move {
        tokio::time::sleep(kept).await;
        if let Some(job) = lock(&app.jobs).get_mut(&id) {
            job.sketch = Vec::new();
        }
    });
}

/// The search's progress; `?sketch=N`: its sketch items from the `N`th on.
/// The first answer saying it is done hands out the rest and drops the sketch.
async fn status(
    State(app): State<Arc<App>>,
    Path(id): Path<u64>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    #[derive(Serialize)]
    struct Status<'a> {
        log: &'a [String],
        /// How the current stage is getting on.
        now: Option<&'a str>,
        done: bool,
        /// Why the search could not run.
        error: Option<&'a str>,
        /// The report of a search that found no connection.
        no_connection: Option<&'a str>,
        back: String,
        /// What the search has seen since the page last asked.
        sketch: &'a [sketch::Item],
    }
    let from = params.get("sketch").and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
    let mut jobs = lock(&app.jobs);
    let Some(job) = jobs.get_mut(&id) else { return StatusCode::NOT_FOUND.into_response() };
    let done = job.result.is_some();
    let status = Status {
        log: &job.log,
        now: job.now.as_deref(),
        done,
        error: match &job.result {
            Some(JobOutcome::Failed(e)) => Some(e),
            _ => None,
        },
        no_connection: match &job.result {
            Some(JobOutcome::NoConnection { report }) => Some(report),
            _ => None,
        },
        back: format!("/?{}", job.query),
        sketch: job.sketch.get(from..).unwrap_or_default(),
    };
    let response = axum::Json(status).into_response();
    if done {
        job.sketch = Vec::new();
    }
    drop(jobs);
    response
}

#[cfg(test)]
#[path = "serve_tests.rs"]
mod tests;
