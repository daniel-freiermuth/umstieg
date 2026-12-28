// `.svelte` imports for the tools on TypeScript 6 (ESLint, Stryker), by
// tsconfig.ts6.json and, for the tests, tsconfig.test.ts6.json:
// svelte-check with TypeScript 7 blanks Svelte's own declaration in
// node_modules, so that it reports imports of missing components.
// Not "*.svelte", which would clash with Svelte's before svelte-check has run.
declare module "*svelte" {
  import type { LegacyComponentType } from "svelte/legacy";
  const component: LegacyComponentType;
  export default component;
}
