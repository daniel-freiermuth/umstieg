// Strictest typescript-eslint presets, type-aware, for the TypeScript and the
// Svelte components alike.
import js from "@eslint/js";
import { defineConfig } from "eslint/config";
import svelte from "eslint-plugin-svelte";
import tseslint from "typescript-eslint";

export default defineConfig(
  { ignores: ["dist/", "node_modules/", ".stryker-tmp/", "reports/", "coverage/"] },
  js.configs.recommended,
  tseslint.configs.strictTypeChecked,
  tseslint.configs.stylisticTypeChecked,
  svelte.configs.recommended,
  {
    languageOptions: {
      parserOptions: {
        project: "./tsconfig.ts6.json",
        tsconfigRootDir: import.meta.dirname,
        extraFileExtensions: [".svelte"],
      },
    },
    rules: {
      eqeqeq: "error",
      "no-console": "error",
      "prefer-const": "error",
      "@typescript-eslint/explicit-function-return-type": ["error", { allowExpressions: true }],
      "@typescript-eslint/switch-exhaustiveness-check": "error",
      // Values are typed by decoding or construction, never by assertion.
      "@typescript-eslint/consistent-type-assertions": ["error", { assertionStyle: "never" }],
      "@typescript-eslint/no-explicit-any": "error",
      "@typescript-eslint/no-restricted-types": [
        "error",
        { types: { unknown: "Decode JSON with decode.ts; nothing else is untyped." } },
      ],
    },
  },
  // Components: their <script lang="ts"> through typescript-eslint's parser;
  // undefined names are TypeScript's to find, as in .ts files.
  {
    files: ["*.svelte", "*.svelte.ts"],
    languageOptions: { parserOptions: { parser: tseslint.parser } },
    rules: { "no-undef": "off" },
  },
  // The one place unchecked input (JSON.parse) is looked at.
  { files: ["decode.ts"], rules: { "@typescript-eslint/no-restricted-types": "off" } },
  // Tests, configs and the build script run in Node: type-checked against their types, not the browser's.
  {
    files: ["*.test.ts", "*.config.ts", "build.ts"],
    languageOptions: { parserOptions: { project: "./tsconfig.test.ts6.json" } },
  },
);
