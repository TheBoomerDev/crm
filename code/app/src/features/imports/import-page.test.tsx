import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import { AuthProvider } from "@/features/auth/session"
import type { SessionUser } from "@/features/auth/types"
import ImportPage from "@/features/imports/import-page"
import type { ImportJob, TwentyStatus } from "@/features/imports/types"
import i18n from "@/lib/i18n"
import { ThemeProvider } from "@/lib/theme"

/**
 * Pantalla `/imports` (docs/IMPORTACION.md §4).
 *
 * La red se simula, no el negocio: la pantalla usa el `api.ts` real y las cuatro
 * rutas acordadas. Lo que se comprueba es el cableado y las reglas que importan
 * —solo `admin`, previsualizar antes de escribir, confirmación explícita con la
 * política elegida, cuerpo exacto de la petición y seguimiento del job hasta que
 * termina— no el pintado de Tailwind.
 */

const ADMIN: SessionUser = {
  id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10",
  email: "admin@crm.local",
  name: "Admin",
  role: "admin",
  locale: "en",
  theme: "system",
  active: true,
  must_change_password: false,
  last_login_at: "2026-11-26T08:00:00Z",
  created_at: "2026-01-10T08:00:00Z",
  updated_at: "2026-11-20T09:30:00Z",
}

const MEMBER: SessionUser = {
  ...ADMIN,
  id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b11",
  email: "ana@crm.local",
  name: "Ana",
  role: "member",
}

const STATUS: TwentyStatus = {
  configured: true,
  connected: true,
  base_url: "https://twenty.example.com",
  last_job: null,
}

const PREVIEW_JOB: ImportJob = {
  id: "job-preview-1",
  source: "twenty",
  status: "completed",
  dry_run: true,
  entities: ["companies", "contacts"],
  policy: "overwrite",
  stats: { created: 7, updated: 2, skipped: 1, failed: 1 },
  issues: [
    {
      entity: "contact",
      external_id: "twenty-person-1",
      code: "missing_email",
      message: "Person without email",
    },
  ],
  created_ids: [],
  base_url: "https://twenty.example.com",
  limit_per_entity: 50,
  started_at: "2026-11-28T09:00:00Z",
  finished_at: "2026-11-28T09:00:05Z",
  created_by: ADMIN.id,
}

const RUNNING_JOB: ImportJob = {
  id: "job-run-1",
  source: "twenty",
  status: "running",
  dry_run: false,
  entities: ["companies", "contacts", "deals"],
  policy: "skip",
  stats: { created: 0, updated: 0, skipped: 0, failed: 0 },
  issues: [],
  created_ids: [],
  base_url: "https://twenty.example.com",
  started_at: "2026-11-28T10:00:00Z",
  finished_at: null,
  created_by: ADMIN.id,
}

const DONE_JOB: ImportJob = {
  ...RUNNING_JOB,
  status: "completed",
  stats: { created: 4, updated: 1, skipped: 3, failed: 0 },
  finished_at: "2026-11-28T10:00:20Z",
}

type Call = { url: URL; method: string; body?: unknown }
type Handler = (call: Call) => Response | null

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

function mockApi({ user = ADMIN, handler }: { user?: SessionUser; handler?: Handler } = {}) {
  const calls: Call[] = []

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(String(input), "http://localhost")
      const call: Call = {
        url,
        method: init?.method ?? "GET",
        body: init?.body ? (JSON.parse(String(init.body)) as unknown) : undefined,
      }
      calls.push(call)

      const handled = handler?.(call)
      if (handled) return handled

      if (url.pathname === "/api/auth/me") return jsonResponse({ user })
      if (url.pathname === "/api/imports/twenty/status") return jsonResponse(STATUS)

      return jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
    })
  )

  return calls
}

function renderPage() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })

  return render(
    <QueryClientProvider client={queryClient}>
      <ThemeProvider>
        <MemoryRouter initialEntries={["/imports"]}>
          <AuthProvider>
            <ImportPage />
          </AuthProvider>
        </MemoryRouter>
      </ThemeProvider>
    </QueryClientProvider>
  )
}

const FIND = { timeout: 5000 }

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("ImportPage", () => {
  it("previews with the selected entities, policy and row limit, and writes nothing", async () => {
    const calls = mockApi({
      handler: (call) =>
        call.url.pathname === "/api/imports/twenty/preview" && call.method === "POST"
          ? jsonResponse(PREVIEW_JOB)
          : null,
    })
    const user = userEvent.setup()

    renderPage()

    expect(
      await screen.findByRole("heading", { level: 1, name: i18n.t("imports:title") }, FIND)
    ).toBeInTheDocument()
    // La tarjeta de estado llega del GET acordado, no de un valor inventado.
    expect(await screen.findByText(i18n.t("imports:status.configured"), {}, FIND)).toBeInTheDocument()
    expect(screen.getByText("twenty.example.com")).toBeInTheDocument()

    await user.click(screen.getByLabelText(i18n.t("imports:form.entities.deals")))
    await user.selectOptions(
      screen.getByLabelText(i18n.t("imports:form.policyLegend")),
      "overwrite"
    )
    await user.type(screen.getByLabelText(i18n.t("imports:form.limitLabel")), "50")
    await user.click(screen.getByRole("button", { name: i18n.t("imports:actions.preview") }))

    const report = await screen.findByRole(
      "region",
      { name: i18n.t("imports:preview.heading") },
      FIND
    )

    const post = calls.find((call) => call.url.pathname === "/api/imports/twenty/preview")
    expect(post?.method).toBe("POST")
    expect(post?.body).toEqual({
      entities: ["companies", "contacts"],
      policy: "overwrite",
      limit_per_entity: 50,
    })

    // Previsualizar no escribe: nunca se llama a `/run`.
    expect(calls.some((call) => call.url.pathname === "/api/imports/twenty/run")).toBe(false)

    expect(within(report).getByText("7")).toBeInTheDocument()
    expect(within(report).getByText(i18n.t("imports:report.dryRun"))).toBeInTheDocument()
    expect(within(report).getByText("missing_email")).toBeInTheDocument()
    expect(within(report).getByText(i18n.t("imports:report.status.completed"))).toBeInTheDocument()
  })

  it("runs only after an explicit confirmation and follows the job until it completes", async () => {
    let jobReads = 0
    const calls = mockApi({
      handler: (call) => {
        if (call.url.pathname === "/api/imports/twenty/run" && call.method === "POST") {
          return jsonResponse(RUNNING_JOB)
        }
        if (call.url.pathname === `/api/imports/jobs/${RUNNING_JOB.id}`) {
          jobReads += 1
          return jsonResponse(jobReads === 1 ? RUNNING_JOB : DONE_JOB)
        }
        return null
      },
    })
    const user = userEvent.setup()

    renderPage()

    await screen.findByText(i18n.t("imports:status.configured"), {}, FIND)
    await user.click(screen.getByRole("button", { name: i18n.t("imports:actions.run") }))

    const dialog = await screen.findByRole("dialog", {}, FIND)
    expect(within(dialog).getByText(i18n.t("imports:confirm.title"))).toBeInTheDocument()
    // Abrir el diálogo no lanza nada: la escritura exige una segunda acción.
    expect(calls.some((call) => call.url.pathname === "/api/imports/twenty/run")).toBe(false)

    await user.click(
      within(dialog).getByRole("button", { name: i18n.t("imports:actions.confirmRun") })
    )

    const post = calls.find((call) => call.url.pathname === "/api/imports/twenty/run")
    expect(post?.body).toEqual({ entities: ["companies", "contacts", "deals"], policy: "skip" })
    // Sin tope no viaja `limit_per_entity`: el contrato lo declara opcional.
    expect(post?.body && "limit_per_entity" in (post.body as object)).toBe(false)

    const report = await screen.findByRole(
      "region",
      { name: i18n.t("imports:report.title") },
      FIND
    )
    expect(within(report).getByText(i18n.t("imports:report.status.running"))).toBeInTheDocument()
    expect(within(report).getByText(/job-run-1/)).toBeInTheDocument()

    // El job se sigue por `GET /api/imports/jobs/:id` hasta que deja de correr.
    await waitFor(
      () => {
        const done = screen.getByRole("region", { name: i18n.t("imports:report.title") })
        expect(within(done).getByText(i18n.t("imports:report.status.completed"))).toBeInTheDocument()
        expect(within(done).getByText("4")).toBeInTheDocument()
      },
      { timeout: 6000 }
    )
    expect(jobReads).toBeGreaterThanOrEqual(2)
  })

  it("keeps members out and never calls the import API", async () => {
    const calls = mockApi({ user: MEMBER })

    renderPage()

    expect(await screen.findByText(i18n.t("users:forbidden.title"), {}, FIND)).toBeInTheDocument()
    expect(calls.filter((call) => call.url.pathname.startsWith("/api/imports"))).toHaveLength(0)
    expect(screen.queryByRole("button", { name: i18n.t("imports:actions.preview") })).toBeNull()
  })

  it("blocks both actions when there is no entity or the limit is out of range", async () => {
    mockApi()
    const user = userEvent.setup()

    renderPage()
    await screen.findByText(i18n.t("imports:status.configured"), {}, FIND)

    for (const entity of ["companies", "contacts", "deals"] as const) {
      await user.click(screen.getByLabelText(i18n.t(`imports:form.entities.${entity}`)))
    }

    expect(screen.getByText(i18n.t("imports:form.noEntities"))).toBeInTheDocument()
    expect(screen.getByRole("button", { name: i18n.t("imports:actions.preview") })).toBeDisabled()
    expect(screen.getByRole("button", { name: i18n.t("imports:actions.run") })).toBeDisabled()

    await user.click(screen.getByLabelText(i18n.t("imports:form.entities.companies")))
    await user.type(screen.getByLabelText(i18n.t("imports:form.limitLabel")), "0")

    expect(screen.getByText(i18n.t("imports:form.limitInvalid"))).toBeInTheDocument()
    expect(screen.getByRole("button", { name: i18n.t("imports:actions.preview") })).toBeDisabled()
    expect(screen.getByRole("button", { name: i18n.t("imports:actions.run") })).toBeDisabled()
  })

  it("explains an import API that is not deployed yet instead of showing a raw error", async () => {
    mockApi({
      handler: (call) =>
        call.url.pathname === "/api/imports/twenty/status"
          ? jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
          : null,
    })

    renderPage()

    expect(await screen.findByText(i18n.t("imports:error.unavailable"), {}, FIND)).toBeInTheDocument()
  })
})
