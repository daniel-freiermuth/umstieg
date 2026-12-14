// What is reachable through a point of the plot, without the DOM: the
// network's stretches (rides, stays, walks: everything on some connection
// within the limits), the listed connections passing them, and the
// transitive closure over them.

import type { Kind } from "./data";
import type { Interval, Pt } from "./geometry";
import { entry, item } from "./util";

/** A reachable stretch of a piece: [piece, from, to]. */
export type Segment = [piece: number, from: number, to: number];

/** Where a hover target lies: a stretch of a piece, or a moment at a station. */
export type Spot = { piece: number; from: number; to: number } | { station: number; t: number };

/**
 * Whether a point of `p` belongs to a call whose first point is in `firsts`,
 * as `raw` names them; points at the station of the one before belong to its
 * call.
 */
function inCalls(p: Line, firsts: readonly number[]): (x: Pt) => boolean {
  const marked = new Set<string>();
  // Stryker disable next-line BooleanLiteral: the first point always sets it.
  let inside = false;
  p.raw.forEach(([t, s], i) => {
    if (p.raw[i - 1]?.[1] !== s) inside = firsts.includes(i);
    if (inside) marked.add(`${String(t)}:${String(s)}`);
  });
  return (x) => marked.has(`${String(x[0])}:${String(x[2])}`);
}

/** Whether `p` calls at a point of it: not at the points of a call it only passes (cancelled, `skips`). */
function callsAt(p: Line): (x: Pt) => boolean {
  const passed = inCalls(p, p.skips);
  return (x) => !passed(x);
}

/**
 * Whether a highlight's `segments` cover `spot`: a stretch shares time with a
 * segment of its piece (an instant one lies in it); a moment at a station
 * lies in a segment of a piece staying there then (a wait, a standing train;
 * a train only passing it is not there).
 */
export function covers(segments: readonly Segment[], lines: readonly Line[], spot: Spot): boolean {
  if ("piece" in spot) {
    const { piece, from, to } = spot;
    return segments.some(([pi, a, b]) => pi === piece && (from === to ? a <= from && from <= b : a < to && b > from));
  }
  const { station, t } = spot;
  return segments.some(([pi, a, b]) => {
    if (t < a || t > b) return false;
    const line = item(lines, pi),
      calls = callsAt(line);
    return line.pts.some((q, k) => {
      const p = line.pts[k - 1];
      return p?.[2] === station && q[2] === station && p[0] <= t && t <= q[0] && calls(p);
    });
  });
}

/**
 * The stations a highlight's `segments` touch: a call of its piece inside a
 * segment's time, or a stay there sharing time with it. Riding between two
 * stations touches neither, nor passing one (cancelled).
 */
export function stationsOf(segments: readonly Segment[], lines: readonly Line[]): Set<number> {
  const out = new Set<number>();
  for (const [pi, a, b] of segments) {
    const line = item(lines, pi),
      calls = callsAt(line);
    line.pts.forEach((q, k) => {
      const p = line.pts[k - 1];
      // Stryker disable next-line EqualityOperator: a stay touching a segment's end has its call there, counted anyway.
      const near = (a <= q[0] && q[0] <= b) || (p?.[2] === q[2] && p[0] <= b && a <= q[0]);
      if (near && calls(q)) out.add(q[2]);
    });
  }
  return out;
}

/** A stretch of time at a station: waiting, or in a train standing there (`trip`). */
export interface Span {
  from: number;
  to: number;
  trip?: number;
}
/** A listed connection at a station for a stretch of time. */
export interface Presence {
  from: number;
  to: number;
  chain: number;
}

/** A reach highlight: `key` identifies it, `with` are the connections it is about. */
export interface Reach {
  key: string;
  with?: Set<number>;
  segments: Segment[];
  /** Where it starts: reached from there again over the network at another metric's heights. */
  from?: Source;
}

/** A piece as reachability sees it. */
export interface Line {
  kind: Kind;
  warn: boolean;
  trip: number | null;
  pts: readonly Pt[];
  /**
   * Points as (time, station), and the first point of each call it only passes (cancelled), has
   * no departure at (set-down only), or where passengers may not board or leave the train.
   */
  raw: readonly (readonly [number, number])[];
  skips: readonly number[];
  setdowns: readonly number[];
  noBoard: readonly number[];
  noAlight: readonly number[];
  /**
   * A ride's first and last call as positions in its train's calls: where two runs of it meet,
   * the train stands between the first's arrival and the second's departure (as the page's
   * search joins them).
   */
  span?: readonly [number, number] | null;
}
/** A connection: its pieces by index. */
export interface Route {
  pieces: readonly number[];
}

/** Spans ({ from, to }) merged into continuous runs [from, to]; touching ones join. */
export function runsOf(spans: readonly { from: number; to: number }[]): Interval[] {
  return mergeIntervals(spans.map((w): Interval => [w.from, w.to]));
}

/** Intervals merged into sorted, disjoint runs; touching ones join. */
export function mergeIntervals(list: readonly Interval[]): Interval[] {
  const runs: Interval[] = [];
  for (const [a, b] of [...list].sort((x, y) => x[0] - y[0])) {
    const last = runs[runs.length - 1];
    if (last && a <= last[1]) last[1] = Math.max(last[1], b);
    else runs.push([a, b]);
  }
  return runs;
}

/**
 * The spans of a run [from, to] covering the hovered time, clamped into the
 * run. The highlight is the whole run: highlighting only the covering spans
 * made one line look like several waits (Mannheim Hbf until 08:03 before
 * 06:58, until 10:03 after).
 */
export function stayAt<S extends { from: number; to: number }>(
  spans: readonly S[],
  from: number,
  to: number,
  time: number,
  y: number,
  s: number,
): { t: number; here: S[]; pts: Pt[] } {
  const t = Math.min(to, Math.max(from, time));
  const here = spans.filter((w) => w.from <= t && t <= w.to);
  return {
    t,
    here,
    pts: [
      [from, y, s],
      [to, y, s],
    ],
  };
}

/**
 * Stretches reachable through all of several highlights: per piece, the
 * intersection of their time intervals (each list merged, as reach returns
 * them). None for no highlights.
 */
export function intersectReach(segmentLists: readonly (readonly Segment[])[]): Segment[] {
  const maps = segmentLists.map((list) => {
    const m = new Map<number, Interval[]>();
    for (const [pi, a, b] of list) entry(m, pi, () => []).push([a, b]);
    return m;
  });
  const [head, ...rest] = maps;
  if (!head) return [];
  const out: Segment[] = [];
  for (const [pi, first] of head) {
    let cur = first;
    for (const m of rest) {
      const other = m.get(pi);
      if (!other) {
        cur = [];
        break;
      }
      const next: Interval[] = [];
      for (const [a, b] of cur)
        for (const [c, d] of other) {
          const lo = Math.max(a, c),
            hi = Math.min(b, d);
          if (lo <= hi) next.push([lo, hi]);
        }
      cur = next;
    }
    for (const [a, b] of cur) out.push([pi, a, b]);
  }
  return out;
}

/**
 * Where reachability starts: being at stations at times (`at`: both ways;
 * `back`: only arrived there by then; `fwd`: only leaving from then on), or on
 * `ride.trip` (riding on from departure `from`, having ridden up to arrival
 * `until`). Being at a station at a time (`at`) is also being on a train
 * standing there then, and being at a station of `through` is being on any
 * train calling there: on board one rides on (and rode there) whatever the
 * train's rules for boarding and leaving there, as the page's search counts
 * a picked moment or station met by riding through it.
 */
export interface Source {
  at: [station: number, t: number][];
  back?: [station: number, t: number][];
  fwd?: [station: number, t: number][];
  through?: number[];
  ride?: { trip: number; from: number; until: number };
}

/** One train's stop-to-stop stretch (or standing at a stop) of the network, and the listed connections riding it. */
export interface Ride {
  trip: number;
  pts: [Pt, Pt];
  /** The network piece it is part of. */
  piece: number;
  chains: Set<number>;
  /** Whether the train can be boarded at its start (left at its end); false where it only passes, nor boarded where it only sets down, nor, keeping to the rules, where passengers may not. */
  stops: [boolean, boolean];
  /** Whether the train calls at its start (end), whatever its rules: not where it only passes. */
  calls: [boolean, boolean];
}

/**
 * Where hovering a stretch of a train starts: on the train from the
 * stretch's start on (and up to it), and at that station by then, if the
 * train calls there (where it only passes, nothing led onto it there).
 */
export function onStretch(r: Pick<Ride, "trip" | "pts" | "stops">): Source {
  const [[t, , s]] = r.pts;
  return { at: [], back: r.stops[0] ? [[s, t]] : [], ride: { trip: r.trip, from: t, until: t } };
}
/** The plot's network: everything on some connection, and the listed connections in it. */
export interface Network {
  /** Per train and stop-to-stop stretch. */
  rides: Ride[];
  /** Per station: everything flat there (waits, standing trains). */
  stays: Map<number, { y: number; spans: Span[] }>;
  /** Wait pieces of the network. */
  waits: number[];
  /** Walk pieces of the network, with the listed connections walking them. */
  walks: Map<number, Set<number>>;
  /** The listed connections at a station at a time (waiting or in a standing train). */
  chainsAt: (station: number, t: number) => number[];
  /** Per station: every listed connection with a point there (not where it only passes). */
  touching: Map<number, Set<number>>;
  /** Everything reachable from a source, transitively over all rides and walks. */
  reach: (src: Source) => Segment[];
  /**
   * Names what `reach({ at: [[station, t]] })` reaches: two moments at a
   * station alike reach the same.
   */
  moment: (station: number, t: number) => string;
}

// Whether a known time v is at most (at least) t; unknown is neither.
const atMost = (v: number | undefined, t: number): boolean => v !== undefined && v <= t;
const atLeast = (v: number | undefined, t: number): boolean => v !== undefined && v >= t;

type Foot = Map<number, [number, number][]>;
// Earliest arrival (latest departure) per station walking on from (to) x at t.
function early(ea: Map<number, number>, foot: Foot, x: number, t: number): void {
  if (atMost(ea.get(x), t)) return;
  ea.set(x, t);
  for (const [y, d] of foot.get(x) ?? []) early(ea, foot, y, t + d);
}
function late(ld: Map<number, number>, footBack: Foot, x: number, t: number): void {
  if (atLeast(ld.get(x), t)) return;
  ld.set(x, t);
  for (const [y, d] of footBack.get(x) ?? []) late(ld, footBack, y, t - d);
}

const stretchKey = (trip: number, a: Pt, b: Pt): string =>
  `${String(trip)}:${String(a[0])}:${String(a[2])}:${String(b[0])}:${String(b[2])}`;

/**
 * The network's smallest units, each drawn once and used as hover target:
 *   rides: one per train and stop-to-stop stretch of the network's rides,
 *   stays: per station, its waits and standing trains,
 *   walks: per walk.
 * `base` are the network's pieces (everything on some connection within the
 * limits); `chains` the listed connections, which only say who passes where.
 * `restricted`: trains are boarded and left only where passengers may, as
 * the page's search keeps to while its switch says so. `shown`: what the
 * plot draws, if not all of it (show.ts): of `base`'s rides only the
 * stretches these pieces ride, and these pieces' waits and walks in place of
 * `base`'s; null: all of `base`.
 */
export function network(
  pieces: readonly Line[],
  base: readonly number[],
  chains: readonly Route[],
  restricted: boolean,
  shown: readonly number[] | null = null,
): Network {
  const rides = new Map<string, Ride>(),
    waits: number[] = [],
    walks = new Map<number, Set<number>>(),
    stays = new Map<number, { y: number; spans: Span[] }>();
  // A walk by where and when (the listed connections' walks are pieces of their own).
  // Stryker disable next-line StringLiteral: without the separator two walks' keys only meet with times a factor ten apart, never in one plot.
  const walkKey = (p: Line): string => p.pts.map(([t, , s]) => `${String(s)}@${String(t)}`).join(">");
  const walkAt = new Map<string, number>();
  // The rides' stretches drawn (null: all), and the pieces gone through: `base`'s rides, the waits and walks drawn.
  let drawn: Set<string> | null = null;
  let own = base;
  if (shown !== null) {
    drawn = new Set();
    for (const pi of shown) {
      const p = item(pieces, pi);
      if (p.trip !== null)
        for (let k = 1; k < p.pts.length; k++) drawn.add(stretchKey(p.trip, item(p.pts, k - 1), item(p.pts, k)));
    }
    own = [
      ...base.filter((pi) => item(pieces, pi).trip !== null),
      ...shown.filter((pi) => item(pieces, pi).trip === null),
    ];
  }
  // Connections drawn as their own pieces (`shown`) may wait or walk alike: each such wait once, each walk once (the
  // network's own walks are each once already, as the server sends them).
  const waitAt = new Set<string>();
  const stay = (s: number, y: number, span: Span): void => {
    entry(stays, s, () => ({ y, spans: [] })).spans.push(span);
  };
  // Per station, when each train stands there, by trip (on board at a moment there).
  const standing = new Map<number, { trip: number; from: number; to: number }[]>();
  // Runs' last and first points, by train and call position. A run ends where a connection gets
  // off (src/usable.rs joins stretches where any rides through), so never at a stop it only
  // passes.
  const runEnds = new Map<string, { trip: number; at: Pt }>(),
    runStarts = new Map<string, Pt>();
  for (const pi of own) {
    const p = item(pieces, pi);
    // Rides carry their train, waits and walks none.
    if (p.trip !== null) {
      const stops = callsAt(p),
        setsDown = inCalls(p, p.setdowns),
        noBoard = inCalls(p, restricted ? p.noBoard : []),
        noAlight = inCalls(p, restricted ? p.noAlight : []);
      for (let k = 1; k < p.pts.length; k++) {
        const a = item(p.pts, k - 1),
          b = item(p.pts, k);
        const at: [boolean, boolean] = [stops(a) && !setsDown(a) && !noBoard(a), stops(b) && !noAlight(b)];
        const key = stretchKey(p.trip, a, b);
        if (drawn === null || drawn.has(key)) {
          rides.set(key, {
            trip: p.trip,
            pts: [a, b],
            piece: pi,
            chains: new Set(),
            stops: at,
            calls: [stops(a), stops(b)],
          });
          // Passing a stop is no standing there.
          if (a[2] === b[2] && stops(a)) {
            stay(a[2], a[1], { from: a[0], to: b[0], trip: p.trip });
            entry(standing, a[2], () => []).push({ trip: p.trip, from: a[0], to: b[0] });
          }
        }
        // A run's first point, and its last (each stretch's end in turn, the last stays).
        if (p.span) {
          if (k === 1) runStarts.set(`${String(p.trip)}:${String(p.span[0])}`, a);
          runEnds.set(`${String(p.trip)}:${String(p.span[1])}`, { trip: p.trip, at: b });
        }
      }
    } else if (p.kind === "wait") {
      const first = p.pts[0],
        last = p.pts[p.pts.length - 1];
      if (!first || !last) continue;
      const key = `${String(first[2])}@${String(first[0])}-${String(last[0])}`;
      if (drawn !== null && waitAt.has(key)) continue;
      waitAt.add(key);
      waits.push(pi);
      stay(first[2], first[1], { from: first[0], to: last[0] });
    } else if (!walkAt.has(walkKey(p))) {
      walks.set(pi, new Set());
      walkAt.set(walkKey(p), pi);
    }
  }

  // Who of the listed connections passes where.
  const present = new Map<number, Presence[]>(),
    touching = new Map<number, Set<number>>();
  chains.forEach((c, i) => {
    for (const pi of c.pieces) {
      const p = item(pieces, pi);
      const calls = callsAt(p);
      // Passing a station (a cancelled call) is not being there.
      for (const q of p.pts) if (calls(q)) entry(touching, q[2], () => new Set()).add(i);
      if (p.trip !== null) {
        for (let k = 1; k < p.pts.length; k++) {
          const a = item(p.pts, k - 1),
            b = item(p.pts, k);
          rides.get(stretchKey(p.trip, a, b))?.chains.add(i);
          if (a[2] === b[2] && calls(a)) entry(present, a[2], () => []).push({ from: a[0], to: b[0], chain: i });
        }
      } else if (p.kind === "wait") {
        const first = p.pts[0],
          last = p.pts[p.pts.length - 1];
        if (first && last) entry(present, first[2], () => []).push({ from: first[0], to: last[0], chain: i });
      } else {
        const w = walkAt.get(walkKey(p));
        if (w !== undefined) walks.get(w)?.add(i);
      }
    }
  });
  const chainsAt = (station: number, t: number): number[] => [
    ...new Set((present.get(station) ?? []).filter((w) => w.from <= t && t <= w.to).map((w) => w.chain)),
  ];

  // Reachability is transitive over the whole network: stop-to-stop rides
  // (also standing at a stop) and walks, so changing between two trains no
  // listed connection changes between counts too.
  const all = [...rides.values()];
  // Where two runs of a train meet, it stands at their shared call from the first's arrival to
  // the second's departure: no standing stretch holds that. Where that call has no height, the
  // runs end and start at other stations (and nothing changes trains there).
  for (const [key, { trip, at }] of runEnds) {
    const next = runStarts.get(key);
    if (next?.[2] === at[2]) entry(standing, at[2], () => []).push({ trip, from: at[0], to: next[0] });
  }
  // Stretches grouped by departure (latest arrival first, backward).
  const groups = (key: (r: Ride) => number, later: boolean): Ride[][] => {
    const by = new Map<number, Ride[]>();
    for (const r of all) entry(by, key(r), () => []).push(r);
    return [...by].sort((x, y) => (later ? y[0] - x[0] : x[0] - y[0])).map(([, rs]) => rs);
  };
  const byDep = groups((r) => r.pts[0][0], false),
    byArr = groups((r) => r.pts[1][0], true);
  // Walks from (to) a station: where to (from), how long.
  const foot: Foot = new Map(),
    footBack: Foot = new Map();
  for (const pi of walks.keys()) {
    const p = item(pieces, pi);
    const a = p.pts[0],
      b = p.pts[p.pts.length - 1];
    if (!a || !b) continue;
    entry(foot, a[2], () => []).push([b[2], b[0] - a[0]]);
    entry(footBack, b[2], () => []).push([a[2], b[0] - a[0]]);
  }
  // Earliest arrival forward, latest departure backward; what they reach,
  // as stretches of the network's pieces.
  const reach = (src: Source): Segment[] => {
    const ea = new Map<number, number>(),
      ld = new Map<number, number>();
    for (const [s, t] of src.at) {
      early(ea, foot, s, t);
      late(ld, footBack, s, t);
    }
    for (const [s, t] of src.back ?? []) late(ld, footBack, s, t);
    for (const [s, t] of src.fwd ?? []) early(ea, foot, s, t);
    const raw = new Map<number, Interval[]>();
    const add = (pi: number, a: number, b: number): void => {
      entry(raw, pi, () => []).push([a, b]);
    };
    // On a train (since, until) every later (earlier) stretch of it counts.
    // Stretches taking no time (a train standing, squeezed live times) can
    // lead onto others at the same time in any order: such groups repeat
    // until nothing more is reached. On a train, its later (earlier)
    // stretches count from a boarding (alighting) on, also across stretches
    // no connection rides. In time order the last one set is the earliest
    // (latest) that matters: the hovered train's own stretches before (after)
    // its boarding are reached the other way.
    const boarded = new Map<number, number>(src.ride ? [[src.ride.trip, src.ride.from]] : []);
    const alighted = new Map<number, number>(src.ride ? [[src.ride.trip, src.ride.until]] : []);
    // On board where the source is: on a train standing at a station of `at` then (riding on
    // from then, having ridden there by then, as one waiting there does where it lets
    // passengers), or calling at one of `through` (riding on from an arrival there, having ridden
    // to a departure there), whatever it allows there.
    const since = (trip: number, t: number): void => {
      boarded.set(trip, Math.min(boarded.get(trip) ?? Infinity, t));
    };
    const until = (trip: number, t: number): void => {
      alighted.set(trip, Math.max(alighted.get(trip) ?? -Infinity, t));
    };
    const through = new Set(src.through);
    for (const [s, t] of src.at)
      for (const w of standing.get(s) ?? [])
        if (w.from <= t && t <= w.to) {
          since(w.trip, t);
          until(w.trip, t);
        }
    for (const r of all) {
      const [a, b] = r.pts;
      if (r.calls[1] && through.has(b[2])) since(r.trip, b[0]);
      if (r.calls[0] && through.has(a[2])) until(r.trip, a[0]);
    }
    const ahead = new Set<Ride>(),
      behind = new Set<Ride>();
    for (const group of byDep) {
      for (let again = true; again;) {
        again = false;
        for (const r of group) {
          const [a, b] = r.pts;
          const since = boarded.get(r.trip);
          if (
            ahead.has(r) ||
            !(
              (since !== undefined &&
                // Stryker disable next-line ConditionalExpression: a train's stretches before the hovered one end by its start (boarding below), reached backward.
                a[0] >= since) ||
              (r.stops[0] && atMost(ea.get(a[2]), a[0]))
            )
          )
            continue;
          boarded.set(r.trip, a[0]);
          // The picked train standing where it is boarded: being on it there
          // is no getting off to wait for a later one.
          const boarding = src.ride?.trip === r.trip && b[0] <= src.ride.from;
          if (!boarding && r.stops[1]) early(ea, foot, b[2], b[0]);
          ahead.add(r);
          // Stryker disable next-line ConditionalExpression: repeating anyway only costs a pass.
          again ||= b[0] === a[0];
        }
      }
    }
    // Left where one can be by then, or ridden on from where one is aboard (`until`).
    for (const group of byArr) {
      for (let again = true; again;) {
        again = false;
        for (const r of group) {
          const [a, b] = r.pts;
          const until = alighted.get(r.trip);
          if (behind.has(r) || !((until !== undefined && b[0] <= until) || (r.stops[1] && atLeast(ld.get(b[2]), b[0]))))
            continue;
          alighted.set(r.trip, b[0]);
          if (r.stops[0]) late(ld, footBack, a[2], a[0]);
          behind.add(r);
          // Stryker disable next-line ConditionalExpression: repeating anyway only costs a pass.
          again ||= b[0] === a[0];
        }
      }
    }
    for (const r of new Set([...ahead, ...behind])) add(r.piece, r.pts[0][0], r.pts[1][0]);
    // Waits from when one is there on (up to when one has to leave).
    for (const pi of waits) {
      const p = item(pieces, pi);
      const first = p.pts[0],
        last = p.pts[p.pts.length - 1];
      if (!first || !last) continue;
      const [from, , s] = first,
        to = last[0];
      const there = ea.get(s),
        by = ld.get(s);
      if (there !== undefined && to >= there) add(pi, Math.max(from, there), to);
      if (by !== undefined && from <= by) add(pi, from, Math.min(to, by));
    }
    for (const pi of walks.keys()) {
      const p = item(pieces, pi);
      const a = p.pts[0],
        b = p.pts[p.pts.length - 1];
      if (!a || !b) continue;
      if (atMost(ea.get(a[2]), a[0]) || atLeast(ld.get(b[2]), b[0])) add(pi, a[0], b[0]);
    }
    const out: Segment[] = [];
    for (const [pi, list] of raw) for (const [a, b] of mergeIntervals(list)) out.push([pi, a, b]);
    return out;
  };
  // From a moment at a station, reach depends on the moment only through
  // which of these are from (by) when one can be at their station on foot
  // from (to) there: what leaves (rides, walks, ends of waits) and what
  // arrives (rides, walks, starts of waits). Each count changes exactly when
  // one of them does. Only a wait reached in part, from when one can be there
  // (up to when one has to leave) on foot, starts (ends) with the moment.
  const leaving = new Map<number, number[]>(),
    arriving = new Map<number, number[]>();
  const waitsAt = new Map<number, Interval[]>();
  const mark = (m: Map<number, number[]>, s: number, t: number): void => {
    entry(m, s, () => []).push(t);
  };
  for (const {
    pts: [a, b],
  } of all) {
    mark(leaving, a[2], a[0]);
    mark(arriving, b[2], b[0]);
  }
  for (const pi of [...waits, ...walks.keys()]) {
    const p = item(pieces, pi);
    const a = p.pts[0],
      b = p.pts[p.pts.length - 1];
    if (!a || !b) continue;
    const wait = p.kind === "wait";
    mark(leaving, a[2], wait ? b[0] : a[0]);
    mark(arriving, b[2], wait ? a[0] : b[0]);
    if (wait) entry(waitsAt, a[2], () => []).push([a[0], b[0]]);
  }
  const moment = (station: number, t: number): string => {
    const ea = new Map<number, number>(),
      ld = new Map<number, number>();
    early(ea, foot, station, t);
    late(ld, footBack, station, t);
    let ahead = 0,
      behind = 0;
    // Stryker disable next-line AssignmentOperator,EqualityOperator: -n, or all there minus n, tells the same moments apart (where one walks to does not depend on t).
    for (const [x, there] of ea) ahead += (leaving.get(x) ?? []).filter((v) => v >= there).length;
    // Stryker disable next-line AssignmentOperator,EqualityOperator: -n, or all there minus n, tells the same moments apart (where one walks from does not depend on t).
    for (const [x, by] of ld) behind += (arriving.get(x) ?? []).filter((v) => v <= by).length;
    // Cut where the other way does not reach the rest of it.
    const cut =
      [...ea].some(([x, there]) =>
        (waitsAt.get(x) ?? []).some(([from, to]) => from < there && there <= to && !atLeast(ld.get(x), there)),
      ) ||
      [...ld].some(([x, by]) =>
        (waitsAt.get(x) ?? []).some(([from, to]) => from <= by && by < to && !atMost(ea.get(x), by)),
      );
    // Stryker disable next-line StringLiteral: any suffix without "@" tells the same moments apart.
    return `${String(station)}:${String(ahead)}:${String(behind)}${cut ? `@${String(t)}` : ""}`;
  };
  return { rides: all, stays, waits, walks, chainsAt, touching, reach, moment };
}
