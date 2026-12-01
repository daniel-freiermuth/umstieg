// The best connections (none beaten on departure, arrival, changes and worst
// buffer) meeting every need, by McRAPTOR over the drawn network: round k
// boards the k-th train, and walks follow walks, several footpaths in a row
// (to the first train, between trains, after the last one), never from the
// origin straight to the destination nor on from it. Unlike `bestThrough` it
// keeps no path rules (no station twice, no detours): the four criteria rule
// out what those rules would, except where only such a path passes a pick.
// Two rules take their place: never back to the start (the origin, or where
// the first train is boarded), and a change is missed by at most `missedBy`
// from the latest time reached, so that short loops can't add up missed
// changes into catching a train long gone.

import {
  type Call,
  type Connection,
  ENOUGH_BUFFER,
  type Limits,
  type Need,
  type Step,
  type Stretch,
  callsOf,
} from "./best";
import { entry, item } from "./util";

/** A train's run: its calls, the stops it only passes and those it is never boarded at. */
interface Run {
  trip: number;
  calls: Call[];
  skips: ReadonlySet<number>;
  setdowns: ReadonlySet<number>;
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
  rides: number;
  /** Worst change buffer so far, null before a change. */
  slack: number | null;
  /** Needs met so far, a bit each. */
  met: number;
  /**
   * Before the first train, while the times are open: what the walks there meet if the
   * connection leaves at a time. Kept as the one it continues unless a walk adds to it, so
   * that the same instance means the same cues.
   */
  cues: Cues;
  station: number;
  /** Where the first train is boarded (the origin, or where walks from it lead): never come back to. */
  first: number;
  step: Step | null;
  prev: Label | null;
}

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
  met: number;
  /** With forward only, the least remaining time where boarded. */
  bound: number;
}

const capped = (slack: number | null): number => Math.min(slack ?? ENOUGH_BUFFER, ENOUGH_BUFFER);
const covers = (a: number, b: number): boolean => (a & b) === b;

/**
 * `a` is no worse than `b` in anything that matters from here on, and better
 * in one, or equal. Where a picked walk or stay still to come starts or is
 * stood (or is walked to from here: a walk carries the arrival on), only the
 * same arrival will do (`timed`, its bits): a walk starts when the train is
 * left, and a missed change's wait reaches back from the arrival. Elsewhere
 * the earlier arrival does all the later one does: whatever it goes on with
 * gets both there at the same time. Before the first train only the same
 * walks' length (`arr`) and cues will, as a longer walk leaves earlier, maybe
 * within the window where the shorter is past it, and the cues depend on when
 * the connection leaves. And `a` may go on wherever `b` may: it isn't kept
 * from a station `b` may come back to, nor further behind (`now`).
 * How it got here doesn't matter: on foot or by train, a label boards and
 * walks on alike. Weaker, it only prunes less, except that a loop of walks
 * taking no time, come back equal, then walks on for ever (a timeout, tested).
 */
function dominates(a: Label, b: Label, timed: number, origin: number): boolean {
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
    covers(a.met, b.met) &&
    // Stryker disable next-line ConditionalExpression: pruning only where weaker (`false`), as above; stronger (`true`, `!==`) is tested.
    a.cues === b.cues &&
    // Stryker disable next-line ConditionalExpression,LogicalOperator: pruning only where weaker (`false`, `&&`), as above; stronger (`true`) is tested.
    (a.first === origin || a.first === b.first)
  );
}
// Stryker disable all: pruning only: `same` spares a label equal to one kept; sparing more keeps labels the final filter drops, sparing fewer drops one equal to one kept: the same keys found (ties may come as more or fewer of them).
const same = (a: Label, b: Label): boolean =>
  a.dep === b.dep &&
  a.arr === b.arr &&
  a.now === b.now &&
  a.rides === b.rides &&
  capped(a.slack) === capped(b.slack) &&
  a.met === b.met &&
  a.cues === b.cues &&
  a.first === b.first;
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
    list.push({ span: p.span, run: { trip: p.trip, calls, skips: at(p.skips), setdowns: at(p.setdowns) } });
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
        current.run = {
          trip: current.run.trip,
          calls: [...current.run.calls.slice(0, n), joint, ...next.run.calls.slice(1)],
          skips: new Set([...current.run.skips, ...[...next.run.skips].map((k) => k + n)]),
          setdowns: new Set([
            ...[...current.run.setdowns].filter((k) => k !== n),
            ...[...next.run.setdowns].map((k) => k + n),
          ]),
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

export function bestConnections(
  pieces: readonly Stretch[],
  network: readonly number[],
  limits: Limits,
  needs: readonly Need[],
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
  const { origin, destination, missedBy, maxDuration, maxChanges, lowerBound: lb } = limits;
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
    if (bag.some((o) => dominates(o, l, timedFor(l), origin) && !same(o, l))) return false;
    bags.set(
      l.station,
      // Stryker disable next-line MethodExpression,ConditionalExpression,BooleanLiteral: pruning only where weaker (beaten labels left in the bag, or only equal ones dropped): the same keys found; dropping the others (`true`, no `!`) is tested.
      bag.filter((o) => !(dominates(l, o, timedFor(o), origin) && !same(l, o))),
    );
    bags.get(l.station)?.push(l);
    return true;
  };
  const arrived: Label[] = [];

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

  // Walks on from `from`, and on from where they lead: never back to the start (the origin, or
  // where the first train is boarded), nor from the origin straight to the destination
  // (arrivals come after a train), nor on from there. One beaten by or equal to a label kept is
  // dropped, not kept as a tie: a loop of walks taking no time would come back equal for ever.
  const walkOn = (from: readonly Label[]): Label[] => {
    const walked: Label[] = [];
    const on = (l: Label): void => {
      for (const [to, d] of walks.get(l.station) ?? []) {
        const end = l.arr + d;
        if (end > l.dep + maxDuration || to === origin || to === l.first || (to === destination && l.rides === 0))
          continue;
        const label: Label = {
          dep: l.dep,
          arr: end,
          now: Math.max(l.now, end),
          rides: l.rides,
          slack: l.slack,
          ...(l.rides > 0
            ? {
                met: l.met | staying(l.station, l.arr, l.arr) | walking(l.station, to, l.arr) | atStation(to),
                cues: l.cues,
                first: l.first,
              }
            : // Before the first train, `arr` holds the walks' length until it fixes the times:
              // picked walks and stays are cued, and it is boarded where the walks lead.
              { met: l.met | atStation(to), cues: cued(l.cues, l.station, to, l.arr, end), first: to }),
          station: to,
          step: { kind: "walk", from: l.station, to, start: l.arr, end },
          prev: l,
        };
        if (bags.get(to)?.some((o) => dominates(o, label, timedFor(label), origin)) || !keep(label)) continue;
        if (to === destination) arrived.push(label);
        else walked.push(label);
      }
    };
    from.forEach(on);
    for (const l of walked) on(l);
    return walked;
  };

  // Round 0: at the origin, and walked from it, the departure set by the first train.
  const start: Label = {
    dep: 0,
    arr: 0,
    now: 0,
    rides: 0,
    slack: null,
    met: atStation(origin),
    cues: NONE,
    station: origin,
    first: origin,
    step: null,
    prev: null,
  };
  let fresh: Label[] = [start, ...walkOn([start])];

  // Stryker disable next-line ConditionalExpression,EqualityOperator: with nothing fresh a round finds nothing, going on (`true`, `>= 0`) only takes longer; the rounds limit is tested.
  for (let round = 1; round <= maxChanges + 1 && fresh.length > 0; round++) {
    const boarding = new Map<number, Label[]>();
    for (const l of fresh) (boarding.get(l.station) ?? boarding.set(l.station, []).get(l.station))?.push(l);
    const next: Label[] = [];
    for (const run of runs) {
      let aboard: Aboard[] = [];
      run.calls.forEach((c, j) => {
        // Arriving here on the train (nobody is aboard at the first call).
        if (aboard.length) {
          const prev = item(run.calls, j - 1);
          // Arriving before departing means merged data disagrees: no riding on; nor past the
          // travel time limit, nor back through the origin (riding out and back would make a
          // connection leave within the window that really starts later), nor back to where its
          // first train was boarded (the same, after a walk).
          const arr = c.arr;
          if (arr === null || c.station === origin) aboard = [];
          else
            aboard = aboard.filter((a) => arr >= a.boarded && arr <= a.dep + maxDuration && c.station !== a.from.first);
          const passed = run.skips.has(j);
          for (const a of aboard) {
            a.met |= stretch(run.trip, prev, c);
            if (!passed) a.met |= atStation(c.station);
          }
          for (const a of aboard) {
            // Passed stops are never left; with forward only, nor where riding on was no progress.
            if (passed || arr === null) continue;
            if (lb !== null && !((lb[c.station] ?? Infinity) < a.bound)) continue;
            const calls = run.calls.slice(a.board, j + 1);
            // Its ends are never passed stops.
            const step: Step = {
              kind: "ride",
              trip: run.trip,
              calls,
              passes: calls.flatMap((_, k) => (run.skips.has(a.board + k) ? [k] : [])),
            };
            const label: Label = {
              dep: a.dep,
              arr,
              now: Math.max(a.now, arr),
              rides: round,
              slack: a.slack,
              met: a.met,
              cues: NONE,
              station: c.station,
              first: a.from.first,
              step,
              prev: a.from,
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
        if (boarded === null || run.skips.has(j) || run.setdowns.has(j)) return;
        for (const l of boarding.get(c.station) ?? []) {
          let dep: number, now: number, slack: number | null, met: number;
          if (l.rides === 0) {
            // From the origin, or where walks from it lead (`arr` is their length): leaving
            // then, they meet what they cue for that departure.
            const out = boarded - l.arr;
            if (out < limits.from || out > limits.until) continue;
            dep = out;
            now = boarded;
            slack = null;
            met = l.met | (l.cues.get(out) ?? 0);
          } else {
            // Missed by, and the buffer, from the latest time reached: after a loop the arrival
            // here is earlier, but the traveller isn't.
            if (boarded < l.now - missedBy) continue;
            dep = l.dep;
            now = l.now;
            slack = Math.min(l.slack ?? Infinity, boarded - l.now);
            met = l.met | staying(l.station, Math.min(l.arr, boarded), Math.max(l.arr, boarded));
          }
          met |= atStation(c.station);
          const bound = lb === null ? Infinity : (lb[c.station] ?? -Infinity);
          aboard.push({ from: l, board: j, boarded, dep, now, slack, met, bound });
        }
      });
    }
    // Stryker disable next-line MethodExpression: pruning only: labels beaten since go on too, the final filter drops what they add.
    fresh = [...next, ...walkOn(next)].filter((l) => bags.get(l.station)?.includes(l));
  }

  // At the destination: those meeting every need that no other beats, ties all kept.
  const done = (bags.get(destination) ?? []).filter((l) => arrived.includes(l) && covers(l.met, all));
  const key = (l: Label): [number, number, number, number] => [l.dep, l.arr, l.rides, capped(l.slack)];
  const beaten = (b: Label): boolean =>
    done.some((a) => {
      const [x, y] = [key(a), key(b)];
      return x.some((v, k) => v !== y[k]) && x[0] >= y[0] && x[1] <= y[1] && x[2] <= y[2] && x[3] >= y[3];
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
    return { steps, departure: l.dep, arrival: l.arr, changes: l.rides - 1, slack: l.slack };
  }
}
