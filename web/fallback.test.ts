import { describe, expect, test } from "bun:test";
import { type Connection, type Step, type Stretch, callsOf } from "./model";
import { Fallbacks, arrive, byText, fallbackLines, standing, transfers } from "./fallback";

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
      limits: {
        origin: 0,
        destination: this.station(this.destination),
        from: 0,
        until: 0,
        maxDuration: 0,
        maxChanges: 0,
        missedBy: 5 * 60e3,
        minTransfer: 5 * 60e3,
        lowerBound: null,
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
  test("making every change first, each part the earliest back on plan first, then by landing, changes and buffer", () => {
    // Origin: bug — fallbacks missing a change were ranked in among those that work, and S 3
    // came before RE 7, so the top suggestion could depend on a train waiting; hunter review
    // round 848 on PR #146; data invented. As the list: those missing a change after, under
    // "Only if a train waits".
    const w = hamburg();
    // RE 13 from Altona as RJ 384 leaves there, for S 3 to miss.
    w.trip("RE 13", [
      ["Altona", "", "12:25"],
      ["København", "17:20", ""],
    ]);
    const plan = w.plan([
      ["ICE 2", "Frankfurt", "Hamburg"],
      ["RJ 384", "Hamburg", "København"],
    ]);
    // S 1 is back on RJ 384 at Altona, RE 7 only at Schleswig; RJ 386 at 14:01, the window's end, leaves latest.
    // S 3 misses RE 13 at Altona by a minute, within the search's missed-by (5m): listed as the
    // list does, after all that make every change, though it lands before RJ 386. Before
    // fallbacks made every change, it was never there. RJ 384 it would catch there, a minute
    // after it left: never a fallback.
    const found = w.fallbacks().forChange(plan, 0);
    expect(found.map((a) => [a.line, clock(a.lands), a.missed])).toEqual([
      ["12:05 S 1 → 12:15 Altona ‖10m‖ 12:25 RJ 384 (back on plan)", "17:00", false],
      ["12:01 RE 7 → 13:00 Schleswig ‖32m‖ 13:32 RJ 384 (back on plan)", "17:00", false],
      ["12:01 RE 7 → 13:00 Schleswig ‖40m‖ 13:40 RE 9 → 17:30 København", "17:30", false],
      ["14:01 RJ 386 → 19:00 København", "19:00", false],
      ["12:10 S 3 → 12:26 Altona ‖missed 1m✗‖ 12:25 RE 13 → 17:20 København", "17:20", true],
    ]);
  });

  test("catching the plan's train counts only before the plan leaves it", () => {
    const w = hamburg();
    const plan = w.plan([
      ["IC 5", "Kiel", "Hamburg"],
      ["RJ 384", "Hamburg", "Schleswig"],
      ["RE 9", "Schleswig", "København"],
    ]);
    // S 1 to Altona, then RJ 384 on to København (17:00) is never back (the plan leaves RJ 384 at
    // Schleswig) and leaves later than RE 7 to it: a fallback of its own. Once its count to the
    // back ride ended the search, riding on never came up. S 3 reaches Altona a minute after
    // RJ 384 left: catching the missed train, no fallback.
    expect(lines(w, plan)).toEqual([
      ["12:05 S 1 → 12:15 Altona ‖10m‖ 12:25 RJ 384 (back on plan)", "17:30"],
      ["12:01 RE 7 → 13:00 Schleswig ‖40m‖ 13:40 RE 9 (back on plan)", "17:30"],
      ["12:01 RE 7 → 13:00 Schleswig ‖32m‖ 13:32 RJ 384 → 17:00 København", "17:00"],
      ["12:05 S 1 → 12:15 Altona ‖10m‖ 12:25 RJ 384 → 17:00 København", "17:00"],
      ["14:01 RJ 386 → 19:00 København", "19:00"],
    ]);
  });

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

  test("nothing within two hours after the missed train: none", () => {
    const w = new World("D");
    w.trip("RE 1", [
      ["A", "", "08:00"],
      ["B", "08:50", ""],
    ]);
    w.trip("RE 2", [
      ["B", "", "09:00"],
      ["D", "09:30", ""],
    ]);
    w.trip("RE 3", [
      ["B", "", "11:02"],
      ["D", "11:30", ""],
    ]);
    const plan = w.plan([
      ["RE 1", "A", "B"],
      ["RE 2", "B", "D"],
    ]);
    expect(lines(w, plan)).toEqual([]);
    expect(() => w.fallbacks().forChange(plan, 1)).toThrow();
  });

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

  test("after a change with a walk, a fallback walked to at the window's end stays", () => {
    // The window from Hbf ends at 11:01, but walking from Zentrum at 10:57 still catches ICE 5.
    const { w, plan } = walkedChange(
      [],
      [
        "ICE 5",
        [
          ["Hbf", "", "11:05"],
          ["Ziel", "12:05", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([["walk 8m to Hbf 11:05 ICE 5 → 12:05 Ziel", "12:05"]]);
  });

  test("after a change with a walk, fallbacks walk only from where the train arrived", () => {
    // Shown from Zentrum: one walking from Hbf to ZOB or back to Zentrum would be shown as a walk from Zentrum.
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
    expect(lines(w, plan)).toEqual([["09:05 Hbf ICE 2 → 10:05 Ziel", "10:05"]]);
  });

  test("after a change with a walk, a train boarded right there stays when only a walk from there beats it", () => {
    // From Hbf, walking to W for BUS 5 (09:02 → 10:00) beats RB 6 (09:02 → 10:05), but walks from
    // Hbf aren't shown, and from Zentrum both leave before the window: RB 6 must not go with it.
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

  // Origin: bug — a walked-to copy exempted the first train riding through the arrival station, hunter review round 880 on PR #146; data invented
  test("after a change with a walk, a train riding through the arrival is beaten by itself walked to further on", () => {
    const { w, plan } = walkedChange(
      [["Zentrum", "W", 5]],
      [
        "STR 9",
        [
          ["Hbf", "", "09:16"],
          ["Zentrum", "09:20", "09:20"],
          ["W", "09:40", "09:40"],
          ["Ziel", "10:40", ""],
        ],
      ],
    );
    expect(lines(w, plan).map(([l]) => l)).toEqual(["walk 5m to W 09:40 STR 9 → 10:40 Ziel"]);
  });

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
    // RB 8 to W, then the walk back to Zentrum for STR 9.
    const walkedBack = walkedChange(
      [["W", "Zentrum", 5]],
      [
        "RB 8",
        [
          ["Hbf", "", "09:03"],
          ["W", "09:07", ""],
        ],
      ],
    );
    for (const [label, stops] of zentrum) walkedBack.w.trip(label, stops);
    expect(lines(walkedBack.w, walkedBack.plan)).toEqual(expected);
  });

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

  test("after a change with a walk, riding back to go on as a connection the best from Zentrum beat is no fallback", () => {
    // Origin: bug — a ride back to the arrival station was listed for a continuation the arrival
    // station's fallbacks beat, hunter review round 864 on PR #146; data invented.
    // From Zentrum Y1 + F beats Z1 + F (leaves later, lands with it): R back to Zentrum for Z1 + F
    // goes on as a connection beaten there.
    const { w, plan } = walkedChange(
      [],
      [
        "R",
        [
          ["Hbf", "", "09:05"],
          ["Zentrum", "09:10", ""],
        ],
      ],
      [
        "Z1",
        [
          ["Zentrum", "", "09:40"],
          ["D", "09:55", ""],
        ],
      ],
      [
        "Y1",
        [
          ["Zentrum", "", "09:50"],
          ["C", "10:00", ""],
        ],
      ],
      [
        "F",
        [
          ["D", "", "10:00"],
          ["C", "10:03", "10:05"],
          ["Ziel", "11:00", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([["09:50 Y1 → 10:00 C ‖5m‖ 10:05 F → 11:00 Ziel", "11:00"]]);
  });

  test("after a change with a walk, a fallback from Hbf is not beaten by one from Zentrum where it is elsewhere", () => {
    // Origin: bug — a fallback was compared with the arrival station's fallbacks where it wasn't at
    // that station, hunter review round 868 on PR #146; data invented.
    // RE 3 leaves Zentrum later than IC 7 leaves X and lands with it, but who is at Hbf at 09:01 is
    // at Zentrum at 09:09 at the earliest, after RE 3 has left: BUS 5 + IC 7 is theirs.
    const { w, plan } = walkedChange(
      [["Hbf", "Zentrum", 8]],
      [
        "BUS 5",
        [
          ["Hbf", "", "09:01"],
          ["X", "09:02", ""],
        ],
      ],
      [
        "IC 7",
        [
          ["X", "", "09:07"],
          ["Ziel", "10:30", ""],
        ],
      ],
      [
        "RE 3",
        [
          ["Zentrum", "", "09:08"],
          ["Ziel", "10:30", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([
      ["09:08 RE 3 → 10:30 Ziel", "10:30"],
      ["09:01 Hbf BUS 5 → 09:02 X ‖5m‖ 09:07 IC 7 → 10:30 Ziel", "10:30"],
    ]);
    // Walked to X, or riding through Y after X, BUS 5 + IC 7 is not at Zentrum either.
    const re3: [string, [string, string, string][]] = [
      "RE 3",
      [
        ["Zentrum", "", "09:08"],
        ["Ziel", "10:30", ""],
      ],
    ];
    const walked = walkedChange(
      [
        ["Hbf", "Zentrum", 8],
        ["V", "X", 1],
      ],
      [
        "BUS 5",
        [
          ["Hbf", "", "09:01"],
          ["V", "09:02", ""],
        ],
      ],
      [
        "IC 7",
        [
          ["X", "", "09:08"],
          ["Ziel", "10:30", ""],
        ],
      ],
      re3,
    );
    expect(lines(walked.w, walked.plan)).toEqual([
      ["09:08 RE 3 → 10:30 Ziel", "10:30"],
      ["09:01 Hbf BUS 5 → 09:02 V ‖5m walk 1m‖ 09:08 X IC 7 → 10:30 Ziel", "10:30"],
    ]);
    const through = walkedChange(
      [["Hbf", "Zentrum", 8]],
      [
        "BUS 5",
        [
          ["Hbf", "", "09:01"],
          ["X", "09:02", ""],
        ],
      ],
      [
        "IC 7",
        [
          ["X", "", "09:07"],
          ["Y", "09:08", "09:08"],
          ["Ziel", "10:30", ""],
        ],
      ],
      re3,
    );
    expect(lines(through.w, through.plan)).toEqual([
      ["09:08 RE 3 → 10:30 Ziel", "10:30"],
      ["09:01 Hbf BUS 5 → 09:02 X ‖5m‖ 09:07 IC 7 → 10:30 Ziel", "10:30"],
    ]);
  });

  test("after a change with a walk, riding through Zentrum to go on as a connection beaten there is no fallback", () => {
    // Origin: bug — a fallback was compared with the arrival station's fallbacks where it wasn't at
    // that station, hunter review round 868 on PR #146; data invented.
    // From Zentrum BUS 1 beats STR 9 (leaves later, lands with it): RB 8 + STR 9 through Zentrum
    // goes on there as a connection beaten there, and who is at Hbf could ride to Zentrum for BUS 1.
    const { w, plan } = walkedChange(
      [],
      [
        "RB 8",
        [
          ["Hbf", "", "09:03"],
          ["S", "09:08", ""],
        ],
      ],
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
          ["Zentrum", "", "09:25"],
          ["Ziel", "10:40", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([["09:25 BUS 1 → 10:40 Ziel", "10:40"]]);
  });

  test("after a change with a walk, a train only passing Zentrum doesn't go on from there", () => {
    // Origin: bug — a fallback was dropped for one from a stop its train only passes, hunter
    // review round 877 on PR #146; data invented.
    // STR 9 passes Zentrum without stopping (cancelled there): who rides RB 8 + STR 9 can't get
    // off there for BUS 1, and BUS 1 is out of reach from Hbf (the only walk is Zentrum → Hbf).
    const { w, plan } = walkedChange(
      [],
      [
        "RB 8",
        [
          ["Hbf", "", "09:03"],
          ["S", "09:08", ""],
        ],
      ],
      [
        "STR 9",
        [
          ["S", "", "09:14"],
          ["Zentrum", "09:20", "09:20"],
          ["Ziel", "10:40", ""],
        ],
      ],
      [
        "BUS 1",
        [
          ["Zentrum", "", "09:25"],
          ["Ziel", "10:40", ""],
        ],
      ],
    );
    const str9 = w.trips.indexOf("STR 9");
    w.pieces = w.pieces.map((p) => (p.trip === str9 ? { ...p, skips: [1] } : p));
    expect(lines(w, plan)).toEqual([
      ["09:25 BUS 1 → 10:40 Ziel", "10:40"],
      ["09:03 Hbf RB 8 → 09:08 S ‖6m‖ 09:14 STR 9 → 10:40 Ziel", "10:40"],
    ]);
  });

  test("after a change with a walk, the first train riding through Zentrum to go on as a connection beaten there is no fallback", () => {
    // Origin: bug — riding through on the first train was never compared, hunter review round
    // 877 on PR #146; data invented.
    // From Zentrum BUS 1 beats STR 9 (leaves later, lands with it): STR 9 boarded at Hbf goes on
    // there as a connection beaten there, and who is at Hbf could ride to Zentrum for BUS 1.
    const { w, plan } = walkedChange(
      [],
      [
        "STR 9",
        [
          ["Hbf", "", "09:16"],
          ["Zentrum", "09:20", "09:20"],
          ["Ziel", "10:40", ""],
        ],
      ],
      [
        "BUS 1",
        [
          ["Zentrum", "", "09:25"],
          ["Ziel", "10:40", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([["09:25 BUS 1 → 10:40 Ziel", "10:40"]]);
  });

  test("after a change with a walk, riding through Zentrum goes on from there, not from where it was boarded", () => {
    // Origin: bug — a fallback was compared with the arrival station's fallbacks where it wasn't at
    // that station, hunter review round 868 on PR #146; data invented.
    // EXP is the fastest from Zentrum, so STR 9 from there (95 minutes) is over the hour. BUS 1
    // leaves Zentrum at 09:16, before STR 9 is there, so who rides RB 8 + STR 9 can't take it,
    // though it leaves after STR 9 leaves S.
    const { w, plan } = walkedChange(
      [],
      [
        "EXP",
        [
          ["Zentrum", "", "09:02"],
          ["Ziel", "09:32", ""],
        ],
      ],
      [
        "RB 8",
        [
          ["Hbf", "", "09:03"],
          ["S", "09:08", ""],
        ],
      ],
      [
        "STR 9",
        [
          ["S", "", "09:14"],
          ["Mitte", "09:17", "09:17"],
          ["Zentrum", "09:20", "09:20"],
          ["Ziel", "10:55", ""],
        ],
      ],
      [
        "BUS 1",
        [
          ["Zentrum", "", "09:16"],
          ["Ziel", "10:45", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([
      ["09:02 EXP → 09:32 Ziel", "09:32"],
      ["09:16 BUS 1 → 10:45 Ziel", "10:45"],
      ["09:03 Hbf RB 8 → 09:08 S ‖6m‖ 09:14 STR 9 → 10:55 Ziel", "10:55"],
    ]);
  });

  // Kill mutants of `noWorse` and `goingOn` (dropping a criterion, counting changes or buffers
  // otherwise): a ride back goes on as a connection not listed from Zentrum only when that one is
  // over the hour there (else it is listed or beaten there). EXP 09:02 → 09:32 is the fastest from
  // Zentrum, so what leaves it takes at most 90 minutes; R rides back there. Data invented.
  const overTheHour = (
    walks: [string, string, number][],
    ...trains: [string, [string, string, string][]][]
  ): [string, string][] => {
    const { w, plan } = walkedChange(
      walks,
      [
        "EXP",
        [
          ["Zentrum", "", "09:02"],
          ["Ziel", "09:32", ""],
        ],
      ],
      [
        "R",
        [
          ["Hbf", "", "09:05"],
          ["Zentrum", "09:10", ""],
        ],
      ],
      ...trains,
    );
    return lines(w, plan);
  };

  test("after a change with a walk, a ride back to walk on over the hour from Zentrum leaves when the walk starts", () => {
    // Kills counting the walk from Zentrum to W otherwise: R, the walk and BUS 1 go on from
    // Zentrum at 09:17 (BUS 1 at 09:20 less the walk), so L at 09:12 doesn't cover them.
    expect(
      overTheHour(
        [["Zentrum", "W", 3]],
        [
          "BUS 1",
          [
            ["W", "", "09:20"],
            ["Ziel", "10:50", ""],
          ],
        ],
        [
          "L",
          [
            ["Zentrum", "", "09:12"],
            ["Ziel", "10:40", ""],
          ],
        ],
      ),
    ).toEqual([
      ["09:02 EXP → 09:32 Ziel", "09:32"],
      ["09:12 L → 10:40 Ziel", "10:40"],
      ["09:05 Hbf R → 09:10 Zentrum ‖7m walk 3m‖ 09:20 W BUS 1 → 10:50 Ziel", "10:50"],
    ]);
  });

  test("after a change with a walk, a ride back to a connection over the hour from Zentrum landing first stays", () => {
    // Kills dropping the arrival from `noWorse`: L leaves Zentrum later but lands later than Q.
    expect(
      overTheHour(
        [],
        [
          "Q",
          [
            ["Zentrum", "", "09:15"],
            ["Ziel", "10:50", ""],
          ],
        ],
        [
          "L",
          [
            ["Zentrum", "", "09:30"],
            ["Ziel", "10:55", ""],
          ],
        ],
      ),
    ).toEqual([
      ["09:02 EXP → 09:32 Ziel", "09:32"],
      ["09:05 Hbf R → 09:10 Zentrum ‖5m‖ 09:15 Q → 10:50 Ziel", "10:50"],
      ["09:30 L → 10:55 Ziel", "10:55"],
    ]);
  });

  test("after a change with a walk, a ride back to a connection over the hour from Zentrum changing less stays", () => {
    // Kills dropping the changes from `noWorse`, and counting the walk between Q 1 and Q 2 as a
    // change: L 1–L 3 leaves later, lands earlier, with as much buffer, but changes twice.
    expect(
      overTheHour(
        [["M", "N", 5]],
        [
          "Q 1",
          [
            ["Zentrum", "", "09:15"],
            ["M", "09:30", ""],
          ],
        ],
        [
          "Q 2",
          [
            ["N", "", "09:45"],
            ["Ziel", "10:50", ""],
          ],
        ],
        [
          "L 1",
          [
            ["Zentrum", "", "09:20"],
            ["O", "09:30", ""],
          ],
        ],
        [
          "L 2",
          [
            ["O", "", "09:40"],
            ["P", "09:50", ""],
          ],
        ],
        [
          "L 3",
          [
            ["P", "", "10:00"],
            ["Ziel", "10:48", ""],
          ],
        ],
      ),
    ).toEqual([
      ["09:02 EXP → 09:32 Ziel", "09:32"],
      ["09:20 L 1 → 09:30 O ‖10m‖ 09:40 L 2 → 09:50 P ‖10m‖ 10:00 L 3 → 10:48 Ziel", "10:48"],
      ["09:05 Hbf R → 09:10 Zentrum ‖5m‖ 09:15 Q 1 → 09:30 M ‖10m walk 5m‖ 09:45 N Q 2 → 10:50 Ziel", "10:50"],
    ]);
  });

  test("after a change with a walk, a ride back to a connection over the hour from Zentrum leaving after one listed stays", () => {
    // Origin: mutant — Stryker on CI; data invented. Kills counting the walk between Q 1 and Q 2
    // as one before Q 1 (moving its departure 5 minutes earlier): L 1–L 2 leaves at 09:17, before
    // Q 1, so it doesn't cover it, but would cover a departure at 09:15.
    expect(
      overTheHour(
        [["M", "N", 5]],
        [
          "Q 1",
          [
            ["Zentrum", "", "09:20"],
            ["M", "09:30", ""],
          ],
        ],
        [
          "Q 2",
          [
            ["N", "", "09:45"],
            ["Ziel", "10:55", ""],
          ],
        ],
        [
          "L 1",
          [
            ["Zentrum", "", "09:17"],
            ["O", "09:25", ""],
          ],
        ],
        [
          "L 2",
          [
            ["O", "", "09:35"],
            ["Ziel", "10:45", ""],
          ],
        ],
      ),
    ).toEqual([
      ["09:02 EXP → 09:32 Ziel", "09:32"],
      ["09:17 L 1 → 09:25 O ‖10m‖ 09:35 L 2 → 10:45 Ziel", "10:45"],
      ["09:05 Hbf R → 09:10 Zentrum ‖10m‖ 09:20 Q 1 → 09:30 M ‖10m walk 5m‖ 09:45 N Q 2 → 10:55 Ziel", "10:55"],
    ]);
  });

  test("after a change with a walk, a ride back to a connection over the hour from Zentrum with more buffer stays", () => {
    // Kills dropping the buffer from `noWorse`: L 1–L 2 leaves later, lands with Q 1–Q 2, changes
    // as often, with 5 minutes to Q 1–Q 2's 15. From Hbf, R and either ties (5 minutes at worst).
    expect(
      overTheHour(
        [],
        [
          "Q 1",
          [
            ["Zentrum", "", "09:15"],
            ["M", "09:30", ""],
          ],
        ],
        [
          "Q 2",
          [
            ["M", "", "09:45"],
            ["Ziel", "10:50", ""],
          ],
        ],
        [
          "L 1",
          [
            ["Zentrum", "", "09:21"],
            ["O", "09:30", ""],
          ],
        ],
        [
          "L 2",
          [
            ["O", "", "09:35"],
            ["Ziel", "10:50", ""],
          ],
        ],
      ),
    ).toEqual([
      ["09:02 EXP → 09:32 Ziel", "09:32"],
      ["09:21 L 1 → 09:30 O ‖5m‖ 09:35 L 2 → 10:50 Ziel", "10:50"],
      ["09:05 Hbf R → 09:10 Zentrum ‖5m‖ 09:15 Q 1 → 09:30 M ‖15m‖ 09:45 Q 2 → 10:50 Ziel", "10:50"],
    ]);
  });

  test("after a change with a walk, a ride back to a connection over the hour from Zentrum: its worst buffer counts", () => {
    // Kills taking another buffer than the worst after riding back (the largest, or summing the
    // times): Q 1–Q 3 has 15 and 5 minutes, L 1–L 3, leaving later and landing with it, 10 and 5.
    // From Hbf, R and either ties (5 minutes at worst): R and L 1–L 3 is listed from Zentrum.
    expect(
      overTheHour(
        [],
        [
          "Q 1",
          [
            ["Zentrum", "", "09:15"],
            ["M", "09:30", ""],
          ],
        ],
        [
          "Q 2",
          [
            ["M", "", "09:45"],
            ["N", "10:00", ""],
          ],
        ],
        [
          "Q 3",
          [
            ["N", "", "10:05"],
            ["Ziel", "10:50", ""],
          ],
        ],
        [
          "L 1",
          [
            ["Zentrum", "", "09:21"],
            ["O", "09:30", ""],
          ],
        ],
        [
          "L 2",
          [
            ["O", "", "09:40"],
            ["P", "09:50", ""],
          ],
        ],
        [
          "L 3",
          [
            ["P", "", "09:55"],
            ["Ziel", "10:50", ""],
          ],
        ],
      ),
    ).toEqual([
      ["09:02 EXP → 09:32 Ziel", "09:32"],
      ["09:21 L 1 → 09:30 O ‖10m‖ 09:40 L 2 → 09:50 P ‖5m‖ 09:55 L 3 → 10:50 Ziel", "10:50"],
    ]);
  });

  test("after a change with a walk, a ride back to a connection over the hour from Zentrum back on plan stays", () => {
    // Kills dropping when back on the plan from `noWorse` (or never back counting as first), and
    // not carrying it over to the connection after riding back: L leaves Zentrum later and lands
    // earlier, but never back; Q rides on to ICE 1, which it overtook, over the hour from
    // Zentrum (EXP the fastest). Data invented.
    const w = new World("Ziel");
    w.trip("STR 4", [
      ["Dorf", "", "08:00"],
      ["Zentrum", "08:30", ""],
    ]);
    w.walk("Zentrum", "Hbf", 8);
    w.trip("ICE 1", [
      ["Hbf", "", "09:00"],
      ["K", "10:40", "10:42"],
      ["Ziel", "11:00", ""],
    ]);
    w.trip("EXP", [
      ["Zentrum", "", "09:02"],
      ["Ziel", "09:32", ""],
    ]);
    w.trip("R", [
      ["Hbf", "", "09:05"],
      ["Zentrum", "09:10", ""],
    ]);
    w.trip("Q", [
      ["Zentrum", "", "09:15"],
      ["K", "10:30", ""],
    ]);
    w.trip("L", [
      ["Zentrum", "", "09:30"],
      ["Ziel", "10:55", ""],
    ]);
    const plan = w.plan([
      ["STR 4", "Dorf", "Zentrum"],
      ["walk", "Zentrum", "Hbf"],
      ["ICE 1", "Hbf", "Ziel"],
    ]);
    expect(lines(w, plan)).toEqual([
      ["09:05 Hbf R → 09:10 Zentrum ‖5m‖ 09:15 Q → 10:30 K ‖12m‖ 10:42 ICE 1 (back on plan)", "11:00"],
      ["09:02 EXP → 09:32 Ziel", "09:32"],
      ["09:30 L → 10:55 Ziel", "10:55"],
    ]);
  });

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

  test("after a change with a walk, what leaves Hbf is bounded by the fastest from there, walking first too", () => {
    // From Hbf the fastest walks to W for BUS F (33m): RE S (100m) is only walked to from Zentrum.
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

  test("bounded by the fastest: a train boarded where it starts takes too long, walked to further on it doesn't", () => {
    // From B walking to C for BUS 1 takes 20m; boarding it at B at 09:05 takes 105m, over the
    // fastest's hour.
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

  test("any number of changes, bounded by the fastest with any number, as the server's", () => {
    // From B the fastest changes four times (35m) and is listed: fallbacks have no change limit,
    // the criteria prefer fewer. RB 6 (70m) is within its hour, BUS 1 (105m) is not.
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

  test("after a change with a walk, a ride back to a train past the window stays", () => {
    // STR 9 leaves Zentrum after the window from there.
    const { w, plan } = walkedChange(
      [],
      [
        "RB 8",
        [
          ["Hbf", "", "10:58"],
          ["Zentrum", "11:02", ""],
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
    expect(lines(w, plan)).toEqual([["10:58 Hbf RB 8 → 11:02 Zentrum ‖3m⚠‖ 11:05 STR 9 → 11:40 Ziel", "11:40"]]);
  });

  test("after a change with a walk, the missed train is no fallback where the plan boards it", () => {
    // Origin: bug — a fallback boarded the missed train itself after a walk change, hunter
    // review round 858 on PR #146; data invented. STR 9 rides to Hbf, where ICE 1 left at
    // 09:00, within missed-by: catching the missed train, not a fallback. Without a walk the
    // way out and back never comes back to the origin; the same rule either way.
    const { w, plan } = walkedChange(
      [],
      [
        "STR 9",
        [
          ["Zentrum", "", "09:01"],
          ["Hbf", "09:03", ""],
        ],
      ],
      [
        "ICE 3",
        [
          ["Hbf", "", "10:00"],
          ["Ziel", "11:00", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([["10:00 Hbf ICE 3 → 11:00 Ziel", "11:00"]]);
  });

  test("after a change with a walk, the missed train overtaken and boarded further on is a fallback", () => {
    // Origin: bug — a fallback boarded the missed train itself after a walk change, hunter
    // review round 858 on PR #146; data invented. IC 7 overtakes ICE 1 to Mitte: boarding it
    // there is getting back on the plan; STR 9 to it at Hbf, where the plan boards it, isn't.
    const w = new World("Ziel");
    w.trip("STR 4", [
      ["Dorf", "", "08:00"],
      ["Zentrum", "08:30", ""],
    ]);
    w.walk("Zentrum", "Hbf", 8);
    w.trip("ICE 1", [
      ["Hbf", "", "09:00"],
      ["Mitte", "09:40", "09:41"],
      ["Ziel", "10:00", ""],
    ]);
    w.trip("STR 9", [
      ["Zentrum", "", "09:01"],
      ["Hbf", "09:03", ""],
    ]);
    w.trip("IC 7", [
      ["Hbf", "", "09:10"],
      ["Mitte", "09:30", ""],
    ]);
    const plan = w.plan([
      ["STR 4", "Dorf", "Zentrum"],
      ["walk", "Zentrum", "Hbf"],
      ["ICE 1", "Hbf", "Ziel"],
    ]);
    expect(lines(w, plan)).toEqual([["09:10 Hbf IC 7 → 09:30 Mitte ‖11m‖ 09:41 ICE 1 (back on plan)", "10:00"]]);
  });

  test("the missed train caught further on after it left there is no fallback", () => {
    // Origin: bug — S 9 reached C 3 minutes after the missed ICE 1 left there, within missed-by,
    // and boarded it: catching the missed train, listed as a fallback; hunter review round 861 on
    // PR #146; data invented. Boarded further on only by its departure there: having overtaken it.
    const w = new World("D");
    w.trip("RE 1", [
      ["A", "", "08:00"],
      ["B", "08:50", ""],
    ]);
    w.trip("ICE 1", [
      ["B", "", "09:00"],
      ["C", "09:10", "09:11"],
      ["D", "10:00", ""],
    ]);
    for (const [label, stops] of [hop("S 9", "B", "09:01", "C", "09:14"), hop("RE 5", "B", "09:30", "D", "11:30")])
      w.trip(label, stops);
    const plan = w.plan([
      ["RE 1", "A", "B"],
      ["ICE 1", "B", "D"],
    ]);
    expect(lines(w, plan)).toEqual([["09:30 RE 5 → 11:30 D", "11:30"]]);
  });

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

  test("at most an hour slower than the fastest", () => {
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
          ["D", "10:50", ""],
        ],
      ],
      [
        "Z",
        [
          ["B", "", "09:30"],
          ["D", "11:01", ""],
        ],
      ],
    );
    expect(lines(w, plan)).toEqual([
      ["09:10 X → 09:40 D", "09:40"],
      ["09:20 Y → 10:50 D", "10:50"],
    ]);
  });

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

  test("back on plan on the first train; not where the plan leaves the train as it leaves", () => {
    // Origin: feature — back on plan as a fallback criterion, decided with the user; data invented.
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
    // Leaving T at X for R 4 is back on plan since T reaches C (09:39, after the plan
    // traveller's 09:30), a change at X with 10 minutes; S to X for R 4 since the plan
    // traveller reaches X (10:00), a change with 15 minutes; staying on T from B lands first
    // (10:40, no change) but is never back (the plan leaves it at X): the earliest back first.
    // S to X, then T on to D (10:40, a change with 5 minutes, never back) is beaten by staying on T.
    expect(lines(w, plan)).toEqual([
      ["09:20 T (back on plan)", "10:50"],
      ["09:05 S → 09:55 X ‖15m‖ 10:10 R 4 (back on plan)", "10:50"],
      ["09:20 T → 10:40 D", "10:40"],
    ]);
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
      ["09:05 S → 09:55 X ‖15m‖ 10:10 R 4 (back on plan)", "10:50"],
      ["09:05 S → 09:55 X ‖5m‖ 10:00 T → 10:40 D", "10:40"],
    ]);
  });

  test("back on plan, a route as fast with as many changes doesn't hide it", () => {
    // Origin: bug — the search counted a rejoin's changes and buffer to the destination, the
    // ranking only until it is back on plan, so X 1–3 hid S 4 to ICE 3; hunter review round 792
    // on PR #146; data invented. Now both count to the destination (two changes, 11:00 each) and
    // S 4 to ICE 3 stays by being back on plan (since 09:50), X 1–3 never.
    const w = new World("D");
    for (const [label, stops] of [
      hop("RE 1", "A", "08:00", "B", "08:50"),
      hop("RE 2", "B", "09:00", "C", "09:30"),
      hop("ICE 3", "C", "10:00", "E", "10:30"),
      hop("RE 4", "E", "10:40", "D", "11:00"),
      hop("S 4", "B", "09:10", "C", "09:50"),
      hop("X 1", "B", "09:30", "F", "10:00"),
      hop("X 2", "F", "10:10", "G", "10:30"),
      hop("X 3", "G", "10:40", "D", "11:00"),
    ])
      w.trip(label, stops);
    const plan = w.plan([
      ["RE 1", "A", "B"],
      ["RE 2", "B", "C"],
      ["ICE 3", "C", "E"],
      ["RE 4", "E", "D"],
    ]);
    expect(lines(w, plan)).toEqual([
      ["09:10 S 4 → 09:50 C ‖10m‖ 10:00 ICE 3 (back on plan)", "11:00"],
      ["09:30 X 1 → 10:00 F ‖10m‖ 10:10 X 2 → 10:30 G ‖10m‖ 10:40 X 3 → 11:00 D", "11:00"],
    ]);
  });

  test("back on plan, the plan's trains after the rejoin count toward no change limit", () => {
    // Origin: bug — the fallback limits counted the plan's rest after the rejoin, hunter review
    // round 837 on PR #146; data invented. S 4 to P 3 rides on with the plan's four trains
    // after the missed change: four changes to D, one more than a fallback makes of its own.
    const w = new World("D");
    for (const [label, stops] of [
      hop("RE 1", "A", "08:00", "B", "08:50"),
      hop("RE 2", "B", "09:00", "C", "09:30"),
      hop("P 3", "C", "10:00", "E", "10:30"),
      hop("P 4", "E", "10:40", "F", "11:00"),
      hop("P 5", "F", "11:10", "G", "11:30"),
      hop("P 6", "G", "11:40", "D", "12:00"),
      hop("S 4", "B", "09:10", "C", "09:50"),
    ])
      w.trip(label, stops);
    const plan = w.plan([
      ["RE 1", "A", "B"],
      ["RE 2", "B", "C"],
      ["P 3", "C", "E"],
      ["P 4", "E", "F"],
      ["P 5", "F", "G"],
      ["P 6", "G", "D"],
    ]);
    expect(lines(w, plan)).toEqual([["09:10 S 4 → 09:50 C ‖10m‖ 10:00 P 3 (back on plan)", "12:00"]]);
  });

  test("back on plan, the plan's own missed change after the rejoin is taken as planned", () => {
    // Origin: bug — the fallback limits counted the plan's rest after the rejoin, hunter review
    // round 837 on PR #146; data invented. The plan misses its change at E by 2 minutes (P 3
    // arrives 10:30, P 4 leaves 10:28), within missed-by as every change of a fallback may be:
    // S 4 to P 3 goes on as the plan does.
    const w = new World("D");
    for (const [label, stops] of [
      hop("RE 1", "A", "08:00", "B", "08:50"),
      hop("RE 2", "B", "09:00", "C", "09:30"),
      hop("P 3", "C", "10:00", "E", "10:30"),
      hop("P 4", "E", "10:28", "D", "11:00"),
      hop("S 4", "B", "09:10", "C", "09:50"),
    ])
      w.trip(label, stops);
    const plan = w.plan([
      ["RE 1", "A", "B"],
      ["RE 2", "B", "C"],
      ["P 3", "C", "E"],
      ["P 4", "E", "D"],
    ]);
    expect(lines(w, plan)).toEqual([["09:10 S 4 → 09:50 C ‖10m‖ 10:00 P 3 (back on plan)", "11:00"]]);
  });

  test("back on plan by the plan's final walk only if at its start when the plan sets off on it", () => {
    // Origin: bug — a plan's final walk counted as back on plan at any time, hunter review
    // round 851 on PR #146; data invented. The plan: RE 3 to S (10:30), the walk to D (5m).
    // Z gets to S at 11:00, after the plan walked on: as any connection walking to D, beaten
    // by Y (later, landing earlier, as many changes).
    const timetable = (...more: [string, [string, string, string][]][]): World => {
      const w = new World("D");
      for (const [label, stops] of [
        hop("RE 1", "A", "08:00", "B", "08:50"),
        hop("RE 2", "B", "09:00", "C", "09:30"),
        hop("RE 3", "C", "10:00", "S", "10:30"),
        hop("Y", "B", "09:30", "D", "10:20"),
        hop("Z", "B", "09:20", "S", "11:00"),
        ...more,
      ])
        w.trip(label, stops);
      w.walk("S", "D", 5);
      return w;
    };
    const legs: [string, string, string][] = [
      ["RE 1", "A", "B"],
      ["RE 2", "B", "C"],
      ["RE 3", "C", "S"],
      ["walk", "S", "D"],
    ];
    const late = timetable();
    expect(lines(late, late.plan(legs))).toEqual([["09:30 Y → 10:20 D", "10:20"]]);
    // W gets to S at 10:25, before the plan walks on at 10:30: back on plan since 10:30, from the
    // walk, listed first and marked there; drawn up to that walk.
    const inTime = timetable(hop("W", "B", "09:10", "S", "10:25"));
    const plan = inTime.plan(legs);
    expect(lines(inTime, plan)).toEqual([
      ["09:10 W → 10:25 S walk 5m to D (back on plan)", "10:30"],
      ["09:30 Y → 10:20 D", "10:20"],
    ]);
    expect(
      inTime
        .fallbacks()
        .forChange(plan, 0)[0]
        ?.pieces.map((p) => [p.kind, p.info]),
    ).toEqual([
      ["wait", "10m at B after the missed train"],
      ["ride", "W · 09:10 B → 10:25 S"],
    ]);
  });

  test("a faster connection from the change station only with a missed change doesn't tighten the hour", () => {
    // Origin: feature — fallbacks may miss changes like the list, decided with the user; data invented.
    // From B, X to C and Z on, missing it by a minute, takes 15m; Y, every change made, 90m. The
    // hour counts from the fastest with every change made (Y), as the list's: from X–Z's it
    // would drop Y, the one fallback that surely works, listed first.
    const { w, plan } = missedAtB(
      hop("X", "B", "09:05", "C", "09:10"),
      hop("Z", "C", "09:09", "D", "09:20"),
      hop("Y", "B", "09:20", "D", "10:50"),
    );
    expect(lines(w, plan)).toEqual([
      ["09:20 Y → 10:50 D", "10:50"],
      ["09:05 X → 09:10 C ‖missed 1m✗‖ 09:09 Z → 09:20 D", "09:20"],
    ]);
  });

  test("a change with no time to spare is made: listed with those that work", () => {
    // Origin: mutant — kills `slack < 0 → slack <= 0` in Fallbacks.forChange (the order by
    // missed changes, hunter review round 848 on PR #146); data invented. X reaches C as Z
    // leaves (0m): made, as the list counts it, so X–Z lands first and comes first; Y leaves
    // later, within the hour above it.
    const { w, plan } = missedAtB(
      hop("X", "B", "09:05", "C", "09:10"),
      hop("Z", "C", "09:10", "D", "09:20"),
      hop("Y", "B", "09:20", "D", "10:15"),
    );
    expect(
      w
        .fallbacks()
        .forChange(plan, 0)
        .map((a) => [a.line, a.missed]),
    ).toEqual([
      ["09:05 X → 09:10 C ‖0m⚠‖ 09:10 Z → 09:20 D", false],
      ["09:20 Y → 10:15 D", false],
    ]);
  });

  test("only missed changes go on from the change station: the hour counts from the fastest of them", () => {
    // Origin: feature — fallbacks may miss changes like the list, decided with the user; data invented.
    // From B nothing gets to D with every change made: X–Z (15m) is the fastest, W from C (80m) is
    // over its hour. V to K and U on (80m) too, which leaves later, so X–Z doesn't beat it.
    // Origin of V–U: mutant — kills `made === Infinity && missedBy > 0 → false` (now
    // `made === Infinity → false`) in Fallbacks.candidates (CI on PR #146); data invented.
    const { w, plan } = missedAtB(
      hop("X", "B", "09:05", "C", "09:10"),
      hop("Z", "C", "09:09", "D", "09:20"),
      hop("W", "C", "09:08", "D", "10:25"),
      hop("V", "B", "09:30", "K", "09:40"),
      hop("U", "K", "09:39", "D", "10:50"),
    );
    expect(lines(w, plan)).toEqual([["09:05 X → 09:10 C ‖missed 1m✗‖ 09:09 Z → 09:20 D", "09:20"]]);
  });

  test("the hour counts from the fastest never catching the missed train", () => {
    // Origin: bug — with no change made, the hour counted from STR 9 back to Hbf catching the
    // missed ICE 1 (missed by 3m, 59m), which is never listed, so X–Y (130m) was cut and the
    // panel said nothing within 2 h; hunter review round 861 on PR #146; data invented.
    const { w, plan } = walkedChange(
      [],
      hop("STR 9", "Zentrum", "09:01", "Hbf", "09:03"),
      hop("X", "Zentrum", "09:10", "C", "09:20"),
      hop("Y", "C", "09:18", "Ziel", "11:20"),
    );
    expect(lines(w, plan)).toEqual([["09:10 X → 09:20 C ‖missed 2m✗‖ 09:18 Y → 11:20 Ziel", "11:20"]]);
  });

  test("a fallback missing a change is listed and drawn as the list does", () => {
    // Origin: feature — fallbacks may miss changes like the list, decided with the user; data invented.
    // S 3 reaches Altona 12:26, a minute after RE 13 left: within the search's missed-by (5m).
    const w = hamburg();
    w.trip("RE 13", [
      ["Altona", "", "12:25"],
      ["København", "17:20", ""],
    ]);
    const plan = w.plan([
      ["ICE 2", "Frankfurt", "Hamburg"],
      ["RJ 384", "Hamburg", "København"],
    ]);
    const s3 = w
      .fallbacks()
      .forChange(plan, 0)
      .find((a) => a.line.startsWith("12:10 S 3"));
    expect(s3?.line).toBe("12:10 S 3 → 12:26 Altona ‖missed 1m✗‖ 12:25 RE 13 → 17:20 København");
    expect(s3?.pieces.map((p) => [p.kind, p.info, p.warn])).toEqual([
      ["wait", "10m at Hamburg after the missed train", false],
      ["ride", "S 3 · 12:10 Hamburg → 12:26 Altona", false],
      ["wait", "missed 1m✗ at Altona", true],
      ["ride", "RE 13 · 12:25 Altona → 17:20 København", false],
    ]);
  });

  test("drawn: the wait after the missed train, changes as usual, up to the plan's train", () => {
    const w = hamburg();
    const plan = w.plan([
      ["ICE 2", "Frankfurt", "Hamburg"],
      ["RJ 384", "Hamburg", "København"],
    ]);
    // After S 1.
    const [, back, own] = w.fallbacks().forChange(plan, 0);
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

  test("standing: changes and buffer to the destination, landing at the arrival; written up to where it is back", () => {
    // Origin: feature — back on plan as a fallback criterion, decided with the user; data invented.
    const w = hamburg();
    // S 1 to Altona (10 min), RJ 384 to Schleswig, RE 99 (1 min), back on plan (as the search
    // says) from the second train: every change counts.
    w.trip("RE 99", [
      ["Schleswig", "", "13:31"],
      ["København", "16:59", ""],
    ]);
    const back: Connection = {
      ...w.plan([
        ["S 1", "Hamburg", "Altona"],
        ["RJ 384", "Altona", "Schleswig"],
        ["RE 99", "Schleswig", "København"],
      ]),
      back: { since: ms("12:25"), step: 1 },
    };
    expect(standing(back)).toEqual({ back: 1, changes: 2, slack: ms("00:01"), lands: ms("16:59") });
    // RE 7 to Schleswig (40 min), RE 9: never back.
    const own = w.plan([
      ["RE 7", "Hamburg", "Schleswig"],
      ["RE 9", "Schleswig", "København"],
    ]);
    expect(standing(own)).toEqual({ back: null, changes: 1, slack: ms("00:40"), lands: ms("17:30") });
    // Direct: no change, no buffer to compare.
    const direct = w.plan([["RJ 386", "Hamburg", "København"]]);
    expect(standing(direct)).toEqual({ back: null, changes: 0, slack: Infinity, lands: ms("19:00") });
  });

  test("text order: before, after, the same", () => {
    expect([byText("RE 7", "RE 8"), byText("RE 8", "RE 7"), byText("RE 8", "RE 8"), byText("Z", "a")]).toEqual([
      -1, 1, 0, -1,
    ]);
  });

  test("arrive: when it lands and how much later than planned", () => {
    expect([arrive(ms("17:30"), ms("17:00"), clock), arrive(ms("16:50"), ms("17:00"), clock)]).toEqual([
      "17:30 (+30m)",
      "16:50 (+0m)",
    ]);
  });
});

// Origin: bug — transfers() put a change at its own arrival, not the latest time reached, hunter review round 788 on PR #142; data invented
test("a change after a walk ending later than the next train's arrival is there from the walk's end", () => {
  // 10:00 → 10:30 at 1, walk 10m to 2 (10:40), 10:38 → 10:39 at 4, 10:35 → 10:50: at 4 from 10:40.
  const ride = (trip: number, from: number, dep: string, to: number, arr: string): Step => ({
    kind: "ride",
    trip,
    passes: [],
    calls: [
      { station: from, arr: null, dep: ms(dep) },
      { station: to, arr: ms(arr), dep: null },
    ],
  });
  const walked: Connection = {
    steps: [
      ride(0, 0, "10:00", 1, "10:30"),
      { kind: "walk", from: 1, to: 2, start: ms("10:30"), end: ms("10:40") },
      ride(1, 2, "10:38", 4, "10:39"),
      ride(2, 4, "10:35", 3, "10:50"),
    ],
    departure: ms("10:00"),
    arrival: ms("10:50"),
    changes: 2,
    slack: -ms("00:05"),
  };
  expect(transfers(walked)).toEqual([
    { station: 1, arrival: ms("10:30"), departure: ms("10:38"), ready: ms("10:40") },
    { station: 4, arrival: ms("10:40"), departure: ms("10:35"), ready: ms("10:40") },
  ]);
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
  test("a later departure with the same arrival, changes and worst buffer replaces an earlier one", () => {
    const { w, plan } = missedAtB(hop("X", "B", "09:05", "D", "10:00"), hop("Y", "B", "09:20", "D", "10:00"));
    expect(lines(w, plan)).toEqual([["09:20 Y → 10:00 D", "10:00"]]);
  });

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

// Origin: bug — a wait several changes share listed the second change's working fallbacks under the first's "only if a train waits", hunter review round 855 on PR #146; data invented
test("fallbacks of several changes come working first, then the missed ones under one label", () => {
  const f = (line: string, missed: boolean): { line: string; arrive: string; missed: boolean } => ({
    line,
    arrive: "10:00",
    missed,
  });
  // As a wait shared by two changes holds them: the first change's, then the second's.
  const lines = fallbackLines(
    [f("A", false), f("B ✗", true), f("C", false), f("D ✗", true)],
    "waits",
    (text, label) => (label ? `[${text}]` : text) + "\n",
  );
  expect(lines.split("\n").filter(Boolean)).toEqual([
    "• A · arrive 10:00",
    "• C · arrive 10:00",
    "[waits]",
    "• B ✗ · arrive 10:00",
    "• D ✗ · arrive 10:00",
  ]);
  expect(fallbackLines([f("A", false)], "waits", (text) => text)).toBe("• A · arrive 10:00");
});
