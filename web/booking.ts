// A connection as a link to bahn.de, which opens it priced and ready to
// book: its trains as bahn.de's "reconstruction context" (src/bahn.rs) in
// the search page's `gh`, which with `cbs=true` shows that connection alone
// (probed 21 Dec 2026: ECE 151 Frankfurt → Mannheim, then ICE 513 on to
// München, a change DB doesn't offer itself, came up at €89.99).

import { type Connection, type Ride, alightAt, boardAt } from "./model";
import { type Party, partyParams } from "./travellers";
import { item } from "./util";

/** A link to bahn.de. */
export interface Booking {
  href: string;
  /** It shows that very connection; else a search from its start to its end, from when it leaves. */
  exact: boolean;
  /** The stations it is from and to where rides DB doesn't sell are left out there; null at the connection's own ends. */
  from: string | null;
  to: string | null;
}

/**
 * A train bahn.de sells: its name as bahn.de writes it (null where that isn't known), its calls (station, planned arrival and
 * departure in unix minutes, DB's EVA number of the stop where it isn't the station's).
 */
export interface BahnTrain {
  name: string | null;
  calls: BahnCall[];
}
type BahnCall = [station: number, arr: number | null, dep: number | null, stop: string | null];
/** What the server sends for bahn.de: EVA numbers by station, the trains it sells by trip. */
export interface Bahn {
  stations: (string | null)[];
  trains: (BahnTrain | null)[];
}

const SEARCH = "https://www.bahn.de/buchung/fahrplan/suche";
/** bahn.de's dates and times are Germany's. */
const GERMANY = new Intl.DateTimeFormat("en-GB", {
  timeZone: "Europe/Berlin",
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
});

/** Unix minutes as German local time's parts. */
function local(minutes: number): { date: string; time: string } {
  const parts = Object.fromEntries(GERMANY.formatToParts(minutes * 60e3).map((p) => [p.type, p.value]));
  const get = (type: string): string => parts[type] ?? "";
  return { date: `${get("year")}-${get("month")}-${get("day")}`, time: `${get("hour")}:${get("minute")}` };
}
/** "202612220802": a time as the context writes it. */
function stamp(minutes: number): string {
  const { date, time } = local(minutes);
  return (date + time).replace(/[-:]/g, "");
}

/**
 * The train's call at `station` that the ride uses there, as its stop's EVA number and planned
 * time: of those with that half, the one planned nearest to when the ride goes (a train may call
 * twice). Null where it has none.
 */
function callAt(
  train: BahnTrain,
  bahn: Bahn,
  station: number,
  half: 1 | 2,
  at: number,
): { eva: string | null; time: number } | null {
  let best: BahnCall | null = null;
  let bestTime = 0;
  for (const call of train.calls) {
    const t = call[half];
    if (call[0] !== station || t === null) continue;
    if (best === null || Math.abs(t * 60e3 - at) < Math.abs(bestTime * 60e3 - at)) {
      best = call;
      bestTime = t;
    }
  }
  return best === null ? null : { eva: best[3] ?? bahn.stations[station] ?? null, time: bestTime };
}

/**
 * A ride as bahn.de's context has it: both ends, planned times and name, null what isn't known;
 * no leg if the train's planned times there aren't.
 */
interface Leg {
  from: string | null;
  to: string | null;
  dep: number;
  arr: number;
  name: string | null;
}
function legOf(r: Ride, train: BahnTrain, bahn: Bahn): Leg | null {
  const from = callAt(train, bahn, item(r.calls, 0).station, 2, boardAt(r)),
    to = callAt(train, bahn, item(r.calls, r.calls.length - 1).station, 1, alightAt(r));
  if (from === null || to === null) return null;
  return { from: from.eva, to: to.eva, dep: from.time, arr: to.time, name: train.name };
}

const at = (eva: string): string => `A=1@L=${eva}@`;

/**
 * bahn.de's context for `legs`, `walked` minutes walked before each; null where a name or station
 * of them isn't known. Walks before the first train and after the last are left out
 * (the ticket is for the trains). Between two trains at different stops, the context walks ("W")
 * from the planned arrival for as long as the walk takes, as bahn.de writes them (probed 21 Dec
 * 2026: ICE 983 to München Hbf 08:42, "W" to München Hbf Gl.27-36 08:42–08:52, the RB on at
 * 09:02); a change at one station between two of DB's stops (München Hbf to its S-Bahn, München
 * Hbf (tief)) walks 0 minutes. Without a walk there bahn.de doesn't find the connection.
 */
function contextOf(legs: readonly Leg[], walked: readonly number[]): string | null {
  const parts: string[] = [];
  let before: { to: string; arr: number } | null = null;
  for (const [k, { from, to, dep, arr, name }] of legs.entries()) {
    if (from === null || to === null || name === null) return null;
    if (before !== null && before.to !== from) {
      const end = before.arr + Math.round(walked[k] ?? 0);
      parts.push(`W$${at(before.to)}$${at(from)}$${stamp(before.arr)}$${stamp(end)}$$$1$$$$$$`);
    }
    parts.push(`T$${at(from)}$${at(to)}$${stamp(dep)}$${stamp(arr)}$${name}$$1$$$$$$`);
    before = { to, arr };
  }
  return `¶HKI¶${parts.join("§")}`;
}

/**
 * The bahn.de link for `c`: showing it for booking, or, where a train's name there or a station
 * between isn't known, searching from its first train's start to its last one's end. Rides at either
 * end that DB doesn't sell (trams, buses) are left out. Null where there are such between its
 * trains, or an end's number isn't known. Priced for `party`.
 */
export function bahnLink(c: Connection, bahn: Bahn, names: readonly string[], party: Party): Booking | null {
  const legs: Leg[] = [];
  /** The ride of each leg. */
  const rides: Ride[] = [];
  /** Minutes walked before each leg, from the leg before. */
  const walked: number[] = [];
  let walking = 0;
  /** Rides not sold, before the first leg and since the last. */
  let before = false,
    after = false;
  for (const s of c.steps) {
    if (s.kind === "walk") {
      walking += (s.end - s.start) / 60e3;
      continue;
    }
    const train = bahn.trains[s.trip] ?? null;
    if (train === null) {
      if (legs.length === 0) before = true;
      else after = true;
      continue;
    }
    const leg = legOf(s, train, bahn);
    if (after || leg === null) return null;
    legs.push(leg);
    rides.push(s);
    walked.push(walking);
    walking = 0;
  }
  const first = legs[0],
    last = legs[legs.length - 1];
  if (!first?.from || !last?.to) return null;
  const context = contextOf(legs, walked);
  const origin = item(names, item(item(rides, 0).calls, 0).station);
  const lastRide = item(rides, rides.length - 1);
  const destination = item(names, item(lastRide.calls, lastRide.calls.length - 1).station);
  const { date, time } = local(first.dep);
  const enc = encodeURIComponent;
  const params = [
    "sts=true",
    `so=${enc(origin)}`,
    `zo=${enc(destination)}`,
    ...partyParams(party),
    `soid=${enc(`A=1@O=${origin}@L=${first.from}@`)}`,
    `zoid=${enc(`A=1@O=${destination}@L=${last.to}@`)}`,
    ...(context === null ? [] : ["cbs=true"]),
    `hd=${date}T${time}:00`,
    "hza=D",
    "hz=[]",
    "ar=false",
    "s=true",
    "d=false",
    "vm=00,01,02,03,04,05,06,07,08,09",
    "fm=false",
    ...(context === null ? [] : [`gh=${enc(context)}`]),
  ];
  return {
    href: `${SEARCH}#${params.join("&")}`,
    exact: context !== null,
    from: before ? origin : null,
    to: after ? destination : null,
  };
}
