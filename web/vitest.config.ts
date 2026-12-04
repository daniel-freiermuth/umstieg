import { svelte } from "@sveltejs/vite-plugin-svelte";
import { svelteTesting } from "@testing-library/svelte/vite";
import { defineConfig } from "vitest/config";

export default defineConfig({
  // Components are compiled for the browser and rendered into jsdom by the
  // tests that ask for it (`// @vitest-environment jsdom`); the rest run in Node.
  plugins: [svelte(), svelteTesting()],
  test: {
    include: ["*.test.ts"],
    // The property tests on random networks take seconds each (raptor's
    // five-criteria one ~2.5 s alone, ~5 s with the other files in parallel,
    // more under Stryker's instrumentation): Vitest's default 5 s is too tight.
    testTimeout: 60_000,
    // Of the modules the tests load (not the DOM scripts).
    coverage: { provider: "v8", reporter: ["text", "lcov"] },
  },
});
