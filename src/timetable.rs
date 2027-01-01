//! A small timetable for the corridor of one search: trains from MOTIS rough
//! routes, overridden and extended by DB station boards in Germany and
//! Trafikverket's train runs in Sweden where available.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::marker::PhantomData;
use std::ops::Bound;

use anyhow::Context;
use futures::future::{BoxFuture, join_all};
use jiff::{RoundMode, SignedDuration, Timestamp, TimestampRound, Unit};

use crate::board::{self, Coverage, Event, Visit};
use crate::checked;
use crate::db_stations;
use crate::motis::{self, Motis};
use crate::plan::{Itinerary, Leg, Place, PlannerId, Stop};
use crate::sketch::{self, Sketch};

/// Same train number within this time difference at a shared station = same train.
const MERGE_TOLERANCE: SignedDuration = SignedDuration::from_mins(60);
/// Without a matching number, two shared stations within this difference = same train.
const SAME_TIME: SignedDuration = SignedDuration::from_mins(2);
/// A U-Bahn's, tram's or bus's number is its line's, and its runs can follow
/// each other within `SAME_TIME`: copies of one run keep the same minute.
const SAME_MINUTE: SignedDuration = SignedDuration::from_secs(59);
/// Two sources' runs of one number starting this close are one day's: a daily
/// train's next run starts a day later. Not by the minute, as the sources may
/// differ on it, or on where the run starts (`shared_runs`).
const SAME_DAYS_RUN: SignedDuration = SignedDuration::from_hours(12);
/// A train makes up at most 1/`MAX_CATCH_UP` of a stretch's planned time.
const MAX_CATCH_UP: i64 = 4;
/// Boards are fetched this far around the times MOTIS has for a station.
const BOARD_MARGIN: SignedDuration = SignedDuration::from_mins(30);
const MAX_HOURS_PER_STATION: usize = 10;
/// Cap on stations added because DB trains call there between corridor stations.
const MAX_DISCOVERED: usize = 20;
/// Stops of different feeds closer than this are one station: to any stop
/// the station was seen at, as a big one's platforms lie far apart.
const SAME_STATION_METERS: f64 = 300.0;
/// Walk between nearby stations without a MOTIS footpath: `SAME_STATION_METERS`
/// at walking pace (1 m/s) is at most this long.
const NEARBY_WALK: SignedDuration = SignedDuration::from_mins(5);
/// Categories of long-distance trains, for feeds that give no product class or
/// a generic one: EFA files ICE 273 under "Zug", DB gives `FlixTrain` none.
const LONG_DISTANCE: [&str; 11] = ["ICE", "IC", "EC", "ECE", "EN", "NJ", "RJ", "RJX", "TGV", "FLX", "ICD"];

/// Whether `category` ("ICE", "FLX") is a long-distance train's.
pub fn is_long_distance(category: &str) -> bool {
    LONG_DISTANCE.contains(&category)
}

/// DB's product class of a train, which the other feeds' modes and products map to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProductClass {
    /// ICE, IC, EC, night trains: DB's 'F'.
    LongDistance,
    /// RE, RB: DB's 'N'.
    Regional,
    /// S-Bahn, commuter trains: DB's 'S'.
    SBahn,
}

impl ProductClass {
    pub const ALL: [Self; 3] = [Self::LongDistance, Self::Regional, Self::SBahn];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Time {
    pub planned: Timestamp,
    pub actual: Timestamp,
}

impl Time {
    fn new(planned: Option<Timestamp>, actual: Option<Timestamp>) -> Option<Self> {
        let planned = planned.or(actual)?;
        Some(Self { planned, actual: actual.unwrap_or(planned) })
    }

    fn from_event(e: &Event) -> Option<Self> {
        Self::new(e.planned, e.changed)
    }

    pub fn delay(&self) -> SignedDuration {
        self.actual.duration_since(self.planned)
    }
}

/// Position of a station in [`Timetable::stations`]. The index newtypes
/// serialize as plain numbers: the plot page refers to stations, trips and
/// calls by them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub struct StationIdx(pub usize);

/// Position of a trip in [`Timetable::trips`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub struct TripIdx(pub usize);

/// Position of a call in its trip's [`Trip::calls`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub struct CallIdx(pub usize);

/// Position of a footpath in [`Timetable::footpaths`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FootpathIdx(pub usize);

/// An index into one of the timetable's lists, keying a table kept per entry of it.
pub trait Idx: Copy {
    /// What it indexes, for errors.
    const WHAT: &'static str;
    fn index(self) -> usize;
}

impl Idx for StationIdx {
    const WHAT: &'static str = "station";
    fn index(self) -> usize {
        self.0
    }
}

impl Idx for TripIdx {
    const WHAT: &'static str = "trip";
    fn index(self) -> usize {
        self.0
    }
}

/// A value per entry of the list `I` indexes: only that kind of index reads
/// it, so a trip's index can't read a station's slot. Serializes as a plain array.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
pub struct IdxVec<I, T> {
    items: Vec<T>,
    #[serde(skip)]
    idx: PhantomData<fn(I)>,
}

/// A value per station.
pub type PerStation<T> = IdxVec<StationIdx, T>;
/// A value per trip.
pub type PerTrip<T> = IdxVec<TripIdx, T>;

impl<I: Idx, T> IdxVec<I, T> {
    /// Entry `i`, or an error naming it: indexes all come from the same
    /// timetable, so this only fails on a bug.
    pub fn get(&self, i: I) -> anyhow::Result<&T> {
        self.items.get(i.index()).ok_or_else(|| anyhow::anyhow!("no {} {} in the timetable", I::WHAT, i.index()))
    }

    pub fn get_mut(&mut self, i: I) -> anyhow::Result<&mut T> {
        self.items.get_mut(i.index()).ok_or_else(|| anyhow::anyhow!("no {} {} in the timetable", I::WHAT, i.index()))
    }
}

impl<I, T> IdxVec<I, T> {
    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, T> {
        self.items.iter_mut()
    }

    /// The same table with `f` applied to every entry.
    pub fn map<U>(&self, f: impl FnMut(&T) -> U) -> IdxVec<I, U> {
        self.items.iter().map(f).collect()
    }
}

/// In index order: the values of entries 0, 1, ….
impl<I, T> FromIterator<T> for IdxVec<I, T> {
    fn from_iter<It: IntoIterator<Item = T>>(iter: It) -> Self {
        Self { items: iter.into_iter().collect(), idx: PhantomData }
    }
}

impl<I, T> IntoIterator for IdxVec<I, T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

/// Tests may index and fail by panicking; the program reads through `get`.
#[cfg(test)]
impl<I: Idx, T> std::ops::Index<I> for IdxVec<I, T> {
    type Output = T;
    fn index(&self, i: I) -> &T {
        &self.items[i.index()]
    }
}

/// Whether passengers may board and alight at a call, as the feeds say
/// (Transitous' and EFA's pickup and drop-off rules, DB's hidden events,
/// Trafikverket's announced events): the ICE leaving Hamburg southwards may
/// not be left at Hamburg-Harburg. `None` where the source says nothing (SJ;
/// Trafikverket where it announces both events; a half of a call the source
/// doesn't run, as a ride's first arrival): then a merged copy's rule counts,
/// and without one passengers may. Riding through is always allowed. Calls
/// without a departure time are never boarded either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Access {
    pub board: Option<bool>,
    pub alight: Option<bool>,
}

impl Access {
    /// Nothing said: tests' calls from no source.
    #[cfg(test)]
    pub const UNKNOWN: Self = Self { board: None, alight: None };

    /// Whether passengers may board: unless a source says no.
    pub fn may_board(self) -> bool {
        self.board != Some(false)
    }

    /// Whether passengers may alight: unless a source says no.
    pub fn may_alight(self) -> bool {
        self.alight != Some(false)
    }
}

#[derive(Debug, Clone)]
pub struct Call {
    pub station: StationIdx,
    pub arrival: Option<Time>,
    pub departure: Option<Time>,
    pub cancelled: bool,
    /// Times from a station board feed (DB, Trafikverket): live data is
    /// authoritative there, elsewhere the last known delay is carried forward.
    pub from_board: bool,
    /// Whether the call stands for several stops in a row at this station
    /// (Mannheim's Universität and Schloss); its arrival is the first's that
    /// may be left, its departure the last's that may be boarded (`leg_calls`).
    pub several_stops: bool,
    /// DB's EVA number of the stop it calls at, where its board says (`Visit::stop`):
    /// the S-Bahn's at München Hbf is München Hbf (tief), 8098263.
    pub stop: Option<String>,
    pub access: Access,
    /// Whether the train starts its run here, as its source says: a board (DB,
    /// Trafikverket, Rejseplanen), or a Transitous leg, by where its trip
    /// starts (`tripFrom`). `None`: not said, as other legs begin where a
    /// route boards.
    pub starts: Option<bool>,
}

impl Call {
    pub fn arrival_time(&self) -> Option<Timestamp> {
        self.arrival.or(self.departure).map(|t| t.actual)
    }

    pub fn departure_time(&self) -> Option<Timestamp> {
        self.departure.map(|t| t.actual)
    }

    fn planned(&self) -> Option<Timestamp> {
        self.arrival.or(self.departure).map(|t| t.planned)
    }
}

#[derive(Debug, Clone)]
pub struct Trip {
    pub label: String,
    /// Train numbers; a run can change number on the way.
    pub numbers: Vec<u32>,
    pub class: Option<ProductClass>,
    /// Whether it is a train, not a tram or bus; its class may be unknown
    /// (Timetables gives HLB's trains none).
    pub is_train: bool,
    /// Who runs it, and its label there, by each planner's copy that says:
    /// neighbours' feeds list each other's trains as their own.
    pub operators: Vec<(String, String)>,
    pub headsign: Option<String>,
    pub calls: Vec<Call>,
    /// Whether a planner knows its stops: it came from a rough route or one
    /// was merged into it. Otherwise only board sources know it.
    pub from_planner: bool,
}

impl Trip {
    fn call_at(&self, station: StationIdx) -> Option<&Call> {
        self.calls.iter().find(|c| c.station == station)
    }

    /// Another copy's `call` here, `copy` being that copy's calls: the call at
    /// its station nearest it in planned time, if `call` is in turn the copy's
    /// nearest there. Where a train calls at a station twice (a loop, a
    /// reversal) and one copy lists a single visit, the other copy's other
    /// visit is a stop that copy lacks. Times compare arrival to arrival and
    /// departure to departure: a ride boarding after a long layover is nearer
    /// the next visit's arrival than its own.
    fn visit(&self, copy: &[Call], call: &Call) -> Option<&Call> {
        self.calls.get(visit_of(&self.calls, copy, call)?)
    }
}

/// Position in `calls` of [`Trip::visit`].
fn visit_of(calls: &[Call], copy: &[Call], call: &Call) -> Option<usize> {
    let nearest = |among: &[Call], to: &Call| {
        let apart = |a: Timestamp, b: Timestamp| a.duration_since(b).abs();
        let half = |x: Option<Time>, y: Option<Time>| x.zip(y).map(|(x, y)| apart(x.planned, y.planned));
        // Like halves where both have one; a leg's end against another's start otherwise.
        let gap = |c: &Call| {
            let like = half(c.arrival, to.arrival).into_iter().chain(half(c.departure, to.departure)).min();
            like.or_else(|| c.planned().zip(to.planned()).map(|(a, b)| apart(a, b))).unwrap_or(SignedDuration::MAX)
        };
        among.iter().enumerate().filter(|(_, c)| c.station == to.station).min_by_key(|(_, c)| gap(c)).map(|(k, _)| k)
    };
    let k = nearest(calls, call)?;
    let back = nearest(copy, calls.get(k)?)?;
    std::ptr::eq(copy.get(back)?, call).then_some(k)
}

/// Of a planner's `calls`, each one [`join_legs`] made of a leg ending at a
/// station and the next starting there that is two visits by `copy`, another
/// copy of the train: its arrival nearest one of the copy's calls there, its
/// departure a later one. The copy shows the stops between, where the train
/// went meanwhile: the call becomes two, the arrival's and the departure's.
fn split_visits(calls: &mut Vec<Call>, copy: &[Call]) {
    let nearest = |c: &Call, half: fn(&Call) -> Option<Time>| {
        let t = half(c)?.planned;
        let at = copy.iter().enumerate().filter(|(_, v)| v.station == c.station);
        at.filter_map(|(k, v)| Some((k, half(v)?.planned.duration_since(t).abs()))).min_by_key(|&(_, gap)| gap)
    };
    let mut k = 0;
    while let Some(c) = calls.get(k) {
        let arrived = nearest(c, |c| c.arrival).map(|(at, _)| at);
        let left = nearest(c, |c| c.departure).map(|(at, _)| at);
        if !c.from_board && matches!((arrived, left), (Some(a), Some(l)) if a < l) {
            let start = Call { arrival: None, access: Access { alight: None, ..c.access }, ..c.clone() };
            if let Some(end) = calls.get_mut(k) {
                end.departure = None;
                end.access.board = None;
            }
            k = k.saturating_add(1);
            calls.insert(k, start);
        }
        k = k.saturating_add(1);
    }
}

/// What a source knows a station as: DB's EVA number and name, Trafikverket's
/// signature and name, Rejseplanen's number and name. Its trains' routes name
/// the station by `name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ident {
    /// The source, as `BoardSource::name` ("DB") or `motis::SOURCE`.
    pub source: &'static str,
    pub id: String,
    /// The source's name for the station, if it gave one.
    pub name: Option<String>,
}

impl Ident {
    /// The key a station is found by in `Stations`: one id of one source.
    fn key(&self) -> String {
        format!("{}:{}", self.source, self.id)
    }
}

#[derive(Debug, Clone)]
pub struct Station {
    pub name: String,
    /// What the sources know it as, at most one per source: stops two
    /// sources' ids tell apart are different stations. Transitous's id (the
    /// planners' first for it, `motis::SOURCE`), for asking about trains
    /// there, tells none apart: Transitous's feeds give one station several.
    pub idents: Vec<Ident>,
    /// The station table's number for the DHID in the id of a stop of it, also
    /// of one whose id is no ident (a bus stop's): without DB's keys it tells
    /// a German station (`is_german`).
    pub dhid_eva: Option<&'static str>,
    pub position: Option<(f64, f64)>,
    /// Where the stops it is known by (its platforms) are, `position` first:
    /// stops joining by a source's id or by name. One joining only by
    /// proximity adds none, so the reach doesn't chain along a tram line.
    pub stops: Vec<(f64, f64)>,
}

impl Station {
    /// Its id at `source`.
    pub fn id(&self, source: &str) -> Option<&str> {
        self.idents.iter().find(|i| i.source == source).map(|i| i.id.as_str())
    }

    /// Whether it is a German one, as far as known (`db::is_german`).
    pub fn is_german(&self) -> Option<bool> {
        crate::db::is_german(self.id(crate::db::SOURCE).or(self.dhid_eva), self.position)
    }

    /// The names sources give it, as their trains' routes name it.
    fn source_names(&self) -> impl Iterator<Item = &str> {
        self.idents.iter().filter_map(|i| i.name.as_deref())
    }

    /// Whether a train's `route` names it: by a source's name for it or,
    /// none giving one, by its own or DB's station table's for its stop id or
    /// that name: without DB's keys no source names a planner's "Berlin Hbf" or
    /// DELFI's "S+U Berlin Hauptbahnhof", which Rejseplanen's routes too call
    /// "Berlin Hauptbahnhof".
    fn named_on(&self, route: &HashSet<String>) -> bool {
        let mut names = self.source_names().peekable();
        if names.peek().is_none() {
            let by_id = || self.id(motis::SOURCE).and_then(db_stations::by_stop_id);
            return named_on(route, &self.name)
                || by_id().or_else(|| db_stations::by_name(&self.name)).is_some_and(|s| named_on(route, s.name));
        }
        names.any(|n| named_on(route, n))
    }
}

#[derive(Debug, Clone)]
pub struct Footpath {
    pub from: StationIdx,
    pub to: StationIdx,
    pub duration: SignedDuration,
}

pub struct Timetable {
    pub stations: Vec<Station>,
    pub trips: Vec<Trip>,
    pub footpaths: Vec<Footpath>,
    pub origin: StationIdx,
    pub destination: StationIdx,
    /// Set by `ignore_delays`: stops added later keep planned times too.
    pub delays_ignored: bool,
}

impl Timetable {
    /// Station `i`; an error if the index came from somewhere else.
    pub fn station(&self, i: StationIdx) -> anyhow::Result<&Station> {
        self.stations.get(i.0).ok_or_else(|| anyhow::anyhow!("no station {} in the timetable", i.0))
    }

    /// Trip `i`.
    pub fn trip(&self, i: TripIdx) -> anyhow::Result<&Trip> {
        self.trips.get(i.0).ok_or_else(|| anyhow::anyhow!("no trip {} in the timetable", i.0))
    }

    /// Call `call` of trip `trip`.
    pub fn call(&self, trip: TripIdx, call: CallIdx) -> anyhow::Result<&Call> {
        self.trip(trip)?.calls.get(call.0).ok_or_else(|| anyhow::anyhow!("trip {} has no call {}", trip.0, call.0))
    }

    /// Footpath `i`.
    pub fn footpath(&self, i: FootpathIdx) -> anyhow::Result<&Footpath> {
        self.footpaths.get(i.0).ok_or_else(|| anyhow::anyhow!("no footpath {} in the timetable", i.0))
    }

    /// `value` for every station.
    pub fn per_station<T: Clone>(&self, value: T) -> PerStation<T> {
        self.stations.iter().map(|_| value.clone()).collect()
    }

    /// Planned times everywhere: delays are dropped, while the latest schedule
    /// (cancellations, diversions, extra trains from DB's changes) stays.
    pub fn ignore_delays(&mut self) {
        for trip in &mut self.trips {
            drop_delays(&mut trip.calls);
        }
        self.delays_ignored = true;
    }
}

fn drop_delays(calls: &mut [Call]) {
    for time in calls.iter_mut().flat_map(|c| [&mut c.arrival, &mut c.departure]).flatten() {
        time.actual = time.planned;
    }
}

pub struct Build {
    pub timetable: Timetable,
    /// Stations added from DB train paths and the change points of the
    /// boards' trains (Trafikverket's runs).
    pub discovered: Vec<String>,
    pub warnings: Vec<String>,
    /// The sources whose boards were taken, by name: Trafikverket's data is
    /// credited.
    pub boarded_by: BTreeSet<&'static str>,
    /// Boards a source hadn't published yet, taken from another: (the one,
    /// the other). Transitous's departures standing in for Trafikverket's
    /// past its horizon are said.
    pub stood_in: BTreeSet<(&'static str, &'static str)>,
}

/// What is known about a station when it is first seen.
#[derive(Default, Clone, Copy)]
struct Sighting<'a> {
    name: &'a str,
    idents: &'a [Ident],
    position: Option<(f64, f64)>,
    /// The planner's id for the stop, Transitous's mostly.
    motis_id: Option<&'a str>,
    /// Seen as a stop of a bus, not a train: its id isn't kept, as departures
    /// at a bus stop named "Berlin Hbf" lack the trains.
    bus: bool,
}

#[derive(Default)]
struct Stations {
    list: Vec<Station>,
    by_key: HashMap<String, StationIdx>,
    /// Stations named after a bus stop (the coach stop at Malmö C): the first
    /// train stop there names them.
    bus_named: HashSet<StationIdx>,
    /// Keys (name, EVA number, signature) of stops that joined a station only
    /// by proximity: seen again, such a stop is that station but still none
    /// of its platforms.
    near_keys: HashSet<String>,
}

impl Stations {
    /// Interning further stations into a finished timetable's list.
    fn from_list(list: Vec<Station>) -> Self {
        let mut by_key = HashMap::new();
        for (i, s) in list.iter().enumerate() {
            let i = StationIdx(i);
            for name in std::iter::once(s.name.as_str()).chain(s.source_names()) {
                by_key.insert(format!("name:{}", board::station_key(name)), i);
            }
            for ident in &s.idents {
                by_key.insert(ident.key(), i);
            }
        }
        Self { list, by_key, bus_named: HashSet::new(), near_keys: HashSet::new() }
    }

    /// Station `idx` is `ident`'s station at `position`: that source's trains
    /// from there on.
    fn claim(&mut self, idx: StationIdx, ident: Ident, position: Option<(f64, f64)>) {
        let Some(st) = self.list.get_mut(idx.0) else { return };
        if let Some(name) = &ident.name {
            self.by_key.insert(format!("name:{}", board::station_key(name)), idx);
        }
        self.by_key.insert(ident.key(), idx);
        st.idents.retain(|i| i.source != ident.source);
        st.idents.push(ident);
        if st.position.is_none() {
            st.position = position;
            st.stops.extend(position);
        }
    }

    /// Stations go by their board source's name for them (`board_of`: the
    /// source, and whether its names replace any, as
    /// `BoardSource::names_stations` says); not `ends`, named as asked for.
    /// Most sources' names replace only those that don't say where the
    /// station is ("Hauptbahnhof": a local feed's name for Stuttgart Hbf, DB's
    /// "Stuttgart Hbf"); names that do ("Mannheim, Hauptbahnhof") stay.
    /// Trafikverket's replace any ("Malmö C", "Landskrona"), whatever a feed
    /// called them first ("Landskrona St.", "Malmö Centralstation").
    fn name_by(&mut self, board_of: impl Fn(&Station) -> Option<(&'static str, bool)>, ends: (StationIdx, StationIdx)) {
        for (idx, st) in self.list.iter_mut().enumerate() {
            let idx = StationIdx(idx);
            if idx == ends.0 || idx == ends.1 {
                continue;
            }
            let Some((source, any)) = board_of(st) else { continue };
            let known = st.idents.iter().find(|i| i.source == source).and_then(|i| i.name.clone());
            if let Some(name) = known.filter(|n| any || !board::same_place(n, &st.name)) {
                self.by_key.insert(format!("name:{}", board::station_key(&name)), idx);
                st.name = name;
            }
        }
    }

    /// One index per physical station, unified by a source's id, folded name
    /// or proximity. Stations a source's ids tell apart (EVA numbers,
    /// signatures) stay separate: nearby (S-Bahn vs. long-distance station)
    /// they get a footpath instead; alike named (two local feeds'
    /// "Hauptbahnhof") they are different places. So are a German station and
    /// one abroad (DB's "Husum", Copenhagen's "Husum St.").
    fn intern(&mut self, s: Sighting<'_>) -> StationIdx {
        let name_key = format!("name:{}", board::station_key(s.name));
        let id_keys: Vec<String> = s.idents.iter().map(Ident::key).collect();
        let compatible = |st: &Station| s.idents.iter().all(|i| st.id(i.source).is_none_or(|id| id == i.id));
        let by_id = id_keys.iter().find_map(|k| Some((k.clone(), *self.by_key.get(k)?)));
        let eva = s.idents.iter().find(|i| i.source == crate::db::SOURCE).map(|i| i.id.as_str());
        let dhid_eva = s.motis_id.and_then(db_stations::by_stop_id).map(|known| known.eva);
        let german = crate::db::is_german(eva.or(dhid_eva), s.position);
        let one_country = |st: &Station| st.is_german().zip(german).is_none_or(|(a, b)| a == b);
        let alike = |st: &Station| compatible(st) && one_country(st);
        let by_name = || self.by_key.get(&name_key).filter(|&&i| self.list.get(i.0).is_some_and(alike)).copied();
        let known = by_id.as_ref().map(|&(_, i)| i).or_else(by_name);
        let found = known.or_else(|| {
            let here = s.position?;
            let near = |st: &Station| st.stops.iter().any(|&p| meters(p, here) <= SAME_STATION_METERS);
            self.list.iter().position(|st| compatible(st) && near(st)).map(StationIdx)
        });
        // A platform: a stop known by a source's id or a name of its own,
        // near the platforms known (a bus stop named like the station 1 km
        // off, which `build` gives the station's EVA number by its name, is
        // the station but no platform), or a new station's first stop.
        let near_platforms = |idx: StationIdx| {
            let stops = self.list.get(idx.0).map(|st| st.stops.as_slice()).unwrap_or_default();
            stops.is_empty()
                || s.position.is_some_and(|here| stops.iter().any(|&p| meters(p, here) <= SAME_STATION_METERS))
        };
        let platform = match (by_id, known, found) {
            (_, _, None) => true,
            (Some((key, idx)), ..) => !self.near_keys.contains(&key) && near_platforms(idx),
            (None, Some(idx), _) => !self.near_keys.contains(&name_key) && near_platforms(idx),
            (None, None, Some(_)) => {
                for key in std::iter::once(&name_key).chain(&id_keys) {
                    if !self.by_key.contains_key(key) {
                        self.near_keys.insert(key.clone());
                    }
                }
                false
            }
        };
        if let Some(idx) = found.filter(|i| !s.bus && self.bus_named.remove(i))
            && let Some(station) = self.list.get_mut(idx.0)
        {
            s.name.clone_into(&mut station.name);
        }
        let idx = found.unwrap_or_else(|| {
            if s.bus {
                self.bus_named.insert(StationIdx(self.list.len()));
            }
            self.list.push(Station {
                name: s.name.to_owned(),
                idents: Vec::new(),
                dhid_eva: None,
                position: None,
                stops: Vec::new(),
            });
            StationIdx(self.list.len().saturating_sub(1))
        });
        self.by_key.insert(name_key, idx);
        for k in id_keys {
            self.by_key.insert(k, idx);
        }
        // `idx` came from the list itself, so the station is always there.
        let Some(station) = self.list.get_mut(idx.0) else { return idx };
        for ident in s.idents {
            if station.id(ident.source).is_none() {
                station.idents.push(ident.clone());
            }
        }
        if station.position.is_none() {
            station.position = s.position;
        }
        if let Some(here) = s.position.filter(|p| platform && !station.stops.contains(p)) {
            station.stops.push(here);
        }
        station.dhid_eva = station.dhid_eva.or(dhid_eva);
        if let Some(id) = s.motis_id.filter(|_| !s.bus && station.id(motis::SOURCE).is_none()) {
            station.idents.push(Ident { source: motis::SOURCE, id: id.to_owned(), name: None });
        }
        idx
    }
}

/// A planner's station, with what the sources identified it as (`identify`).
fn sighting<'a>(
    identified: &'a HashMap<String, Vec<Ident>>,
    name: &'a str,
    position: Option<(f64, f64)>,
    motis_id: Option<&'a str>,
) -> Sighting<'a> {
    let idents = identified.get(name).map_or(&[][..], Vec::as_slice);
    Sighting { name, idents, position, motis_id, bus: false }
}

/// Great-circle distance between (lat, lon) pairs.
pub fn meters(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (la1, lo1, la2, lo2) = (a.0.to_radians(), a.1.to_radians(), b.0.to_radians(), b.1.to_radians());
    let h = ((la2 - la1) / 2.0)
        .sin()
        .mul_add(((la2 - la1) / 2.0).sin(), la1.cos() * la2.cos() * ((lo2 - lo1) / 2.0).sin().powi(2));
    2.0 * 6_371_000.0 * h.sqrt().asin()
}

/// `all_stops`: fetch DB boards for every stop of the rough routes' trains,
/// not only where they start or end. More change points (e.g. RE7 to
/// Schleswig to catch the RJ there), roughly three times the DB requests.
/// `precedence`: the planners ([`crate::plan::Planner::id`]) by precedence;
/// where their copies of a train meet, the first's times win. Fails on a ride
/// of none of them ([`add_trip`]).
pub async fn build(
    motis: &Motis,
    boarders: Boarders<'_>,
    itineraries: &[Itinerary],
    precedence: &[PlannerId],
    origin: &Stop,
    destination: &Stop,
    all_stops: bool,
) -> anyhow::Result<Build> {
    let mut warnings = Vec::new();

    let places = places(itineraries, origin, destination);
    let boarders = &boarders;
    let lookups = places.into_iter().map(|place| async move { (place.name, boarders.identify(place).await) });
    // One name's places (one per time zone, `places`) are one station's:
    // each source's first ident for it counts. A source lacking a stop is
    // said only for the corridor's stations, whose boards are asked for, not
    // for each stop a train passes (below); a lookup failing always is.
    let mut identified: HashMap<String, Vec<Ident>> = HashMap::new();
    let mut said_of: HashMap<&str, Said> = HashMap::new();
    for (name, (idents, said)) in join_all(lookups).await {
        say(&mut warnings, said.failed);
        let of = said_of.entry(name).or_default();
        of.missing.extend(said.missing);
        of.later.extend(said.later);
        let known = identified.entry(name.to_owned()).or_default();
        for ident in idents {
            if known.iter().all(|k| k.source != ident.source) {
                known.push(ident);
            }
        }
    }
    identified.retain(|_, idents| !idents.is_empty());

    let mut stations = Stations::default();
    let origin_idx = stations.intern(sighting(&identified, &origin.name, origin.position, Some(&origin.id)));
    let destination_idx =
        stations.intern(sighting(&identified, &destination.name, destination.position, Some(&destination.id)));
    let mut rough =
        from_motis(itineraries, precedence, &identified, &mut stations, (origin_idx, destination_idx), all_stops)?;
    corridor_idents(boarders, &mut stations, &rough.corridor, said_of, &mut warnings).await;

    let ends = (origin_idx, destination_idx);
    let mut discovered = Vec::new();
    let (mut boards, taken) = if boarders.sources.is_empty() {
        (Boards::new(), Taken::default())
    } else {
        all_boards(motis, boarders, &mut stations, &rough.corridor, ends, &mut discovered, &mut warnings).await
    };
    let (runs, legs) = trains_of(&mut boards);
    let fed: Vec<Fed> = runs.iter().map(|run| run_trip(run, &mut stations)).collect();
    add_departures(&mut rough, &legs, &identified, &mut stations)?;
    // Every leg is in: the planners' and Transitous's departures in Sweden.
    join_legs(&mut rough.trips);
    let board_of = |s: &Station| {
        let source = boarders.sources.get(boarders.source(s, 0)?.at)?;
        Some((source.name(), source.names_stations()))
    };
    stations.name_by(board_of, ends);
    // Without boards that settle which copies are one train (DB's,
    // Trafikverket's) every train comes from the planners, and two of them
    // sharing times at stations are as often different runs (a split
    // train's halves, a trunk's lines, a line's runs passing) as copies: they
    // are matched by train number only, and merged only where nothing is lost.
    // So with no board come that settles them (`BoardSource::settles_copies`),
    // whichever sources were asked: Trafikverket has none for a German search.
    let boarded = || taken.by.values().filter_map(|&at| boarders.sources.get(at));
    let planners_only = !boarded().any(|s| s.settles_copies());
    let trips = merge(&stations.list, &boards, rough.trips, fed, planners_only);
    let boarded_by = boarded().map(|s| s.name()).collect();

    Ok(Build {
        timetable: Timetable {
            footpaths: footpaths(&stations.list, rough.footpaths),
            stations: stations.list,
            trips: finish(trips),
            origin: origin_idx,
            destination: destination_idx,
            delays_ignored: false,
        },
        discovered,
        warnings,
        boarded_by,
        stood_in: taken.stood_in,
    })
}

/// The boards' whole runs and the planners' legs they give, taken out of
/// them in station order: the runs are trains of their own (Trafikverket's),
/// the legs (Transitous's departures standing in for Trafikverket's) go in
/// with the rough routes'.
fn trains_of(boards: &mut Boards) -> (Vec<Run>, Vec<Leg>) {
    let mut order: Vec<(&StationIdx, &mut Board)> = boards.iter_mut().collect();
    order.sort_unstable_by_key(|&(&idx, _)| idx);
    let (mut runs, mut legs) = (Vec::new(), Vec::new());
    for (_, board) in order {
        runs.append(&mut board.runs);
        legs.append(&mut board.legs);
    }
    (runs, legs)
}

/// `said` into `warnings`, each warning once: one alike for every place or
/// station (Trafikverket's station list unavailable, OpenBoards refusing the
/// credentials) is said once.
fn say(warnings: &mut Vec<String>, said: impl IntoIterator<Item = String>) {
    for warning in said {
        if !warnings.contains(&warning) {
            warnings.push(warning);
        }
    }
}

/// What the sources lack of the corridor's stations, whose boards are asked
/// for, as `said_of` each name; and those stations looked up by the sources
/// that wait for a station's board to be asked for (`Identified::Later`).
async fn corridor_idents(
    boarders: &Boarders<'_>,
    stations: &mut Stations,
    corridor: &HashMap<StationIdx, (Timestamp, Timestamp)>,
    said_of: HashMap<&str, Said>,
    warnings: &mut Vec<String>,
) {
    let mut said_of: Vec<(&str, Said)> = said_of.into_iter().collect();
    said_of.sort_unstable_by_key(|(name, _)| *name);
    // Each station once, by its first name, with the sources waiting.
    let mut later: BTreeMap<StationIdx, (&str, Vec<&'static str>)> = BTreeMap::new();
    for (name, said) in said_of {
        let Some(&idx) = stations.by_key.get(&format!("name:{}", board::station_key(name))) else { continue };
        if !corridor.contains_key(&idx) {
            continue;
        }
        warnings.extend(said.missing.into_iter().map(|(_, w)| w));
        later.entry(idx).or_insert((name, Vec::new())).1.extend(said.later);
    }
    let asks =
        later.iter().filter(|(_, (_, sources))| !sources.is_empty()).filter_map(|(&idx, &(name, ref sources))| {
            let station = stations.list.get(idx.0)?;
            let asked = Boarders {
                sources: boarders.sources.iter().copied().filter(|s| sources.contains(&s.name())).collect(),
            };
            Some(async move {
                let spot = Spot {
                    station_id: station.id(motis::SOURCE),
                    position: station.position,
                    idents: &station.idents,
                    ..Spot::named(name)
                };
                (idx, asked.identify(spot).await)
            })
        });
    for (idx, (idents, said)) in join_all(asks).await {
        say(warnings, said.missing.into_iter().map(|(_, w)| w).chain(said.failed));
        for ident in idents {
            if stations.list.get(idx.0).is_some_and(|s| s.id(ident.source).is_none()) {
                stations.claim(idx, ident, None);
            }
        }
    }
}

/// Every rail stop a planner mentions, by name, once per time zone its legs
/// give it (Transitous gives a stop its feed's: a German station named by a
/// foreign feed's leg too keeps the mention in Berlin's, which DB is asked
/// about), and the ends, as asked for, in place of the legs' stops of their
/// names (København H stays an end DB is asked about; Fulda, the origin and
/// an ICE's first stop, is looked up once, hunter on #180): for the sources
/// to identify.
fn places<'a>(itineraries: &'a [Itinerary], origin: &'a Stop, destination: &'a Stop) -> Vec<Spot<'a>> {
    let mut places: HashMap<(&str, Option<&str>), Spot<'_>> = HashMap::new();
    for leg in itineraries.iter().flat_map(|i| &i.legs).filter(|l| l.class().is_some()) {
        for p in leg_places(leg) {
            let place = Spot {
                stop_id: p.stop_id.as_deref(),
                station_id: p.station_id(),
                position: p.lat.zip(p.lon),
                tz: p.tz.as_deref(),
                board: false,
                ..Spot::named(&p.name)
            };
            places.insert((&p.name, place.tz), place);
        }
    }
    for end in [origin, destination] {
        let id = Some(end.id.as_str());
        let rail = places.values().any(|p| p.rail && p.name == end.name);
        let place = Spot { stop_id: id, station_id: id, position: end.position, rail, ..Spot::named(&end.name) };
        places.retain(|(name, _), _| *name != end.name);
        places.insert((&end.name, None), place);
    }
    let mut places: Vec<Spot<'_>> = places.into_values().collect();
    places.sort_by_key(|p| (p.name, p.tz));
    places
}

/// What the rough routes contribute before DB is asked.
struct Rough {
    /// Trains keyed by MOTIS trip id.
    trips: HashMap<String, PlannerTrip>,
    /// Stations of rail legs, with the time span MOTIS has there; their DB boards are fetched.
    corridor: HashMap<StationIdx, (Timestamp, Timestamp)>,
    /// Shortest walk seen per (from, to).
    footpaths: HashMap<(StationIdx, StationIdx), SignedDuration>,
    /// The planners by precedence.
    precedence: Vec<PlannerId>,
}

/// A planner's train before [`merge`]: its trip, and what its planner says
/// of it.
struct PlannerTrip {
    trip: Trip,
    /// Its planner's place in their precedence: copies of a train go into the
    /// first's, so its times win.
    rank: usize,
    /// Its run as its source names it ([`Leg::run`]).
    run: Option<(String, String)>,
    /// The number it names without having one ([`Leg::named_number`]).
    named_number: Option<u32>,
}

/// Shortest walk per (from, to); none from a station to itself.
fn add_walk(
    footpaths: &mut HashMap<(StationIdx, StationIdx), SignedDuration>,
    from: StationIdx,
    to: StationIdx,
    walk: SignedDuration,
) {
    if from != to {
        let entry = footpaths.entry((from, to)).or_insert(walk);
        *entry = (*entry).min(walk);
    }
}

/// MOTIS itineraries as trains, walks and corridor; `ends` are the
/// (origin, destination) station indices.
fn from_motis(
    itineraries: &[Itinerary],
    precedence: &[PlannerId],
    resolved: &HashMap<String, Vec<Ident>>,
    stations: &mut Stations,
    ends: (StationIdx, StationIdx),
    all_stops: bool,
) -> anyhow::Result<Rough> {
    let (origin_idx, destination_idx) = ends;
    let mut rough = Rough {
        trips: HashMap::new(),
        corridor: HashMap::new(),
        footpaths: HashMap::new(),
        precedence: precedence.to_vec(),
    };
    // Every answer's train stops first: a station's platforms are then known
    // before a coach stop next to it, whichever answer names that first.
    for leg in itineraries.iter().flat_map(|i| &i.legs).filter(|l| l.trip_id.is_some() && l.class().is_some()) {
        leg_calls(leg, resolved, stations);
    }
    for itinerary in itineraries {
        // Walks at the ends lead from / to the queried place: coordinates
        // (no stop id) stand for our origin or destination, stops for a hub.
        let end_station = |stations: &mut Stations, p: &Place, coordinate: StationIdx| match p.stop_id {
            Some(_) => stations.intern(sighting(resolved, &p.name, p.lat.zip(p.lon), p.station_id())),
            None => coordinate,
        };
        let mut previous_end: Option<StationIdx> = None;
        let mut walk = SignedDuration::ZERO;
        for leg in &itinerary.legs {
            let Some(trip_id) = &leg.trip_id else {
                // MOTIS times are real dates, so only absurd walk sums saturate.
                walk = walk.saturating_add(leg.duration());
                continue;
            };
            let calls = leg_calls(leg, resolved, stations);
            let (Some(first), Some(final_call)) = (calls.first(), calls.last()) else { continue };
            let from = match previous_end {
                Some(end) => Some(end),
                None if walk > SignedDuration::ZERO => {
                    itinerary.legs.first().map(|l| end_station(stations, &l.from, origin_idx))
                }
                None => None,
            };
            if let Some(from) = from {
                add_walk(&mut rough.footpaths, from, first.station, walk);
            }
            previous_end = Some(final_call.station);
            walk = SignedDuration::ZERO;

            let stops: Vec<&Call> = match leg.class() {
                Some(class) if all_stops && class != ProductClass::SBahn => calls.iter().collect(),
                Some(_) => vec![first, final_call],
                None => Vec::new(),
            };
            for call in stops {
                if let Some(t) = call.planned() {
                    let range = rough.corridor.entry(call.station).or_insert((t, t));
                    *range = (range.0.min(t), range.1.max(t));
                }
            }

            add_trip(&mut rough.trips, &rough.precedence, trip_id, leg, calls)?;
        }
        if let (Some(from), Some(last)) = (previous_end, itinerary.legs.last().filter(|l| !l.is_transit())) {
            let to = end_station(stations, &last.to, destination_idx);
            add_walk(&mut rough.footpaths, from, to, walk);
        }
    }
    Ok(rough)
}

/// Transitous's `departures` in Sweden into `rough`'s trains by trip id,
/// like the rough routes' trains: copies of one train from two sources
/// (Entur's and Trafiklab's Öresundståg) merge by their times.
fn add_departures(
    rough: &mut Rough,
    departures: &[Leg],
    resolved: &HashMap<String, Vec<Ident>>,
    stations: &mut Stations,
) -> anyhow::Result<()> {
    for leg in departures {
        if let Some(trip_id) = &leg.trip_id {
            let calls = leg_calls(leg, resolved, stations);
            add_trip(&mut rough.trips, &rough.precedence, trip_id, leg, calls)?;
        }
    }
    Ok(())
}

/// `leg`'s train, at `calls`, into `trips` by its trip id. A call already
/// known is one sharing a planned time at its station: a train can call at
/// a station twice (a loop, a reversal). A new call goes next to the known
/// call its leg passes before or after it, so [`join_legs`]'s sort keeps a
/// leg's order among calls at one minute (hops taking none). A leg sharing
/// no known call goes before the first known call planned after its start:
/// one the train reached during the leg would be on it, so the train
/// reaches that call after the leg's end. It goes before the known calls the
/// train leaves just ahead of that one too (at its start minute, the leg
/// taking none): each runs on to the known call after it, so no leg comes
/// between. A leg's last call has no departure ([`leg_calls`]), and a leg
/// within one station (one call) says nothing of where the train runs: it
/// adds nothing. A leg of no planner, or of one not in `precedence`, is an
/// error: its copy of the train would have no rank among the others'.
fn add_trip(
    trips: &mut HashMap<String, PlannerTrip>,
    precedence: &[PlannerId],
    trip_id: &str,
    leg: &Leg,
    calls: Vec<Call>,
) -> anyhow::Result<()> {
    let id = leg.planner.with_context(|| format!("no planner given for the ride {trip_id}"))?;
    let rank = precedence
        .iter()
        .position(|&p| p == id)
        .with_context(|| format!("{} not in the planners' precedence, for the ride {trip_id}", id.name()))?;
    if calls.len() < 2 {
        return Ok(());
    }
    let planned = trips.entry(trip_id.to_owned()).or_insert_with(|| PlannerTrip {
        trip: Trip {
            label: leg.label(),
            numbers: leg.train_number().into_iter().collect(),
            class: leg.class(),
            is_train: leg.mode.is_train(),
            operators: leg.agency_name.iter().map(|o| (o.clone(), leg.label())).collect(),
            headsign: leg.headsign.clone(),
            calls: Vec::new(),
            from_planner: true,
        },
        rank,
        run: leg.run.clone(),
        named_number: leg.named_number,
    });
    let entry = &mut planned.trip;
    // Where the leg's next new call goes, once one of its calls is known;
    // before that, its new calls wait for the first known one.
    let mut next: Option<usize> = None;
    let mut before = Vec::new();
    for call in calls {
        match entry.calls.iter_mut().enumerate().find(|(_, c)| same_visit(c, &call)) {
            Some((known, c)) => {
                absorb(c, &call);
                let waiting = before.len();
                entry.calls.splice(known..known, std::mem::take(&mut before));
                next = Some(known.saturating_add(waiting).saturating_add(1));
            }
            None => match &mut next {
                Some(at) => {
                    entry.calls.insert(*at, call);
                    *at = at.saturating_add(1);
                }
                None => before.push(call),
            },
        }
    }
    let start = before.first().and_then(Call::planned);
    let after =
        start.and_then(|start| entry.calls.iter().position(|c| c.planned() > Some(start))).unwrap_or(entry.calls.len());
    let left_ahead = entry.calls.iter().take(after).rev().take_while(|c| c.departure.is_some()).count();
    let at = after.saturating_sub(left_ahead);
    entry.calls.splice(at..at, before);
    Ok(())
}

/// Whether `a` and `b` are one stop of a train: at one station, sharing a
/// planned arrival or departure, or one leg ending there (arrival only) at
/// the very minute the next starts (departure only): no dwell.
fn same_visit(a: &Call, b: &Call) -> bool {
    let planned = |t: Option<Time>| t.map(|t| t.planned);
    let meet = |end: &Call, start: &Call| {
        end.departure.is_none()
            && start.arrival.is_none()
            && planned(end.arrival).is_some_and(|t| planned(start.departure) == Some(t))
    };
    a.station == b.station
        && (planned(a.arrival).is_some_and(|t| planned(b.arrival) == Some(t))
            || planned(a.departure).is_some_and(|t| planned(b.departure) == Some(t))
            || meet(a, b)
            || meet(b, a))
}

/// `call`'s times where `known`, the same stop, lacks them; `known` stands
/// for several stops where either does.
fn absorb(known: &mut Call, call: &Call) {
    known.arrival = known.arrival.or(call.arrival);
    known.departure = known.departure.or(call.departure);
    // Each leg says only the rules of the halves it rides.
    known.access.board = known.access.board.or(call.access.board);
    known.access.alight = known.access.alight.or(call.access.alight);
    known.several_stops |= call.several_stops;
    known.starts = both_start(known.starts, call.starts);
}

/// Whether a train starts at a stop, as two copies or legs of it say: one
/// knowing that it comes from elsewhere knows more of the run than one whose
/// feed has only the part from there.
fn both_start(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    a.zip(b).map(|(a, b)| a && b).or(a).or(b)
}

/// A trip's calls from all its legs, in time order, as one stop where a leg
/// ends (arrival only) and the next starts there (departure only), or where
/// copies of a stop met only through a third. Once every leg is in: legs
/// ending and starting at different visits of a station only look like
/// meeting while the stops between them are unknown. Calls at one minute
/// (hops taking none) keep their order from [`add_trip`]: a leg's own, and
/// a leg's that started earlier before another's starting at that minute.
/// Other neighbouring calls at one station are stops in a row there from
/// different answers (one riding past Marktplatz and Rathaus, 200 m on,
/// another boarding at Rathaus): one call, as [`leg_calls`] makes them,
/// with the first's times and a departure where it lacks one.
fn join_legs(trips: &mut HashMap<String, PlannerTrip>) {
    for PlannerTrip { trip, .. } in trips.values_mut() {
        trip.calls.sort_by_key(Call::planned);
        trip.calls.dedup_by(|later, earlier| {
            if later.station != earlier.station {
                return false;
            }
            let meet = earlier.departure.is_none() && later.arrival.is_none();
            if meet || same_visit(earlier, later) {
                absorb(earlier, later);
            } else {
                // The later's arrival would come after the first's departure.
                earlier.departure = earlier.departure.or(later.departure);
                earlier.access.board = earlier.access.board.or(later.access.board);
                earlier.several_stops = true;
            }
            true
        });
    }
}

/// Trains with at least two calls, in time order, delays carried forward.
fn finish(trips: Vec<Trip>) -> Vec<Trip> {
    trips
        .into_iter()
        .filter(|t| t.calls.len() >= 2)
        .map(|mut t| {
            t.calls.sort_by_key(Call::planned);
            propagate_delays(&mut t.calls);
            t
        })
        .collect()
}

/// The walks from MOTIS, plus walks between nearby stations kept apart
/// (different EVA numbers): any of their platforms within `SAME_STATION_METERS`,
/// as `intern` measures. Sorted by (from, to).
fn footpaths(stations: &[Station], mut walks: HashMap<(StationIdx, StationIdx), SignedDuration>) -> Vec<Footpath> {
    let near = |a: &Station, b: &Station| {
        a.stops.iter().any(|&pa| b.stops.iter().any(|&pb| meters(pa, pb) <= SAME_STATION_METERS))
    };
    for (a, sa) in stations.iter().enumerate() {
        for (b, sb) in stations.iter().enumerate().filter(|&(b, _)| b != a) {
            if near(sa, sb) {
                walks.entry((StationIdx(a), StationIdx(b))).or_insert(NEARBY_WALK);
            }
        }
    }
    let mut footpaths: Vec<Footpath> =
        walks.into_iter().map(|((from, to), duration)| Footpath { from, to, duration }).collect();
    footpaths.sort_by_key(|f| (f.from, f.to));
    footpaths
}

/// MOTIS stops merged into a DB train often lack live data while DB's stops
/// have it; carry the last known delay forward so a delayed train doesn't
/// arrive at the next stop before it left the previous one.
///
/// Live data also contradicts itself: DB has no forecasts abroad, so IC 5762
/// leaves Padborg 34 minutes late and is "on time" in Kolding, 55 minutes
/// later; an RE7's forecast had it reach Jübek in 0 of its 6 minutes from
/// Schleswig. A train makes up at most a quarter of a stretch's planned time
/// (`MAX_CATCH_UP`; dwell times may shrink to nothing), so such live times
/// are put back.
fn propagate_delays(calls: &mut [Call]) {
    let mut delay = SignedDuration::ZERO;
    // The last time, and the train's last time at the stop before.
    let mut previous: Option<Time> = None;
    let mut left: Option<Time> = None;
    for call in calls {
        let from_board = call.from_board;
        let mut first = true;
        for time in [&mut call.arrival, &mut call.departure].into_iter().flatten() {
            if !(from_board || time.actual != time.planned) {
                // Only absurd feed delays reach past representable time; such a
                // stop is then later than anything, i.e. unreachable.
                time.actual = checked::later_or_max(time.planned, delay.max(SignedDuration::ZERO));
            }
            if let Some(left) = left.filter(|_| first) {
                time.actual = time.actual.max(checked::later_or_max(left.actual, fastest_ride(left, *time)));
            }
            if let Some(previous) = previous.filter(|p| time.actual < p.actual) {
                time.actual = previous.actual;
            }
            delay = time.delay();
            previous = Some(*time);
            first = false;
        }
        left = previous;
    }
}

/// The shortest a ride from `left` to `time` can take: its planned time less
/// the whole minutes a train can make up on it.
fn fastest_ride(left: Time, time: Time) -> SignedDuration {
    let planned = time.planned.duration_since(left.planned);
    let catch_up = planned.as_mins().checked_div(MAX_CATCH_UP).unwrap_or(0);
    planned.saturating_sub(SignedDuration::try_from_mins(catch_up).unwrap_or_default())
}

/// Whether `leg`'s trip starts where the leg is boarded: RNV X at Bad
/// Dürkheim, Bahnhof. At its first stop at another time it is there again (a
/// town bus looping). A start at another stop of the same station
/// (Mannheim's Universität for a ride from Schloss) says nothing.
fn starts_at_boarding(leg: &Leg) -> Option<bool> {
    let (start, from) = (leg.trip_from.as_ref()?, &leg.from);
    if start.stop_id == from.stop_id {
        return Some(start.scheduled_departure == from.scheduled_departure);
    }
    let position = |p: &Place| p.lat.zip(p.lon);
    let near = position(start).zip(position(from)).is_some_and(|(a, b)| meters(a, b) <= SAME_STATION_METERS);
    (!near).then_some(false)
}

fn leg_places(leg: &Leg) -> Vec<&Place> {
    std::iter::once(&leg.from).chain(&leg.intermediate_stops).chain(std::iter::once(&leg.to)).collect()
}

/// A MOTIS leg's stops as calls: no arrival where boarded, no departure where
/// left. Stops in a row at one station (Mannheim's tram stops Universität
/// and Schloss, under 300 m apart) are one call (`several_stops`), left at
/// the arrival of the first that lets passengers off and boarded up to the
/// departure of the last that lets them on: Graz's night bus 710 lets no one
/// off at Kienzlkreuz (22:00), but does 240 m on at Burenstraße (22:01), so a
/// ride through is there 22:01/22:01. A ride boarded at Universität at 07:05
/// has no arrival there, not Schloss's at 07:06; one left at the second has
/// no departure there: the train runs on from it to stops the ride doesn't
/// list. The station may be left, or boarded, where any of its stops lets the
/// leg's passengers off, or on, whichever answer comes first; a leg's first
/// stop says nothing of alighting, its last nothing of boarding, so a
/// no-pickup at the first doesn't bar boarding where another answer boards at
/// the second. A station only boarded before it may be left (no recorded
/// answer has one) keeps the first stop's times.
fn leg_calls(leg: &Leg, resolved: &HashMap<String, Vec<Ident>>, stations: &mut Stations) -> Vec<Call> {
    let places = leg_places(leg);
    let last = places.len().saturating_sub(1);
    let bus = leg.class().is_none();
    let calls: Vec<Call> = places
        .iter()
        .enumerate()
        .map(|(k, p)| Call {
            station: stations.intern(Sighting { bus, ..sighting(resolved, &p.name, p.lat.zip(p.lon), p.station_id()) }),
            arrival: if k > 0 { Time::new(p.scheduled_arrival, p.arrival) } else { None },
            departure: if k < last { Time::new(p.scheduled_departure, p.departure) } else { None },
            cancelled: p.cancelled,
            from_board: false,
            several_stops: false,
            stop: None,
            starts: if k == 0 { starts_at_boarding(leg) } else { Some(false) },
            // The rules of the halves the leg rides: a ride's first call has no
            // arrival, so the feed's no-alighting there (GTFS gives a trip's first
            // stop one) says nothing about the train; nor no-boarding at its last.
            access: Access {
                board: if k < last { p.access().board } else { None },
                alight: if k > 0 { p.access().alight } else { None },
            },
        })
        // Stops passed without times (Limburg Süd for ICE 616) can't be used.
        .filter(|c| c.arrival.is_some() || c.departure.is_some())
        .collect();
    // A rule barring the station is overruled by a later stop's there; a
    // half the leg doesn't ride (`None`) only comes first, at the leg's first
    // stop, and the leg's last stop's boarding is dropped below.
    let permissive = |first: Option<bool>, next: Option<bool>| if first == Some(false) { next } else { first };
    let mut calls: Vec<Call> = calls
        .chunk_by(|a, b| a.station == b.station)
        .filter_map(|stops| {
            let (first, rest) = stops.split_first()?;
            let mut call = first.clone();
            if !rest.is_empty() {
                call.several_stops = true;
                let arrival = stops.iter().find(|c| c.access.may_alight()).map_or(first.arrival, |c| c.arrival);
                let departure =
                    stops.iter().rev().find(|c| c.access.may_board()).map_or(first.departure, |c| c.departure);
                if arrival.zip(departure).is_none_or(|(a, d)| a.planned <= d.planned) {
                    (call.arrival, call.departure) = (arrival, departure);
                }
                for next in rest {
                    call.access.board = permissive(call.access.board, next.access.board);
                    call.access.alight = permissive(call.access.alight, next.access.alight);
                }
            }
            Some(call)
        })
        .collect();
    if let [_, .., last] = &mut calls[..] {
        last.departure = None;
        last.access.board = None;
    }
    calls
}

/// Adds the stops of `leg`, the same train from Transitous, that `trip` (known
/// from DB boards only) lacks between its first and last known call: for the
/// display, after the search. Nothing is added if the two disagree on a time
/// where both stop. Returns where each old call went, if anything was added.
pub fn add_stops(tt: &mut Timetable, trip: TripIdx, leg: &Leg) -> Option<Vec<CallIdx>> {
    let mut stations = Stations::from_list(std::mem::take(&mut tt.stations));
    let calls = leg_calls(leg, &HashMap::new(), &mut stations);
    tt.stations = stations.list;
    let known = &tt.trips.get(trip.0)?.calls;
    let close = |a: Option<Time>, b: Option<Time>| {
        a.zip(b).is_none_or(|(a, b)| a.planned.duration_since(b.planned).abs() <= SAME_TIME)
    };
    let mut shared = false;
    for call in &calls {
        if let Some(k) = known.iter().find(|k| k.station == call.station) {
            if !(close(call.arrival, k.arrival) && close(call.departure, k.departure)) {
                return None;
            }
            shared = true;
        }
    }
    let times = known.iter().filter_map(Call::planned);
    let (lo, hi) = times.clone().min().zip(times.max())?;
    let added: Vec<Call> = calls
        .into_iter()
        .filter(|c| known.iter().all(|k| k.station != c.station))
        .filter(|c| c.planned().is_some_and(|t| lo < t && t < hi))
        .collect();
    if !shared || added.is_empty() {
        return None;
    }
    let trip = tt.trips.get_mut(trip.0)?;
    let old = std::mem::take(&mut trip.calls).into_iter().enumerate().map(|(i, c)| (Some(i), c));
    let mut all: Vec<(Option<usize>, Call)> = old.chain(added.into_iter().map(|c| (None, c))).collect();
    all.sort_by_key(|(_, c)| c.planned());
    let mut remap = vec![CallIdx(0); all.iter().filter(|(old, _)| old.is_some()).count()];
    for (new, (old, _)) in all.iter().enumerate() {
        if let Some(slot) = old.and_then(|old| remap.get_mut(old)) {
            *slot = CallIdx(new);
        }
    }
    // The search rode the known calls at their times: only the added stops
    // change, and those no later than the next known call.
    let kept: Vec<Option<(Option<Time>, Option<Time>)>> =
        all.iter().map(|(old, c)| old.map(|_| (c.arrival, c.departure))).collect();
    trip.calls = all.into_iter().map(|(_, c)| c).collect();
    // The added stops' times follow DB's delays the same way as every train's,
    // or none at all: Transitous' live times are delays too.
    if tt.delays_ignored {
        drop_delays(&mut trip.calls);
    } else {
        propagate_delays(&mut trip.calls);
        let mut next: Option<Timestamp> = None;
        for (call, kept) in trip.calls.iter_mut().zip(kept).rev() {
            if let Some((arrival, departure)) = kept {
                (call.arrival, call.departure) = (arrival, departure);
                next = arrival.or(departure).map(|t| t.actual);
            } else if let Some(next) = next {
                for time in [&mut call.arrival, &mut call.departure].into_iter().flatten() {
                    time.actual = time.actual.min(next);
                }
            }
        }
    }
    Some(remap)
}

/// Fetched boards per station index.
type Boards = HashMap<StationIdx, Board>;

/// Hour starts covering `[lo - margin, hi + margin]`, capped.
fn hours(lo: Timestamp, hi: Timestamp) -> Vec<Timestamp> {
    let hour = TimestampRound::new().smallest(Unit::Hour).mode(RoundMode::Floor);
    let Some(Ok(mut t)) = lo.checked_sub(BOARD_MARGIN).ok().map(|t| t.round(hour)) else {
        return Vec::new();
    };
    let end = checked::later_or_max(hi, BOARD_MARGIN);
    let mut out = Vec::new();
    while t <= end && out.len() < MAX_HOURS_PER_STATION {
        out.push(t);
        let Some(next) = t.checked_add(SignedDuration::from_hours(1)).ok() else { break };
        t = next;
    }
    out
}

/// A stop as a planner gives it, or a name on a board's train's route (only
/// the name), for the sources to identify (`BoardSource::identify`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Spot<'a> {
    pub name: &'a str,
    /// The planner's id for the stop.
    pub stop_id: Option<&'a str>,
    /// The planner's id for the stop's station.
    pub station_id: Option<&'a str>,
    pub position: Option<(f64, f64)>,
    /// The planner's time zone for the stop, if it gives one.
    pub tz: Option<&'a str>,
    /// What other sources identified it as.
    pub idents: &'a [Ident],
    /// Whether its board is asked for (a corridor's station, one on a
    /// board's train's route): worth a request to find it, unlike each stop
    /// a train passes.
    pub board: bool,
    /// Whether trains stop there. An end of the search none of the planners'
    /// trains stops at may be a bus stop near a station, not the station.
    pub rail: bool,
}

impl<'a> Spot<'a> {
    /// A station known only by `name`, whose board is asked for, as a train's
    /// route names it.
    pub fn named(name: &'a str) -> Self {
        Self { name, board: true, rail: true, ..Self::default() }
    }

    /// Whether only its name is known: a name on a route, which could be
    /// any source's station.
    pub const fn name_only(&self) -> bool {
        self.stop_id.is_none() && self.station_id.is_none() && self.position.is_none() && self.idents.is_empty()
    }
}

/// What a source makes of a place (`BoardSource::identify`).
#[derive(Debug, PartialEq, Eq)]
pub enum Identified {
    /// Not one of its stations.
    Not,
    /// One of its stations.
    Found(Ident),
    /// One of its stations as far as it can tell, but not found among them:
    /// this warning.
    Missing(String),
    /// Its lookup failed: this warning. Whether the place is one of its
    /// stations is unknown, so a board found for another source's station
    /// there could be a partial one (`route_station`).
    Failed(String),
    /// It can't tell, nor give the place's board this search (Trafikverket
    /// without its station list, which its boards need too; DB's Timetables
    /// refusing the credentials): this warning, said once. For the place it
    /// is as `Not`: no board of its can be lost, so it keeps no other source's
    /// station from being boarded, as a lookup failing does.
    Unavailable(String),
    /// Perhaps one of its stations, but finding out takes a request, worth
    /// making only where the station's board is asked for (`Spot::board`).
    Later,
}

/// A station's board as its source gives it.
#[derive(Debug, Default)]
pub struct Board {
    /// Its trains (DB's, Rejseplanen's), each joined with its visits on the
    /// other boards by `Visit::trip`.
    pub visits: Vec<Visit>,
    /// The whole runs of its trains, where the source knows every stop of
    /// them (Trafikverket).
    pub runs: Vec<Run>,
    /// Planners' rides from the station, each up to its last stop
    /// (Transitous's departures standing in for Trafikverket's): trains as
    /// the rough routes' are, merged into them by their trip id.
    pub legs: Vec<Leg>,
    /// Which product classes it covers per hour: all of a covered hour's
    /// trains of a class are on it.
    pub coverage: Coverage,
}

/// A station's board asked of its source (`BoardSource::board`).
pub struct Ask<'a> {
    pub station: &'a Station,
    /// The source's id for it (`BoardSource::board_id`).
    pub id: &'a str,
    pub hours: &'a [Timestamp],
    /// Gets each hour's trains as its board comes.
    pub seen: &'a (dyn Fn(Timestamp, &[Visit]) + Sync),
    /// Whether the station is a change point of the trains boarded before
    /// (`BoardSource::change_points`), not a corridor's station nor one on a
    /// train's route: there Trafikverket skips the commuter trains' runs.
    pub discovered: bool,
}

/// Why a source gives no board.
#[derive(Debug)]
pub enum Unboarded {
    /// It doesn't publish the board's hours yet (Trafikverket past its
    /// horizon): the next source by precedence gives it, nothing said.
    Unpublished,
    /// It failed: a warning (`BoardSource::failure`), and the next source by
    /// precedence gives it.
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for Unboarded {
    fn from(e: anyhow::Error) -> Self {
        Self::Failed(e)
    }
}

/// A station worth boarding too, as a source finds it on its boards' trains
/// (`BoardSource::change_points`).
#[derive(Debug, Clone, PartialEq)]
pub struct ChangePoint {
    /// What the source knows it as.
    pub ident: Ident,
    pub position: Option<(f64, f64)>,
    /// When its board is wanted.
    pub span: (Timestamp, Timestamp),
}

/// A train's whole run as a board source announces it (Trafikverket):
/// its stops in time order, at the source's stations.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub label: String,
    /// Train numbers; a run can change number on the way.
    pub numbers: Vec<u32>,
    pub class: Option<ProductClass>,
    pub headsign: Option<String>,
    pub stops: Vec<RunStop>,
}

/// A stop of a [`Run`]: the events the source announces there.
#[derive(Debug, Clone, PartialEq)]
pub struct RunStop {
    /// The station as the source knows it; the run's route names it by its name.
    pub ident: Ident,
    pub position: Option<(f64, f64)>,
    pub arrival: Option<Moment>,
    pub departure: Option<Moment>,
}

/// An arrival or departure of a [`Run`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub planned: Timestamp,
    /// Actual time once passed, else the forecast, if there is one.
    pub live: Option<Timestamp>,
    pub cancelled: bool,
}

/// A service listing stations' trains by the hour (DB, Rejseplanen,
/// Trafikverket): which stations it has, and their boards. Its trains join
/// other sources' by `Visit::trip`, "number@start", or come as whole runs;
/// its trains' routes name stations as its `Ident::name`s do.
pub trait BoardSource: Sync {
    /// Its name: its `Ident`s' source, and as warnings call it ("DB board
    /// 8000105: …").
    fn name(&self) -> &'static str;
    /// Whether its boards, once one came, settle which of the planners' trains
    /// are copies of one train, so `merge` matches them by shared times, not
    /// only by number (`planners_only`): DB's do, all of Germany's trains;
    /// Trafikverket's, all of Sweden's, and Transitous's departures standing
    /// in for them. Rejseplanen's, asked without a key and only in Denmark,
    /// don't.
    fn settles_copies(&self) -> bool {
        false
    }
    /// Which of its stations `place` is, if any. None by default: a source
    /// boarding another's stations (Transitous's departures, Trafikverket's).
    fn identify<'a>(&'a self, place: Spot<'a>) -> BoxFuture<'a, Identified> {
        let _ = place;
        Box::pin(async { Identified::Not })
    }
    /// Its id for `station` if it has the station's board: one listing all of
    /// the station's trains of the classes it covers. Every station it knows,
    /// unless it lists only some operators' trains there.
    fn board_id<'a>(&self, station: &'a Station) -> Option<&'a str> {
        station.id(self.name())
    }
    /// The board `ask` is for: the trains at its station during its hours,
    /// and which product classes the board covers per hour.
    fn board<'a>(&'a self, ask: &'a Ask<'a>) -> BoxFuture<'a, Result<Board, Unboarded>>;
    /// The boards `asks` are for, each's in turn: together, where a source
    /// fetches what they share once (Trafikverket, its trains' runs).
    fn boards<'a>(&'a self, asks: &'a [Ask<'a>]) -> BoxFuture<'a, Vec<Result<Board, Unboarded>>> {
        Box::pin(join_all(asks.iter().map(|ask| self.board(ask))))
    }
    /// The warning when its board of `id` fails with `e`; one alike for every
    /// station is said once.
    fn failure(&self, id: &str, e: &anyhow::Error) -> String {
        format!("{} board {id}: {e:#}", self.name())
    }
    /// Stations to board too, off the boards so far, found on what those
    /// show (`boards`, every source's, at their stations): where its trains
    /// there can be changed for others a planner doesn't name, near the
    /// `line` between the ends if their positions are known. None by default.
    fn change_points(&self, boards: &[(&Station, &Board)], line: Option<((f64, f64), (f64, f64))>) -> Vec<ChangePoint> {
        let _ = (boards, line);
        Vec::new()
    }
    /// Whether its names for stations replace any a feed gave them
    /// (`Stations::name_by`), not only those that don't say where they are.
    fn names_stations(&self) -> bool {
        false
    }
}

/// The board sources asked, by precedence: a station's board is that of the
/// first that knows it, or the next's if that board fails or isn't published.
#[derive(Default)]
pub struct Boarders<'a> {
    sources: Vec<&'a dyn BoardSource>,
}

impl<'a> Boarders<'a> {
    /// `source`, if asked, after those so far.
    #[must_use]
    pub fn then<S: BoardSource>(mut self, source: Option<&'a S>) -> Self {
        if let Some(source) = source {
            self.sources.push(source);
        }
        self
    }

    /// What the sources identify `place` as, by precedence, and what they
    /// said: that they lack it, that they failed to look, that they would
    /// look only where its board is asked for. A source finding nothing is
    /// asked again with what the others found, if they found anything (DB's
    /// EVA number shows a station Danish): at most once per source, as each
    /// round but the last finds one more.
    async fn identify(&self, place: Spot<'_>) -> (Vec<Ident>, Said) {
        let mut idents = place.idents.to_vec();
        let mut said = Said::default();
        let mut asking: Vec<&dyn BoardSource> =
            self.sources.iter().copied().filter(|s| idents.iter().all(|i| i.source != s.name())).collect();
        for _ in 0..self.sources.len() {
            let known = idents.len();
            let mut again = Vec::new();
            for source in asking {
                match source.identify(Spot { idents: &idents, ..place }).await {
                    Identified::Not => again.push(source),
                    Identified::Later => {
                        said.later.push(source.name());
                        again.push(source);
                    }
                    Identified::Found(ident) => idents.push(ident),
                    Identified::Missing(warning) => said.missing.push((source.name(), warning)),
                    Identified::Failed(warning) => {
                        said.failed.push(warning);
                        said.failed_by.push(source.name());
                    }
                    Identified::Unavailable(warning) => said.failed.push(warning),
                }
            }
            if idents.len() == known {
                break;
            }
            asking = again;
        }
        (idents, said)
    }

    /// Where `station`'s board comes from, of the sources from the `from`th
    /// on: the first that has it (`BoardSource::board_id`).
    fn source(&self, station: &Station, from: usize) -> Option<Source> {
        self.sources
            .iter()
            .enumerate()
            .skip(from)
            .find_map(|(at, s)| Some(Source { at, id: s.board_id(station)?.to_owned() }))
    }
}

/// Where a station's board comes from: the source `at` in `Boarders`, by
/// its `id` for the station.
struct Source {
    at: usize,
    id: String,
}

/// Where the boards came from.
#[derive(Default)]
struct Taken {
    /// Each board's source, by its place in `Boarders`.
    by: HashMap<StationIdx, usize>,
    /// (A source that hadn't published a station's board, the one that gave it.)
    stood_in: BTreeSet<(&'static str, &'static str)>,
}

/// The boards of `wanted` (station index, source, hours), `discovered` ones
/// (`Ask::discovered`) or not, each source's together; each hour is drawn as
/// its board comes, at the station in `stations`. A board failing or not
/// published, the next source knowing the station gives it: DB's own trains
/// at least, where Rejseplanen's fails; Transitous's departures, where
/// Trafikverket hasn't published its trains. Into `taken`: each board's
/// source, and who stood in for one that hadn't published it.
async fn load_boards(
    boarders: &Boarders<'_>,
    stations: &[Station],
    wanted: Vec<(StationIdx, Source, Vec<Timestamp>)>,
    discovered: bool,
    sketch: &Sketch,
    taken: &mut Taken,
    warnings: &mut Vec<String>,
) -> Boards {
    let seen_at = |idx: StationIdx| {
        move |hour: Timestamp, visits: &[Visit]| {
            if let Some(station) = stations.get(idx.0) {
                sketch.draw_all(|| sketch::board_hour(station, hour, visits));
            }
        }
    };
    let mut boards = Boards::new();
    // With the first source that hadn't published the board, if any.
    let mut pending: Vec<_> = wanted.into_iter().map(|(idx, source, hours)| (idx, source, hours, None)).collect();
    // Each round asks every station's next source: one round per source at most.
    for _ in &boarders.sources {
        let mut of_source: BTreeMap<usize, Vec<_>> = BTreeMap::new();
        for (idx, Source { at, id }, hours, declined) in pending {
            of_source.entry(at).or_default().push((idx, id, hours, declined));
        }
        let fetches = of_source.into_iter().filter_map(|(at, wanted)| {
            let source = *boarders.sources.get(at)?;
            Some(async move {
                let seen: Vec<_> = wanted.iter().map(|&(idx, ..)| seen_at(idx)).collect();
                let (asked, asks): (Vec<_>, Vec<Ask<'_>>) = wanted
                    .iter()
                    .zip(&seen)
                    .filter_map(|((idx, id, hours, declined), seen)| {
                        let station = stations.get(idx.0)?;
                        let ask = Ask { station, id, hours, seen, discovered };
                        Some(((*idx, id.clone(), hours.clone(), *declined), ask))
                    })
                    .unzip();
                let boards = source.boards(&asks).await;
                (at, source, asked.into_iter().zip(boards).collect::<Vec<_>>())
            })
        });
        pending = Vec::new();
        for (at, source, answers) in join_all(fetches).await {
            for ((idx, id, hours, declined), answer) in answers {
                let declined = match answer {
                    Ok(board) => {
                        boards.insert(idx, board);
                        taken.by.insert(idx, at);
                        taken.stood_in.extend(declined.map(|declined| (declined, source.name())));
                        continue;
                    }
                    Err(Unboarded::Failed(e)) => {
                        say(warnings, [source.failure(&id, &e)]);
                        declined
                    }
                    Err(Unboarded::Unpublished) => declined.or_else(|| Some(source.name())),
                };
                let next = stations.get(idx.0).and_then(|s| boarders.source(s, at.saturating_add(1)));
                pending.extend(next.map(|next| (idx, next, hours, declined)));
            }
        }
    }
    boards
}

/// The boards of the corridor's stations and of those found along their
/// trains (`fetch_boards`), then of the change points the sources find on
/// them (`change_point_boards`), with each board's source (its place in
/// `boarders`). `ends` are the (origin, destination) station indices.
async fn all_boards(
    motis: &Motis,
    boarders: &Boarders<'_>,
    stations: &mut Stations,
    corridor: &HashMap<StationIdx, (Timestamp, Timestamp)>,
    ends: (StationIdx, StationIdx),
    discovered: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> (Boards, Taken) {
    let mut taken = Taken::default();
    let mut boards = fetch_boards(motis, boarders, stations, corridor, &mut taken, discovered, warnings).await;
    let position = |i: StationIdx| stations.list.get(i.0).and_then(|s| s.position);
    let line = position(ends.0).zip(position(ends.1));
    change_point_boards(motis, boarders, stations, &mut boards, &mut taken, line, discovered, warnings).await;
    let shared = shared_runs(&boards, &stations.list, &taken.by);
    for visit in boards.values_mut().flat_map(|b| &mut b.visits) {
        if let Some(run) = shared.get(&visit.trip) {
            visit.trip.clone_from(run);
        }
    }
    (boards, taken)
}

/// The run a visit is of, by its id at the first source with a board of it.
fn run_id<'a>(shared: &'a HashMap<String, String>, visit: &'a Visit) -> &'a str {
    shared.get(&visit.trip).unwrap_or(&visit.trip)
}

/// The runs two sources' boards name differently: the later source's id
/// (`Visit::trip`) to the first's. An id is the run's number and planned
/// start, and the sources may differ on the start: RJ 384 leaves Praha hl.n.
/// 06:31 for DB and 06:28 for Rejseplanen, ECE 396 Hamburg Hbf 09:03 and
/// 08:55 (4 Jan 2027), and of RJ 382, cancelled to Dresden that day,
/// Rejseplanen's run starts there, 2 h 22 min later. As two trains, none
/// crossed the border. Two sources' runs of one number are one if they start
/// within `SAME_DAYS_RUN` and each passes a station the other's board has it
/// at: a Danish IC may have an ICE's number. They are paired one to one, those
/// of one id first, then the nearest in time: two runs one source lists stay
/// two (hunter on #215). `source_of` gives each board's source, by its place in
/// `Boarders`.
fn shared_runs(
    boards: &Boards,
    stations: &[Station],
    source_of: &HashMap<StationIdx, usize>,
) -> HashMap<String, String> {
    /// A number's runs by id, and which are one: by source and id.
    type Runs<'a> = (BTreeMap<&'a str, Vec<(StationIdx, &'a Visit)>>, BTreeMap<&'a str, BTreeSet<(usize, &'a str)>>);
    let mut by_number: HashMap<u32, Runs<'_>> = HashMap::new();
    for (&idx, board) in boards {
        let Some(&source) = source_of.get(&idx) else { continue };
        for visit in &board.visits {
            let Some(number) = visit.number else { continue };
            let (runs, groups) = by_number.entry(number).or_default();
            runs.entry(&visit.trip).or_default().push((idx, visit));
            groups.entry(&visit.trip).or_default().insert((source, &visit.trip));
        }
    }
    let route = |visits: &[(StationIdx, &Visit)]| -> HashSet<String> {
        let events = visits.iter().flat_map(|(_, v)| [&v.arrival, &v.departure]).flatten();
        events.flat_map(|e| e.planned_path.iter().chain(e.changed_path.iter().flatten())).cloned().collect()
    };
    let passes = |route: &HashSet<String>, visits: &[(StationIdx, &Visit)]| {
        visits.iter().any(|(idx, _)| stations.get(idx.0).is_some_and(|s| s.named_on(route)))
    };
    let mut shared = HashMap::new();
    for (runs, groups) in by_number.into_values() {
        let mut near = Vec::new();
        for (&a, at_a) in &runs {
            let Some(start) = board::trip_start(a) else { continue };
            for (&b, at_b) in runs.range::<str, _>((Bound::Excluded(a), Bound::Unbounded)) {
                let Some(apart) = board::trip_start(b).map(|other| other.duration_since(start).abs()) else { continue };
                if apart < SAME_DAYS_RUN && passes(&route(at_a), at_b) && passes(&route(at_b), at_a) {
                    near.push((apart, a, b));
                }
            }
        }
        near.sort_unstable();
        let mut groups: Vec<BTreeSet<(usize, &str)>> = groups.into_values().collect();
        for (_, a, b) in near {
            let (pair, mut others): (Vec<_>, Vec<_>) =
                groups.into_iter().partition(|g| g.iter().any(|&(_, id)| id == a || id == b));
            match pair.as_slice() {
                // A source listing both has them as two trains.
                [x, y] if x.iter().all(|(source, _)| y.iter().all(|(other, _)| source != other)) => {
                    others.push(x.iter().chain(y).copied().collect());
                }
                _ => others.extend(pair),
            }
            groups = others;
        }
        for group in &groups {
            let Some(&(_, first)) = group.first() else { continue };
            for &(_, id) in group.iter().filter(|&&(_, id)| id != first) {
                shared.insert(id.to_owned(), first.to_owned());
            }
        }
    }
    shared
}

/// The boards of the change points the sources find on `boards`' trains
/// (`BoardSource::change_points`: Trafikverket's junctions and termini), near
/// the `line` between the ends, each station once for the first source's
/// span, by whichever source has its board, as discovered stations. Their
/// names, sorted, into `discovered`.
#[expect(clippy::too_many_arguments, reason = "the build's state, passed on")]
async fn change_point_boards(
    motis: &Motis,
    boarders: &Boarders<'_>,
    stations: &mut Stations,
    boards: &mut Boards,
    taken: &mut Taken,
    line: Option<((f64, f64), (f64, f64))>,
    discovered: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    let mut shown: Vec<(StationIdx, &Station, &Board)> =
        boards.iter().filter_map(|(&idx, b)| Some((idx, stations.list.get(idx.0)?, b))).collect();
    shown.sort_unstable_by_key(|&(idx, ..)| idx);
    let shown: Vec<(&Station, &Board)> = shown.into_iter().map(|(_, s, b)| (s, b)).collect();
    let found: Vec<ChangePoint> = boarders.sources.iter().flat_map(|s| s.change_points(&shown, line)).collect();
    let mut spans: BTreeMap<StationIdx, (Timestamp, Timestamp)> = BTreeMap::new();
    for point in found {
        let idx = stations.intern(Sighting {
            name: point.ident.name.as_deref().unwrap_or(&point.ident.id),
            idents: std::slice::from_ref(&point.ident),
            position: point.position,
            ..Sighting::default()
        });
        spans.entry(idx).or_insert(point.span);
    }
    let wanted = spans
        .into_iter()
        .filter_map(|(idx, (lo, hi))| Some((idx, boarders.source(stations.list.get(idx.0)?, 0)?, hours(lo, hi))))
        .collect();
    let found = load_boards(boarders, &stations.list, wanted, true, motis.sketch(), taken, warnings).await;
    let mut names: Vec<String> =
        found.keys().filter_map(|idx| stations.list.get(idx.0)).map(|s| s.name.clone()).collect();
    names.sort();
    discovered.extend(names);
    boards.extend(found);
}

/// Boards for corridor stations, plus stations where long-distance trains
/// call before reaching the next corridor station (e.g. Frankfurt Süd when
/// MOTIS routes the train via Frankfurt Hbf), as their routes name them.
async fn fetch_boards(
    motis: &Motis,
    boarders: &Boarders<'_>,
    stations: &mut Stations,
    corridor: &HashMap<StationIdx, (Timestamp, Timestamp)>,
    taken: &mut Taken,
    discovered: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Boards {
    let wanted = corridor
        .iter()
        .filter_map(|(&idx, &(lo, hi))| Some((idx, boarders.source(stations.list.get(idx.0)?, 0)?, hours(lo, hi))))
        .collect();
    let mut boards = load_boards(boarders, &stations.list, wanted, false, motis.sketch(), taken, warnings).await;

    // A boarded station under any source's name for it, or its own
    // (Transitous names Danish stations as Rejseplanen does), else under one
    // alike (`station_key`): DB's "Kolding st" is Rejseplanen's "Kolding St.",
    // but its "Husum" not Copenhagen's "Husum St.": an exact name goes first,
    // and a German station's (routes have the station table's) is none abroad.
    // In order, so of names alike the same one is taken every time.
    let by_name: BTreeMap<&str, StationIdx> = boards
        .keys()
        .filter_map(|&idx| stations.list.get(idx.0).map(|s| (s, idx)))
        .flat_map(|(s, idx)| s.source_names().chain([s.name.as_str()]).map(move |n| (n, idx)))
        .collect();
    let by_key: HashMap<String, StationIdx> = by_name.iter().map(|(n, &idx)| (board::station_key(n), idx)).collect();
    let names_german = |name: &str| db_stations::by_name(name).is_some_and(|s| s.name == name);
    let alike = |name: &str| {
        let idx = by_key.get(&board::station_key(name))?;
        let abroad = stations.list.get(idx.0).and_then(Station::is_german) == Some(false);
        (!(abroad && names_german(name))).then_some(idx)
    };
    let boarded = |name: &str| by_name.get(name).or_else(|| alike(name)).copied();
    let shared = shared_runs(&boards, &stations.list, &taken.by);
    // A route's names are its source's: (source, name).
    let mut between: HashMap<(usize, String), (usize, Timestamp, Timestamp)> = HashMap::new();
    for (idx, board) in &boards {
        let Some(&at) = taken.by.get(idx) else { continue };
        for visit in board.visits.iter().filter(|v| v.class == Some(ProductClass::LongDistance)) {
            let Some(departure) = &visit.departure else { continue };
            let Some(t_from) = departure.planned else { continue };
            let path = departure.path();
            let Some((next, next_idx)) = path.iter().enumerate().find_map(|(i, name)| Some((i, boarded(name)?))) else {
                continue;
            };
            let t_to = boards
                .get(&next_idx)
                .and_then(|later| later.visits.iter().find(|w| run_id(&shared, w) == run_id(&shared, visit)))
                .and_then(|w| w.arrival.as_ref()?.planned)
                // Only a range to fetch boards for; past representable time it is open-ended.
                .unwrap_or_else(|| checked::later_or_max(t_from, SignedDuration::from_hours(1)));
            for name in path.iter().take(next) {
                let entry = between.entry((at, name.clone())).or_insert((0, t_from, t_to));
                *entry = (entry.0.saturating_add(1), entry.1.min(t_from), entry.2.max(t_to));
            }
        }
    }
    let mut between: Vec<_> = between.into_iter().collect();
    between.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));
    between.truncate(MAX_DISCOVERED);

    // Each name's station (`route_station`) at the stop MOTIS has under it,
    // so feeds naming it differently unify, and trains there can be looked
    // up; discovered if a source has its board. A stop MOTIS lacks is no
    // error; failing to ask is, as the station then has no position or id.
    // One abroad is none of a German station's name.
    let is_stop = |stop: &Stop, name: &str| {
        let abroad = crate::db::is_german(None, stop.position) == Some(false);
        board::same_place(&stop.name, name) && !(abroad && names_german(name))
    };
    let lookups = between.iter().map(|((at, name), _)| async move {
        let stop = motis.find_stop(name).await.map(|(stop, _)| stop.filter(|s| is_stop(s, name)));
        let at_stop = stop.as_ref().ok().and_then(Option::as_ref);
        (route_station(boarders, *at, name, at_stop).await, stop)
    });
    // Per station: its first name, the span of all its names' mentions (a
    // station named on DB's and Rejseplanen's routes alike, as Schleswig)
    // and what the routes' sources said of them; its source once all its
    // names have added their idents (DB's "Tinglev" and Rejseplanen's
    // "Tinglev St.", hunter on #180).
    let mut found: Vec<(StationIdx, &str, Timestamp, Timestamp, Vec<Lacking>)> = Vec::new();
    for (((at, name), (_, lo, hi)), ((idents, said), stop)) in between.iter().zip(join_all(lookups).await) {
        let stop = stop.unwrap_or_else(|e| {
            warnings.push(format!("MOTIS stop lookup for {name}: {e:#}"));
            None
        });
        say(warnings, said.failed);
        if idents.is_empty() {
            warnings.extend(said.missing.into_iter().map(|(_, w)| w));
            continue;
        }
        let named = idents.iter().find_map(|i| i.name.as_deref()).unwrap_or(name);
        let idx = stations.intern(Sighting {
            name: named,
            idents: &idents,
            position: stop.as_ref().and_then(|s| s.position),
            motis_id: stop.as_ref().map(|s| s.id.as_str()),
            bus: false,
        });
        // The route's source lacking its own name is worth saying only if no
        // board is found for it (Schleswig on Rejseplanen's routes, DB's).
        let own = boarders.sources.get(*at).map(|s| s.name());
        let said = said.missing.into_iter().map(|(by, w)| (if Some(by) == own { "" } else { by }, w));
        if let Some((_, _, from, until, missing)) = found.iter_mut().find(|(i, ..)| *i == idx) {
            (*from, *until) = ((*from).min(*lo), (*until).max(*hi));
            missing.extend(said);
        } else {
            found.push((idx, name, *lo, *hi, said.collect()));
        }
    }
    let mut wanted = Vec::new();
    for (idx, name, lo, hi, missing) in found {
        // What the routes' sources said they lack, of a station no board is
        // found for, and the other sources' of one whose board falls to a
        // source after them (Rejseplanen has no rail station of a Danish one
        // DB found; but its "Tinglev St." gives DB's "Tinglev" its number and
        // board, and DB lacking Rejseplanen's names says nothing then). A
        // route's own source's is tagged "".
        let source = stations.list.get(idx.0).and_then(|s| boarders.source(s, 0));
        let before =
            |by: &str| source.as_ref().is_none_or(|s| boarders.sources.iter().take(s.at).any(|b| b.name() == by));
        warnings.extend(missing.into_iter().filter(|(by, _)| before(by)).map(|(_, w)| w));
        let Some(source) = source else { continue };
        if !boards.contains_key(&idx) {
            let named = stations.list.get(idx.0).map_or(name, |s| s.name.as_str());
            discovered.push(named.to_owned());
            wanted.push((idx, source, hours(lo, hi)));
        }
    }
    boards.extend(load_boards(boarders, &stations.list, wanted, false, motis.sketch(), taken, warnings).await);
    one_board_per_stop(&mut boards, &stations.list, |i| {
        taken.by.get(&i).and_then(|&at| boarders.sources.get(at)).map(|s| s.name())
    });
    boards
}

/// Each station's trains on one board. A board may list the trains of other
/// stations too, naming the stop by its source's id (`Visit::stop`):
/// OpenBoards' boards are of an interchange area, so two of its stations
/// boarded (Köln Messe/Deutz and its platforms 11-12, which have an EVA number
/// of their own) would each list the other's trains, calling at both at once. A
/// train goes on the board of the station it calls at if that lists it, else
/// on the first board listing it: the boards of an area may cover different
/// hours. A board keeps covering only the classes it still lists. `source_of`
/// gives each board's source.
fn one_board_per_stop(
    boards: &mut Boards,
    stations: &[Station],
    source_of: impl Fn(StationIdx) -> Option<&'static str>,
) {
    let boarded: HashMap<&str, StationIdx> =
        boards.keys().filter_map(|&i| Some((stations.get(i.0)?.id(source_of(i)?)?, i))).collect();
    let mut order: Vec<StationIdx> = boards.keys().copied().collect();
    order.sort_unstable();
    // By (stop, trip): a train at a stop.
    let mut owner: HashMap<(String, String), StationIdx> = HashMap::new();
    for i in order {
        for v in boards.get(&i).into_iter().flat_map(|b| &b.visits) {
            let Some(stop) = v.stop.as_deref() else { continue };
            let own = boarded.get(stop) == Some(&i);
            let key = (stop.to_owned(), v.trip.clone());
            if own || !owner.contains_key(&key) {
                owner.insert(key, i);
            }
        }
    }
    for (i, board) in boards.iter_mut() {
        let moved: Vec<Visit> = board
            .visits
            .extract_if(.., |v| v.stop.as_ref().is_some_and(|s| owner.get(&(s.clone(), v.trip.clone())) != Some(i)))
            .collect();
        board.coverage.drop_moved(&moved, &board.visits);
    }
}

/// The station a name on the route of the `at`th source's train is: that
/// source's, then the others' by what it found and by MOTIS's `stop` there
/// (DB's 86 EVA number makes Padborg Rejseplanen's). A name it doesn't know
/// may be another source's station under that source's name (Rejseplanen's
/// routes name Schleswig as DB does): the others are asked about MOTIS's
/// stop of that name, if MOTIS has one. Asked about the bare name, another
/// source could take a namesake (Rejseplanen's "Husum St." in Copenhagen for
/// DB's Husum), fail and block the name, and cost a request for every name
/// DB lacks in a German search. The idents, and what was said: `missing`
/// (the route's source lacking the name) worth saying only if no board is
/// found for it, `failed` (and the others lacking a station found) always.
async fn route_station(boarders: &Boarders<'_>, at: usize, name: &str, stop: Option<&Stop>) -> (Vec<Ident>, Said) {
    let spot = |idents| Spot {
        station_id: stop.map(|s| s.id.as_str()),
        position: stop.and_then(|s| s.position),
        idents,
        ..Spot::named(name)
    };
    let Some(own) = boarders.sources.get(at) else { return (Vec::new(), Said::default()) };
    let mut said = Said::default();
    match own.identify(Spot::named(name)).await {
        Identified::Found(ident) => {
            let found = [ident];
            let (idents, others) = boarders.identify(spot(&found)).await;
            // A source after the route's failing to look, the station may be
            // that one's, the general one the earlier fall back on: the
            // route's source's board there could be a partial one
            // (Rejseplanen's Flensburg St., where DB has all trains, hunter
            // on #180). Not boarded, as when the route's source fails. A
            // source before it failing leaves the route's board, as a
            // corridor station gets DB's when Rejseplanen fails (Padborg on
            // DB's route).
            let after = |name: &&str| boarders.sources.iter().skip(at).skip(1).any(|s| s.name() == *name);
            let failed = others.failed_by.iter().any(after);
            // Another source lacking a station the route's found is worth
            // saying, unless another name gives the station its number
            // (`fetch_boards`).
            said.missing.extend(others.missing);
            said.failed.extend(others.failed);
            return (if failed { Vec::new() } else { idents }, said);
        }
        Identified::Missing(warning) => said.missing.push((own.name(), warning)),
        // Whether the route's source has it is unknown: another source's
        // station there could be a partial board of its (Rejseplanen's
        // Flensburg St. for DB's Flensburg, hunter on #180).
        Identified::Failed(warning) => {
            said.failed.push(warning);
            return (Vec::new(), said);
        }
        Identified::Unavailable(warning) => said.failed.push(warning),
        Identified::Not | Identified::Later => {}
    }
    if stop.is_none() {
        return (Vec::new(), said);
    }
    let others = Boarders { sources: boarders.sources.iter().copied().filter(|s| s.name() != own.name()).collect() };
    let (idents, others_said) = others.identify(spot(&[])).await;
    // The others lacking it says nothing the route's source didn't.
    said.failed.extend(others_said.failed);
    (idents, said)
}

/// A source and its warning that it lacks a place.
type Lacking = (&'static str, String);

/// What the sources said looking a place up.
#[derive(Debug, Default)]
struct Said {
    /// That they lack it, by source.
    missing: Vec<Lacking>,
    /// That their lookup failed, or that they can't look this search
    /// (`Identified::Unavailable`).
    failed: Vec<String>,
    /// The sources whose lookup failed (`Identified::Failed`).
    failed_by: Vec<&'static str>,
    /// The sources that would look it up only where its board is asked for
    /// (`Identified::Later`).
    later: Vec<&'static str>,
}

/// A train known in full from a board feed, with its route's station names,
/// how far that route goes, its planned timetable (cancelled events too), the
/// stretches it doesn't run and the stations it comes from and goes to.
type Fed = (Trip, HashSet<String>, Known, Signature, Vec<Gap>, Ends);

/// The station names of a train's route before its first board call and past
/// its last (empty for Trafikverket's, which announces each stop).
type Ends = (HashSet<String>, HashSet<String>);

/// Whether a train with ends `a` comes from where one with ends `b` goes:
/// with the same calls, they meet there running opposite ways. The S2s to
/// Altona and to Aumühle both arrive at Hamburg Dammtor at 11:00 and leave at
/// 11:01 (16 Dec 2026). DB's paths name both ends, so one way round tells.
fn opposite(a: &Ends, b: &Ends) -> bool {
    !a.0.is_disjoint(&b.1)
}

/// Between which planned times a train's route names every station it calls
/// at: `None` for its start or end. DB's path lists the whole run, so its
/// trains' routes are known throughout. Trafikverket announces a train only
/// in Sweden: Öresundståg 1043 Göteborg C → Köpenhamn H (its `ToLocation`) is
/// announced up to its departure from Hyllie 09:29 (21 Dec 2026), so its
/// route says nothing of København H past it.
type Known = (Option<Timestamp>, Option<Timestamp>);

/// A board source's whole run as a train, its stops interned.
fn run_trip(run: &Run, stations: &mut Stations) -> Fed {
    let time = |m: Option<Moment>| m.map(|m| Time { planned: m.planned, actual: m.live.unwrap_or(m.planned) });
    let mut calls = Vec::new();
    let mut planned = Signature::new();
    let mut route = HashSet::new();
    // As for DB's trains in `merge`: where it ends and starts again.
    let mut gaps = Vec::new();
    let mut end = None;
    // A known new end with no new start yet: as for DB's trains in `merge`.
    let mut open = false;
    for stop in &run.stops {
        let name = stop.ident.name.as_deref().unwrap_or(&stop.ident.id);
        let idx = stations.intern(Sighting {
            name,
            idents: std::slice::from_ref(&stop.ident),
            position: stop.position,
            ..Sighting::default()
        });
        route.insert(name.to_owned());
        // A train turned short: its arrival at the new end runs, the departure
        // is cancelled (and the reverse at a new start). Only a stop cancelled
        // both ways is one the train doesn't call at.
        let cancelled = [stop.arrival, stop.departure].into_iter().flatten().all(|m| m.cancelled);
        let running = |m: Option<Moment>| m.filter(|m| cancelled || !m.cancelled);
        // Trafikverket announces only some events: a stop where the train
        // starts again may have no arrival, and one without an arrival is the
        // origin only if nothing came before it.
        let new_start = !cancelled && stop.arrival.map_or_else(|| end.is_some(), |m| m.cancelled);
        // Announced departing with nothing before it, or starting again after a
        // short turn: where the run starts.
        let mut starts = !cancelled && calls.is_empty() && stop.arrival.is_none() && stop.departure.is_some();
        if new_start && let Some(start) = running(stop.departure).map(|m| m.planned) {
            gaps.push((end, start, None));
            starts = true;
        } else if open
            && !cancelled
            && let Some(start) = running(stop.arrival).or_else(|| running(stop.departure)).map(|m| m.planned)
        {
            gaps.push((end, start, None));
            starts = true;
        }
        if !cancelled {
            let ends = stop.departure.is_some_and(|m| m.cancelled);
            end = stop.arrival.filter(|_| ends).map(|m| m.planned);
            open = end.is_some();
        } else if calls.is_empty() && stop.arrival.is_none() {
            end = Some(Timestamp::MIN);
        }
        planned.push((idx, stop.arrival.map(|m| m.planned), stop.departure.map(|m| m.planned)));
        let (arrival, departure) = (running(stop.arrival), running(stop.departure));
        calls.push(Call {
            station: idx,
            arrival: time(arrival),
            departure: time(departure),
            cancelled,
            from_board: true,
            several_stops: false,
            stop: None,
            starts: Some(starts),
            // Trafikverket announces the events passengers use: 3943 Stockholm
            // C → Malmö C only departs Södertälje syd (Transitous: boarding
            // only), 3940 the other way only arrives there. Where it announces
            // both, it says nothing: 3943 departs Hässleholm, where Transitous
            // has it set down only.
            access: Access { board: departure.is_none().then_some(false), alight: arrival.is_none().then_some(false) },
        });
    }
    if open && let Some(end) = end {
        gaps.push((Some(end), Timestamp::MAX, None));
    }
    let trip = Trip {
        label: run.label.clone(),
        numbers: run.numbers.clone(),
        class: run.class,
        is_train: true,
        operators: Vec::new(),
        headsign: run.headsign.clone(),
        calls,
        from_planner: false,
    };
    // Announced arriving where it is first announced, or departing where it
    // is last, the train runs on beyond: its route is known only between.
    let first = trip.calls.first().and_then(|c| c.arrival).map(|t| t.planned);
    let last = trip.calls.last().and_then(|c| c.departure).map(|t| t.planned);
    (trip, route, (first, last), planned, gaps, Ends::default())
}

/// Whole seconds of a float, rounded and clamped to what a timetable needs.
#[expect(clippy::cast_possible_truncation, reason = "rounded and clamped to a range i64 holds")]
pub const fn whole_seconds(s: f64) -> i64 {
    s.round().clamp(-1e12, 1e12) as i64
}

/// A train's calls as (station, planned arrival, planned departure).
type Signature = Vec<(StationIdx, Option<Timestamp>, Option<Timestamp>)>;
/// A train seen at a station: (trip, planned arrival, planned departure).
type Seen = (usize, Option<Timestamp>, Option<Timestamp>);
/// Two times: (one copy's, the other's) planned time at a station, or (earliest, latest).
type Span = (Timestamp, Timestamp);
/// A stretch a DB train turned short doesn't run: (where it ends, if a board
/// says so; its new start; else the planned departure of its last running
/// call and that departure's changed route, if any). Its origin cancelled, it
/// ends before anything.
type Gap = (Option<Timestamp>, Timestamp, Option<(Timestamp, Vec<String>)>);
/// The trains a copy matched to a train goes into: its coupled portions that
/// run. Empty for a train not coupled: the copy goes into it alone.
type Copies = Vec<usize>;
/// The trains `join_coupled` keeps, with their routes, gaps and copies.
type Joined = (Vec<Trip>, Vec<HashSet<String>>, Vec<Known>, Vec<Vec<Gap>>, Vec<Copies>);

/// DB trains from the boards, one per trip in trip id order.
fn db_trips(stations: &[Station], boards: &Boards) -> Vec<Fed> {
    let mut runs: HashMap<&str, Vec<(StationIdx, &Visit)>> = HashMap::new();
    for (&idx, board) in boards {
        for v in &board.visits {
            runs.entry(v.trip.as_str()).or_default().push((idx, v));
        }
    }
    let mut runs: Vec<_> = runs.into_iter().collect();
    runs.sort_by_key(|(id, _)| *id);
    runs.into_iter().map(|(_, calls)| board_trip(stations, calls)).collect()
}

/// A DB train from its visits on the boards, with every station name its
/// route mentions and the stretches it doesn't run.
fn board_trip(stations: &[Station], mut calls: Vec<(StationIdx, &Visit)>) -> Fed {
    // By planned time: OpenBoards gives no position for a departure whose
    // arrival wasn't asked for, and Timetables' positions don't match its.
    calls.sort_by_key(|(_, v)| {
        let planned = |e: &Option<Event>| e.as_ref().and_then(|e| e.planned);
        (planned(&v.arrival).or_else(|| planned(&v.departure)), v.seq)
    });
    let mut route = HashSet::new();
    for &(idx, v) in &calls {
        route.extend(stations.get(idx.0).into_iter().flat_map(Station::source_names).map(str::to_owned));
        for e in [&v.arrival, &v.departure].into_iter().flatten() {
            route.extend(e.path().iter().cloned());
        }
    }
    // Where it comes from before its first board call, and goes past its last.
    let path = |e: Option<&Event>| e.map(|e| e.path().iter().cloned().collect()).unwrap_or_default();
    let ends = (
        path(calls.first().and_then(|(_, v)| v.arrival.as_ref())),
        path(calls.last().and_then(|(_, v)| v.departure.as_ref())),
    );
    let mut labels: HashMap<String, usize> = HashMap::new();
    for (_, v) in calls.iter().filter(|(_, v)| v.category.is_some()) {
        let count = labels.entry(v.label()).or_default();
        *count = count.saturating_add(1);
    }
    let label = labels
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
        .map_or_else(|| calls.first().map(|(_, v)| v.label()).unwrap_or_default(), |(l, _)| l);
    let numbers: Vec<u32> = calls.iter().filter_map(|(_, v)| v.number).collect::<BTreeSet<_>>().into_iter().collect();
    // As in `run_trip`: IRIS cancels a short turn's events one by one, so
    // only a stop cancelled both ways isn't called at.
    let mut board_calls: Vec<Call> = calls
        .iter()
        .map(|&(station, v)| {
            let events = || [&v.arrival, &v.departure].into_iter().flatten();
            let cancelled = events().next().is_some() && events().all(|e| e.cancelled);
            let running = |e: Option<&Event>| e.filter(|e| cancelled || !e.cancelled).and_then(Time::from_event);
            // IRIS hides the events travellers may not use ("hi"): the ICE
            // southwards arrives at Hamburg-Harburg hidden, as Transitous'
            // drop-off rule says. A half without an event says nothing.
            let open = |e: &Option<Event>| e.as_ref()?.hidden.map(|hidden| !hidden);
            Call {
                station,
                arrival: running(v.arrival.as_ref()),
                departure: running(v.departure.as_ref()),
                cancelled,
                from_board: true,
                several_stops: false,
                stop: v.stop.clone(),
                access: Access { board: open(&v.departure), alight: open(&v.arrival) },
                starts: Some(v.starts),
            }
        })
        .collect();
    // A train turned short and started again further on doesn't run the
    // stretch between. Where it ends is known if it has a board there: the
    // last call that runs has its departure alone cancelled. A train whose
    // origin (a board without arrival) is cancelled runs nowhere before its
    // new start; without boards before, it may have run anywhere.
    let mut gap = Vec::new();
    let mut end = None;
    // Where no board says where it ends: the end of the last running
    // departure's changed route (IRIS's cpth), which is cut short.
    let mut ends_at: Option<(Timestamp, Vec<String>)> = None;
    // A known new end with no boarded new start yet: the train starts
    // again at the latest at the next call that runs, if any.
    let mut open = false;
    for (call, (_, v)) in board_calls.iter_mut().zip(&calls) {
        let new_start = v.arrival.as_ref().is_some_and(|e| e.cancelled) && !call.cancelled;
        // A cancelled origin starts nothing; a new start after a short turn does.
        call.starts = Some((v.starts && !call.cancelled) || new_start || (open && !call.cancelled));
        if new_start && let Some(start) = call.departure.map(|t| t.planned) {
            gap.push((end, start, end.is_none().then(|| ends_at.clone()).flatten()));
        } else if open
            && !call.cancelled
            && let Some(start) = call.planned()
        {
            gap.push((end, start, None));
        }
        if !call.cancelled {
            let ends = v.departure.as_ref().is_some_and(|e| e.cancelled);
            end = call.arrival.filter(|_| ends).map(|t| t.planned);
            open = end.is_some();
            ends_at = v
                .departure
                .as_ref()
                .filter(|e| !e.cancelled)
                .and_then(|e| Some((call.departure?.planned, e.changed_path.clone().filter(|p| !p.is_empty())?)));
        } else if v.arrival.is_none() {
            end = Some(Timestamp::MIN);
        }
    }
    if open && let Some(end) = end {
        gap.push((Some(end), Timestamp::MAX, None));
    } else if board_calls.last().is_some_and(|c| c.cancelled)
        && let Some(ends_at) = ends_at
    {
        // Only cut short, with no board at its new end: its last boards
        // aren't called at, so it ends where its changed route does.
        gap.push((None, Timestamp::MAX, Some(ends_at)));
    }
    let planned_time = |e: &Option<Event>| e.as_ref().and_then(Time::from_event).map(|t| t.planned);
    let planned =
        calls.iter().map(|&(station, v)| (station, planned_time(&v.arrival), planned_time(&v.departure))).collect();
    let trip = Trip {
        label,
        numbers,
        class: calls.iter().find_map(|(_, v)| v.class),
        is_train: true,
        operators: Vec::new(),
        headsign: calls.iter().rev().find_map(|(_, v)| v.departure.as_ref()?.path().last().cloned()),
        calls: board_calls,
        from_planner: false,
    };
    (trip, route, (None, None), planned, gap, ends)
}

/// Coupled trains (e.g. ICE 774 + ICE 2808) appear as separate runs with the
/// same timetable; while they run together they are one train for us. A run
/// cancelled where the other isn't, or not running a stretch the other does
/// (a portion that doesn't run, or is cut short), is a train of its own; so
/// is one whose route goes where the other's doesn't, and the other's where
/// its own doesn't: they part past the boards. Two runs meeting at the boards
/// running opposite ways (`opposite`) aren't coupled at all. The trains kept,
/// in order, with their routes, the stretches they don't run, and the trains
/// a copy of each goes into (`Copies`).
fn join_coupled(trips: impl IntoIterator<Item = Fed>) -> Joined {
    // A departure cancelled alone is dropped like one never planned, so
    // the calls don't tell a run cut short from one ending there: its gaps do.
    let mut seen: HashMap<(Signature, Vec<bool>, Vec<Gap>), Vec<usize>> = HashMap::new();
    // Portions kept apart, by their planned timetable. It keeps the events
    // cancelled alone: one ending at C isn't one cut short there.
    let mut portions: HashMap<Signature, Vec<usize>> = HashMap::new();
    let mut kept: Vec<Trip> = Vec::new();
    let mut kept_routes: Vec<HashSet<String>> = Vec::new();
    let mut kept_known: Vec<Known> = Vec::new();
    let mut kept_gaps = Vec::new();
    let mut kept_ends: Vec<Ends> = Vec::new();
    for (trip, route, known, planned, gap, ends) in trips {
        let signature: Signature = trip
            .calls
            .iter()
            .map(|c| (c.station, c.arrival.map(|t| t.planned), c.departure.map(|t| t.planned)))
            .collect();
        let key = (signature, trip.calls.iter().map(|c| c.cancelled).collect(), gap);
        // A route that tells less (no path past the boards, or one ending
        // sooner) runs together with the other as far as DB knows, unless
        // they meet running opposite ways.
        let together = |&i: &usize| {
            kept_routes.get(i).is_some_and(|r| r.is_subset(&route) || route.is_subset(r))
                && kept_ends.get(i).is_some_and(|e| !opposite(e, &ends))
        };
        let twin = seen.get(&key).and_then(|g| g.iter().copied().find(together));
        // The same calls: a twin's route is known as far as the kept one's,
        // DB's (it comes first) throughout.
        if let Some((other, other_route)) = twin.and_then(|i| kept.get_mut(i).zip(kept_routes.get_mut(i))) {
            other.label = format!("{} + {}", other.label, trip.label);
            other.numbers.extend(trip.numbers);
            other_route.extend(route);
            // Coupled runs are one train sold as several products: a call is
            // boarded or left where either lets passengers (NJ 403 hides its
            // events at Frankfurt, IC 60403 coupled to it doesn't). On
            // `Option<bool>`, `max` is that: yes over no, either over unsaid.
            // The same key: the same calls, in order.
            for (kept_call, call) in other.calls.iter_mut().zip(&trip.calls) {
                kept_call.access.board = kept_call.access.board.max(call.access.board);
                kept_call.access.alight = kept_call.access.alight.max(call.access.alight);
            }
        } else {
            portions.entry(planned).or_default().push(kept.len());
            kept_gaps.push(key.2.clone());
            seen.entry(key).or_default().push(kept.len());
            kept.push(trip);
            kept_routes.push(route);
            kept_known.push(known);
            kept_ends.push(ends);
        }
    }
    // Portions kept apart with one timetable are still coupled: a copy of the
    // train, whichever portion's number it names, goes into each portion that
    // runs anywhere. Past the boards they may part (`merge`).
    let mut copies = vec![Copies::new(); kept.len()];
    for group in portions.into_values().filter(|g| g.len() > 1) {
        let runs = |&i: &usize| kept.get(i).is_some_and(|t| t.calls.iter().any(|c| !c.cancelled));
        let running: Copies = group.iter().copied().filter(runs).collect();
        let into = if running.is_empty() { group.clone() } else { running };
        for &i in &group {
            if let Some(c) = copies.get_mut(i) {
                c.clone_from(&into);
            }
        }
    }
    (kept, kept_routes, kept_known, kept_gaps, copies)
}

/// DB trains from the boards and `fed` trains (Trafikverket's), MOTIS trains
/// merged into them by number. The boards win where they have data: a MOTIS
/// stop is dropped if the board train's route omits the station, or the
/// station's board lists other trains of that class for the hour. Copies no
/// board or fed train takes become one, EFA's times winning: by number, and
/// unless `planners_only` also by the same times at two stations; two trips
/// of one source never do. With `planners_only` (no board of DB's or
/// Trafikverket's came) such a copy is merged only if none of its stops, nor
/// either half of one, is lost; a copy a board train (Rejseplanen's) takes
/// still goes in by the board rules.
#[expect(clippy::too_many_lines, reason = "the merge rules read best in one place, in order")]
fn merge(
    stations: &[Station],
    boards: &Boards,
    raw: HashMap<String, PlannerTrip>,
    fed: Vec<Fed>,
    planners_only: bool,
) -> Vec<Trip> {
    let (mut trips, mut routes, known, gaps, copies) = join_coupled(db_trips(stations, boards).into_iter().chain(fed));

    let mut by_number: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, t) in trips.iter().enumerate() {
        for &n in &t.numbers {
            by_number.entry(n).or_default().push(i);
        }
    }
    let covered = |call: &Call, class: Option<ProductClass>| {
        let (Some(class), Some(t)) = (class, call.planned()) else { return false };
        boards.get(&call.station).is_some_and(|b| b.coverage.covers(t, class))
    };
    // Feeds disagree on train numbers ("ICE 76" vs " (2558)"); the same
    // timetable at two stations identifies the same train too.
    let mut at_station: HashMap<StationIdx, Vec<Seen>> = HashMap::new();
    let index = |at_station: &mut HashMap<StationIdx, Vec<Seen>>, i: usize, calls: &[Call]| {
        for c in calls {
            let (arr, dep) = (c.arrival.map(|t| t.planned), c.departure.map(|t| t.planned));
            at_station.entry(c.station).or_default().push((i, arr, dep));
        }
    };
    let close = |a: Option<Timestamp>, b: Option<Timestamp>| matches!((a, b), (Some(a), Some(b)) if a.duration_since(b).abs() <= SAME_TIME);
    for (i, t) in trips.iter().enumerate() {
        index(&mut at_station, i, &t.calls);
    }

    // The trip a copy names by its number, run at its time at a shared stop.
    let numbered = |trips: &[Trip], motis: &Trip| {
        motis.numbers.iter().find_map(|n| {
            by_number.get(n)?.iter().copied().find(|&i| {
                motis.calls.iter().any(|c| {
                    trips.get(i).and_then(|t| t.visit(&motis.calls, c)).is_some_and(|d| {
                        match (d.planned(), c.planned()) {
                            (Some(a), Some(b)) => a.duration_since(b).abs() <= MERGE_TOLERANCE,
                            _ => false,
                        }
                    })
                })
            })
        })
    };
    // Trains DB doesn't know (past days, abroad) can come from several feeds
    // with differing times (ICE 273: Transitous 22 minutes off at Mannheim).
    // They go in by their planners' precedence (`PlannerTrip::rank`, EFA's
    // first), so that the first's times win and the others only add stops.
    // Without DB or Trafikverket, the copies a board train (Rejseplanen's)
    // takes go before those: Rejseplanen's IC 5762 Flensburg → Kolding goes
    // into Kolding's board train first, so DELFI's Flensburg → Padborg meets
    // it there by number instead of staying a second train (hunter on #165).
    let mut raw: Vec<(String, PlannerTrip)> = raw.into_iter().collect();
    raw.sort_by_cached_key(|(id, copy)| {
        let unboarded = planners_only && numbered(&trips, &copy.trip).is_none();
        (unboarded, copy.rank, id.clone())
    });
    // Stops some copy names a trip at: an unnamed copy fitting another trip
    // as well is that one's there. A copy stopping short claims no further.
    let claimed: HashSet<(usize, StationIdx)> = raw
        .iter()
        .filter_map(|(_, copy)| Some((numbered(&trips, &copy.trip)?, &copy.trip)))
        .flat_map(|(i, motis)| motis.calls.iter().map(move |c| (i, c.station)))
        .collect();
    // Trains from those feeds by number: the same number at the same time at
    // one station is one train, whatever class the feeds gave it.
    let mut feed_by_number: HashMap<u32, Vec<usize>> = HashMap::new();
    // Without DB or Trafikverket, the planners' trams and buses by their line
    // ("4" for "RNV 4"): Transitous numbers each RNV run ("RNV 4 (2800010)"),
    // EFA none, so only the line names both copies.
    let mut feed_by_line: HashMap<String, Vec<usize>> = HashMap::new();
    // Trips from `planned` on are the planners' own, with no board or fed train.
    let planned = trips.len();
    // The (source, run) of each copy in a planner's trip (`Leg::run`). A
    // source lists a run once: another run of it at the very times is a
    // coupled portion, a train of its own (Entur's Snälltåget IC to Malmö C
    // and NT to Berlin), never a copy.
    let mut sources: Vec<Vec<(&str, &str)>> = Vec::new();
    let runs: Vec<Option<(String, String)>> = raw.iter_mut().map(|(_, copy)| copy.run.take()).collect();
    for (run, (_, PlannerTrip { trip: motis, named_number, .. })) in runs.iter().zip(raw) {
        let its_source = run.as_ref().map(|(source, run)| (source.as_str(), run.as_str()));
        let same_source = |sources: &[Vec<(&str, &str)>], i: usize| {
            let copies = i.checked_sub(planned).and_then(|k| sources.get(k)).map_or(&[][..], Vec::as_slice);
            its_source.is_some_and(|(source, run)| copies.iter().any(|&(s, r)| s == source && r != run))
        };
        let by_number = numbered(&trips, &motis);
        // Trips sharing the copy's times at two stations (`board_only`: board
        // or fed trains only), the one sharing most.
        let shared_twin = |board_only: bool| {
            let mut shared: HashMap<usize, usize> = HashMap::new();
            for c in &motis.calls {
                let (arr, dep) = (c.arrival.map(|t| t.planned), c.departure.map(|t| t.planned));
                for &(i, other_arr, other_dep) in at_station.get(&c.station).into_iter().flatten() {
                    // An S-Bahn keeps an ICE's times between Hamburg Hbf and
                    // Altona; different product classes are different trains.
                    // A train without one is of any: DB gives AVG's
                    // tram-trains (Karlsruhe's S5) none, the feeds an S-Bahn's
                    // or a regional train's.
                    let same_class =
                        !matches!((motis.class, trips.get(i).and_then(|t| t.class)), (Some(a), Some(b)) if a != b);
                    // A planner's trams and buses carry no train number and
                    // follow each other a minute or two apart: their copies
                    // differ by rounding at most.
                    let local =
                        i >= planned && trips.get(i).is_some_and(|t| motis.class.is_none() || t.class.is_none());
                    let tolerance = if local { SignedDuration::from_mins(1) } else { SAME_TIME };
                    let same = |a: Option<Timestamp>, b: Option<Timestamp>| matches!((a, b), (Some(a), Some(b)) if a.duration_since(b).abs() <= tolerance);
                    if same_class && (same(arr, other_arr) || same(dep, other_dep)) {
                        let count = shared.entry(i).or_default();
                        *count = count.saturating_add(1);
                    }
                }
            }
            // A planner's trip has no board behind it: a copy goes into it
            // only from another source (`same_source`), only as one run
            // (`one_run`), or a split train's halves become one trip, and only
            // as the same service, or a ride on two lines' trunk joins the
            // other line's run. Trains numbered both ways are one by a number,
            // or coupled where the copy runs (`same_times`, at no station of
            // its own); a train numbered one way only, a tram or a bus by its
            // name (`named_alike`), a train also by the very times (Entur's
            // "Op" Öresundståg against Trafiklab's). A copy where either side
            // has no class (a tram's or bus's; a bare `RAIL` train's too, never
            // seen in Transitous's answers) keeps its run's minute
            // (`in_step`), as in `same_run`: a line's next run a minute off
            // shares as many times within the minute (line 58 at Nürnberg
            // Wacholderweg, hunter on #178).
            let copy = |base: &Trip| {
                let rail = motis.class.is_some() && base.class.is_some();
                let numbered = !base.numbers.is_empty() && !motis.numbers.is_empty();
                let same = if rail && numbered {
                    let within = motis.calls.iter().all(|c| base.call_at(c.station).is_some());
                    base.numbers.iter().any(|n| motis.numbers.contains(n)) || (within && same_times(base, &motis))
                } else {
                    named_alike(base, &motis) || (rail && same_times(base, &motis))
                };
                same && one_run(base, &motis) && (rail || in_step(base, &motis))
            };
            // A board or fed train takes a copy sharing its times, but one
            // without a class (a tram's or bus's) only where it keeps the
            // train's minute (`in_step`): Karlsruhe's trams 1 and 2 run the
            // S5's and S4's tracks two minutes ahead of them.
            let board_copy = |base: &Trip| motis.class.is_some() || in_step(base, &motis);
            shared
                .into_iter()
                .filter(|&(i, n)| {
                    let base = trips.get(i);
                    n >= 2
                        && if i < planned {
                            base.is_some_and(board_copy)
                        } else {
                            !board_only && !same_source(&sources, i) && base.is_some_and(copy)
                        }
                })
                .max_by_key(|&(i, n)| (n, Reverse(i)))
                .map(|(i, _)| i)
        };
        // No board or fed train takes the copy: only the planners know it,
        // wherever else boards were fetched (a keyless search touching one
        // Danish station, hunter on #165).
        let alone = planners_only && by_number.is_none() && shared_twin(true).is_none();
        // The planners' alone, a train without a number of its own can still
        // name it (`Leg::named_number`). Else `merge` matches as it always
        // did: such copies join by shared times.
        let named = alone.then_some(named_number).flatten();
        // The planners' alone, nothing says which copy is right, and EFA's
        // rides end or start at hubs the other copy passes through: the copy
        // goes into the first train of its number, or a tram's or bus's of
        // its line, that takes it whole (`absorbs`), and the shared-times rule
        // is off. With a board or fed train, a copy goes in as one run
        // (`one_run`): SL's pendeltåg and GB's split portions share a number;
        // `anchored` drops the stops it adds where the copies disagree.
        let same_run = || {
            let fits = |&i: &usize| {
                let Some(base) = trips.get(i).filter(|_| !same_source(&sources, i)) else { return false };
                let met = motis.calls.iter().any(|c| {
                    base.visit(&motis.calls, c).is_some_and(|d| {
                        close(c.arrival.map(|t| t.planned), d.arrival.map(|t| t.planned))
                            || close(c.departure.map(|t| t.planned), d.departure.map(|t| t.planned))
                    })
                });
                // A U-Bahn's, tram's or bus's number may be its line's, shared
                // by runs a minute or two apart: its copy goes in only
                // `in_step`. A train's names its run, but only copies that
                // are both trains skip it: a tram numbered by its line must
                // not take another run's train copy. No feed was seen calling
                // a tram-train a tram in one and a train in another
                // (Karlsruhe's, Heilbronn's, Kassel's and Chemnitz's are
                // trains in both, Saarbrücken's a tram in both).
                let rail = base.class.is_some() && motis.class.is_some();
                met && if alone {
                    absorbs(base, &motis) && (rail || in_step(base, &motis))
                } else {
                    one_run(base, &motis)
                }
            };
            let of_line = || motis.class.is_none().then(|| feed_by_line.get(line(&motis.label))).flatten();
            motis
                .numbers
                .iter()
                .chain(&named)
                .find_map(|n| feed_by_number.get(n)?.iter().copied().find(fits))
                .or_else(|| of_line()?.iter().copied().find(fits))
        };
        let twin = by_number.or_else(same_run).or_else(|| if alone { None } else { shared_twin(false) });
        if let Some(twin) = twin {
            // A coupled train's portions kept apart each take the copy. Past
            // their boards they may part, each to its own end: there only a
            // portion the copy names takes its stops, or, where it names none
            // that runs, one whose own route goes there (a station DB doesn't
            // know by MOTIS' name for it) and goes to most of its stops past
            // the boards: a copy of neither's number going by one's stops
            // only is that one's. Two portions parting may both end at one
            // station: each takes its own copy's time there.
            let coupled = copies.get(twin).filter(|c| !c.is_empty());
            let into = coupled.map_or_else(|| std::slice::from_ref(&twin), Vec::as_slice);
            let in_copy = |t: &Trip| t.numbers.iter().any(|n| motis.numbers.contains(n));
            let owned = coupled.is_some_and(|c| c.iter().any(|&i| trips.get(i).is_some_and(in_copy)));
            let on_route =
                |route: &HashSet<String>, at: StationIdx| stations.get(at.0).is_some_and(|s| s.named_on(route));
            let span_of = |trip: &Trip| {
                let db_times = trip.calls.iter().filter(|c| c.from_board).filter_map(Call::planned);
                db_times.clone().min().zip(db_times.max())
            };
            let within = |span: Option<(Timestamp, Timestamp)>, call: &Call| {
                span.zip(call.planned()).is_some_and(|((lo, hi), t)| lo <= t && t <= hi)
            };
            let reach: Vec<usize> = into
                .iter()
                .map(|&i| {
                    let Some((trip, route)) = trips.get(i).zip(routes.get(i)) else { return 0 };
                    let span = span_of(trip);
                    motis.calls.iter().filter(|c| !within(span, c) && on_route(route, c.station)).count()
                })
                .collect();
            let most = reach.iter().copied().max();
            // A portion another copy names at a stop takes it from that copy:
            // one naming none of them may go in first with another's time.
            let takes = |i: usize, r: usize, at: StationIdx| Some(r) == most && !claimed.contains(&(i, at));
            for (&i, &reach) in into.iter().zip(&reach) {
                let Some((trip, route)) = trips.get_mut(i).zip(routes.get(i)) else { continue };
                let whole = coupled.is_none() || in_copy(trip);
                trip.from_planner = true;
                trip.operators.extend_from_slice(&motis.operators);
                // Entur's copy of an Öresundståg has no number; Trafiklab's has.
                if trip.numbers.is_empty() && !motis.numbers.is_empty() {
                    trip.label.clone_from(&motis.label);
                    trip.numbers.clone_from(&motis.numbers);
                }
                // DB's route lists every stop; a stop unknown to DB between its
                // first and last call is the same station under another name
                // ("Frankfurt (Main) Flughafen Fernbahnhof") or not a stop at all.
                // So is one at the very time of the first or last call: a train
                // can't be at two stations at once.
                let span = span_of(trip);
                // Into another feed's copy, a stop is only taken where the copies
                // agree on the stops around it: Transitous' ICE 273 is 10 minutes
                // off at Karlsruhe, so its Mannheim time would be too.
                let from_feed = !trip.calls.iter().any(|c| c.from_board);
                split_visits(&mut trip.calls, &motis.calls);
                let anchors = anchors_of(trip, &motis.calls);
                // A train cancelled at each of its board calls runs neither
                // into the first nor out of the last: it is cancelled at the
                // copy's stops between them too (MOTIS often lacks the
                // cancellation). Before and past them it may run, cut short
                // or starting late.
                let cancelled = trip.calls.iter().filter(|c| c.from_board).all(|c| c.cancelled);
                let visits: Vec<Option<usize>> =
                    motis.calls.iter().map(|c| visit_of(&trip.calls, &motis.calls, c)).collect();
                let mut added = Vec::new();
                // Past where its route is known (Trafikverket's announced
                // stretch) the route names nothing to be off.
                let (from, until) = known.get(i).copied().unwrap_or_default();
                let known_at = |t: Option<Timestamp>| {
                    t.is_some_and(|t| from.is_none_or(|f| f <= t) && until.is_none_or(|u| t <= u))
                };
                for (call, visit) in motis.calls.iter().zip(visits) {
                    // Known to a board source by a name of its own.
                    let named = stations.get(call.station.0).is_some_and(|s| s.source_names().next().is_some());
                    let off_route =
                        known_at(call.planned()) && named && !route.is_empty() && !on_route(route, call.station);
                    let inside = within(span, call);
                    // Unless its own name is on the route: Rejseplanen's
                    // routes name Danish stations as Transitous does.
                    let unknown_inside = !named && !route.is_empty() && inside && !on_route(route, call.station);
                    let parted = !whole
                        && !inside
                        && (owned || !takes(i, reach, call.station) || !on_route(route, call.station));
                    let unanchored = from_feed && !anchored(&anchors, call.planned());
                    if let Some(base) = visit.and_then(|k| trip.calls.get_mut(k)) {
                        // A rule the base doesn't know is the copy's: Trafikverket
                        // announces 3943's departure at Hässleholm, Transitous says
                        // it takes no passengers there; a planner's ride starting
                        // where the copy passes gets the copy's rule for the
                        // arrival the copy gives it. Where both know, the base's
                        // stands: no recorded copies from two sources disagree.
                        base.access.board = base.access.board.or(call.access.board);
                        base.access.alight = base.access.alight.or(call.access.alight);
                        // Where a planner's ride ends or starts, the copy passing
                        // through gives the half it lacks if they agree there: on
                        // a board train too where the call is a planner's, not the
                        // board's (S1 38128's Neustadt-Böbig, after Mannheim Hbf's
                        // board). Where they disagree, nothing says which is right.
                        // Where they share no half (one ride ends there, the next
                        // copy's starts) there is no time to compare: the copy's
                        // half is taken only where it is `anchored`, agreeing with
                        // the base at the stops on either side; a copy minutes off
                        // (Transitous' ICE 273) could leave before it arrives.
                        // Of coupled portions only one the copy is of (`whole`):
                        // arriving together, they agree where they part, but each
                        // leaves at its own time.
                        let shared = (base.arrival.is_some() && call.arrival.is_some())
                            || (base.departure.is_some() && call.departure.is_some());
                        let fits = agree(call, base) || (!shared && anchored(&anchors, call.planned()));
                        if whole && !base.from_board && fits {
                            base.arrival = base.arrival.or(call.arrival);
                            base.departure = base.departure.or(call.departure);
                            // EFA never says where a train starts, Transitous's
                            // copy does (RNV X at Bad Dürkheim, Bahnhof).
                            base.starts = both_start(base.starts, call.starts);
                        }
                    }
                    if visit.is_none()
                        && !off_route
                        && !unknown_inside
                        && !unanchored
                        && !parted
                        && !covered(call, motis.class)
                    {
                        let call = Call { cancelled: call.cancelled || (cancelled && inside), ..call.clone() };
                        added.push(call.clone());
                        trip.calls.push(call);
                    }
                }
                index(&mut at_station, i, &added);
                if let Some(of_trip) = i.checked_sub(planned).and_then(|k| sources.get_mut(k)) {
                    of_trip.extend(its_source);
                }
            }
        } else {
            let class = motis.class;
            let calls: Vec<Call> = motis.calls.into_iter().filter(|c| !covered(c, class)).collect();
            // Only trains: buses and trams carry line numbers, shared by many
            // runs. The planners' alone, `same_run` takes a copy of one only
            // where it `absorbs` it and runs `in_step` with it.
            if class.is_some() || alone {
                for &n in motis.numbers.iter().chain(&named) {
                    feed_by_number.entry(n).or_default().push(trips.len());
                }
            }
            let of_line = line(&motis.label);
            if alone && class.is_none() && !of_line.is_empty() {
                feed_by_line.entry(of_line.to_owned()).or_default().push(trips.len());
            }
            index(&mut at_station, trips.len(), &calls);
            trips.push(Trip { calls, ..motis });
            routes.push(HashSet::new());
            sources.push(its_source.into_iter().collect());
        }
    }
    // Only now, with every feed's stops in, a train turned short becomes one
    // train up to where it ends and one from its new start; the stops between
    // are dropped. Where no board says where it ends, it ends at the last stop
    // before the new start on its changed route (a station DB doesn't know
    // only by MOTIS' name for it), else at the departure whose changed route
    // that is; failing that, the first train keeps every stop before the new
    // start; starting late, there is none. A train cancelled at each of its
    // board calls, two at least, runs neither into the first nor out of the
    // last: it starts again at the earliest at the next stop past the last
    // (from a copy). One board call cancelled both ways is a stop skipped.
    let mut split = Vec::with_capacity(trips.len());
    for (i, mut trip) in trips.into_iter().enumerate() {
        let board = trip.calls.iter().filter(|c| c.from_board);
        let cancelled = board.clone().count() > 1 && board.clone().all(|c| c.cancelled);
        let last_board = cancelled.then(|| board.filter_map(Call::planned).max()).flatten();
        let restarted = last_board
            .and_then(|last| trip.calls.iter().filter_map(Call::planned).filter(|&t| t > last).min())
            .map(|start| (None, start, None));
        let gaps = gaps.get(i).map_or(&[][..], Vec::as_slice);
        if !gaps.is_empty() || restarted.is_some() {
            trip.calls.sort_by_key(Call::planned);
        }
        for (end, start, ends_at) in gaps.iter().chain(&restarted) {
            let start = *start;
            let end = end.or_else(|| {
                let (departed, path) = ends_at.as_ref()?;
                Some(last_call_on(&trip.calls, stations, *departed, path, start))
            });
            let ran = |c: &Call| end.map_or_else(|| c.planned() < Some(start), |end| c.planned() <= Some(end));
            // `unrun` keeps the stops between, which go.
            let mut unrun = trip.calls.split_off(trip.calls.partition_point(ran));
            let resumed = unrun.split_off(unrun.partition_point(|c| c.planned() < Some(start)));
            let before = std::mem::replace(&mut trip.calls, resumed);
            if !before.is_empty() {
                split.push(Trip {
                    label: trip.label.clone(),
                    numbers: trip.numbers.clone(),
                    class: trip.class,
                    is_train: trip.is_train,
                    operators: trip.operators.clone(),
                    headsign: trip.headsign.clone(),
                    calls: before,
                    from_planner: trip.from_planner,
                });
            }
        }
        // Cancelled at every board call, it starts again where it runs on (`restarted`).
        if restarted.is_some()
            && let Some(first) = trip.calls.first_mut()
        {
            first.starts = Some(true);
        }
        split.push(trip);
    }
    for trip in &mut split {
        start_once(&mut trip.calls);
    }
    split
}

/// A planner's copy may say a train starts at a stop where a board, or
/// another copy, has it running before: it comes from there. A board's own
/// word stands.
fn start_once(calls: &mut [Call]) {
    let first = calls.iter().filter(|c| !c.cancelled).filter_map(Call::planned).min();
    for call in calls.iter_mut().filter(|c| !c.from_board && c.planned() > first) {
        call.starts = Some(false);
    }
}

/// When `calls`, sorted by planned time, last stop before `start` at a
/// station on `path`, the changed route of the departure planned at
/// `departed`: boarded under a name on it or, not boarded at all (abroad),
/// named by MOTIS as one on it. Failing that, `departed`: the train ends
/// before the next of `calls`.
fn last_call_on(
    calls: &[Call],
    stations: &[Station],
    departed: Timestamp,
    path: &[String],
    start: Timestamp,
) -> Timestamp {
    // By key, as `named_on`: Rejseplanen's changed route names "Bramming
    // St.", DB's board "Bramming st".
    let path: HashSet<String> = path.iter().cloned().collect();
    let on_path = |c: &&Call| stations.get(c.station.0).is_some_and(|s| s.named_on(&path));
    calls
        .iter()
        .filter(|c| c.planned() > Some(departed) && c.planned() < Some(start))
        .rfind(on_path)
        .and_then(Call::planned)
        .unwrap_or(departed)
}

/// Whether two copies' calls at a station agree: the same planned arrival or
/// departure within `SAME_TIME`.
fn agree(a: &Call, b: &Call) -> bool {
    let close = |x: Option<Time>, y: Option<Time>| matches!((x, y), (Some(x), Some(y)) if x.planned.duration_since(y.planned).abs() <= SAME_TIME);
    close(a.arrival, b.arrival) || close(a.departure, b.departure)
}

/// `calls` of another copy at stations `base` calls at too: (planned time,
/// whether the copies agree there).
fn anchors_of(base: &Trip, calls: &[Call]) -> Vec<(Timestamp, bool)> {
    calls.iter().filter_map(|c| Some((c.planned()?, agree(c, base.visit(calls, c)?)))).collect()
}

/// Whether a stop at `t` lies only next to `anchors` where the copies agree.
fn anchored(anchors: &[(Timestamp, bool)], t: Option<Timestamp>) -> bool {
    t.is_some_and(|t| {
        let before = anchors.iter().filter(|a| a.0 < t).max_by_key(|a| a.0);
        let after = anchors.iter().filter(|a| a.0 > t).min_by_key(|a| a.0);
        (before.is_some() || after.is_some()) && before.is_none_or(|a| a.1) && after.is_none_or(|a| a.1)
    })
}

/// Whether `other`, a copy of the planners' train `base`, merges into it
/// losing nothing: they are of `one_run`, a stop `base` lacks is anchored,
/// and where `base` lacks a half of a call `other` has (its ride ends or
/// starts there), they agree.
fn absorbs(base: &Trip, other: &Trip) -> bool {
    if !one_run(base, other) {
        return false;
    }
    let anchors = anchors_of(base, &other.calls);
    other.calls.iter().all(|c| {
        base.visit(&other.calls, c).map_or_else(
            || anchored(&anchors, c.planned()),
            |b| {
                let lacks =
                    (c.arrival.is_some() && b.arrival.is_none()) || (c.departure.is_some() && b.departure.is_none());
                !lacks || agree(c, b)
            },
        )
    })
}

/// Whether `other` keeps `base`'s minute at every station both list, in each
/// half both have: a line's next run or a short-turning extra may follow
/// within `SAME_TIME`, a copy of the run keeps its times. At a station of
/// several stops in a row (`Call::several_stops`) a copy may board or leave at
/// any of them, a minute or two from the other's: there the minutes aren't
/// compared. At least one station of a single stop for both must be, or
/// nothing tells a run from the next.
fn in_step(base: &Trip, other: &Trip) -> bool {
    let same = |x: Option<Time>, y: Option<Time>| match (x, y) {
        (Some(x), Some(y)) => x.planned.duration_since(y.planned).abs() <= SAME_MINUTE,
        _ => true,
    };
    let mut compared = other
        .calls
        .iter()
        .filter_map(|c| Some((c, base.visit(&other.calls, c)?)))
        .filter(|(c, b)| !(c.several_stops || b.several_stops))
        .peekable();
    compared.peek().is_some() && compared.all(|(c, b)| same(c.arrival, b.arrival) && same(c.departure, b.departure))
}

/// Whether `other` and `base`, sharing a number, are copies of one run. A
/// number doesn't always name one: SL's pendeltåg carry their line as it, GB's
/// split portions share theirs. Copies of one run share at least two stations,
/// pass them in one order (shown by at least one pair, never contradicted),
/// and don't both go on to, or come from, stations the other doesn't list. A
/// line's runs leaving a station in opposite directions share only it; split
/// portions both go on to their own stations.
fn one_run(base: &Trip, other: &Trip) -> bool {
    // (other's planned time, base's) at each station both list.
    let shared: Vec<Span> =
        other.calls.iter().filter_map(|c| Some((c.planned()?, base.visit(&other.calls, c)?.planned()?))).collect();
    let pairs = || shared.iter().flat_map(|a| shared.iter().map(move |b| (a, b)));
    let same_way = pairs().any(|(a, b)| a.0 < b.0 && a.1 < b.1) && !pairs().any(|(a, b)| a.0 < b.0 && a.1 > b.1);
    let ends = |side: fn(&Span) -> Timestamp| shared.iter().map(side).min().zip(shared.iter().map(side).max());
    let (Some(theirs), Some(ours)) = (ends(|s| s.0), ends(|s| s.1)) else { return false };
    let (a, b) = (own_stops(&other.calls, base, theirs), own_stops(&base.calls, other, ours));
    same_way && !((a.0 && b.0) || (a.1 && b.1))
}

/// Whether `other` has `base`'s very times at every station both list.
fn same_times(base: &Trip, other: &Trip) -> bool {
    let same = |a: Option<Time>, b: Option<Time>| a.zip(b).is_none_or(|(a, b)| a.planned == b.planned);
    other.calls.iter().all(|c| {
        base.visit(&other.calls, c).is_none_or(|b| same(c.arrival, b.arrival) && same(c.departure, b.departure))
    })
}

/// Whether a route names the station `name`, as feeds name one station
/// (`station_key`): DB's "Kolding st" is Rejseplanen's "Kolding St.".
fn named_on(route: &HashSet<String>, name: &str) -> bool {
    route.contains(name) || route.iter().any(|r| board::station_key(r) == board::station_key(name))
}

/// Whether two planners' copies are named as one service: by the line, or
/// one naming the other's number ("Zug 4711" and "RB44 (4711)").
fn named_alike(a: &Trip, b: &Trip) -> bool {
    let names = |x: &Trip, y: &Trip| {
        let digits = name(&x.label).split(|c: char| !c.is_ascii_digit());
        y.numbers.iter().any(|&n| digits.clone().any(|d| d.parse::<u32>().ok() == Some(n)))
    };
    let (la, lb) = (line(&a.label), line(&b.label));
    (!la.is_empty() && la == lb) || names(a, b) || names(b, a)
}

/// A service's label without the train number `Leg::label` adds: "RE2" in
/// "RE2 (10234)". Feeds numbering trams by their line give "Tram 1 (40004)"
/// and "Tram 4 (40004)", which name no number of their own.
pub fn name(label: &str) -> &str {
    let numbered = |(_, n): &(&str, &str)| n.parse::<u32>().is_ok();
    label.trim_end().strip_suffix(')').and_then(|l| l.rsplit_once('(')).filter(numbered).map_or(label, |(l, _)| l)
}

/// A service's line as its `name` ends: "4" in "RNV 4", "4" and
/// "RNV 4 (12345)", "RE2" in "RE2 (10234)".
fn line(label: &str) -> &str {
    name(label).split_whitespace().next_back().unwrap_or_default().trim_matches(|c: char| !c.is_alphanumeric())
}

/// Whether `calls` has stops `of` doesn't list before and after `(lo, hi)`.
fn own_stops(calls: &[Call], of: &Trip, (lo, hi): Span) -> (bool, bool) {
    let times = || calls.iter().filter(|c| of.call_at(c.station).is_none()).filter_map(Call::planned);
    (times().any(|t| t < lo), times().any(|t| t > hi))
}

#[cfg(test)]
#[path = "timetable_tests.rs"]
mod tests;
