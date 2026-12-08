use super::pruned;
use crate::testkit::{Builder, at};
use crate::timetable::{Access, CallIdx, FootpathIdx, StationIdx, Timetable, TripIdx};
use crate::usable::{RideRun, Usable, Wait, Walk};

// The recorded plots (testdata/web) have no dead end, so these networks are
// invented, after the one seen live on Göteborg C → Hamburg Hbf (8 Dec 2026):
// out from a station on the way to Alingsås and back, nothing else there.

/// A train ridden from its first call to its last.
fn whole(tt: &Timetable, trip: TripIdx) -> RideRun {
    RideRun { trip, from: CallIdx(0), to: CallIdx(tt.trips[trip.0].calls.len().saturating_sub(1)) }
}

fn wait(tt: &Timetable, name: &str, from: &str, to: &str) -> Wait {
    let station = StationIdx(tt.stations.iter().position(|s| s.name == name).unwrap());
    Wait { station, from: at(from), to: at(to) }
}

/// Göteborg C → Herrljunga → Hamburg, with Västtågen out to Alingsås from
/// Herrljunga and back: the trip out and back, the wait at Alingsås.
fn out_and_back(b: &mut Builder) -> [TripIdx; 4] {
    [
        b.trip("RE 1", &[("Göteborg C", "", "08:00"), ("Herrljunga", "08:40", "")]),
        b.trip("ICE 2", &[("Herrljunga", "", "09:30"), ("Hamburg", "14:00", "")]),
        b.trip("VT 3", &[("Herrljunga", "", "08:45"), ("Alingsås", "09:00", "")]),
        b.trip("VT 4", &[("Alingsås", "", "09:05"), ("Herrljunga", "09:20", "")]),
    ]
}

// Origin: feature — dead ends taken out of the drawing; data invented (see above).
// The point: what only leads out and back to Herrljunga goes, the way on stays.
#[test]
fn a_dead_end_goes() {
    let mut b = Builder::new();
    let [re, ice, out, back] = out_and_back(&mut b);
    let tt = b.build("Göteborg C", "Hamburg");
    let network = Usable {
        rides: vec![whole(&tt, re), whole(&tt, ice), whole(&tt, out), whole(&tt, back)],
        waits: vec![wait(&tt, "Herrljunga", "08:40", "09:30"), wait(&tt, "Alingsås", "09:00", "09:05")],
        walks: Vec::new(),
    };
    let left = pruned(&tt, network).unwrap();
    assert_eq!(left.rides, [whole(&tt, re), whole(&tt, ice)]);
    assert_eq!(left.waits, [wait(&tt, "Herrljunga", "08:40", "09:30")]);
}

// Origin: feature — dead ends taken out of the drawing; data invented (see above).
// The point: a second way to the destination is no dead end, though it is a detour.
#[test]
fn another_way_on_stays() {
    let mut b = Builder::new();
    let [re, ice, ..] = out_and_back(&mut b);
    let via = b.trip("VT 5", &[("Herrljunga", "", "08:45"), ("Alingsås", "09:00", "")]);
    let on = b.trip("IC 6", &[("Alingsås", "", "09:10"), ("Hamburg", "15:00", "")]);
    let tt = b.build("Göteborg C", "Hamburg");
    let rides = vec![whole(&tt, re), whole(&tt, ice), whole(&tt, via), whole(&tt, on)];
    let network = Usable { rides: rides.clone(), waits: Vec::new(), walks: Vec::new() };
    assert_eq!(pruned(&tt, network).unwrap().rides, rides);
}

// Origin: feature — dead ends taken out of the drawing; data invented (see above).
// The point: a train running on into the dead end is drawn as far as the
// station it hangs off, one coming out of it from there on.
#[test]
fn trains_through_are_cut_where_the_dead_end_starts() {
    let mut b = Builder::new();
    let into =
        b.trip("RE 7", &[("Göteborg C", "", "08:00"), ("Herrljunga", "08:40", "08:42"), ("Alingsås", "09:00", "")]);
    let outof =
        b.trip("IC 8", &[("Alingsås", "", "09:05"), ("Herrljunga", "09:20", "09:22"), ("Hamburg", "14:00", "")]);
    let tt = b.build("Göteborg C", "Hamburg");
    let network = Usable { rides: vec![whole(&tt, into), whole(&tt, outof)], waits: Vec::new(), walks: Vec::new() };
    assert_eq!(
        pruned(&tt, network).unwrap().rides,
        [
            RideRun { trip: into, from: CallIdx(0), to: CallIdx(1) },
            RideRun { trip: outof, from: CallIdx(1), to: CallIdx(2) },
        ]
    );
}

// Origin: feature — dead ends taken out of the drawing; data invented (see above).
// The point: where the train in may not be left at Herrljunga, waiting there
// instead is no way, so the dead end stays.
#[test]
fn a_dead_end_stays_where_the_train_in_may_not_be_left() {
    let mut b = Builder::new();
    let into =
        b.trip("RE 7", &[("Göteborg C", "", "08:00"), ("Herrljunga", "08:40", "08:42"), ("Alingsås", "09:00", "")]);
    let back = b.trip("VT 4", &[("Alingsås", "", "09:05"), ("Herrljunga", "09:20", "")]);
    let ice = b.trip("ICE 2", &[("Herrljunga", "", "09:30"), ("Hamburg", "14:00", "")]);
    b.access(into, "Herrljunga", Access { board: None, alight: Some(false) });
    let tt = b.build("Göteborg C", "Hamburg");
    let rides = vec![whole(&tt, into), whole(&tt, back), whole(&tt, ice)];
    let network = Usable { rides: rides.clone(), waits: Vec::new(), walks: Vec::new() };
    assert_eq!(pruned(&tt, network).unwrap().rides, rides);
}

// Origin: feature — dead ends taken out of the drawing; data invented (see above).
// The point: without a way from origin to destination there is nothing to
// tell dead ends by, and nothing goes.
#[test]
fn nothing_goes_where_origin_and_destination_are_not_joined() {
    let mut b = Builder::new();
    let re = b.trip("RE 1", &[("Göteborg C", "", "08:00"), ("Herrljunga", "08:40", "")]);
    let out = b.trip("VT 3", &[("Herrljunga", "", "08:45"), ("Alingsås", "09:00", "")]);
    let ice = b.trip("ICE 2", &[("Lübeck", "", "09:30"), ("Hamburg", "14:00", "")]);
    let tt = b.build("Göteborg C", "Hamburg");
    let rides = vec![whole(&tt, re), whole(&tt, out), whole(&tt, ice)];
    let network = Usable { rides: rides.clone(), waits: Vec::new(), walks: Vec::new() };
    assert_eq!(pruned(&tt, network).unwrap().rides, rides);
}

// Origin: review finding (hunter on #170): a rule dropping what reaches the
// destination only through the origin also dropped ways back to the origin
// with a stop between; data invented, after Göteborg C → Bad Dürkheim (live,
// 21 Dec 2026), where Snälltåget 30 runs from Mölndal, passing Göteborg C, to
// Gamlestaden and Trollhättan, and Vy Snabbtåg 383 from there straight back.
// The point: what is left only towards the origin but entered from the way on
// stays (a fallback may go back to start again), however long the way back.
#[test]
fn ways_back_to_the_origin_from_the_way_on_stay() {
    let mut b = Builder::new();
    let on = b.trip("RE 9", &[("Göteborg C", "", "08:00"), ("Mölndal", "08:10", "08:11"), ("Hamburg", "14:00", "")]);
    let back =
        b.trip("PT 10", &[("Mölndal", "", "08:20"), ("Liseberg", "08:25", "08:26"), ("Göteborg C", "08:30", "")]);
    let into =
        b.trip("SN 30", &[("Mölndal", "", "09:23"), ("Gamlestaden", "09:35", "09:36"), ("Trollhättan", "10:02", "")]);
    let home = b.trip("Vy 383", &[("Trollhättan", "", "10:15"), ("Göteborg C", "10:46", "")]);
    let tt = b.build("Göteborg C", "Hamburg");
    let rides = vec![whole(&tt, on), whole(&tt, back), whole(&tt, into), whole(&tt, home)];
    let network =
        Usable { rides: rides.clone(), waits: vec![wait(&tt, "Trollhättan", "10:02", "10:15")], walks: Vec::new() };
    let left = pruned(&tt, network).unwrap();
    assert_eq!(left.rides, rides);
    assert_eq!(left.waits, [wait(&tt, "Trollhättan", "10:02", "10:15")]);
}

// Origin: review finding (hunter on #170): a trip out into a dead end and back
// was cut at the station the dead end hangs off, turning riding through into
// a change; data invented (no recorded network has such a spur).
// The point: one train's spur is ridden through, so it stays.
#[test]
fn a_train_out_into_a_dead_end_and_back_is_ridden_through() {
    let mut b = Builder::new();
    let bus = b.trip(
        "Bus 1",
        &[
            ("Göteborg C", "", "08:00"),
            ("Herrljunga", "08:40", "08:41"),
            ("Alingsås", "08:55", "08:56"),
            ("Herrljunga", "09:10", "09:11"),
            ("Hamburg", "14:00", ""),
        ],
    );
    let tt = b.build("Göteborg C", "Hamburg");
    let network = Usable { rides: vec![whole(&tt, bus)], waits: Vec::new(), walks: Vec::new() };
    assert_eq!(pruned(&tt, network).unwrap().rides, [whole(&tt, bus)]);
}

// Origin: review finding (hunter on #170): half the restriction rule was
// untested; data invented, after the Göteborg C → Hamburg Hbf network above.
// The point: where the train out of the dead end may not be boarded at
// Herrljunga, waiting there is no way, so the dead end stays.
#[test]
fn a_dead_end_stays_where_the_train_out_may_not_be_boarded() {
    let mut b = Builder::new();
    let re = b.trip("RE 1", &[("Göteborg C", "", "08:00"), ("Herrljunga", "08:40", "")]);
    let out = b.trip("VT 3", &[("Herrljunga", "", "08:45"), ("Alingsås", "09:00", "")]);
    let on = b.trip("IC 5", &[("Alingsås", "", "09:05"), ("Herrljunga", "09:20", "09:22"), ("Hamburg", "14:00", "")]);
    b.access(on, "Herrljunga", Access { board: Some(false), alight: None });
    let tt = b.build("Göteborg C", "Hamburg");
    let rides = vec![whole(&tt, re), whole(&tt, out), whole(&tt, on)];
    let network = Usable { rides: rides.clone(), waits: Vec::new(), walks: Vec::new() };
    assert_eq!(pruned(&tt, network).unwrap().rides, rides);
}

// Origin: review finding (hunter on #170): the rule for a cancelled stop was
// untested; data invented, after the Göteborg C → Hamburg Hbf network above.
// The point: a train in that passes Herrljunga cancelled can't be left there,
// so the dead end stays.
#[test]
fn a_dead_end_stays_where_the_train_in_passes_cancelled() {
    let mut b = Builder::new();
    let into =
        b.trip("RE 7", &[("Göteborg C", "", "08:00"), ("Herrljunga", "08:40", "08:42"), ("Alingsås", "09:00", "")]);
    let back = b.trip("VT 4", &[("Alingsås", "", "09:05"), ("Herrljunga", "09:20", "")]);
    let ice = b.trip("ICE 2", &[("Herrljunga", "", "09:30"), ("Hamburg", "14:00", "")]);
    b.cancel(into, "Herrljunga");
    let tt = b.build("Göteborg C", "Hamburg");
    let rides = vec![whole(&tt, into), whole(&tt, back), whole(&tt, ice)];
    let network = Usable { rides: rides.clone(), waits: Vec::new(), walks: Vec::new() };
    assert_eq!(pruned(&tt, network).unwrap().rides, rides);
}

// Origin: review finding (hunter on #170): walks into a dead end were
// untested; data invented, after the Göteborg C → Hamburg Hbf network above.
// The point: a walk out to a stop nothing else reaches goes with the dead end.
#[test]
fn a_walk_into_a_dead_end_goes() {
    let mut b = Builder::new();
    let [re, ice, out, back] = out_and_back(&mut b);
    b.walk("Herrljunga", "Herrljunga busstation", 4);
    let tt = b.build("Göteborg C", "Hamburg");
    let walk = Walk { footpath: FootpathIdx(0), start: at("08:41") };
    let network = Usable {
        rides: vec![whole(&tt, re), whole(&tt, ice), whole(&tt, out), whole(&tt, back)],
        waits: Vec::new(),
        walks: vec![walk],
    };
    let left = pruned(&tt, network).unwrap();
    assert_eq!(left.rides, [whole(&tt, re), whole(&tt, ice)]);
    assert_eq!(left.walks, []);
}

// Origin: review finding (hunter on #170): what a restriction keeps was
// untested beyond one dead end; data invented, after the Göteborg C → Hamburg
// Hbf network above (Vänersborg and Floda as further lines off Herrljunga).
// The point: each dead end a train in may not be left from is kept, whichever
// it is, and one without a restriction still goes.
#[test]
fn each_restricted_dead_end_stays_and_the_others_go() {
    let mut b = Builder::new();
    let re = b.trip("RE 1", &[("Göteborg C", "", "08:00"), ("Herrljunga", "08:40", "")]);
    let ice = b.trip("ICE 2", &[("Herrljunga", "", "09:30"), ("Hamburg", "14:00", "")]);
    let into = |b: &mut Builder, label: &str, to: &str| {
        let trip = b.trip(label, &[("Göteborg C", "", "07:00"), ("Herrljunga", "07:40", "07:42"), (to, "08:00", "")]);
        b.access(trip, "Herrljunga", Access { board: None, alight: Some(false) });
        let back = b.trip(&format!("{label} back"), &[(to, "", "08:30"), ("Herrljunga", "08:50", "")]);
        [trip, back]
    };
    let alingsås = into(&mut b, "RE 7", "Alingsås");
    let vänersborg = into(&mut b, "RE 8", "Vänersborg");
    let floda = [
        b.trip("VT 3", &[("Herrljunga", "", "08:45"), ("Floda", "09:00", "")]),
        b.trip("VT 4", &[("Floda", "", "09:05"), ("Herrljunga", "09:20", "")]),
    ];
    let tt = b.build("Göteborg C", "Hamburg");
    let all: Vec<TripIdx> = [re, ice].into_iter().chain(alingsås).chain(vänersborg).chain(floda).collect();
    let network = Usable { rides: all.iter().map(|&t| whole(&tt, t)).collect(), waits: Vec::new(), walks: Vec::new() };
    let mut left: Vec<TripIdx> = pruned(&tt, network).unwrap().rides.iter().map(|r| r.trip).collect();
    left.sort_unstable();
    let mut kept: Vec<TripIdx> = [re, ice].into_iter().chain(alingsås).chain(vänersborg).collect();
    kept.sort_unstable();
    assert_eq!(left, kept);
}

// Origin: review finding (hunter on #170): a kept dead end's own restricted
// dead ends were untested; data invented, after the Göteborg C → Hamburg Hbf
// network above (Floda as a line off Alingsås). The point: the dead end
// behind Herrljunga stays for its restriction, and so, once it does, the one
// behind Alingsås for its own.
#[test]
fn a_kept_dead_end_keeps_its_own_restricted_dead_ends() {
    let mut b = Builder::new();
    let into =
        b.trip("RE 7", &[("Göteborg C", "", "08:00"), ("Herrljunga", "08:40", "08:42"), ("Alingsås", "09:00", "")]);
    let back = b.trip("VT 4", &[("Alingsås", "", "09:05"), ("Herrljunga", "09:20", "")]);
    let ice = b.trip("ICE 2", &[("Herrljunga", "", "09:30"), ("Hamburg", "14:00", "")]);
    let deeper =
        b.trip("RE 10", &[("Herrljunga", "", "08:45"), ("Alingsås", "09:00", "09:02"), ("Floda", "09:20", "")]);
    let up = b.trip("VT 11", &[("Floda", "", "09:30"), ("Alingsås", "09:50", "")]);
    b.access(into, "Herrljunga", Access { board: None, alight: Some(false) });
    b.access(deeper, "Alingsås", Access { board: None, alight: Some(false) });
    let tt = b.build("Göteborg C", "Hamburg");
    let rides = vec![whole(&tt, into), whole(&tt, back), whole(&tt, ice), whole(&tt, deeper), whole(&tt, up)];
    let network = Usable { rides: rides.clone(), waits: Vec::new(), walks: Vec::new() };
    assert_eq!(pruned(&tt, network).unwrap().rides, rides);
}

// Origin: review finding (hunter on #170): a dead end kept only because one
// kept for its restriction leads into it, through a station it may not be
// left at, was untested (mutant: the widening stops after its first pass);
// data invented, after the Göteborg C → Hamburg Hbf network above (Floda as
// a second line off Herrljunga). The point: RE 7 keeps Alingsås (no
// alighting at Herrljunga), and once it is kept, RE 10 from Alingsås through
// Herrljunga (no alighting there either) keeps Floda.
#[test]
fn a_dead_end_reached_only_from_a_kept_one_through_a_restriction_stays() {
    let mut b = Builder::new();
    let into =
        b.trip("RE 7", &[("Göteborg C", "", "08:00"), ("Herrljunga", "08:40", "08:42"), ("Alingsås", "09:00", "")]);
    let ice = b.trip("ICE 2", &[("Herrljunga", "", "10:30"), ("Hamburg", "15:00", "")]);
    let across =
        b.trip("RE 10", &[("Alingsås", "", "09:05"), ("Herrljunga", "09:20", "09:22"), ("Floda", "09:40", "")]);
    let back = b.trip("VT 11", &[("Floda", "", "09:50"), ("Herrljunga", "10:10", "")]);
    b.access(into, "Herrljunga", Access { board: None, alight: Some(false) });
    b.access(across, "Herrljunga", Access { board: None, alight: Some(false) });
    let tt = b.build("Göteborg C", "Hamburg");
    let rides = vec![whole(&tt, into), whole(&tt, ice), whole(&tt, across), whole(&tt, back)];
    let network = Usable { rides: rides.clone(), waits: Vec::new(), walks: Vec::new() };
    assert_eq!(pruned(&tt, network).unwrap().rides, rides);
}
