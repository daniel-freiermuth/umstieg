import { expect, test } from "vitest";
import { linkParts } from "./links";

// The ⓘ card's "This search" lines (src/search.rs's `about`), e.g. the data sources line every plot carries.
// Origin: feature — links in the ⓘ card's lines, 4c20013 (PR #155); data invented, after the sources line src/search.rs writes
test("an address in a line becomes a link, the text around it stays", () => {
  expect(linkParts("Data: Transitous, https://transitous.org/sources/ — live data where available.")).toEqual([
    { text: "Data: Transitous, " },
    { text: "https://transitous.org/sources/", url: "https://transitous.org/sources/" },
    { text: " — live data where available." },
  ]);
});

// Origin: feature — links in the ⓘ card's lines, 4c20013 (PR #155); data invented, after the sources line src/search.rs writes
test("a closing parenthesis or full stop right after an address stays text", () => {
  expect(linkParts("(see https://transitous.org/sources).")).toEqual([
    { text: "(see " },
    { text: "https://transitous.org/sources", url: "https://transitous.org/sources" },
    { text: ")." },
  ]);
});

// Origin: feature — links in the ⓘ card's lines, 4c20013 (PR #155); data invented, after the sources line src/search.rs writes
test("text without an address is one run; two addresses with text between are five", () => {
  expect(linkParts("Rough routes: 3 change stations")).toEqual([{ text: "Rough routes: 3 change stations" }]);
  expect(linkParts("https://a.example, then https://b.example/x,")).toEqual([
    { text: "https://a.example", url: "https://a.example" },
    { text: ", then " },
    { text: "https://b.example/x", url: "https://b.example/x" },
    { text: "," },
  ]);
  expect(linkParts("")).toEqual([]);
});

// Origin: feature — links in the ⓘ card's lines, 4c20013 (PR #155); data invented, after the sources line src/search.rs writes
test("only https addresses, ending before whitespace or <", () => {
  expect(linkParts("http://a.example or https://b.example<c")).toEqual([
    { text: "http://a.example or " },
    { text: "https://b.example", url: "https://b.example" },
    { text: "<c" },
  ]);
});
