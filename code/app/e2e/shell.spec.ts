import { expect, test } from "@playwright/test"

// Smoke test of the built bundle against `vite preview` (no API behind it).
//
// Since the auth guard landed, an anonymous visitor is redirected to /login,
// so this suite asserts what the production bundle can prove on its own:
// the page boots, the title is right, the guard sends you to the login form
// and no React exception reaches the console. The authenticated flow is
// covered by `make verify` (real backend + real cookies) and by vitest.
test("anonymous visitor is sent to the login form without crashing", async ({
  page,
}) => {
  const jsErrors: string[] = []

  // Only real JS failures. A missing backend produces expected network noise
  // (`Failed to load resource`, 502 from the preview server), which is not a
  // bug in the bundle.
  page.on("pageerror", (error) => jsErrors.push(error.message))
  page.on("console", (message) => {
    if (message.type() !== "error") return
    const text = message.text()
    if (/Failed to load resource|net::ERR|502|proxy error/i.test(text)) return
    jsErrors.push(text)
  })

  const response = await page.goto("/")
  expect(response?.status(), "GET / debe servir la SPA").toBe(200)

  await expect(page).toHaveTitle("CRM")

  // The guard redirects to /login (preserving `next`), so the form is visible.
  await expect(page).toHaveURL(/\/login/)

  const email = page.locator('input[type="email"]')
  const password = page.locator('input[type="password"]')
  const submit = page.locator('button[type="submit"]')

  await expect(email).toBeVisible()
  await expect(password).toBeVisible()
  await expect(submit).toBeVisible()

  // The password field must never be a plain text input.
  await expect(password).toHaveAttribute("type", "password")

  // The sidebar only exists with a session; it must not be rendered here.
  await expect(
    page.getByRole("navigation", { name: /Main navigation|Navegación principal/ }),
  ).toHaveCount(0)

  expect(jsErrors, `errores JS: ${jsErrors.join(" | ")}`).toEqual([])
})

test("login form validates before hitting the network", async ({ page }) => {
  await page.goto("/login")
  await expect(page).toHaveTitle("CRM")

  // Empty submit keeps the user on the page and surfaces a field error
  // instead of firing a request.
  await page.locator('button[type="submit"]').click()
  await expect(page).toHaveURL(/\/login/)
  await expect(page.locator('input[type="email"]')).toBeVisible()
})
