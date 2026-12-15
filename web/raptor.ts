// The best connections (none beaten on departure, arrival, changes, worst
// buffer and the chance that all changes work, odds.ts) meeting every need,
// by McRAPTOR over the drawn network, within the time box: leaving the
// origin at or after `start`, every arrival on the way
// by `end`. Round k boards the k-th train, as many rounds as find anything new
// (the box bounds the time, not the trains), and walks follow walks, several
// footpaths in a row (to the first train, between trains, after the last one),
// never from the origin straight to the destination nor on from it. It keeps
// no path rules (no station twice, no detours): the five criteria rule out
// what those rules would, except where only such a path passes a pick. Two
// rules close what the criteria leave open: never back to the origin (with no
// change missed, leaving later straight from there beats any loop back, so it
// only prunes; but a change missed back there could catch a train that left
// the origin before the box's start), and a change is missed by at most
// `missedBy` from the latest time reached, so that short loops can't add up
// missed changes into catching a train long gone. As on the server. The list
// and a selection's fallbacks (fallback.ts) both come from it; for fallbacks,
// being back on the plan is a fifth criterion (`plan`, `Back`), and the train
// the change missed is never caught (`missed`): boarded only further on than
// the plan boards it, by its departure there. Trains are boarded and left only
// where passengers may while `Limits.restricted` (the page's switch); the
// server's network holds the stretches either way.

import {
  type Call,
  type Connection,
  ENOUGH_BUFFER,
  type Limits,
  type Need,
  type Ride,
  type Step,
  type Stretch,
  alightAt,
  boardAt,
  callsOf,
} from "./model";
import { oddsOfRisk, readyAfterRide, riskOf } from "./odds";
import { entry, item } from "./util";

/**
 * A train's run: its calls, the stops it only passes, those it is never boarded at, and those
 * passengers may not board it at or leave it at (kept to only while `Limits.restricted`).
 */
interface Run {
  trip: number;
  /** The train starts its run at the run's first call, as a board says. */
  starts: boolean;
  calls: Call[];
  skips: ReadonlySet<number>;
  setdowns: ReadonlySet<number>;
  noBoard: ReadonlySet<number>;
  noAlight: ReadonlySet<number>;
}

/** Per departure from the origin, the picked walks and stays the walks before the first train meet if it leaves then, a bit each. */
type Cues = ReadonlyMap<number, number>;
const NONE: Cues = new Map();

/** How a label got where it is: the step and the label it continues. */
interface Label {
  /** When the connection leaves the origin. */
  dep: number;
  /** When it is here, ready to go on. */
  arr: number;
  /** The latest time reached so far: a train leaving more than `missedBy` before it is gone. */
  now: number;
  /** From when the next change's time to spare counts (odds.ts, `readyAfterRide`). */
  ready: number;
  rides: number;
  /** Worst change buffer so far, null before a change. */
  slack: number | null;
  /** The changes' risk so far (odds.ts, `riskOf`): less is likelier to work. */
  risk: number;
  met: number;
  /**
   * Before the first train, while the times are open: what the walks there meet if the
   * connection leaves at a time. Kept as the one it continues unless a walk adds to it, so
   * that the same instance means the same cues.
   */
  cues: Cues;
  station: number;
  step: Step | null;
  prev: Label | null;
  /** With a plan: on it since a meeting, or null. */
  back: Back | null;
}

/**
 * On the plan (`Start.plan`): from where they met on, the label went as the
 * plan does, standing now where the plan stands before its step `at` (at the
 * destination: its number of steps). Back since the later of `arr`, when the
 * connection was where they met, and `plan`, when the plan traveller was
 * there (on the plan's train: when it arrived there; on its walk: when it
 * sets off, met only if the connection is there by then). Before the first
 * train `arr` counts from the departure, as the label's `arr`. `from`: the
 * plan's step where they met.
 */
interface Back {
  at: number;
  arr: number;
  plan: number;
  from: number;
}
const since = (b: Back): number => Math.max(b.arr, b.plan);

/** On a train: the label it was boarded from and where. */
interface Aboard {
  from: Label;
  /** Position of the boarding call in the run, and the train's departure there. */
  board: number;
  boarded: number;
  /** The connection's departure from the origin, and the latest time reached when boarding. */
  dep: number;
  now: number;
  slack: number | null;
  risk: number;
  met: number;
  /** On the plan if left at a call: that call and how. */
  backs: (readonly [call: number, back: Back])[];
}

/** A worst buffer as the search weighs it: more than enough counts as enough, none (no change) as enough. */
export const capped = (slack: number | null): number => Math.min(slack ?? ENOUGH_BUFFER, ENOUGH_BUFFER);

/**
 * `a` beats `b`: no worse by departure, arrival, changes, worst buffer (more
 * than enough counts as enough) and the chance that all changes work, and
 * better by one. Ties don't beat each other.
 */
export function beats(a: Connection, b: Connection): boolean {
  const [x, y] = [
    [a.departure, a.arrival, a.changes, capped(a.slack), a.odds],
    [b.departure, b.arrival, b.changes, capped(b.slack), b.odds],
  ] as const;
  return x.some((v, k) => v !== y[k]) && x[0] >= y[0] && x[1] <= y[1] && x[2] <= y[2] && x[3] >= y[3] && x[4] >= y[4];
}

/** What a connection of the best ones is kept for: the cards tint these. */
export interface Strengths {
  times: boolean;
  changes: boolean;
  buffer: boolean;
  /** A better chance that every change works. */
  odds: boolean;
}

/**
 * Why `c` is among `best` (the best connections, `c` one of them): against
 * those at least as fast (leaving no earlier, arriving no later; its ties
 * aside). With none, its times; else what it beats some of them on, fewer
 * changes, a bigger worst buffer (more than enough counting as enough) or a
 * better chance that every change works.
 */
export function strengths(c: Connection, best: readonly Connection[]): Strengths {
  const buffer = capped(c.slack);
  const faster = best.filter(
    (d) =>
      d.departure >= c.departure &&
      d.arrival <= c.arrival &&
      (d.departure !== c.departure ||
        d.arrival !== c.arrival ||
        d.changes !== c.changes ||
        capped(d.slack) !== buffer ||
        d.odds !== c.odds),
  );
  return {
    times: faster.length === 0,
    changes: faster.some((d) => d.changes > c.changes),
    buffer: faster.some((d) => capped(d.slack) < buffer),
    odds: faster.some((d) => d.odds < c.odds),
  };
}

const covers = (a: number, b: number): boolean => (a & b) === b;

/**
 * `a` is no worse than `b` in anything that matters from here on, and better
 * in one, or equal. Where a picked walk or stay still to come starts or is
 * stood (or is walked to from here: a walk carries the arrival on), only the
 * same arrival will do (`timed`, its bits): a walk starts when the train is
 * left, and a missed change's wait reaches back from the arrival. Elsewhere
 * the earlier arrival does all the later one does: whatever it goes on with
 * gets both there at the same time. Before the first train only the same
 * walks' length (`arr`) and cues will: the times are open until the first
 * train fixes them, and the cues depend on when the connection leaves. And
 * `a` may go on wherever `b` may: it isn't kept from a
 * station `b` may come back to, nor further behind (`now`), nor readier
 * later for a change (`ready`: its time to spare is no less). How it got here
 * doesn't matter: on foot or by train, a label boards and walks on alike.
 * Weaker, it only prunes less, except that labels coming round a loop (of
 * walks taking no time, or of trains: the rounds run until nothing new) would
 * go on for ever (a timeout).
 * With a plan, `a` is back on it if `b` is, where `b` is, and no later (`backs`).
 */
function dominates(a: Label, b: Label, timed: number): boolean {
  return (
    // Stryker disable next-line ConditionalExpression,EqualityOperator: pruning only where weaker (`false`, `>`): the final filter drops what it keeps (ties may come as more of them); stronger (`true`, `<`) is tested.
    a.dep >= b.dep &&
    // Stryker disable next-line ConditionalExpression,EqualityOperator: pruning only where weaker (`false`, `<`), as above; stronger (`true`, `>`, `!==`, `>=`) is tested.
    (covers(b.met, timed) && b.rides > 0 ? a.arr <= b.arr : a.arr === b.arr) &&
    // Stryker disable next-line ConditionalExpression,EqualityOperator: pruning only where weaker (`false`, `<`), as above; stronger (`true`, `>`) is tested.
    a.now <= b.now &&
    // Stryker disable next-line EqualityOperator: pruning only where weaker (`<`), as above; stronger (`>`) is tested.
    a.rides <= b.rides &&
    // Stryker disable next-line EqualityOperator: pruning only where weaker (`>`), as above; stronger (`<`) is tested.
    capped(a.slack) >= capped(b.slack) &&
    // Stryker disable next-line EqualityOperator: pruning only where weaker (`>`), as above; stronger (`<`) is tested.
    a.risk <= b.risk &&
    // Stryker disable next-line EqualityOperator: pruning only where weaker (`<`), as above; stronger (`>`) is tested.
    a.ready <= b.ready &&
    covers(a.met, b.met) &&
    a.cues === b.cues &&
    backs(a.back, b.back)
  );
}

/**
 * Whatever follows, `a` ends back on plan no later than `b`. Not back, `b`
 * may only get back later than `a`: where `a` is back since, it met the plan
 * no later than the plan stands here and than it is here itself (no later
 * than `b`); leaving the plan, both meet it again as they go on. Each of the
 * two times no later, not only the later of them: before the first train
 * `arr` counts from a departure still open.
 */
// Stryker disable all: pruning only: weaker, labels are kept that the final filter drops; stronger, the random networks' brute force with a plan finds keys missing (tested).
function backs(a: Back | null, b: Back | null): boolean {
  if (b === null) return true;
  if (a?.at !== b.at) return false;
  return a.arr <= b.arr && a.plan <= b.plan;
}
// Stryker restore all
// Stryker disable all: pruning only: `same` spares a label equal to one kept; sparing more keeps labels the final filter drops, sparing fewer drops one equal to one kept: the same keys found (ties may come as more or fewer of them).
const same = (a: Label, b: Label): boolean =>
  a.dep === b.dep &&
  a.arr === b.arr &&
  a.now === b.now &&
  a.ready === b.ready &&
  a.rides === b.rides &&
  capped(a.slack) === capped(b.slack) &&
  a.risk === b.risk &&
  a.met === b.met &&
  a.cues === b.cues &&
  (a.back === b.back ||
    (a.back !== null &&
      b.back !== null &&
      a.back.at === b.back.at &&
      a.back.arr === b.back.arr &&
      a.back.plan === b.back.plan));
// Stryker restore all

/** Runs of one trip meeting at a stop, joined: riding through is staying on, no change. */
function joinedRuns(pieces: readonly Stretch[], network: readonly number[]): Run[] {
  const byTrip = new Map<number, { span: readonly [number, number] | null; run: Run }[]>();
  for (const p of network.map((pi) => item(pieces, pi))) {
    if (p.trip === null) continue;
    const calls = callsOf(p.raw);
    const at = (points: readonly number[]): Set<number> => {
      const out = new Set<number>();
      let call = -1;
      p.raw.forEach(([, s], i) => {
        if (p.raw[i - 1]?.[1] !== s) call++;
        if (points.includes(i)) out.add(call);
      });
      return out;
    };
    const list = byTrip.get(p.trip) ?? [];
    byTrip.set(p.trip, list);
    list.push({
      span: p.span,
      run: {
        trip: p.trip,
        starts: p.starts,
        calls,
        skips: at(p.skips),
        setdowns: at(p.setdowns),
        noBoard: at(p.noBoard),
        noAlight: at(p.noAlight),
      },
    });
  }
  const runs: Run[] = [];
  for (const list of byTrip.values()) {
    list.sort((a, b) => (a.span?.[0] ?? 0) - (b.span?.[0] ?? 0));
    let current: { span: readonly [number, number] | null; run: Run } | null = null;
    for (const next of list) {
      const end = current?.span?.[1];
      if (current && end !== undefined && end === next.span?.[0]) {
        // The shared call: arriving as the first run, leaving as the second.
        const n = current.run.calls.length - 1;
        const joint = { ...item(current.run.calls, n), dep: item(next.run.calls, 0).dep };
        // Positions in the second run, as positions in the joined one.
        const on = (own: ReadonlySet<number>, after: ReadonlySet<number>): Set<number> =>
          new Set([...own, ...[...after].map((k) => k + n)]);
        current.run = {
          trip: current.run.trip,
          starts: current.run.starts,
          calls: [...current.run.calls.slice(0, n), joint, ...next.run.calls.slice(1)],
          skips: on(current.run.skips, next.run.skips),
          setdowns: on(new Set([...current.run.setdowns].filter((k) => k !== n)), next.run.setdowns),
          noBoard: on(current.run.noBoard, next.run.noBoard),
          noAlight: on(current.run.noAlight, next.run.noAlight),
        };
        current.span = [current.span?.[0] ?? 0, next.span[1]];
      } else {
        if (current) runs.push(current.run);
        current = { span: next.span, run: next.run };
      }
    }
    if (current) runs.push(current.run);
  }
  return runs;
}

/**
 * How the search starts: `rideFirst` boards a train right at the origin, no
 * walk to it. With a `plan` (the fallbacks of a change: the connection whose
 * train was missed), being back on it is a fifth criterion: back on plan at
 * t, from t on the connection goes as the plan does to the destination, the
 * same trains and walks through the same stations, t the later of the two
 * arrivals where they meet for good (the connection's and the plan
 * traveller's). Earlier is better, never back worst. Boarding a train of
 * the plan ahead of it, they meet where the plan boards it; after it, where
 * the connection does; a train of the plan left elsewhere than the plan
 * leaves it is no meeting. Taking a walk of the plan, they meet where it
 * starts only if the connection is there by the time the plan traveller sets
 * off on it: being back on plan is being where the plan has the traveller at
 * the plan's time, so one there later just walks on as any connection (to
 * the plan's next train, maybe, and meets it there). Found as
 * `Connection.back`. Changes are missed by at most `missedBy`, as in the
 * list, the plan's too (it was found so). Changes count to the destination,
 * the plan's after the meeting too. `missed`, the plan's train the change
 * missed: never caught, with a walk first or not: never boarded where the
 * plan boards it or at a stop before (a departure no later than that), nor
 * further on as a missed change (there after it left, within `missedBy`).
 * That is catching the missed train, not a fallback. Boarded further on by
 * its departure there, having overtaken it, it is one.
 */
export interface Start {
  rideFirst?: boolean;
  plan?: readonly Step[];
  missed?: Ride;
}

export function bestConnections(
  pieces: readonly Stretch[],
  network: readonly number[],
  limits: Limits,
  needs: readonly Need[],
  { rideFirst = false, plan = [], missed }: Start = {},
): Connection[] {
  const runs = joinedRuns(pieces, network);
  const walks = new Map<number, Map<number, number>>();
  for (const p of network.map((pi) => item(pieces, pi))) {
    if (p.kind !== "walk") continue;
    const [a, b] = [item(p.raw, 0), item(p.raw, p.raw.length - 1)];
    const from = walks.get(a[1]) ?? new Map<number, number>();
    walks.set(a[1], from);
    from.set(b[1], Math.min(from.get(b[1]) ?? Infinity, b[0] - a[0]));
  }
  const { origin, destination, missedBy, minTransfer, restricted } = limits;
  // Whether the train may not be boarded (left) at call `j`, by `rule`: only while keeping to the rules.
  const closed = (rule: ReadonlySet<number>, j: number): boolean => restricted && rule.has(j);
  const bit = (k: number): number => 1 << k;
  const all = (1 << needs.length) - 1;
  // Needs met by being at a station (calling there, walking from or to it), by
  // standing there over a time span, by a train's stretch, by a walk.
  const atStation = (s: number): number =>
    needs.reduce((m, n, k) => (n.kind === "station" && n.station === s ? m | bit(k) : m), 0);
  const staying = (s: number, from: number, to: number): number =>
    needs.reduce((m, n, k) => (n.kind === "stay" && n.station === s && from <= n.at && n.at <= to ? m | bit(k) : m), 0);
  const stretch = (trip: number, a: Call, b: Call): number =>
    needs.reduce(
      (m, n, k) =>
        n.kind === "ride" &&
        n.trip === trip &&
        n.from === a.station &&
        n.at === a.dep &&
        n.to === b.station &&
        n.until === b.arr
          ? m | bit(k)
          : m,
      0,
    );
  const walking = (from: number, to: number, start: number): number =>
    needs.reduce(
      (m, n, k) => (n.kind === "walk" && n.from === from && n.to === to && n.at === start ? m | bit(k) : m),
      0,
    );
  // Per station, the timed picks starting or stood there or at a station walked to from it
  // (walks one after another included): only there does the arrival decide whether they are met.
  const timedAt = new Map<number, number>();
  const walkedFrom = new Map<number, number[]>();
  for (const [from, tos] of walks) for (const to of tos.keys()) entry(walkedFrom, to, () => []).push(from);
  needs.forEach((n, k) => {
    if (n.kind !== "walk" && n.kind !== "stay") return;
    const at = n.kind === "walk" ? n.from : n.station;
    const seen = new Set([at]);
    for (const queue = [at]; queue.length > 0;) {
      const s = item(queue, queue.length - 1);
      queue.pop();
      timedAt.set(s, (timedAt.get(s) ?? 0) | bit(k));
      for (const f of walkedFrom.get(s) ?? []) {
        if (seen.has(f)) continue;
        seen.add(f);
        queue.push(f);
      }
    }
  });
  // Before the first train `dominates` asks for the same walks' length anyway (the times not yet fixed).
  const timedFor = (l: Label): number => timedAt.get(l.station) ?? 0;

  // Every label kept per station, none dominating another.
  const bags = new Map<number, Label[]>();
  const keep = (l: Label): boolean => {
    const bag = bags.get(l.station) ?? [];
    // Stryker disable next-line ConditionalExpression,ArrowFunction,BooleanLiteral: pruning only where weaker (a beaten label kept, or uncounted but walked on from; only equal ones dropped): the same keys found; `true` is tested.
    if (bag.some((o) => dominates(o, l, timedFor(l)) && !same(o, l))) return false;
    bags.set(
      l.station,
      // Stryker disable next-line MethodExpression,ConditionalExpression,BooleanLiteral: pruning only where weaker (beaten labels left in the bag, or only equal ones dropped): the same keys found; dropping the others (`true`, no `!`) is tested.
      bag.filter((o) => !(dominates(l, o, timedFor(o)) && !same(l, o))),
    );
    bags.get(l.station)?.push(l);
    return true;
  };
  const arrived: Label[] = [];
  // A ride on `run` from call `from` to call `to`; its ends are never passed stops.
  const rideOf = (run: Run, from: number, to: number): Step => {
    const calls = run.calls.slice(from, to + 1);
    return {
      kind: "ride",
      trip: run.trip,
      calls,
      passes: calls.flatMap((_, k) => (run.skips.has(from + k) ? [k] : [])),
      // Never boarded there: set down only, or, keeping to the rules, no boarding allowed.
      setdowns: calls.flatMap((_, k) => (run.setdowns.has(from + k) || closed(run.noBoard, from + k) ? [k] : [])),
      starts: run.starts && from === 0,
    };
  };

  // The plan: when its traveller is where its step `k` starts (at its end, the destination).
  const planAt = plan.flatMap((s, k) => [
    ...(k === 0 ? [s.kind === "walk" ? s.start : boardAt(s)] : []),
    s.kind === "walk" ? s.end : alightAt(s),
  ]);
  // Walking from `l` to `to`: still on the plan if it walks so next, met here if it walks so
  // from here, there `at` no later than the plan traveller sets off on that walk, else off it.
  // Before the first train the times are open (`at` -Infinity): whether it was there in time is
  // told once the departure is fixed (`plan` is when the plan sets off).
  const walkBack = (l: Label, to: number, at: number): Back | null => {
    const walksOn = (k: number): boolean => {
      const s = plan[k];
      // Stryker disable next-line ConditionalExpression: the plan walks from a station once (no station twice), so a walk elsewhere from there taken for it (`true`) only stands where no step of the plan starts: the next walk or train is off the plan again, and only labels as back keep it (pruning less).
      return s?.kind === "walk" && s.from === l.station && s.to === to;
    };
    if (l.back && walksOn(l.back.at)) return { ...l.back, at: l.back.at + 1 };
    const k = plan.findIndex((_, k) => walksOn(k));
    const s = plan[k];
    return s?.kind === "walk" && at <= s.start ? { at: k + 1, arr: l.arr, plan: s.start, from: k } : null;
  };
  // The plan's rides on each run: its step, and the calls where the plan boards and leaves it,
  // each told apart by station and time (a train comes back to a station only later). Where it
  // leaves isn't in the run (-1): no way back on it. Where it boards isn't (-1): the run starts
  // after it, so it is boarded after the plan did.
  const legs = runs.map((run) =>
    plan.flatMap((s, k) => {
      if (s.kind !== "ride" || s.trip !== run.trip) return [];
      const [a, b] = [item(s.calls, 0), item(s.calls, s.calls.length - 1)];
      const on = run.calls.findIndex((c) => c.station === a.station && c.dep === a.dep);
      const off = run.calls.findIndex((c) => c.station === b.station && c.arr === b.arr);
      return [{ k, on, off }];
    }),
  );
  // Boarding `run` at call `j`, there since `here`, on the plan as `kept` (times fixed): on the
  // plan if left where it leaves one of its rides (never if that is `j` or before, or -1: a
  // train is left after it is boarded), met where both are on it.
  const boardBacks = (
    run: Run,
    rides: readonly { k: number; on: number; off: number }[],
    j: number,
    here: number,
    kept: Back | null,
  ): (readonly [call: number, back: Back])[] =>
    rides.flatMap(({ k, on, off }) => {
      const met: Back =
        j === on
          ? kept?.at === k
            ? kept
            : { at: k, arr: here, plan: item(planAt, k), from: k }
          : // Stryker disable next-line EqualityOperator: `j === on` is taken above.
            j < on
            ? // Ahead of the plan: met where it boards, both arriving there.
              { at: k, arr: item(run.calls, on).arr ?? here, plan: item(planAt, k), from: k }
            : // After the plan boarded it: met here, the plan traveller arriving on it.
              { at: k, arr: here, plan: item(run.calls, j).arr ?? here, from: k };
      return [[off, { ...met, at: k + 1 }] as const];
    });

  // Before the first train the times are open: a walk `start` to `end` after leaving the origin
  // meets a picked walk, or a stay where it leads, only if the connection leaves at the right
  // time. A cue already there keeps the cues as they are.
  const cue = (cues: Cues, at: number, b: number): Cues =>
    covers(cues.get(at) ?? 0, b) ? cues : new Map(cues).set(at, (cues.get(at) ?? 0) | b);
  const cued = (cues: Cues, from: number, to: number, start: number, end: number): Cues =>
    needs.reduce((c, n, k) => {
      if (n.kind === "walk" && n.from === from && n.to === to) return cue(c, n.at - start, bit(k));
      if (n.kind === "stay" && n.station === to) return cue(c, n.at - end, bit(k));
      return c;
    }, cues);

  // Walks on from `from`, and on from where they lead: never back to the origin, nor from the
  // origin straight to the destination (arrivals come after a train), nor on from there. One
  // beaten by or equal to a label kept is dropped, not kept as a tie: a loop of walks taking no
  // time would come back equal for ever.
  const walkOn = (from: readonly Label[]): Label[] => {
    const walked: Label[] = [];
    const on = (l: Label): void => {
      for (const [to, d] of walks.get(l.station) ?? []) {
        const end = l.arr + d;
        // Before the first train `arr` is the walks' length, no later than when they really end.
        if (end > limits.end || to === origin || (to === destination && l.rides === 0)) continue;
        const label: Label = {
          dep: l.dep,
          arr: end,
          now: Math.max(l.now, end),
          ready: Math.max(l.ready, end),
          rides: l.rides,
          slack: l.slack,
          risk: l.risk,
          ...(l.rides > 0
            ? {
                met: l.met | staying(l.station, l.arr, l.arr) | walking(l.station, to, l.arr) | atStation(to),
                cues: l.cues,
                back: walkBack(l, to, l.arr),
              }
            : // Before the first train, `arr` holds the walks' length until it fixes the times:
              // picked walks and stays are cued, a walk of the plan met in time told at boarding.
              {
                met: l.met | atStation(to),
                cues: cued(l.cues, l.station, to, l.arr, end),
                back: walkBack(l, to, -Infinity),
              }),
          station: to,
          step: { kind: "walk", from: l.station, to, start: l.arr, end },
          prev: l,
        };
        if (bags.get(to)?.some((o) => dominates(o, label, timedFor(label))) || !keep(label)) continue;
        if (to === destination) arrived.push(label);
        else walked.push(label);
      }
    };
    from.forEach(on);
    for (const l of walked) on(l);
    return walked;
  };

  // Round 0: at the origin, and walked from it (unless the first train is boarded right there),
  // the departure set by the first train. Only so are those boarding there the best among
  // themselves: one walking first never beats them away.
  const start: Label = {
    dep: 0,
    arr: 0,
    now: 0,
    ready: 0,
    rides: 0,
    slack: null,
    risk: 0,
    met: atStation(origin),
    cues: NONE,
    station: origin,
    step: null,
    prev: null,
    back: null,
  };
  let fresh: Label[] = rideFirst ? [start] : [start, ...walkOn([start])];

  // Rounds until nothing new: a label with more trains is kept only where it is better in
  // something else, and there are only so many times, buffers and picks.
  for (let round = 1; fresh.length > 0; round++) {
    const boarding = new Map<number, Label[]>();
    for (const l of fresh) (boarding.get(l.station) ?? boarding.set(l.station, []).get(l.station))?.push(l);
    const next: Label[] = [];
    for (const [r, run] of runs.entries()) {
      let aboard: Aboard[] = [];
      const onPlan = item(legs, r);
      run.calls.forEach((c, j) => {
        // Arriving here on the train (nobody is aboard at the first call).
        if (aboard.length) {
          const prev = item(run.calls, j - 1);
          // Arriving before departing means merged data disagrees: no riding on; nor past the
          // box's end, nor back through the origin.
          const arr = c.arr;
          if (arr === null || c.station === origin) aboard = [];
          else aboard = aboard.filter((a) => arr >= a.boarded && arr <= limits.end);
          const passed = run.skips.has(j);
          for (const a of aboard) {
            a.met |= stretch(run.trip, prev, c);
            if (!passed) a.met |= atStation(c.station);
          }
          for (const a of aboard) {
            // Passed stops are never left, nor, keeping to the rules, those passengers may not
            // leave the train at.
            if (passed || arr === null || closed(run.noAlight, j)) continue;
            const step = rideOf(run, a.board, j);
            const back = a.backs.find(([call]) => call === j)?.[1] ?? null;
            const label: Label = {
              dep: a.dep,
              arr,
              now: Math.max(a.now, arr),
              ready: readyAfterRide(Math.max(a.now, arr), arr, minTransfer),
              rides: round,
              slack: a.slack,
              risk: a.risk,
              met: a.met,
              cues: NONE,
              station: c.station,
              step,
              prev: a.from,
              back,
            };
            if (!keep(label)) continue;
            if (c.station === destination) arrived.push(label);
            else next.push(label);
          }
          // Staying on: standing here.
          if (!passed && arr !== null && c.dep !== null)
            for (const a of aboard) a.met |= staying(c.station, arr, c.dep);
        }
        // Boarding here.
        const boarded = c.dep;
        if (boarded === null || run.skips.has(j) || run.setdowns.has(j) || closed(run.noBoard, j)) return;
        for (const l of boarding.get(c.station) ?? []) {
          let dep: number, now: number, slack: number | null, risk: number;
          let met: number, here: number, kept: Back | null;
          if (l.rides === 0) {
            // From the origin, or where walks from it lead (`arr` is their length): leaving
            // then, they meet what they cue for that departure.
            const out = boarded - l.arr;
            if (out < limits.start) continue;
            dep = out;
            now = boarded;
            slack = null;
            risk = 0;
            met = l.met | (l.cues.get(out) ?? 0);
            // On the plan since walks before it: their times now fixed, met only if at the
            // plan's walk by the time the plan sets off on it.
            here = boarded;
            const there = out + (l.back?.arr ?? 0);
            kept = l.back && there <= l.back.plan ? { ...l.back, arr: there } : null;
          } else {
            // Missed by, and the buffer, from the latest time reached: after a loop the arrival
            // here is earlier, but the traveller isn't.
            if (boarded < l.now - missedBy) continue;
            dep = l.dep;
            now = l.now;
            slack = Math.min(l.slack ?? Infinity, boarded - l.now);
            // Onto a train starting here, its delay is that of leaving; else of arriving too.
            risk = l.risk + riskOf(boarded - l.ready, run.starts && j === 0);
            met = l.met | staying(l.station, Math.min(l.arr, boarded), Math.max(l.arr, boarded));
            here = l.arr;
            kept = l.back;
          }
          // The missed train is never caught: boarded only further on than the plan boards it,
          // and there by its departure (having overtaken it; a first train always is).
          if (missed?.trip === run.trip && (boarded <= boardAt(missed) || boarded < now)) continue;
          met |= atStation(c.station);
          const backs = boardBacks(run, onPlan, j, here, kept);
          aboard.push({ from: l, board: j, boarded, dep, now, slack, risk, met, backs });
        }
      });
    }
    // Stryker disable next-line MethodExpression: pruning only: labels beaten since go on too, the final filter drops what they add.
    fresh = [...next, ...walkOn(next)].filter((l) => bags.get(l.station)?.includes(l));
  }

  // At the destination: those meeting every need that no other beats, ties all kept. With a
  // plan, back on it since when (never: Infinity) is a criterion too.
  const done = (bags.get(destination) ?? []).filter((l) => arrived.includes(l) && covers(l.met, all));
  const backSince = (l: Label): number => (l.back?.at === plan.length ? since(l.back) : Infinity);
  const key = (l: Label): [number, number, number, number, number, number] => [
    l.dep,
    l.arr,
    l.rides,
    capped(l.slack),
    backSince(l),
    l.risk,
  ];
  const beaten = (b: Label): boolean =>
    done.some((a) => {
      const [x, y] = [key(a), key(b)];
      return (
        x.some((v, k) => v !== y[k]) &&
        x[0] >= y[0] &&
        x[1] <= y[1] &&
        x[2] <= y[2] &&
        x[3] >= y[3] &&
        x[4] <= y[4] &&
        x[5] <= y[5]
      );
    });
  const found = done.filter((l) => !beaten(l)).map((l) => connection(l));
  found.sort((a, b) => b.departure - a.departure || a.arrival - b.arrival);
  return found;

  function connection(l: Label): Connection {
    const steps: Step[] = [];
    for (let at: Label | null = l; at?.step; at = at.prev) steps.unshift(at.step);
    // Walks before the first train were drawn from 0 until it fixed the times: they start
    // when the connection leaves, one after another.
    for (const [i, s] of steps.entries()) {
      if (s.kind === "ride") break;
      steps[i] = { ...s, start: l.dep + s.start, end: l.dep + s.end };
    }
    // From the meeting on it takes the plan's steps: as many as the plan has from there.
    const back =
      l.back?.at === plan.length ? { since: since(l.back), step: steps.length - plan.length + l.back.from } : null;
    return {
      steps,
      departure: l.dep,
      arrival: l.arr,
      changes: l.rides - 1,
      slack: l.slack,
      odds: oddsOfRisk(l.risk),
      ...(back && { back }),
    };
  }
}
