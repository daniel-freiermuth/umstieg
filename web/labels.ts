// Which stations get a name on the plot's left axis when not all names fit:
// a long trip or a phone has far more rows than room for readable names, and
// names squeezed to fit all of them pile up. As many as fit at a readable gap
// get one, the most important first; the others keep their row and a tick.

import type { Connection } from "./model";
import { entry, item } from "./util";

/** Names this far apart (px) at least, as long as the names that must show fit: at 11 px they stay readable. */
export const LABEL_GAP = 12;

/** What makes a station worth a name: from the best connections found on load and the drawn network. */
export interface Weight {
  /** Of those connections, how many change trains there. */
  changes: number;
  /** How many call there (not where a train only passes). */
  calls: number;
  /** How many drawn stretches (a train's between two stops, a walk) touch it. */
  stretches: number;
}

/**
 * Each station's weight: how many of `listed` change trains there (where a
 * step ends: the next one starts there, a walk between trains being a step
 * of its own), how many call there, how many of `stretches` (each a
 * stretch's stations) touch it. Each counts once per connection or stretch.
 * A connection's last station counts as a change too, its first doesn't:
 * they are the origin and destination, named anyway, so nothing hangs on it.
 */
export function weigh(listed: readonly Connection[], stretches: Iterable<readonly number[]>): Map<number, Weight> {
  const weights = new Map<number, Weight>();
  const of = (s: number): Weight => entry(weights, s, () => ({ changes: 0, calls: 0, stretches: 0 }));
  for (const c of listed) {
    const changes = new Set<number>(),
      calls = new Set<number>();
    for (const step of c.steps) {
      // Where it is: a ride's calls (not where it only passes: never at its ends, boarded and left), a walk's ends.
      const at =
        step.kind === "walk"
          ? [step.from, step.to]
          : step.calls.filter((_, j) => !step.passes.includes(j)).map((call) => call.station);
      changes.add(item(at, at.length - 1));
      for (const s of at) calls.add(s);
    }
    for (const s of changes) of(s).changes++;
    for (const s of calls) of(s).calls++;
  }
  for (const stretch of stretches) for (const s of new Set(stretch)) of(s).stretches++;
  return weights;
}

/** Fill-ins keep stations at most this far apart along a ride, however fast the fastest connection. */
export const MIN_ROW_GAP = 15 * 60e3;

/**
 * How far apart along a ride the stations with a row may be before a stop
 * between gets one: a quarter of the fastest connection's duration (`fastest`,
 * ms), at least `MIN_ROW_GAP`. A short trip keeps its stops close, a long one
 * only every hour or so.
 */
export const rowGap = (fastest: number): number => Math.max(MIN_ROW_GAP, fastest / 4);

/**
 * The stations given a row: `always` (origin, destination, the picks'), and
 * where the `shown` connections board, change and alight (a walk's both ends);
 * then along each of their rides, where two such stations are more than `gap`
 * apart (from leaving one to reaching the next), a stop between: the one most
 * of their rides stop at, of those the nearest to the middle; again until no
 * two are. A stop the ride only passes (cancelled) never gets one.
 */
export function rowStations(shown: readonly Connection[], always: Iterable<number>, gap: number): Set<number> {
  const keep = new Set(always);
  const rides: { station: number; arr: number; dep: number }[][] = [];
  const stopping = new Map<number, number>();
  for (const c of shown)
    for (const step of c.steps) {
      if (step.kind === "walk") {
        keep.add(step.from).add(step.to);
        continue;
      }
      keep.add(item(step.calls, 0).station).add(item(step.calls, step.calls.length - 1).station);
      const stops = step.calls.flatMap((call, j) => {
        const [arr, dep] = [call.arr ?? call.dep, call.dep ?? call.arr];
        return step.passes.includes(j) || arr === null || dep === null ? [] : [{ station: call.station, arr, dep }];
      });
      for (const { station } of stops) stopping.set(station, (stopping.get(station) ?? 0) + 1);
      rides.push(stops);
    }
  for (let filled = true; filled;) {
    filled = false;
    for (const stops of rides) {
      let last = 0;
      for (let k = 1; k < stops.length; k++) {
        if (!keep.has(item(stops, k).station)) continue;
        const [a, b] = [item(stops, last), item(stops, k)];
        if (b.arr - a.dep > gap && k - last > 1) {
          const middle = (a.dep + b.arr) / 2;
          const [best] = stops
            .slice(last + 1, k)
            .sort(
              (x, y) =>
                (stopping.get(y.station) ?? 0) - (stopping.get(x.station) ?? 0) ||
                Math.abs(x.arr - middle) - Math.abs(y.arr - middle),
            );
          if (best) keep.add(best.station);
          filled = true;
        }
        last = k;
      }
    }
  }
  return keep;
}

/** The gap between `count` names spread over `height` px: `LABEL_GAP`, less only if more must show than fit. */
export function labelGap(count: number, height: number): number {
  return count > 1 ? Math.min(LABEL_GAP, height / (count - 1)) : LABEL_GAP;
}

/** What decides who gets a name beyond the room. */
export interface Importance {
  /** Origin and destination: always named. */
  ends: readonly number[];
  /**
   * Where what the user looks at goes: where the selected and previewed
   * connections board, change and alight, the picks' stations. Always named.
   */
  always: ReadonlySet<number>;
  /** The selected and previewed connections' other calls: next, as far as they fit, by weight. */
  passed: ReadonlySet<number>;
  /** The rest by weight: changes, then calls, then stretches. */
  weights: ReadonlyMap<number, Weight>;
}

/**
 * Of the visible rows (stations, top to bottom), those that get a name: as
 * many as fit `LABEL_GAP` apart into `height` px. The ends and `always`
 * always (even if they alone don't fit), then `passed`, then the rest, each
 * by weight; equal ones top to bottom. Stations not among the rows count for
 * nothing.
 */
export function chooseLabels(
  rows: readonly number[],
  height: number,
  { ends, always, passed, weights }: Importance,
): Set<number> {
  const named = (s: number): boolean => ends.includes(s) || always.has(s);
  const must = rows.filter(named);
  const none: Weight = { changes: 0, calls: 0, stretches: 0 };
  const rest = rows
    .filter((s) => !named(s))
    .map((s) => [s, Number(passed.has(s)), weights.get(s) ?? none] as const)
    // Stable: equal ones keep the rows' order.
    .sort(([, pa, a], [, pb, b]) => pb - pa || heavier(a, b))
    .map(([s]) => s);
  // Names from the first one's row to the last one's, `LABEL_GAP` apart.
  const fit = Math.floor(height / LABEL_GAP) + 1;
  return new Set([...must, ...rest.slice(0, Math.max(0, fit - must.length))]);
}

/** Weightier first: more changes, then calls, then stretches. */
const heavier = (a: Weight, b: Weight): number =>
  b.changes - a.changes || b.calls - a.calls || b.stretches - a.stretches;

/** The room (px) other stations' rows get, zoomed in on the heights at least that far. */
export const ROW_ROOM = 2 * LABEL_GAP;

/**
 * The room (px) a row gets zoomed in `z` times on the heights (the full span over the one in view):
 * none at the full span (Infinity), `ROW_ROOM`·z/(z−1) zoomed in, down towards `ROW_ROOM`.
 */
export const rowRoom = (z: number): number => (z > 1 ? (ROW_ROOM * z) / (z - 1) : Infinity);

/**
 * Of the stations in view (`inView`, top to bottom), those with a row: the
 * `shown` ones (`rowStations`), and others, the weightiest first, until there
 * are `budget` in all. Equal ones top to bottom.
 */
export function withRoom(
  inView: readonly number[],
  shown: ReadonlySet<number>,
  budget: number,
  weights: ReadonlyMap<number, Weight>,
): Set<number> {
  const none: Weight = { changes: 0, calls: 0, stretches: 0 };
  const kept = inView.filter((s) => shown.has(s));
  const others = inView
    .filter((s) => !shown.has(s))
    .sort((a, b) => heavier(weights.get(a) ?? none, weights.get(b) ?? none));
  return new Set([...kept, ...others.slice(0, Math.max(0, budget - kept.length))]);
}
