// A connection as a link to bahn.de, which opens it priced and ready to
// book: its trains as bahn.de's "reconstruction context" (src/bahn.rs) in
// the search page's `gh`, which with `cbs=true` shows that connection alone
// (probed 21 Dec 2026: ECE 151 Frankfurt → Mannheim, then ICE 513 on to
// München, a change DB doesn't offer itself, came up at €89.99).

import { type Connection, type Ride, alightAt, boardAt } from "./model";
import { item } from "./util";

/**
 * A train bahn.de sells: its name as bahn.de writes it, its calls (station, planned arrival and
 * departure in unix minutes, DB's EVA number of the stop where it isn't the station's).
 */
export interface BahnTrain {
  name: string;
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
 * twice). Null where bahn.de knows neither the stop nor the station.
 */
function callAt(
  train: BahnTrain,
  bahn: Bahn,
  station: number,
  half: 1 | 2,
  at: number,
): { eva: string; time: number } | null {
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
  const eva = best?.[3] ?? bahn.stations[station] ?? null;
  return best === null || eva === null ? null : { eva, time: bestTime };
}

/** A ride as bahn.de's context has it: both ends, planned times and name; null if bahn.de doesn't sell it. */
interface Leg {
  from: string;
  to: string;
  dep: number;
  arr: number;
  name: string;
}
function legOf(r: Ride, bahn: Bahn): Leg | null {
  const train = bahn.trains[r.trip] ?? null;
  if (train === null) return null;
  const from = callAt(train, bahn, item(r.calls, 0).station, 2, boardAt(r)),
    to = callAt(train, bahn, item(r.calls, r.calls.length - 1).station, 1, alightAt(r));
  if (from === null || to === null) return null;
  return { from: from.eva, to: to.eva, dep: from.time, arr: to.time, name: train.name };
}

const at = (eva: string): string => `A=1@L=${eva}@`;

/**
 * The bahn.de link showing `c` for booking, or null where bahn.de can't: a train it doesn't sell
 * or a station it doesn't know. Walks before the first train and after the last are left out
 * (the ticket is for the trains). Between two trains at different stops, the context walks ("W")
 * from the planned arrival for as long as the walk takes, as bahn.de writes them (probed 21 Dec
 * 2026: ICE 983 to München Hbf 08:42, "W" to München Hbf Gl.27-36 08:42–08:52, the RB on at
 * 09:02); a change at one station between two of DB's stops (München Hbf to its S-Bahn, München
 * Hbf (tief)) walks 0 minutes. Without a walk there bahn.de doesn't find the connection.
 */
export function bahnLink(c: Connection, bahn: Bahn, names: readonly string[]): string | null {
  const legs: Leg[] = [];
  /** Minutes walked before each leg, from the leg before. */
  const walked: number[] = [];
  let walking = 0;
  for (const s of c.steps) {
    if (s.kind === "walk") {
      walking += (s.end - s.start) / 60e3;
      continue;
    }
    const leg = legOf(s, bahn);
    if (leg === null) return null;
    legs.push(leg);
    walked.push(walking);
    walking = 0;
  }
  const first = legs[0],
    last = legs[legs.length - 1];
  if (first === undefined || last === undefined) return null;
  const parts: string[] = [];
  legs.forEach((leg, k) => {
    const before = legs[k - 1];
    if (before !== undefined && before.to !== leg.from) {
      const end = before.arr + Math.round(walked[k] ?? 0);
      parts.push(`W$${at(before.to)}$${at(leg.from)}$${stamp(before.arr)}$${stamp(end)}$$$1$$$$$$`);
    }
    parts.push(`T$${at(leg.from)}$${at(leg.to)}$${stamp(leg.dep)}$${stamp(leg.arr)}$${leg.name}$$1$$$$$$`);
  });
  const rides = c.steps.filter((s): s is Ride => s.kind === "ride");
  const origin = item(names, item(item(rides, 0).calls, 0).station);
  const lastRide = item(rides, rides.length - 1);
  const destination = item(names, item(lastRide.calls, lastRide.calls.length - 1).station);
  const { date, time } = local(first.dep);
  const enc = encodeURIComponent;
  const params = [
    "sts=true",
    `so=${enc(origin)}`,
    `zo=${enc(destination)}`,
    "kl=2",
    `soid=${enc(`A=1@O=${origin}@L=${first.from}@`)}`,
    `zoid=${enc(`A=1@O=${destination}@L=${last.to}@`)}`,
    "cbs=true",
    `hd=${date}T${time}:00`,
    "hza=D",
    "hz=[]",
    "ar=false",
    "s=true",
    "d=false",
    "vm=00,01,02,03,04,05,06,07,08,09",
    "fm=false",
    `gh=${enc(`¶HKI¶${parts.join("§")}`)}`,
  ];
  return `${SEARCH}#${params.join("&")}`;
}
