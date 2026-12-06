// The plot page's link beyond the search: the picks, the selected
// connection and the height metric, so that the link opens the page as it
// was left. Each is named by its stations, trains and times, not by the
// plot's indices: once the server no longer keeps the search, the link runs
// it again, and trains may have come or gone since. What the plot no longer
// has is left out.

import { type Json, array, parseJson, string } from "./decode";
import { type Connection, type Need, alightAt, boardAt } from "./model";
import { item } from "./util";

/** One `pick` per pick, in the order picked; `select` for the selected connection; `metric` for the heights, unless the plot's own. */
export const PICK = "pick";
export const SELECT = "select";
export const METRIC = "metric";

/**
 * A time in UTC, as `Date.parse` reads it back: to the minute when that is
 * all it has ("2026-12-05T08:20Z", the trains' times), else to the
 * millisecond (a moment picked on a wait).
 */
const stamp = (t: number): string => new Date(Math.round(t)).toISOString().replace(":00.000Z", "Z");

/**
 * A station as the link names it: its name, or where another station shares
 * the name, [name, n], which of them in the plot's order (1 for the first).
 */
function stationKey(s: number, names: readonly string[]): string | [string, number] {
  const own = item(names, s);
  const same = names.flatMap((n, i) => (n === own ? [i] : []));
  return same.length > 1 ? [own, same.indexOf(s) + 1] : own;
}

/**
 * A pick as the link names it: what kind, where and when (a station's row
 * has no time), then which train and where and when it is left (a train's
 * stretch differs between metrics where a stop has no height in one), or
 * where a walk leads.
 */
export function pickKey(need: Need, names: readonly string[], trips: readonly string[]): string {
  const at = (s: number): string | [string, number] => stationKey(s, names);
  switch (need.kind) {
    case "station":
      return JSON.stringify(["station", at(need.station)]);
    case "stay":
      return JSON.stringify(["stay", at(need.station), stamp(need.at)]);
    case "ride":
      return JSON.stringify([
        "ride",
        at(need.from),
        stamp(need.at),
        item(trips, need.trip),
        at(need.to),
        stamp(need.until),
      ]);
    case "walk":
      return JSON.stringify(["walk", at(need.from), stamp(need.at), at(need.to)]);
  }
}

/**
 * Where and when a pick of the link lies (its station's name, its time; none
 * for a station's row), to find it among the plot's lines; null if `key`
 * names no pick (a link cut short). Which of the stations of that name, and
 * of which kind the pick is, the whole key tells.
 */
export function placeOf(key: string): { station: string; at: number | null } | null {
  try {
    const [, where, time] = array((v): Json => v)(parseJson(key), PICK);
    const named = typeof where === "string" ? where : array((v): Json => v)(where ?? null, PICK)[0];
    const station = string(named ?? null, PICK);
    return { station, at: typeof time === "string" ? Date.parse(time) : null };
  } catch {
    return null;
  }
}

/** The selected connection as the link names it: each train or walk, where and when it starts and ends. */
export function connectionKey(c: Connection, names: readonly string[], trips: readonly string[]): string {
  const at = (s: number): string | [string, number] => stationKey(s, names);
  return JSON.stringify(
    c.steps.map((s) => {
      if (s.kind === "walk") return ["walk", at(s.from), stamp(s.start), at(s.to)];
      const a = item(s.calls, 0),
        b = item(s.calls, s.calls.length - 1);
      return ["ride", at(a.station), stamp(boardAt(s)), item(trips, s.trip), at(b.station), stamp(alightAt(s))];
    }),
  );
}

/** The picks the link (`location.search`) names, in order. */
export const picksIn = (search: string): string[] => new URLSearchParams(search).getAll(PICK);

/** The connection the link selects, if it does. */
export const selectedIn = (search: string): string | null => new URLSearchParams(search).get(SELECT);

/** The metric the link names (its id), if any. */
export const metricIn = (search: string): string | null => new URLSearchParams(search).get(METRIC);

/**
 * The link `href` naming these picks, this selection and this metric (none
 * for the plot's own), and no others: the metric, the picks, then the
 * selection, last.
 */
export function withView(
  href: string,
  picks: readonly string[],
  selected: string | null,
  metric: string | null,
): string {
  const url = new URL(href);
  url.searchParams.delete(METRIC);
  url.searchParams.delete(PICK);
  url.searchParams.delete(SELECT);
  if (metric !== null) url.searchParams.append(METRIC, metric);
  for (const p of picks) url.searchParams.append(PICK, p);
  if (selected !== null) url.searchParams.append(SELECT, selected);
  return url.href;
}
