// What to do when a change is missed, for connections the page found itself:
// the connections from the change that no other beats, found by the page's
// search (raptor.ts) over the network the server sends (src/fallback.rs),
// which holds the stretches of every fallback of every change on it.

import { type Connection, type Limits, type Ride, type Step, type Stretch, boardAt } from "./model";
import { type Clock, type Drawn, duration, piecesOf, route, signature } from "./connections";
import { bestConnections } from "./raptor";
import { item } from "./util";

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
  /** The fallback itself, to the destination (the timeline's bar draws it). */
  connection: Connection;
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
   * The best connections from `station` after the `missed` train, with any
   * number of changes (the criteria prefer fewer), missed by up to the
   * search's `missedBy` as the list's, in the main search's box from there:
   * arriving by its tolerance after the earliest arrival from there (also
   * walking first, as the server bounds the network it sends; with every
   * change made, only if there is none with missed ones, as the list's),
   * being back on the `plan` (and since when) a criterion too, never
   * catching the missed train (the earliest neither: one never listed
   * bounds nothing); with `rideFirst`, the best of those boarding a train
   * right there. Trains are boarded and left only where passengers may if
   * the limits say so (`restricted`, the page's switch), the earliest too,
   * as the server builds the boxes (src/reach.rs).
   */
  private candidates(station: number, missed: Ride, ready: number, plan: Connection, rideFirst = false): Connection[] {
    const after = Math.max(boardAt(missed) + 60e3, ready);
    // Stryker disable next-line StringLiteral: one plan asks for one station and time either way only (its change station, or where its next train leaves after a walk), so the marker never parts two keys the plan's signature doesn't; it names what the search depends on.
    const key = `${String(station)}@${String(after)}${rideFirst ? " ride" : ""} ${signature(plan.steps)}`;
    const known = this.cache.get(key);
    if (known) return known;
    const g = this.ground;
    const limits: Limits = { ...g.limits, origin: station, start: after, end: Infinity };
    // The earliest arrival is among the best: whatever beats it arrives as early. Missed
    // changes count only when nothing else works, as for the list's box
    // (`pivot_with` in src/reach.rs): a missed one never makes it tighter
    // (with no missed-by, the second search finds nothing again).
    const earliestWith = (missedBy: number): number =>
      Math.min(...bestConnections(g.pieces, g.network, { ...limits, missedBy }, [], { missed }).map((c) => c.arrival));
    const made = earliestWith(0);
    const earliest = made === Infinity ? earliestWith(limits.missedBy) : made;
    const found = bestConnections(g.pieces, g.network, { ...limits, end: earliest + g.limits.extra }, [], {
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
      // walk first, beating it, would be shown as one from there), and is
      // never where the train arrived.
      const fromBoarding = this.candidates(boardsAt, missed, t.ready, plan, true).filter((c) => !isAt(c, t.station));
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
        connection: r.c,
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
 * Whether `c`, a fallback from where the next train leaves, is at `at`
 * (where the train arrived) where a traveller could choose: where a train
 * of it can be boarded there (boarded there, ridden through or left there),
 * or a walk of it leaves from there (after getting off there, set-down only
 * too, or walking there); the first train too. Not where a train only
 * passes `at` (cancelled there) or only sets down there, nor, while the
 * search keeps to the restrictions, where passengers may not board it (both
 * in the step's `setdowns`): none boards it there. There, its rest from
 * there was a candidate from `at`, so something no worse is listed from
 * there, and that beats `c`: it leaves later, lands the same, with no more
 * changes and no smaller buffer. Unless the rest
 * lands past the box from `at` (whose end is no later than the box's from
 * here): such a detour is dropped too.
 */
function isAt(c: Connection, at: number): boolean {
  return c.steps.some((s) =>
    s.kind === "walk"
      ? s.from === at
      : s.calls.some((x, k) => x.station === at && !s.passes.includes(k) && !s.setdowns.includes(k)),
  );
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
 * Copies come from the two places: a train boarded where the train arrived
 * and, calling where the next one leaves after, boarded there too (`isAt`
 * keeps that copy: it calls at the arrival station only before), and one
 * walked to where the next train leaves from where the train arrived and
 * boarded right there.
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
export const fallbackLines = <T>(
  fallbacks: readonly { line: string; arrive: string; missed: boolean }[],
  label: string,
  line: (text: string, label: boolean) => T,
): T[] => {
  const missed = fallbacks.filter((f) => f.missed);
  const text = (f: { line: string; arrive: string }): T => line(`• ${f.line} · arrive ${f.arrive}`, false);
  return [
    ...fallbacks.filter((f) => !f.missed).map(text),
    ...(missed.length > 0 ? [line(label, true), ...missed.map(text)] : []),
  ];
};
