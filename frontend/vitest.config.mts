import { defineConfig } from "vitest/config";

// Unit tests for the logic that has no DOM: intent parsing and the thread
// reducer. Components are checked in the running app.
export default defineConfig({
  resolve: { tsconfigPaths: true },
  test: {
    environment: "node",
    include: ["**/*.test.ts"],
  },
});
