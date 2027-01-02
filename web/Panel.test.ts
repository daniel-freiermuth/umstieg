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
import { type ChangeFallbacks, cardOf, fallbackRowsOf, timelineOf } from "./cards";
import { header, route } from "./connections";
import { decodeData, load } from "./data";
import { Fallbacks, arrive } from "./fallback";
import { parseJson } from "./decode";
import type { Connection } from "./model";
import { bestConnections, strengths } from "./raptor";
import { clockIn } from "./search";
import type { ListRow, Panel as PanelState, PanelActions, Selected, Tip } from "./ui.svelte";

const actions = (): PanelActions => ({
  unpick: vi.fn(),
  preview: vi.fn(),
  selectedTrip: vi.fn(),
  selectedFallback: vi.fn(),
  select: vi.fn(),
  back: vi.fn(),
  restrict: vi.fn(),
  reorder: vi.fn(),
  transfer: vi.fn(),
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
    href: `/search?select=${String(i)}`,
    header: header(c, minTransfer, clock),
    route: route(c, names, trips, minTransfer, clock),
    beaten,
    missed: c.slack !== null && c.slack < 0,
    strengths: strengths(c, listed),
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
  failed: false,
  listing: false,
  busy: false,
  drawFailed: null,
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
  order: "departure",
  transfer: 5,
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

  const cards = [...container.querySelectorAll<HTMLAnchorElement>("a.connection")];
  // What a card shows: times, duration and chips; the trains' blocks with the labels that fit and the
  // changes' minutes under them; the change stations; the note on one found only through the picks.
  expect(cards.map((c) => texts(c, ".top, .block, .wait-label, .foot"))).toEqual([
    [
      "17:03 → 20:25 CET 3h22 1 change min 55m ≈ 91 %",
      "ECE 4",
      "FlixBus N161",
      "55m",
      "via Frankfurt (Main) Hauptbahnhof",
    ],
    [
      "17:07 → 19:37 CET 2h30 2 changes missed 1m ✗ ≈ 19 %",
      "ICE 224",
      "S9",
      "ICE 725",
      "missed 1m✗",
      "via Frankfurt Flughafen Fernb · Frankfurt (Main) Hauptbahnhof beaten overall",
    ],
  ]);
  // The worst buffer's chip as it looks, the chance's after it; a train colour under each block.
  expect([...container.querySelectorAll(".chip")].map((c) => c.className.replace(/ ?svelte-\w+/g, ""))).toEqual([
    "chip best",
    "chip ok best",
    "chip odds best",
    "chip",
    "chip missed",
    "chip odds",
  ]);
  // Tinted, what each is among the best for: the 17:03 against those faster (the 17:23 → 20:20 with
  // two changes, the 17:38 → 20:20 with 4m to change): fewer changes, more buffer, likelier changes; the 17:07, nothing
  // leaves later and is there by 19:37: its times.
  expect(cards.map((c) => texts(c, ".best"))).toEqual([
    ["1 change", "min 55m", "≈ 91 %"],
    ["17:07", "19:37"],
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
  const card = container.querySelector("a.connection");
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
  // Off the card (the gap to the next) it stays previewed; off the list, not.
  await fireEvent.pointerLeave(card, { pointerType: "mouse" });
  expect(a.preview).toHaveBeenLastCalledWith(1, undefined);
  await fireEvent.pointerLeave(card.parentElement ?? card, { pointerType: "touch" });
  expect(a.preview).toHaveBeenLastCalledWith(1, undefined);
  await fireEvent.pointerLeave(card.parentElement ?? card, { pointerType: "mouse" });
  expect(a.preview).toHaveBeenLastCalledWith(null);
  await fireEvent.click(card);
  expect(a.select).toHaveBeenCalledWith(1);
});

// Origin: feature — a connection opened in a new tab (the user's request of 1 Jan 2027); recorded — the plot above,
// Mannheim Hbf → Würzburg Hbf, Sun 6 Dec 2026 17:00, searched 5 Dec 2026; the links are made up (plot.ts writes them)
test("a card is a link: a plain click selects it here, one with a modifier key is left to the browser", async () => {
  const a = actions();
  const { container } = render(Panel, { props: { panel: picked, actions: a } });
  const card = container.querySelector("a.connection");
  if (!card) throw new Error("no card");
  expect(card.getAttribute("href")).toBe("/search?select=1");
  // jsdom can't navigate: what the panel left to the browser is stopped once seen.
  const followed: boolean[] = [];
  const seen = (e: Event): void => {
    followed.push(!e.defaultPrevented);
    e.preventDefault();
  };
  document.addEventListener("click", seen);
  for (const key of ["ctrlKey", "metaKey", "shiftKey", "altKey"]) await fireEvent.click(card, { [key]: true });
  expect(a.select).not.toHaveBeenCalled();
  await fireEvent.click(card);
  document.removeEventListener("click", seen);
  expect(followed).toEqual([true, true, true, true, false]);
  expect(a.select).toHaveBeenCalledExactlyOnceWith(1);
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

// Origin: feature — the time needed to change trains as the panel's setting (the user, 15 Dec 2026); data invented
test("the time needed to change trains: whole minutes up to an hour are set, anything else goes back", async () => {
  const a = actions();
  render(Panel, { props: { panel: picked, actions: a } });
  const input = screen.getByRole("spinbutton", { name: /Time to change trains/ });
  if (!(input instanceof HTMLInputElement)) throw new Error("no input");
  expect(input.value).toBe("5");
  await fireEvent.change(input, { target: { value: "8" } });
  expect(a.transfer).toHaveBeenCalledExactlyOnceWith(8);
  for (const wrong of ["2.5", "-1", "61", ""]) {
    await fireEvent.change(input, { target: { value: wrong } });
    expect([wrong, input.value]).toEqual([wrong, "5"]);
  }
  expect(a.transfer).toHaveBeenCalledTimes(1);
});

const first = connection("17:03 CET ECE 4 → 17:40 CET Frankfurt (Main) Hauptbahnhof ‖17m‖");
/** The fallbacks of a change as plot.ts passes them on: found as the page's worker finds them, as rows. */
const rowsFor = (plan: Connection, change: number): ChangeFallbacks =>
  fallbackRowsOf(
    new Fallbacks({ ...plot, clock }).forChange(plan, change).map((a) => ({
      connection: a.connection,
      line: a.line,
      arrive: arrive(a.lands, plan.arrival, clock),
      missed: a.missed,
    })),
    plan,
    names,
    trips,
    minTransfer,
    clock,
  );
/** The first's fallbacks at Frankfurt. */
const fallbacks = rowsFor(first, 0);
const selection: Selected = {
  i: 0,
  card: cardOf(first, names, trips, minTransfer, clock),
  timeline: timelineOf(first, names, trips, minTransfer, clock),
  all: 28,
  changes: [fallbacks],
  failed: null,
  strengths: strengths(first, listed),
  booking: null,
};
const selected: PanelState = { ...picked, title: "Selected connection", picks: [], rows: [], selection };
/** Every change's fallbacks opened (they come collapsed behind their change). */
async function openAll(root: ParentNode): Promise<void> {
  for (const head of root.querySelectorAll<HTMLButtonElement>(".change .head[aria-expanded='false']"))
    await fireEvent.click(head);
}

// Origin: recorded — the plot above, Mannheim Hbf → Würzburg Hbf, Sun 6 Dec 2026 17:00, Transitous + EFA + DB, searched 5 Dec 2026; feature 88c72cd (PR #155), as a card and timeline by the cards (PR #159); review — of PR #159, a hovered ride previewing the selection, fixed by selectedTrip (PR #159)
test("a selection: back to the list, its card, a timeline of its rides and changes, the fallbacks under each change", async () => {
  const a = actions();
  const { container } = render(Panel, { props: { panel: selected, actions: a } });
  await fireEvent.click(screen.getByRole("button", { name: "← all 28 connections" }));
  expect(a.back).toHaveBeenCalled();
  expect(texts(container, ".selected .top")).toEqual(["17:03 → 19:37 CET 2h34 1 change min 17m ≈ 80 %"]);
  // The rides and the change between them, in order; behind it, its fallbacks.
  expect(texts(container, ".timeline > li > :first-child")).toEqual([
    "17:03 Mannheim Hbf",
    "17m change · 7 fallbacks · best 20:25 +48m›",
    "17:57 Frankfurt (Main) Hauptbahnhof",
  ]);
  expect(texts(container, ".leg")).toEqual([
    "17:03 Mannheim Hbf ECE 4 → Hamburg Hbf 37m 17:40 Frankfurt (Main) Hauptbahnhof",
    "17:57 Frankfurt (Main) Hauptbahnhof ICE 725 → Nürnberg Hbf 1h40 19:37 Würzburg Hbf",
  ]);
  await openAll(container);
  expect(texts(container, ".change .if")).toEqual(["If missed:"]);
  expect(container.querySelectorAll(".change .row")).toHaveLength(7);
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
      panel: {
        ...selected,
        selection: { ...selection, all: 1, changes: [{ fallbacks: [], missed: [], count: "0 fallbacks", best: null }] },
      },
      actions: actions(),
    },
  });
  // Nothing behind the change to open.
  expect(texts(document.body, ".change .head")).toEqual(["17m change · no other connection from there"]);
  expect(document.querySelector("button.head")).toBeNull();
  // Nothing to go back to.
  expect(screen.queryByText(/← all/)).toBeNull();
});

// Origin: recorded — fallbacks may miss a change (fallback.ts's `missed`). On
// the recorded plot the first connection's change at Frankfurt has one: the
// U4 (40006) and U3 (30009) to Südbahnhof, missing the RE50 (4534) there by
// 1m, as fallback.ts finds it on testdata/web/plot-mannheim-wuerzburg.json;
// feature 88c72cd (PR #155), in the selection's timeline as small bars by this commit (PR #159).
test("a change's fallbacks missing a change come last, under the label, as the missed connections in the list", async () => {
  const { container } = render(Panel, { props: { panel: selected, actions: actions() } });
  await openAll(container);
  // Each row read as its text.
  expect(texts(container, ".change .if, .change .row .sr, .change .waits")).toEqual([
    "If missed:",
    "18:35 CET FlixBus N161 → 20:25 CET Würzburg Hbf · arrive 20:25 CET (+48m)",
    "18:58 CET ICE 727 → 20:37 CET Würzburg Hbf · arrive 20:37 CET (+1h00)",
    "19:24 CET RE50 (4534) → 20:48 CET Fulda Bahnhof ‖8m‖ 20:56 CET ICE 885 → 21:28 CET Würzburg Hbf · arrive 21:28 CET (+1h51) · ≈ 69 %",
    "19:57 CET ICE 729 → 21:35 CET Würzburg Hbf · arrive 21:35 CET (+1h58)",
    // Leaving more than 2 h after the missed ICE 725 (17:57), within the time box from there.
    "20:15 CET FlixBus N261 → 21:45 CET Würzburg Hbf · arrive 21:45 CET (+2h08)",
    "20:24 CET RE50 (4536) → 21:48 CET Fulda Bahnhof ‖8m‖ 21:56 CET ICE 685 → 22:28 CET Würzburg Hbf · arrive 22:28 CET (+2h51) · ≈ 69 %",
    "Only if a train waits: a change missed by up to 5m ✗",
    "19:25 CET U4 (40006) → 19:26 CET Frankfurt (Main) Willy-Brandt-Platz ‖2m⚠‖ 19:28 CET U3 (30009) → 19:32 CET Frankfurt (Main) Südbahnhof ‖missed 1m✗‖ 19:31 CET RE50 (4534) → 20:48 CET Fulda Bahnhof ‖8m‖ 20:56 CET ICE 885 → 21:28 CET Würzburg Hbf · arrive 21:28 CET (+1h51) · ≈ 8 %",
  ]);
});

/** An element's classes but Svelte's own. */
const classes = (e: Element): string => [...e.classList].filter((c) => !c.startsWith("svelte-")).join(" ");

// Origin: feature — the fallbacks as small bars (this commit, PR #159); recorded — the
// first connection's fallbacks above (Mannheim Hbf → Würzburg Hbf, Sun 6 Dec 2026,
// searched 5 Dec 2026).
test("a fallback as a small bar: its trains by type of service on the change's time, its arrival and delay, its stations; opened, its text", async () => {
  const a = actions();
  const { container } = render(Panel, { props: { panel: selected, actions: a } });
  await openAll(container);
  const rows = [...container.querySelectorAll<HTMLButtonElement>(".change .row")];
  // What each row shows: arrival and delay, then what is under its bar.
  expect(rows.map((r) => texts(r, ".arrival, .foot").join(" | "))).toEqual([
    "20:25 +48m | FlixBus N161",
    "20:37 +1h00 | ICE 727",
    "21:28 +1h51 ≈ 69 % | via Fulda Bahnhof",
    "21:35 +1h58 | ICE 729",
    "21:45 +2h08 | FlixBus N261",
    "22:28 +2h51 ≈ 69 % | via Fulda Bahnhof",
    "21:28 +1h51 ≈ 8 % | via Frankfurt (Main) Willy-Brandt-Platz · Frankfurt (Main) Südbahnhof · Fulda Bahnhof",
  ]);
  // Under an hour late amber, from an hour red.
  expect(rows.slice(0, 2).map((r) => classes(r.querySelector(".delay") ?? r))).toEqual(["delay late", "delay very"]);
  // The RE50 and ICE 885: on the time from the FlixBus N161's 18:35 to the ICE 685's 22:28
  // (233 minutes), from 19:24 (49) to 21:28 (173), the change at Fulda between them.
  const re50 = rows[2];
  if (!re50) throw new Error("no third fallback");
  expect(
    [...re50.querySelectorAll<HTMLElement>(".bar > span")].map((s) => [
      classes(s),
      Math.round((parseFloat(s.style.left) * 233) / 100),
      Math.round(((parseFloat(s.style.left) + parseFloat(s.style.width)) * 233) / 100),
    ]),
  ).toEqual([
    ["block regional", 49, 133],
    // jsdom lays nothing out: every wait is as narrow as a tick.
    ["wait ok tick", 133, 141],
    ["block long", 141, 173],
  ]);
  // Its text is its tooltip, and shows under it while opened.
  const text =
    "19:24 CET RE50 (4534) → 20:48 CET Fulda Bahnhof ‖8m‖ 20:56 CET ICE 885 → 21:28 CET Würzburg Hbf · arrive 21:28 CET (+1h51) · ≈ 69 %";
  expect(re50.title).toBe(text);
  const full = (): HTMLElement | null =>
    container.querySelector<HTMLElement>(`#${re50.getAttribute("aria-controls") ?? ""}`);
  expect([re50.getAttribute("aria-expanded"), full()?.hidden, full()?.textContent]).toEqual(["false", true, text]);
  await fireEvent.click(re50);
  expect([re50.getAttribute("aria-expanded"), full()?.hidden]).toEqual(["true", false]);
  await fireEvent.click(re50);
  expect([re50.getAttribute("aria-expanded"), full()?.hidden]).toEqual(["false", true]);
  // Hovered with a mouse it is emphasised in the plot, the missed one too by its place; a touch doesn't.
  await fireEvent.pointerEnter(re50, { pointerType: "mouse" });
  expect(a.selectedFallback).toHaveBeenLastCalledWith({ change: 0, k: 2 });
  await fireEvent.pointerLeave(re50, { pointerType: "mouse" });
  expect(a.selectedFallback).toHaveBeenLastCalledWith(null);
  await fireEvent.pointerEnter(rows[6] ?? re50, { pointerType: "mouse" });
  expect(a.selectedFallback).toHaveBeenLastCalledWith({ change: 0, k: 6 });
  await fireEvent.pointerEnter(re50, { pointerType: "touch" });
  await fireEvent.pointerLeave(re50, { pointerType: "touch" });
  expect(a.selectedFallback).toHaveBeenCalledTimes(3);
  // Origin: review — of PR #159: its change collapsed (Enter on the focused head) while the mouse
  // rests on a row, the row went without a pointerleave and stayed emphasised in the plot.
  const head = container.querySelector<HTMLButtonElement>(".change .head[aria-expanded='true']");
  if (!head) throw new Error("no open change");
  await fireEvent.click(head);
  expect(container.querySelectorAll(".change .row")).toHaveLength(0);
  expect(a.selectedFallback).toHaveBeenLastCalledWith(null);
  expect(a.selectedFallback).toHaveBeenCalledTimes(4);
});

// Origin: feature — the fallbacks as small bars (this commit, PR #159); recorded — the
// Mannheim Hbf → Würzburg Hbf plot above: the IC 2048's change at Heidelberg missed,
// the S1 (38139) gets back on the plan's RE8 (19084) at Osterburken.
test("a fallback back on the plan says so under its arrival, the plan's train faded", async () => {
  const plan = connection("19:23 CET IC 2048");
  const { container } = render(Panel, {
    props: {
      panel: {
        ...selected,
        selection: {
          ...selection,
          card: cardOf(plan, names, trips, minTransfer, clock),
          timeline: timelineOf(plan, names, trips, minTransfer, clock),
          changes: [rowsFor(plan, 0), rowsFor(plan, 1)],
        },
      },
      actions: actions(),
    },
  });
  await openAll(container);
  const back = container.querySelector(".change .row");
  if (!back) throw new Error("no fallback");
  expect(texts(back, ".arrival, .foot, .back")).toEqual([
    "22:20 +0 ≈ 49 %",
    "S1 (38139) · RE8 (19084)",
    "back on plan",
  ]);
  expect(classes(back.querySelector(".delay") ?? back)).toBe("delay ok");
  expect([...back.querySelectorAll(".bar > span")].map(classes)).toEqual([
    "block metro",
    "wait tight tick",
    "block regional plan",
  ]);
  expect(container.querySelectorAll(".change .back")).toHaveLength(1);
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

// Origin: feature — bahn.de booking links; data invented: the link stands for one booking.ts builds
test("a selection bahn.de can book links there in a new tab; one it can't has no link", () => {
  const link = "https://www.bahn.de/buchung/fahrplan/suche#cbs=true&gh=x";
  const { unmount } = render(Panel, {
    props: { panel: { ...selected, selection: { ...selection, booking: link } }, actions: actions() },
  });
  const a = screen.getByRole("link", { name: "Prices and tickets on bahn.de ↗" });
  expect(a.getAttribute("href")).toBe(link);
  expect(a.getAttribute("target")).toBe("_blank");
  unmount();
  render(Panel, { props: { panel: selected, actions: actions() } });
  expect(screen.queryByRole("link", { name: /bahn\.de/ })).toBeNull();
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

// Origin: feature — the user's request of 6 Dec 2026: each change's fallbacks collapsible behind
// the change, this commit (PR #159); recorded — the first connection's fallbacks above (Mannheim
// Hbf → Würzburg Hbf, Sun 6 Dec 2026, searched 5 Dec 2026), and the IC 2048's two changes.
test("a change's fallbacks come collapsed behind it, which says how many and the first to land; a click opens and closes them; another connection selected, closed again", async () => {
  const a = actions();
  const { container, rerender } = render(Panel, { props: { panel: selected, actions: a } });
  const head = (): HTMLButtonElement => {
    const h = container.querySelector<HTMLButtonElement>("button.head");
    if (!h) throw new Error("no change to open");
    return h;
  };
  const shown = (): number => container.querySelectorAll(".change .row").length;
  // The FlixBus N161 lands first, 48 minutes late (amber); the U4 that misses a change counts too.
  // Read as a button by what it says, without the chevron.
  expect(screen.getByRole("button", { name: "17m change · 7 fallbacks · best 20:25 +48m", expanded: false })).toBe(
    head(),
  );
  expect(classes(head().querySelector(".delay") ?? head())).toBe("delay late");
  const list = (): HTMLElement | null =>
    container.querySelector<HTMLElement>(`#${head().getAttribute("aria-controls") ?? ""}`);
  expect([head().getAttribute("aria-expanded"), list()?.hidden, shown()]).toEqual(["false", true, 0]);
  await fireEvent.click(head());
  expect([head().getAttribute("aria-expanded"), list()?.hidden, shown()]).toEqual(["true", false, 7]);
  await fireEvent.click(head());
  expect([head().getAttribute("aria-expanded"), list()?.hidden, shown()]).toEqual(["false", true, 0]);

  // Opened, it stays open while the same connection is selected (its fallbacks found anew, as after a flip).
  await fireEvent.click(head());
  await rerender({ panel: { ...selected, selection: { ...selection, changes: [rowsFor(first, 0)] } }, actions: a });
  expect(shown()).toBe(7);
  // Another connection selected: its changes closed. The IC 2048's first is back on the plan, +0 green.
  const plan = connection("19:23 CET IC 2048");
  await rerender({
    panel: {
      ...selected,
      selection: {
        ...selection,
        i: 5,
        card: cardOf(plan, names, trips, minTransfer, clock),
        timeline: timelineOf(plan, names, trips, minTransfer, clock),
        changes: [rowsFor(plan, 0), rowsFor(plan, 1)],
      },
    },
    actions: a,
  });
  expect(texts(container, ".change .head")).toEqual([
    "15m change · 3 fallbacks · best 22:20 +0›",
    "17m change · 1 fallback · best 23:29 +1h09›",
  ]);
  expect(classes(head().querySelector(".delay") ?? head())).toBe("delay ok");
  expect(shown()).toBe(0);
});

// Origin: feature — the user's request of 6 Dec 2026, this commit (PR #159); data partly
// invented: no recorded change has only fallbacks missing a change, so of the first
// connection's fallbacks at Frankfurt (recorded above) only the U4 one, missing the RE50 at
// Südbahnhof by 1m, is kept, to show what the change says then.
test("a change whose fallbacks all miss a change says they work only if a train waits", async () => {
  const found = new Fallbacks({ ...plot, clock })
    .forChange(first, 0)
    .filter((f) => f.missed)
    .map((f) => ({
      connection: f.connection,
      line: f.line,
      arrive: arrive(f.lands, first.arrival, clock),
      missed: true,
    }));
  const changes = [fallbackRowsOf(found, first, names, trips, minTransfer, clock)];
  const { container } = render(Panel, {
    props: { panel: { ...selected, selection: { ...selection, changes } }, actions: actions() },
  });
  expect(texts(container, ".change .head")).toEqual(["17m change · 1 fallback · only if a train waits›"]);
  await openAll(container);
  expect(texts(container, ".change .if, .change .waits")).toEqual([
    "If missed:",
    "Only if a train waits: a change missed by up to 5m ✗",
  ]);
  expect(container.querySelectorAll(".change .row")).toHaveLength(1);
});

// Origin: feature — the list's order chosen (the user's request of 15 Dec 2026); recorded — the plot above,
// Mannheim Hbf → Würzburg Hbf, Sun 6 Dec 2026 17:00, Transitous + EFA + DB, searched 5 Dec 2026
test("the list's order: chosen above the list, as the panel says; not with a selection", async () => {
  const a = actions();
  const { unmount } = render(Panel, { props: { panel: { ...picked, order: "arrival" }, actions: a } });
  const menu = screen.getByRole<HTMLSelectElement>("combobox", { name: "Order by" });
  expect(menu.value).toBe("arrival");
  expect([...menu.options].map((o) => [o.value, o.text])).toEqual([
    ["departure", "departure"],
    ["arrival", "arrival"],
    ["duration", "duration"],
    ["changes", "fewest changes"],
    ["buffer", "most buffer"],
  ]);
  await fireEvent.change(menu, { target: { value: "buffer" } });
  expect(a.reorder).toHaveBeenCalledWith("buffer");
  unmount();
  render(Panel, { props: { panel: selected, actions: actions() } });
  expect(screen.queryByRole("combobox", { name: "Order by" })).toBeNull();
});
