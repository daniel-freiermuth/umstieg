// @vitest-environment jsdom
// The plot page's panel and tooltip as plot.ts writes them (ui.svelte.ts).
// Origin: recorded — the plot of Mannheim Hbf → Würzburg Hbf, Sun 6 Dec 2026 17:00
// Europe/Berlin (Transitous + EFA + DB, searched 5 Dec 2026,
// testdata/web/plot-mannheim-wuerzburg.json): the connections the page finds
// on it, as cards; the first one selected, its fallbacks as Chromium showed
// them. The pick's text: the FlixBus N161 from Frankfurt, picked in the same
// search for Sat 5 Dec 2026 (searched 4 Dec 2026). Tests added 88c72cd
// (PR #155), moved onto the recording by the cards (this commit, PR #159).
// The recording predates the plots' boarding and alighting restrictions: its
// rides carry none (empty no_board and no_alight, added to the recorded file
// as the page read every plot before; 1b4f4cc did so for Worms → Heidelberg).
/// <reference types="vite/client" />
import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, expect, test, vi } from "vitest";
import data from "../testdata/web/plot-mannheim-wuerzburg.json?raw";
import Panel from "./Panel.svelte";
import Tooltip from "./Tooltip.svelte";
import { cardOf, timelineOf } from "./cards";
import { header, route } from "./connections";
import { decodeData, load } from "./data";
import { type Alternative, Fallbacks, arrive } from "./fallback";
import { parseJson } from "./decode";
import type { Connection } from "./model";
import { bestConnections } from "./raptor";
import { clockIn } from "./search";
import type { FallbackLine, ListRow, Panel as PanelState, PanelActions, Selected, Tip } from "./ui.svelte";

const actions = (): PanelActions => ({
  unpick: vi.fn(),
  preview: vi.fn(),
  selectedTrip: vi.fn(),
  select: vi.fn(),
  back: vi.fn(),
  restrict: vi.fn(),
});

const plot = load(decodeData(parseJson(data), "data"));
const clock = clockIn(plot.tz);
const { names, trips } = plot;
const minTransfer = plot.limits.minTransfer;
const listed = bestConnections(plot.pieces, plot.network, plot.limits, []);
const connection = (start: string): Connection => {
  const c = listed.find((c) => route(c, names, trips, minTransfer, clock).startsWith(start));
  if (!c) throw new Error(`no connection ${start}`);
  return c;
};
/** A card as plot.ts lists it. */
function row(i: number, start: string, beaten: boolean): ListRow {
  const c = connection(start);
  return {
    i,
    card: cardOf(c, names, trips, minTransfer, clock),
    header: header(c, minTransfer, clock),
    route: route(c, names, trips, minTransfer, clock),
    beaten,
    missed: c.slack !== null && c.slack < 0,
  };
}

// The panel's list is 302 px wide (a 300 px panel's content): its cards' bars 272 px.
beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe(): void {
        // Sizes don't change here.
      }
      unobserve(): void {
        // Nothing observed.
      }
      disconnect(): void {
        // Nothing observed.
      }
    },
  );
  Object.defineProperty(HTMLElement.prototype, "clientWidth", {
    configurable: true,
    get(this: HTMLElement) {
      return this.classList.contains("details") ? 302 : 0;
    },
  });
});

const N161 =
  "FlixBus N161 → Budapest Népliget bus station · 18:35 GMT+1 Frankfurt (Main) Hauptbahnhof → 19:45 GMT+1 Wertheim Kreisverkehr Almosenberg";
const picked: PanelState = {
  title: "2 best connections pass it",
  busy: false,
  // The id is plot.ts's own (opaque to the panel): made up here.
  picks: [{ id: "ride:41:18:35", info: N161 }],
  rows: [
    row(1, "17:03 CET ECE 4 → 17:40 CET Frankfurt (Main) Hauptbahnhof ‖55m‖", false),
    row(30, "17:07 CET ICE 224", true),
  ],
  missedLabel: "Only if a train waits: a change missed by up to 5m ✗",
  more: 0,
  selection: null,
  restricted: true,
};
const texts = (root: ParentNode, selector: string): string[] =>
  [...root.querySelectorAll(selector)].map((e) => e.textContent.replace(/\s+/g, " ").trim());

// Origin: recorded — the plot above, Mannheim Hbf → Würzburg Hbf, Sun 6 Dec 2026 17:00, Transitous + EFA + DB, searched 5 Dec 2026; feature 88c72cd (PR #155), as cards by this commit (PR #159)
test("the list: the picks under the title, each removed by a click; cards; the missed ones after a divider; beaten ones marked", async () => {
  const a = actions();
  const { container } = render(Panel, { props: { panel: picked, actions: a } });
  expect(screen.getByRole("heading").textContent).toBe("2 best connections pass it");
  const pick = container.querySelector<HTMLButtonElement>(".pick");
  if (!pick) throw new Error("no pick");
  expect(pick.textContent).toBe(`${N161}×`);
  expect(pick.compareDocumentPosition(screen.getByRole("heading")) & Node.DOCUMENT_POSITION_PRECEDING).toBeTruthy();
  await fireEvent.click(pick);
  expect(a.unpick).toHaveBeenCalledWith("ride:41:18:35");

  const cards = [...container.querySelectorAll<HTMLButtonElement>("button.connection")];
  // What a card shows: times, duration and chips; the trains' blocks with the labels that fit and the
  // changes' minutes under them; the change stations; the note on one found only through the picks.
  expect(cards.map((c) => texts(c, ".top, .block, .wait-label, .foot"))).toEqual([
    ["17:03 → 20:25 CET 3h22 1 change min 55m", "ECE 4", "FlixBus N161", "55m", "via Frankfurt (Main) Hauptbahnhof"],
    [
      "17:07 → 19:37 CET 2h30 2 changes missed 1m ✗",
      "ICE 224",
      "S9",
      "ICE 725",
      "missed 1m✗",
      "via Frankfurt Flughafen Fernb · Frankfurt (Main) Hauptbahnhof beaten overall",
    ],
  ]);
  // The worst buffer's chip as it looks; a train colour under each block.
  expect([...container.querySelectorAll(".chip")].map((c) => c.className.replace(/ ?svelte-\w+/g, ""))).toEqual([
    "chip",
    "chip ok",
    "chip",
    "chip missed",
  ]);
  expect(cards.map((c) => c.querySelectorAll(".colours > span").length)).toEqual([2, 3]);
  // Screen readers get the connection as text instead of its pieces.
  expect(cards.map((c) => c.querySelector(".sr")?.textContent)).toEqual([
    `${picked.rows[0]?.header ?? ""} ${picked.rows[0]?.route ?? ""}`,
    `${picked.rows[1]?.header ?? ""} · beaten overall ${picked.rows[1]?.route ?? ""}`,
  ]);
  expect(cards.map((c) => c.querySelector(".face")?.getAttribute("aria-hidden"))).toEqual(["true", "true"]);
  // A divider right above the first missed one, named for screen readers.
  expect(cards[1]?.previousElementSibling?.getAttribute("aria-label")).toBe(
    "Only if a train waits: a change missed by up to 5m ✗",
  );
  expect(screen.getAllByRole("separator")).toHaveLength(1);
  expect(screen.queryByText(/more: click lines/)).toBeNull();
});

// Origin: recorded — the plot above, Mannheim Hbf → Würzburg Hbf, Sun 6 Dec 2026 17:00, Transitous + EFA + DB, searched 5 Dec 2026; feature 88c72cd (PR #155), as cards by this commit (PR #159)
test("a card previews under a mouse, not under a finger, a train of it too; a click or tap selects it", async () => {
  const a = actions();
  const { container } = render(Panel, { props: { panel: picked, actions: a } });
  const card = container.querySelector("button.connection");
  const block = card?.querySelector(".block");
  if (!card || !block) throw new Error("no card");
  await fireEvent.pointerEnter(card, { pointerType: "touch" });
  await fireEvent.pointerEnter(block, { pointerType: "touch" });
  expect(a.preview).not.toHaveBeenCalled();
  await fireEvent.pointerEnter(card, { pointerType: "mouse" });
  expect(a.preview).toHaveBeenLastCalledWith(1);
  // The ECE 4: its title names it and its stretch; hovered, it is emphasised in the plot.
  expect(block.getAttribute("title")).toBe(
    "ECE 4 → Hamburg Hbf\n17:03 CET Mannheim Hbf → 17:40 CET Frankfurt (Main) Hauptbahnhof",
  );
  await fireEvent.pointerEnter(block, { pointerType: "mouse" });
  expect(a.preview).toHaveBeenLastCalledWith(1, trips.indexOf("ECE 4 → Hamburg Hbf"));
  await fireEvent.pointerLeave(block, { pointerType: "mouse" });
  expect(a.preview).toHaveBeenLastCalledWith(1, undefined);
  await fireEvent.pointerLeave(card, { pointerType: "mouse" });
  expect(a.preview).toHaveBeenLastCalledWith(null);
  await fireEvent.click(card);
  expect(a.select).toHaveBeenCalledWith(1);
});

// Origin: recorded — the plot above, Mannheim Hbf → Würzburg Hbf, Sun 6 Dec 2026 17:00, Transitous + EFA + DB, searched 5 Dec 2026; feature 88c72cd (PR #155), as cards by this commit (PR #159)
test("beyond the cards shown, the list says how many more", () => {
  render(Panel, {
    props: { panel: { ...picked, picks: [], title: "28 best connections", more: 8 }, actions: actions() },
  });
  expect(screen.getByText(/more:/).textContent).toBe("… and 8 more: click lines or stations to narrow down.");
});

test("the switch shows whether the searches keep to the restrictions, and a click says so", async () => {
  const a = actions();
  const { rerender } = render(Panel, { props: { panel: picked, actions: a } });
  const box = screen.getByRole("checkbox", { name: "Respect boarding/alighting restrictions" });
  expect(box).toHaveProperty("checked", true);
  await fireEvent.click(box);
  expect(a.restrict).toHaveBeenCalledExactlyOnceWith(false);
  await rerender({ panel: { ...picked, restricted: false }, actions: a });
  expect(box).toHaveProperty("checked", false);
});

const first = connection("17:03 CET ECE 4 → 17:40 CET Frankfurt (Main) Hauptbahnhof ‖17m‖");
const selection: Selected = {
  i: 0,
  card: cardOf(first, names, trips, minTransfer, clock),
  timeline: timelineOf(first, names, trips, minTransfer, clock),
  all: 28,
  changes: [
    {
      fallbacks: [
        { line: "18:35 CET FlixBus N161 → 20:25 CET Würzburg Hbf", arrive: "20:25 CET (+48m)" },
        { line: "18:58 CET ICE 727 → 20:37 CET Würzburg Hbf", arrive: "20:37 CET (+1h00)" },
      ],
      missed: [],
    },
  ],
  failed: null,
};
const selected: PanelState = { ...picked, title: "Selected connection", picks: [], rows: [], selection };

// Origin: recorded — the plot above, Mannheim Hbf → Würzburg Hbf, Sun 6 Dec 2026 17:00, Transitous + EFA + DB, searched 5 Dec 2026; feature 88c72cd (PR #155), as a card and timeline by the cards (PR #159); review — of PR #159, a hovered ride previewing the selection, fixed by selectedTrip (PR #159)
test("a selection: back to the list, its card, a timeline of its rides and changes, the fallbacks under each change", async () => {
  const a = actions();
  const { container } = render(Panel, { props: { panel: selected, actions: a } });
  await fireEvent.click(screen.getByRole("button", { name: "← all 28 connections" }));
  expect(a.back).toHaveBeenCalled();
  expect(texts(container, ".selected .top")).toEqual(["17:03 → 19:37 CET 2h34 1 change min 17m"]);
  // The rides and the change between them, in order; under it, its fallbacks.
  expect(texts(container, ".timeline > li > :first-child")).toEqual([
    "17:03 Mannheim Hbf",
    "17m change",
    "17:57 Frankfurt (Main) Hauptbahnhof",
  ]);
  expect(texts(container, ".leg")).toEqual([
    "17:03 Mannheim Hbf ECE 4 → Hamburg Hbf 37m 17:40 Frankfurt (Main) Hauptbahnhof",
    "17:57 Frankfurt (Main) Hauptbahnhof ICE 725 → Nürnberg Hbf 1h40 19:37 Würzburg Hbf",
  ]);
  expect(texts(container, ".change .if, .change .fallback")).toEqual([
    "If missed:",
    "18:35 CET FlixBus N161 → 20:25 CET Würzburg Hbf arrive 20:25 CET (+48m)",
    "18:58 CET ICE 727 → 20:37 CET Würzburg Hbf arrive 20:37 CET (+1h00)",
  ]);
  // A ride hovered: its train emphasised in the plot, and no longer once left; the selection
  // previews nothing (review of #159: a preview left set stayed drawn after "back").
  const leg = container.querySelector(".leg");
  if (!leg) throw new Error("no leg");
  await fireEvent.pointerEnter(leg, { pointerType: "mouse" });
  expect(a.selectedTrip).toHaveBeenLastCalledWith(trips.indexOf("ECE 4 → Hamburg Hbf"));
  await fireEvent.pointerLeave(leg, { pointerType: "mouse" });
  expect(a.selectedTrip).toHaveBeenLastCalledWith(null);
  expect(a.preview).not.toHaveBeenCalled();
});

// Origin: recorded — the plot above, Mannheim Hbf → Würzburg Hbf, Sun 6 Dec 2026 17:00, Transitous + EFA + DB, searched 5 Dec 2026; feature 88c72cd (PR #155), moved onto the recording by this commit (PR #159)
test("a selection whose fallbacks are being found says so; a change with none says no other connection goes from there", () => {
  const { container, unmount } = render(Panel, {
    props: { panel: { ...selected, busy: true, selection: { ...selection, changes: null } }, actions: actions() },
  });
  expect(texts(container, ".status")).toEqual(["Finding the fallbacks…"]);
  expect(container.querySelector(".fallbacks")).toBeNull();
  expect(container.querySelector(".panel")?.getAttribute("aria-busy")).toBe("true");
  unmount();
  render(Panel, {
    props: {
      panel: { ...selected, selection: { ...selection, all: 1, changes: [{ fallbacks: [], missed: [] }] } },
      actions: actions(),
    },
  });
  expect(screen.getByText("no other connection from there")).toBeTruthy();
  // Nothing to go back to.
  expect(screen.queryByText(/← all/)).toBeNull();
});

// Origin: recorded — fallbacks may miss a change (fallback.ts's `missed`). On
// the recorded plot the first connection's change at Frankfurt has one: the
// U4 (40006) and U3 (30009) to Südbahnhof, missing the RE50 (4534) there by
// 1m, as fallback.ts finds it on testdata/web/plot-mannheim-wuerzburg.json;
// feature 88c72cd (PR #155), in the selection's timeline by this commit (PR #159).
test("a change's fallbacks missing a change come last, under the label, as the missed connections in the list", () => {
  const found = new Fallbacks({ ...plot, clock }).forChange(first, 0);
  const line = (a: Alternative): FallbackLine => ({ line: a.line, arrive: arrive(a.lands, first.arrival, clock) });
  const changes = [
    { fallbacks: found.filter((a) => !a.missed).map(line), missed: found.filter((a) => a.missed).map(line) },
  ];
  const { container } = render(Panel, {
    props: { panel: { ...selected, selection: { ...selection, changes } }, actions: actions() },
  });
  expect(texts(container, ".change .if, .change .fallback, .change .waits")).toEqual([
    "If missed:",
    "18:35 CET FlixBus N161 → 20:25 CET Würzburg Hbf arrive 20:25 CET (+48m)",
    "18:58 CET ICE 727 → 20:37 CET Würzburg Hbf arrive 20:37 CET (+1h00)",
    "19:24 CET RE50 (4534) → 20:48 CET Fulda Bahnhof ‖8m‖ 20:56 CET ICE 885 → 21:28 CET Würzburg Hbf arrive 21:28 CET (+1h51)",
    "19:57 CET ICE 729 → 21:35 CET Würzburg Hbf arrive 21:35 CET (+1h58)",
    // Leaving more than 2 h after the missed ICE 725 (17:57), within the time box from there.
    "20:15 CET FlixBus N261 → 21:45 CET Würzburg Hbf arrive 21:45 CET (+2h08)",
    "20:24 CET RE50 (4536) → 21:48 CET Fulda Bahnhof ‖8m‖ 21:56 CET ICE 685 → 22:28 CET Würzburg Hbf arrive 22:28 CET (+2h51)",
    "Only if a train waits: a change missed by up to 5m ✗",
    "19:25 CET U4 (40006) → 19:26 CET Frankfurt (Main) Willy-Brandt-Platz ‖2m⚠‖ 19:28 CET U3 (30009) → 19:32 CET Frankfurt (Main) Südbahnhof ‖missed 1m✗‖ 19:31 CET RE50 (4534) → 20:48 CET Fulda Bahnhof ‖8m‖ 20:56 CET ICE 885 → 21:28 CET Würzburg Hbf arrive 21:28 CET (+1h51)",
  ]);
  expect(container.querySelectorAll(".fallback.missed")).toHaveLength(1);
});

// Origin: review — 88c72cd (PR #155, finding 2) on the plot above, moved onto the recording by this commit (PR #159)
test("a selection whose fallbacks' search failed says so where they would be, not busy; back to the list stays", async () => {
  // Review of PR #155, finding 2: it kept saying "Finding the fallbacks…".
  const a = actions();
  const { container } = render(Panel, {
    props: { panel: { ...selected, selection: { ...selection, changes: null, failed: "out of memory" } }, actions: a },
  });
  expect(texts(container, ".status")).toEqual(["The search failed: out of memory"]);
  expect(screen.queryByText("Finding the fallbacks…")).toBeNull();
  expect(container.querySelector(".panel")?.getAttribute("aria-busy")).toBe("false");
  await fireEvent.click(screen.getByRole("button", { name: "← all 28 connections" }));
  expect(a.back).toHaveBeenCalled();
});

// Origin: recorded — the texts of a real plot above, Mannheim Hbf → Würzburg Hbf, Sat 5 Dec 2026 17:00, Transitous + EFA + DB, searched 4 Dec 2026; feature 88c72cd (PR #155)
test("the tooltip: hidden until shown, then the train's colour and name, its stretch, the notes", () => {
  const tip: Tip = {
    shown: false,
    swatch: "#c026d3",
    name: "FlixBus N61 → Trnava (bus station)",
    sub: "22:00 GMT+1 Frankfurt (Main) Hauptbahnhof → 23:35 GMT+1 Würzburg Hbf",
    notes: [{ text: "1 of the listed connections · click for the best through it", tone: "muted" }],
  };
  const { container, unmount } = render(Tooltip, { props: { tip } });
  const el = container.querySelector<HTMLElement>("#tip");
  expect(el?.style.display).toBe("none");
  unmount();
  const shown = render(Tooltip, { props: { tip: { ...tip, shown: true } } }).container.querySelector<HTMLElement>(
    "#tip",
  );
  expect(shown?.style.display).toBe("block");
  expect(shown?.querySelector("b span")?.getAttribute("style")).toContain("color");
  // As before Svelte: "■ " and the name a line, the stretch and each note lines of their own.
  expect(shown?.querySelector("b")?.textContent.trim()).toBe("■ FlixBus N61 → Trnava (bus station)");
  expect(shown?.querySelector("b")?.nextSibling?.textContent).toBe(tip.sub);
  expect([...(shown?.querySelectorAll(".note") ?? [])].map((n) => n.textContent)).toEqual([
    "1 of the listed connections · click for the best through it",
  ]);
  expect(shown?.querySelector(".note.accent")).toBeNull();
});

// Origin: recorded — fallbacks may miss a change (fallback.ts's `missed`). Mannheim Hbf →
// Würzburg Hbf, Sun 6 Dec 2026 17:00 Europe/Berlin (searched 5 Dec 2026): the
// 17:03 ECE 4's change at Frankfurt has the U4 (40006) and U3 (30009) to
// Südbahnhof among its fallbacks, missing the RE50 (4534) there by 1m, which
// plot.ts puts last in the tooltip, under the label (fallback.ts::fallbackLines);
// test added 88c72cd (PR #155).
const U4 =
  "• 19:25 CET U4 (40006) → 19:26 CET Frankfurt (Main) Willy-Brandt-Platz ‖2m⚠‖ 19:28 CET U3 (30009) → 19:32 CET Frankfurt (Main) Südbahnhof ‖missed 1m✗‖ 19:31 CET RE50 (4534) → 20:48 CET Fulda Bahnhof ‖8m‖ 20:56 CET ICE 885 → 21:28 CET Würzburg Hbf · arrive 21:28 CET (+1h51)";
const WAITS = "Only if a train waits: a change missed by up to 5m ✗";

// Origin: recorded — the fallback texts above, Mannheim Hbf → Würzburg Hbf, Sun 6 Dec 2026 17:00, searched 5 Dec 2026; feature 88c72cd (PR #155)
test("the tooltip over a fallback: the change in the accent, the missed ones' label as a warning", () => {
  const tip: Tip = {
    shown: true,
    swatch: null,
    name: "waiting at Frankfurt (Main) Hauptbahnhof · 17:50",
    sub: null,
    notes: [
      { text: "If the change at Frankfurt (Main) Hauptbahnhof is missed:", tone: "accent" },
      { text: "• 18:35 CET FlixBus N161 → 20:25 CET Würzburg Hbf · arrive 20:25 CET (+48m)", tone: "muted" },
      { text: WAITS, tone: "warn" },
      { text: U4, tone: "muted" },
    ],
  };
  const { container } = render(Tooltip, { props: { tip } });
  expect([...container.querySelectorAll(".note")].map((n) => n.className.replace(/\s*svelte-\S+/, ""))).toEqual([
    "note accent",
    "note",
    "note warn",
    "note",
  ]);
});
