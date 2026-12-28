use serde_json::{Value, json};

use super::*;

fn leg(fields: &Value) -> Leg {
    let mut leg = json!({
        "mode": "REGIONAL_RAIL",
        "from": { "name": "A" },
        "to": { "name": "B" },
        "startTime": "2026-10-24T08:00:00Z",
        "endTime": "2026-10-24T09:30:00Z",
    });
    for (key, value) in fields.as_object().unwrap() {
        leg[key] = value.clone();
    }
    serde_json::from_value(leg).unwrap()
}

// Origin: feature — leg labels from MOTIS name fields, aac781a; data invented (field combinations hand-made, names modelled on the Neustadt → Göteborg answer)
#[test]
fn labels_name_line_operator_and_train_number() {
    let cases = [
        (json!({ "displayName": "ICE 772", "tripShortName": "ICE 772" }), "ICE 772"),
        (json!({ "displayName": "ICE 616", "tripShortName": "616" }), "ICE 616"),
        (json!({ "displayName": "RE7", "tripShortName": "011174" }), "RE7 (11174)"),
        (json!({ "displayName": "RE8 (11406)", "tripShortName": "011406" }), "RE8 (11406)"),
        (json!({ "displayName": "RJ", "tripShortName": "000382", "agencyName": "DSB" }), "RJ (382)"),
        (
            json!({ "displayName": "804", "tripShortName": "1130", "agencyName": "Skånetrafiken" }),
            "Skånetrafiken 804 (1130)",
        ),
        (json!({ "displayName": "804" }), "804"),
        (json!({ "displayName": "NT", "tripShortName": "" }), "NT"),
        (json!({ "displayName": " S1 ", "routeShortName": "S2" }), "S1"),
        (json!({ "routeShortName": "S2" }), "S2"),
        (json!({ "displayName": "", "routeShortName": "S2" }), "S2"),
        (json!({ "displayName": " ", "mode": "BUS" }), "BUS"),
        (json!({ "mode": "COACH", "tripShortName": "42" }), "COACH (42)"),
        (
            json!({ "displayName": "Ø Göteborg-Malmö", "routeLongName": "Ø Göteborg-Malmö", "agencyName": "Öresundståg" }),
            "Öresundståg",
        ),
        (json!({ "displayName": "Ø Göteborg-Malmö", "routeLongName": "Ø Göteborg-Malmö" }), "Ø Göteborg-Malmö"),
        (json!({ "displayName": "RE7", "routeLongName": "Kiel - Hamburg", "agencyName": "DB" }), "RE7"),
    ];
    for (fields, expected) in cases {
        assert_eq!(leg(&fields).label(), expected, "{fields}");
    }
}

// Origin: feature — train numbers from trip names, aac781a; data invented
#[test]
fn train_numbers_are_the_trailing_digits() {
    let cases = [
        (Some("ICE 378"), Some(378)),
        (Some("011174"), Some(11174)),
        // Polish trains go by a pair of numbers, one per direction: the first is the train's.
        (Some("RL 97114/5"), Some(97114)),
        (Some("SKA1 33314/5"), Some(33314)),
        (Some("RJ"), None),
        (Some(""), None),
        (Some("0"), None),
        (Some("ICE 378a"), None),
        (Some("99999999999"), None),
        (None, None),
    ];
    for (name, expected) in cases {
        assert_eq!(leg(&json!({ "tripShortName": name })).train_number(), expected, "{name:?}");
    }
}

// Origin: recorded — Trafiklab's Öresundståg 1036 (route "1036", no trip name), Transitous, 2026-10-29 (8148ecc, first case; the others invented)
#[test]
fn a_train_without_trip_name_has_its_route_names_number() {
    // Trafiklab's Öresundståg 1036: route "1036", no trip name, mode LONG_DISTANCE.
    let cases = [
        (json!({ "mode": "LONG_DISTANCE", "routeShortName": "1036", "tripShortName": "" }), Some(1036)),
        (json!({ "mode": "REGIONAL_RAIL", "routeShortName": "1036" }), Some(1036)),
        (json!({ "mode": "LONG_DISTANCE", "routeShortName": "1036", "tripShortName": "ICE 5" }), Some(5)),
        (json!({ "mode": "BUS", "routeShortName": "150" }), None),
        (json!({ "mode": "REGIONAL_RAIL", "routeShortName": "RE7" }), None),
        (json!({ "mode": "REGIONAL_RAIL", "routeShortName": "" }), None),
    ];
    for (fields, expected) in cases {
        assert_eq!(leg(&fields).train_number(), expected, "{fields}");
    }
}

// Origin: feature — MOTIS modes map to DB product classes, aac781a; data invented
#[test]
fn classes_follow_db_product_classes() {
    let cases = [
        ("HIGHSPEED_RAIL", Some(ProductClass::LongDistance)),
        ("LONG_DISTANCE", Some(ProductClass::LongDistance)),
        ("NIGHT_RAIL", Some(ProductClass::LongDistance)),
        ("REGIONAL_FAST_RAIL", Some(ProductClass::Regional)),
        ("REGIONAL_RAIL", Some(ProductClass::Regional)),
        ("SUBURBAN", Some(ProductClass::SBahn)),
        ("BUS", None),
        ("COACH", None),
        ("TRAM", None),
        ("WALK", None),
        ("A_MODE_MOTIS_ADDS_LATER", None),
    ];
    for (mode, expected) in cases {
        assert_eq!(leg(&json!({ "mode": mode })).class(), expected, "{mode}");
    }
}

// Origin: feature — Mode enum round-trips the MOTIS API names, eca5cbd (PR #23, Flourish finding 6062); data real (API mode names)
#[test]
fn mode_names_are_the_api_names() {
    use Mode::*;
    let modes = [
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
        Other,
    ];
    for mode in modes {
        assert_eq!(serde_json::from_value::<Mode>(json!(mode.as_str())).unwrap(), mode, "{}", mode.as_str());
    }
}

/// How a stand-in planner looks runs up ([`Planner::whole_run`]).
#[derive(Clone, Copy)]
enum Lookup {
    Cannot,
    Unknown,
    Fails,
    Knows,
}

/// A planner that plans nothing and looks runs up as told; the run it
/// knows has its name as trip id.
struct Looking(&'static str, Lookup);

impl Planner for Looking {
    /// Not looked at: runs are looked up in the planners' order, whichever they are.
    fn id(&self) -> PlannerId {
        PlannerId::Transitous
    }

    fn plan<'a>(
        &'a self,
        _: &'a Stop,
        _: &'a Stop,
        _: Timestamp,
        _: SignedDuration,
        _: Option<Vec<Itinerary>>,
    ) -> Option<BoxFuture<'a, Answer>> {
        None
    }

    fn whole_run<'a>(&'a self, _: &'a Timetable, _: TripIdx) -> Option<BoxFuture<'a, Result<Option<Leg>>>> {
        let answer = match self.1 {
            Lookup::Cannot => return None,
            Lookup::Unknown => Ok(None),
            Lookup::Fails => Err(anyhow::anyhow!("{} failed", self.0)),
            Lookup::Knows => Ok(Some(leg(&json!({ "tripId": self.0 })))),
        };
        Some(Box::pin(async move { answer }))
    }
}

// Origin: feature — a board-only train's run looked up by any planner that
// can, not only Transitous; data invented: Transitous is the only planner
// that looks runs up so far, so planners that can't, don't know the train,
// fail or know it are made up, to pin that the first by precedence knowing
// it answers and that a failure costs the run only where no other knows it.
#[tokio::test]
async fn runs_come_from_the_first_planner_by_precedence_that_knows_them() {
    let mut b = crate::testkit::Builder::new();
    let trip = b.trip("FLX 1236", &[("A", "", "08:00"), ("B", "10:00", "")]);
    let tt = b.build("A", "B");
    let [cannot, unknown, fails, knows, ahead] = [
        Looking("cannot", Lookup::Cannot),
        Looking("unknown", Lookup::Unknown),
        Looking("fails", Lookup::Fails),
        Looking("knows", Lookup::Knows),
        Looking("ahead", Lookup::Knows),
    ];
    let found = async |planners: Planners<'_>| {
        planners.whole_run(&tt, trip).await.map(|leg| leg.and_then(|leg| leg.trip_id)).map_err(|e| e.to_string())
    };
    let cases = [
        ("ahead of the primary first", Planners::new(&knows).ahead(Some(&ahead)), Ok(Some("ahead"))),
        (
            "past those that can't or don't know",
            Planners::new(&cannot).then(Some(&unknown)).then(Some(&knows)),
            Ok(Some("knows")),
        ),
        ("past a failure", Planners::new(&fails).then(Some(&knows)), Ok(Some("knows"))),
        ("the failure where none knows it", Planners::new(&unknown).then(Some(&fails)), Err("fails failed")),
        ("none where none can", Planners::new(&cannot), Ok(None)),
    ];
    for (what, planners, expected) in cases {
        let expected = expected.map(|id| id.map(str::to_owned)).map_err(str::to_owned);
        assert_eq!(found(planners).await, expected, "{what}");
    }
}
