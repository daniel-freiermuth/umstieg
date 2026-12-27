# Leaving DB's Timetables API

DB replaces Timetables with OpenBoards.
[Its announcement](https://www.dbinfrago.com/web/aktuelles/kund-inneninformationen/kund-inneninformationen/2026-kw47-einfuehrung-openboards-api-14054322)
(19 Nov 2026): OpenBoards live in November 2026, about six months of both,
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

## Done: stations on trains' routes

OpenBoards' answers list the stations on their trains' routes with EVA number
and name, abroad too. `openboards::parse` names those the list has as the list
does, and returns the others with their numbers. `Db` keeps these in memory,
and `Db::resolve` finds a bare name there after the list, before the lookup
cache and Timetables.

Of the 203 stations on long-distance departures' routes in the recorded
answers (27 Dec 2026):

| | stations |
|---|---|
| in the list | 120 |
| by the answers' numbers: Basel Bad Bf and 76 abroad | 77 |
| still looked up on Timetables: Hungary's, numbered 55… | 6 |

`is_rail_eva` takes only numbers starting with 8, here as in Timetables'
station search. So these six were never found there either.

## Still on Timetables

- **Planners' stops the list lacks:** other operators' in Germany (Kraichtal,
  Kelkheim) and foreign ones, looked up by name or number.
- **Route stations numbered otherwise than 8…** (Hungary 55, Czechia 54), and
  names on the routes of Timetables' own and Rejseplanen's boards that no
  OpenBoards answer had.
- **Foreign stations' boards** (Kolding, Salzburg), which OpenBoards refuses.
  They stay for now. Without a subscription, a foreign route station other
  than a Danish one now warns that its board is refused, where its lookup was
  before.

After the shutdown each of these warns or finds nothing. One case is worse: a
404 counts as "DB has no such station" and is kept in `stations-2.tsv` for
good. Should DB's gateway answer 404 once the API is gone, stations would be
lost silently. What it will answer isn't known.

## Next steps

1. **Drop foreign DB boards.** `Db::identify` still names the stations, as
   Rejseplanen uses DB's 86 numbers; `Db::board` answers only for 80 numbers.
   Rejseplanen, Trafikverket and Transitous list the trains in Denmark and
   Sweden. In Austria, Switzerland and elsewhere only Transitous is left, so
   compare a search through Salzburg with and without them first.
2. **Delete the client**, all of it in one change after 1: in `src/db.rs`
   `get`, `plan`, `changes`, `timetables_visits`, the XML parsers, the station
   search and its cache, and the minute quota (`waited`, `waiting`,
   `REQUESTS_PER_MINUTE`); in `src/search.rs` the quota messages; the
   `plan_*`/`fchg_*` fixtures and their tests; `roxmltree`; the README and
   the credits. `resolve` then asks nothing and needs no `async`.

Do both before mid-2027. Until 2, reverting the commits that added the list
and the route stations restores the old lookup.

## To decide

- **How often to renew the list.** A station opened since is looked up on
  Timetables now, and is unknown to DB once that is gone.
- **When DB's boards abroad go** (step 1). Kept for now; Timetables' shutdown
  ends them at the latest.
