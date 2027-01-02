import { expect, test } from "vitest";
import { type Bahn, type Booking, bahnLink } from "./booking";
import type { Connection, Step } from "./model";
import { ALONE, type Party } from "./travellers";

/** 22 Dec 2026 at "HH:MM" in Germany (CET, UTC+1), as unix minutes. */
const cet = (hhmm: string): number => {
  const [h = 0, m = 0] = hhmm.split(":").map(Number);
  return Date.UTC(2026, 11, 22, h - 1, m) / 60e3;
};
const ms = (hhmm: string): number => cet(hhmm) * 60e3;

/** A ride of `trip` boarded at `from` and left at `to`, at those times (live). */
const ride = (trip: number, from: number, dep: string, to: number, arr: string): Step => ({
  kind: "ride",
  trip,
  calls: [
    { station: from, arr: null, dep: ms(dep) },
    { station: to, arr: ms(arr), dep: null },
  ],
  passes: [],
  setdowns: [],
  starts: false,
});
const connection = (steps: Step[]): Connection => ({
  steps,
  departure: 0,
  arrival: 0,
  changes: steps.filter((s) => s.kind === "ride").length - 1,
  slack: null,
  odds: 1,
});

/** The link for one adult. */
const linkOf = (c: Connection, b: Bahn, stations: readonly string[]): Booking | null => bahnLink(c, b, stations, ALONE);

// Frankfurt(Main)Hbf 0, Mannheim Hbf 1, München Hbf 2, Mannheim Paradeplatz 3 (no EVA number).
const names = ["Frankfurt(Main)Hbf", "Mannheim Hbf", "München Hbf", "Mannheim Paradeplatz"];
const bahn: Bahn = {
  stations: ["8000105", "8000244", "8000261", null],
  trains: [
    {
      name: "ECE           151",
      calls: [
        [0, null, cet("08:02"), null],
        [1, cet("08:43"), cet("08:45"), null],
      ],
    },
    {
      name: "ICE           513",
      calls: [
        [1, null, cet("09:33"), null],
        [2, cet("12:29"), null, null],
      ],
    },
    null,
  ],
};

// Origin: feature — bahn.de booking links; data recorded: bahn.de, 21 Dec 2026, priced ECE 151
// Frankfurt(Main)Hbf 08:02 → Mannheim Hbf 08:43 then ICE 513 Mannheim Hbf 09:33 → München Hbf
// 12:29 on 22 Dec 2026 (a change DB doesn't offer itself) at €89.99 from this context, stations by
// EVA number alone, and opened this link with that connection alone. The ICE's 4 minutes late
// are invented: bahn.de finds the trains by their planned times.
test("a connection of trains DB sells opens on bahn.de by their planned times", () => {
  const c = connection([ride(0, 0, "08:02", 1, "08:43"), ride(1, 1, "09:37", 2, "12:33")]);
  const context =
    "¶HKI¶T$A=1@L=8000105@$A=1@L=8000244@$202612220802$202612220843$ECE           151$$1$$$$$$" +
    "§T$A=1@L=8000244@$A=1@L=8000261@$202612220933$202612221229$ICE           513$$1$$$$$$";
  expect(linkOf(c, bahn, names)?.exact).toBe(true);
  expect(linkOf(c, bahn, names)?.href).toBe(
    "https://www.bahn.de/buchung/fahrplan/suche#sts=true&so=Frankfurt(Main)Hbf&zo=M%C3%BCnchen%20Hbf&kl=2&r=13:16:KLASSENLOS:1" +
      `&soid=${encodeURIComponent("A=1@O=Frankfurt(Main)Hbf@L=8000105@")}` +
      `&zoid=${encodeURIComponent("A=1@O=München Hbf@L=8000261@")}` +
      "&cbs=true&hd=2026-12-22T08:02:00&hza=D&hz=[]&ar=false&s=true&d=false&vm=00,01,02,03,04,05,06,07,08,09&fm=false" +
      `&gh=${encodeURIComponent(context)}`,
  );
});

// Origin: bug — the S3's link failed (user, Firefox, 21 Dec 2026); recorded: umstieg's search
// Ingolstadt Hbf → Holzkirchen, 22 Dec 2026 08:00, searched 21 Dec 2026, found ICE 983 08:02 →
// München Hbf 08:42, then S3 6337 08:59 → Holzkirchen 09:46; OpenBoards lists the S3 at München
// Hbf (tief), 8098263. bahn.de found it from these contexts with a walk from the ICE's 8000261
// to 8098263 of 0 minutes and of 17 (until the S3 leaves), not without one, nor with 8000261.
test("a change to another of DB's stops at one station walks there for no time", () => {
  const munich: Bahn = {
    stations: ["8000183", "8000261", "8002980"],
    trains: [
      {
        name: "ICE           983",
        calls: [
          [0, null, cet("08:02"), null],
          [1, cet("08:42"), null, null],
        ],
      },
      {
        name: "               S3",
        calls: [
          [1, null, cet("08:59"), "8098263"],
          [2, cet("09:46"), null, null],
        ],
      },
    ],
  };
  const c = connection([ride(0, 0, "08:02", 1, "08:42"), ride(1, 1, "08:59", 2, "09:46")]);
  const gh = decodeURIComponent(
    linkOf(c, munich, ["Ingolstadt Hbf", "München Hbf", "Holzkirchen"])?.href.split("&gh=")[1] ?? "",
  );
  expect(gh.split("§")).toEqual([
    "¶HKI¶T$A=1@L=8000183@$A=1@L=8000261@$202612220802$202612220842$ICE           983$$1$$$$$$",
    "W$A=1@L=8000261@$A=1@L=8098263@$202612220842$202612220842$$$1$$$$$$",
    "T$A=1@L=8098263@$A=1@L=8002980@$202612220859$202612220946$               S3$$1$$$$$$",
  ]);
});

// Origin: feature — the part DB sells of a connection with trams at its ends (the user's Bad Dürkheim → Göteborg C, by RNV
// 9 to Mannheim, 2 Jan 2027); data invented: a tram DB doesn't sell (no train sent for it), and a walk from a stop
// without an EVA number, around the recorded ECE 151 + ICE 513.
test("rides DB doesn't sell are left out at the ends, and leave no link between its trains; walks are left out too", () => {
  const tram = ride(2, 3, "07:50", 0, "07:58"),
    late = ride(2, 2, "12:35", 3, "12:45");
  const ece = ride(0, 0, "08:02", 1, "08:43"),
    ice = ride(1, 1, "09:33", 2, "12:29");
  const whole = linkOf(connection([ece, ice]), bahn, names);
  expect(whole).toMatchObject({ exact: true, from: null, to: null });
  const from = "Frankfurt(Main)Hbf",
    to = "München Hbf";
  expect(linkOf(connection([tram, tram, ece, ice]), bahn, names)).toEqual({ ...whole, from });
  expect(linkOf(connection([ece, ice, late, late]), bahn, names)).toEqual({ ...whole, to });
  expect(linkOf(connection([tram, ece, ice, late]), bahn, names)).toEqual({ ...whole, from, to });
  expect(linkOf(connection([ece, ride(2, 1, "09:00", 1, "09:20"), ice]), bahn, names)).toBeNull();
  expect(linkOf(connection([tram]), bahn, names)).toBeNull();
  const walk: Step = { kind: "walk", from: 3, to: 0, start: ms("07:50"), end: ms("07:58") };
  expect(linkOf(connection([walk, ece, ice]), bahn, names)).toEqual(whole);
});

// Origin: bug — hunter's review of PR #223: a train lacking a number, as Entur's Öresundståg does, was left out like a tram,
// and the link stopped short of it. Data invented: a train without a name or planned times after ECE 151 and ICE 513.
test("a train at the end that bahn.de may sell is never left out of the link", () => {
  const ece = ride(0, 0, "08:02", 1, "08:43"),
    ice = ride(1, 1, "09:33", 2, "12:29"),
    last = ride(2, 2, "12:35", 0, "15:45");
  const ending = (calls: Bahn["trains"]): Booking | null =>
    linkOf(connection([ece, ice, last]), { ...bahn, trains: [...bahn.trains.slice(0, 2), ...calls] }, names);
  const search = ending([
    {
      name: null,
      calls: [
        [2, null, cet("12:35"), null],
        [0, cet("15:45"), null, null],
      ],
    },
  ]);
  expect(search).toMatchObject({ exact: false, from: null, to: null });
  expect(search?.href).toContain("&zo=Frankfurt(Main)Hbf&");
  expect(ending([{ name: null, calls: [] }])).toBeNull();
});

// Origin: feature — bahn.de booking links; the walk's form recorded: bahn.de's context for
// Ingolstadt Hbf → Holzkirchen, 22 Dec 2026 (searched 21 Dec 2026), walks from ICE 983's arrival at
// München Hbf 08:42 to München Hbf Gl.27-36 until 08:52, 10 minutes, the RB leaving 09:02. Data
// invented: here around ECE 151 + ICE 513, the ICE from a made-up 8000999 a 10-minute walk from
// Mannheim Hbf.
test("a walk between two trains is the context's walk", () => {
  const walked: Bahn = {
    stations: ["8000105", "8000244", "8000261", "8000999"],
    trains: [
      bahn.trains[0] ?? null,
      {
        name: "ICE           513",
        calls: [
          [3, null, cet("09:33"), null],
          [2, cet("12:29"), null, null],
        ],
      },
    ],
  };
  const c = connection([
    ride(0, 0, "08:02", 1, "08:43"),
    { kind: "walk", from: 1, to: 3, start: ms("08:43"), end: ms("08:53") },
    ride(1, 3, "09:33", 2, "12:29"),
  ]);
  const gh = decodeURIComponent(linkOf(c, walked, names)?.href.split("&gh=")[1] ?? "");
  expect(gh.split("§")).toEqual([
    "¶HKI¶T$A=1@L=8000105@$A=1@L=8000244@$202612220802$202612220843$ECE           151$$1$$$$$$",
    "W$A=1@L=8000244@$A=1@L=8000999@$202612220843$202612220853$$$1$$$$$$",
    "T$A=1@L=8000999@$A=1@L=8000261@$202612220933$202612221229$ICE           513$$1$$$$$$",
  ]);
});

// Origin: feature — bahn.de booking links abroad; recorded: ECE 151 + ICE 513 as above. Invented:
// a station number missing at the change or an end, and ICE 513 without bahn.de's name, as SJ
// Regional trains are (their names there were never seen).
test("what bahn.de's context needs unknown, it searches between the ends; an end unknown, no link", () => {
  const c = connection([ride(0, 0, "08:02", 1, "08:43"), ride(1, 1, "09:33", 2, "12:29")]);
  const search =
    "https://www.bahn.de/buchung/fahrplan/suche#sts=true&so=Frankfurt(Main)Hbf&zo=M%C3%BCnchen%20Hbf&kl=2&r=13:16:KLASSENLOS:1" +
    `&soid=${encodeURIComponent("A=1@O=Frankfurt(Main)Hbf@L=8000105@")}` +
    `&zoid=${encodeURIComponent("A=1@O=München Hbf@L=8000261@")}` +
    "&hd=2026-12-22T08:02:00&hza=D&hz=[]&ar=false&s=true&d=false&vm=00,01,02,03,04,05,06,07,08,09&fm=false";
  const [ece = null, ice = null] = bahn.trains;
  const unnamed: Bahn = { ...bahn, trains: [ece, ice && { ...ice, name: null }] };
  expect(linkOf(c, unnamed, names)).toEqual({ href: search, exact: false, from: null, to: null });
  const at = (stations: Bahn["stations"]): Bahn => ({ ...bahn, stations });
  expect(linkOf(c, at(["8000105", null, "8000261"]), names)).toEqual({
    href: search,
    exact: false,
    from: null,
    to: null,
  });
  expect(linkOf(c, at([null, "8000244", "8000261"]), names)).toBeNull();
  expect(linkOf(c, at(["8000105", "8000244", null]), names)).toBeNull();
});

// Origin: feature — several travellers, ages and discount cards for bahn.de's prices (the user, 2 Jan 2027); data invented.
test("the link is for the travellers given, exact or a search", () => {
  const c = connection([ride(0, 0, "08:02", 1, "08:43")]);
  const unnamed = { ...bahn, trains: bahn.trains.map((t) => t && { ...t, name: null }) };
  const party: Party = { travellers: [{ age: "senior", cards: ["bc50"] }], first: true, deutschlandTicket: true };
  for (const b of [bahn, unnamed]) {
    const alone = linkOf(c, b, names)?.href ?? "";
    expect(bahnLink(c, b, names, party)?.href).toBe(
      alone.replace("&kl=2&r=13:16:KLASSENLOS:1&", "&kl=1&r=12:23:KLASSE_2:1&dltv=true&"),
    );
  }
});
