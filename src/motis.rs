//! Minimal client for the MOTIS routing API (as served by Transitous).

use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result, bail};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use tokio::sync::Semaphore;

use crate::bahn::Asked;
use crate::board::fold;
use crate::cache::DiskCache;
use crate::plan::{Itinerary, Leg, Mode, Place, PlannerId, Stop};
use crate::sketch::{self, Sketch};
use crate::timetable::{Timetable, TripIdx};
use crate::zone;

/// The source of the planners' stop ids for a station
/// (`timetable::Station::idents`), Transitous's mostly.
pub const SOURCE: &str = "Transitous";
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
/// Departures asked for to find a train's run: enough for a busy hub's few minutes.
const DEPARTURES: usize = 30;
/// The modes of regional trains, to ask for them alone.
const REGIONAL: &str = "REGIONAL_RAIL,REGIONAL_FAST_RAIL,SUBURBAN";
/// How far off its planned time a train may be to be found by it: Transitous
/// picks a station's trains by their live times (RE18 18924 left Herzogenrath
/// 10 minutes late by DELFI's copy, on time by Arriva's, 2 Jan 2027).
const EARLY: SignedDuration = SignedDuration::from_mins(10);
const LATE: SignedDuration = SignedDuration::from_hours(1);
/// Same train in both feeds: departures this close at the same station.
const SAME_TIME: SignedDuration = SignedDuration::from_mins(2);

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

/// Words that name a station, not a place: "Mannheim Hbf", "Altona Bahnhof",
/// "Celle Pbf" (DB's passenger station, on its trains' routes).
const STATION_WORDS: [&str; 7] = ["hbf", "hauptbahnhof", "bahnhof", "bf", "pbf", "centralstation", "station"];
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
        let mut this = self;
        let mut stops = std::mem::take(&mut this.next_stops);
        let to = stops.pop()?;
        let start_time = this.place.departure.or(this.place.scheduled_departure)?;
        let end_time = to.arrival.or(to.scheduled_arrival)?;
        Some(this.leg(to, stops, start_time, end_time))
    }

    /// The train at this stop alone, for its name; `None` without a time there.
    fn standing(self) -> Option<Leg> {
        let place = self.place.clone();
        let time = place.scheduled_departure.or(place.departure).or(place.scheduled_arrival).or(place.arrival)?;
        Some(self.leg(place, Vec::new(), time, time))
    }

    /// The ride from here to `to`.
    fn leg(self, to: Place, intermediate_stops: Vec<Place>, start_time: Timestamp, end_time: Timestamp) -> Leg {
        let mut leg = Leg {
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
            intermediate_stops,
            trip_from: None,
            planner: Some(PlannerId::Transitous),
            run: None,
            named_number: None,
        };
        identify(&mut leg);
        leg
    }
}

/// `leg` as Transitous's: its planner, its run (the feed, which lists each
/// run once, and the trip id) and, for a rail train without a number of its
/// own, the number a `FlixTrain`'s trip id has.
pub fn identify(leg: &mut Leg) {
    leg.planner = Some(PlannerId::Transitous);
    let Some(id) = leg.trip_id.as_deref() else { return };
    let Some((feed, trip)) = feed_trip(id) else { return };
    let named = (leg.train_number().is_none() && leg.class().is_some()).then(|| flixtrain_number(feed, trip));
    let run = (feed.to_owned(), id.to_owned());
    leg.named_number = named.flatten();
    leg.run = Some(run);
}

/// A Transitous trip id's feed and the feed's own id for the trip: "eu-flixbus"
/// and "FLX10-1240-0744112026-RB#HH-00" in
/// "20261102_07:44_eu-flixbus_FLX10-1240-0744112026-RB#HH-00".
fn feed_trip(trip_id: &str) -> Option<(&str, &str)> {
    let mut parts = trip_id.splitn(4, '_');
    let (_date, _time, feed, trip) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    Some((feed, trip))
}

/// The train number in the `eu-flixbus` feed's id for a train: 1240 in
/// "FLX10-1240-0744112026-RB#HH-00".
fn flixtrain_number(feed: &str, trip: &str) -> Option<u32> {
    let number = (feed == "eu-flixbus").then(|| trip.split('-').nth(1)).flatten()?;
    number.parse().ok().filter(|&n| n > 0)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StopTimesResponse {
    stop_times: Vec<StopTime>,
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
        let mut resp: PlanResponse = self
            .disk
            .get_or_fetch(&key, self.get_text("/api/v5/plan", query), |text| {
                serde_json::from_str(text).context("decoding plan")
            })
            .await?;
        resp.itineraries.iter_mut().flat_map(|i| &mut i.legs).for_each(identify);
        self.sketch.draw_all(|| sketch::itineraries(&resp.itineraries));
        Ok(resp.itineraries)
    }

    /// Departures at `stop` (station-level id) from `time` on, at least `n`.
    pub async fn departures(&self, stop: &str, time: Timestamp, n: usize) -> Result<Vec<StopTime>> {
        let query = [("stopId", stop.to_owned()), ("time", zone::utc_seconds(time)), ("n", n.to_string())];
        self.stop_times(&query).await
    }

    async fn stop_times(&self, query: &[(&str, String)]) -> Result<Vec<StopTime>> {
        let key = format!("{}stoptimes{query:?}", self.base);
        let resp: StopTimesResponse = self
            .disk
            .get_or_fetch(&key, self.get_text("/api/v5/stoptimes", query), |text| {
                serde_json::from_str(text).context("decoding stop times")
            })
            .await?;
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
        let legs: Vec<Leg> = self.stop_times(&query).await?.into_iter().filter_map(StopTime::onward).collect();
        self.sketch.draw_all(|| sketch::onward(center, from, until, &legs));
        Ok(legs)
    }

    /// A trip with all its stops, as one leg; its train is drawn.
    pub async fn trip(&self, trip_id: &str) -> Result<Leg> {
        let query = [("tripId", trip_id.to_owned())];
        let key = format!("{}trip{query:?}", self.base);
        let itinerary: Itinerary = self
            .disk
            .get_or_fetch(&key, self.get_text("/api/v5/trip", &query), |text| {
                serde_json::from_str(text).context("decoding trip")
            })
            .await?;
        let mut leg =
            itinerary.legs.into_iter().find(Leg::is_transit).with_context(|| format!("trip {trip_id} has no ride"))?;
        identify(&mut leg);
        self.sketch.draw_all(|| sketch::train(&leg));
        Ok(leg)
    }

    /// Its copy of `trip`, with all its stops, found among the departures at
    /// its first known call with a departure at a station Transitous has an
    /// id for: same time, and the train number in its name or trip id
    /// (`FlixTrain` has it only there). `None` if Transitous doesn't know the
    /// train there. Two requests.
    pub async fn whole_run(&self, tt: &Timetable, trip: TripIdx) -> Result<Option<Leg>> {
        let t = tt.trip(trip)?;
        let anchor = t.calls.iter().find_map(|c| {
            let departure = c.departure?.planned;
            let id = tt.stations.get(c.station.0)?.id(SOURCE)?.to_owned();
            Some((id, departure))
        });
        let Some((stop, departure)) = anchor else {
            tracing::debug!(train = t.label, "no departure at a station Transitous has an id for");
            return Ok(None);
        };
        let from = departure.checked_sub(SAME_TIME).ok().context("departure out of range")?;
        let found = self.departures(&stop, from, DEPARTURES).await?.into_iter().find(|st| {
            let at = st.place.scheduled_departure.or(st.place.departure);
            let names = [st.trip_short_name.as_deref(), st.display_name.as_deref(), Some(st.trip_id.as_str())];
            at.is_some_and(|at| at.duration_since(departure).abs() <= SAME_TIME)
                && t.numbers.iter().any(|&n| names.into_iter().flatten().any(|name| mentions(name, n)))
        });
        let Some(st) = found else {
            tracing::debug!(train = t.label, stop, %departure, "not among Transitous' departures there");
            return Ok(None);
        };
        Ok(Some(self.trip(&st.trip_id).await?))
    }

    /// Who runs the trains `asked` is about, and their labels there, by every
    /// feed listing them at the station: the same number within `SAME_TIME`.
    /// One request.
    pub async fn operators(&self, tt: &Timetable, asked: &Asked) -> Result<Vec<(TripIdx, (String, String))>> {
        let station = tt.station(asked.station)?;
        // Each feed has a stop of its own there, so by position where known.
        let place = match (station.position, station.id(SOURCE)) {
            (Some((lat, lon)), _) => {
                vec![("center", format!("{lat},{lon}")), ("radius", CENTER_RADIUS_METERS.to_string())]
            }
            (None, Some(id)) => vec![("stopId", id.to_owned())],
            (None, None) => return Ok(Vec::new()),
        };
        let times = asked.trips.iter().map(|&(_, time)| time);
        let Some((first, last)) = times.clone().min().zip(times.max()) else { return Ok(Vec::new()) };
        let from = first.checked_sub(EARLY).ok().context("first call out of range")?;
        let until = last.checked_add(LATE).ok().context("last call out of range")?;
        // Arrivals are asked for backward from their last.
        let (time, arriving) = if asked.arriving { (until, "true") } else { (from, "false") };
        let mut query = place;
        query.extend([
            ("time", zone::utc_seconds(time)),
            ("window", until.duration_since(from).as_secs().to_string()),
            ("n", "1".to_owned()),
            ("arriveBy", arriving.to_owned()),
            ("mode", REGIONAL.to_owned()),
        ]);
        let mut found = Vec::new();
        for leg in self.stop_times(&query).await?.into_iter().filter_map(StopTime::standing) {
            let (Some(number), Some(operator)) = (leg.train_number(), &leg.agency_name) else { continue };
            let place = &leg.from;
            let at = if asked.arriving { place.scheduled_arrival } else { place.scheduled_departure };
            for &(i, time) in &asked.trips {
                let same_time = at.is_some_and(|at| at.duration_since(time).abs() <= SAME_TIME);
                if same_time && tt.trip(i)?.numbers.contains(&number) {
                    found.push((i, (operator.clone(), leg.label())));
                }
            }
        }
        Ok(found)
    }
}

/// Whether `text` has `number` as one of its runs of digits ("ICE 614",
/// "…_FLX10-1236-0515…", "011174").
fn mentions(text: &str, number: u32) -> bool {
    text.split(|c: char| !c.is_ascii_digit()).any(|digits| digits.parse::<u32>().ok() == Some(number))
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
