# Leaving DB's Timetables API

DB replaces Timetables with OpenBoards. Its announcement, quoted in
[openhab-addons#22492](https://github.com/openhab/openhab-addons/issues/22492)
(27 Nov 2026): OpenBoards live in November 2026, about six months of both,
shutdown "vrsl. Mitte 2027". New Timetables subscriptions are no longer
accepted
([deutsche_bahn_api#18](https://github.com/Tutorialwork/deutsche_bahn_api/issues/18)).
DB names no day yet, and its marketplace pages answered 503 on 24 Dec 2026, so
check there before planning around a date.

## Done: stations without Timetables

`src/db_stations.tsv` lists DB InfraGO's 5,661 train stations with their 5,716
EVA numbers, all but 12 with a DHID. It comes from
[OpenStation](https://github.com/dbinfrago/openstation-docs), DB InfraGO's own
open dataset: CC0, published daily, no key or subscription. `just db-stations`
renews it. `Db::resolve` asks it first: by the EVA number in the stop id, by
DHID, then by name. German stations then get their OpenBoards boards whether
Timetables answers or not.

Replayed on 25 Dec 2026 against what Timetables had answered on one machine:

| | stops with a DHID | names alone |
|---|---|---|
| same station | 135 | 284 |
| station where Timetables had none | 66 | 46 |
| wrong station put right | 4 | – |
| only Timetables knows it | 0 | 55 |
| neither knows it | 2 | 143 |

"Same station" includes one each under another of its EVA numbers. Of the
1,083 German names in the recorded OpenBoards answers (`testdata/openboards`),
the list finds 1,005.

## Still on Timetables

- **German stations OpenStation lacks:** other operators' (Kraichtal,
  Kelkheim) and Basel Bad Bf.
- **Some spellings of OpenBoards':** "Ludwigshafen(Rh)Hbf" for OpenStation's
  "Ludwigshafen (Rhein) Hbf". Only names on trains' routes: a planner's stop
  mostly has its DHID.
- **Foreign stations** (Kolding, Salzburg): their lookups, and their boards,
  which OpenBoards refuses. They stay for now.

After the shutdown each of these warns or finds nothing. One case is worse: a
404 counts as "DB has no such station" and is kept in `stations-2.tsv` for
good. Should DB's gateway answer 404 once the API is gone, stations would be
lost silently. What it will answer isn't known.

## Next steps

1. **Learn stations from OpenBoards' answers.** Each lists the stations on
   its trains' routes with EVA number, DHID and name, abroad too, so names on
   routes need no lookup.
2. **Drop foreign DB boards.** `Db::identify` still names the stations, as
   Rejseplanen uses DB's 86 numbers; `Db::board` answers only for 80 numbers.
   Rejseplanen, Trafikverket and Transitous list the trains in Denmark and
   Sweden. In Austria, Switzerland and elsewhere only Transitous is left, so
   compare a search through Salzburg with and without them first.
3. **Delete the client**, all of it in one change after 1 and 2: in `src/db.rs`
   `get`, `plan`, `changes`, `timetables_visits`, the XML parsers, the station
   search and its cache, and the minute quota (`waited`, `waiting`,
   `REQUESTS_PER_MINUTE`); in `src/search.rs` the quota messages; the
   `plan_*`/`fchg_*` fixtures and their tests; `roxmltree`; the README and
   the credits. `resolve` then asks nothing and needs no `async`.

Do 1 to 3 before mid-2027. Until 3, reverting the first commit restores the
old lookup.

## To decide

- **How often to renew the list.** A station opened since is looked up on
  Timetables now, and is unknown to DB once that is gone.
- **When DB's boards abroad go** (step 2). Kept for now; Timetables' shutdown
  ends them at the latest.
