import path from "node:path"
import { fileURLToPath } from "node:url"

import react from "@vitejs/plugin-react"
import { defineConfig } from "vitest/config"

const rootDir = path.dirname(fileURLToPath(import.meta.url))

// Unit / component tests. jsdom (not happy-dom) because the shell reads
// localStorage, matchMedia and renders Radix primitives. Playwright lives in
// `playwright.config.ts` and is a separate runner on purpose: it needs a real
// browser and the built bundle.
export default defineConfig({
  plugins: [react()],
  resolve: {
    alias: {
      "@": path.resolve(rootDir, "src"),
    },
  },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test/setup.ts"],
    include: ["src/**/*.test.{ts,tsx}"],
    // Tailwind is irrelevant to behaviour; skipping CSS keeps the suite fast.
    css: false,
    // Tests must not leak state into each other: mocks and spies are reset
    // without every file having to remember.
    clearMocks: true,
    restoreMocks: true,
    // jsdom + userEvent is slow, and `make gate` runs this suite while the
    // backend test suite is hammering the same CPU: a component test that
    // takes 200 ms alone blew past Vitest's 5 s default inside the gate and
    // looked like a product bug. 15 s still fails a real hang.
    testTimeout: 15_000,
  },
})
