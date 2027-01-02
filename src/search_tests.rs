use clap::Parser;
use jiff::civil::date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

use super::{
    Endpoints, Event, Outcome, PlotPage, Report, SearchArgs, bundled_zone, dated_at, etc_timezone_zone, extra_time,
    machine_zone, parse_time_in, time_zone, who_runs,
};
use crate::bahn;
use crate::motis::Motis;
use crate::reach::{self, At, Limits, Network};
use crate::testkit::{self, Builder, at};
use crate::timetable::{CallIdx, ProductClass, TripIdx};
use crate::usable::Pieces;
use crate::zone::berlin;

const UTC: &TimeZone = &TimeZone::UTC;

fn utc(y: i16, mo: i8, d: i8, h: i8, mi: i8) -> Timestamp {
    UTC.to_timestamp(date(y, mo, d).at(h, mi, 0, 0)).unwrap()
}

// Origin: feature — date/time formats read in the given zone, aac781a (exhaustive tests, no PR); data invented
#[test]
fn formats_are_read_in_the_given_zone() {
    // 2026-10-24 10:00 UTC is 12:00 in Berlin (CEST, +2).
    let now = utc(2026, 10, 24, 10, 0);
    let cases = [
        ("08:15", utc(2026, 10, 24, 6, 15)),
        // Earlier than now is still today: no rolling over to tomorrow.
        ("00:05", utc(2026, 10, 23, 22, 5)),
        ("2026-10-30 06:30", utc(2026, 10, 30, 5, 30)), // CET by then, +1
        ("2026-10-24T06:30", utc(2026, 10, 24, 4, 30)),
        ("2026-12-01", utc(2026, 11, 30, 23, 0)), // date only: midnight
    ];
    for (at, want) in cases {
        assert_eq!(parse_time_in(Some(at), &berlin(), now).unwrap(), want, "{at}");
    }
}

// Origin: feature — today's date taken in the zone, aac781a (exhaustive tests, no PR); data invented
#[test]
fn today_is_the_date_in_the_zone_not_in_utc() {
    // 23:30 UTC on the 24th is already the 25th in Berlin.
    let now = utc(2026, 10, 24, 23, 30);
    assert_eq!(parse_time_in(Some("09:00"), &berlin(), now).unwrap(), utc(2026, 10, 25, 8, 0));
    assert_eq!(parse_time_in(Some("09:00"), UTC, now).unwrap(), utc(2026, 10, 24, 9, 0));
}

// Origin: feature — missing or empty time means now, aac781a (exhaustive tests, no PR); data invented
#[test]
fn missing_or_empty_is_now() {
    let now = utc(2026, 10, 24, 10, 7);
    assert_eq!(parse_time_in(None, &berlin(), now).unwrap(), now);
    assert_eq!(parse_time_in(Some(""), &berlin(), now).unwrap(), now);
}

// Origin: feature — DST gap rejected, repeated hour takes the first, aac781a (exhaustive tests, no PR); data invented
#[test]
fn dst_gap_is_an_error_and_the_repeated_hour_takes_the_first() {
    let now = utc(2026, 10, 24, 10, 0);
    // Clocks jump 02:00 → 03:00 on 2026-03-29: 02:30 never happens.
    let err = parse_time_in(Some("2026-03-29 02:30"), &berlin(), now).unwrap_err();
    assert!(err.to_string().contains("does not exist in Europe/Berlin"), "{err}");
    // 02:30 happens twice on 2026-10-25; the earlier one (CEST) counts.
    assert_eq!(parse_time_in(Some("2026-10-25 02:30"), &berlin(), now).unwrap(), utc(2026, 10, 25, 0, 30));
}

// Origin: bug — "now" in the repeated autumn hour dated an hour off, 96c9197 (PR #45, Flourish finding 6313); data invented
#[test]
fn now_in_the_repeated_hour_is_dated_as_that_moment() {
    let args = search_args(&["A", "C", "--time-zone", "Europe/Berlin"]);
    // 00:30 UTC is the first 02:30 on 2026-10-25 (CEST), 01:30 UTC the second (CET).
    for now in [utc(2026, 10, 25, 0, 30), utc(2026, 10, 25, 1, 30)] {
        let at = dated_at(&args, now).unwrap();
        assert_eq!(parse_time_in(Some(&at), &berlin(), now).unwrap(), now, "{at}");
    }
    assert_eq!(dated_at(&args, utc(2026, 10, 25, 0, 30)).unwrap(), "2026-10-25T02:30");
}

/// The error says a time was expected, whichever label the form gives it
/// ("Leave at or after", "Arrive at or before"): the page has no `--at`.
// Origin: bug — form error named `--at` instead of the field, 13e5952 (PR #145); data invented
#[test]
fn invalid_input_is_an_error_naming_the_field_and_the_formats() {
    let now = utc(2026, 10, 24, 10, 0);
    for at in ["25:00", "8 Uhr", "2026-02-30 10:00", "24.10.2026 06:30", "2026-10-24 06:30:00", "tomorrow", "soon"] {
        let err = parse_time_in(Some(at), &berlin(), now).unwrap_err().to_string();
        assert!(err.contains("cannot parse") && err.contains("YYYY-MM-DD HH:MM"), "{at}: {err}");
        assert!(err.contains(" as a time;") && !err.contains("--at"), "{at}: {err}");
    }
}

// Origin: mutant — kills surviving mutants of `Endpoints::user_agent` (afbfda2, no PR); data invented
#[test]
fn the_user_agent_names_umstieg_its_version_and_the_contact() {
    let endpoints = Endpoints {
        efa: String::new(),
        api: String::new(),
        db_api: String::new(),
        trafikverket_api: String::new(),
        sj: String::new(),
        rejseplanen: String::new(),
        contact: "mailto:me@example.org".to_owned(),
    };
    assert_eq!(endpoints.user_agent(), format!("umstieg/{} (mailto:me@example.org)", env!("CARGO_PKG_VERSION")));
}

// Origin: mutant — kills surviving mutants of `extra_time` (afbfda2, no PR); data invented
#[test]
fn extra_hours_become_whole_seconds_none_if_negative() {
    assert_eq!(extra_time(1.5).unwrap(), SignedDuration::from_mins(90));
    assert_eq!(extra_time(-2.0).unwrap(), SignedDuration::ZERO);
    // The largest accepted value is just under 10¹² seconds.
    assert_eq!(extra_time(277_777_777.0).unwrap(), SignedDuration::from_secs(999_999_997_200));
}

// Origin: mutant — kills surviving mutants of `extra_time`'s range check (afbfda2, no PR); data invented
#[test]
fn extra_hours_out_of_range_are_an_error() {
    let at_the_limit: f64 = 1e12 / 3600.0;
    assert_eq!((at_the_limit * 3600.0).to_bits(), 1e12_f64.to_bits(), "exactly 10¹² seconds");
    for hours in [at_the_limit, 3e9, -3e9, f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        let error = extra_time(hours).unwrap_err().to_string();
        assert!(error.starts_with("--extra-hours: ") && error.ends_with(" is out of range"), "{hours}: {error}");
    }
}

/// The search options of `argv` (after the program name), as the form's fields parse.
fn parsed(argv: &[&str]) -> Result<SearchArgs, clap::Error> {
    #[derive(clap::Parser)]
    struct Line {
        #[command(flatten)]
        args: SearchArgs,
    }
    Line::try_parse_from(std::iter::once("umstieg").chain(argv.iter().copied())).map(|l| l.args)
}

fn search_args(argv: &[&str]) -> SearchArgs {
    parsed(argv).unwrap()
}

// Origin: feature — out-of-range options rejected by clap ranges instead of overflowing, e51b80d (no-panic refactor, no PR); data invented
#[test]
fn out_of_range_options_are_rejected_instead_of_overflowing() {
    let cases = [
        ("--extra-hours", "1e300"),
        ("--extra-hours", "NaN"),
        ("--extra-hours", "inf"),
        ("--extra-hours", "-1"),
        ("--missed-by", "99999999999999"),
        ("--missed-by", "-5"),
        ("--missed-by", "10081"),
    ];
    for (option, value) in cases {
        let Err(error) = parsed(&["A", "B", &format!("{option}={value}")]) else {
            panic!("{option} {value} accepted");
        };
        assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation, "{option} {value}: {error}");
    }
    let extremes = ["--extra-hours=168", "--missed-by=10080"];
    let search = search_args(&["A", "B"].into_iter().chain(extremes).collect::<Vec<_>>());
    assert_eq!((search.extra_hours, search.missed_by), (168.0, 10080));
}

// Origin: feature — --time-zone takes IANA zone names only, 46dc9e0 (PR #1); data real (tzdb names)
#[test]
fn the_time_zone_is_a_zone_name() {
    let zone = search_args(&["A", "C", "--time-zone", "Asia/Kolkata"]).time_zone.unwrap();
    assert_eq!(zone.iana_name(), Some("Asia/Kolkata"));
    assert!(search_args(&["A", "C"]).time_zone.is_none(), "the machine's");
    // Names the tzdb directory has but the plot page's Intl can't show times in.
    let unusable = ["Etc/Unknown", "Factory", "posixrules", "localtime", "posix/Europe/Berlin", "right/Europe/Berlin"];
    for zone in ["CEST", "+02:00", "europe/berlin ", ""].into_iter().chain(unusable) {
        let err = time_zone(zone).unwrap_err();
        assert!(err.ends_with("is not a time zone name such as Europe/Berlin"), "{zone}: {err}");
    }
}

// Origin: bug — legacy zone names (Asia/Calcutta) missing from Debian/Ubuntu tzdb, ec9e379 (PR #116, Flourish finding 8400); data real (tzdb)
#[test]
fn names_the_system_tzdb_lacks_come_from_the_bundled_one() {
    if testkit::in_child() {
        // Browsers name zones by legacy links ("Asia/Calcutta") that Debian's
        // and Ubuntu's default tzdata leave out; this tzdb has Berlin only.
        assert!(TimeZone::get("Asia/Calcutta").is_err(), "the test's tzdb lacks it");
        assert_eq!(time_zone("Asia/Calcutta").unwrap().iana_name(), Some("Asia/Calcutta"));
        assert_eq!(time_zone("Europe/Berlin").unwrap().iana_name(), Some("Europe/Berlin"));
        assert!(time_zone("Factory").is_err(), "still only names the plot page can show");
        return;
    }
    let tzdir = tempfile::tempdir().unwrap();
    std::fs::create_dir(tzdir.path().join("Europe")).unwrap();
    std::fs::copy("/usr/share/zoneinfo/Europe/Berlin", tzdir.path().join("Europe/Berlin")).unwrap();
    let test = "search::tests::names_the_system_tzdb_lacks_come_from_the_bundled_one";
    testkit::rerun_with_env(test, &[("TZDIR", tzdir.path().as_os_str())]);
}

// Origin: feature — machine zone from TZ, else the system's, 46dc9e0 (PR #1); data real (tzdb)
#[test]
fn the_machine_zone_is_tz_else_the_system_s() {
    const EXPECT: &str = "UMSTIEG_TEST_EXPECT";
    if testkit::in_child() {
        let got = machine_zone().map_or_else(|_| "error".to_owned(), |zone| zone.iana_name().unwrap().to_owned());
        assert_eq!(got, std::env::var(EXPECT).unwrap());
        return;
    }
    let test = "search::tests::the_machine_zone_is_tz_else_the_system_s";
    let run = |tz: Option<&str>, expect: &str| {
        let mut env: Vec<(&str, &std::ffi::OsStr)> = vec![(EXPECT, expect.as_ref())];
        env.extend(tz.map(|tz| ("TZ", tz.as_ref())));
        testkit::rerun_with_env(test, &env);
    };
    run(Some("America/New_York"), "America/New_York");
    run(Some(":Asia/Kolkata"), "Asia/Kolkata");
    run(Some("/usr/share/zoneinfo/Europe/Berlin"), "Europe/Berlin");
    // A POSIX rule has no name to show the plot page's times in.
    run(Some("CET-1CEST"), "error");
    // An empty TZ is UTC, as for the C library.
    run(Some(""), "UTC");
    if let Ok(link) = std::fs::read_link("/etc/localtime") {
        let link = link.to_string_lossy();
        run(None, link.split_once("zoneinfo/").map_or(&*link, |(_, name)| name));
    }
}

// Origin: bug — TZ naming a zone the system tzdb lacks failed every search, 6a605bc (PR #132, Flourish finding 9012); data real (tzdb)
#[test]
fn a_tz_name_the_system_tzdb_lacks_comes_from_the_bundled_one() {
    const EXPECT: &str = "UMSTIEG_TEST_EXPECT";
    if testkit::in_child() {
        assert!(TimeZone::get("Asia/Calcutta").is_err(), "the test's tzdb lacks it");
        let got = machine_zone().map_or_else(|e| format!("{e:#}"), |zone| zone.iana_name().unwrap().to_owned());
        assert_eq!(got, std::env::var(EXPECT).unwrap());
        return;
    }
    // A tzdb with Berlin only, as Debian's and Ubuntu's default tzdata leave
    // out the legacy links ("Asia/Calcutta") that TZ may still name.
    let tmp = tempfile::tempdir().unwrap();
    let tzdir = tmp.path().join("zoneinfo");
    std::fs::create_dir_all(tzdir.join("Europe")).unwrap();
    std::fs::copy("/usr/share/zoneinfo/Europe/Berlin", tzdir.join("Europe/Berlin")).unwrap();
    let path = tzdir.join("Asia/Calcutta");
    let test = "search::tests::a_tz_name_the_system_tzdb_lacks_comes_from_the_bundled_one";
    for tz in ["Asia/Calcutta", ":Asia/Calcutta", path.to_str().unwrap()] {
        let env = [("TZDIR", tzdir.as_os_str()), ("TZ", tz.as_ref()), (EXPECT, "Asia/Calcutta".as_ref())];
        testkit::rerun_with_env(test, &env);
    }
}

// Origin: bug — /etc/localtime link to a zone the system tzdb lacks failed every search, 6a605bc (PR #132, Flourish finding 9012); data real (tzdb)
#[test]
fn a_localtime_link_to_a_name_the_system_tzdb_lacks_comes_from_the_bundled_one() {
    const EXPECT: &str = "UMSTIEG_TEST_EXPECT";
    const LOCALTIME: &str = "UMSTIEG_TEST_LOCALTIME";
    if testkit::in_child() {
        let localtime = std::path::PathBuf::from(std::env::var_os(LOCALTIME).unwrap());
        let got = bundled_zone(&localtime).and_then(|zone| zone.iana_name().map(str::to_owned));
        assert_eq!(got, Some(std::env::var(EXPECT).unwrap()));
        return;
    }
    // /etc/localtime linked to a legacy name ("Asia/Calcutta") that Debian's
    // and Ubuntu's default tzdata leave out: the link dangles.
    let tmp = tempfile::tempdir().unwrap();
    let localtime = tmp.path().join("localtime");
    std::os::unix::fs::symlink(tmp.path().join("zoneinfo/Asia/Calcutta"), &localtime).unwrap();
    let test = "search::tests::a_localtime_link_to_a_name_the_system_tzdb_lacks_comes_from_the_bundled_one";
    let with = |tz: Option<&str>, expect: &str| {
        let mut env: Vec<(&str, &std::ffi::OsStr)> =
            vec![(LOCALTIME, localtime.as_os_str()), (EXPECT, expect.as_ref())];
        env.extend(tz.map(|tz| ("TZ", tz.as_ref())));
        testkit::rerun_with_env(test, &env);
    };
    with(None, "Asia/Calcutta");
    // TZ, if set, comes first, as for jiff.
    with(Some("Europe/Kiev"), "Europe/Kiev");
}

// Origin: bug — /etc/localtime a copy, not a link, left the zone unnamed, 43aa454 (PR #134, Flourish finding 9043); data real (tzdb, testdata/localtime)
#[test]
fn with_tz_unset_etc_timezone_names_the_zone_of_the_localtime_copy() {
    const EXPECT: &str = "UMSTIEG_TEST_EXPECT";
    const DIR: &str = "UMSTIEG_TEST_DIR";
    if testkit::in_child() {
        let dir = std::path::PathBuf::from(std::env::var_os(DIR).unwrap());
        // A walk of the transitions that never ends fails rather than hangs.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(etc_timezone_zone(&dir.join("timezone"), &dir.join("localtime"))));
        let got = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("etc_timezone_zone hangs");
        let got = got.map_or_else(|| "none".to_owned(), |zone| zone.iana_name().unwrap().to_owned());
        assert_eq!(got, std::env::var(EXPECT).unwrap());
        return;
    }
    // A container bind-mounting the host's /etc/localtime sees a regular
    // file, which jiff reads without a name; Debian's /etc/timezone has it.
    let tmp = tempfile::tempdir().unwrap();
    std::fs::copy("/usr/share/zoneinfo/Europe/Stockholm", tmp.path().join("localtime")).unwrap();
    let etc_timezone = tmp.path().join("timezone");
    let test = "search::tests::with_tz_unset_etc_timezone_names_the_zone_of_the_localtime_copy";
    let with = |content: Option<&str>, tz: Option<&str>, expect: &str| {
        match content {
            Some(content) => std::fs::write(&etc_timezone, content).unwrap(),
            None => drop(std::fs::remove_file(&etc_timezone)),
        }
        let mut env: Vec<(&str, &std::ffi::OsStr)> = vec![(DIR, tmp.path().as_os_str()), (EXPECT, expect.as_ref())];
        env.extend(tz.map(|tz| ("TZ", tz.as_ref())));
        testkit::rerun_with_env(test, &env);
    };
    with(Some("Europe/Stockholm\n"), None, "Europe/Stockholm");
    // A stale name (a Debian image's "Etc/UTC" under the host's localtime),
    // or one of another zone, is not taken: its times would all be wrong.
    with(Some("Etc/UTC\n"), None, "none");
    with(Some("UTC\n"), None, "none");
    with(Some("Europe/London\n"), None, "none");
    // TZ, if set, is what jiff read: /etc/timezone does not rename it.
    with(Some("Europe/Stockholm\n"), Some("/tmp/copy-of-a-zone"), "none");
    // Only a name the plot page can show, as for --time-zone.
    with(Some("Factory\n"), None, "none");
    with(None, None, "none");
    // A UTC copy, as Alpine's `cp /usr/share/zoneinfo/UTC /etc/localtime`
    // leaves it: jiff's "UTC" is its built-in zone rather than the tzdb's.
    std::fs::copy("/usr/share/zoneinfo/UTC", tmp.path().join("localtime")).unwrap();
    with(Some("UTC\n"), None, "UTC");
    with(Some("Etc/UTC\n"), None, "Etc/UTC");
    with(Some("Europe/Stockholm\n"), None, "none");
    // GMT has UTC's offset, not its abbreviation: times would show as "GMT".
    with(Some("GMT\n"), None, "none");
    // Paris and Berlin agree in 1970 and differ from 1976, when Paris started
    // summer time four years before Berlin.
    std::fs::copy("/usr/share/zoneinfo/Europe/Paris", tmp.path().join("localtime")).unwrap();
    with(Some("Europe/Berlin\n"), None, "none");
    with(Some("Europe/Paris\n"), None, "Europe/Paris");
    // A TZif copy without rules for after its last transition (a version 1
    // file, or an empty footer): jiff repeats that transition forever, before
    // 1970 (Kolkata's in 1945) or after it (Shanghai's in 1991).
    let without_footer = |zone: &str| {
        let tzif = std::fs::read(format!("/usr/share/zoneinfo/{zone}")).unwrap();
        let footer = tzif[..tzif.len() - 1].iter().rposition(|&b| b == b'\n').unwrap();
        std::fs::write(tmp.path().join("localtime"), [&tzif[..=footer], b"\n"].concat()).unwrap();
    };
    without_footer("Asia/Kolkata");
    with(Some("Asia/Kolkata\n"), None, "Asia/Kolkata");
    with(Some("Asia/Tokyo\n"), None, "none");
    without_footer("Asia/Shanghai");
    with(Some("Asia/Shanghai\n"), None, "Asia/Shanghai");
    // Debian's and Ubuntu's files keep a zone's own history before 1970
    // (backzone) where other tzdbs, the bundled one too, share another's:
    // a Berlin whose history before 1970 differs (zic of the .zi beside it).
    std::fs::copy("testdata/localtime/berlin-other-before-1970", tmp.path().join("localtime")).unwrap();
    with(Some("Europe/Berlin\n"), None, "Europe/Berlin");
    with(Some("Europe/London\n"), None, "none");
    // A name the system's tzdb lacks (Debian's tzdata-legacy, or no tzdata
    // at all) comes from the bundled copy, encoded otherwise than the system
    // file the host's localtime is a copy of: the rules match, not the bytes.
    let tzdir = tmp.path().join("zoneinfo");
    std::fs::create_dir_all(tzdir.join("Europe")).unwrap();
    std::fs::copy("/usr/share/zoneinfo/Europe/Berlin", tzdir.join("Europe/Berlin")).unwrap();
    std::fs::copy("/usr/share/zoneinfo/Asia/Kolkata", tmp.path().join("localtime")).unwrap();
    for (name, expect) in [("Asia/Calcutta", "Asia/Calcutta"), ("Asia/Tokyo", "none"), ("Europe/Berlin", "none")] {
        std::fs::write(&etc_timezone, format!("{name}\n")).unwrap();
        let env = [("TZDIR", tzdir.as_os_str()), (DIR, tmp.path().as_os_str()), (EXPECT, expect.as_ref())];
        testkit::rerun_with_env(test, &env);
    }
    // No /etc/localtime at all (an image without one that gets only
    // /etc/timezone): no rules to check the name against, so it is taken, as
    // iana-time-zone took it before the move to jiff.
    std::fs::remove_file(tmp.path().join("localtime")).unwrap();
    with(Some("Europe/Stockholm\n"), None, "Europe/Stockholm");
    with(Some("Factory\n"), None, "none");
    with(Some("Europe/Stockholm\n"), Some("Europe/Berlin"), "none");
    with(None, None, "none");
    // A dangling link is a localtime whose rules can't be read, not a
    // missing one: the name is not taken.
    std::os::unix::fs::symlink(tmp.path().join("nowhere"), tmp.path().join("localtime")).unwrap();
    with(Some("Europe/Stockholm\n"), None, "none");
}

/// What the search of `tt` comes to, leaving at 08:00 or later, up to an hour
/// after the earliest arrival, changes taking no time at all.
fn report(tt: crate::timetable::Timetable) -> Outcome {
    report_with(tt, At::Departure(at("08:00")), None)
}

/// [`report`] for the time `at`, the planner's first answer leaving and arriving then.
fn report_with(tt: crate::timetable::Timetable, at: At, planner_first: Option<(Timestamp, Timestamp)>) -> Outcome {
    let built = crate::timetable::Build {
        timetable: tt,
        discovered: Vec::new(),
        warnings: Vec::new(),
        boarded_by: std::collections::BTreeSet::new(),
        stood_in: std::collections::BTreeSet::new(),
    };
    report_built(built, at, planner_first)
}

/// [`report_with`] for the build `built`.
fn report_built(built: crate::timetable::Build, at: At, planner_first: Option<(Timestamp, Timestamp)>) -> Outcome {
    let args = search_args(&["A", "C"]);
    let limits = Limits { at, extra: SignedDuration::from_hours(1), missed_by: SignedDuration::from_mins(5) };
    let net = Network::new(&built.timetable).unwrap();
    let (found, network) = match reach::connections(&net, &limits).unwrap() {
        Some(found) => (
            Some((found.pivot, found.time_box)),
            super::drawn(&net, found.pieces, limits.missed_by, limits.extra).unwrap(),
        ),
        None => (None, crate::usable::Usable::default()),
    };
    let report = Report {
        args,
        built,
        found,
        network,
        limits,
        hubs: Vec::new(),
        planner_first,
        requests: "0 Transitous requests".to_owned(),
        with_db: false,
        credits: Vec::new(),
        zone: TimeZone::UTC,
        plot: PlotPage { back: None, sketch: crate::sketch::Sketch::default() },
    };
    let (stages, _) = tokio::sync::mpsc::unbounded_channel();
    report.write(&stages).unwrap()
}

/// The plot's subtitle: when it departs and what was found.
fn subtitle(outcome: Outcome) -> String {
    let Outcome::Plot(plot) = outcome else { panic!("no plot") };
    testkit::embedded_json(&plot, "data")["subtitle"].as_str().unwrap().to_owned()
}

/// The report of no connection found.
fn no_connection(outcome: Outcome) -> String {
    let Outcome::NoConnection { report } = outcome else { panic!("a plot") };
    report
}

/// The rides the plot draws, as their tooltips' first line ("RE 1 · 08:00 UTC A → 08:20 UTC Y"), sorted.
fn drawn_rides(outcome: &Outcome) -> Vec<String> {
    let Outcome::Plot(plot) = outcome else { panic!("no plot") };
    let data = testkit::embedded_json(plot, "data");
    let mut rides: Vec<String> = data["network"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| &data["pieces"][usize::try_from(i.as_u64().unwrap()).unwrap()])
        .filter(|p| p["kind"] == "ride")
        .map(|p| p["info"].as_str().unwrap().to_owned())
        .collect();
    rides.sort();
    rides
}

/// The earliest arrival rides through X, where RE 1's stop is cancelled,
/// and comes back there for RE 3: a station passed without stopping isn't
/// one visited, so it counts, and the box ends an hour after it. IC 4, the
/// earliest arrival never passing a station twice, is later than that and
/// isn't drawn.
// Origin: feature — time box built on the earliest arrival, 027e6bb (PR #148); data invented
#[test]
fn the_earliest_arrival_may_come_back_to_a_stop_it_passed_cancelled() {
    let mut b = Builder::new();
    let re1 = b.trip("RE 1", &[("A", "", "08:00"), ("X", "08:10", "08:11"), ("Y", "08:20", "")]);
    b.cancel(re1, "X");
    b.trip("RB 2", &[("Y", "", "08:25"), ("X", "08:35", "")]);
    b.trip("RE 3", &[("X", "", "08:40"), ("C", "09:00", "")]);
    b.trip("IC 4", &[("A", "", "08:00"), ("C", "10:30", "")]);
    let outcome = report(b.build("A", "C"));
    assert_eq!(
        drawn_rides(&outcome),
        ["RB 2 · 08:25 UTC Y → 08:35 UTC X", "RE 1 · 08:00 UTC A → 08:20 UTC Y", "RE 3 · 08:40 UTC X → 09:00 UTC C",]
    );
    let summary = subtitle(outcome);
    assert!(summary.ends_with(" · earliest arrival 09:00 UTC · up to 1h00 later"), "{summary}");
}

/// The subtitle names the time given, what the box is built on and the
/// tolerance: the box itself the page finds its connections in. The earliest
/// arrival and the latest departure miss no change where one such connection
/// exists (RE 3, not RE 2 missed by a minute).
// Origin: feature — subtitle names time, box basis and tolerance, 027e6bb (PR #148); data invented
#[test]
fn the_subtitle_names_the_time_what_the_box_is_built_on_and_the_tolerance() {
    let tt = || {
        let mut b = Builder::new();
        b.trip("RE 1", &[("A", "", "08:00"), ("B", "09:00+1", "")]);
        b.trip("RE 2", &[("B", "", "09:00"), ("C", "10:00", "")]);
        b.trip("RE 3", &[("B", "", "09:30"), ("C", "10:10", "")]);
        b.build("A", "C")
    };
    assert_eq!(
        subtitle(report(tt())),
        "departing after Sat 24 Oct 2026, 08:00 UTC · earliest arrival 10:10 UTC · up to 1h00 later"
    );
    assert_eq!(
        subtitle(report_with(tt(), At::Arrival(at("11:00")), None)),
        "arriving by Sat 24 Oct 2026, 11:00 UTC · latest departure 08:00 UTC · up to 1h00 earlier"
    );
}

// Origin: feature — no-connection report says when the planner's first leaves, 7e041db (no PR); data invented
#[test]
fn without_a_connection_the_report_says_when_the_planners_first_leaves() {
    // The bus arrives after the time given: nothing gets there by then.
    let tt = || {
        let mut b = Builder::new();
        b.trip("Bus 670", &[("A", "", "18:26"), ("C", "19:09", "")]);
        b.build("A", "C")
    };
    let by = At::Arrival(at("12:00"));
    let plain = no_connection(report_with(tt(), by, None));
    assert!(plain.starts_with("A → C, arriving by Sat 24 Oct 2026, 12:00 UTC\n"), "{plain}");
    assert!(plain.contains("No connection found."), "{plain}");
    let told = no_connection(report_with(tt(), by, Some((at("18:26"), at("19:09")))));
    let added: Vec<&str> = told.lines().filter(|l| !plain.lines().any(|p| p == *l)).collect();
    assert!(matches!(added[..], [line] if line.contains("18:26") && line.contains("19:09")), "{told}");
}

// Origin: review — hunter on PR #188: the report said Trafikverket announces trains only about two weeks ahead, "in Sweden, Transitous's departures", also where Trafikverket's boards failed within that time, and of all of Sweden where only some stations' boards were past it; data invented: a timetable without a connection, built once with Trafikverket's boards failed and once with them unpublished, Transitous's departures standing in both times. Point: the horizon is said only where Trafikverket hadn't published a board, and of those stations.
#[test]
fn the_report_says_trafikverkets_horizon_only_where_it_had_not_published_a_board() {
    let built = |stood_in: &[(&'static str, &'static str)]| {
        let mut b = Builder::new();
        b.trip("Bus 670", &[("A", "", "18:26"), ("C", "19:09", "")]);
        crate::timetable::Build {
            timetable: b.build("A", "C"),
            discovered: Vec::new(),
            warnings: Vec::new(),
            boarded_by: std::collections::BTreeSet::from([crate::departures::SOURCE]),
            stood_in: stood_in.iter().copied().collect(),
        }
    };
    let by = At::Arrival(at("12:00"));
    let failed = no_connection(report_built(built(&[]), by, None));
    assert!(!failed.contains("two weeks ahead"), "{failed}");
    let unpublished = [(crate::trafikverket::SOURCE, crate::departures::SOURCE)];
    let past = no_connection(report_built(built(&unpublished), by, None));
    let note = "Trafikverket announces trains about two weeks ahead: past that, Swedish stations' trains are Transitous's departures";
    assert!(past.lines().any(|l| l == note), "{past}");
}

// Origin: feature — progress at least every few seconds, 15283f3 (no PR); data invented
#[tokio::test(start_paused = true)]
async fn slow_work_reports_progress_while_it_runs() {
    let said = std::sync::Mutex::new(Vec::new());
    let events = |e: Event<'_>| {
        if let Event::Progress(p) = e {
            said.lock().unwrap().push(p.to_owned());
        }
    };
    let asked = std::sync::atomic::AtomicUsize::new(0);
    let status = || format!("{} asked", asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
    // Every 10 ms in tests: 55 ms of work tell five times, then the result.
    let done = super::ticking(tokio::time::sleep(std::time::Duration::from_millis(55)), &events, status).await;
    assert_eq!(done, ());
    assert_eq!(*said.lock().unwrap(), ["0 asked", "1 asked", "2 asked", "3 asked", "4 asked"]);
    // Work done at once says nothing.
    assert_eq!(super::ticking(async { 7 }, &events, || panic!("asked")).await, 7);
}

// Origin: feature — progress counts requests per service, 15283f3 (no PR); data invented
#[test]
fn progress_counts_the_requests_per_service_asked() {
    let motis = Motis::new("http://unused.test", "t").unwrap();
    let efa = crate::efa::Efa::new("http://unused.test", "t").unwrap();
    let credentials = crate::db::Credentials { client_id: "id".to_owned(), api_key: "key".to_owned() };
    let db = crate::db::Db::new("http://unused.test", credentials, "t").unwrap();
    let tv = crate::trafikverket::Trafikverket::new("http://unused.test", "key", "t").unwrap();
    let sj = crate::sj::Sj::new("http://unused.test", "t").unwrap();
    let none = super::Feeds { efa: None, db: None, tv: None, sj: None, rejseplanen: None };
    assert_eq!(none.so_far(&motis), "0 requests to Transitous");
    assert_eq!(none.summary(&motis), "0 Transitous requests");
    let all = super::Feeds { efa: Some(efa), db: Some(db), tv: Some(tv), sj: Some(sj), rejseplanen: None };
    assert_eq!(all.so_far(&motis), "0 requests to Transitous, 0 to EFA, 0 to DB, 0 to Trafikverket, 0 to SJ");
    assert_eq!(
        all.summary(&motis),
        "0 Transitous requests, 0 EFA requests, 0 DB requests, 0 Trafikverket requests, 0 SJ requests"
    );
}

// Origin: recorded — Göteborg C/Karlshamn departures, SJ, 2026-10-30 (testdata/sj/departures.json); added with SJ source 776d177
#[tokio::test]
async fn sj_adds_rough_routes_only_through_sweden_and_its_failures_are_warnings() {
    use axum::routing::{get, post};

    let answer = include_str!("../testdata/sj/departures.json");
    let router = axum::Router::new()
        .route("/search", post(|| async { r#"{"departureSearchId":"x"}"# }))
        .route("/departures/search/{id}", get(move || async move { answer }));
    let working = testkit::serve(router).await;
    let refusing =
        testkit::serve(axum::Router::new().fallback(|| async { (axum::http::StatusCode::FORBIDDEN, "no") })).await;
    let motis = Motis::new("http://unused.test", "t").unwrap();
    let sj = |url: &str| crate::sj::Sj::new(url, "t").unwrap();
    let stop = |id: &str| crate::plan::Stop { id: id.to_owned(), name: id.to_owned(), position: None };
    let query = |from: &str, to: &str| crate::rough::Query {
        origin: stop(from),
        destination: stop(to),
        time: "2026-10-30T06:00:00+01:00".parse().unwrap(),
        span: SignedDuration::from_hours(2),
        auto_hubs: 0,
    };
    let empty = || crate::rough::Rough {
        itineraries: Vec::new(),
        first: None,
        hubs: Vec::new(),
        warnings: Vec::new(),
        credits: Vec::new(),
    };
    let sweden = query("se-Trafiklab_740000002", "se-Trafiklab_740000073");
    // What the plot credits (`Report::write` adds them to the ⓘ as they are).
    let more = async |sj: Option<&crate::sj::Sj>, query: &crate::rough::Query, rough: &mut crate::rough::Rough| {
        let through = sj.map(|sj| crate::sj::Through::new(sj, None));
        let planners = crate::plan::Planners::new(&motis).then(through.as_ref());
        super::more(&planners, query, rough, &|_: Event<'_>| {}, String::new).await;
        rough.credits.clone()
    };
    let none: [&str; 0] = [];

    let mut rough = empty();
    assert_eq!(more(Some(&sj(&working)), &sweden, &mut rough).await, ["SJ's connection search (sj.se)."]);
    assert_eq!((rough.itineraries.len(), rough.warnings.len()), (2, 0));

    let germany = sj(&working);
    let mut rough = empty();
    assert_eq!(more(Some(&germany), &query("de-DELFI_a", "de-DELFI_b"), &mut rough).await, none);
    assert_eq!((rough.itineraries.len(), germany.request_count()), (0, 0), "not asked");

    // Another search: the one above is cached.
    let mut rough = empty();
    let elsewhere = query("se-Trafiklab_740000002", "se-Trafiklab_740000077");
    assert_eq!(more(Some(&sj(&refusing)), &elsewhere, &mut rough).await, none);
    assert!(rough.itineraries.is_empty());
    assert!(rough.warnings.len() == 1 && rough.warnings[0].starts_with("SJ: "), "{:?}", rough.warnings);

    // Transitous alone credits nothing more.
    assert_eq!(more(None, &sweden, &mut empty()).await, none);
}

/// A change at a stop filled in from Transitous counts like any other: FLX 1,
/// known from DB boards at A and C only, gets its stop at B (09:00), and
/// changing there to RB 3 (09:10) is drawn, as the page offers it: the network
/// is found on the completed timetable.
// Origin: bug — change at a stop filled in from Transitous after the search not drawn, 30421c0 (PR #144); data invented
#[tokio::test]
async fn changes_at_stops_filled_in_after_the_search_count() {
    let mut b = Builder::new();
    let flx = b.trip("FLX 1", &[("A", "", "08:00"), ("C", "10:00", "")]);
    let re2 = b.trip("RE 2", &[("A", "", "08:00"), ("B", "09:05", "")]);
    let rb3 = b.trip("RB 3", &[("B", "", "09:10"), ("C", "09:30", "")]);
    let mut tt = b.build("A", "C");
    for known in [re2, rb3] {
        tt.trips[known.0].from_planner = true;
    }
    let built = crate::timetable::Build {
        timetable: tt,
        discovered: Vec::new(),
        warnings: Vec::new(),
        boarded_by: std::collections::BTreeSet::new(),
        stood_in: std::collections::BTreeSet::new(),
    };
    let limits = Limits {
        at: At::Departure(at("08:00")),
        extra: SignedDuration::from_hours(1),
        missed_by: SignedDuration::from_mins(5),
    };
    let asked = std::sync::Mutex::new(Vec::new());
    let complete = async |tt: &mut crate::timetable::Timetable, wanted: &[TripIdx]| {
        asked.lock().unwrap().extend_from_slice(wanted);
        let station = crate::timetable::StationIdx(tt.stations.iter().position(|s| s.name == "B").unwrap());
        let stop = crate::timetable::Call {
            starts: None,
            station,
            arrival: testkit::time("09:00"),
            departure: testkit::time("09:01"),
            cancelled: false,
            from_board: false,
            several_stops: false,
            stop: None,
            access: crate::timetable::Access::UNKNOWN,
        };
        tt.trips[flx.0].calls.insert(1, stop);
    };
    let (built, _, found) = super::searched(built, limits, &|_| {}, complete).await.unwrap();
    assert_eq!(*asked.lock().unwrap(), [flx]);
    let drawn = testkit::drawn(&built.timetable, &found.network);
    assert!(drawn.contains(&"wait B 09:00-09:10".to_owned()), "{drawn:?}");
}

/// The network drawn holds the connections and their changes' fallbacks.
// Origin: feature — drawn network holds the changes' fallbacks, 71076a5 (no PR); data invented
#[test]
fn the_drawn_network_holds_the_fallbacks_too() {
    let mut b = Builder::new();
    let re1 = b.trip("RE 1", &[("A", "", "08:00"), ("B", "08:50", "")]);
    let re2 = b.trip("RE 2", &[("B", "", "09:00"), ("C", "09:30", "")]);
    let re3 = b.trip("RE 3", &[("B", "", "09:30"), ("C", "10:30", "")]);
    let tt = b.build("A", "C");
    let net = Network::new(&tt).unwrap();
    let mut pieces = Pieces::default();
    pieces.stretches.extend([(re1, CallIdx(0)), (re2, CallIdx(0))]);
    let drawn = super::drawn(&net, pieces, SignedDuration::from_mins(5), SignedDuration::from_hours(1)).unwrap();
    assert_eq!(drawn.rides.iter().map(|r| r.trip).collect::<Vec<TripIdx>>(), [re1, re2, re3]);
}

// Origin: review finding (hunter on #170): fallbacks were searched for the
// changes inside a dead end, so what they use beyond it stayed drawn once the
// dead end went (a wait fed by a train no longer drawn, a train no change the
// page offers needs); data invented, the reviewer's network after Göteborg C
// → Hamburg Hbf (8 Dec 2026): out to Alingsås from Herrljunga and back.
// The point: a dead end's changes get no fallbacks drawn.
#[test]
fn the_changes_in_a_dead_end_get_no_fallbacks() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("Göteborg C", "", "08:00"), ("Herrljunga", "08:40", "")]);
    b.trip("ICE 2", &[("Herrljunga", "", "09:30"), ("Hamburg", "14:00", "")]);
    b.trip("VT 3", &[("Herrljunga", "", "08:45"), ("Alingsås", "09:00", "")]);
    b.trip("VT 4", &[("Alingsås", "", "09:05"), ("Herrljunga", "09:20", "")]);
    b.trip("VT 5", &[("Alingsås", "", "11:25"), ("Herrljunga", "11:40", "")]);
    for (label, leaves, arrives) in [
        ("ICE 11", "10:00", "14:30"),
        ("ICE 12", "11:30", "16:00"),
        ("ICE 13", "12:30", "17:00"),
        ("ICE 14", "13:30", "18:00"),
    ] {
        b.trip(label, &[("Herrljunga", "", leaves), ("Hamburg", arrives, "")]);
    }
    let tt = b.build("Göteborg C", "Hamburg");
    let limits = Limits {
        at: At::Departure(at("08:00")),
        extra: SignedDuration::from_hours(1),
        missed_by: SignedDuration::from_mins(5),
    };
    let net = Network::new(&tt).unwrap();
    let found = reach::connections(&net, &limits).unwrap().unwrap();
    let drawn = testkit::drawn(&tt, &super::drawn(&net, found.pieces, limits.missed_by, limits.extra).unwrap());
    assert!(!drawn.iter().any(|d| d.starts_with("ICE 14") || d.starts_with("wait Herrljunga 11:40")), "{drawn:?}");
}

// Origin: review finding (hunter on #170): the drawing was pruned on the
// connections and their fallbacks together, where a fallback riding back
// through a dead end (VT 6 Herrljunga → Alingsås → Göteborg C) joined it to
// the way on, so the dead end's own trains and wait were drawn again while
// its change had no fallbacks drawn: the page, for the missed VT 5, found
// only VT 6 → RE 7 instead of Bus 8 → RE 9. Data invented, the reviewer's
// network after Göteborg C → Hamburg Hbf (8 Dec 2026).
// The point: the connections' dead end stays out.
#[test]
fn a_fallback_through_a_dead_end_does_not_bring_it_back() {
    let mut b = Builder::new();
    b.trip("RE 1", &[("Göteborg C", "", "08:00"), ("Herrljunga", "08:40", "")]);
    b.trip("ICE 2", &[("Herrljunga", "", "09:30"), ("Hamburg", "14:00", "")]);
    b.trip("ICE 11", &[("Herrljunga", "", "10:00"), ("Hamburg", "14:30", "")]);
    b.trip("VT 3", &[("Herrljunga", "", "08:45"), ("Alingsås", "09:00", "")]);
    b.trip("VT 4", &[("Alingsås", "", "09:05"), ("Herrljunga", "09:20", "")]);
    b.trip("VT 5", &[("Alingsås", "", "09:30"), ("Herrljunga", "09:45", "")]);
    b.trip("VT 6", &[("Herrljunga", "", "09:35"), ("Alingsås", "09:50", "09:51"), ("Göteborg C", "10:20", "")]);
    b.trip("RE 7", &[("Göteborg C", "", "10:40"), ("Hamburg", "15:20", "")]);
    b.trip("Bus 8", &[("Alingsås", "", "09:40"), ("Göteborg C", "09:58", "")]);
    b.trip("RE 9", &[("Göteborg C", "", "10:05"), ("Hamburg", "15:10", "")]);
    let tt = b.build("Göteborg C", "Hamburg");
    let limits = Limits {
        at: At::Departure(at("08:00")),
        extra: SignedDuration::from_hours(1),
        missed_by: SignedDuration::from_mins(5),
    };
    let net = Network::new(&tt).unwrap();
    let found = reach::connections(&net, &limits).unwrap().unwrap();
    let drawn = testkit::drawn(&tt, &super::drawn(&net, found.pieces, limits.missed_by, limits.extra).unwrap());
    assert!(
        !drawn.iter().any(|d| d.starts_with("VT 3") || d.starts_with("VT 5") || d.starts_with("wait Alingsås")),
        "{drawn:?}"
    );
}

// Origin: bug — hunter's review of PR #220: RB93 5614, in the plan only as
// Koleje Dolnośląskie's, had no name for bahn.de. Recorded: the departures at
// Forst (Lausitz), 12 Jan 2027. Invented: their day, and the failing answer.
#[tokio::test]
async fn a_german_train_listed_as_a_neighbours_gets_its_name_from_the_departures() {
    let answer = include_str!("../testdata/motis/stoptimes_forst_rb93.json").replace("2027-01-12", "2026-10-24");
    for (answer, expected) in [(Some(answer), Some("             5614")), (None, None)] {
        let router =
            axum::Router::new().fallback(async move || answer.clone().ok_or(axum::http::StatusCode::NOT_FOUND));
        let motis = Motis::new(&testkit::serve(router).await, "umstieg-test").unwrap();
        let mut b = Builder::new();
        let t = b.trip("D14 5614", &[("Forst", "", "07:33"), ("Cottbus", "07:51", "")]);
        b.trips[t.0].numbers = vec![5614];
        b.trips[t.0].class = Some(ProductClass::Regional);
        b.trips[t.0].operators = vec![("Koleje Dolnośląskie".to_owned(), "D14 5614".to_owned())];
        b.stations[0].position = Some((51.738_884, 14.637_148));
        b.stations[0].dhid_eva = Some("8010111");
        b.stations[1].dhid_eva = Some("8010073");
        let mut tt = b.build("Forst", "Cottbus");
        who_runs(&motis, &mut tt, std::iter::once(t)).await.unwrap();
        let train = bahn::out(&tt, [t]).unwrap().trains.into_iter().next().flatten().unwrap();
        assert_eq!(train.name.as_deref(), expected);
    }
}
