import { expect, test } from "vitest";
import {
  AGES,
  ALONE,
  CARDS,
  MAX_CARDS,
  MAX_TRAVELLERS,
  type Party,
  ageName,
  cardName,
  partyIn,
  partyParams,
  partySummary,
  takesCards,
} from "./travellers";

/** A family: the parents each with a BahnCard 25 and a Halbtax, entered in either order, a teenager with a BahnCard 50, a child and a dog. */
const family: Party = {
  travellers: [
    { age: "adult", cards: ["bc25", "halbtax"] },
    { age: "youth", cards: ["bc50"] },
    { age: "adult", cards: ["halbtax", "bc25"] },
    { age: "child", cards: [] },
    { age: "dog", cards: [] },
  ],
  first: true,
  deutschlandTicket: true,
};

// Origin: feature — several travellers, ages and discount cards for bahn.de's prices (the user, 2 Jan 2027). Recorded:
// the codes, from bahn.de's /web/api/angebote/stammdaten, and how it writes several cards of one traveller, from its own
// scripts (2 Jan 2027). Invented: the family.
test("travellers go to bahn.de by age, cards and how many are alike", () => {
  expect(partyParams(ALONE)).toEqual(["kl=2", "r=13:16:KLASSENLOS:1"]);
  expect(partyParams(family)).toEqual([
    "kl=1",
    "r=13:17:KLASSE_2[21:KLASSENLOS]:2,9:23:KLASSE_2:1,11:16:KLASSENLOS:1,14:16:KLASSENLOS:1",
    "dltv=true",
  ]);
  const code = (t: Party["travellers"][number]): string | undefined => partyParams({ ...ALONE, travellers: [t] })[1];
  expect(AGES.map((age) => code({ age, cards: [] }))).toEqual(
    [13, 9, 12, 11, 8, 14].map((n) => `r=${String(n)}:16:KLASSENLOS:1`),
  );
  expect(CARDS.map((card) => code({ age: "adult", cards: [card] }))).toEqual(
    [
      "17:KLASSE_2",
      "17:KLASSE_1",
      "23:KLASSE_2",
      "23:KLASSE_1",
      "24:KLASSE_2",
      "24:KLASSE_1",
      "19:KLASSE_2",
      "19:KLASSE_1",
      "18:KLASSE_2",
      "18:KLASSE_1",
      "20:KLASSENLOS",
      "7:KLASSE_2",
      "21:KLASSENLOS",
      "1:KLASSE_2",
      "1:KLASSE_1",
      "22:KLASSENLOS",
    ].map((c) => `r=13:${c}:1`),
  );
  expect(code({ age: "senior", cards: ["nl40", "vorteilscard", "halbtax", "bc50first"] })).toBe(
    "r=12:23:KLASSE_1[20:KLASSENLOS|21:KLASSENLOS|22:KLASSENLOS]:1",
  );
});

// Origin: feature — as above; data invented.
test("travellers are named in the menus and summed up in a line", () => {
  expect(partySummary(ALONE)).toBe("1 adult");
  expect(partySummary(family)).toBe(
    "2 adults with BahnCard 25 + Halbtax (Switzerland), 1 youth with BahnCard 50, 1 child, 1 dog · 1st class · Deutschland-Ticket",
  );
  const summed = (count: number): string[] =>
    AGES.map((age) => partySummary({ ...ALONE, travellers: Array(count).fill({ age, cards: [] }) }));
  expect(summed(1)).toEqual(["1 adult", "1 youth", "1 senior", "1 child", "1 small child", "1 dog"]);
  expect(summed(2)).toEqual(["2 adults", "2 youths", "2 seniors", "2 children", "2 small children", "2 dogs"]);
  expect(AGES.map(ageName)).toEqual([
    "Adult (27–64)",
    "Youth (15–26)",
    "Senior (65+)",
    "Child (6–14)",
    "Child (0–5)",
    "Dog",
  ]);
  expect(CARDS.map(cardName)).toEqual([
    "BahnCard 25",
    "BahnCard 25, 1st class",
    "BahnCard 50",
    "BahnCard 50, 1st class",
    "BahnCard 100",
    "BahnCard 100, 1st class",
    "BahnCard Business 25",
    "BahnCard Business 25, 1st class",
    "BahnCard Business 50",
    "BahnCard Business 50, 1st class",
    "Vorteilscard (Austria)",
    "KlimaTicket (Austria)",
    "Halbtax (Switzerland)",
    "GA (Switzerland)",
    "GA (Switzerland), 1st class",
    "40% discount (Netherlands)",
  ]);
  expect(AGES.filter(takesCards)).toEqual(["adult", "youth", "senior", "child"]);
});

// Origin: feature — as above; data invented: what localStorage may hold.
test("stored travellers are read back; anything else is one adult", () => {
  expect(partyIn(JSON.stringify(family))).toEqual(family);
  const many = (n: number): string => JSON.stringify({ ...ALONE, travellers: Array(n).fill(ALONE.travellers[0]) });
  expect(partyIn(many(MAX_TRAVELLERS)).travellers).toHaveLength(5);
  const full: Party = { ...ALONE, travellers: [{ age: "adult", cards: CARDS.slice(0, MAX_CARDS) }] };
  expect(full.travellers[0]?.cards).toHaveLength(4);
  expect(partyIn(JSON.stringify(full))).toEqual(full);
  const wrong = [
    null,
    "",
    "25",
    many(0),
    many(MAX_TRAVELLERS + 1),
    JSON.stringify({ ...family, first: "yes" }),
    JSON.stringify({ ...family, deutschlandTicket: null }),
    JSON.stringify({ ...family, travellers: [{ age: "adult", cards: ["bc75"] }] }),
    JSON.stringify({ ...family, travellers: [{ age: "adult", cards: CARDS.slice(0, MAX_CARDS + 1) }] }),
    JSON.stringify({ ...family, travellers: [{ age: "giant", cards: [] }] }),
  ];
  for (const text of wrong) expect(partyIn(text), String(text)).toEqual(ALONE);
});
