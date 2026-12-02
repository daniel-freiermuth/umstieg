import { describe, expect, test } from "bun:test";
import { type Connection, type Step, type Stretch, callsOf } from "./model";
import { Fallbacks, arrive, byText, rejoins, standing, transfers } from "./fallback";

// The server's test timetables (src/fallback_tests.rs), times "HH:MM" in ms.
const ms = (hhmm: string): number => {
  const [h, m] = hhmm.split(":").map(Number);
  return ((h ?? 0) * 60 + (m ?? 0)) * 60e3;
};
const clock = (t: number): string =>
  `${String(Math.floor(t / 3600e3)).padStart(2, "0")}:${String((t / 60e3) % 60).padStart(2, "0")}`;

/** Stations by name; trains as (station, arrival, departure), "" where there is none. */
class World {
  names: string[] = [];
  trips: string[] = [];
  pieces: Stretch[] = [];
  station(name: string): number {
    const i = this.names.indexOf(name);
    return i >= 0 ? i : this.names.push(name) - 1;
  }
  trip(label: string, stops: [string, string, string][]): void {
    const trip = this.trips.push(label) - 1;
    const raw: [number, number][] = [];
    for (const [name, a, d] of stops) {
      const s = this.station(name);
      if (a) raw.push([ms(a), s]);
      if (d) raw.push([ms(d), s]);
    }
    this.pieces.push({ kind: "ride", trip, raw, skips: [], setdowns: [], span: [0, stops.length - 1] });
  }
  walk(from: string, to: string, minutes: number): void {
    this.pieces.push({
      kind: "walk",
      trip: null,
      raw: [
        [0, this.station(from)],
        [minutes * 60e3, this.station(to)],
      ],
      skips: [],
      setdowns: [],
      span: null,
    });
  }
  /** A plan riding (train, from, to) in turn, walking between where asked ("walk"). */
  plan(legs: [string, string, string][]): Connection {
    const steps: Step[] = [];
    for (const [label, from, to] of legs) {
      if (label === "walk") {
        const last = steps[steps.length - 1];
        const t = last?.kind === "ride" ? (last.calls[last.calls.length - 1]?.arr ?? 0) : 0;
        const p = this.pieces.find(
          (q) => q.kind === "walk" && q.raw[0]?.[1] === this.station(from) && q.raw[1]?.[1] === this.station(to),
        );
        const d = (p?.raw[1]?.[0] ?? 0) - (p?.raw[0]?.[0] ?? 0);
        steps.push({ kind: "walk", from: this.station(from), to: this.station(to), start: t, end: t + d });
        continue;
      }
      const trip = this.trips.indexOf(label);
      const calls = callsOf(this.pieces.find((p) => p.trip === trip)?.raw ?? []);
      const a = calls.findIndex((c) => c.station === this.station(from)),
        b = calls.findIndex((c) => c.station === this.station(to));
      steps.push({ kind: "ride", trip, calls: calls.slice(a, b + 1), passes: [] });
    }
    const rides = steps.flatMap((s) => (s.kind === "ride" ? [s] : []));
    const first = rides[0]?.calls[0]?.dep ?? 0;
    const last = rides[rides.length - 1];
    return {
      steps,
      departure: first,
      arrival: last?.calls[last.calls.length - 1]?.arr ?? 0,
      changes: rides.length - 1,
      slack: null,
    };
  }
  fallbacks(): Fallbacks {
    return new Fallbacks({
      pieces: this.pieces,
      network: this.pieces.map((_, i) => i),
      // The box is the search's own: fallbacks keep only its tolerance, an hour.
      limits: {
        origin: 0,
        destination: this.station(this.destination),
        start: 0,
        end: 0,
        extra: 60 * 60e3,
        missedBy: 5 * 60e3,
        minTransfer: 5 * 60e3,
      },
      names: this.names,
      trips: this.trips,
      clock,
    });
  }
  constructor(private readonly destination: string) {}
}

/** Hamburg Hbf around RJ 384 (12:00), which plans change to. */
function hamburg(): World {
  const w = new World("København");
  w.trip("ICE 2", [
    ["Frankfurt", "", "08:00"],
    ["Hamburg", "11:51", ""],
  ]);
  w.trip("IC 5", [
    ["Kiel", "", "10:30"],
    ["Hamburg", "11:40", ""],
  ]);
  w.trip("RJ 384", [
    ["Hamburg", "", "12:00"],
    ["Altona", "12:20", "12:25"],
    ["Schleswig", "13:30", "13:32"],
    ["København", "17:00", ""],
  ]);
  w.trip("S 1", [
    ["Hamburg", "", "12:05"],
    ["Altona", "12:15", ""],
  ]);
  // RJ 384 gone by a minute.
  w.trip("S 3", [
    ["Hamburg", "", "12:10"],
    ["Altona", "12:26", ""],
  ]);
  w.trip("RE 7", [
    ["Hamburg", "", "12:01"],
    ["Schleswig", "13:00", ""],
  ]);
  w.trip("RE 9", [
    ["Schleswig", "", "13:40"],
    ["København", "17:30", ""],
  ]);
  // Leaves with the missed train.
  w.trip("IC 1", [
    ["Hamburg", "", "12:00"],
    ["København", "16:00", ""],
  ]);
  w.trip("RJ 386", [
    ["Hamburg", "", "14:01"],
    ["København", "19:00", ""],
  ]);
  w.trip("RJ 388", [
    ["Hamburg", "", "14:02"],
    ["København", "18:10", ""],
  ]);
  // A plan changing at Altona at 12:00 too.
  w.trip("RB 10", [
    ["Kiel", "", "10:00"],
    ["Altona", "11:45", ""],
  ]);
  w.trip("RE 11", [
    ["Altona", "", "12:00"],
    ["København", "16:50", ""],
  ]);
  return w;
}

/** A → B by RE 1 (08:50), missing RE 2 from B at 09:00; trains from B as given. */
function missedAtB(...trains: [string, [string, string, string][]][]): { w: World; plan: Connection } {
  const w = new World("D");
  w.trip("RE 1", [
    ["A", "", "08:00"],
    ["B", "08:50", ""],
  ]);
  w.trip("RE 2", [
    ["B", "", "09:00"],
    ["D", "09:30", ""],
  ]);
  for (const [label, stops] of trains) w.trip(label, stops);
  const plan = w.plan([
    ["RE 1", "A", "B"],
    ["RE 2", "B", "D"],
  ]);
  return { w, plan };
}

/** Dorf → Zentrum by STR 4 (08:30), the walk to Hbf, missing ICE 1 from there at 09:00; walks and trains as given. */
function walkedChange(
  walks: [string, string, number][],
  ...trains: [string, [string, string, string][]][]
): { w: World; plan: Connection } {
  const w = new World("Ziel");
  w.trip("STR 4", [
    ["Dorf", "", "08:00"],
    ["Zentrum", "08:30", ""],
  ]);
  w.walk("Zentrum", "Hbf", 8);
  for (const [from, to, minutes] of walks) w.walk(from, to, minutes);
  w.trip("ICE 1", [
    ["Hbf", "", "09:00"],
    ["Ziel", "10:00", ""],
  ]);
  for (const [label, stops] of trains) w.trip(label, stops);
  const plan = w.plan([
    ["STR 4", "Dorf", "Zentrum"],
    ["walk", "Zentrum", "Hbf"],
    ["ICE 1", "Hbf", "Ziel"],
  ]);
  return { w, plan };
}

const lines = (w: World, plan: Connection, change = 0): [string, string][] =>
  w
    .fallbacks()
    .forChange(plan, change)
    .map((a) => [a.line, clock(a.lands)]);

describe("fallbacks", () => {
  // Origin: feature — fallback ranking, 71076a5 (page fallbacks through picks, no PR), reworded in b140f4c (PR #146); data invented
  test("by landing, back on plan counting its arrival; changes and buffer next", () => {
    const w = hamburg();
    const plan = w.plan([
      ["ICE 2", "Frankfurt", "Hamburg"],
      ["RJ 384", "Hamburg", "København"],
    ]);
    // 32 min at Schleswig beats 10 at Altona; RJ 386 and RJ 388 land more than an hour after
    // the earliest (17:00).
    expect(lines(w, plan)).toEqual([
      ["12:01 RE 7 → 13:00 Schleswig ‖32m‖ 13:32 RJ 384 (back on plan)", "17:00"],
      ["12:05 S 1 → 12:15 Altona ‖10m‖ 12:25 RJ 384 (back on plan)", "17:00"],
      ["12:01 RE 7 → 13:00 Schleswig ‖40m‖ 13:40 RE 9 → 17:30 København", "17:30"],
    ]);
  });

  // Origin: feature — back on plan, 71076a5 (page fallbacks through picks, no PR); data invented
  test("catching the plan's train counts only before the plan leaves it", () => {
    const w = hamburg();
    const plan = w.plan([
      ["IC 5", "Kiel", "Hamburg"],
      ["RJ 384", "Hamburg", "Schleswig"],
      ["RE 9", "Schleswig", "København"],
    ]);
    expect(lines(w, plan)).toEqual([
      ["12:01 RE 7 → 13:00 Schleswig ‖32m‖ 13:32 RJ 384 → 17:00 København", "17:00"],
      ["12:01 RE 7 → 13:00 Schleswig ‖40m‖ 13:40 RE 9 (back on plan)", "17:30"],
      ["12:05 S 1 → 12:15 Altona ‖10m‖ 12:25 RJ 384 (back on plan)", "17:30"],
    ]);
  });

  // Origin: feature — back on plan, 71076a5 (page fallbacks through picks, no PR); data invented
  test("a plan train caught after the plan left it lands on its own", () => {
    const w = new World("D");
    w.trip("RE 1", [
      ["A", "", "08:00"],
      ["B", "08:50", ""],
    ]);
    w.trip("ICE 2", [
      ["B", "", "09:00"],
      ["C", "09:30", "09:31"],
      ["E", "10:00", "10:01"],
      ["D", "10:40", ""],
    ]);
    w.trip("ICE 3", [
      ["C", "", "09:40"],
      ["D", "10:30", ""],
    ]);
    w.trip("RB 4", [
      ["B", "", "09:10"],
      ["E", "09:45", ""],
    ]);
    w.trip("RB 5", [
      ["B", "", "09:05"],
      ["C", "09:20", ""],
    ]);
    const plan = w.plan([
      ["RE 1", "A", "B"],
      ["ICE 2", "B", "C"],
      ["ICE 3", "C", "D"],
    ]);
    // RB 5 to ICE 2 at C (11m) is beaten by RB 4 to it at E: later, with more time.
    expect(lines(w, plan)).toEqual([
      ["09:05 RB 5 → 09:20 C ‖20m‖ 09:40 ICE 3 (back on plan)", "10:30"],
      ["09:10 RB 4 → 09:45 E ‖16m‖ 10:01 ICE 2 → 10:40 D", "10:40"],
    ]);
  });

  // Origin: feature — no fallback, 71076a5 (page fallbacks through picks, no PR), reworded in 789b9d8 (PR #148); data invented
  test("no other connection from there: none", () => {
    const w = new World("D");
    w.trip("RE 1", [
      ["A", "", "08:00"],
      ["B", "08:50", ""],
    ]);
    w.trip("RE 2", [
      ["B", "", "09:00"],
      ["D", "09:30", ""],
    ]);
    const plan = w.plan([
      ["RE 1", "A", "B"],
      ["RE 2", "B", "D"],
    ]);
    expect(lines(w, plan)).toEqual([]);
    expect(() => w.fallbacks().forChange(plan, 1)).toThrow();
  });

  // Origin: feature — fallbacks within a time box, not a window, 789b9d8 (PR #148); data invented
  test("no window: one leaving hours after the missed train is listed when it lands within the tolerance of the earliest from there", () => {
    // From B after 09:00: RE 3 at 09:10 lands first, at 12:00; RE 4 leaves at 11:30, two and a
    // half hours after the missed train, and lands at 12:30, within the hour after; RE 5
    // lands at 13:01, past it.
    const { w, plan } = missedAtB(
      hop("RE 3", "B", "09:10", "D", "12:00"),
      hop("RE 4", "B", "11:30", "D", "12:30"),
      hop("RE 5", "B", "12:00", "D", "13:01"),
    );
    expect(lines(w, plan)).toEqual([
      ["09:10 RE 3 → 12:00 D", "12:00"],
      ["11:30 RE 4 → 12:30 D", "12:30"],
    ]);
  });

  // Origin: bug — page fallbacks after a walked change, 7ba3377 (PR #52, Flourish finding 6448); data invented
  test("after a change with a walk, fallbacks also leave from where the walk led", () => {
    const w = new World("Ziel");
    w.trip("STR 4", [
      ["Dorf", "", "08:00"],
      ["Zentrum", "08:30", ""],
    ]);
    w.walk("Zentrum", "Hbf", 8);
    w.trip("ICE 1", [
      ["Hbf", "", "09:00"],
      ["Ziel", "10:00", ""],
    ]);
    w.trip("ICE 2", [
      ["Hbf", "", "09:05"],
      ["Ziel", "10:05", ""],
    ]);
    w.trip("ICE 3", [
      ["Hbf", "", "09:30"],
      ["Ziel", "10:30", ""],
    ]);
    const plan = w.plan([
      ["STR 4", "Dorf", "Zentrum"],
      ["walk", "Zentrum", "Hbf"],
      ["ICE 1", "Hbf", "Ziel"],
    ]);
    expect(transfers(plan)).toEqual([
      { station: w.station("Zentrum"), arrival: ms("08:30"), departure: ms("09:00"), ready: ms("08:38") },
    ]);
    // ICE 2 leaves within the walk's length after ICE 1, yet the traveller is at Hbf.
    const found = w.fallbacks().forChange(plan, 0);
    expect(found.map((a) => [a.line, clock(a.lands)])).toEqual([
      ["09:05 Hbf ICE 2 → 10:05 Ziel", "10:05"],
      ["09:30 Hbf ICE 3 → 10:30 Ziel", "10:30"],
    ]);
    // Drawn from the missed departure: a wait at Hbf after the missed train, the ride.
    expect(found[0]?.pieces.map((p) => [p.kind, p.info, p.warn, p.raw.map(([t]) => clock(t))])).toEqual([
      ["wait", "5m at Hbf after the missed train", false, ["09:00", "09:05"]],
      ["ride", "ICE 2 · 09:05 Hbf → 10:05 Ziel", false, ["09:05", "10:05"]],
    ]);
  });

  // Origin: bug — missed walked change lost fallbacks from the arrival station, 8bdde2b (PR #58, Flourish finding 6460); data invented
  test("a missed change with a walk: fallbacks leave where the train arrived from the arrival, where the walk leads after it", () => {
    const w = new World("Ziel");
    w.trip("STR 4", [
      ["Dorf", "", "08:00"],
      ["Zentrum", "09:05", ""],
    ]);
    w.walk("Zentrum", "Hbf", 8);
    w.trip("ICE 1", [
      ["Hbf", "", "09:00"],
      ["Ziel", "10:00", ""],
    ]);
    // RE 5 lands before ICE 3: walking to Hbf for ICE 3 doesn't beat it.
    w.trip("RE 5", [
      ["Zentrum", "", "09:07"],
      ["Ziel", "10:10", ""],
    ]);
    w.trip("ICE 3", [
      ["Hbf", "", "09:15"],
      ["Ziel", "10:15", ""],
    ]);
    w.trip("ICE 9", [
      ["Hbf", "", "09:40"],
      ["Ziel", "10:40", ""],
    ]);
    const plan = w.plan([
      ["STR 4", "Dorf", "Zentrum"],
      ["walk", "Zentrum", "Hbf"],
      ["ICE 1", "Hbf", "Ziel"],
    ]);
    const found = w.fallbacks().forChange(plan, 0);
    expect(found.map((a) => [a.line, clock(a.lands)])).toEqual([
      ["09:07 RE 5 → 10:10 Ziel", "10:10"],
      ["09:15 Hbf ICE 3 → 10:15 Ziel", "10:15"],
      ["09:40 Hbf ICE 9 → 10:40 Ziel", "10:40"],
    ]);
    // RE 5 is drawn from the arrival at Zentrum: a 2m wait, not from after the walk.
    expect(found[0]?.pieces.map((p) => [p.kind, p.raw.map(([t]) => clock(t))])).toEqual([
      ["wait", ["09:05", "09:07"]],
      ["ride", ["09:07", "10:10"]],
    ]);
    // ICE 3 boards at Hbf: drawn from when the walk gets there, not from the arrival at Zentrum.
    expect(found[1]?.pieces.map((p) => [p.kind, p.raw.map(([t]) => clock(t))])).toEqual([
      ["wait", ["09:13", "09:15"]],
      ["ride", ["09:15", "10:15"]],
    ]);
  });

  // Origin: bug — page fallbacks after a walked change, 7ba3377 (PR #52, Flourish finding 6448); data invented
  test("after a change with a walk, fallbacks walk only from where the train arrived", () => {
    // Shown from Zentrum: one walking from Hbf to ZOB or back to Zentrum would be shown as a walk
    // from Zentrum. STR 9 is boarded right at Zentrum, where the train arrived.
    const { w, plan } = walkedChange(
      [
        ["Hbf", "Zentrum", 8],
        ["Hbf", "ZOB", 3],
      ],
      [
        "ICE 2",
        [
          ["Hbf", "", "09:05"],
          ["Ziel", "10:05", ""],
        ],
      ],
      [
        "BUS 7",
        [
          ["ZOB", "", "09:06"],
          ["Ziel", "10:10", ""],
        ],
      ],
      [
        "STR 9",
        [
          ["Zentrum", "", "11:05"],
          ["Ziel", "11:40", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([
      ["09:05 Hbf ICE 2 → 10:05 Ziel", "10:05"],
      ["11:05 STR 9 → 11:40 Ziel", "11:40"],
    ]);
  });

  // Origin: bug — McRAPTOR fallbacks dropped a train boarded right at the departure station, d177c67 (PR #146); data invented
  test("after a change with a walk, a train boarded right there stays when only a walk from there beats it", () => {
    // From Hbf, walking to W for BUS 5 (09:02 → 10:00) beats RB 6 (09:02 → 10:05), but walks from
    // Hbf aren't shown, and from Zentrum both are out of reach: RB 6 must not go with it.
    const { w, plan } = walkedChange(
      [["Hbf", "W", 3]],
      [
        "BUS 5",
        [
          ["W", "", "09:05"],
          ["Ziel", "10:00", ""],
        ],
      ],
      [
        "RB 6",
        [
          ["Hbf", "", "09:02"],
          ["Ziel", "10:05", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([["09:02 Hbf RB 6 → 10:05 Ziel", "10:05"]]);
  });

  // Origin: bug — page fallbacks after a walked change, 7ba3377 (PR #52, Flourish finding 6448); data invented
  test("after a change with a walk, a train calling at both stations is boarded where it calls first", () => {
    const { w, plan } = walkedChange(
      [],
      [
        "RE 6",
        [
          ["Zentrum", "", "09:20"],
          ["Hbf", "09:24", "09:25"],
          ["Ziel", "10:30", ""],
        ],
      ],
      [
        "ICE 3",
        [
          ["Hbf", "", "09:40"],
          ["Ziel", "10:40", ""],
        ],
      ],
      [
        "ICE 7",
        [
          ["Hbf", "", "09:50"],
          ["Ziel", "10:50", ""],
        ],
      ],
    );
    // RE 6 to Hbf and on by ICE 3 is beaten by RE 6 on: no change, there sooner.
    expect(lines(w, plan)).toEqual([
      ["09:20 RE 6 → 10:30 Ziel", "10:30"],
      ["09:40 Hbf ICE 3 → 10:40 Ziel", "10:40"],
      ["09:50 Hbf ICE 7 → 10:50 Ziel", "10:50"],
    ]);
    // RE 6 leaving Hbf right after ICE 1: at Zentrum it is out of reach from Hbf.
    const early = walkedChange(
      [],
      [
        "RE 6",
        [
          ["Hbf", "", "09:02"],
          ["Zentrum", "09:06", "09:06"],
          ["Ziel", "10:30", ""],
        ],
      ],
    );
    expect(lines(early.w, early.plan)).toEqual([["09:02 Hbf RE 6 → 10:30 Ziel", "10:30"]]);
  });

  // Origin: bug — page fallbacks after a walked change, 7ba3377 (PR #52, Flourish finding 6448), reworded in b140f4c (PR #146); data invented
  test("after a change with a walk, a train walked to elsewhere is also boarded at Hbf: two travellers, neither beats the other", () => {
    const bus = (atW: string, atHbf: string, atZiel: string): [string, string][] => {
      const { w, plan } = walkedChange(
        [["Zentrum", "W", 3]],
        [
          "BUS 5",
          [
            ["W", "", atW],
            ["Hbf", atHbf, atHbf],
            ["Ziel", atZiel, ""],
          ],
        ],
      );
      return lines(w, plan);
    };
    expect(bus("09:20", "09:22", "10:30")).toEqual([
      ["09:22 Hbf BUS 5 → 10:30 Ziel", "10:30"],
      ["walk 3m to W 09:20 BUS 5 → 10:30 Ziel", "10:30"],
    ]);
    // At Hbf in the walk's length after ICE 1: who missed it there can't make the walk to W, and
    // who is at Zentrum at 09:01 can't be at Hbf by 09:06. Leaving Hbf later doesn't beat leaving Zentrum.
    expect(bus("09:04", "09:06", "10:10")).toEqual([
      ["09:06 Hbf BUS 5 → 10:10 Ziel", "10:10"],
      ["walk 3m to W 09:04 BUS 5 → 10:10 Ziel", "10:10"],
    ]);
  });

  // Origin: bug — page fallbacks after a walked change, 7ba3377 (PR #52, Flourish finding 6448); data invented
  test("after a change with a walk, riding or walking back for a fallback from Zentrum is no second one", () => {
    const zentrum: [string, [string, string, string][]][] = [
      [
        "STR 9",
        [
          ["S", "", "09:14"],
          ["Mitte", "09:17", "09:17"],
          ["Zentrum", "09:20", "09:20"],
          ["Ziel", "10:40", ""],
        ],
      ],
      [
        "BUS 1",
        [
          ["Zentrum", "", "09:30"],
          ["Ziel", "10:50", ""],
        ],
      ],
      [
        "BUS 2",
        [
          ["Zentrum", "", "09:40"],
          ["Ziel", "11:00", ""],
        ],
      ],
    ];
    const expected: [string, string][] = [
      ["09:20 STR 9 → 10:40 Ziel", "10:40"],
      ["09:30 BUS 1 → 10:50 Ziel", "10:50"],
      ["09:40 BUS 2 → 11:00 Ziel", "11:00"],
    ];
    // RB 8 to S, then STR 9 through Zentrum.
    const through = walkedChange(
      [],
      [
        "RB 8",
        [
          ["Hbf", "", "09:03"],
          ["S", "09:08", ""],
        ],
      ],
    );
    for (const [label, stops] of zentrum) through.w.trip(label, stops);
    expect(lines(through.w, through.plan)).toEqual(expected);
    // RB 8 back to Zentrum, then STR 9 from there.
    const back = walkedChange(
      [],
      [
        "RB 8",
        [
          ["Hbf", "", "09:03"],
          ["Zentrum", "09:07", ""],
        ],
      ],
    );
    for (const [label, stops] of zentrum) back.w.trip(label, stops);
    expect(lines(back.w, back.plan)).toEqual(expected);
    // The walk back to Zentrum for STR 9.
    const walked = walkedChange([["Hbf", "Zentrum", 8]]);
    for (const [label, stops] of zentrum) walked.w.trip(label, stops);
    expect(lines(walked.w, walked.plan)).toEqual(expected);
  });

  // Origin: bug — page fallbacks after a walked change, 7ba3377 (PR #52, Flourish finding 6448); data invented
  test("after a change with a walk, riding back to walk on from Zentrum is no second fallback", () => {
    const { w, plan } = walkedChange(
      [["Zentrum", "W", 3]],
      [
        "RB 8",
        [
          ["Hbf", "", "09:03"],
          ["Zentrum", "09:07", ""],
        ],
      ],
      [
        "BUS 1",
        [
          ["W", "", "09:20"],
          ["Ziel", "10:40", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([["walk 3m to W 09:20 BUS 1 → 10:40 Ziel", "10:40"]]);
  });

  // Origin: bug — page fallbacks after a walked change, 7ba3377 (PR #52, Flourish finding 6448); data invented
  test("after a change with a walk, walking on elsewhere to a train walked to from Zentrum is a fallback of its own", () => {
    const { w, plan } = walkedChange(
      [
        ["Zentrum", "W", 3],
        ["V", "W", 2],
      ],
      [
        "RB 8",
        [
          ["Hbf", "", "09:03"],
          ["V", "09:07", ""],
        ],
      ],
      [
        "BUS 1",
        [
          ["W", "", "09:20"],
          ["Ziel", "10:40", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([
      ["walk 3m to W 09:20 BUS 1 → 10:40 Ziel", "10:40"],
      ["09:03 Hbf RB 8 → 09:07 V ‖11m walk 2m‖ 09:20 W BUS 1 → 10:40 Ziel", "10:40"],
    ]);
  });

  // Origin: bug — page fallbacks after a walked change, 7ba3377 (PR #52, Flourish finding 6448), reworded in 022fd71 (PR #148); data invented
  test("after a change with a walk, what leaves Hbf lands within the tolerance of the earliest from there, walking first too", () => {
    // From Hbf the earliest walks to W for BUS F (09:40): RE S (11:00) is only walked to from Zentrum,
    // where nothing lands earlier.
    const { w, plan } = walkedChange(
      [["Hbf", "W", 3]],
      [
        "BUS F",
        [
          ["W", "", "09:10"],
          ["Ziel", "09:40", ""],
        ],
      ],
      [
        "RE S",
        [
          ["Hbf", "", "09:20"],
          ["Ziel", "11:00", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([["walk 8m to Hbf 09:20 RE S → 11:00 Ziel", "11:00"]]);
  });

  // Origin: bug — the page's detour rule pruned listed connections, 2371c7b (PR #114, Flourish finding 8028), reworded in 022fd71 (PR #148); data invented
  test("a train boarded where it starts is beaten by walking to it further on: the same landing, leaving later", () => {
    // From B walking to C for BUS 1 leaves at 10:30; boarding it at B leaves at 09:05: both land
    // at 10:50.
    const { w, plan } = missedAtB([
      "BUS 1",
      [
        ["B", "", "09:05"],
        ["C", "10:35", "10:40"],
        ["D", "10:50", ""],
      ],
    ]);
    w.walk("B", "C", 10);
    expect(lines(w, plan)).toEqual([["walk 10m to C 10:40 BUS 1 → 10:50 D", "10:50"]]);
  });

  // Origin: bug — fallbacks bounded by the fastest with any number of changes, 5310c86 (PR #129, Flourish finding 8922), reworded in 022fd71 (PR #148); data invented
  test("the earliest from there with any number of changes bounds the box, and is listed too", () => {
    // From B the earliest changes four times (09:40): RB 6 (10:20) lands within the hour after,
    // BUS 1 (10:50) doesn't.
    const hops: [string, string, string, string, string][] = [
      ["H 1", "B", "09:05", "C", "09:10"],
      ["H 2", "C", "09:12", "E", "09:17"],
      ["H 3", "E", "09:19", "F", "09:24"],
      ["H 4", "F", "09:26", "G", "09:31"],
      ["H 5", "G", "09:33", "D", "09:40"],
    ];
    const { w, plan } = missedAtB(
      ...hops.map(([label, from, dep, to, arr]): [string, [string, string, string][]] => [
        label,
        [
          [from, "", dep],
          [to, arr, ""],
        ],
      ]),
      [
        "RB 6",
        [
          ["B", "", "09:10"],
          ["D", "10:20", ""],
        ],
      ],
      [
        "BUS 1",
        [
          ["B", "", "09:05"],
          ["D", "10:50", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([
      [
        "09:05 H 1 → 09:10 C ‖2m⚠‖ 09:12 H 2 → 09:17 E ‖2m⚠‖ 09:19 H 3 → 09:24 F ‖2m⚠‖ 09:26 H 4 → 09:31 G ‖2m⚠‖ 09:33 H 5 → 09:40 D",
        "09:40",
      ],
      ["09:10 RB 6 → 10:20 D", "10:20"],
    ]);
  });

  // Origin: bug — page fallbacks after a walked change, 7ba3377 (PR #52, Flourish finding 6448), reworded in b140f4c (PR #146); data invented
  test("after a change with a walk, the same trains changed elsewhere: the one with more time stays", () => {
    // X to S, then Y: boarded at S with 2 minutes, or at T after a walk with 7: as soon there, it beats.
    const { w, plan } = walkedChange(
      [["S", "T", 3]],
      [
        "X",
        [
          ["Zentrum", "", "09:10"],
          ["S", "09:30", ""],
        ],
      ],
      [
        "Y",
        [
          ["S", "", "09:32"],
          ["T", "09:40", "09:40"],
          ["Ziel", "10:30", ""],
        ],
      ],
    );
    expect(lines(w, plan).map(([l]) => l)).toEqual(["09:10 X → 09:30 S ‖7m walk 3m‖ 09:40 T Y → 10:30 Ziel"]);
  });

  // Origin: feature — fallbacks of a change missed already, 71076a5 (page fallbacks through picks, no PR); data invented
  test("a change missed already (missed-by): fallbacks leave once one is there", () => {
    const w = new World("København");
    w.trip("ICE 2", [
      ["Frankfurt", "", "08:00"],
      ["Hamburg", "12:04", ""],
    ]);
    w.trip("RJ 384", [
      ["Hamburg", "", "12:00"],
      ["Schleswig", "13:30", "13:32"],
      ["København", "17:00", ""],
    ]);
    w.trip("RE 7", [
      ["Hamburg", "", "12:01"],
      ["Schleswig", "13:00", ""],
    ]);
    w.trip("S 1", [
      ["Hamburg", "", "12:05"],
      ["Schleswig", "13:20", ""],
    ]);
    const plan = w.plan([
      ["ICE 2", "Frankfurt", "Hamburg"],
      ["RJ 384", "Hamburg", "København"],
    ]);
    expect(lines(w, plan)).toEqual([["12:05 S 1 → 13:20 Schleswig ‖12m‖ 13:32 RJ 384 (back on plan)", "17:00"]]);
  });

  // Origin: feature — fallback candidates shared per station, 71076a5 (page fallbacks through picks, no PR); data invented
  test("the same candidates serve every plan changing there", () => {
    const w = hamburg();
    const shared = w.fallbacks();
    const a = w.plan([
      ["ICE 2", "Frankfurt", "Hamburg"],
      ["RJ 384", "Hamburg", "København"],
    ]);
    const b = w.plan([
      ["IC 5", "Kiel", "Hamburg"],
      ["RJ 384", "Hamburg", "Schleswig"],
      ["RE 9", "Schleswig", "København"],
    ]);
    for (const p of [a, b, a]) expect(shared.forChange(p, 0).map((f) => f.line)).toEqual(lines(w, p).map(([l]) => l));
  });

  // Origin: feature — fallback candidates per station and time, 71076a5 (page fallbacks through picks, no PR); data invented
  test("candidates per station and time: each plan its own", () => {
    const w = hamburg();
    const shared = w.fallbacks();
    const atHamburg = w.plan([
      ["ICE 2", "Frankfurt", "Hamburg"],
      ["RJ 384", "Hamburg", "København"],
    ]);
    // Missing a 12:00 departure too, at Altona.
    const atAltona = w.plan([
      ["RB 10", "Kiel", "Altona"],
      ["RE 11", "Altona", "København"],
    ]);
    const first = shared.forChange(atHamburg, 0).map((f) => f.line);
    expect(shared.forChange(atAltona, 0).map((f) => f.line)).toEqual(lines(w, atAltona).map(([l]) => l));
    expect(shared.forChange(atAltona, 0).map((f) => f.line)).not.toEqual(first);
  });

  // Origin: bug — fallback search filtered McRAPTOR's front instead of boarding right there, 7d9c157 (PR #146); data invented
  test("candidates boarding right there and all of them, from the same station and time: each its own", () => {
    // Hbf from 09:01: where the walked change's next train leaves (RB 6 only) and where RE 8 arrives (all).
    const { w, plan: walked } = walkedChange(
      [["Hbf", "W", 3]],
      [
        "BUS 5",
        [
          ["W", "", "09:05"],
          ["Ziel", "10:00", ""],
        ],
      ],
      [
        "RB 6",
        [
          ["Hbf", "", "09:02"],
          ["Ziel", "10:05", ""],
        ],
      ],
      [
        "RE 8",
        [
          ["Dorf", "", "08:00"],
          ["Hbf", "08:50", ""],
        ],
      ],
    );
    const atHbf = w.plan([
      ["RE 8", "Dorf", "Hbf"],
      ["ICE 1", "Hbf", "Ziel"],
    ]);
    const shared = w.fallbacks();
    for (const p of [walked, atHbf, walked])
      expect(shared.forChange(p, 0).map((f) => f.line)).toEqual(lines(w, p).map(([l]) => l));
    expect(lines(w, atHbf)).toEqual([["walk 3m to W 09:05 BUS 5 → 10:00 Ziel", "10:00"]]);
  });

  // Origin: feature — a train is taken where first caught, 71076a5 (page fallbacks through picks, no PR), reworded in b140f4c (PR #146); data invented
  test("a train is taken where it is first caught: changing to it further on leaves earlier and changes more", () => {
    // T calls at B at 09:30 too: S to C for it is beaten.
    const { w, plan } = missedAtB(
      [
        "T",
        [
          ["B", "", "09:30"],
          ["C", "09:40", "09:41"],
          ["D", "10:30", ""],
        ],
      ],
      [
        "S",
        [
          ["B", "", "09:05"],
          ["C", "09:15", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([["09:30 T → 10:30 D", "10:30"]]);
  });

  // Origin: feature — fallback tolerance, 71076a5 (page fallbacks through picks, no PR), reworded in 789b9d8 (PR #148); data invented
  test("at most the tolerance later than the earliest arrival from there", () => {
    // X lands first, at 09:40: Y at 10:40 is an hour later, Z at 10:41 a minute past it.
    const { w, plan } = missedAtB(
      [
        "X",
        [
          ["B", "", "09:10"],
          ["D", "09:40", ""],
        ],
      ],
      [
        "Y",
        [
          ["B", "", "09:20"],
          ["D", "10:40", ""],
        ],
      ],
      [
        "Z",
        [
          ["B", "", "09:30"],
          ["D", "10:41", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([
      ["09:10 X → 09:40 D", "09:40"],
      ["09:20 Y → 10:40 D", "10:40"],
    ]);
  });

  // Origin: feature — fallback ranking, 71076a5 (page fallbacks through picks, no PR); data invented
  test("same landing: fewer changes, then the bigger buffer, then the line", () => {
    const { w, plan } = missedAtB(
      [
        "Direct",
        [
          ["B", "", "09:10"],
          ["D", "10:30", ""],
        ],
      ],
      [
        "S 1",
        [
          ["B", "", "09:12"],
          ["C", "09:15", ""],
        ],
      ],
      [
        "S 2",
        [
          ["B", "", "09:14"],
          ["E", "09:16", ""],
        ],
      ],
      [
        "RB 3",
        [
          ["C", "", "09:45"],
          ["D", "10:30", ""],
        ],
      ],
      [
        "RB 4",
        [
          ["E", "", "09:26"],
          ["D", "10:30", ""],
        ],
      ],
    );
    // All land at 10:30, each leaving later than the one before, which changes less or waits longer:
    // the direct one first, then 30 minutes at C before 10 at E.
    expect(lines(w, plan)).toEqual([
      ["09:10 Direct → 10:30 D", "10:30"],
      ["09:12 S 1 → 09:15 C ‖30m‖ 09:45 RB 3 → 10:30 D", "10:30"],
      ["09:14 S 2 → 09:16 E ‖10m‖ 09:26 RB 4 → 10:30 D", "10:30"],
    ]);
    // All else equal, by the line, whatever order they are found in.
    const same: [string, string, string][] = [
      ["B", "", "09:30"],
      ["D", "10:30", ""],
    ];
    const tie = missedAtB(["RE 8", same], ["RE 9", same], ["RE 7", same]);
    expect(lines(tie.w, tie.plan).map(([l]) => l)).toEqual([
      "09:30 RE 7 → 10:30 D",
      "09:30 RE 8 → 10:30 D",
      "09:30 RE 9 → 10:30 D",
    ]);
  });

  // Origin: feature — back on plan, 71076a5 (page fallbacks through picks, no PR); data invented
  test("back on plan on the first train; not where the plan leaves the train as it leaves", () => {
    // Plan: RE 1 A→B, RE 2 B→C (missed), T C→X (left at X at 10:00, where it
    // leaves at 10:00), R 4 X→D. T also calls at B at 09:20.
    const w = new World("D");
    w.trip("RE 1", [
      ["A", "", "08:00"],
      ["B", "08:50", ""],
    ]);
    w.trip("RE 2", [
      ["B", "", "09:00"],
      ["C", "09:30", ""],
    ]);
    w.trip("T", [
      ["B", "", "09:20"],
      ["C", "09:39", "09:40"],
      ["X", "10:00", "10:00"],
      ["D", "10:40", ""],
    ]);
    w.trip("R 4", [
      ["X", "", "10:10"],
      ["D", "10:50", ""],
    ]);
    w.trip("S", [
      ["B", "", "09:05"],
      ["X", "09:55", ""],
    ]);
    const plan = w.plan([
      ["RE 1", "A", "B"],
      ["RE 2", "B", "C"],
      ["T", "C", "X"],
      ["R 4", "X", "D"],
    ]);
    // T from B: back on plan right away, no change; S to X for R 4 or T leaves earlier and changes.
    expect(lines(w, plan)).toEqual([["09:20 T (back on plan)", "10:50"]]);
    // Without T from B: S to X, then T leaving X as the plan leaves it is on its own.
    const v = new World("D");
    const trains: [string, [string, string, string][]][] = [
      [
        "RE 1",
        [
          ["A", "", "08:00"],
          ["B", "08:50", ""],
        ],
      ],
      [
        "RE 2",
        [
          ["B", "", "09:00"],
          ["C", "09:30", ""],
        ],
      ],
      [
        "T",
        [
          ["C", "", "09:40"],
          ["X", "10:00", "10:00"],
          ["D", "10:40", ""],
        ],
      ],
      [
        "R 4",
        [
          ["X", "", "10:10"],
          ["D", "10:50", ""],
        ],
      ],
      [
        "S",
        [
          ["B", "", "09:05"],
          ["X", "09:55", ""],
        ],
      ],
    ];
    for (const [label, stops] of trains) v.trip(label, stops);
    const plan2 = v.plan([
      ["RE 1", "A", "B"],
      ["RE 2", "B", "C"],
      ["T", "C", "X"],
      ["R 4", "X", "D"],
    ]);
    expect(lines(v, plan2)).toEqual([
      ["09:05 S → 09:55 X ‖5m‖ 10:00 T → 10:40 D", "10:40"],
      ["09:05 S → 09:55 X ‖15m‖ 10:10 R 4 (back on plan)", "10:50"],
    ]);
  });

  // Origin: feature — fallback drawing, 71076a5 (page fallbacks through picks, no PR); data invented
  test("drawn: the wait after the missed train, changes as usual, up to the plan's train", () => {
    const w = hamburg();
    const plan = w.plan([
      ["ICE 2", "Frankfurt", "Hamburg"],
      ["RJ 384", "Hamburg", "København"],
    ]);
    const [back, , own] = w.fallbacks().forChange(plan, 0);
    expect(back?.pieces.map((p) => [p.kind, p.info, p.warn])).toEqual([
      ["wait", "1m at Hamburg after the missed train", false],
      ["ride", "RE 7 · 12:01 Hamburg → 13:00 Schleswig", false],
      ["wait", "32m at Schleswig", false],
    ]);
    expect(own?.pieces.map((p) => [p.kind, p.info, p.warn])).toEqual([
      ["wait", "1m at Hamburg after the missed train", false],
      ["ride", "RE 7 · 12:01 Hamburg → 13:00 Schleswig", false],
      ["wait", "40m at Schleswig", false],
      ["ride", "RE 9 · 13:40 Schleswig → 17:30 København", false],
    ]);
  });

  // Origin: feature — fallback drawing, 71076a5 (page fallbacks through picks, no PR); data invented
  test("standing: back on plan ends the count; changes and buffer up to there", () => {
    // Plan: ICE 2 to Hamburg, RJ 384 on (left at København at 17:00).
    const w = hamburg();
    const plan = w.plan([
      ["ICE 2", "Frankfurt", "Hamburg"],
      ["RJ 384", "Hamburg", "København"],
    ]);
    const rejoin = rejoins(plan);
    expect([...rejoin.entries()].map(([t, at]) => [w.trips[t], clock(at)])).toEqual([
      ["ICE 2", "11:51"],
      ["RJ 384", "17:00"],
    ]);
    // S 1 to Altona (10 min), RJ 384 to Schleswig, RE 99 (3 min): back on plan
    // at the second train; the change after it doesn't count.
    w.trip("RE 99", [
      ["Schleswig", "", "13:33"],
      ["København", "16:59", ""],
    ]);
    const back = w.plan([
      ["S 1", "Hamburg", "Altona"],
      ["RJ 384", "Altona", "Schleswig"],
      ["RE 99", "Schleswig", "København"],
    ]);
    expect(standing(back, rejoin, ms("17:00"))).toEqual({
      back: 1,
      changes: 1,
      slack: ms("00:10"),
      lands: ms("17:00"),
    });
    // RE 7 to Schleswig (40 min), RE 9: on its own, both changes count.
    const own = w.plan([
      ["RE 7", "Hamburg", "Schleswig"],
      ["RE 9", "Schleswig", "København"],
    ]);
    expect(standing(own, rejoin, ms("17:00"))).toEqual({
      back: null,
      changes: 1,
      slack: ms("00:40"),
      lands: ms("17:30"),
    });
    // Direct: no change, no buffer to compare.
    const direct = w.plan([["RJ 386", "Hamburg", "København"]]);
    expect(standing(direct, rejoin, ms("17:00"))).toEqual({
      back: null,
      changes: 0,
      slack: Infinity,
      lands: ms("19:00"),
    });
  });

  // Origin: feature — fallback text, 71076a5 (page fallbacks through picks, no PR); data invented
  test("text order: before, after, the same", () => {
    expect([byText("RE 7", "RE 8"), byText("RE 8", "RE 7"), byText("RE 8", "RE 8"), byText("Z", "a")]).toEqual([
      -1, 1, 0, -1,
    ]);
  });

  // Origin: feature — fallback text, 71076a5 (page fallbacks through picks, no PR); data invented
  test("arrive: when it lands and how much later than planned", () => {
    expect([arrive(ms("17:30"), ms("17:00"), clock), arrive(ms("16:50"), ms("17:00"), clock)]).toEqual([
      "17:30 (+30m)",
      "16:50 (+0m)",
    ]);
  });
});

/** A train from `from` at `dep` to `to` at `arr`, no stops between, for `missedAtB`. */
const hop = (
  label: string,
  from: string,
  dep: string,
  to: string,
  arr: string,
): [string, [string, string, string][]] => [
  label,
  [
    [from, "", dep],
    [to, arr, ""],
  ],
];

describe("fallbacks: every one no other beats on departure, arrival, changes and buffer, by landing", () => {
  // Origin: feature — fallbacks are McRAPTOR's front from the change, 2b7c979 (PR #146); data invented
  test("a later departure with the same arrival, changes and worst buffer replaces an earlier one", () => {
    const { w, plan } = missedAtB(hop("X", "B", "09:05", "D", "10:00"), hop("Y", "B", "09:20", "D", "10:00"));
    expect(lines(w, plan)).toEqual([["09:20 Y → 10:00 D", "10:00"]]);
  });

  // Origin: feature — fallbacks are McRAPTOR's front from the change, 2b7c979 (PR #146); data invented
  test("an earlier departure whose worst buffer is bigger stays next to a later one", () => {
    // To RB 3 at C (09:45): S 1 leaves B at 09:05 (30 minutes at C), S 2 at 09:20 (5 minutes).
    // S 0 and S 9 leave before S 1 with less time at C: beaten by it, whatever they'd rank.
    const { w, plan } = missedAtB(
      hop("S 0", "B", "09:02", "C", "09:25"),
      hop("S 9", "B", "09:03", "C", "09:30"),
      hop("S 1", "B", "09:05", "C", "09:15"),
      hop("S 2", "B", "09:20", "C", "09:40"),
      hop("RB 3", "C", "09:45", "D", "10:30"),
    );
    expect(lines(w, plan)).toEqual([
      ["09:05 S 1 → 09:15 C ‖30m‖ 09:45 RB 3 → 10:30 D", "10:30"],
      ["09:20 S 2 → 09:40 C ‖5m‖ 09:45 RB 3 → 10:30 D", "10:30"],
    ]);
  });

  // Origin: feature — fallbacks are McRAPTOR's front from the change, 2b7c979 (PR #146); data invented
  test("the next direct train is listed next to an earlier landing with a change", () => {
    // S 1 to C, then RB 3 lands first; RB 4 to RB 6 land later with less time at C: beaten.
    const { w, plan } = missedAtB(
      hop("S 1", "B", "09:05", "C", "09:15"),
      hop("RB 3", "C", "09:30", "D", "09:50"),
      hop("RB 4", "C", "09:20", "D", "09:55"),
      hop("RB 5", "C", "09:22", "D", "09:58"),
      hop("RB 6", "C", "09:24", "D", "09:59"),
      hop("ICE 7", "B", "10:00", "D", "10:40"),
    );
    expect(lines(w, plan)).toEqual([
      ["09:05 S 1 → 09:15 C ‖15m‖ 09:30 RB 3 → 09:50 D", "09:50"],
      ["10:00 ICE 7 → 10:40 D", "10:40"],
    ]);
  });

  // Origin: feature — fallbacks are McRAPTOR's front from the change, 2b7c979 (PR #146); data invented
  test("all of them, however many", () => {
    const { w, plan } = missedAtB(
      hop("X 1", "B", "09:10", "D", "09:40"),
      hop("X 2", "B", "09:20", "D", "09:50"),
      hop("X 3", "B", "09:30", "D", "10:00"),
      hop("X 4", "B", "09:40", "D", "10:10"),
    );
    expect(lines(w, plan)).toEqual([
      ["09:10 X 1 → 09:40 D", "09:40"],
      ["09:20 X 2 → 09:50 D", "09:50"],
      ["09:30 X 3 → 10:00 D", "10:00"],
      ["09:40 X 4 → 10:10 D", "10:10"],
    ]);
  });

  // Origin: feature — fallbacks are McRAPTOR's front from the change, 2b7c979 (PR #146); data invented
  test("the earliest landing first, though it leaves first and changes most", () => {
    const { w, plan } = missedAtB(
      hop("S 1", "B", "09:05", "C", "09:10"),
      hop("S 2", "C", "09:15", "E", "09:20"),
      hop("RB 3", "E", "09:25", "D", "09:35"),
      hop("RE 4", "B", "09:20", "D", "09:45"),
      hop("ICE 5", "B", "09:50", "D", "10:10"),
    );
    expect(lines(w, plan)).toEqual([
      ["09:05 S 1 → 09:10 C ‖5m‖ 09:15 S 2 → 09:20 E ‖5m‖ 09:25 RB 3 → 09:35 D", "09:35"],
      ["09:20 RE 4 → 09:45 D", "09:45"],
      ["09:50 ICE 5 → 10:10 D", "10:10"],
    ]);
  });
});
