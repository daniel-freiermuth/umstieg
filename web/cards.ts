// The panel's connection cards (Panel.svelte, ConnectionCard.svelte): what a
// card shows of a connection, worked out here, without a DOM. A card has its
// times, duration, number of changes and worst buffer on top; under them a
// bar of the journey on the card's own time scale (departure to arrival):
// rides as blocks coloured by type of service, changes as thin lines with
// their buffers under them, walks dotted; then the change stations. A
// selected one adds its timeline: every leg with its times and stations,
// every change with its buffer (where its fallbacks go).

import { type Change, type Clock, type Level, buffer, changesOf, duration, levelOf, trainName } from "./connections";
import { type Connection, alightAt, boardAt } from "./model";
import { item } from "./util";

/**
 * Types of service, a calm colour each (theme.css): long-distance trains,
 * regional trains, S-Bahn and U-Bahn, trams and buses. Walks are the fifth look.
 */
export type Service = "long" | "regional" | "metro" | "local";

/**
 * Long-distance categories, as the first word of a name up to its first
 * digit ("ICE" of "ICE 1273", "FLX" of "FLX30", "TGV" of "TGV INOUI
 * 2584"): all of the server's (src/timetable.rs, LONG_DISTANCE; one added
 * there belongs here too), so what it counts as long-distance isn't drawn
 * as regional, and others seen in real answers (cards.test.ts). EFA names DSB's trains in
 * Germany by their operator ("Dänische Staatsbahnen 27 (385)", the IC 385):
 * DSB runs only long-distance trains there.
 */
const LONG: Record<string, true> = {
  ICE: true,
  IC: true,
  EC: true,
  ECE: true,
  ICL: true,
  RJ: true,
  RJX: true,
  TGV: true,
  ICD: true,
  EN: true,
  EuroNight: true,
  NJ: true,
  FLX: true,
  FlixTrain: true,
  SJ: true,
  Dänische: true,
};
/** How EFA names DSB's trains in Germany. */
const DSB = "Dänische Staatsbahnen";
/**
 * Parts of names of trams and buses: FlixBus and city buses ("Bus München
 * 100"), RNV's trams and buses ("RNV 5"), rail replacement buses ("XEVS3":
 * the S3's), trams ("Straßenbahn München 17", "VAG - Stadtbahn 1") and city
 * operators' lines ("Stadtwerke Verkehrsgesellschaft Frankfurt 16",
 * "Berliner Verkehrsbetriebe 120").
 */
const LOCAL = ["Bus", "RNV", "XEV", "Straßenbahn", "Stadtbahn", "Verkehrsgesellschaft", "Verkehrsbetriebe"];

/**
 * The type of service of a train, by its name: S-Bahn and U-Bahn lines by
 * their letter and number ("S1 (38126)", "U5 (2100024)"), then trams and
 * buses, long-distance trains, and the rest regional ("RE60 (4659)",
 * "Öresundståg 1041", "Skånetrafiken 1055", "MEX18"): most names that say
 * nothing of it are regional trains'.
 */
export function serviceOf(name: string): Service {
  if (/^[SU]\d/.test(name)) return "metro";
  if (LOCAL.some((part) => name.includes(part))) return "local";
  if (LONG[name.replace(/[\s\d].*/, "")] === true) return "long";
  return "regional";
}

/**
 * What a ride's block may be labelled, longest first: its name, without a
 * coupled train ("ICE 1557 + ICE 2502"), the number in brackets ("RE60
 * (4659)") and the train number ("ICE 1273"), then its first word ("SJ" of
 * "SJ Snabbtåg 481"). DSB's trains as EFA names them go by "DSB" after
 * their full name: "DSB 27 (385)".
 */
export function labelsOf(name: string): string[] {
  const short = name.startsWith(DSB) ? `DSB${name.slice(DSB.length)}` : name;
  const coupled = short.split(" + ")[0] ?? short;
  const bracketless = coupled.replace(/ \(.*\)/, "");
  const numberless = bracketless.replace(/ \d+$/, "");
  const word = numberless.split(" ")[0] ?? numberless;
  return [...new Set([name, short, coupled, bracketless, numberless, word])];
}

/** About how wide a block's label is per character (11 px, semibold), and its padding. */
export const LABEL_CHAR = 6.6;
export const LABEL_PAD = 8;
/** About how wide a change's minutes are per character (10 px), with room to the next. */
export const WAIT_CHAR = 6.4;

/** The longest of `labels` that fits `room` px, by its characters; null if none does. */
export function fit(labels: readonly string[], room: number): string | null {
  return labels.find((l) => l.length * LABEL_CHAR + LABEL_PAD <= room) ?? null;
}

/** A buffer as a chip says it: "7m", "3m ⚠", "missed 3m ✗". */
export function chipOf(ms: number, minTransfer: number): string {
  const level = levelOf(ms, minTransfer);
  if (level === "missed") return `missed ${duration(-ms)} ✗`;
  return level === "tight" ? `${duration(ms)} ⚠` : duration(ms);
}

/** The change with the least buffer (the first of equals); -1 without a change. */
export function tightest(changes: readonly Change[]): number {
  let k = -1;
  changes.forEach((ch, j) => {
    if (k < 0 || ch.buffer < item(changes, k).buffer) k = j;
  });
  return k;
}

/** A piece of the bar, its start and width as shares of the card's time (departure to arrival). */
export type Segment =
  | {
      kind: "ride";
      left: number;
      width: number;
      trip: number;
      service: Service;
      /** The block's possible labels, longest first. */
      labels: string[];
      /** Its tooltip: the train and where it goes, then the stretch. */
      title: string;
    }
  | { kind: "walk"; left: number; width: number; title: string }
  | {
      /** A change: the wait for the next train, its buffer under it ("3m⚠", "missed 2m✗"). */
      kind: "wait";
      left: number;
      width: number;
      text: string;
      level: Level;
      /** The connection's tightest change. */
      tightest: boolean;
    };

/**
 * The bar: each step where it lies between the connection's departure and
 * arrival, and a wait at every change, also one with no time to wait (or
 * missed: the next train then starts where the last one ended). Walks
 * start where a train arrives and end where one leaves, so the only waits
 * are at changes.
 */
export function barOf(
  c: Connection,
  names: readonly string[],
  trips: readonly string[],
  minTransfer: number,
  clock: Clock,
): Segment[] {
  const at = (t: number): number => (t - c.departure) / (c.arrival - c.departure);
  const changes = changesOf(c);
  const worst = tightest(changes);
  const name = (s: number): string => item(names, s);
  const out: Segment[] = [];
  let cursor = c.departure;
  let rides = 0;
  for (const s of c.steps) {
    const [start, end] = s.kind === "walk" ? [s.start, s.end] : [boardAt(s), alightAt(s)];
    // Not before where the connection got to: a missed train starts where the last one ended.
    const from = Math.max(start, cursor);
    // A train taken back after a loop can end before that: no width then.
    const block = { left: at(from), width: at(Math.max(end, from)) - at(from) };
    if (s.kind === "walk") {
      out.push({
        kind: "walk",
        ...block,
        title: `walk ${duration(end - start)} from ${name(s.from)} to ${name(s.to)}\n${clock(start)} → ${clock(end)}`,
      });
    } else {
      const change = changes[rides - 1];
      if (change)
        out.push({
          kind: "wait",
          left: at(cursor),
          width: at(from) - at(cursor),
          text: buffer(change.buffer, minTransfer),
          level: levelOf(change.buffer, minTransfer),
          tightest: rides - 1 === worst,
        });
      const trip = item(trips, s.trip);
      out.push({
        kind: "ride",
        ...block,
        trip: s.trip,
        service: serviceOf(trainName(trip)),
        labels: labelsOf(trainName(trip)),
        title: `${trip}\n${clock(start)} ${name(item(s.calls, 0).station)} → ${clock(end)} ${name(item(s.calls, s.calls.length - 1).station)}`,
      });
      rides++;
    }
    cursor = Math.max(cursor, end);
  }
  return out;
}

/**
 * Where the changes' minutes go under a bar `width` px wide: centred under
 * their waits, the last kept inside the bar's end (the first may reach into
 * the card's padding), none over another. The tightest change's first, then
 * the others from the left; those with no room left out (null).
 */
export function waitLabels(segments: readonly Segment[], width: number): (number | null)[] {
  const out: (number | null)[] = segments.map(() => null);
  const taken: [number, number][] = [];
  const waits = segments.flatMap((s, j) => (s.kind === "wait" ? [{ s, j }] : []));
  // A stable sort: the others stay in order.
  for (const { s, j } of waits.sort((a, b) => Number(b.s.tightest) - Number(a.s.tightest))) {
    const half = (s.text.length * WAIT_CHAR) / 2;
    const x = Math.min(width - half, (s.left + s.width / 2) * width);
    // Stryker disable next-line EqualityOperator: labels just touching may go either way.
    if (taken.some(([lo, hi]) => x - half < hi && lo < x + half)) continue;
    taken.push([x - half, x + half]);
    out[j] = x;
  }
  return out;
}

/** "09:21 CET" as the time and its zone, the time shown larger. */
export function clockParts(text: string): { time: string; zone: string } {
  const cut = text.indexOf(" ");
  return { time: text.slice(0, cut), zone: text.slice(cut + 1) };
}

/** A card's content. */
export interface Card {
  departure: { time: string; zone: string };
  arrival: { time: string; zone: string };
  duration: string;
  /** "direct", "1 change", "5 changes". */
  changes: string;
  /** The worst buffer's chip ("min 7m", "min 3m ⚠", "missed 3m ✗"); null without a change. */
  worst: { text: string; level: Level } | null;
  bar: Segment[];
  /** The change stations, in order: where a train arrives, and where the next leaves if elsewhere. */
  via: string[];
}

export function cardOf(
  c: Connection,
  names: readonly string[],
  trips: readonly string[],
  minTransfer: number,
  clock: Clock,
): Card {
  const via: string[] = [];
  for (const ch of changesOf(c))
    for (const s of [ch.arrived, ch.leaves]) {
      const n = item(names, s);
      if (via[via.length - 1] !== n) via.push(n);
    }
  let worst: Card["worst"] = null;
  if (c.slack !== null) {
    const level = levelOf(c.slack, minTransfer);
    const chip = chipOf(c.slack, minTransfer);
    worst = { text: level === "missed" ? chip : `min ${chip}`, level };
  }
  return {
    departure: clockParts(clock(c.departure)),
    arrival: clockParts(clock(c.arrival)),
    duration: duration(c.arrival - c.departure),
    changes: c.changes === 0 ? "direct" : `${String(c.changes)} change${c.changes === 1 ? "" : "s"}`,
    worst,
    bar: barOf(c, names, trips, minTransfer, clock),
    via,
  };
}

/** A selected connection's timeline: its legs, a change between two rides. */
export type Entry =
  | {
      kind: "ride";
      trip: number;
      /** "ICE 593", where it goes ("München Hbf"), and both ("ICE 593 → München Hbf"). */
      name: string;
      towards: string;
      full: string;
      service: Service;
      board: Stop;
      alight: Stop;
      /** How long it rides. */
      takes: string;
    }
  | { kind: "walk"; text: string }
  | {
      kind: "change";
      /** Which change: its fallbacks are the k-th change's. */
      k: number;
      chip: string;
      level: Level;
      tightest: boolean;
      /** "walk 5m to Frankfurt (Main) Otto-Hahn-Platz" between the trains; null without a walk. */
      walk: string | null;
    };

/**
 * A ride's stop in the timeline: its time, the time's zone where it isn't
 * the arrival's (as the card shows the departure's: a night train across a
 * clock change, "02:45 CEST" → "02:29"), else null; and the station.
 */
export interface Stop {
  time: string;
  zone: string | null;
  station: string;
}

/** The timeline: walks before the first train and after the last, the rides, a change between each two. */
export function timelineOf(
  c: Connection,
  names: readonly string[],
  trips: readonly string[],
  minTransfer: number,
  clock: Clock,
): Entry[] {
  const changes = changesOf(c);
  const worst = tightest(changes);
  const name = (s: number): string => item(names, s);
  const arrivalZone = clockParts(clock(c.arrival)).zone;
  const stop = (at: number, station: number): Stop => {
    const { time, zone } = clockParts(clock(at));
    return { time, zone: zone === arrivalZone ? null : zone, station: name(station) };
  };
  const out: Entry[] = [];
  let rides = 0;
  for (const s of c.steps) {
    if (s.kind === "walk") {
      // Walks between trains belong to their change.
      if (rides === 0 || rides === c.changes + 1)
        out.push({ kind: "walk", text: `walk ${duration(s.end - s.start)} to ${name(s.to)}` });
      continue;
    }
    const ch = changes[rides - 1];
    if (ch)
      out.push({
        kind: "change",
        k: rides - 1,
        chip: chipOf(ch.buffer, minTransfer),
        level: levelOf(ch.buffer, minTransfer),
        tightest: rides - 1 === worst,
        walk: ch.walked > 0 ? `walk ${duration(ch.walked)} to ${name(ch.leaves)}` : null,
      });
    const full = item(trips, s.trip);
    const train = trainName(full);
    out.push({
      kind: "ride",
      trip: s.trip,
      name: train,
      towards: full.slice(`${train} → `.length),
      full,
      service: serviceOf(train),
      board: stop(boardAt(s), item(s.calls, 0).station),
      alight: stop(alightAt(s), item(s.calls, s.calls.length - 1).station),
      takes: duration(alightAt(s) - boardAt(s)),
    });
    rides++;
  }
  return out;
}
