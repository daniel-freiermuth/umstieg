//! One search, from stations and limits to the plot page (`umstieg serve`).

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures::future::{join_all, try_join_all};
use jiff::civil;
use jiff::tz::{TimeZone, TimeZoneDatabase};
use jiff::{SignedDuration, Timestamp};
use tokio::sync::mpsc::UnboundedSender;

use crate::keys::Keys;
use crate::motis::{Motis, Stop};
use crate::reach::{self, At, Limits, Network, TimeBox};
use crate::rejseplanen::{self, Rejseplanen};
use crate::sj::{self, Sj};
use crate::sketch::{self, Sketch};
use crate::text::{clock, clock_from, duration, moment};
use crate::trafikverket::{self, Trafikverket};
use crate::usable::{Pieces, Usable};
use crate::{checked, complete, db, dead_ends, efa, fallback, plot, rough, timetable, zone};

/// Upper limit of the options in minutes (`--min-transfer`, `--missed-by`):
/// a week, far beyond any search the timetable covers.
const MAX_MINUTES: i64 = 7 * 24 * 60;
/// Upper limit of `--extra-hours`, a week too.
const MAX_EXTRA_HOURS: f64 = 7.0 * 24.0;

/// `--extra-hours`: a number of hours from 0 to a week.
fn extra_hours(s: &str) -> Result<f64, String> {
    let hours: f64 = s.parse().map_err(|e| format!("{e}"))?;
    if (0.0..=MAX_EXTRA_HOURS).contains(&hours) {
        Ok(hours)
    } else {
        Err(format!("{hours} is not in 0..={MAX_EXTRA_HOURS}"))
    }
}

/// Whether the plot page can show times in `zone`: JavaScript's Intl takes
/// IANA names only, not a POSIX rule ("CET-1CEST", no name), "Etc/Unknown",
/// nor the tzdb directory's other entries ("Factory", "posixrules", "posix/…").
fn showable(zone: &TimeZone) -> bool {
    zone.iana_name().is_some_and(|name| {
        let name = name.to_ascii_lowercase();
        !["factory", "posixrules", "localtime"].contains(&name.as_str())
            && !["posix/", "right/"].iter().any(|dir| name.starts_with(dir))
    })
}

/// `--time-zone`: an IANA name such as "Europe/Berlin". One the system's tzdb
/// lacks comes from the bundled copy: browsers fill in legacy links
/// ("Asia/Calcutta") that Debian's and Ubuntu's default tzdata leave out.
fn time_zone(s: &str) -> Result<TimeZone, String> {
    TimeZone::get(s)
        .or_else(|_| TimeZoneDatabase::bundled().get(s))
        .ok()
        .filter(showable)
        .ok_or_else(|| format!("{s:?} is not a time zone name such as Europe/Berlin"))
}

/// This machine's time zone: TZ ("Europe/Berlin", ":Europe/Berlin" or a
/// zoneinfo path) if set, else /etc/localtime, named by /etc/timezone where
/// it is a copy rather than a link, else /etc/timezone's where there is no
/// /etc/localtime; one the plot page can show. A name the system's tzdb lacks
/// comes from the bundled copy, as for `--time-zone`.
fn machine_zone() -> Result<TimeZone> {
    let zone = TimeZone::try_system()
        .or_else(|err| {
            bundled_zone(Path::new("/etc/localtime"))
                .or_else(|| etc_timezone_zone(Path::new("/etc/timezone"), Path::new("/etc/localtime")))
                .ok_or(err)
        })
        .context("cannot tell this machine's time zone; give --time-zone")?;
    let zone = match zone.iana_name() {
        Some(_) => zone,
        None => etc_timezone_zone(Path::new("/etc/timezone"), Path::new("/etc/localtime")).unwrap_or(zone),
    };
    if !showable(&zone) {
        bail!("this machine's time zone has no IANA name such as Europe/Berlin; give --time-zone");
    }
    Ok(zone)
}

/// With TZ unset, the zone `etc_timezone` names, as `--time-zone` takes it,
/// if its rules are those in `localtime`: jiff reads an /etc/localtime that
/// is a copy, not a link (a container's bind mount of the host's), without a
/// name, and Debian and its containers name it there. That name goes stale
/// (a Debian image's "Etc/UTC" under a host's localtime), so one whose rules
/// differ is not taken. Where there is no `localtime` at all (an image
/// without one that gets only /etc/timezone), the name is taken, as
/// iana-time-zone took it before the move to jiff.
fn etc_timezone_zone(etc_timezone: &Path, localtime: &Path) -> Option<TimeZone> {
    if std::env::var_os("TZ").is_some() {
        return None;
    }
    let name = std::fs::read_to_string(etc_timezone).ok()?;
    let zone = time_zone(name.trim()).ok()?;
    if localtime.symlink_metadata().is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound) {
        return Some(zone);
    }
    let local = TimeZone::tzif(name.trim(), &std::fs::read(localtime).ok()?).ok()?;
    same_rules(&zone, &local).then_some(zone)
}

/// Whether `a` and `b` show every moment from 1970 to 2200 with the same
/// offset and abbreviation, however their data is encoded: jiff's "UTC" is
/// built in, and the bundled tzdb's zones are not the system's files byte for
/// byte (transitions that change nothing, Ireland's DST flag the other way
/// round). Searches run on live timetables, so history before 1970 is left
/// out: Debian's files keep a zone's own (backzone), the bundled tzdb has it
/// share another's ("Europe/Stockholm" is Berlin's). Both are constant
/// between their transitions, so the moments to compare are 1970 and each
/// transition of either after it.
fn same_rules(a: &TimeZone, b: &TimeZone) -> bool {
    const END: Timestamp = Timestamp::constant(7_258_118_400, 0);
    /// A zone file without rules past its last transition (a version 1 file,
    /// or an empty footer) has jiff repeat that transition forever, so the
    /// walk ends where it stops moving forward.
    fn changes(zone: &TimeZone) -> impl Iterator<Item = Timestamp> + '_ {
        let mut last = Timestamp::UNIX_EPOCH;
        zone.following(Timestamp::UNIX_EPOCH).map(|change| change.timestamp()).take_while(move |&at| {
            let onward = at > last && at < END;
            last = at;
            onward
        })
    }
    let same_at = |at: Timestamp| {
        let (a, b) = (a.to_offset_info(at), b.to_offset_info(at));
        a.offset() == b.offset() && a.abbreviation() == b.abbreviation()
    };
    same_at(Timestamp::UNIX_EPOCH) && changes(a).chain(changes(b)).all(same_at)
}

/// The zone TZ names, else the one the `localtime` symlink points to, from
/// the bundled tzdb: jiff looks either name up in the system's only, and a
/// link to a name the system lacks dangles. A leading ':' and a path up to
/// "zoneinfo/" are left off.
fn bundled_zone(localtime: &Path) -> Option<TimeZone> {
    let tz = match std::env::var_os("TZ") {
        Some(tz) => tz,
        None => std::fs::read_link(localtime).ok()?.into_os_string(),
    };
    let tz = tz.to_str()?;
    let tz = tz.strip_prefix(':').unwrap_or(tz);
    let name = tz.rsplit_once("zoneinfo/").map_or(tz, |(_, name)| name);
    TimeZoneDatabase::bundled().get(name).ok()
}

/// Stations, time and every limit of a search. The web form is generated from
/// these arguments, so options added here show up there too.
#[derive(clap::Args, Clone)]
#[expect(clippy::struct_excessive_bools, reason = "command-line switches, one field each")]
pub struct SearchArgs {
    /// Origin station: its name; the best-matching stop is taken.
    pub from: String,
    /// Destination station: its name; the best-matching stop is taken.
    pub to: String,
    /// Earliest departure, or the latest arrival when arriving by it, in the time zone below:
    /// "HH:MM" (today) or "YYYY-MM-DD HH:MM". Default: now.
    #[arg(long)]
    pub at: Option<String>,
    /// Arrive by the time given instead of leaving after it.
    #[arg(long)]
    pub arrive_by: bool,
    /// Time zone of the time given and of every time shown, e.g. "Europe/Berlin". Default:
    /// the server's (TZ, else the system's); the form fills in the browser's.
    #[arg(long, value_parser = time_zone)]
    pub time_zone: Option<TimeZone>,
    /// Arrive at most this many hours later than the earliest possible arrival (arriving by a
    /// time: leave at most this many hours earlier than the latest possible departure).
    #[arg(long, default_value_t = 3.0, value_parser = extra_hours)]
    pub extra_hours: f64,
    /// Changes shorter than this many minutes are flagged with ⚠.
    #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(i64).range(0..=MAX_MINUTES))]
    pub min_transfer: i64,
    /// Also list changes the times (planned or live) miss by up to this many
    /// minutes (marked ✗): a train may still wait or delays shift. 0 = only feasible ones.
    #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(i64).range(0..=MAX_MINUTES))]
    pub missed_by: i64,
    /// Station to route the rough search through; repeatable.
    #[arg(long)]
    pub via: Vec<String>,
    /// Transitous stop id of FROM: the station exactly, as the web form picks
    /// it, instead of the best match for the name.
    #[arg(long, hide = true)]
    pub from_id: Option<String>,
    /// Transitous stop id of TO.
    #[arg(long, hide = true)]
    pub to_id: Option<String>,
    /// Transitous stop ids of the --via stations, in the same order.
    #[arg(long, hide = true)]
    pub via_id: Vec<String>,
    /// Transfer stations of the planner's answers used to widen the rough search.
    #[arg(long, default_value_t = 6)]
    pub hubs: usize,
    /// Don't use DB's station boards even if credentials are configured.
    #[arg(long)]
    pub no_db: bool,
    /// Don't use Trafikverket's train announcements (Sweden) even if a key is configured.
    #[arg(long)]
    pub no_trafikverket: bool,
    /// Fetch DB boards for every stop of the rough routes' trains, not only where
    /// they start or end: more change points, ~3× the DB requests on a cold cache.
    #[arg(long)]
    pub all_stops: bool,
    /// Ignore delays: planned times only. DB's latest schedule (cancellations,
    /// diversions, extra trains) still applies.
    #[arg(long)]
    pub planned: bool,
    /// Ask Transitous, EFA and SJ again instead of reusing their answers from
    /// the last 10 minutes (DB's plans for a day are fixed and stay cached).
    #[arg(long)]
    pub fresh: bool,
}

/// Services asked and how we identify to them: set when `umstieg serve`
/// starts, for all its searches, not per search in the web form.
#[derive(clap::Args, Clone)]
pub struct Endpoints {
    /// EFA journey planner asked for local legs between German stops (empty: none).
    /// It knows trams and buses Transitous can miss.
    #[arg(long, default_value = "https://www.vrn.de/mngvrn")]
    pub efa: String,
    /// MOTIS API base URL.
    #[arg(long, default_value = "https://api.transitous.org")]
    pub api: String,
    /// DB Timetables API base URL, asked for foreign stations' boards.
    #[arg(long, default_value = db::API)]
    pub db_api: String,
    /// DB OpenBoards API base URL, asked for German stations' boards (empty:
    /// the Timetables API for those too).
    #[arg(long, default_value = db::OPENBOARDS_API)]
    pub openboards_api: String,
    /// Trafikverket open API URL.
    #[arg(long, default_value = trafikverket::API)]
    pub trafikverket_api: String,
    /// SJ's booking API, asked for connections through Sweden (empty: not asked).
    #[arg(long, default_value = sj::API)]
    pub sj: String,
    /// Rejseplanen's backend, asked for Danish stations' boards (empty: not asked).
    #[arg(long, default_value = rejseplanen::API)]
    pub rejseplanen: String,
    /// Contact sent in the User-Agent, as the Transitous usage policy requires.
    #[arg(long, env = "UMSTIEG_CONTACT", default_value = "https://github.com/daniel-freiermuth")]
    pub contact: String,
}

impl Endpoints {
    pub fn user_agent(&self) -> String {
        format!("umstieg/{} ({})", env!("CARGO_PKG_VERSION"), self.contact)
    }
}

/// Progress of a running search.
pub enum Event<'a> {
    Stage(&'a str),
    Warning(&'a str),
    /// How the current stage is getting on, about every `REPORT_EVERY`; each
    /// replaces the one before.
    Progress(&'a str),
}

/// What a search came to: the plot page, or a report of why there is none.
pub enum Outcome {
    /// The plot page.
    Plot(String),
    /// No connection: the timetable searched and when the planner's first one goes.
    NoConnection { report: String },
}

/// How the plot page links to the server.
pub struct PlotPage {
    /// Link back to the search form that started the search.
    pub back: Option<String>,
    /// Where the search draws what it has seen (the progress page).
    pub sketch: Sketch,
}

/// Runs a search and renders its plot page. DB and Trafikverket
/// are asked if `keys` has theirs (and `--no-db`/`--no-trafikverket` don't
/// say otherwise).
#[tracing::instrument(name = "search", skip_all, fields(from = %args.from, to = %args.to))]
pub async fn run(
    args: &SearchArgs,
    endpoints: &Endpoints,
    keys: Keys,
    plot: PlotPage,
    events: &(dyn Fn(Event<'_>) + Sync),
) -> Result<Outcome> {
    // Warnings also go to the operator's log.
    let events = &|event: Event<'_>| {
        if let Event::Warning(warning) = event {
            tracing::warn!("{warning}");
        }
        events(event);
    };
    let user_agent = endpoints.user_agent();
    let sketch = plot.sketch.clone();
    let motis = Motis::new(&endpoints.api, &user_agent)?.sketching(sketch.clone()).refreshing(args.fresh);
    let feeds = Feeds::new(args, endpoints, keys, &user_agent, &sketch, events)?;
    let (efa, db, tv) = (feeds.efa.as_ref(), feeds.db.as_ref(), feeds.tv.as_ref());
    let rejseplanen = feeds.rejseplanen.as_ref();

    let zone = match &args.time_zone {
        Some(zone) => zone.clone(),
        None => machine_zone()?,
    };
    let time = parse_time_in(args.at.as_deref(), &zone, Timestamp::now())?;
    let at = if args.arrive_by { At::Arrival(time) } else { At::Departure(time) };
    // Options are range-checked by clap; checked again here for searches set up
    // in code, so that none of them can make the time arithmetic overflow.
    let min_transfer = checked::minutes(args.min_transfer, "--min-transfer")?;
    let missed_by = checked::minutes(args.missed_by.max(0), "--missed-by")?;
    let extra = extra_time(args.extra_hours)?;
    events(Event::Stage("Finding stations"));
    let (origin, destination, vias) = stations(&motis, args).await?;
    // Drawn first, before the planner's answer says which departures are searched: the time given.
    sketch.draw_all(|| sketch::ends(&origin, &destination, time, time));
    let asked = || feeds.so_far(&motis);

    events(Event::Stage("Asking Transitous and EFA for rough routes"));
    let departures = rough::departures(&motis, &origin, &destination, at, extra);
    let rough::Departures { time: from, span, first_slice } = ticking(departures, events, asked).await?;
    let query = rough::Query { origin, destination, time: from, span, vias, auto_hubs: args.hubs };
    let mut rough = ticking(rough::collect(&motis, efa, &query, first_slice), events, asked).await?;
    let with_sj = with_sj(&feeds, &query, &mut rough, events, asked).await;
    events(Event::Stage("Building the timetable from station boards (DB, Trafikverket, Rejseplanen)"));
    let boards = timetable::build(
        &motis,
        timetable::Boarders { db, rejseplanen },
        tv,
        &rough.itineraries,
        &query.origin,
        &query.destination,
        args.all_stops,
    );
    let mut built = ticking(boards, events, asked).await;
    if args.planned {
        built.timetable.ignore_delays();
    }
    sketch.draw(|| timetable_sketch(&built.timetable));
    for warning in rough.warnings.iter().chain(&built.warnings) {
        events(Event::Warning(warning));
    }

    events(Event::Stage("Finding what the connections use"));
    let limits = Limits { origin: built.timetable.origin, at, extra, missed_by };
    let completing = async |tt: &mut timetable::Timetable, wanted: &[timetable::TripIdx]| {
        ticking(complete_stops(&motis, tt, wanted, events, &sketch), events, asked).await;
    };
    let (built, limits, Found { found, network }) = searched(built, limits, events, completing).await?;
    let requests = feeds.summary(&motis);
    // What the search cost the services, for the operator (Transitous asks to keep the load light).
    tracing::info!(
        transitous = motis.request_count(),
        efa = efa.map(efa::Efa::request_count),
        db = db.map(db::Db::request_count),
        trafikverket = tv.map(Trafikverket::request_count),
        sj = feeds.sj.as_ref().map(Sj::request_count),
        rejseplanen = rejseplanen.map(Rejseplanen::request_count),
        db_quota_wait = ?db.map(db::Db::waited),
        "requests sent"
    );
    let report = Report {
        args: args.clone(),
        built,
        found,
        network,
        limits,
        hubs: rough.hubs,
        planner_first: rough.first,
        requests,
        with_db: db.is_some(),
        with_sj,
        zone,
        min_transfer,
        plot,
    };
    blocking(events, move |updates| report.write(updates)).await
}

/// The timetable as the progress page draws it, on the plot's remaining-time
/// heights (none if they can't be computed).
fn timetable_sketch(tt: &timetable::Timetable) -> sketch::Item {
    let heights: Vec<Option<i32>> =
        plot::remaining_ride_minutes(tt).map(|h| h.into_iter().collect()).unwrap_or_default();
    sketch::timetable(tt, &heights)
}

/// What a search found: what the box is built on (the earliest arrival or
/// latest departure) and the box, `None` without a connection; what the
/// connections and their changes' fallbacks use.
struct Found {
    found: Option<(Timestamp, TimeBox)>,
    network: Usable,
}

/// What the connections within `limits` use, and the fallbacks of their
/// changes, with `complete` first filling in the stops of the trains they
/// ride that only DB boards know. The network is then found again on the
/// completed timetable, the one the page searches: changes at the stops
/// filled in count like any other.
async fn searched(
    built: timetable::Build,
    limits: Limits,
    events: &(dyn Fn(Event<'_>) + Sync),
    complete: impl AsyncFnOnce(&mut timetable::Timetable, &[timetable::TripIdx]),
) -> Result<(timetable::Build, Limits, Found)> {
    let (mut built, wanted, limits) = blocking(events, move |_| {
        let net = Network::new(&built.timetable)?;
        let wanted = match reach::connections(&net, &limits)? {
            Some(found) => complete::wanted(&built.timetable, &found.pieces.usable().rides),
            None => Vec::new(),
        };
        Ok((built, wanted, limits))
    })
    .await?;
    complete(&mut built.timetable, &wanted).await;
    blocking(events, move |_| {
        let net = Network::new(&built.timetable)?;
        let found = match reach::connections(&net, &limits)? {
            Some(found) => {
                let network = drawn(&net, found.pieces, limits.missed_by, limits.extra)?;
                Found { found: Some((found.pivot, found.time_box)), network }
            }
            None => Found { found: None, network: Usable::default() },
        };
        Ok((built, limits, found))
    })
    .await
}

/// What the connections use, and also what the fallbacks of every change on
/// them use, drawn: so the page finds the fallbacks of connections it finds
/// itself. Without the dead ends ([`dead_ends`]): no connection gains
/// anything going into one, so their changes get no fallbacks either (what
/// those use beyond the dead end, no change the page offers would). The
/// connections' dead ends stay out also where a fallback joins them to the
/// way on (riding back through one): drawn, their changes would lack the
/// fallbacks the page then finds itself.
fn drawn(net: &Network<'_>, pieces: Pieces, missed_by: SignedDuration, extra: SignedDuration) -> Result<Usable> {
    let main = dead_ends::pruned(net.tt, pieces.usable())?;
    let fallbacks = fallback::drawn(net, &main, missed_by, extra)?;
    let mut all = main.pieces();
    all.extend(fallbacks);
    dead_ends::pruned(net.tt, all.usable())
}

/// Often there is a connection, only outside the time and corridor searched
/// (the last bus has gone): when the planner's first one leaves and arrives, if any.
fn later(planner_first: Option<(Timestamp, Timestamp)>, zone: &TimeZone) -> String {
    let at = |t: Timestamp| format!("{}, {}", zone.to_datetime(t).strftime("%a %-d %b"), clock(t, zone));
    planner_first.map_or_else(String::new, |(leaves, arrives)| {
        format!("\nTransitous's first connection leaves {} and arrives {}.", at(leaves), at(arrives))
    })
}

/// Origin, destination and vias: as picked in the form, or the best match for the names.
async fn stations(motis: &Motis, args: &SearchArgs) -> Result<(Stop, Stop, Vec<Stop>)> {
    check_via_ids(args)?;
    let (origin, destination) = tokio::try_join!(
        station(motis, &args.from, args.from_id.as_deref()),
        station(motis, &args.to, args.to_id.as_deref())
    )?;
    let via_ids = args.via_id.iter().map(|id| Some(id.as_str())).chain(std::iter::repeat(None));
    let vias = try_join_all(args.via.iter().zip(via_ids).map(|(name, id)| station(motis, name, id))).await?;
    Ok((origin, destination, vias))
}

/// Via ids, if given, pair up with the vias.
fn check_via_ids(args: &SearchArgs) -> Result<()> {
    if !args.via_id.is_empty() && args.via_id.len() != args.via.len() {
        bail!("--via-id: one per --via ({} for {})", args.via_id.len(), args.via.len());
    }
    Ok(())
}

/// The station picked in the form (`id`), or the best match for `name`.
async fn station(motis: &Motis, name: &str, id: Option<&str>) -> Result<Stop> {
    match id {
        Some(id) => motis.stop_by_id(name, id).await,
        None => motis.stop(name).await,
    }
}

/// Fills in the stops of the `wanted` trains, known only from DB boards,
/// from Transitous (see `complete`). Failures only cost those stops. Each
/// train asked about is drawn as its answer comes.
async fn complete_stops(
    motis: &Motis,
    tt: &mut timetable::Timetable,
    wanted: &[timetable::TripIdx],
    events: &(dyn Fn(Event<'_>) + Sync),
    sketch: &Sketch,
) {
    if wanted.is_empty() {
        return;
    }
    events(Event::Stage("Asking Transitous for the stops of trains known only from DB boards"));
    let tt_ref = &*tt;
    let found = join_all(wanted.iter().map(|&trip| async move {
        let found = complete::lookup(motis, tt_ref, trip).await;
        sketch.draw(|| sketch::Item::AskedTrain { trip: trip.0 });
        found
    }))
    .await;
    for (&trip, found) in wanted.iter().zip(found) {
        match found {
            Ok(Some(leg)) => {
                if let Some(moved) = timetable::add_stops(tt, trip, &leg) {
                    let (before, label) = (moved.len(), tt.trip(trip).map(|t| (t.calls.len(), t.label.as_str())));
                    if let Ok((after, label)) = label {
                        tracing::debug!(train = label, before, after, "stops from Transitous");
                    }
                } else {
                    tracing::debug!(trip = trip.0, "Transitous' copy adds no stops or disagrees");
                }
            }
            Ok(None) => {}
            Err(e) => {
                let label = tt.trip(trip).map(|t| t.label.clone()).unwrap_or_default();
                events(Event::Warning(&format!("stops of {label} from Transitous: {e:#}")));
            }
        }
    }
}

/// Runs `job` on a blocking thread (CPU-bound work, keeping the runtime's
/// other tasks, e.g. a web server, responsive on any runtime), passing the
/// stages it reaches on to `events` as they come.
async fn blocking<T: Send + 'static>(
    events: &(dyn Fn(Event<'_>) + Sync),
    job: impl FnOnce(&UnboundedSender<&'static str>) -> Result<T> + Send + 'static,
) -> Result<T> {
    let (stages, mut received) = tokio::sync::mpsc::unbounded_channel();
    let handle = tokio::task::spawn_blocking(move || job(&stages));
    // Ends when the job drops its sender: finished, failed or panicked.
    while let Some(stage) = received.recv().await {
        events(Event::Stage(stage));
    }
    handle.await.context("the search thread failed")?
}

/// How often slow work reports how it is getting on (tests: every 10 ms).
const REPORT_EVERY: Duration = if cfg!(test) { Duration::from_millis(10) } else { Duration::from_secs(1) };

/// `work`, with what `status` says passed on as progress about every `REPORT_EVERY`.
async fn ticking<T>(
    work: impl Future<Output = T>,
    events: &(dyn Fn(Event<'_>) + Sync),
    status: impl Fn() -> String,
) -> T {
    let mut every = tokio::time::interval(REPORT_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The first tick is at once: nothing to say yet.
    every.tick().await;
    let mut work = std::pin::pin!(work);
    loop {
        // The work first: tokio::select! picks at random.
        let tick = std::pin::pin!(every.tick());
        match futures::future::select(work.as_mut(), tick).await {
            futures::future::Either::Left((done, _)) => return done,
            futures::future::Either::Right(_) => events(Event::Progress(&status())),
        }
    }
}

/// The services a search may ask besides Transitous; each `None` when off.
struct Feeds {
    efa: Option<efa::Efa>,
    db: Option<db::Db>,
    tv: Option<Trafikverket>,
    sj: Option<Sj>,
    rejseplanen: Option<Rejseplanen>,
}

impl Feeds {
    /// EFA and SJ unless their endpoint is empty; DB and Trafikverket with a
    /// key, unless switched off.
    fn new(
        args: &SearchArgs,
        endpoints: &Endpoints,
        keys: Keys,
        user_agent: &str,
        sketch: &Sketch,
        events: &(dyn Fn(Event<'_>) + Sync),
    ) -> Result<Self> {
        let efa = (!endpoints.efa.is_empty())
            .then(|| efa::Efa::new(&endpoints.efa, user_agent))
            .transpose()?
            .map(|efa| efa.sketching(sketch.clone()).refreshing(args.fresh));
        let db = match (args.no_db, keys.db) {
            (false, Some(credentials)) => {
                Some(db::Db::new(&endpoints.db_api, credentials, user_agent)?.openboards(&endpoints.openboards_api))
            }
            (false, None) => {
                events(Event::Warning(
                    "no DB_CLIENT_ID/DB_API_KEY (env or ~/.config/umstieg/keys.env); using Transitous only",
                ));
                None
            }
            (true, _) => None,
        };
        let tv = match (args.no_trafikverket, keys.trafikverket) {
            (false, Some(key)) => Some(Trafikverket::new(&endpoints.trafikverket_api, &key, user_agent)?),
            _ => None,
        };
        let sj = (!endpoints.sj.is_empty())
            .then(|| Sj::new(&endpoints.sj, user_agent))
            .transpose()?
            .map(|sj| sj.refreshing(args.fresh));
        let rejseplanen = (!endpoints.rejseplanen.is_empty())
            .then(|| Rejseplanen::new(&endpoints.rejseplanen, user_agent))
            .transpose()?
            .map(|rp| rp.refreshing(args.fresh));
        Ok(Self { efa, db, tv, sj, rejseplanen })
    }

    /// "38 requests to Transitous, 6 to EFA, 80 to DB · waiting 40 s more for DB's limit of 60 requests per minute".
    fn so_far(&self, motis: &Motis) -> String {
        let efa = self.efa.as_ref().map(|efa| format!(", {} to EFA", efa.request_count())).unwrap_or_default();
        let db = self
            .db
            .as_ref()
            .map(|db| {
                let quota = db.waiting().map_or_else(String::new, |left| {
                    format!(
                        " · waiting {} s more for DB's limit of {} requests per minute",
                        left.as_secs(),
                        db::REQUESTS_PER_MINUTE
                    )
                });
                format!(", {} to DB{quota}", db.request_count())
            })
            .unwrap_or_default();
        let tv = self.tv.as_ref().map(|tv| format!(", {} to Trafikverket", tv.request_count())).unwrap_or_default();
        let sj = self.sj.as_ref().map(|sj| format!(", {} to SJ", sj.request_count())).unwrap_or_default();
        let rp =
            self.rejseplanen.as_ref().map(|rp| format!(", {} to Rejseplanen", rp.request_count())).unwrap_or_default();
        format!("{} requests to Transitous{efa}{db}{tv}{sj}{rp}", motis.request_count())
    }

    /// "12 Transitous requests, 3 EFA requests, …", for the report.
    fn summary(&self, motis: &Motis) -> String {
        let count = |n: Option<usize>, name: &str| n.map(|n| format!(", {n} {name} requests")).unwrap_or_default();
        format!(
            "{} Transitous requests{}{}{}{}{}",
            motis.request_count(),
            count(self.efa.as_ref().map(efa::Efa::request_count), "EFA"),
            count(self.db.as_ref().map(db::Db::request_count), "DB"),
            count(self.tv.as_ref().map(Trafikverket::request_count), "Trafikverket"),
            count(self.sj.as_ref().map(Sj::request_count), "SJ"),
            count(self.rejseplanen.as_ref().map(Rejseplanen::request_count), "Rejseplanen"),
        )
    }
}

/// SJ's connections through Sweden added to the rough routes; `true` if
/// there are any. A failure is a warning: SJ is an extra source.
async fn with_sj(
    feeds: &Feeds,
    query: &rough::Query,
    rough: &mut rough::Rough,
    events: &(dyn Fn(Event<'_>) + Sync),
    asked: impl Fn() -> String,
) -> bool {
    let Some(sj) = &feeds.sj else { return false };
    if sj::swedish_ends(query, &rough.itineraries).is_none() {
        return false;
    }
    events(Event::Stage("Asking SJ for connections through Sweden"));
    let found = sj::rough(sj, feeds.tv.as_ref(), query, &rough.itineraries, &mut rough.warnings);
    match ticking(found, events, asked).await {
        Ok(found) => {
            let any = !found.is_empty();
            rough.itineraries.extend(found);
            any
        }
        Err(e) => {
            rough.warnings.push(format!("SJ: {e:#}"));
            false
        }
    }
}

/// `--extra-hours` as a duration, negative meaning none.
fn extra_time(hours: f64) -> Result<SignedDuration> {
    let seconds = hours * 3600.0;
    if !(seconds.is_finite() && seconds.abs() < 1e12) {
        bail!("--extra-hours: {hours} is out of range");
    }
    Ok(SignedDuration::from_secs(timetable::whole_seconds(seconds).max(0)))
}

/// Everything the plot needs, owned, to be rendered on a blocking thread.
struct Report {
    args: SearchArgs,
    built: timetable::Build,
    /// The earliest arrival (or latest departure) and the time box; `None`
    /// if there is no connection.
    found: Option<(Timestamp, TimeBox)>,
    /// What the connections and their changes' fallbacks use.
    network: Usable,
    limits: Limits,
    hubs: Vec<String>,
    /// When the planner's earliest answer leaves and arrives.
    planner_first: Option<(Timestamp, Timestamp)>,
    /// "12 Transitous requests, 3 EFA requests, …".
    requests: String,
    with_db: bool,
    /// SJ's connections are among the rough routes.
    with_sj: bool,
    /// Where every time is shown in: --time-zone, else the machine's.
    zone: TimeZone,
    min_transfer: SignedDuration,
    plot: PlotPage,
}

impl Report {
    /// Renders the plot of the network found, sending the stages that
    /// follow to `stages`.
    fn write(self, stages: &UnboundedSender<&'static str>) -> Result<Outcome> {
        let Self {
            args,
            built,
            found,
            network,
            limits,
            hubs,
            planner_first,
            requests,
            with_db,
            with_sj,
            ref zone,
            min_transfer,
            plot: PlotPage { back, .. },
        } = self;
        let tt = &built.timetable;
        let title = format!("{} → {}", tt.station(tt.origin)?.name, tt.station(tt.destination)?.name);
        let planned = if args.planned { " · planned times, delays ignored" } else { "" };
        let asked = match limits.at {
            At::Departure(after) => format!("departing after {}{planned}", moment(after, zone)),
            At::Arrival(by) => format!("arriving by {}{planned}", moment(by, zone)),
        };
        // What was searched and where the data comes from: in the plot's ⓘ, or the report of none found.
        let mut about = vec![format!(
            "timetable: {} stations, {} trains · {} · {requests}",
            tt.stations.len(),
            tt.trips.len(),
            if hubs.is_empty() {
                "no change stations in the rough routes".to_owned()
            } else {
                format!("rough routes via {}", hubs.join(", "))
            },
        )];
        if !built.discovered.is_empty() {
            about.push(format!("stations found along trains' routes: {}", built.discovered.join(", ")));
        }
        if built.sweden_from_transitous {
            about
                .push("Trafikverket announces trains about two weeks ahead: in Sweden, Transitous's departures".into());
        }
        let Some((pivot, time_box)) = found else {
            let later = later(planner_first, zone);
            let report = format!("{title}, {asked}\n{}\n\nNo connection found.{later}\n", about.join("\n"));
            return Ok(Outcome::NoConnection { report });
        };
        let times = if args.planned { "planned times" } else { "live data where available" };
        about.push(format!("Data: Transitous, https://transitous.org/sources/ — {times}."));
        if with_db {
            about.push("Deutsche Bahn Timetables API.".into());
        }
        if built.trafikverket {
            about.push("Trafikverket open data (CC0).".into());
        }
        if with_sj {
            about.push("SJ's connection search (sj.se).".into());
        }

        let net = Network::new(tt)?;
        let tolerance = duration(limits.extra);
        let summary = match limits.at {
            At::Departure(after) => {
                format!("earliest arrival {} · up to {tolerance} later", clock_from(pivot, after, zone))
            }
            At::Arrival(by) => format!("latest departure {} · up to {tolerance} earlier", clock_from(pivot, by, zone)),
        };

        // Only fails once `run` has stopped listening.
        stages.send("Drawing the plot").ok();
        let plot = plot::Plot {
            title,
            bounds: plot::Bounds { time_box, extra: limits.extra, missed_by: limits.missed_by },
            usable: &network,
            subtitle: format!("{asked} · {summary}"),
            about,
            metric: plot::Metric::RemainingTime,
            min_transfer,
            zone: zone.clone(),
            back,
        };
        Ok(Outcome::Plot(plot::render(&net, &plot)?))
    }
}

/// For `at` relative to `now` (nothing, "HH:MM"): the date and time it stands
/// for in the search's zone, as "YYYY-MM-DDTHH:MM", so that a link names one
/// search, not whichever "now" it is opened at. In the second of a repeated
/// hour, which that would read as the first, with the offset:
/// "YYYY-MM-DDTHH:MM+01:00". `None` for a dated `at`, or one that won't parse.
pub fn dated_at(args: &SearchArgs, now: Timestamp) -> Option<String> {
    let at = args.at.as_deref().filter(|a| !a.is_empty());
    if at.is_some_and(|a| civil::Time::strptime("%H:%M", a).is_err()) {
        return None;
    }
    let zone = match &args.time_zone {
        Some(zone) => zone.clone(),
        None => machine_zone().ok()?,
    };
    let time = parse_time_in(at, &zone, now).ok()?;
    let local = time.to_zoned_datetime(zone.clone());
    let wall = local.strftime("%Y-%m-%dT%H:%M").to_string();
    let repeated = zone::earliest(&zone, local.datetime()).is_some_and(|first| first != time);
    Some(if repeated { format!("{wall}{}", local.strftime("%:z")) } else { wall })
}

/// `at` as a time in `zone`: "HH:MM" on `now`'s date there, nothing is `now`;
/// "YYYY-MM-DDTHH:MM+01:00" (from `dated_at`) is that moment.
fn parse_time_in(at: Option<&str>, zone: &TimeZone, now: Timestamp) -> Result<Timestamp> {
    let Some(at) = at.filter(|a| !a.is_empty()) else { return Ok(now) };
    if let Ok(t) = Timestamp::strptime("%Y-%m-%dT%H:%M%:z", at) {
        return Ok(t);
    }
    let wall = if let Ok(t) = civil::Time::strptime("%H:%M", at) {
        zone.to_datetime(now).date().to_datetime(t)
    } else if let Ok(dt) = civil::DateTime::strptime("%Y-%m-%d %H:%M", at) {
        dt
    } else if let Ok(dt) = civil::DateTime::strptime("%Y-%m-%dT%H:%M", at) {
        dt
    } else if let Ok(d) = civil::Date::strptime("%Y-%m-%d", at) {
        d.to_datetime(civil::Time::midnight())
    } else {
        bail!("cannot parse {at:?} for \"Time\"; use \"HH:MM\" or \"YYYY-MM-DD HH:MM\"");
    };
    let name = zone.iana_name().unwrap_or("this time zone");
    zone::earliest(zone, wall).with_context(|| format!("{at:?} does not exist in {name}"))
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
