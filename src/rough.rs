//! Rough routes from the journey planners: Transitous (MOTIS), plus EFA for
//! local legs where stops are German and SJ through Sweden. They decide which
//! stations and trains the timetable covers; the connections themselves are
//! found later.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use futures::future::{BoxFuture, OptionFuture, join, join_all};
use jiff::{SignedDuration, Timestamp};

use crate::checked;
use crate::motis::Motis;
use crate::plan::{Answer, Itinerary, Leg, Planner, Planners, Stop};
use crate::reach::At;
use crate::timetable::{Timetable, TripIdx};

/// How far past the latest hub arrival we look for onward connections.
const ONWARD_WINDOW: SignedDuration = SignedDuration::from_hours(3);
/// How far before MOTIS's earliest hub arrival onward connections are collected.
const EARLIER_ONWARD: SignedDuration = SignedDuration::from_hours(2);
/// Width of the departure slices the planner is asked for separately.
const SLICE: SignedDuration = SignedDuration::from_hours(1);
/// How much further the rough routes reach than the time box the planner's
/// answers suggest: the exact box comes from the timetable built from them,
/// and its earliest arrival can be later than the planner's (a change it
/// plans that live data breaks), its latest departure earlier. A box
/// reaching beyond that margin may miss a little at its far end.
const MARGIN: SignedDuration = SignedDuration::from_hours(1);

pub struct Query {
    pub origin: Stop,
    pub destination: Stop,
    /// The departures the rough routes cover: from `time` for `span`.
    pub time: Timestamp,
    pub span: SignedDuration,
    /// Hubs forced by the user, tried in addition to automatic ones.
    pub vias: Vec<Stop>,
    pub auto_hubs: usize,
}

/// The departures the rough routes cover: from `time` for `span`.
pub struct Departures {
    pub time: Timestamp,
    pub span: SignedDuration,
    /// Leaving after a time, the planner's answer the estimate came from is
    /// the one [`collect`] would ask first (the hour from `time`): it is
    /// passed on, not asked again. Arriving by a time it answered another
    /// question (`arriveBy`).
    pub first_slice: Option<Vec<Itinerary>>,
}

/// The departures that can be in the time box `at` and `extra` give,
/// estimated from the planner's answers about `at`. Leaving after A: from A
/// until E + extra + `MARGIN` less the shortest travel time, E the planner's
/// earliest arrival. Arriving by B: from L − extra − `MARGIN`, L the
/// planner's latest departure still arriving by B, until B less the shortest
/// travel time. With no such answer, the tolerance and margin after A (before
/// B): EFA may know services the planner misses.
pub async fn departures(
    motis: &Motis,
    origin: &Stop,
    destination: &Stop,
    at: At,
    extra: SignedDuration,
) -> Result<Departures> {
    Ok(match at {
        At::Departure(after) => {
            let answers = motis.plan(&origin.id, &destination.id, after, SLICE).await?;
            Departures { time: after, span: leaving_after(&answers, after, extra), first_slice: Some(answers) }
        }
        At::Arrival(by) => {
            let answers = motis.plan_arriving(&origin.id, &destination.id, by, SLICE).await?;
            let (time, span) = arriving_by(&answers, by, extra);
            Departures { time, span, first_slice: None }
        }
    })
}

/// When an itinerary leaves and arrives.
fn ends(i: &Itinerary) -> Option<(Timestamp, Timestamp)> {
    Some((i.legs.first()?.start_time, i.legs.last()?.end_time))
}

/// How long after `after` departures can be in the box, by the `answers`
/// leaving then or later; none: the tolerance and margin after it.
fn leaving_after(answers: &[Itinerary], after: Timestamp, extra: SignedDuration) -> SignedDuration {
    let spans: Vec<(Timestamp, Timestamp)> = answers.iter().filter_map(ends).filter(|s| s.0 >= after).collect();
    let (Some(earliest), Some(shortest)) =
        (spans.iter().map(|s| s.1).min(), spans.iter().map(|s| s.1.duration_since(s.0)).min())
    else {
        return extra.saturating_add(MARGIN);
    };
    // Saturating: a box beyond representable time ends there.
    let end = checked::earlier_or_min(checked::later_or_max(earliest, extra.saturating_add(MARGIN)), shortest);
    end.duration_since(after).max(SignedDuration::ZERO)
}

/// The departures that can be in the box, by the `answers` arriving by `by`;
/// none: those within the tolerance and margin before it.
fn arriving_by(answers: &[Itinerary], by: Timestamp, extra: SignedDuration) -> (Timestamp, SignedDuration) {
    let spans: Vec<(Timestamp, Timestamp)> = answers.iter().filter_map(ends).filter(|s| s.1 <= by).collect();
    let reach = extra.saturating_add(MARGIN);
    let (Some(latest), Some(shortest)) =
        (spans.iter().map(|s| s.0).max(), spans.iter().map(|s| s.1.duration_since(s.0)).min())
    else {
        return (checked::earlier_or_min(by, reach), reach);
    };
    let from = checked::earlier_or_min(latest, reach);
    (from, checked::earlier_or_min(by, shortest).duration_since(from).max(SignedDuration::ZERO))
}

pub struct Rough {
    pub itineraries: Vec<Itinerary>,
    /// When the planner's first answer leaves and arrives, in the departures
    /// asked for or after them (the last bus may have gone).
    pub first: Option<(Timestamp, Timestamp)>,
    pub hubs: Vec<String>,
    pub warnings: Vec<String>,
    /// The credits ([`crate::plan::More::credit`]) of the planners that found more.
    pub credits: Vec<&'static str>,
}

impl Rough {
    /// What `planner` found more ([`Planner::more`]): its itineraries, its
    /// notes and its failure as warnings, its `credit` if it found any.
    pub fn add_more(&mut self, planner: &dyn Planner, credit: &'static str, answer: Answer) {
        self.warnings.extend(answer.notes);
        match answer.found {
            Ok(found) => {
                if !found.is_empty() {
                    self.credits.push(credit);
                }
                self.itineraries.extend(found);
            }
            Err(e) => self.warnings.push(format!("{}: {e:#}", planner.name())),
        }
    }
}

/// The planners' answers plus origin→hub and hub→destination halves for
/// hubs taken from the primary planner's answers. Halves reach trains the
/// planner never combines. Every planner is asked the halves too.
/// `first_slice`: the primary planner's answer for the hour from `q.time`
/// between origin and destination, if already asked
/// ([`Departures::first_slice`]). The primary's failing fails them, another
/// planner's is a warning.
pub async fn collect(planners: &Planners<'_>, q: &Query, first_slice: Option<Vec<Itinerary>>) -> Result<Rough> {
    let primary = planners.primary();
    let Answer { found, notes } = ask(primary.plan(&q.origin, &q.destination, q.time, q.span, first_slice)).await;
    let answers = found?;
    // Later departures the planner pads with still show the corridor, which
    // matters when only local services (missing in Transitous) run in the span.
    let hubs = pick_hubs(&answers, q);
    let first = answers.iter().filter_map(ends).min();
    let baseline = departing(answers, q.time, q.span);
    let halves = join_all(hubs.iter().map(|hub| via_hub(planners, q, hub))).await;

    let mut itineraries = baseline;
    let mut warnings = notes;
    for planner in planners.others() {
        let Answer { found, notes } = ask(planner.plan(&q.origin, &q.destination, q.time, q.span, None)).await;
        warnings.extend(notes);
        match found {
            Ok(found) => itineraries.extend(departing(found, q.time, q.span)),
            Err(e) => warnings.push(format!("{}: {e:#}", planner.name())),
        }
    }
    for (hub, result) in hubs.iter().zip(halves) {
        match result {
            Ok((found, notes)) => {
                itineraries.extend(found);
                warnings.extend(notes);
            }
            Err(e) => warnings.push(format!("hub {}: {e:#}", hub.name)),
        }
    }
    Ok(Rough { itineraries, first, hubs: hubs.into_iter().map(|h| h.name).collect(), warnings, credits: Vec::new() })
}

/// A planner's answer, if it was asked; none otherwise.
async fn ask(asked: Option<BoxFuture<'_, Answer>>) -> Answer {
    match asked {
        Some(answer) => answer.await,
        None => Answer::from(Ok(Vec::new())),
    }
}

/// Stations where the planner's answers change trains, most used first, plus the user's vias.
fn pick_hubs(baseline: &[Itinerary], q: &Query) -> Vec<Stop> {
    let mut counts: HashMap<(&str, &str), usize> = HashMap::new();
    for itinerary in baseline {
        let transit: Vec<&Leg> = itinerary.legs.iter().filter(|l| l.is_transit()).collect();
        for pair in transit.windows(2) {
            let [arriving, leaving] = pair else { continue };
            for place in [&arriving.to, &leaving.from] {
                if let Some(id) = place.station_id() {
                    let count = counts.entry((id, place.name.as_str())).or_default();
                    *count = count.saturating_add(1);
                }
            }
        }
    }
    let mut ranked: Vec<_> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));

    // Feeds of different countries name the same station alike but with
    // different ids ("Lund C", "Lund Centralstation"): one hub for it.
    let key = |name: &str| crate::board::station_key(name);
    let mut names: HashSet<String> = [key(&q.origin.name), key(&q.destination.name)].into();
    let mut hubs = Vec::new();
    for stop in &q.vias {
        if names.insert(key(&stop.name)) {
            hubs.push(stop.clone());
        }
    }
    let limit = hubs.len().saturating_add(q.auto_hubs);
    for ((id, name), _) in ranked {
        if hubs.len() >= limit {
            break;
        }
        if names.insert(key(name)) {
            hubs.push(Stop { id: id.to_owned(), name: name.to_owned(), position: None });
        }
    }
    hubs
}

/// Every planner's itineraries from the origin to `hub`, then from `hub` to
/// the destination, each planner in turn; any failing fails the hub.
async fn via_hub(planners: &Planners<'_>, q: &Query, hub: &Stop) -> Result<(Vec<Itinerary>, Vec<String>)> {
    let mut notes = Vec::new();
    let mut halves = async |from: &Stop, to: &Stop, time: Timestamp, window: SignedDuration| {
        let mut found = Vec::new();
        for planner in planners.iter() {
            // Transitous's sliced like the other requests: one wide request
            // would lose earlier departures that a later one matches on arrival.
            let answer = ask(planner.plan(from, to, time, window, None)).await;
            notes.extend(answer.notes);
            found.extend(departing(answer.found?, time, window));
        }
        anyhow::Ok(found)
    };
    let mut first = halves(&q.origin, hub, q.time, q.span).await?;
    let arrivals = first.iter().filter_map(|i| i.legs.last().map(|l| l.end_time));
    let (Some(lo), Some(hi)) = (arrivals.clone().min(), arrivals.max()) else {
        return Ok((first, notes));
    };
    // MOTIS's own arrivals at the hub can be later than what the DB-corrected
    // timetable reaches (a delay making its best change infeasible, a stop it
    // doesn't know), so onward trains are collected from before them as well.
    let from = checked::earlier_or_min(lo, EARLIER_ONWARD).max(q.time);
    // A window: saturating only widens it past anything a feed answers.
    let onward = hi.duration_since(from).saturating_add(ONWARD_WINDOW);
    first.extend(halves(hub, &q.destination, from, onward).await?);
    Ok((first, notes))
}

/// Transitous as a planner: its answers asked for in hour slices
/// ([`sliced`]), between any stops; it looks runs up by their departures
/// ([`Motis::whole_run`]).
impl Planner for Motis {
    fn name(&self) -> &'static str {
        crate::motis::SOURCE
    }

    fn plan<'a>(
        &'a self,
        from: &'a Stop,
        to: &'a Stop,
        time: Timestamp,
        window: SignedDuration,
        known: Option<Vec<Itinerary>>,
    ) -> Option<BoxFuture<'a, Answer>> {
        Some(Box::pin(async move { Answer::from(sliced(self, &from.id, &to.id, time, window, known).await) }))
    }

    fn whole_run<'a>(&'a self, tt: &'a Timetable, trip: TripIdx) -> Option<BoxFuture<'a, Result<Option<Leg>>>> {
        Some(Box::pin(Self::whole_run(self, tt, trip)))
    }
}

/// The planner drops a departure if a later one arrives as early (06:38 ICE
/// 378 at Mannheim vs. 08:03 ICE 774, both reaching Göteborg at 22:05). Such
/// earlier departures are the buffer-rich alternatives this tool is about, so
/// the window is asked for in slices: each slice keeps its own best departures.
/// Answers are unfiltered: MOTIS pads them with later departures. `first`:
/// the answer for the first slice, if already asked.
///
/// Each slice starts where the one before it says: an hour on, or later
/// ([`next_slice`]). As that is known only from the answer, slices are asked
/// in pairs, a slice together with the hour after it, keeping the planner's
/// two concurrent requests ([`Motis`]) busy: where service is dense, that
/// hour is the next slice. Where the answer shows it empty, its request was
/// spent for nothing (one per gap) and its answer, or failure, is dropped;
/// the slices and answers are those asked one after another. Pairs (main,
/// hubs) run side by side.
async fn sliced(
    motis: &Motis,
    from: &str,
    to: &str,
    time: Timestamp,
    window: SignedDuration,
    first: Option<Vec<Itinerary>>,
) -> Result<Vec<Itinerary>> {
    let end = checked::later_or_max(time, window);
    let mut found = Vec::new();
    let (mut start, mut known) = (Some(time), first);
    while let Some(at) = start {
        let (answers, ahead) = if let Some(answers) = known.take() {
            (answers, None)
        } else {
            let ahead = at.checked_add(SLICE).ok().filter(|&ahead| ahead < end);
            let asked_ahead = OptionFuture::from(ahead.map(|ahead| motis.plan(from, to, ahead, SLICE)));
            let (answers, answered_ahead) = join(motis.plan(from, to, at, SLICE), asked_ahead).await;
            (answers?, ahead.zip(answered_ahead))
        };
        start = next_slice(&answers, at).filter(|&next| next < end);
        found.extend(answers);
        if let Some((ahead, answers)) = ahead
            && start == Some(ahead)
        {
            known = Some(answers?);
        }
    }
    Ok(found)
}

/// Where the slice after the one asked at `start` begins: an hour on, or at
/// the first departure its `answers` show if that is later. MOTIS pads an
/// hour without departures with later ones, so the first of them is the
/// next departure: the hours before it are empty, and a night without
/// service (the last bus 517 from Elmstein leaving Saturday 22:06, the next
/// Sunday 09:36) costs one request, not one an hour. None: past
/// representable time.
fn next_slice(answers: &[Itinerary], start: Timestamp) -> Option<Timestamp> {
    let hour_on = start.checked_add(SLICE).ok()?;
    let first = answers.iter().filter_map(ends).map(|(leaves, _)| leaves).filter(|&leaves| leaves >= start).min();
    Some(first.map_or(hour_on, |first| first.max(hour_on)))
}

/// MOTIS pads short answers with later departures, up to days later when
/// nothing runs; keep the asked-for window. An itinerary counts if any of
/// its trains leaves in it: EFA also answers an earlier journey (RNV 4 at
/// 04:13 for 05:00), whose ICE 273 from Mannheim at 06:15 is in the window.
fn departing(itineraries: Vec<Itinerary>, time: Timestamp, window: SignedDuration) -> Vec<Itinerary> {
    let span = time..=checked::later_or_max(time, window);
    itineraries
        .into_iter()
        .filter(|i| i.legs.iter().filter(|l| l.is_transit()).any(|l| span.contains(&l.start_time)))
        .collect()
}

#[cfg(test)]
#[path = "rough_tests.rs"]
mod tests;
