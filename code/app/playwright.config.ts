import { defineConfig, devices } from "@playwright/test"

const PORT = 4173
const BASE_URL = `http://127.0.0.1:${PORT}`

// End-to-end smoke tests. The server under test is the *built* bundle served by
// `vite preview`, not the dev server: that is what production serves, and it is
// the only way to catch a build-time regression (missing env, broken import).
//
// `scripts/env.sh` is required on this host: the `node` in PATH is a proto shim
// and npm scripts fail with `fallback_loop`.
export default defineConfig({
  testDir: "./e2e",
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 1 : 0,
  workers: process.env.CI ? 1 : undefined,
  reporter: [["list"]],
  timeout: 30_000,
  expect: { timeout: 5_000 },
  use: {
    baseURL: BASE_URL,
    trace: "retain-on-failure",
    video: "off",
    screenshot: "only-on-failure",
  },
  projects: [
    {
      name: "chromium",
      use: { ...devices["Desktop Chrome"] },
    },
  ],
  webServer: {
    command:
      "bash ../../scripts/env.sh npm run build && bash ../../scripts/env.sh npx vite preview --port 4173 --strictPort",
    url: BASE_URL,
    reuseExistingServer: !process.env.CI,
    timeout: 180_000,
    stdout: "pipe",
    stderr: "pipe",
  },
})
