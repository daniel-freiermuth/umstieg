//! Minimal client for the MOTIS routing API (as served by Transitous).

use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result, bail};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use tokio::sync::Semaphore;

use crate::board::fold;
use crate::cache::DiskCache;
use crate::sketch::{self, Sketch};
use crate::timetable::{Access, ProductClass};
use crate::zone;

/// Parallel requests against the API. Transitous is volunteer-run; keep it light.
const MAX_CONCURRENT_REQUESTS: usize = 2;
/// Attempts per request on 429 Too Many Requests and transport errors.
const MAX_ATTEMPTS: u32 = 4;
/// Around a center given for departures, stops this close count.
const CENTER_RADIUS_METERS: u32 = 200;
/// How long plan answers are reused from disk.
const PLAN_CACHE_TTL: std::time::Duration = std::time::Duration::from_mins(10);
/// First retry delay, doubled per attempt; tests don't wait seconds.
const BACKOFF: std::time::Duration =
    if cfg!(test) { std::time::Duration::from_millis(1) } else { std::time::Duration::from_secs(1) };
/// A request still unanswered after this is given up on.
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    pub name: String,
    pub stop_id: Option<String>,
    pub parent_id: Option<String>,
    pub tz: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub arrival: Option<Timestamp>,
    pub departure: Option<Timestamp>,
    pub scheduled_arrival: Option<Timestamp>,
    pub scheduled_departure: Option<Timestamp>,
    #[serde(default)]
    pub cancelled: bool,
    /// Whether passengers may board here (GTFS pickup type); `None` where
    /// the source says nothing (SJ).
    #[serde(default)]
    pub pickup_type: Option<Rule>,
    /// Whether passengers may alight here (GTFS drop-off type).
    #[serde(default)]
    pub dropoff_type: Option<Rule>,
}

impl Place {
    /// Station-level id: the parent station if known, otherwise the stop itself.
    pub fn station_id(&self) -> Option<&str> {
        self.parent_id.as_deref().or(self.stop_id.as_deref())
    }

    /// Whether boarding and alighting are allowed here, as far as the source
    /// says. Transitous says `NOT_ALLOWED` at 0.8% of the calls between a
    /// train's ends, on long-distance trains mostly: an ICE southwards may not
    /// be left at Hamburg-Harburg, Snälltåget's night train from Stockholm not
    /// boarded at Hamburg Hbf (Transitous, 21 Dec 2026).
    pub fn access(&self) -> Access {
        let allowed = |rule: Option<Rule>| rule.map(|r| r != Rule::NotAllowed);
        Access { board: allowed(self.pickup_type), alight: allowed(self.dropoff_type) }
    }
}

/// A GTFS pickup or drop-off rule as MOTIS gives it. Arranged ones (by
/// phone, with the driver) are allowed: a rule the program doesn't know
/// restricts nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Rule {
    NotAllowed,
    #[serde(other)]
    Normal,
}

/// MOTIS transport mode of a leg. Modes this program doesn't tell apart are
/// `Other`; EFA and SJ legs get theirs from their own product codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Mode {
    Walk,
    Tram,
    Subway,
    Metro,
    Ferry,
    Airplane,
    Bus,
    Coach,
    Rail,
    HighspeedRail,
    LongDistance,
    NightRail,
    RegionalFastRail,
    RegionalRail,
    Suburban,
    Funicular,
    AerialLift,
    CableCar,
    #[serde(other)]
    Other,
}

impl Mode {
    /// The API's name, e.g. `HIGHSPEED_RAIL`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Walk => "WALK",
            Self::Tram => "TRAM",
            Self::Subway => "SUBWAY",
            Self::Metro => "METRO",
            Self::Ferry => "FERRY",
            Self::Airplane => "AIRPLANE",
            Self::Bus => "BUS",
            Self::Coach => "COACH",
            Self::Rail => "RAIL",
            Self::HighspeedRail => "HIGHSPEED_RAIL",
            Self::LongDistance => "LONG_DISTANCE",
            Self::NightRail => "NIGHT_RAIL",
            Self::RegionalFastRail => "REGIONAL_FAST_RAIL",
            Self::RegionalRail => "REGIONAL_RAIL",
            Self::Suburban => "SUBURBAN",
            Self::Funicular => "FUNICULAR",
            Self::AerialLift => "AERIAL_LIFT",
            Self::CableCar => "CABLE_CAR",
            Self::Other => "OTHER",
        }
    }

    /// DB product class of trains of this mode; `None` for non-rail (and bare `RAIL`).
    pub const fn class(self) -> Option<ProductClass> {
        match self {
            Self::HighspeedRail | Self::LongDistance | Self::NightRail => Some(ProductClass::LongDistance),
            Self::RegionalFastRail | Self::RegionalRail => Some(ProductClass::Regional),
            Self::Suburban => Some(ProductClass::SBahn),
            _ => None,
        }
    }

    /// Whether it is a train of any kind.
    const fn is_train(self) -> bool {
        matches!(self, Self::Rail) || self.class().is_some()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Leg {
    pub mode: Mode,
    pub from: Place,
    pub to: Place,
    pub start_time: Timestamp,
    pub end_time: Timestamp,
    pub display_name: Option<String>,
    pub route_short_name: Option<String>,
    /// "Ø Göteborg-Halmstad-Helsingborg-Malmö-Købe": Entur's display name
    /// for trains without a number.
    pub route_long_name: Option<String>,
    pub trip_id: Option<String>,
    pub trip_short_name: Option<String>,
    pub headsign: Option<String>,
    pub agency_name: Option<String>,
    #[serde(default)]
    pub intermediate_stops: Vec<Place>,
    /// Where the trip starts (plan answers' `tripFrom`); `None` where the
    /// source doesn't say (stop times' rides, EFA, SJ).
    #[serde(default)]
    pub trip_from: Option<Place>,
}

impl Leg {
    /// Walking, cycling etc. have no trip.
    pub const fn is_transit(&self) -> bool {
        self.trip_id.is_some()
    }

    pub fn duration(&self) -> SignedDuration {
        self.end_time.duration_since(self.start_time)
    }

    /// "ICE 616", "RE7 (11174)", "RJ (384)", "Skånetrafiken 804 (1114)": feeds
    /// put line numbers or bare categories into the display name, so add the
    /// operator for bare numbers and the train number when it is missing. A
    /// line's long name (a list of places) gives way to the operator.
    pub fn label(&self) -> String {
        let base = [self.display_name.as_deref(), self.route_short_name.as_deref()]
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|s| !s.is_empty())
            .unwrap_or(self.mode.as_str());
        let long_name = self.route_long_name.as_deref().is_some_and(|l| l.trim() == base);
        let mut label = match &self.agency_name {
            Some(agency) if long_name => agency.clone(),
            Some(agency) if base.chars().all(|c| c.is_ascii_digit()) => format!("{agency} {base}"),
            _ => base.to_owned(),
        };
        if let Some(number) = self.train_number().map(|n| n.to_string()).filter(|n| !base.contains(n.as_str())) {
            label = format!("{label} ({number})");
        }
        label
    }

    /// Train number, e.g. 378 for "ICE 378" or "011174". Swedish trains have
    /// no trip name but their number as the route's ("1036"); a bus's bare
    /// route name is a line, not a number.
    pub fn train_number(&self) -> Option<u32> {
        let bare = || {
            let route =
                self.route_short_name.as_deref().filter(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit()));
            self.class().and(route)
        };
        let name = self.trip_short_name.as_deref().filter(|n| !n.is_empty()).or_else(bare)?;
        // Polish trains go by a pair of numbers, one per direction ("RL 97114/5"):
        // the train's is the first, not the other's last digit.
        let name = name.split('/').next().unwrap_or(name);
        let digits = name.rsplit(|c: char| !c.is_ascii_digit()).next()?;
        digits.parse().ok().filter(|&n| n > 0)
    }

    /// DB product class; `None` for non-rail.
    pub const fn class(&self) -> Option<ProductClass> {
        self.mode.class()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Itinerary {
    pub legs: Vec<Leg>,
}

#[derive(Deserialize)]
struct PlanResponse {
    itineraries: Vec<Itinerary>,
}

#[derive(Deserialize)]
struct GeocodeMatch {
    #[serde(rename = "type")]
    kind: String,
    name: String,
    id: String,
    lat: Option<f64>,
    lon: Option<f64>,
    #[serde(default)]
    modes: Vec<Mode>,
    #[serde(default)]
    areas: Vec<Area>,
}

/// Where a stop lies: country, county, municipality, …
#[derive(Deserialize)]
struct Area {
    name: String,
    /// The one to show with the stop's name (the municipality in Sweden).
    #[serde(default)]
    default: bool,
}

/// Words that name a station, not a place: "Mannheim Hbf", "Altona Bahnhof".
const STATION_WORDS: [&str; 6] = ["hbf", "hauptbahnhof", "bahnhof", "bf", "centralstation", "station"];
/// Words that join a town to its river or region: "Frankfurt am Main", "an der Oder".
const CONNECTING_WORDS: [&str; 6] = ["am", "an", "der", "im", "in", "ob"];

impl GeocodeMatch {
    /// Whether trains call there; a coach stop may be named "… train station".
    fn has_trains(&self) -> bool {
        self.modes.iter().any(|m| m.is_train())
    }

    /// Whether its name says it is a station: "Mannheim Hbf", "Malmö C".
    fn named_station(&self) -> bool {
        fold(&self.name).split(' ').any(|n| STATION_WORDS.contains(&n) || n == "c")
    }

    /// A station by its trains or its name.
    fn is_station(&self) -> bool {
        self.has_trains() || self.named_station()
    }
}

/// A stop to pick in the form: its name, Transitous id and where it lies
/// ("Ödeshögs kommun": two Markaryds are 200 km apart).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Suggestion {
    pub name: String,
    pub id: String,
    pub area: Option<String>,
}

/// A train at a stop, from the departures of a station.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopTime {
    pub place: Place,
    pub mode: Mode,
    pub trip_id: String,
    pub display_name: Option<String>,
    pub route_short_name: Option<String>,
    pub route_long_name: Option<String>,
    pub trip_short_name: Option<String>,
    pub headsign: Option<String>,
    pub agency_name: Option<String>,
    /// The stops after this one, if asked for (`fetchStops`).
    #[serde(default)]
    pub next_stops: Vec<Place>,
}

impl StopTime {
    /// The ride from here to the last of `next_stops`; `None` without any.
    pub fn onward(self) -> Option<Leg> {
        let mut stops = self.next_stops;
        let to = stops.pop()?;
        let start_time = self.place.departure.or(self.place.scheduled_departure)?;
        let end_time = to.arrival.or(to.scheduled_arrival)?;
        Some(Leg {
            mode: self.mode,
            from: self.place,
            to,
            start_time,
            end_time,
            display_name: self.display_name,
            route_short_name: self.route_short_name,
            route_long_name: self.route_long_name,
            trip_id: Some(self.trip_id),
            trip_short_name: self.trip_short_name,
            headsign: self.headsign,
            agency_name: self.agency_name,
            intermediate_stops: stops,
            trip_from: None,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StopTimesResponse {
    stop_times: Vec<StopTime>,
}

#[derive(Debug, Clone)]
pub struct Stop {
    pub id: String,
    pub name: String,
    pub position: Option<(f64, f64)>,
}

pub struct Motis {
    http: reqwest::Client,
    base: String,
    permits: Semaphore,
    disk: DiskCache,
    requests: AtomicUsize,
    sketch: Sketch,
}

impl Motis {
    pub fn new(base: &str, user_agent: &str) -> Result<Self> {
        Ok(Self {
            http: crate::http::client(user_agent, REQUEST_TIMEOUT)?,
            base: base.trim_end_matches('/').to_owned(),
            permits: Semaphore::new(MAX_CONCURRENT_REQUESTS),
            disk: DiskCache::new("motis", PLAN_CACHE_TTL),
            requests: AtomicUsize::new(0),
            sketch: Sketch::default(),
        })
    }

    /// This client, drawing the trains and stations of its answers on `sketch`.
    pub fn sketching(self, sketch: Sketch) -> Self {
        Self { sketch, ..self }
    }

    /// This client, asking again instead of reusing recent answers if `refresh`.
    pub fn refreshing(self, refresh: bool) -> Self {
        Self { disk: self.disk.refreshing(refresh), ..self }
    }

    /// Where the search this client asks for draws.
    pub const fn sketch(&self) -> &Sketch {
        &self.sketch
    }

    pub fn request_count(&self) -> usize {
        self.requests.load(Ordering::Relaxed)
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> Result<T> {
        let text = self.get_text(path, query).await?;
        serde_json::from_str(&text).with_context(|| format!("decoding {path}"))
    }

    /// Body of a GET, retrying 429 (honouring Retry-After) and transport errors.
    async fn get_text(&self, path: &str, query: &[(&str, String)]) -> Result<String> {
        let _permit = self.permits.acquire().await?;
        let url = format!("{}{}", self.base, path);
        for attempt in 1..=MAX_ATTEMPTS {
            let backoff = BACKOFF.saturating_mul(2_u32.saturating_pow(attempt));
            self.requests.fetch_add(1, Ordering::Relaxed);
            let sent_at = std::time::Instant::now();
            let sent = self.http.get(&url).query(query).send().await;
            let resp = match sent {
                Err(e) if attempt < MAX_ATTEMPTS => {
                    tracing::warn!(url, attempt, "Transitous: {e}; retrying in {backoff:?}");
                    tokio::time::sleep(backoff).await;
                    continue;
                }
                other => other.with_context(|| format!("GET {url}"))?,
            };
            let status = resp.status();
            tracing::debug!(url, ?query, %status, attempt, elapsed = ?sent_at.elapsed(), "Transitous");
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS && attempt < MAX_ATTEMPTS {
                let wait = resp
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok()?.parse().ok())
                    .map_or(backoff, std::time::Duration::from_secs);
                tracing::warn!(url, attempt, "Transitous: too many requests; retrying in {wait:?}");
                tokio::time::sleep(wait).await;
                continue;
            }
            if !status.is_success() {
                bail!("GET {url} failed: {status}");
            }
            match resp.text().await {
                Ok(text) => return Ok(text),
                Err(e) if attempt >= MAX_ATTEMPTS => return Err(e).with_context(|| format!("reading {url}")),
                Err(e) => tracing::warn!(url, attempt, "Transitous: reading the answer: {e}; retrying"),
            }
        }
        bail!("GET {url}: no attempts left")
    }

    /// Resolve free text to a stop whose name contains every place word of the
    /// text, spelled alike or alike but for accents ("Koln" for "Köln"), or
    /// whose town (its default area) does: Hamburg's stops go without the
    /// town ("Sternschanze (Messe)" for "Hamburg-Sternschanze"), but one word
    /// at least must be in the name. The geocoder can rank badly ("Bad
    /// Dürkheim Hbf" → Stuttgart "Hauptbahnhof"), so station words are also
    /// tried spelled differently, and stops with trains are preferred, then
    /// stations by name over bus stops.
    /// When text with connecting words ("Frankfurt am Main Hbf") finds no station,
    /// it is asked again without them, as the geocoder ranks badly with them and
    /// station names drop them ("Frankfurt(Main) Hbf"). That answer is taken only if
    /// it is a station whose name, apart from station words, is the place without
    /// them and nothing more: the qualifier alone fits other places
    /// ("Hanau-Steinheim (Main) Bahnhof"), and the geocoder names the stops the
    /// text finds differently ("Rottenburg (Neckar)").
    pub async fn stop(&self, text: &str) -> Result<Stop> {
        let (stop, queries) = self.find_stop(text).await?;
        stop.with_context(|| format!("no stop named like {text:?} found (tried: {})", queries.join(", ")))
    }

    /// [`Motis::stop`], with `None` (and the queries tried) when no stop fits:
    /// errors are only failures to ask.
    pub async fn find_stop(&self, text: &str) -> Result<(Option<Stop>, Vec<String>)> {
        let (folded, plain) = (fold(text), unaccented(text));
        let place: Vec<(&str, &str)> =
            folded.split(' ').zip(plain.split(' ')).filter(|(w, _)| !STATION_WORDS.contains(w)).collect();
        // Fitting, and whether only through its town: "Altona" in Hamburg
        // fits "Hamburg Altona", after "Hamburg-Altona" (hunter's review of
        // PR #177).
        let names_place = |m: &GeocodeMatch| {
            let spellings = |s: &str| (fold(s), unaccented(s));
            let has = |(folded, plain): &(String, String), (w, p): &(&str, &str)| {
                folded.split(' ').any(|n| n == *w) || plain.split(' ').any(|n| n == *p)
            };
            let name = spellings(&m.name);
            let town = spellings(m.areas.iter().find(|a| a.default).map_or("", |a| a.name.as_str()));
            let fits = place.iter().all(|word| has(&name, word) || has(&town, word))
                && place.iter().any(|word| has(&name, word));
            fits.then(|| !place.iter().all(|word| has(&name, word)))
        };
        let mut queries = stop_queries(text).to_vec();
        let mut found = self.first_fitting(&queries, names_place).await?;
        let connecting = |w: &&str| CONNECTING_WORDS.contains(&fold(w).as_str());
        if !found.as_ref().is_some_and(GeocodeMatch::is_station) && text.split_whitespace().any(|w| connecting(&w)) {
            let (full, full_plain): (Vec<&str>, Vec<&str>) = place.iter().copied().unzip();
            let (short, short_plain): (Vec<&str>, Vec<&str>) =
                place.iter().copied().filter(|(w, _)| !CONNECTING_WORDS.contains(w)).unzip();
            let names_only = |name: &str, place: &[&str]| {
                name.split(' ').filter(|n| !STATION_WORDS.contains(n)).eq(place.iter().copied())
            };
            // "Prien am Chiemsee" or "Frankfurt(Main) Hbf", not "Esslingen am Neckar, Oberessl. Bahnhof".
            let station_of_place = |m: &GeocodeMatch| {
                let (name, plain_name) = (fold(&m.name), unaccented(&m.name));
                m.is_station()
                    && [(&full, &full_plain), (&short, &short_plain)]
                        .iter()
                        .any(|(words, plain)| names_only(&name, words) || names_only(&plain_name, plain))
            };
            let station_of_place = |m: &GeocodeMatch| station_of_place(m).then_some(());
            let short_text = text.split_whitespace().filter(|w| !connecting(w)).collect::<Vec<_>>().join(" ");
            let short_queries = stop_queries(&short_text);
            let station = self.first_fitting(&short_queries, station_of_place).await?;
            queries.extend(short_queries);
            found = station.or(found);
        }
        Ok((found.map(|m| Stop { position: m.lat.zip(m.lon), id: m.id, name: m.name }), queries))
    }

    /// The first query's best answer that `fits` (`Some`, ranked by its
    /// value): in the geocoder's order, but stops with trains first, then
    /// stations by name, then by `fits`' rank.
    async fn first_fitting<K: Ord>(
        &self,
        queries: &[String],
        fits: impl Fn(&GeocodeMatch) -> Option<K>,
    ) -> Result<Option<GeocodeMatch>> {
        for query in queries {
            let matches: Vec<GeocodeMatch> =
                self.get("/api/v1/geocode", &[("text", query.clone()), ("type", "STOP".to_owned())]).await?;
            let mut fitting: Vec<(GeocodeMatch, K)> =
                matches.into_iter().filter(|m| m.kind == "STOP").filter_map(|m| fits(&m).map(|k| (m, k))).collect();
            fitting.sort_by(|(a, x), (b, y)| {
                (!a.has_trains(), !a.named_station(), x).cmp(&(!b.has_trains(), !b.named_station(), y))
            });
            if let Some((m, _)) = fitting.into_iter().next() {
                return Ok(Some(m));
            }
        }
        Ok(None)
    }

    /// Stops matching `text` for the form to pick from: stops with trains
    /// first, otherwise in the geocoder's order, one per name, at most eight.
    pub async fn suggest(&self, text: &str) -> Result<Vec<Suggestion>> {
        let mut matches: Vec<GeocodeMatch> =
            self.get("/api/v1/geocode", &[("text", text.to_owned()), ("type", "STOP".to_owned())]).await?;
        matches.retain(|m| m.kind == "STOP");
        matches.sort_by_key(|m| !m.has_trains());
        let mut found: Vec<Suggestion> = Vec::new();
        // One per station: feeds name it alike ("Hässleholm C", "Hässleholm
        // Central"); one name in two places is two.
        for m in matches {
            let area = m.areas.into_iter().find(|a| a.default).map(|a| a.name);
            let key = crate::board::station_key(&m.name);
            if found.iter().all(|s| crate::board::station_key(&s.name) != key || s.area != area) {
                found.push(Suggestion { name: m.name, id: m.id, area });
            }
        }
        found.truncate(8);
        Ok(found)
    }

    /// The stop `id` named `name`, as picked from [`Motis::suggest`]: the
    /// geocoder's answer for the name gives its position.
    pub async fn stop_by_id(&self, name: &str, id: &str) -> Result<Stop> {
        let matches: Vec<GeocodeMatch> =
            self.get("/api/v1/geocode", &[("text", name.to_owned()), ("type", "STOP".to_owned())]).await?;
        let m = matches
            .into_iter()
            .find(|m| m.id == id)
            .with_context(|| format!("Transitous no longer knows the station {name:?} ({id}); choose it again"))?;
        Ok(Stop { position: m.lat.zip(m.lon), id: m.id, name: m.name })
    }

    /// Pareto-optimal itineraries departing within `[time, time + window]`
    /// (MOTIS may pad with later ones). Their trains are drawn, answers from
    /// the cache too.
    pub async fn plan(&self, from: &str, to: &str, time: Timestamp, window: SignedDuration) -> Result<Vec<Itinerary>> {
        self.plan_query(&[
            ("fromPlace", from.to_owned()),
            ("toPlace", to.to_owned()),
            ("time", zone::utc_seconds(time)),
            ("searchWindow", window.as_secs().max(0).to_string()),
        ])
        .await
    }

    /// Pareto-optimal itineraries arriving within `[time − window, time]`
    /// (MOTIS may pad with earlier ones), as [`Self::plan`] otherwise.
    pub async fn plan_arriving(
        &self,
        from: &str,
        to: &str,
        time: Timestamp,
        window: SignedDuration,
    ) -> Result<Vec<Itinerary>> {
        self.plan_query(&[
            ("fromPlace", from.to_owned()),
            ("toPlace", to.to_owned()),
            ("time", zone::utc_seconds(time)),
            ("searchWindow", window.as_secs().max(0).to_string()),
            ("arriveBy", "true".to_owned()),
        ])
        .await
    }

    async fn plan_query(&self, query: &[(&str, String)]) -> Result<Vec<Itinerary>> {
        let key = format!("{}{query:?}", self.base);
        let text = self.disk.get_or_fetch(&key, self.get_text("/api/v5/plan", query)).await?;
        let resp: PlanResponse = serde_json::from_str(&text).context("decoding plan")?;
        self.sketch.draw_all(|| sketch::itineraries(&resp.itineraries));
        Ok(resp.itineraries)
    }

    /// Departures at `stop` (station-level id) from `time` on, at least `n`.
    pub async fn departures(&self, stop: &str, time: Timestamp, n: usize) -> Result<Vec<StopTime>> {
        let query = [("stopId", stop.to_owned()), ("time", zone::utc_seconds(time)), ("n", n.to_string())];
        let text = self
            .disk
            .get_or_fetch(&format!("{}stoptimes{query:?}", self.base), self.get_text("/api/v5/stoptimes", &query))
            .await?;
        let resp: StopTimesResponse = serde_json::from_str(&text).context("decoding stop times")?;
        Ok(resp.stop_times)
    }

    /// The trains leaving `stop` (a station-level id, else the station at
    /// `center`) from `from` until `until`, each up to its last stop. The
    /// station (`center`, else where the first train boards) and the trains are drawn.
    pub async fn onward(
        &self,
        stop: Option<&str>,
        center: Option<(f64, f64)>,
        from: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<Leg>> {
        let mut query: Vec<(&str, String)> = Vec::new();
        if let Some(stop) = stop {
            query.push(("stopId", stop.to_owned()));
        }
        if let Some((lat, lon)) = center {
            // A center needs a radius: the stops of the station there.
            query.extend([("center", format!("{lat},{lon}")), ("radius", CENTER_RADIUS_METERS.to_string())]);
        }
        query.extend([
            ("time", zone::utc_seconds(from)),
            ("window", until.duration_since(from).as_secs().max(0).to_string()),
            ("n", "1".to_owned()),
            ("fetchStops", "true".to_owned()),
        ]);
        let text = self
            .disk
            .get_or_fetch(&format!("{}stoptimes{query:?}", self.base), self.get_text("/api/v5/stoptimes", &query))
            .await?;
        let resp: StopTimesResponse = serde_json::from_str(&text).context("decoding stop times")?;
        let legs: Vec<Leg> = resp.stop_times.into_iter().filter_map(StopTime::onward).collect();
        self.sketch.draw_all(|| sketch::onward(center, from, until, &legs));
        Ok(legs)
    }

    /// A trip with all its stops, as one leg; its train is drawn.
    pub async fn trip(&self, trip_id: &str) -> Result<Leg> {
        let query = [("tripId", trip_id.to_owned())];
        let text = self
            .disk
            .get_or_fetch(&format!("{}trip{query:?}", self.base), self.get_text("/api/v5/trip", &query))
            .await?;
        let itinerary: Itinerary = serde_json::from_str(&text).context("decoding trip")?;
        let leg =
            itinerary.legs.into_iter().find(Leg::is_transit).with_context(|| format!("trip {trip_id} has no ride"))?;
        self.sketch.draw_all(|| sketch::train(&leg));
        Ok(leg)
    }
}

/// The geocoder queries for a stop named `text`: as typed, with the station word
/// as "Bahnhof", as "Hauptbahnhof", and without. Queries keep the original
/// spelling: the geocoder doesn't know "duerkheim".
fn stop_queries(text: &str) -> [String; 4] {
    let bare = text.split_whitespace().filter(|w| !STATION_WORDS.contains(&fold(w).as_str())).collect::<Vec<_>>();
    let bare = bare.join(" ");
    [text.to_owned(), format!("{bare} Bahnhof"), format!("{bare} Hauptbahnhof"), bare]
}

/// [`fold`] with accents dropped instead of spelled out: "Köln", "Koln" and
/// "Genève", "Geneve" compare equal, where `fold` matches "Köln" to "Koeln".
fn unaccented(s: &str) -> String {
    let bare: String = s
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'è' | 'é' | 'ê' | 'ë' | 'ę' | 'ě' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ł' => 'l',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ő' => 'o',
            'ř' => 'r',
            'ś' | 'š' => 's',
            'ù' | 'ú' | 'û' | 'ü' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            c => c,
        })
        .collect();
    fold(&bare)
}

#[cfg(test)]
#[path = "motis_tests.rs"]
mod tests;
