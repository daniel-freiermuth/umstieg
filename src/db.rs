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

use crate::board::{Coverage, Event, STATION_WORDS, Visit, fold, same_place, station_key, trip_key, utc_hour};
use crate::db_stations;
use crate::openboards;
use crate::plan::Stop;
use crate::sync::lock;
use crate::timetable::{Ask, Board, BoardSource, Ident, Identified, ProductClass, Spot, Unboarded};
use crate::zone;

/// The DB API Marketplace (`--db-api` overrides it): Timetables under
/// `TIMETABLES`, OpenBoards under `OPENBOARDS`.
pub const API: &str = "https://apis.deutschebahn.com/db-api-marketplace/apis";
/// The Timetables API under `API`: foreign stations' boards, lookups of
/// stations neither the table (`db_stations`) nor OpenBoards' answers have.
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
/// The warning when Timetables refuses the credentials: stations neither the
/// table nor OpenBoards' answers have then aren't found (`Db::search`).
pub const TIMETABLES_REFUSED: &str = "DB Timetables refused the credentials (DB takes no new subscriptions to it): \
    stations missing from the built-in list (abroad, or other operators') aren't looked up there, so they may get no \
    DB boards";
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
    /// Timetables refused the credentials for a station lookup: it isn't
    /// asked for another (`search`).
    timetables_refused: AtomicBool,
    /// Some station's board came (`visits`).
    boarded: AtomicBool,
    credentials: Credentials,
    timetables_limits: Limits,
    openboards_limits: Limits,
    cache_dir: Option<PathBuf>,
    stations: Mutex<HashMap<String, Option<Station>>>,
    /// EVA numbers by name of the stations on the routes of OpenBoards'
    /// trains so far that the station table lacks (`openboards::Answer`).
    route_stations: Mutex<HashMap<String, String>>,
    requests: AtomicUsize,
    /// Time spent waiting for the per-minute quota.
    waited: Mutex<Duration>,
    /// The end of the quota wait going on, if one is.
    waiting_until: Mutex<Option<Instant>>,
}

/// DB's boards: German stations and those DB knows abroad, its trains'
/// routes naming stations as the station table does, those it lacks as DB does.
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
    /// aren't DB's. Timetables refusing the credentials won't find it later
    /// in the search either, nor give its board: unavailable, not failing, so
    /// it keeps no other source's station from its board (Rejseplanen's).
    fn identify<'a>(&'a self, place: Spot<'a>) -> BoxFuture<'a, Identified> {
        Box::pin(async move {
            if place.tz.is_some_and(|tz| tz != TIME_ZONE) {
                return Identified::Not;
            }
            match self.resolve(place.name, place.stop_id, place.position).await {
                Ok(Some(station)) => {
                    let name = db_stations::name_of(&station.eva, &station.name).to_owned();
                    Identified::Found(Ident { source: SOURCE, id: station.eva, name: Some(name) })
                }
                Ok(None) if place.name_only() => Identified::Missing(format!("DB has no station named {}", place.name)),
                Ok(None) => Identified::Not,
                Err(e) if e.downcast_ref::<Refused>().is_some() => {
                    Identified::Unavailable(TIMETABLES_REFUSED.to_owned())
                }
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
            timetables_refused: AtomicBool::new(false),
            boarded: AtomicBool::new(false),
            credentials,
            timetables_limits: Limits::new(REQUESTS_PER_MINUTE, QUOTA_WINDOW, true),
            openboards_limits: Limits::new(OPENBOARDS_BURST, BURST_WINDOW, false),
            cache_dir,
            stations: Mutex::new(stations),
            route_stations: Mutex::new(HashMap::new()),
            requests: AtomicUsize::new(0),
            waited: Mutex::new(Duration::ZERO),
            waiting_until: Mutex::new(None),
        })
    }

    /// Whether a German station's board came: without, every train in Germany
    /// comes from the planners. OpenBoards refusing the credentials leaves
    /// German stations without; Timetables refusing them, those the station
    /// table lacks, as they then get no EVA. A foreign station's board
    /// (Timetables') lists DB's own trains only and doesn't count.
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
        self.send(&self.timetables_limits, None, "GET", &url, request).await
    }

    /// Timetables' station search for `pattern`, unless it refused the
    /// credentials for one before (`Refused`).
    async fn search(&self, pattern: &str) -> Result<Option<String>> {
        let url = format!("{}/station/{}", self.timetables, urlencode(pattern));
        let request = || self.http.get(&url).header("Accept", "application/xml");
        self.send(&self.timetables_limits, Some(&self.timetables_refused), "GET", &url, request).await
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
        self.send(&self.openboards_limits, None, "POST", &url, request).await
    }

    /// Sends `request` with the credentials; `Ok(None)` for 404. Retries resets, 429 and 5xx.
    /// `refused`, if given, is set once the credentials are refused (`Refused`);
    /// requests given it aren't sent from then on, but fail as refused. It is
    /// set and read holding a permit, so of requests made at once only those
    /// out already are sent, and the others take none of the quota.
    async fn send(
        &self,
        limits: &Limits,
        refused: Option<&AtomicBool>,
        method: &str,
        url: &str,
        request: impl Fn() -> reqwest::RequestBuilder,
    ) -> Result<Option<String>> {
        let _permit = limits.permits.acquire().await?;
        let mut attempt: u32 = 0;
        loop {
            if refused.is_some_and(|r| r.load(Ordering::Relaxed)) {
                return Err(anyhow::Error::msg(Refused));
            }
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
            let unauthorized = status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN;
            if let Some(refused) = refused.filter(|_| unauthorized) {
                refused.store(true, Ordering::Relaxed);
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
                return Err(if unauthorized { error.context(Refused) } else { error });
            }
            return Ok(Some(body));
        }
    }

    /// Map a station known by name (and maybe a foreign stop id and its
    /// position) to a DB station: from the station table, else, a name alone,
    /// by OpenBoards' answers so far, else by Timetables' station search.
    pub async fn resolve(
        &self,
        name: &str,
        stop_id: Option<&str>,
        position: Option<(f64, f64)>,
    ) -> Result<Option<Station>> {
        // Before the cache, which may hold what the search took a bare name
        // for: Munich's "Laim" for Laimach Regionalmuseum (8102044).
        if let Some(station) = known_station(name, stop_id, position) {
            return Ok(Some(station));
        }
        // After the table: an answer's "Berlin Hbf" may be 8098160, a part of
        // it. Before the cache, which may hold that Timetables lacks the name.
        if stop_id.is_none()
            && position.is_none()
            && let Some(eva) = lock(&self.route_stations).get(name)
        {
            return Ok(Some(Station { eva: eva.clone(), name: name.to_owned() }));
        }
        // A station of the same place must be of the stop's country, as its
        // id's UIC number names it: DB's only Falkenberg is Falkenberg(Elster)
        // (8010103), not Rejseplanen's Swedish one (dk-rejseplanen_000007401579).
        // DB numbers foreign stations by their country's code too (Padborg
        // 8601899). By name, DB may number a station across a border
        // otherwise, so the name's matches stand. But no German station is a
        // stop's that lies outside Germany, by whatever name and whether its
        // id names a country or not (Entur's no-Entur_NSR:Quay:109089,
        // Falkenberg station): DB's search has only DB's Husum for
        // Copenhagen's Husum St. Nor is a station of the table, all of them
        // in Germany, a stop's whose id is another country's: Westendorf in
        // Tirol lies in the box around Germany. Others numbered as German
        // stand there: DB's own in Switzerland, Basel Bad Bf (8000026).
        let country = stop_id.and_then(country);
        let foreign = stop_id.and_then(db_stations::foreign_country);
        let abroad = position.is_some_and(|p| !near_germany(p));
        let of_country = |s: &&Station| country.as_ref().is_none_or(|c| s.eva.starts_with(c.as_str()));
        // A same-place station of one country is none of another's. (Those
        // cached as "[not 80]" may be German ones of the very name.)
        let of = country.as_ref().map(|c| format!(" [{c}]")).unwrap_or_default();
        let of_foreign = foreign.map(|c| format!(" [{c}]")).unwrap_or_default();
        let cache_key = format!("{name}{of}{of_foreign}{}", if abroad { " [abroad]" } else { "" });
        if let Some(hit) = lock(&self.stations).get(&cache_key) {
            return Ok(hit.clone());
        }
        let key = station_key(name);
        let mut found = None;
        let mut same_place_only: Option<Station> = None;
        for pattern in station_patterns(name, stop_id) {
            let xml = match self.search(&pattern).await {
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
            let mut candidates = parse_stations(&xml)?;
            candidates.retain(|s| !(abroad && s.eva.starts_with(GERMANY)));
            candidates.retain(|s| foreign.is_none() || db_stations::by_eva(&s.eva).is_none());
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
    /// day are fixed, changes come separately. Only a plan that parses is
    /// stored, and a stored one that doesn't is asked again.
    async fn plan(&self, eva: &str, slot: &str) -> Result<Vec<(String, Visit)>> {
        let file =
            self.cache_dir.as_ref().map(|d| d.join("db-plan").join(format!("{eva}_{}.xml", slot.replace('/', "_"))));
        if let Some(xml) = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()) {
            match parse_visits(&xml) {
                Ok(visits) => return Ok(visits),
                Err(e) => tracing::warn!(eva, slot, "cached plan unusable, asking again: {e:#}"),
            }
        }
        let Some(xml) = self.get(&format!("/plan/{eva}/{slot}")).await? else { return Ok(Vec::new()) };
        let visits = parse_visits(&xml)?;
        if let Some(file) = &file
            && let Err(e) = crate::cache::write_atomic(file, &xml)
        {
            tracing::warn!(eva, slot, "not cached: {e:#}");
        }
        Ok(visits)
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
        let mut covered: Vec<(i64, ProductClass)> = Vec::new();
        let mut cut: Vec<(i64, ProductClass)> = Vec::new();
        for (&(_, hour), answer) in asks.iter().zip(answers) {
            let Some(answer) = answer else { continue };
            // Only numbers the station search would give (`parse_stations`).
            lock(&self.route_stations).extend(answer.stations.into_iter().filter(|(_, eva)| is_rail_eva(eva)));
            if wanted.contains(&utc_hour(hour)) {
                covered.extend(answer.visits.iter().filter_map(|v| Some((utc_hour(hour), v.class?))));
                cut.extend(answer.cut.iter().map(|&c| (utc_hour(hour), c)));
            }
            halves.extend(answer.visits);
        }
        covered.retain(|entry| !cut.contains(entry));
        let coverage = Coverage::hours(covered);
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
        let mut whole = openboards::Answer { visits: Vec::new(), cut: Vec::new(), stations: Vec::new() };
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
            whole.stations.extend(answer.stations);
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

/// "YYMMDD/HH" in German local time, the API's hour slot format.
pub fn slot(t: Timestamp) -> String {
    zone::berlin().to_datetime(t).strftime("%y%m%d/%H").to_string()
}

/// The station table's station for a stop: the one its id names (by EVA
/// number, if it is of the place, or DHID), else the one of its name as DB
/// may spell it, unless its id or position is elsewhere.
fn known_station(name: &str, stop_id: Option<&str>, position: Option<(f64, f64)>) -> Option<Station> {
    let by_eva = || db_stations::by_eva(&stop_id.and_then(embedded_eva)?).filter(|s| same_place(s.name, name));
    let by_name = || {
        station_patterns(name, None)
            .iter()
            .find_map(|pattern| db_stations::by_name(pattern))
            .filter(|s| stop_id.is_none_or(|id| s.in_district_of(id)) && position.is_none_or(near_germany))
    };
    let station = by_eva().or_else(|| stop_id.and_then(db_stations::by_stop_id)).or_else(by_name)?;
    Some(Station { eva: station.eva.to_owned(), name: db_stations::name_of(station.eva, name).to_owned() })
}

/// The station's German DHID for a planner's stop: the one in its id, or, as a
/// neighbour's feed numbers German stations its own way (Singen is
/// "ch-opentransportdataswiss27_Parent8014558", Aachen Hbf "be-sncb_8015345"),
/// the station table's by name where the id's number is Germany's.
pub fn dhid(stop: &Stop) -> Option<&str> {
    db_stations::station_dhid(&stop.id).or_else(|| {
        country(&stop.id).filter(|code| code == GERMANY)?;
        let known = known_station(&stop.name, Some(&stop.id), stop.position)?;
        db_stations::by_eva(&known.eva).map(|s| s.dhid).filter(|dhid| !dhid.is_empty())
    })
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

/// Whether a station is a German one, if DB's number for it (`eva`, DB's own
/// or the station table's for a stop id's DHID) says so or, without one, its
/// position: outside the box around Germany it is none, inside it may be
/// either. Another number in a stop id doesn't tell: Flensburg's from
/// Rejseplanen's feed is Danish (dk-rejseplanen_000008600313).
pub fn is_german(eva: Option<&str>, position: Option<(f64, f64)>) -> Option<bool> {
    let abroad = || position.filter(|&p| !near_germany(p)).map(|_| false);
    eva.map(|eva| eva.starts_with(GERMANY)).or_else(abroad)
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

/// An arrival or departure, its paths naming the station table's stations as
/// the table does (`db_stations::name_of`; Timetables gives names only).
fn parse_event(n: roxmltree::Node<'_, '_>) -> Event {
    let known = |name: &str| db_stations::by_name(name).map_or(name, |s| s.name).to_owned();
    let path = |a: &str| n.attribute(a).map(|p| p.split('|').filter(|s| !s.is_empty()).map(known).collect::<Vec<_>>());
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
