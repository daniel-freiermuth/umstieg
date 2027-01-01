// What the plot page's components show, written by the page's script
// (plot.ts): Svelte state, so the components follow every change. The
// components call back into the script through `PanelActions`.

import type { Booking } from "./booking";
import type { Card, ChangeFallbacks, Entry } from "./cards";
import type { Order } from "./connections";
import type { Strengths } from "./raptor";
import { DEFAULT_TRANSFER } from "./transfer";
import { ALONE, type Party } from "./travellers";

/** The ⓘ card's content: the zone, the chosen height's meaning, what the search did. */
export interface Legend {
  tz: string;
  description: string;
  unit: string;
  about: readonly string[];
}

/** A pick, removed by clicking it. */
export interface PanelPick {
  id: string;
  info: string;
}
/** A listed connection, as a card: `i` is its index in the page's connections. */
export interface ListRow {
  i: number;
  card: Card;
  /** The connection as text ("09:21 CET → 12:41 CET  3h20  1×  min 14m" and its route), for screen readers. */
  header: string;
  route: string;
  /** Found through the picks, not among the best overall. */
  beaten: boolean;
  /** A change is missed (by up to the limit): it works only if a train waits. */
  missed: boolean;
  /** What it is among the listed best for (tinted on its card). */
  strengths: Strengths;
}
/** The selected connection: its card, its timeline, and its fallbacks per change. */
export interface Selected {
  /** Its index in the page's connections (its trains hovered are emphasised in the plot). */
  i: number;
  card: Card;
  /** What it is among the listed best for; null when not listed. */
  strengths: Strengths | null;
  timeline: Entry[];
  /** How many the list has, to go back to; none shown below two. */
  all: number;
  /**
   * Per change, in order, what to do if it is missed: those making every
   * change, then those missing one (under `Panel.missedLabel`); null while
   * they are being found, or if that failed.
   */
  changes: ChangeFallbacks[] | null;
  /** Why finding the fallbacks failed, if it did: selecting the connection again asks again. */
  failed: string | null;
  /** The link to it on bahn.de (booking.ts); null where bahn.de can't show it. */
  booking: Booking | null;
}
/** The side panel: the picks, its title, and the list or the selection. */
export interface Panel {
  title: string;
  /** A search the panel waits for is running. */
  busy: boolean;
  /** Why finding the fallbacks the plot draws failed, if it did (they are left out). */
  drawFailed: string | null;
  picks: PanelPick[];
  rows: ListRow[];
  /** Above the connections missing a change (the divider's accessible name) and a change's fallbacks missing one. */
  missedLabel: string;
  /** Listed connections beyond the rows shown. */
  more: number;
  selection: Selected | null;
  /** The switch: the searches keep to boarding and alighting restrictions (`restrictions=off` in the link: not). */
  restricted: boolean;
  /** The list's order (`order=…` in the link; by departure without). */
  order: Order;
  /** The time needed to change trains, in minutes (transfer.ts). */
  transfer: number;
  /** Who the links to bahn.de are priced for (travellers.ts). */
  party: Party;
}
/** What the panel's clicks and hovers do. */
export interface PanelActions {
  unpick: (id: string) => void;
  /** Hovering a connection previews it in the plot; hovering one of its trains (`trip`) emphasises that train too. */
  preview: (i: number | null, trip?: number) => void;
  /** Hovering a train of the selected connection emphasises it, without previewing anything (null: none). */
  selectedTrip: (trip: number | null) => void;
  /** Hovering a fallback (the `k`-th of change `change`) emphasises it in the plot (null: none). */
  selectedFallback: (at: { change: number; k: number } | null) => void;
  select: (i: number) => void;
  back: () => void;
  /** The switch flipped: the list, the picks' and the fallbacks found again as it says. */
  restrict: (on: boolean) => void;
  /** The list ordered otherwise. */
  reorder: (order: Order) => void;
  /** The time needed to change trains set (whole minutes): the list, the picks' and the fallbacks found again with it. */
  transfer: (minutes: number) => void;
  /** The travellers, their class or tickets changed: the link to bahn.de is priced for them. */
  party: (party: Party) => void;
}

/** A line of the tooltip under the name: muted, accented (a fallback's heading), or a warning (the missed ones' label). */
export interface Note {
  text: string;
  tone: "muted" | "accent" | "warn";
}
/** The tooltip over the plot: the hovered thing's name, then lines about it. */
export interface Tip {
  shown: boolean;
  /** A train's colour, shown before its name. */
  swatch: string | null;
  name: string;
  /** A ride's stretch, under the train's name. */
  sub: string | null;
  notes: Note[];
}

export const legend: Legend = $state({ tz: "", description: "", unit: "", about: [] });
export const panel: Panel = $state({
  title: "Finding connections…",
  busy: true,
  drawFailed: null,
  picks: [],
  rows: [],
  missedLabel: "",
  more: 0,
  selection: null,
  restricted: true,
  order: "departure",
  transfer: DEFAULT_TRANSFER,
  party: ALONE,
});
export const tip: Tip = $state({ shown: false, swatch: null, name: "", sub: null, notes: [] });
