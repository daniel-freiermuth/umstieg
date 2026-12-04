// What to do when a change is missed, for connections the page found itself:
// the connections from the change that no other beats, found by the page's
// search (raptor.ts) over the network the server sends (src/fallback.rs),
// which holds the stretches of every fallback of every change on it.

import { type Connection, type Limits, type Ride, type Step, type Stretch, boardAt } from "./model";
import { type Clock, type Drawn, duration, piecesOf, route, signature } from "./connections";
import { bestConnections, noWorse } from "./raptor";
import { item } from "./util";

/** How long after a missed train fallbacks may leave, and how they're bounded. */
export const WINDOW = 2 * 60 * 60e3;
const EXTRA = 60 * 60e3;

/**
 * A change of a connection: where the train arrived and when the traveller is
 * there, the next departure, when one is ready for it. Times count from the
 * latest time reached, train arrivals and walk ends (after a loop an arrival
 * is earlier, but the traveller isn't), as McRAPTOR's and the route line's.
 */
export interface Transfer {
  station: number;
  arrival: number;
  departure: number;
  ready: number;
}

/** A connection's changes, in order (a walk between trains moves `ready` to its end). */
export function transfers(c: { readonly steps: readonly Step[] }): Transfer[] {
  const out: Transfer[] = [];
  let arrived: [station: number, at: number] | null = null;
  let now = -Infinity;
  for (const s of c.steps) {
    if (s.kind === "walk") {
      now = Math.max(now, s.end);
      continue;
    }
    const board = item(s.calls, 0),
      alight = item(s.calls, s.calls.length - 1);
    if (arrived !== null && board.dep !== null)
      out.push({ station: arrived[0], arrival: arrived[1], departure: board.dep, ready: now });
    // The search alights only where trains arrive.
    if (alight.arr !== null) now = Math.max(now, alight.arr);
    arrived = [alight.station, now];
  }
  return out;
}

/** A fallback as the page shows it: the line, its pieces, and when it lands. */
export interface Alternative {
  /** Where the change is missed. */
  station: number;
  line: string;
  pieces: Drawn[];
  /** Arrival at the destination. */
  lands: number;
  /** A change of it is missed (by up to the limit): it works only if a train waits. */
  missed: boolean;
}

/** What the fallbacks are searched over, and how they are written. */
export interface Ground {
  pieces: readonly Stretch[];
  network: readonly number[];
  limits: Limits;
  names: readonly string[];
  trips: readonly string[];
  clock: Clock;
}

/**
 * Fallbacks of the connections the page finds itself, one per change: the
 * candidates per (station, earliest departure) found once.
 */
export class Fallbacks {
  private readonly cache = new Map<string, Connection[]>();
  constructor(private readonly ground: Ground) {}

  /**
   * The best connections from `station` within the window after the
   * `missed` train, with any number of changes (the criteria prefer fewer),
   * missed by up to the search's `missedBy` as the list's, at most an hour
   * above the fastest from there (also walking first, as the server bounds
   * the network it sends; with every change made, only if there is none with
   * missed ones, as the list's), being back on the `plan` (and since when) a
   * criterion too, never catching the missed train (the fastest neither:
   * one never listed bounds nothing); with `rideFirst`, the best of those
   * boarding a train right there.
   */
  private candidates(station: number, missed: Ride, ready: number, plan: Connection, rideFirst = false): Connection[] {
    const after = Math.max(boardAt(missed) + 60e3, ready);
    // Stryker disable next-line StringLiteral: one plan asks for one station and time either way only (its change station, or where its next train leaves after a walk), so the marker never parts two keys the plan's signature doesn't; it names what the search depends on.
    const key = `${String(station)}@${String(after)}${rideFirst ? " ride" : ""} ${signature(plan.steps)}`;
    const known = this.cache.get(key);
    if (known) return known;
    const g = this.ground;
    const limits: Limits = {
      ...g.limits,
      origin: station,
      from: after,
      until: after + WINDOW,
      maxDuration: Infinity,
      maxChanges: Infinity,
      lowerBound: null,
    };
    // The fastest is among the best: whatever beats it is as fast. Missed
    // changes count only when nothing else works, as for the list's limit
    // (`fastest_with` in src/reach.rs): a missed one never makes it tighter
    // (with no missed-by, the second search finds nothing again).
    const fastestWith = (missedBy: number): number =>
      Math.min(
        ...bestConnections(g.pieces, g.network, { ...limits, missedBy }, [], { missed }).map(
          (c) => c.arrival - c.departure,
        ),
      );
    const made = fastestWith(0);
    const fastest = made === Infinity ? fastestWith(limits.missedBy) : made;
    const found = bestConnections(g.pieces, g.network, { ...limits, maxDuration: fastest + EXTRA }, [], {
      rideFirst,
      plan: plan.steps,
      missed,
    });
    // Stryker disable next-line all: a cache, the same found without it.
    this.cache.set(key, found);
    return found;
  }

  /**
   * Every fallback if the train after change `change` of `plan` is missed:
   * from each place the traveller may be, none beaten by another on
   * departure, arrival, changes and worst buffer (as the list's) and on when
   * it is back on the plan (going as it does from there to the destination;
   * never is worst), all counted to the destination, so the next good train
   * and the latest that still works are there, not variants of the best one
   * a traveller who just missed a train easily misses too, and one back on
   * the plan early is there next to one landing earlier on its own. As the
   * list: those making every change first, then those missing one; each the
   * earliest back on the plan first (never last), then by arrival, changes
   * and the bigger buffer.
   */
  forChange(plan: Connection, change: number): Alternative[] {
    const g = this.ground;
    const t = item(transfers(plan), change);
    // From where the train arrived, from the arrival on: after a change with a
    // walk, fallbacks walk there too, or elsewhere. And from where the missed
    // train left, once walked there: a walk starting there counts only from after the missed
    // departure, but the traveller already stands there, and may leave right after it.
    // Two travellers, so neither's fallbacks beat the other's: one leaving the
    // second place later may be out of reach from the first.
    const missed = item(
      plan.steps.filter((s) => s.kind === "ride"),
      change + 1,
    );
    let found = this.candidates(t.station, missed, t.arrival, plan);
    const boardsAt = item(missed.calls, 0).station;
    if (boardsAt !== t.station) {
      // From there, only what boards a train right there, searched so (a
      // walk first, beating it, would be shown as one from there), and
      // doesn't come back for what one listed from where the train arrived
      // beats or equals: whatever it beats, the listed one beats too.
      const fromBoarding = this.candidates(boardsAt, missed, t.ready, plan, true).filter(
        (c) => !ridesBack(c, found, t.station),
      );
      found = once([...found, ...fromBoarding]);
    }
    const ranked = found.map((c) => {
      const { back, changes, slack, lands } = standing(c);
      // A first train from where the missed one left is named with its station.
      const line = route(c, g.names, g.trips, g.limits.minTransfer, g.clock, back, t.station);
      return { c, back, changes, slack, lands, line, missed: slack < 0, since: c.back?.since ?? Infinity };
    });
    // No line comes twice: `once` keeps one of copies, and each is written to where it is back on
    // the plan, which it then rides as booked.
    ranked.sort(
      (a, b) =>
        Number(a.missed) - Number(b.missed) ||
        a.since - b.since ||
        a.lands - b.lands ||
        a.changes - b.changes ||
        b.slack - a.slack ||
        byText(a.line, b.line),
    );
    return ranked.map((r) => {
      // Drawn from the missed departure on, or, for a missed change, from when
      // the traveller is where the fallback starts: where the train arrived from
      // the arrival, where the missed train left once walked there.
      const first = r.c.steps[0];
      const there = first?.kind === "ride" && item(first.calls, 0).station !== t.station ? t.ready : t.arrival;
      const since = Math.max(t.departure, there);
      return {
        station: t.station,
        line: r.line,
        lands: r.lands,
        missed: r.missed,
        pieces: piecesOf(r.c, g.names, g.trips, g.limits.minTransfer, g.clock, {
          start: [t.station, since],
          until: r.back,
        }),
      };
    });
  }
}

/** The same trains and walks, as the server's steps: a walk whenever it is taken (rides keep their calls' times). */
const way = (steps: readonly Step[]): string => signature(steps.map((s) => ({ ...s, start: 0, end: 0 })));

/**
 * Whether `c` goes on, where it is at `at` (where the train arrived), as no
 * better than one of the `listed` connections from there (`noWorse`): after
 * a step ending there (ridden or walked back), and at a stop there of any of
 * its trains, the first too (someone there could board it there). Whatever
 * it beats, the listed one beats too, and it is reachable from there: it
 * leaves no earlier. Elsewhere none is compared: someone at `at` may not
 * reach that place in time, nor one going on from there reach `at`; nor
 * where a train only passes `at` (cancelled there): none gets off or on
 * there. A listed copy of `c` boarded at `at` without a walk (its first
 * train, the same after it) is `c` itself going on, not another: `once`
 * keeps one of them, boarded where the train calls first. A copy walked to
 * is compared: `once` keeps it as its own.
 */
function ridesBack(c: Connection, listed: readonly Connection[], at: number): boolean {
  const own = firstTrain(c)?.key;
  const others = listed.filter((l) => {
    const f = firstTrain(l);
    return f?.key !== own || f?.walked !== false;
  });
  const beaten = (steps: readonly Step[]): boolean => {
    const on = goingOn(c, steps);
    return on !== null && others.some((l) => noWorse(l, on));
  };
  return c.steps.some((s, i) => {
    const rest = c.steps.slice(i + 1);
    if (s.kind === "walk") return s.to === at && beaten(rest);
    const through = s.calls
      .slice(1, -1)
      .some(
        (x, k) =>
          x.station === at && !s.passes.includes(k + 1) && beaten([{ ...s, calls: s.calls.slice(k + 1) }, ...rest]),
      );
    return through || (item(s.calls, s.calls.length - 1).station === at && beaten(rest));
  });
}

/**
 * `c` going on with its last `steps`, counted as the search counts one from
 * where they start: walks before the first train start when it leaves, the
 * changes and buffers theirs, landing and back on the plan as `c`. Null
 * without a train: the search lists none.
 */
function goingOn(c: Connection, steps: readonly Step[]): Omit<Connection, "steps"> | null {
  const first = steps.findIndex((s) => s.kind === "ride");
  const ride = steps[first];
  if (ride?.kind !== "ride") return null;
  const walking = steps.slice(0, first).reduce((t, s) => t + (s.kind === "walk" ? s.end - s.start : 0), 0);
  return {
    departure: boardAt(ride) - walking,
    arrival: c.arrival,
    changes: steps.filter((s) => s.kind === "ride").length - 1,
    // None without a change: Infinity, as much as enough, as null.
    slack: Math.min(...transfers({ steps }).map((x) => x.departure - x.ready)),
    ...(c.back && { back: c.back }),
  };
}

/**
 * `c` from its first train on: the train, where it is left and all after
 * it (the same for copies of one connection); how many calls it is ridden
 * (of the same train left at the same call, the more, the earlier boarded);
 * whether it is walked to. Null without a train.
 */
function firstTrain(c: Connection): { key: string; board: number; walked: boolean } | null {
  const first = c.steps.findIndex((s) => s.kind === "ride");
  const ride = c.steps[first];
  if (ride?.kind !== "ride") return null;
  const end = item(ride.calls, ride.calls.length - 1);
  const key = `${String(ride.trip)}>${String(end.station)}@${String(end.arr)} ${way(c.steps.slice(first + 1))}`;
  return { key, board: ride.calls.length, walked: first > 0 };
}

/**
 * Each fallback once: the same connection from its first train on, boarded
 * without a walk, is one fallback, boarded where it calls first. Walked to,
 * it is one of its own, unless also boarded at that call without a walk.
 */
function once(found: readonly Connection[]): Connection[] {
  const copies = found.flatMap((c) => {
    const f = firstTrain(c);
    return f ? [{ c, ...f }] : [];
  });
  // Earliest boarding first: of the copies in a slot, the first stays.
  copies.sort((a, b) => b.board - a.board);
  const direct = new Set(copies.filter((x) => !x.walked).map((x) => `${x.key}|${String(x.board)}`));
  const slots = new Set<string>();
  return copies
    .filter((x) => {
      const slot = x.walked ? `${x.key}|${String(x.board)}` : x.key;
      if (slots.has(slot) || (x.walked && direct.has(slot))) return false;
      slots.add(slot);
      return true;
    })
    .map((x) => x.c);
}

/**
 * How a fallback ranks: its changes and worst buffer to the destination, and
 * when it lands (its arrival); and the step (a train or a walk) from which it
 * is back on the plan (if any), up to which it is written and drawn.
 */
export function standing(c: Connection): { back: number | null; changes: number; slack: number; lands: number } {
  // None without a change: all alike then.
  const slack = Math.min(...transfers(c).map((x) => x.departure - x.ready));
  return { back: c.back?.step ?? null, changes: c.changes, slack, lands: c.arrival };
}

/** Text order as the server's (by code point), for ties. */
export const byText = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);

/** "13:40 CET (+59m)": when a fallback lands, and how much later than planned. */
export const arrive = (lands: number, planned: number, clock: Clock): string =>
  `${clock(lands)} (+${duration(Math.max(0, lands - planned))})`;

/**
 * Fallbacks as lines: those making every change first, then those missing
 * one under `label`, once, each part in the order given. Fallbacks of
 * several changes (a wait several changes share) come together, so their
 * order alone doesn't put the missed ones last.
 */
export const fallbackLines = (
  fallbacks: readonly { line: string; arrive: string; missed: boolean }[],
  label: string,
  line: (text: string, label: boolean) => string,
): string => {
  const missed = fallbacks.filter((f) => f.missed);
  const text = (f: { line: string; arrive: string }): string => line(`• ${f.line} · arrive ${f.arrive}`, false);
  return (
    fallbacks
      .filter((f) => !f.missed)
      .map(text)
      .join("") + (missed.length > 0 ? line(label, true) + missed.map(text).join("") : "")
  );
};
