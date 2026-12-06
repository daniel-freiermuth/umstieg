// @vitest-environment jsdom
// Smoke test of the component setup (Svelte compiled for the browser,
// rendered into jsdom): the plot page's ⓘ card.
import { fireEvent, render, screen } from "@testing-library/svelte";
import { expect, test } from "vitest";
import InfoCard from "./InfoCard.svelte";

const props = {
  tz: "Europe/Berlin",
  description: "fastest possible remaining ride time",
  unit: "min",
  // As src/search.rs writes it into every plot.
  about: ["Data: Transitous, https://transitous.org/sources/ — live data where available."],
};

// Origin: feature — the ⓘ card, Svelte 5, 4c20013 (PR #155); data invented, the sources line as src/search.rs writes it
test("the ⓘ card names the zone and height, links the search's sources, and a click keeps it open until a press elsewhere", async () => {
  render(InfoCard, { props });
  expect(screen.getByText(/time \(Europe\/Berlin\)/).textContent).toBe(
    "x time (Europe/Berlin) · y fastest possible remaining ride time (min), goal at the bottom",
  );
  // The card is hidden until hovered or opened (its styles are injected).
  const link = screen.getByRole("link", { hidden: true });
  expect(link.getAttribute("href")).toBe("https://transitous.org/sources/");
  expect(link.parentElement?.textContent).toBe(props.about[0]);

  const button = screen.getByRole("button", { name: "How to read the plot" });
  expect(button.getAttribute("aria-expanded")).toBe("false");
  await fireEvent.click(button);
  expect(button.getAttribute("aria-expanded")).toBe("true");
  expect(button.parentElement?.classList.contains("open")).toBe(true);
  // A press inside the card keeps it open, one elsewhere closes it.
  await fireEvent.pointerDown(link);
  expect(button.getAttribute("aria-expanded")).toBe("true");
  await fireEvent.pointerDown(document.body);
  expect(button.getAttribute("aria-expanded")).toBe("false");
});

// Origin: feature — the ⓘ card, Svelte 5, 4c20013 (PR #155); data invented, the sources line as src/search.rs writes it
test("nothing pressed or clicked in the card reaches what it lies on (the plot)", async () => {
  const { container } = render(InfoCard, { props });
  const reached: string[] = [];
  for (const type of ["pointerdown", "wheel", "dblclick", "click"])
    container.addEventListener(type, () => {
      reached.push(type);
    });
  const button = screen.getByRole("button", { name: "How to read the plot" });
  await fireEvent.pointerDown(button);
  await fireEvent.wheel(button);
  await fireEvent.dblClick(button);
  await fireEvent.click(button);
  expect(reached).toEqual([]);
  // The button's own click still toggles.
  expect(button.getAttribute("aria-expanded")).toBe("true");
});
