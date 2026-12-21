use super::{Train, name, out};
use crate::db;
use crate::testkit::Builder;
use crate::timetable::{Ident, ProductClass, StationIdx, Trip};

fn train(label: &str, number: u32, class: Option<ProductClass>) -> Trip {
    Trip {
        label: label.to_owned(),
        numbers: vec![number],
        class,
        headsign: None,
        calls: Vec::new(),
        from_planner: false,
    }
}

// Origin: feature — bahn.de booking links; data recorded: bahn.de's contexts
// for Frankfurt(Main)Hbf → München Hbf and Mannheim Hbf → Heidelberg Hbf, 22
// Dec 2026, searched 21 Dec 2026 ("ECE           151", "               S3",
// "             4658" for RE60 4658, "            15309" for RB68 15309),
// labels as OpenBoards' boards give them (testdata/openboards).
#[test]
fn trains_are_named_as_bahn_de_names_them() {
    use ProductClass::{LongDistance, Regional, SBahn};
    assert_eq!(name(&train("ECE 151", 151, Some(LongDistance))).as_deref(), Some("ECE           151"));
    assert_eq!(name(&train("ICE 1173", 1173, Some(LongDistance))).as_deref(), Some("ICE          1173"));
    assert_eq!(name(&train("S3 (38309)", 38309, Some(SBahn))).as_deref(), Some("               S3"));
    assert_eq!(name(&train("RE60 (4658)", 4658, Some(Regional))).as_deref(), Some("             4658"));
    assert_eq!(name(&train("RB68 (15309)", 15309, Some(Regional))).as_deref(), Some("            15309"));
}

// Origin: feature — bahn.de booking links; data invented: DB doesn't sell
// FlixTrain tickets (FLX 1236 is the label Visit::label gives FlixTrain's
// line 10), and a tram (Transitous's "Tram 1 (40004)", no class) isn't a
// train DB's contexts name. Recorded: WESTbahn's WB 963, category "WB" on
// OpenBoards' München Hbf board (testdata/openboards/
// departures_8000261_261216_09.json, a long-distance train by its type),
// which bahn.de listed without a price (22 Dec 2026, asked 21 Dec; review
// of PR #193).
#[test]
fn trains_db_does_not_sell_have_no_name() {
    assert_eq!(name(&train("FLX 1236", 1236, Some(ProductClass::LongDistance))), None);
    assert_eq!(name(&train("WB 963", 963, Some(ProductClass::LongDistance))), None);
    assert_eq!(name(&train("Tram 1 (40004)", 40004, None)), None);
}

// Origin: feature — bahn.de booking links; recorded: OpenBoards' board of
// München Hbf's area, 16 Dec 2026 (testdata/openboards/
// departures_8000261_261216_08.json), lists the S3 at 8098263, München Hbf
// (tief), and bahn.de (in Firefox, 21 Dec 2026) found ICE 983 + S3 6337 from
// München Hbf only by that number: a link giving 8000261 failed. Invented:
// ICE 513 late (bahn.de finds trains by their planned times), the S3's
// times here, a train not drawn.
#[test]
fn drawn_trains_db_sells_come_with_their_planned_times_and_own_stops() {
    let mut b = Builder::new();
    let ice = b.trip("ICE 513", &[("Mannheim Hbf", "", "09:33+4"), ("München Hbf", "12:29+6", "")]);
    let other = b.trip("ICE 913", &[("Mannheim Hbf", "", "08:56"), ("München Hbf", "11:40", "")]);
    let tram = b.trip("Tram 1", &[("Mannheim Hbf", "", "09:00"), ("Paradeplatz", "09:05", "")]);
    let s3 = b.trip("S3 (6337)", &[("München Hbf", "", "12:39"), ("Holzkirchen", "13:26", "")]);
    for t in [ice, other] {
        b.trips[t.0].class = Some(ProductClass::LongDistance);
    }
    b.trips[s3.0].class = Some(ProductClass::SBahn);
    for (k, eva) in [(0, "8000244"), (1, "8000261")] {
        b.stations[k].idents.push(Ident { source: db::SOURCE, id: eva.to_owned(), name: None });
    }
    // OpenBoards names each stop of an area: the ICE's own, the S-Bahn's below.
    b.trips[ice.0].calls[1].stop = Some("8000261".to_owned());
    b.trips[s3.0].calls[0].stop = Some("8098263".to_owned());
    let tt = b.build("Mannheim Hbf", "Holzkirchen");
    let o = out(&tt, [ice, tram, s3]).unwrap();
    let stations: Vec<Option<String>> = o.stations.into_iter().collect();
    assert_eq!(stations, [Some("8000244".to_owned()), Some("8000261".to_owned()), None, None]);
    let minute = |hhmm: &str| crate::testkit::at(hhmm).as_second().div_euclid(60);
    let trains: Vec<Option<Train>> = o.trains.into_iter().collect();
    assert_eq!(
        trains[ice.0],
        Some(Train {
            name: "ICE           513".to_owned(),
            calls: vec![
                (StationIdx(0), None, Some(minute("09:33")), None),
                (StationIdx(1), Some(minute("12:29")), None, None)
            ],
        })
    );
    assert_eq!(
        trains[s3.0],
        Some(Train {
            name: "               S3".to_owned(),
            calls: vec![
                (StationIdx(1), None, Some(minute("12:39")), Some("8098263".to_owned())),
                (StationIdx(3), Some(minute("13:26")), None, None)
            ],
        })
    );
    assert_eq!(trains[other.0], None, "not drawn");
    assert_eq!(trains[tram.0], None, "not sold");
    assert_eq!(trains.len(), 4);
}
