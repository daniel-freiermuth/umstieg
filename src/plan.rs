//! The journey planners (Transitous, EFA, SJ), whose answers the rough
//! routes are made of, and what they answer, whichever they are: itineraries
//! of legs between places, in MOTIS's shape (Transitous's answers parse into
//! it directly; EFA's and SJ's are turned into it), and the stops they are
//! asked between.

use anyhow::Result;
use futures::future::BoxFuture;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;

use crate::rough::Query;
use crate::timetable::{Access, ProductClass, Timetable, TripIdx};

/// Which journey planner: a leg's ([`Leg::planner`]), and its place in the
/// planners' precedence ([`Planners::precedence`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlannerId {
    Transitous,
    Efa,
    Sj,
}

impl PlannerId {
    /// Its name, as warnings call it ("SJ: …").
    pub const fn name(self) -> &'static str {
        match self {
            Self::Transitous => "Transitous",
            Self::Efa => "EFA",
            Self::Sj => "SJ",
        }
    }
}

/// A journey planner: itineraries between two stops, which the rough routes
/// are made of ([`crate::rough::collect`]).
pub trait Planner: Sync {
    /// Which one it is, as its legs say ([`Leg::planner`]).
    fn id(&self) -> PlannerId;
    /// Its itineraries from `from` to `to` for the departures in `[time,
    /// time + window]`, if it serves these stops (EFA: German ones only).
    /// It may answer others too: MOTIS pads an answer with later
    /// departures, which still show the corridor; the rough routes keep the
    /// itineraries departing in the window. `known`: its answer for the hour
    /// from `time`, if already asked.
    fn plan<'a>(
        &'a self,
        from: &'a Stop,
        to: &'a Stop,
        time: Timestamp,
        window: SignedDuration,
        known: Option<Vec<Itinerary>>,
    ) -> Option<BoxFuture<'a, Answer>>;
    /// More itineraries for `q`, from what the planners answered
    /// (`itineraries`), if it has any to ask for: SJ's connections between
    /// where they enter and leave Sweden. None by default.
    fn more<'a>(&'a self, q: &'a Query, itineraries: &'a [Itinerary]) -> Option<More<'a>> {
        let _ = (q, itineraries);
        None
    }

    /// Its copy of `trip` (known from boards, so its stops may be missing
    /// between their stations) with all its stops, if it can look runs up:
    /// `None` if it can't (by default), else its answer, `None` in it where
    /// it doesn't know the train ([`crate::complete`]).
    fn whole_run<'a>(&'a self, tt: &'a Timetable, trip: TripIdx) -> Option<BoxFuture<'a, Result<Option<Leg>>>> {
        let _ = (tt, trip);
        None
    }
}

/// A planner's answer: what it found, and what failed on the way without
/// failing it (EFA's hours, Trafikverket's station list for SJ's positions).
pub struct Answer {
    pub found: Result<Vec<Itinerary>>,
    pub notes: Vec<String>,
}

impl From<Result<Vec<Itinerary>>> for Answer {
    fn from(found: Result<Vec<Itinerary>>) -> Self {
        Self { found, notes: Vec::new() }
    }
}

/// What a planner asks for more ([`Planner::more`]): the stage the search
/// shows meanwhile, what the plot credits it with where what it finds is
/// among the rough routes, and the answer.
pub struct More<'a> {
    pub stage: &'static str,
    pub credit: &'static str,
    pub answer: BoxFuture<'a, Answer>,
}

/// The planners asked: the primary first, whose answers between the
/// search's ends give the hubs (Transitous's), then the others in order.
/// Their precedence is another order: where their copies of a train meet,
/// the first's times win (EFA's ahead of Transitous's).
pub struct Planners<'a> {
    primary: &'a dyn Planner,
    /// Those before the primary in precedence, and those after it.
    ahead: Vec<&'a dyn Planner>,
    behind: Vec<&'a dyn Planner>,
}

impl<'a> Planners<'a> {
    /// `primary` alone.
    pub fn new<P: Planner>(primary: &'a P) -> Self {
        Self { primary, ahead: Vec::new(), behind: Vec::new() }
    }

    /// `planner`, if asked, ahead of the primary in precedence, after those
    /// already ahead of it.
    #[must_use]
    pub fn ahead<P: Planner>(mut self, planner: Option<&'a P>) -> Self {
        if let Some(planner) = planner {
            self.ahead.push(planner);
        }
        self
    }

    /// `planner`, if asked, after those so far.
    #[must_use]
    pub fn then<P: Planner>(mut self, planner: Option<&'a P>) -> Self {
        if let Some(planner) = planner {
            self.behind.push(planner);
        }
        self
    }

    /// The one whose answers give the hubs.
    pub fn primary(&self) -> &'a dyn Planner {
        self.primary
    }

    /// The others, those ahead of the primary first.
    pub fn others(&self) -> impl Iterator<Item = &'a dyn Planner> {
        self.ahead.iter().chain(&self.behind).copied()
    }

    /// All of them, the primary first.
    pub fn iter(&self) -> impl Iterator<Item = &'a dyn Planner> {
        std::iter::once(self.primary).chain(self.others())
    }

    /// Which they are ([`Planner::id`]), by precedence.
    pub fn precedence(&self) -> Vec<PlannerId> {
        self.by_precedence().map(Planner::id).collect()
    }

    /// All of them by precedence.
    fn by_precedence(&self) -> impl Iterator<Item = &'a dyn Planner> {
        self.ahead.iter().chain([&self.primary]).chain(&self.behind).copied()
    }

    /// Their copy of `trip` with all its stops ([`Planner::whole_run`]):
    /// the first by precedence that can look runs up and knows the train.
    /// A failure doesn't keep the next from being asked; where none knows
    /// it, the first failure is the answer.
    pub async fn whole_run(&self, tt: &Timetable, trip: TripIdx) -> Result<Option<Leg>> {
        let mut failed = None;
        for planner in self.by_precedence() {
            let Some(asked) = planner.whole_run(tt, trip) else { continue };
            match asked.await {
                Ok(Some(leg)) => return Ok(Some(leg)),
                Ok(None) => {}
                Err(e) => {
                    failed.get_or_insert(e);
                }
            }
        }
        failed.map_or(Ok(None), Err)
    }
}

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
    pub const fn is_train(self) -> bool {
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
    /// Its planner ([`Planner::id`]), whose precedence ranks the copies of
    /// its train in the timetable; set by the planner, not by MOTIS's JSON:
    /// `None` until then, which the timetable takes no ride with.
    #[serde(skip)]
    pub planner: Option<PlannerId>,
    /// Its run as a source listing each run once names it: the source and
    /// the run ("no-Entur" and its trip id; EFA's "efa:ddb" and the run
    /// without the day it is boarded on). Another run of that source at the
    /// very times is a train of its own, never a copy. `None` where unknown.
    #[serde(skip)]
    pub run: Option<(String, String)>,
    /// The number a rail train without a number of its own still names: EFA's
    /// "ICE 273", a `FlixTrain`'s Transitous trip id.
    #[serde(skip)]
    pub named_number: Option<u32>,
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

/// A stop the planners are asked about: its Transitous id, name and position.
#[derive(Debug, Clone)]
pub struct Stop {
    pub id: String,
    pub name: String,
    pub position: Option<(f64, f64)>,
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
