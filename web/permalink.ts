// The plot page's link beyond the search: the picks and the selected
// connection, so that the link opens the page as it was left. Each is named
// by its stations, trains and times, not by the plot's indices: once the
// server no longer keeps the search, the link runs it again, and trains may
// have come or gone since. What the plot no longer has is left out.

import { array, parseJson, string } from "./decode";
import { type Connection, type Need, alightAt, boardAt } from "./model";
import { item } from "./util";

/** One `pick` per pick, in the order picked; `select` for the selected connection. */
export const PICK = "pick";
export const SELECT = "select";

/**
 * A time in UTC, as `Date.parse` reads it back: to the minute when that is
 * all it has ("2026-12-05T08:20Z", the trains' times), else to the
 * millisecond (a moment picked on a wait).
 */
const stamp = (t: number): string => new Date(Math.round(t)).toISOString().replace(":00.000Z", "Z");

/**
 * A pick as the link names it: what kind, where and when (a station's row
 * has no time), then which train, or where a walk leads.
 */
export function pickKey(need: Need, names: readonly string[], trips: readonly string[]): string {
  const name = (s: number): string => item(names, s);
  switch (need.kind) {
    case "station":
      return JSON.stringify(["station", name(need.station)]);
    case "stay":
      return JSON.stringify(["stay", name(need.station), stamp(need.at)]);
    case "ride":
      return JSON.stringify(["ride", name(need.from), stamp(need.at), item(trips, need.trip)]);
    case "walk":
      return JSON.stringify(["walk", name(need.from), stamp(need.at), name(need.to)]);
  }
}

/**
 * Where and when a pick of the link lies (its station's name, its time; none
 * for a station's row), to find it among the plot's lines; null if `key`
 * names no pick (a link cut short).
 */
export function placeOf(key: string): { station: string; at: number | null } | null {
  try {
    const [, station, time] = array(string)(parseJson(key), PICK);
    return station === undefined ? null : { station, at: time === undefined ? null : Date.parse(time) };
  } catch {
    return null;
  }
}

/** The selected connection as the link names it: each train or walk, where and when it starts and ends. */
export function connectionKey(c: Connection, names: readonly string[], trips: readonly string[]): string {
  const name = (s: number): string => item(names, s);
  return JSON.stringify(
    c.steps.map((s) => {
      if (s.kind === "walk") return ["walk", name(s.from), stamp(s.start), name(s.to)];
      const a = item(s.calls, 0),
        b = item(s.calls, s.calls.length - 1);
      return ["ride", name(a.station), stamp(boardAt(s)), item(trips, s.trip), name(b.station), stamp(alightAt(s))];
    }),
  );
}

/** The picks the link (`location.search`) names, in order. */
export const picksIn = (search: string): string[] => new URLSearchParams(search).getAll(PICK);

/** The connection the link selects, if it does. */
export const selectedIn = (search: string): string | null => new URLSearchParams(search).get(SELECT);

/** The link `href` naming these picks and this selection, and no others: the picks, then the selection, last. */
export function withView(href: string, picks: readonly string[], selected: string | null): string {
  const url = new URL(href);
  url.searchParams.delete(PICK);
  url.searchParams.delete(SELECT);
  for (const p of picks) url.searchParams.append(PICK, p);
  if (selected !== null) url.searchParams.append(SELECT, selected);
  return url.href;
}
