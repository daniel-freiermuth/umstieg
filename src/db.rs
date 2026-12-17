//! Deutsche Bahn station boards: the Timetables API (DB API Marketplace),
//! planned boards per hour plus live changes, and for German stations the
//! OpenBoards API (`openboards`) that replaces it. The source of truth for
//! trains at German stations.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use futures::future::BoxFuture;
use jiff::Timestamp;
use jiff::civil::DateTime;
use tokio::sync::Semaphore;
// tokio's clock: tests pause and advance it instead of waiting out the quota.
use tokio::time::Instant;

use crate::openboards;
use crate::sync::lock;
use crate::timetable::{Ask, Board, BoardSource, Ident, Identified, ProductClass, Spot, Unboarded};
use crate::zone;

/// The DB API Marketplace (`--db-api` overrides it): Timetables under
/// `TIMETABLES`, OpenBoards under `OPENBOARDS`.
pub const API: &str = "https://apis.deutschebahn.com/db-api-marketplace/apis";
/// The Timetables API under `API`: foreign stations' boards, station lookups.
const TIMETABLES: &str = "/timetables/v1";
/// The OpenBoards API under `API`: German stations' boards.
const OPENBOARDS: &str = "/open-boards/v1";
/// DB's name as a source: its `Ident`s', and in warnings.
pub const SOURCE: &str = "DB";
/// Germany's time zone: a planner's stop in another isn't DB's.
const TIME_ZONE: &str = "Europe/Berlin";
/// The warning when DB's OpenBoards refuses the credentials: German stations
/// then have no DB boards (`Db::visits`).
pub const OPENBOARDS_REFUSED: &str = "DB OpenBoards refused the credentials (is the application subscribed to it?): \
    German stations get no DB boards, so there are no DB live times or cancellations there, and trains only DB \
    lists are missing";
/// Timetables' free plan quota: requests per `QUOTA_WINDOW`.
pub const REQUESTS_PER_MINUTE: usize = 60;
/// A minute; tests don't wait that long when a mistake makes them hit the quota.
const QUOTA_WINDOW: Duration = if cfg!(test) { Duration::from_millis(100) } else { Duration::from_secs(60) };
/// OpenBoards' burst limit (`X-RateLimit-Limit: Default burst-limit,10`): requests per `BURST_WINDOW`.
const OPENBOARDS_BURST: usize = 10;
/// A second; tests don't wait that long.
const BURST_WINDOW: Duration = if cfg!(test) { Duration::from_millis(10) } else { Duration::from_secs(1) };
/// The shortest window an OpenBoards board cut short is split into.
const MIN_OPENBOARDS_WINDOW: jiff::SignedDuration = jiff::SignedDuration::from_mins(15);
/// What OpenBoards answers (400) for a window starting more than a week ago.
const PAST_LIMIT: &str = "must not be more than 7 days in the past";
const MAX_CONCURRENT_REQUESTS: usize = 4;
/// Attempts per request on connection resets, 429 and 5xx.
const MAX_ATTEMPTS: u32 = 3;
/// First retry delay, doubled per attempt; tests don't wait seconds.
const BACKOFF: Duration = if cfg!(test) { Duration::from_millis(1) } else { Duration::from_secs(1) };
/// A request still unanswered after this is given up on.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Station lookups, `name\teva\tdb name` per line (empty eva: DB doesn't know
/// it). Renamed when lookups pick differently, so earlier picks are asked again.
const STATION_CACHE: &str = "stations-2.tsv";
/// Last words of station names meaning "station", folded; "St." folds to "st".
const STATION_WORDS: [&str; 5] = ["station", "stasjon", "resecentrum", "stn", "st"];

/// DB API Marketplace app credentials (see `keys`).
pub struct Credentials {
    pub client_id: String,
    pub api_key: String,
}

#[derive(Debug, Clone)]
pub struct Station {
    pub eva: String,
    pub name: String,
}

/// Arrival or departure of a train at a station.
#[derive(Debug, Clone, Default)]
pub struct Event {
    pub planned: Option<Timestamp>,
    pub changed: Option<Timestamp>,
    pub cancelled: bool,
    /// Hidden from travellers ("hi"): they may not board (a departure) or
    /// alight (an arrival) here, though the train stops. `None`: the API
    /// doesn't say (OpenBoards), so other feeds' rules decide.
    pub hidden: Option<bool>,
    /// Stations before (arrival) or after (departure) this one.
    pub planned_path: Vec<String>,
    pub changed_path: Option<Vec<String>>,
}

impl Event {
    fn merge(&mut self, change: &Self) {
        self.planned = self.planned.or(change.planned);
        self.changed = change.changed.or(self.changed);
        self.cancelled |= change.cancelled;
        // As a cancellation: a change only ever says "hi" where it applies
        // (ICE 1022 leaving Hamburg Hbf, 6 Dec 2026, in the plan and the change).
        self.hidden = match (self.hidden, change.hidden) {
            (Some(a), Some(b)) => Some(a || b),
            (a, b) => a.or(b),
        };
        if self.planned_path.is_empty() {
            self.planned_path.clone_from(&change.planned_path);
        }
        if change.changed_path.is_some() {
            self.changed_path.clone_from(&change.changed_path);
        }
    }

    pub fn path(&self) -> &[String] {
        self.changed_path.as_deref().unwrap_or(&self.planned_path)
    }
}

/// One train calling at one station.
#[derive(Debug, Clone, Default)]
pub struct Visit {
    /// Identifies the train run across stations.
    pub trip: String,
    /// Position of this station in the run.
    pub seq: u32,
    pub number: Option<u32>,
    /// Product class. Foreign trains may lack it.
    pub class: Option<ProductClass>,
    pub category: Option<String>,
    pub line: Option<String>,
    pub arrival: Option<Event>,
    pub departure: Option<Event>,
    /// The board says the train starts its run here. A change document's
    /// visit amends the plan's and never sets it (`merge`).
    pub starts: bool,
    /// The EVA number of the DB station it calls at, where a board lists
    /// several: OpenBoards' are of an interchange area (`openboards::request`).
    pub stop: Option<String>,
}

impl Visit {
    fn merge(&mut self, change: &Self) {
        self.number = self.number.or(change.number);
        self.class = self.class.or(change.class);
        if self.category.is_none() {
            self.category.clone_from(&change.category);
        }
        if self.line.is_none() {
            self.line.clone_from(&change.line);
        }
        for (mine, theirs) in [(&mut self.arrival, &change.arrival), (&mut self.departure, &change.departure)] {
            if let Some(theirs) = theirs {
                mine.get_or_insert_with(Event::default).merge(theirs);
            }
        }
    }

    /// "ICE 378", "RE7 (11166)".
    pub fn label(&self) -> String {
        let number = self.number.map(|n| n.to_string()).unwrap_or_default();
        match (&self.line, &self.category) {
            // FlixTrain gives its line as "10": "FLX 1236", like "ICE 273". S-Bahn lines
            // come as bare numbers too ("1" for S1) and keep them.
            (Some(line), Some(category))
                if self.number.is_some()
                    && line.chars().all(|c| c.is_ascii_digit())
                    && crate::timetable::is_long_distance(category) =>
            {
                format!("{category} {number}")
            }
            (Some(line), _) => format!("{line} ({number})"),
            (None, Some(category)) => format!("{category} {number}"),
            (None, None) => number,
        }
    }
}

/// How fast one API may be asked: requests at once, and per window.
struct Limits {
    permits: Semaphore,
    per_window: usize,
    window: Duration,
    recent: tokio::sync::Mutex<VecDeque<Instant>>,
    /// Waits count as quota waits (`waited`, `waiting`): Timetables' minute
    /// matters to a search, OpenBoards' second doesn't.
    reported: bool,
}

impl Limits {
    fn new(per_window: usize, window: Duration, reported: bool) -> Self {
        Self {
            permits: Semaphore::new(MAX_CONCURRENT_REQUESTS),
            per_window,
            window,
            recent: tokio::sync::Mutex::new(VecDeque::new()),
            reported,
        }
    }
}

pub struct Db {
    http: reqwest::Client,
    /// Timetables' base URL.
    timetables: String,
    /// OpenBoards' base URL.
    openboards: String,
    /// OpenBoards refused the credentials (401/403: the application isn't
    /// subscribed to it): German stations get no boards from then on, as
    /// Timetables' would lack the trains of their interchange areas.
    openboards_refused: AtomicBool,
    /// Some station's board came (`visits`).
    boarded: AtomicBool,
    credentials: Credentials,
    timetables_limits: Limits,
    openboards_limits: Limits,
    cache_dir: Option<PathBuf>,
    stations: Mutex<HashMap<String, Option<Station>>>,
    requests: AtomicUsize,
    /// Time spent waiting for the per-minute quota.
    waited: Mutex<Duration>,
    /// The end of the quota wait going on, if one is.
    waiting_until: Mutex<Option<Instant>>,
}

/// DB's boards: German stations and those DB knows abroad, its trains'
/// routes naming stations as DB does.
impl BoardSource for Db {
    fn name(&self) -> &'static str {
        SOURCE
    }

    /// Once a German station's board came (`Db::boarded`): OpenBoards or
    /// Timetables refusing the credentials, or no train station on the way,
    /// leave the planners' trains to merge as without DB (hunter's reviews of
    /// PR #177).
    fn settles_copies(&self) -> bool {
        self.boarded()
    }

    /// A planner's stop in Germany (or of no time zone), or any name on a
    /// train's route, by DB's station lookup. A route's name DB doesn't know
    /// is missing; a planner's stop not, as most of Germany's bus stops
    /// aren't DB's.
    fn identify<'a>(&'a self, place: Spot<'a>) -> BoxFuture<'a, Identified> {
        Box::pin(async move {
            if place.tz.is_some_and(|tz| tz != TIME_ZONE) {
                return Identified::Not;
            }
            match self.resolve(place.name, place.stop_id, place.position).await {
                Ok(Some(station)) => {
                    Identified::Found(Ident { source: SOURCE, id: station.eva, name: Some(station.name) })
                }
                Ok(None) if place.name_only() => Identified::Missing(format!("DB has no station named {}", place.name)),
                Ok(None) => Identified::Not,
                Err(e) => Identified::Failed(format!("DB station lookup for {}: {e:#}", place.name)),
            }
        })
    }

    fn board<'a>(&'a self, ask: &'a Ask<'a>) -> BoxFuture<'a, Result<Board, Unboarded>> {
        Box::pin(async move {
            let (visits, coverage) = self.visits(ask.id, ask.hours, ask.seen).await?;
            Ok(Board { visits, coverage, ..Board::default() })
        })
    }

    /// OpenBoards refusing the credentials is said once, not per station.
    fn failure(&self, id: &str, e: &anyhow::Error) -> String {
        if e.downcast_ref::<OpenBoardsRefused>().is_some() {
            OPENBOARDS_REFUSED.to_owned()
        } else {
            format!("{SOURCE} board {id}: {e:#}")
        }
    }
}

impl Db {
    pub fn new(base: &str, credentials: Credentials, user_agent: &str) -> Result<Self> {
        let cache_dir = crate::cache::root();
        let stations = cache_dir
            .as_ref()
            .and_then(|d| std::fs::read_to_string(d.join(STATION_CACHE)).ok())
            .map(|text| parse_station_cache(&text))
            .unwrap_or_default();
        Ok(Self {
            http: crate::http::client(user_agent, REQUEST_TIMEOUT)?,
            timetables: format!("{}{TIMETABLES}", base.trim_end_matches('/')),
            openboards: format!("{}{OPENBOARDS}", base.trim_end_matches('/')),
            openboards_refused: AtomicBool::new(false),
            boarded: AtomicBool::new(false),
            credentials,
            timetables_limits: Limits::new(REQUESTS_PER_MINUTE, QUOTA_WINDOW, true),
            openboards_limits: Limits::new(OPENBOARDS_BURST, BURST_WINDOW, false),
            cache_dir,
            stations: Mutex::new(stations),
            requests: AtomicUsize::new(0),
            waited: Mutex::new(Duration::ZERO),
            waiting_until: Mutex::new(None),
        })
    }

    /// Whether a German station's board came: without, every train in Germany
    /// comes from the planners. OpenBoards refusing the credentials leaves
    /// German stations without; so do Timetables refusing them, as stations
    /// then get no EVA. A foreign station's board (Timetables') lists DB's own
    /// trains only and doesn't count.
    pub fn boarded(&self) -> bool {
        self.boarded.load(Ordering::Relaxed)
    }

    pub fn request_count(&self) -> usize {
        self.requests.load(Ordering::Relaxed)
    }

    /// How long requests waited for the per-minute quota so far.
    pub fn waited(&self) -> Duration {
        *lock(&self.waited)
    }

    /// How much longer requests wait for the per-minute quota, if they do now.
    pub fn waiting(&self) -> Option<Duration> {
        let until = (*lock(&self.waiting_until))?;
        Some(until.saturating_duration_since(Instant::now()))
    }

    /// Wait until another request fits into `limits`' window.
    async fn pace(&self, limits: &Limits) {
        let mut recent = limits.recent.lock().await;
        while let Some(&oldest) = recent.front() {
            if oldest.elapsed() >= limits.window {
                recent.pop_front();
            } else if recent.len() >= limits.per_window {
                let wait = limits.window.saturating_sub(oldest.elapsed());
                tracing::debug!("DB: {} requests per {:?} reached; waiting {wait:?}", limits.per_window, limits.window);
                if limits.reported {
                    {
                        let mut waited = lock(&self.waited);
                        *waited = waited.saturating_add(wait);
                    }
                    *lock(&self.waiting_until) = Instant::now().checked_add(wait);
                }
                tokio::time::sleep(wait).await;
                if limits.reported {
                    *lock(&self.waiting_until) = None;
                }
            } else {
                break;
            }
        }
        recent.push_back(Instant::now());
    }

    /// Timetables `path`. `Ok(None)` for 404: DB has no data for that path.
    async fn get(&self, path: &str) -> Result<Option<String>> {
        let url = format!("{}{path}", self.timetables);
        let request = || self.http.get(&url).header("Accept", "application/xml");
        self.send(&self.timetables_limits, "GET", &url, request).await
    }

    /// OpenBoards' `board` for the JSON `body`.
    async fn post(&self, board: openboards::Board, body: &str) -> Result<Option<String>> {
        let url = format!("{}{}", self.openboards, board.path());
        let request = || {
            self.http
                .post(&url)
                .header("Accept", "application/json")
                .header("Content-Type", "application/json")
                .body(body.to_owned())
        };
        self.send(&self.openboards_limits, "POST", &url, request).await
    }

    /// Sends `request` with the credentials; `Ok(None)` for 404. Retries resets, 429 and 5xx.
    async fn send(
        &self,
        limits: &Limits,
        method: &str,
        url: &str,
        request: impl Fn() -> reqwest::RequestBuilder,
    ) -> Result<Option<String>> {
        let _permit = limits.permits.acquire().await?;
        let mut attempt: u32 = 0;
        loop {
            attempt = attempt.saturating_add(1);
            self.pace(limits).await;
            self.requests.fetch_add(1, Ordering::Relaxed);
            let sent_at = Instant::now();
            let sent = request()
                .header("DB-Client-Id", &self.credentials.client_id)
                .header("DB-Api-Key", &self.credentials.api_key)
                .send()
                .await;
            let transient = match &sent {
                Ok(resp) => resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS || resp.status().is_server_error(),
                Err(e) => e.is_connect() || e.is_request() || e.is_timeout(),
            };
            match &sent {
                Ok(resp) => tracing::debug!(url, status = %resp.status(), attempt, elapsed = ?sent_at.elapsed(), "DB"),
                Err(e) => tracing::debug!(url, attempt, elapsed = ?sent_at.elapsed(), "DB: {e}"),
            }
            if transient && attempt < MAX_ATTEMPTS {
                let wait = BACKOFF.saturating_mul(2_u32.saturating_pow(attempt));
                tracing::warn!(url, attempt, "DB: transient failure; retrying in {wait:?}");
                tokio::time::sleep(wait).await;
                continue;
            }
            let resp = sent.with_context(|| format!("{method} {url}"))?;
            let status = resp.status();
            if status == reqwest::StatusCode::NOT_FOUND {
                return Ok(None);
            }
            let body = resp.text().await?;
            // OpenBoards keeps a week of the past (live, 6 Dec 2026: 400 "'timeStart'
            // must not be more than 7 days in the past"); Timetables answered 404.
            if status == reqwest::StatusCode::BAD_REQUEST && body.contains(PAST_LIMIT) {
                return Ok(None);
            }
            if !status.is_success() {
                let error =
                    anyhow::anyhow!("{method} {url} failed: {status} {}", body.chars().take(200).collect::<String>());
                let refused = status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN;
                return Err(if refused { error.context(Refused) } else { error });
            }
            return Ok(Some(body));
        }
    }

    /// Map a station known by name (and maybe a foreign stop id and its
    /// position) to a DB station.
    pub async fn resolve(
        &self,
        name: &str,
        stop_id: Option<&str>,
        position: Option<(f64, f64)>,
    ) -> Result<Option<Station>> {
        // A station of the same place must be of the stop's country, as its
        // id's UIC number names it: DB's only Falkenberg is Falkenberg(Elster)
        // (8010103), not Rejseplanen's Swedish one (dk-rejseplanen_000007401579).
        // DB numbers foreign stations by their country's code too (Padborg
        // 8601899). By name, DB may number a station across a border
        // otherwise, so the name's matches stand. An id naming no country
        // (Entur's no-Entur_NSR:Quay:109089, Falkenberg station) still rules
        // out German stations if the stop lies outside Germany.
        let country = stop_id.and_then(country);
        let abroad = country.is_none() && position.is_some_and(|p| !near_germany(p));
        let of_country = |s: &&Station| {
            country.as_ref().map_or_else(|| !(abroad && s.eva.starts_with(GERMANY)), |c| s.eva.starts_with(c.as_str()))
        };
        // A same-place station of one country is none of another's.
        let cache_key = match (&country, abroad) {
            (Some(c), _) => format!("{name} [{c}]"),
            (None, true) => format!("{name} [not {GERMANY}]"),
            (None, false) => name.to_owned(),
        };
        if let Some(hit) = lock(&self.stations).get(&cache_key) {
            return Ok(hit.clone());
        }
        let key = station_key(name);
        let mut found = None;
        let mut same_place_only: Option<Station> = None;
        for pattern in station_patterns(name, stop_id) {
            let xml = match self.get(&format!("/station/{}", urlencode(&pattern))).await {
                Ok(Some(xml)) => xml,
                Ok(None) => continue,
                // Patterns tried only for something better than a station of
                // the same place: that one stands, not kept, so the next
                // lookup asks again.
                Err(e) => match same_place_only {
                    Some(station) => {
                        tracing::warn!(name, "DB station lookup for {pattern}: {e:#}; taking {} for now", station.name);
                        return Ok(Some(station));
                    }
                    None => return Err(e),
                },
            };
            let candidates = parse_stations(&xml)?;
            // The station the stop id's EVA number names, if it is of the
            // place; else prefer the exact name (searching "Fulda" also
            // matches "Fulda-Horas"), then the station under DB's spelling
            // ("Kolding st" for "Kolding St."); a station of the same place
            // only if no pattern finds any: searching "Padborg St." finds
            // only the bus stop "Padborg St. (togbus)", "Padborg" the station.
            let pick = candidates
                .iter()
                .find(|s| s.eva == pattern && same_place(&s.name, name))
                .or_else(|| candidates.iter().find(|s| s.name == pattern))
                .or_else(|| candidates.iter().find(|s| station_key(&s.name) == key));
            if let Some(station) = pick {
                found = Some(station.clone());
                break;
            }
            if same_place_only.is_none() {
                same_place_only = candidates.iter().filter(of_country).find(|s| same_place(&s.name, name)).cloned();
            }
        }
        let found = found.or(same_place_only);
        lock(&self.stations).insert(cache_key.clone(), found.clone());
        if let Some(dir) = &self.cache_dir {
            let append = || -> Result<()> {
                use std::io::Write;
                std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
                let path = dir.join(STATION_CACHE);
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .with_context(|| format!("opening {}", path.display()))?;
                let (eva, db_name) = found.as_ref().map_or(("", ""), |s| (s.eva.as_str(), s.name.as_str()));
                // One write per line: appends of concurrent searches don't interleave.
                file.write_all(format!("{cache_key}\t{eva}\t{db_name}\n").as_bytes())
                    .with_context(|| format!("writing {}", path.display()))
            };
            if let Err(e) = append() {
                tracing::warn!(name, "not cached: {e:#}");
            }
        }
        Ok(found)
    }

    /// Planned board for one hour (`slot` = "YYMMDD/HH"), its visits keyed by
    /// their id (`"<run>-<YYMMDDHHmm>-<seq>"`), cached on disk: plans for a
    /// day are fixed, changes come separately.
    async fn plan(&self, eva: &str, slot: &str) -> Result<Vec<(String, Visit)>> {
        let file =
            self.cache_dir.as_ref().map(|d| d.join("db-plan").join(format!("{eva}_{}.xml", slot.replace('/', "_"))));
        let cached = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
        let xml = if let Some(xml) = cached {
            Some(xml)
        } else {
            let xml = self.get(&format!("/plan/{eva}/{slot}")).await?;
            if let (Some(xml), Some(file)) = (&xml, &file)
                && let Err(e) = crate::cache::write_atomic(file, xml)
            {
                tracing::warn!(eva, slot, "not cached: {e:#}");
            }
            xml
        };
        Ok(match xml {
            Some(xml) => parse_visits(&xml)?,
            None => Vec::new(),
        })
    }

    /// All known changes at a station, keyed by visit id. Live; never cached.
    async fn changes(&self, eva: &str) -> Result<HashMap<String, Visit>> {
        Ok(match self.get(&format!("/fchg/{eva}")).await? {
            Some(xml) => parse_visits(&xml)?.into_iter().collect(),
            None => HashMap::new(),
        })
    }

    /// Trains at `eva` during the given hours, with live changes applied.
    /// Also returns which product classes the board covers per hour: none
    /// abroad, where DB's board lists only its own trains (Odense st, Kolding
    /// st: RJ, ECE and the ICs to Germany, not DSB's ICs). `seen` gets each
    /// hour's planned trains (changes applied) as its board comes.
    /// German stations come from OpenBoards, others from Timetables.
    /// OpenBoards refusing the credentials is an error (`Refused`), for every
    /// German station from then on: Timetables boards a station's own EVA
    /// alone, without its interchange area's trains (München Hbf's to
    /// Tutzing), so it is no stand-in.
    pub async fn visits(
        &self,
        eva: &str,
        hours: &[Timestamp],
        seen: &(dyn Fn(Timestamp, &[Visit]) + Sync),
    ) -> Result<(Vec<Visit>, Coverage)> {
        if eva.starts_with("80") {
            self.openboards_board_of(eva, hours, seen).await
        } else {
            Ok((self.timetables_visits(eva, hours, seen).await?, Coverage::default()))
        }
    }

    /// A German station's board, from OpenBoards unless it refused
    /// (`OpenBoardsRefused`).
    async fn openboards_board_of(
        &self,
        eva: &str,
        hours: &[Timestamp],
        seen: &(dyn Fn(Timestamp, &[Visit]) + Sync),
    ) -> Result<(Vec<Visit>, Coverage)> {
        if self.openboards_refused.load(Ordering::Relaxed) {
            return Err(anyhow::Error::msg(OpenBoardsRefused));
        }
        match self.openboards_visits(eva, hours, seen).await {
            Err(e) if e.downcast_ref::<Refused>().is_some() => {
                self.openboards_refused.store(true, Ordering::Relaxed);
                Err(e.context(OpenBoardsRefused))
            }
            answer => answer,
        }
    }

    async fn timetables_visits(
        &self,
        eva: &str,
        hours: &[Timestamp],
        seen: &(dyn Fn(Timestamp, &[Visit]) + Sync),
    ) -> Result<Vec<Visit>> {
        let changes = self.changes(eva).await?;
        let mut by_id: HashMap<String, Visit> = HashMap::new();
        for hour in hours {
            let slot = slot(*hour);
            let (mut ids, mut visits) = (Vec::new(), Vec::new());
            for (id, mut visit) in self.plan(eva, &slot).await? {
                if let Some(change) = changes.get(&id) {
                    visit.merge(change);
                }
                ids.push(id);
                visits.push(visit);
            }
            seen(*hour, &visits);
            by_id.extend(ids.into_iter().zip(visits));
        }
        // Trains added after planning (diversions, extra trains) come with full data.
        for (id, change) in changes {
            if change.number.is_none() || by_id.contains_key(&id) {
                continue;
            }
            let in_hours = [&change.arrival, &change.departure]
                .into_iter()
                .flatten()
                .filter_map(|e| e.planned)
                .any(|t| hours.iter().any(|h| slot(*h) == slot(t)));
            if in_hours {
                by_id.insert(id, change);
            }
        }
        Ok(by_id.into_values().collect())
    }

    /// OpenBoards' departures and arrivals of each hour, planned and live in
    /// one. A class the API cut short (50 trains an hour) isn't covered.
    /// Unlike Timetables' plan, an hour's board lists only the half planned
    /// in it (ICE 626 at Frankfurt Hbf arrives 15:58, departs 16:08), so the
    /// arrivals of the hour before and departures of the hour after are asked
    /// too, for the visits at the edges.
    async fn openboards_visits(
        &self,
        eva: &str,
        hours: &[Timestamp],
        seen: &(dyn Fn(Timestamp, &[Visit]) + Sync),
    ) -> Result<(Vec<Visit>, Coverage)> {
        use openboards::Board::{Arrivals, Departures};
        let wanted: Vec<i64> = hours.iter().map(|&h| utc_hour(h)).collect();
        let neighbour = |h: Timestamp, hours: i64| {
            let t = h.checked_add(jiff::SignedDuration::from_hours(hours)).ok()?;
            (!wanted.contains(&utc_hour(t))).then_some(t)
        };
        let mut asks: Vec<(openboards::Board, Timestamp)> = Vec::new();
        for &hour in hours {
            asks.extend(neighbour(hour, -1).map(|t| (Arrivals, t)));
            asks.extend([(Departures, hour), (Arrivals, hour)]);
            asks.extend(neighbour(hour, 1).map(|t| (Departures, t)));
        }
        let fetches = asks.iter().map(|&(board, hour)| async move {
            let window = openboards::hour_window(hour)?;
            self.openboards_board(eva, board, window).await.with_context(|| format!("{board:?} {eva}"))
        });
        let answers: Vec<Option<openboards::Answer>> = futures::future::try_join_all(fetches).await?;
        // An answer without a board (404, a window over a week past) isn't one.
        if answers.iter().any(Option::is_some) {
            self.boarded.store(true, Ordering::Relaxed);
        }

        let mut halves = Vec::new();
        let mut coverage = Coverage::default();
        let mut cut: Vec<(i64, ProductClass)> = Vec::new();
        for (&(_, hour), answer) in asks.iter().zip(answers) {
            let Some(answer) = answer else { continue };
            if wanted.contains(&utc_hour(hour)) {
                coverage.0.extend(answer.visits.iter().filter_map(|v| Some((utc_hour(hour), v.class?))));
                cut.extend(answer.cut.iter().map(|&c| (utc_hour(hour), c)));
            }
            halves.extend(answer.visits);
        }
        coverage.0.retain(|entry| !cut.contains(entry));
        coverage.0.sort();
        coverage.0.dedup();
        let hour_of = |e: &Option<Event>| e.as_ref().and_then(|e| e.planned).map(utc_hour);
        let in_hour = |v: &Visit, h: i64| hour_of(&v.arrival) == Some(h) || hour_of(&v.departure) == Some(h);
        let visits: Vec<Visit> =
            openboards::pair(halves).into_iter().filter(|v| wanted.iter().any(|&h| in_hour(v, h))).collect();
        for &hour in hours {
            let at_hour: Vec<Visit> = visits.iter().filter(|v| in_hour(v, utc_hour(hour))).cloned().collect();
            seen(hour, &at_hour);
        }
        Ok((visits, coverage))
    }

    /// `board` of `eva` for `window`; a window cut short (50 trains of a
    /// type) is asked again in halves, down to `MIN_OPENBOARDS_WINDOW`, so
    /// no train's other half is missing for it. `cut` holds what is still cut
    /// then. `None`: no board (404).
    async fn openboards_board(
        &self,
        eva: &str,
        board: openboards::Board,
        window: (Timestamp, Timestamp),
    ) -> Result<Option<openboards::Answer>> {
        let mut whole = openboards::Answer { visits: Vec::new(), cut: Vec::new() };
        let mut windows = vec![window];
        let mut asked = false;
        while let Some((start, end)) = windows.pop() {
            let Some(json) = self.post(board, &openboards::request(eva, start, end)).await? else {
                continue;
            };
            asked = true;
            let answer = openboards::parse(&json, board, (start, end))?;
            let span = end.duration_since(start);
            if !answer.cut.is_empty() && span > MIN_OPENBOARDS_WINDOW {
                let middle = start.checked_add(span.checked_div(2).context("no window")?)?;
                windows.extend([(start, middle), (middle, end)]);
                continue;
            }
            whole.visits.extend(answer.visits);
            whole.cut.extend(answer.cut);
        }
        Ok(asked.then_some(whole))
    }
}

/// The API refused the credentials (401/403).
#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("credentials refused")
    }
}

/// OpenBoards refused the credentials: a German station has no board
/// (`Db::visits`). Timetables refusing them is a `Refused` alone.
#[derive(Debug)]
pub struct OpenBoardsRefused;

impl std::fmt::Display for OpenBoardsRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpenBoards refused the credentials")
    }
}

fn parse_station_cache(text: &str) -> HashMap<String, Option<Station>> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let (name, eva, db_name) = (fields.next()?, fields.next()?, fields.next()?);
            // Entries from before the rail filter may name bus stops: look those up again.
            if !eva.is_empty() && !is_rail_eva(eva) {
                return None;
            }
            let station = (!eva.is_empty()).then(|| Station { eva: eva.to_owned(), name: db_name.to_owned() });
            Some((name.to_owned(), station))
        })
        .collect()
}

/// (UTC hour, class) pairs a fetched board contains: if a board lists trains of
/// a class for an hour, a train of that class missing from it does not call there.
/// Not keyed by `slot`: the night clocks go back, one slot spans two UTC hours.
#[derive(Debug, Clone, Default)]
pub struct Coverage(Vec<(i64, ProductClass)>);

impl Coverage {
    pub fn covers(&self, at: Timestamp, class: ProductClass) -> bool {
        let hour = utc_hour(at);
        self.0.iter().any(|&(h, c)| h == hour && c == class)
    }

    /// Coverage of the given (time, class) pairs: a board's trains.
    pub fn of(entries: &[(Timestamp, ProductClass)]) -> Self {
        Self(entries.iter().map(|&(t, c)| (utc_hour(t), c)).collect())
    }

    /// Without the classes by the hour that only the `moved` trains showed,
    /// as they went to another board: those `kept` still cover theirs.
    pub fn drop_moved(&mut self, moved: &[Visit], kept: &[Visit]) {
        let listed = |visits: &[Visit]| -> Vec<(i64, ProductClass)> {
            let mut out = Vec::new();
            for v in visits {
                let Some(class) = v.class else { continue };
                let hours = [&v.arrival, &v.departure].into_iter().flatten().filter_map(|e| e.planned.map(utc_hour));
                out.extend(hours.map(|h| (h, class)));
            }
            out
        };
        let (moved, kept) = (listed(moved), listed(kept));
        self.0.retain(|entry| !moved.contains(entry) || kept.contains(entry));
    }
}

/// Hours since the epoch, the UTC hour `t` falls in.
pub fn utc_hour(t: Timestamp) -> i64 {
    t.as_second().div_euclid(3600)
}

/// "YYMMDD/HH" in German local time, the API's hour slot format.
pub fn slot(t: Timestamp) -> String {
    zone::berlin().to_datetime(t).strftime("%y%m%d/%H").to_string()
}

/// A train run as both APIs name it: its number and the planned start of the
/// run (`YYMMDDHHmm`, German local time). Timetables' run ids differ from
/// OpenBoards' journey ids, so a train boarded through both (Flensburg on
/// OpenBoards, Kolding on Timetables) is one run only by this.
pub fn trip_key(number: u32, start: &str) -> String {
    format!("{number}@{start}")
}

/// Candidate search patterns for the DB station search, best first.
fn station_patterns(name: &str, stop_id: Option<&str>) -> Vec<String> {
    let mut patterns = Vec::new();
    if let Some(eva) = stop_id.and_then(embedded_eva) {
        patterns.push(eva);
    }
    let base = name.replace(", Hauptbahnhof", " Hbf").replace(" Hauptbahnhof", " Hbf").replace(", Bahnhof", "");
    let base = base.replace("Südbahnhof", "Süd");
    let base = base.strip_suffix(" Bahnhof").unwrap_or(&base).to_owned();
    patterns.push(base.replace(" (", "(").replace(") ", ")"));
    // DB abbreviates and keeps the space after the bracket in some names:
    // "Frankfurt (Main) Flughafen Fernbahnhof" is "Frankfurt(M) Flughafen Fernbf".
    let short = base.replace(" (", "(").replace("(Main)", "(M)").replace("Fernbahnhof", "Fernbf");
    if !patterns.contains(&short) {
        patterns.push(short);
    }
    if !patterns.iter().any(|p| p == name) {
        patterns.push(name.to_owned());
    }
    // DB spells the word for station differently ("Kolding st", "Emmaboda").
    if let Some(stem) = without_station_word(name).filter(|stem| !patterns.iter().any(|p| p == stem)) {
        patterns.push(stem.to_owned());
    }
    patterns
}

/// `name` without a last word meaning "station": "Kolding" for "Kolding St.".
fn without_station_word(name: &str) -> Option<&str> {
    let (stem, last) = name.trim().trim_end_matches('.').rsplit_once(' ')?;
    let stem = stem.trim_end();
    (!stem.is_empty() && STATION_WORDS.contains(&fold(last).as_str())).then_some(stem)
}

/// Lowercase ASCII-ish form so that "Koebenhavn H" and "København H" compare equal.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        match c {
            'ä' | 'æ' => out.push_str("ae"),
            'ö' | 'ø' => out.push_str("oe"),
            'ü' => out.push_str("ue"),
            'å' => out.push_str("aa"),
            'ß' => out.push_str("ss"),
            c if c.is_alphanumeric() => out.push(c),
            _ => out.push(' '),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A station's name as feeds agree on it: folded, without words for
/// "station" ("Landskrona St.", "Emmaboda station", "Karlshamn Resecentrum")
/// and with the central station as "C" ("Malmö Centralstation", "Göteborg
/// Central").
pub fn station_key(name: &str) -> String {
    let folded = fold(name);
    let mut key = folded.as_str();
    for word in STATION_WORDS {
        key = key.strip_suffix(word).and_then(|k| k.strip_suffix(' ')).unwrap_or(key);
    }
    let central = [" centralstation", " centralen", " central"].iter().find_map(|s| key.strip_suffix(s));
    central.map_or_else(|| key.to_owned(), |base| format!("{base} c"))
}

/// Guards against wrong EVA guesses: the DB name must contain the place's first word or vice versa.
pub fn same_place(db_name: &str, place_name: &str) -> bool {
    let (db, place) = (fold(db_name), fold(place_name));
    let first = |s: &str| s.split_whitespace().next().map(str::to_owned).unwrap_or_default();
    let (db_first, place_first) = (first(&db), first(&place));
    if db_first.is_empty() || place_first.is_empty() {
        return false;
    }
    db.contains(&place_first) || place.contains(&db_first)
}

/// German and many European stop ids end in the 7-digit UIC/EVA number (80xxxxx, 86xxxxx, …).
fn embedded_eva(stop_id: &str) -> Option<String> {
    uic(stop_id).filter(|n| n.starts_with('8'))
}

/// The 7-digit UIC number a stop id ends in, its first two digits the
/// country's code: Rejseplanen's Falkenberg is dk-rejseplanen_000007401579.
fn uic(stop_id: &str) -> Option<String> {
    let digits = stop_id.rsplit(|c: char| !c.is_ascii_digit()).next()?.trim_start_matches('0');
    (digits.len() == 7).then(|| digits.to_owned())
}

/// The country code (UIC's first two digits) a stop id names: by its UIC
/// number, or the start of Trafiklab's id, which is its UIC code padded to 9
/// digits (Falkenberg se-Trafiklab_740001579, Kolding st
/// se-Trafiklab_860000083; every Trafiklab stop seen is numbered so).
fn country(stop_id: &str) -> Option<String> {
    stop_id
        .strip_prefix("se-Trafiklab_")
        .map(str::to_owned)
        .or_else(|| uic(stop_id))
        .and_then(|n| n.get(..2).map(str::to_owned))
}

/// UIC's country code for Germany, DB's own stations' numbers.
const GERMANY: &str = "80";

/// Whether a position (latitude, longitude) lies within the box around
/// Germany (47.27–55.06° N, 5.87–15.04° E). Outside, a stop is no German
/// station: Falkenberg station (Sweden) is at 56.92° N.
fn near_germany((lat, lon): (f64, f64)) -> bool {
    (47.27..=55.06).contains(&lat) && (5.87..=15.04).contains(&lon)
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'(' | b')' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Rail stations have 7-digit UIC/EVA numbers (80xxxxx in Germany, 8yxxxxx
/// abroad); the station search also returns bus stops with other numbers.
fn is_rail_eva(eva: &str) -> bool {
    eva.len() == 7 && eva.starts_with('8') && eva.bytes().all(|b| b.is_ascii_digit())
}

fn parse_stations(xml: &str) -> Result<Vec<Station>> {
    let doc = roxmltree::Document::parse(xml).context("parsing station XML")?;
    Ok(doc
        .descendants()
        .filter(|n| n.has_tag_name("station"))
        .filter_map(|n| Some(Station { eva: n.attribute("eva")?.to_owned(), name: n.attribute("name")?.to_owned() }))
        .filter(|s| is_rail_eva(&s.eva))
        .collect())
}

fn parse_time(s: &str) -> Option<Timestamp> {
    zone::earliest(&zone::berlin(), DateTime::strptime("%y%m%d%H%M", s).ok()?)
}

/// Product class of a timetable's `f` attribute; codes other than F, N and S
/// are logged and dropped, so the category decides.
fn product_class(f: &str) -> Option<ProductClass> {
    match f {
        "F" => Some(ProductClass::LongDistance),
        "N" => Some(ProductClass::Regional),
        "S" => Some(ProductClass::SBahn),
        _ => {
            tracing::debug!("DB: unknown product class {f:?}");
            None
        }
    }
}

fn parse_event(n: roxmltree::Node<'_, '_>) -> Event {
    let path =
        |a: &str| n.attribute(a).map(|p| p.split('|').filter(|s| !s.is_empty()).map(str::to_owned).collect::<Vec<_>>());
    Event {
        planned: n.attribute("pt").and_then(parse_time),
        changed: n.attribute("ct").and_then(parse_time),
        cancelled: n.attribute("cs") == Some("c"),
        hidden: Some(n.attribute("hi") == Some("1")),
        planned_path: path("ppth").unwrap_or_default(),
        changed_path: path("cpth"),
    }
}

/// `<s>` elements of a plan or change document, keyed by their id
/// (`"<run>-<YYMMDDHHmm>-<seq>"`).
fn parse_visits(xml: &str) -> Result<Vec<(String, Visit)>> {
    let doc = roxmltree::Document::parse(xml).context("parsing timetable XML")?;
    Ok(doc
        .descendants()
        .filter(|n| n.has_tag_name("s"))
        .filter_map(|s| {
            let id = s.attribute("id")?;
            let (run_start, seq) = id.rsplit_once('-')?;
            let mut visit = Visit { seq: seq.parse().ok()?, ..Visit::default() };
            for child in s.children().filter(roxmltree::Node::is_element) {
                match child.tag_name().name() {
                    "tl" => {
                        visit.number = child.attribute("n").and_then(|n| n.parse().ok());
                        visit.category = child.attribute("c").map(str::to_owned);
                        // FlixTrain and some foreign trains come without a class.
                        visit.class = child.attribute("f").and_then(product_class).or_else(|| {
                            visit
                                .category
                                .as_deref()
                                .filter(|c| crate::timetable::is_long_distance(c))
                                .map(|_| ProductClass::LongDistance)
                        });
                    }
                    "ar" | "dp" => {
                        if visit.line.is_none() {
                            visit.line = child.attribute("l").filter(|l| !l.is_empty()).map(str::to_owned);
                        }
                        let event = Some(parse_event(child));
                        if child.tag_name().name() == "ar" {
                            visit.arrival = event;
                        } else {
                            visit.departure = event;
                        }
                    }
                    _ => {}
                }
            }
            // Timetables lists an arrival wherever the train comes from somewhere.
            visit.starts = visit.departure.is_some() && visit.arrival.is_none();
            // A change without train data (no number) keeps its run: it only
            // amends the plan's visit of the same id.
            visit.trip = match (visit.number, run_start.rsplit_once('-')) {
                (Some(number), Some((_, start))) => trip_key(number, start),
                _ => run_start.to_owned(),
            };
            Some((id.to_owned(), visit))
        })
        .collect())
}

#[cfg(test)]
#[path = "db_tests.rs"]
mod tests;
