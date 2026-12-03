import { defineConfig } from "vitest/config";

export default defineConfig({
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
