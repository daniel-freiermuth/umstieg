//! Interactive time–distance plot as a self-contained HTML file.
//!
//! x is absolute time, y a per-station "remaining distance" (goal = 0), so
//! riding goes down, waiting is horizontal, and later departures of the same
//! line are parallel lines.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;

use crate::checked;
use crate::page;
use crate::reach::{self, Network, TimeBox};
use crate::text;
use crate::timetable::{CallIdx, PerStation, StationIdx, Timetable, TripIdx, meters};
use crate::usable::Usable;

/// How a station's height is computed; all are "remaining", goal = 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Metric {
    /// Fastest possible remaining ride time, ignoring waits, every stretch
    /// ridden either way (minutes). No ride or walk changes height by more
    /// than its duration: at most 45°, the fastest way down at exactly 45°.
    RemainingTime,
    /// Duration of the fastest real journey from there, waits included, at any
    /// departure time in the timetable (minutes). Each height is a connection
    /// one can look up; riding can run flat or rise where connections are poor.
    FastestReal,
    /// (distance to goal − distance from start + D) / 2 (km): hyperbolas with
    /// start and goal as foci.
    Hyperbolic,
    /// Distance left along the start–goal axis (km), from `d_start²` − `d_goal²`:
    /// straight lines perpendicular to the axis.
    Axis,
    /// `d_goal` / (`d_start` + `d_goal`) in percent: Apollonius circles.
    Ratio,
}

impl Metric {
    const fn unit(self) -> &'static str {
        match self {
            Self::RemainingTime | Self::FastestReal => "min",
            Self::Hyperbolic | Self::Axis => "km",
            Self::Ratio => "%",
        }
    }

    const fn description(self) -> &'static str {
        match self {
            Self::RemainingTime => "fastest possible remaining ride time, either direction",
            Self::FastestReal => "fastest real remaining journey, any departure",
            Self::Hyperbolic => "(distance to goal − distance from start + D) / 2",
            Self::Axis => "distance left along the start–goal axis",
            Self::Ratio => "distance to goal / (distance from start + distance to goal)",
        }
    }
}

/// Height per station, `None` where it can't be computed (no coordinates, or
/// the goal is unreachable from there).
fn heights(net: &Network<'_>, metric: Metric) -> Result<PerStation<Option<f64>>> {
    let tt = net.tt;
    let minutes = |d: &Option<SignedDuration>| d.map(|d| d.as_secs_f64() / 60.0);
    let geometric: fn(f64, f64, f64) -> f64 = match metric {
        Metric::RemainingTime => {
            return Ok(remaining_ride_minutes(tt)?.into_iter().map(|m| m.map(f64::from)).collect());
        }
        Metric::FastestReal => return Ok(reach::fastest_journeys(tt)?.map(minutes)),
        Metric::Hyperbolic => |a, b, total| f64::midpoint(b - a, total),
        Metric::Axis => |a, b, total| total - f64::mul_add(b, -b, f64::mul_add(a, a, total * total)) / (2.0 * total),
        Metric::Ratio => |a, b, _| 100.0 * b / (a + b).max(f64::EPSILON),
    };
    let (Some(start), Some(goal)) = (tt.station(tt.origin)?.position, tt.station(tt.destination)?.position) else {
        bail!("--metric {metric:?} needs coordinates of origin and destination");
    };
    let km = |a, b| meters(a, b) / 1000.0;
    let total = km(start, goal);
    Ok(tt
        .stations
        .iter()
        .map(|s| {
            let p = s.position?;
            Some(geometric(km(p, start), km(p, goal), total))
        })
        .collect())
}

/// Shortest ride and walk time to the goal with every stretch usable both
/// ways, in whole minutes. The search's lower bound counts stretches only in
/// the direction the train runs, and the timetable mostly holds trains towards
/// the goal: a station on a detour got the whole loop as its height, a step up
/// far steeper than the ride to it. Trains back almost always exist.
///
/// Edges are what the plot draws, so that no drawn piece rises or falls more
/// than it lasts: minutes as drawn (whole minutes of the timestamps), the
/// shorter of planned and live time, cancelled stops included, walks rounded
/// down. Heights are i32 minutes: a lower bound beyond ~4000 years saturates.
pub fn remaining_ride_minutes(tt: &Timetable) -> Result<PerStation<Option<i32>>> {
    let minute = |t: Timestamp| t.as_second().div_euclid(60);
    let mut edges: PerStation<Vec<(StationIdx, i64)>> = tt.per_station(Vec::new());
    let mut connect = |a: StationIdx, b: StationIdx, w: i64| -> Result<()> {
        if a != b {
            edges.get_mut(a)?.push((b, w));
            edges.get_mut(b)?.push((a, w));
        }
        Ok(())
    };
    for trip in &tt.trips {
        let mut previous: Option<(StationIdx, i64, i64)> = None;
        for call in &trip.calls {
            let at = |t: crate::timetable::Time| (minute(t.planned), minute(t.actual));
            if let (Some((from, planned, live)), Some((p, l))) = (previous, call.arrival.or(call.departure).map(at)) {
                connect(from, call.station, p.saturating_sub(planned).min(l.saturating_sub(live)).max(0))?;
            }
            if let Some((p, l)) = call.departure.or(call.arrival).map(at) {
                previous = Some((call.station, p, l));
            }
        }
    }
    for fp in &tt.footpaths {
        connect(fp.from, fp.to, fp.duration.as_mins().max(0))?;
    }
    let best = reach::shortest_paths(&edges, tt.destination, 0_i64, i64::saturating_add)?;
    Ok(best.into_iter().map(|b| b.map(|m| i32::try_from(m).unwrap_or(i32::MAX))).collect())
}

#[derive(Serialize)]
struct Data {
    title: String,
    subtitle: String,
    /// What was searched and where the data comes from, line by line: the ⓘ's last part.
    about: Vec<String>,
    /// Link back to the search form, if any.
    back: Option<String>,
    /// The time zone every time is shown in: "Europe/Berlin".
    tz: String,
    /// Every metric computable here; the page switches between them.
    metrics: Vec<MetricOut>,
    /// Index into `metrics` shown first.
    metric: usize,
    /// Stations with a row: where connections board, alight or walk.
    stations: Vec<StationIdx>,
    /// Names of all stations, indexed by the station ids in piece points.
    names: Vec<String>,
    /// "ICE 378 → Berlin Hbf" per trip, indexed by `Piece::trip`.
    trips: Vec<String>,
    /// Drawable stretches.
    pieces: Vec<Piece>,
    /// The pieces lying on some connection within the limits, or on its
    /// fallbacks: what the plot draws, and the page searches and explores.
    network: Vec<usize>,
    limits: LimitsOut,
}

/// The search's limits, times in unix minutes, durations in minutes: the page
/// finds the best connections through picked lines, and the fallbacks, by them.
#[derive(Serialize)]
struct LimitsOut {
    origin: StationIdx,
    destination: StationIdx,
    /// The time box: connections leave at `start` or later and arrive
    /// everywhere by `end`. A start within a minute is rounded up, an end
    /// down: the page never counts what the server didn't.
    start: i64,
    end: i64,
    /// The tolerance the box was built with, which the page's fallbacks use too.
    extra: i64,
    missed_by: i64,
}

#[derive(Serialize)]
struct MetricOut {
    /// The `--metric` value.
    id: String,
    unit: &'static str,
    description: &'static str,
    /// Height per station, `null` where it can't be computed.
    heights: PerStation<Option<f64>>,
}

/// A ride, a wait or a walk, as (unix minutes, station) points; heights come
/// from the metric chosen in the page.
#[derive(Serialize, Clone, PartialEq, Eq, Hash)]
struct Piece {
    kind: &'static str,
    info: String,
    warn: bool,
    /// Index into `Data::trips` for rides: hovering works per train and stop-to-stop
    /// stretch, so overlapping rides of the same train count as one line.
    trip: Option<TripIdx>,
    pts: Vec<(i64, StationIdx)>,
    /// Stops a ride passes without stopping (cancelled calls), as the index of
    /// their first point: drawn, but the page's search neither boards nor
    /// leaves the train there, as the server's. Per call, not per station: a
    /// train may stop at a station it passes at another time.
    skips: Vec<usize>,
    /// Stops a ride has no departure at (set-down only), as the index of their
    /// first point: the page's search leaves the train there but never boards
    /// it, as the server's.
    setdowns: Vec<usize>,
    /// Stops passengers may not board the train at, and those they may not
    /// leave it at ([`crate::timetable::Access`]), as the index of their
    /// first point: the page's search keeps to them while its switch says
    /// so (by default). The server's network ignores them; only its fastest,
    /// which bounds the network, keeps to them.
    no_board: Vec<usize>,
    no_alight: Vec<usize>,
    /// Positions of a ride's first and last call in its train's calls: where
    /// the network splits a train into runs at a stop, the page's search
    /// counts that call once, as the server's, and tells it from a second call
    /// of the train at the same station.
    span: Option<(CallIdx, CallIdx)>,
    /// A ride's train starts its run at its first call, as a board says
    /// ([`crate::timetable::Call::starts`]): a change onto it there counts
    /// its delay as a train leaving its first stop, not one passing through.
    starts: bool,
}

struct Builder<'a> {
    tt: &'a Timetable,
    zone: &'a TimeZone,
    used: HashSet<StationIdx>,
    pieces: Vec<Piece>,
    index: HashMap<Piece, usize>,
}

fn point(station: StationIdx, t: Timestamp) -> (i64, StationIdx) {
    (t.as_second().div_euclid(60), station)
}

impl Builder<'_> {
    fn intern(&mut self, piece: Piece) -> usize {
        if let Some(&i) = self.index.get(&piece) {
            return i;
        }
        let i = self.pieces.len();
        self.pieces.push(piece.clone());
        self.index.insert(piece, i);
        i
    }
}

/// What the search kept to, for the page's own search through picks.
#[derive(Clone)]
pub struct Bounds {
    pub time_box: TimeBox,
    pub extra: SignedDuration,
    pub missed_by: SignedDuration,
}

pub struct Plot<'a> {
    pub title: String,
    pub bounds: Bounds,
    /// Everything on some connection within the limits, drawn as the network.
    pub usable: &'a Usable,
    pub subtitle: String,
    /// What was searched and where the data comes from, line by line.
    pub about: Vec<String>,
    pub metric: Metric,
    /// Where every time is shown in.
    pub zone: TimeZone,
    /// Link back to the search form that produced the plot.
    pub back: Option<String>,
}

/// Every metric that can be computed, and the index of `requested` among them:
/// only the requested metric must work; others are offered if they do.
fn metrics(net: &Network<'_>, requested: Metric) -> Result<(Vec<MetricOut>, usize)> {
    let mut metrics = Vec::new();
    let mut shown = 0;
    for &m in Metric::value_variants() {
        let heights = match heights(net, m) {
            Ok(h) => h,
            Err(e) if m == requested => return Err(e),
            Err(_) => continue,
        };
        if m == requested {
            shown = metrics.len();
        }
        let id = m.to_possible_value().map(|v| v.get_name().to_owned()).unwrap_or_default();
        let heights = heights.map(|h| h.map(|h| (h * 100.0).round() / 100.0));
        metrics.push(MetricOut { id, unit: m.unit(), description: m.description(), heights });
    }
    Ok((metrics, shown))
}

/// The usable rides, waits and walks as pieces (indexes into the builder's).
fn network_pieces(builder: &mut Builder<'_>, usable: &Usable) -> Result<Vec<usize>> {
    let tt = builder.tt;
    let mut out = Vec::new();
    for run in &usable.rides {
        let t = tt.trip(run.trip)?;
        let (mut pts, mut skips, mut setdowns) = (Vec::new(), Vec::new(), Vec::new());
        let (mut no_board, mut no_alight) = (Vec::new(), Vec::new());
        for k in (run.from.0..=run.to.0).map(CallIdx) {
            let call = tt.call(run.trip, k)?;
            let first = pts.len();
            let past_board = k > run.from;
            if past_board {
                pts.extend(call.arrival_time().map(|at| point(call.station, at)));
            }
            if k < run.to {
                pts.extend(call.departure_time().or_else(|| call.arrival_time()).map(|at| point(call.station, at)));
            }
            if call.cancelled && pts.len() > first {
                skips.push(first);
            } else if past_board && k < run.to && call.departure_time().is_none() && pts.len() > first {
                setdowns.push(first);
            }
            // Every call of a ride has a time (one without ends the ride:
            // `reach::ride_end`), so `first` is its own point.
            if !call.access.may_board() {
                no_board.push(first);
            }
            if !call.access.may_alight() {
                no_alight.push(first);
            }
        }
        // Rows for where trains are boarded or left, as for connections.
        let (b, a) = (tt.call(run.trip, run.from)?, tt.call(run.trip, run.to)?);
        builder.used.extend([b.station, a.station]);
        let info = format!(
            "{}{} · {} {} → {} {}",
            t.label,
            t.headsign.as_deref().map(|h| format!(" → {h}")).unwrap_or_default(),
            text::timed(b.departure.or(b.arrival), builder.zone),
            tt.station(b.station)?.name,
            text::timed(a.arrival.or(a.departure), builder.zone),
            tt.station(a.station)?.name,
        );
        out.push(builder.intern(Piece {
            kind: "ride",
            info,
            warn: false,
            trip: Some(run.trip),
            pts,
            skips,
            setdowns,
            no_board,
            no_alight,
            span: Some((run.from, run.to)),
            starts: b.starts,
        }));
    }
    for w in &usable.waits {
        let pts = vec![point(w.station, w.from), point(w.station, w.to)];
        let info = format!("at {}", tt.station(w.station)?.name);
        builder.used.insert(w.station);
        out.push(builder.intern(Piece {
            kind: "wait",
            info,
            warn: false,
            trip: None,
            pts,
            skips: Vec::new(),
            setdowns: Vec::new(),
            no_board: Vec::new(),
            no_alight: Vec::new(),
            span: None,
            starts: false,
        }));
    }
    for w in &usable.walks {
        let fp = tt.footpath(w.footpath)?;
        let end = checked::later(w.start, fp.duration, "walk")?;
        let pts = vec![point(fp.from, w.start), point(fp.to, end)];
        let info = format!("walk {} to {}", text::duration(fp.duration), tt.station(fp.to)?.name);
        builder.used.extend([fp.from, fp.to]);
        out.push(builder.intern(Piece {
            kind: "walk",
            info,
            warn: false,
            trip: None,
            pts,
            skips: Vec::new(),
            setdowns: Vec::new(),
            no_board: Vec::new(),
            no_alight: Vec::new(),
            span: None,
            starts: false,
        }));
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

/// The plot of every connection within the limits and their fallbacks (the
/// network), as an HTML page; the page finds the best connections itself.
pub fn render(net: &Network<'_>, plot: &Plot<'_>) -> Result<String> {
    let tt = net.tt;
    let (metrics, shown) = metrics(net, plot.metric)?;
    let mut builder = Builder {
        tt,
        zone: &plot.zone,
        used: HashSet::from([tt.origin, tt.destination]),
        pieces: Vec::new(),
        index: HashMap::new(),
    };

    let network = network_pieces(&mut builder, plot.usable)?;
    let mut stations: Vec<StationIdx> = builder.used.into_iter().collect();
    stations.sort_unstable();

    let data = Data {
        title: plot.title.clone(),
        subtitle: plot.subtitle.clone(),
        about: plot.about.clone(),
        back: plot.back.clone(),
        tz: plot.zone.iana_name().context("the time zone has no IANA name")?.to_owned(),
        metrics,
        metric: shown,
        stations,
        names: tt.stations.iter().map(|s| s.name.clone()).collect(),
        trips: tt
            .trips
            .iter()
            .map(|t| format!("{}{}", t.label, t.headsign.as_deref().map(|h| format!(" → {h}")).unwrap_or_default()))
            .collect(),
        pieces: builder.pieces,
        network,
        limits: LimitsOut {
            origin: tt.origin,
            destination: tt.destination,
            start: plot.bounds.time_box.start.as_second().saturating_add(59).div_euclid(60),
            end: plot.bounds.time_box.end.as_second().div_euclid(60),
            extra: plot.bounds.extra.as_mins(),
            missed_by: plot.bounds.missed_by.as_mins(),
        },
    };
    page::PLOT.render(&data)
}

#[cfg(test)]
#[path = "plot_tests.rs"]
mod tests;
