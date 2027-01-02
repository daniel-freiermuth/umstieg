// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, expect, test, vi } from "vitest";
import PartyForm from "./PartyForm.svelte";
import { ALONE, type Card, type Party } from "./travellers";

afterEach(cleanup);

const two: Party = {
  travellers: [
    { age: "adult", cards: ["bc25"] },
    { age: "youth", cards: ["bc50"] },
  ],
  first: false,
  deutschlandTicket: false,
};
const choose = (name: string, value: string): Promise<boolean> =>
  fireEvent.change(screen.getByRole("combobox", { name, hidden: true }), { target: { value } });
const press = (name: string): Promise<boolean> => fireEvent.click(screen.getByRole("button", { name, hidden: true }));
const tick = (name: string): Promise<boolean> => fireEvent.click(screen.getByRole("checkbox", { name, hidden: true }));

// Origin: feature — several travellers, ages and discount cards for bahn.de's prices (the user, 2 Jan 2027); data
// invented.
test("each change of the travellers gives the whole party, the others as they were", async () => {
  const onchange = vi.fn<(party: Party) => void>();
  render(PartyForm, { props: { party: two, onchange } });
  screen.getByText("For 1 adult with BahnCard 25, 1 youth with BahnCard 50");
  const [adult, youth] = two.travellers;
  await choose("Age of traveller 2", "senior");
  expect(onchange).toHaveBeenLastCalledWith({ ...two, travellers: [adult, { age: "senior", cards: ["bc50"] }] });
  await choose("Discount card of traveller 1", "halbtax");
  expect(onchange).toHaveBeenLastCalledWith({ ...two, travellers: [{ age: "adult", cards: ["halbtax"] }, youth] });
  // A dog has no card.
  await choose("Age of traveller 2", "dog");
  expect(onchange).toHaveBeenLastCalledWith({ ...two, travellers: [adult, { age: "dog", cards: [] }] });
  await press("Remove traveller 1");
  expect(onchange).toHaveBeenLastCalledWith({ ...two, travellers: [youth] });
  await press("+ Add a traveller");
  expect(onchange).toHaveBeenLastCalledWith({ ...two, travellers: [adult, youth, { age: "adult", cards: [] }] });
  await tick("1st class");
  expect(onchange).toHaveBeenLastCalledWith({ ...two, first: true });
  await tick("Deutschland-Ticket");
  expect(onchange).toHaveBeenLastCalledWith({ ...two, deutschlandTicket: true });
});

// Origin: feature — one traveller may hold several discount cards (the user, 2 Jan 2027); bahn.de takes four of each.
// Data invented.
test("a traveller's cards are added, changed and removed one by one, up to four", async () => {
  const onchange = vi.fn<(party: Party) => void>();
  const holding = (...cards: Card[]): Party => ({ ...ALONE, travellers: [{ age: "adult", cards }] });
  const view = render(PartyForm, { props: { party: ALONE, onchange } });
  const menus = (): HTMLSelectElement[] => screen.getAllByRole("combobox", { name: /^Discount card/, hidden: true });
  const shown = (): (string | undefined)[] => menus().map((m) => m.selectedOptions[0]?.text);
  const empty = (): (string | undefined)[] => menus().map((m) => m.options[0]?.text);
  expect(shown()).toEqual(["No discount card"]);
  await choose("Discount card of traveller 1", "bc25");
  expect(onchange).toHaveBeenLastCalledWith(holding("bc25"));
  await view.rerender({ party: holding("bc25"), onchange });
  expect(shown()).toEqual(["BahnCard 25", "Add another card"]);
  expect(empty()).toEqual(["No discount card", "Add another card"]);
  // A card held isn't offered again.
  expect(menus().map((m) => [...m.options].some((o) => o.value === "bc25"))).toEqual([true, false]);
  await choose("Discount card 2 of traveller 1", "halbtax");
  expect(onchange).toHaveBeenLastCalledWith(holding("bc25", "halbtax"));
  await view.rerender({ party: holding("bc25", "halbtax", "nl40"), onchange });
  expect(empty()).toEqual(["Remove this card", "Remove this card", "Remove this card", "Add another card"]);
  await choose("Discount card 2 of traveller 1", "ga");
  expect(onchange).toHaveBeenLastCalledWith(holding("bc25", "ga", "nl40"));
  await choose("Discount card of traveller 1", "");
  expect(onchange).toHaveBeenLastCalledWith(holding("halbtax", "nl40"));
  await view.rerender({ party: holding("halbtax", "nl40"), onchange });
  expect(shown()).toEqual(["Halbtax (Switzerland)", "40% discount (Netherlands)", "Add another card"]);
  await view.rerender({ party: holding("bc25", "halbtax", "nl40", "ga"), onchange });
  expect(shown()).toHaveLength(4);
});

// Origin: feature — as above; data invented.
test("one traveller stays, a sixth can't come, and a dog has no card to choose", () => {
  const onchange = vi.fn<(party: Party) => void>();
  const alone = render(PartyForm, { props: { party: ALONE, onchange } });
  expect(screen.queryByRole("button", { name: "Remove traveller 1", hidden: true })).toBeNull();
  const card = (k: number): HTMLSelectElement =>
    screen.getByRole<HTMLSelectElement>("combobox", { name: `Discount card of traveller ${String(k)}`, hidden: true });
  expect(card(1).disabled).toBe(false);
  alone.unmount();
  const travellers = (["adult", "adult", "adult", "adult", "dog"] as const).map((age) => ({
    age,
    cards: [],
  }));
  render(PartyForm, { props: { party: { ...ALONE, travellers }, onchange } });
  expect(screen.queryByRole("button", { name: "+ Add a traveller", hidden: true })).toBeNull();
  expect(card(5).disabled).toBe(true);
});
