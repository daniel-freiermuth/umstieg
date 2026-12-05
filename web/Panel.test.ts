// @vitest-environment jsdom
// The plot page's panel and tooltip as plot.ts writes them (ui.svelte.ts).
// Origin: recorded — the texts of a real plot, Mannheim Hbf → Würzburg Hbf, Sat 5 Dec
// 2026 17:00 Europe/Berlin (Transitous + EFA + DB, searched 4 Dec 2026),
// with the FlixBus N161 from Frankfurt picked and the first connection
// selected, as the shell in Svelte showed them in Chromium; test added
// 88c72cd (PR #155).
import { fireEvent, render, screen } from "@testing-library/svelte";
import { expect, test, vi } from "vitest";
import Panel from "./Panel.svelte";
import Tooltip from "./Tooltip.svelte";
import type { Panel as PanelState, PanelActions, Tip } from "./ui.svelte";

const actions = (): PanelActions => ({
  unpick: vi.fn(),
  preview: vi.fn(),
  select: vi.fn(),
  back: vi.fn(),
  restrict: vi.fn(),
});

const N161 =
  "FlixBus N161 → Budapest Népliget bus station · 18:35 GMT+1 Frankfurt (Main) Hauptbahnhof → 19:45 GMT+1 Wertheim Kreisverkehr Almosenberg";
const picked: PanelState = {
  title: "4 best connections pass it",
  busy: false,
  // The id is plot.ts's own (opaque to the panel): made up here.
  picks: [{ id: "ride:41:18:35", info: N161 }],
  rows: [
    {
      i: 1,
      header: "17:03 CET → 20:25 CET  3h22  1×  min 55m",
      route:
        "17:03 CET ECE 4 → 17:40 CET Frankfurt (Main) Hauptbahnhof ‖55m‖ 18:35 CET FlixBus N161 → 20:25 CET Würzburg Hbf",
      beaten: false,
      missed: false,
    },
    {
      i: 30,
      header: "17:35 CET → 20:25 CET  2h50  1×  min missed 5m✗",
      route:
        "17:35 CET RE70 (4576) → 18:40 CET Frankfurt (Main) Hauptbahnhof ‖missed 5m✗‖ 18:35 CET FlixBus N161 → 20:25 CET Würzburg Hbf",
      beaten: true,
      missed: true,
    },
  ],
  missedLabel: "Only if a train waits: a change missed by up to 5m ✗",
  more: 0,
  selection: null,
  restricted: true,
};

// Origin: recorded — the texts of a real plot above, Mannheim Hbf → Würzburg Hbf, Sat 5 Dec 2026 17:00, Transitous + EFA + DB, searched 4 Dec 2026; feature 88c72cd (PR #155)
test("the list: the picks under the title, each removed by a click; the missed connections under their label; beaten ones marked", async () => {
  const a = actions();
  const { container } = render(Panel, { props: { panel: picked, actions: a } });
  expect(screen.getByRole("heading").textContent).toBe("4 best connections pass it");
  const pick = container.querySelector<HTMLButtonElement>(".pick");
  if (!pick) throw new Error("no pick");
  expect(pick.textContent).toBe(`${N161}×`);
  expect(pick.compareDocumentPosition(screen.getByRole("heading")) & Node.DOCUMENT_POSITION_PRECEDING).toBeTruthy();
  await fireEvent.click(pick);
  expect(a.unpick).toHaveBeenCalledWith("ride:41:18:35");

  const rows = [...container.querySelectorAll(".candidate")];
  expect(rows.map((r) => r.textContent)).toEqual([
    `${picked.rows[0]?.header ?? ""}${picked.rows[0]?.route ?? ""}`,
    `${picked.rows[1]?.header ?? ""} · beaten overall${picked.rows[1]?.route ?? ""}`,
  ]);
  // The label stands right above the first missed one.
  expect(rows[1]?.previousElementSibling?.textContent).toBe("Only if a train waits: a change missed by up to 5m ✗");
  expect(screen.getAllByText(/Only if a train waits/)).toHaveLength(1);
  expect(screen.queryByText(/more: click lines/)).toBeNull();
});

// Origin: recorded — the texts of a real plot above, Mannheim Hbf → Würzburg Hbf, Sat 5 Dec 2026 17:00, Transitous + EFA + DB, searched 4 Dec 2026; feature 88c72cd (PR #155)
test("a row previews under a mouse, not under a finger, and a click or tap selects it", async () => {
  const a = actions();
  const { container } = render(Panel, { props: { panel: picked, actions: a } });
  const row = container.querySelector(".candidate");
  if (!row) throw new Error("no row");
  await fireEvent.pointerEnter(row, { pointerType: "touch" });
  expect(a.preview).not.toHaveBeenCalled();
  await fireEvent.pointerEnter(row, { pointerType: "mouse" });
  expect(a.preview).toHaveBeenLastCalledWith(1);
  await fireEvent.pointerLeave(row, { pointerType: "mouse" });
  expect(a.preview).toHaveBeenLastCalledWith(null);
  await fireEvent.click(row);
  expect(a.select).toHaveBeenCalledWith(1);
});

// Origin: recorded — the texts of a real plot above, Mannheim Hbf → Würzburg Hbf, Sat 5 Dec 2026 17:00, Transitous + EFA + DB, searched 4 Dec 2026; feature 88c72cd (PR #155)
test("beyond the rows shown, the list says how many more", () => {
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

const selected: PanelState = {
  ...picked,
  title: "Selected connection",
  picks: [],
  rows: [],
  selection: {
    header: "17:03 CET → 19:37 CET  2h34  1×  min 17m",
    route:
      "17:03 CET ECE 4 → 17:40 CET Frankfurt (Main) Hauptbahnhof\n‖17m‖\n17:57 CET ICE 725 → 19:37 CET Würzburg Hbf",
    all: 28,
    changes: [
      {
        at: "Frankfurt (Main) Hauptbahnhof",
        fallbacks: [
          { text: "• 18:35 CET FlixBus N161 → 20:25 CET Würzburg Hbf · arrive 20:25 CET (+48m)", label: false },
          { text: "• 18:58 CET ICE 727 → 20:37 CET Würzburg Hbf · arrive 20:37 CET (+1h00)", label: false },
        ],
      },
    ],
    failed: null,
  },
};

// Origin: recorded — the texts of a real plot above, Mannheim Hbf → Würzburg Hbf, Sat 5 Dec 2026 17:00, Transitous + EFA + DB, searched 4 Dec 2026; feature 88c72cd (PR #155)
test("a selection: back to the list, the route a ride per line, the fallbacks per change", async () => {
  const a = actions();
  const { container } = render(Panel, { props: { panel: selected, actions: a } });
  await fireEvent.click(screen.getByRole("button", { name: "← all 28 connections" }));
  expect(a.back).toHaveBeenCalled();
  expect(screen.getByText(/‖17m‖/).textContent).toBe(selected.selection?.route);
  expect([...container.querySelectorAll(".change > div")].map((d) => d.textContent)).toEqual([
    "If the change at Frankfurt (Main) Hauptbahnhof is missed:",
    "• 18:35 CET FlixBus N161 → 20:25 CET Würzburg Hbf · arrive 20:25 CET (+48m)",
    "• 18:58 CET ICE 727 → 20:37 CET Würzburg Hbf · arrive 20:37 CET (+1h00)",
  ]);
});

// Origin: recorded — the texts of a real plot above, Mannheim Hbf → Würzburg Hbf, Sat 5 Dec 2026 17:00, Transitous + EFA + DB, searched 4 Dec 2026; feature 88c72cd (PR #155)
test("a selection whose fallbacks are being found says so; a change with none says no other connection goes from there", () => {
  const s = selected.selection;
  if (!s) throw new Error("no selection");
  const { container, unmount } = render(Panel, {
    props: { panel: { ...selected, busy: true, selection: { ...s, changes: null } }, actions: actions() },
  });
  expect(screen.getByText("Finding the fallbacks…")).toBeTruthy();
  expect(container.querySelector(".panel")?.getAttribute("aria-busy")).toBe("true");
  unmount();
  // The FlixBus N61 picked: its only connection, 18:39 ICE 9563 then the N61 at 22:00.
  render(Panel, {
    props: {
      panel: {
        ...selected,
        selection: { ...s, all: 1, changes: [{ at: "Frankfurt (Main) Hauptbahnhof", fallbacks: [] }] },
      },
      actions: actions(),
    },
  });
  expect(screen.getByText("no other connection from there")).toBeTruthy();
  // Nothing to go back to.
  expect(screen.queryByText(/← all/)).toBeNull();
});

// Origin: recorded — the texts of a real plot above, Mannheim Hbf → Würzburg Hbf, Sat 5 Dec 2026 17:00, Transitous + EFA + DB, searched 4 Dec 2026; feature 88c72cd (PR #155)
test("a selection whose fallbacks' search failed says so where they would be, not busy; back to the list stays", async () => {
  // Review of PR #155, finding 2: it kept saying "Finding the fallbacks…".
  const s = selected.selection;
  if (!s) throw new Error("no selection");
  const a = actions();
  const { container } = render(Panel, {
    props: { panel: { ...selected, selection: { ...s, changes: null, failed: "out of memory" } }, actions: a },
  });
  expect([...container.querySelectorAll(".change")].map((d) => d.textContent)).toEqual([
    "The search failed: out of memory",
  ]);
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
// plot.ts puts last, under the label (fallback.ts::fallbackLines); test added
// 88c72cd (PR #155).
const U4 =
  "• 19:25 CET U4 (40006) → 19:26 CET Frankfurt (Main) Willy-Brandt-Platz ‖2m⚠‖ 19:28 CET U3 (30009) → 19:32 CET Frankfurt (Main) Südbahnhof ‖missed 1m✗‖ 19:31 CET RE50 (4534) → 20:48 CET Fulda Bahnhof ‖8m‖ 20:56 CET ICE 885 → 21:28 CET Würzburg Hbf · arrive 21:28 CET (+1h51)";
const WAITS = "Only if a train waits: a change missed by up to 5m ✗";

// Origin: recorded — the fallback texts above, Mannheim Hbf → Würzburg Hbf, Sun 6 Dec 2026 17:00, searched 5 Dec 2026; feature 88c72cd (PR #155)
test("a selection's fallbacks missing a change come last, under the label", () => {
  const s = selected.selection;
  if (!s) throw new Error("no selection");
  const fallbacks = [
    { text: "• 18:35 CET FlixBus N161 → 20:25 CET Würzburg Hbf · arrive 20:25 CET (+48m)", label: false },
    { text: WAITS, label: true },
    { text: U4, label: false },
  ];
  const { container } = render(Panel, {
    props: {
      panel: { ...selected, selection: { ...s, changes: [{ at: "Frankfurt (Main) Hauptbahnhof", fallbacks }] } },
      actions: actions(),
    },
  });
  expect(
    [...container.querySelectorAll(".change > div")].map((d) => [d.className.split(" ")[0], d.textContent]),
  ).toEqual([
    ["fb", "If the change at Frankfurt (Main) Hauptbahnhof is missed:"],
    ["fb", fallbacks[0]?.text],
    ["missed-label", WAITS],
    ["fb", U4],
  ]);
});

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
