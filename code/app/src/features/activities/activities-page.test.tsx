import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter, useLocation } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import ActivitiesPage from "@/features/activities/activities-page"
import type { ActivitySummary } from "@/features/activities/types"
import i18n from "@/lib/i18n"

/**
 * La red se simula, no el negocio: la página usa el `api.ts` real, las mismas
 * URLs y el mismo sobre JSON. Lo que se comprueba es el cableado: parámetros del
 * listado, resolución de nombres por directorio, badges de estado y filtros en
 * la URL.
 */

const COMPANY_ID = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10"
const COMPANY_NAME = "Acme Iberia"
const CONTACT_ID = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c01"
const CONTACT_NAME = "Marta Ruiz"

const OPEN_TITLE = "Enviar propuesta revisada"
const DONE_TITLE = "Llamada con Marta"

const ACTIVITIES: ActivitySummary[] = [
  {
    id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4d01",
    kind: "task",
    type: "email",
    title: OPEN_TITLE,
    status: "open",
    priority: "high",
    occurred_at: null,
    due_at: "2026-11-27T09:00:00Z",
    company_id: COMPANY_ID,
    contact_ids: [CONTACT_ID],
    rescheduled_count: 0,
    completed_at: null,
    updated_at: "2026-11-26T10:00:00Z",
    created_at: "2026-11-26T10:00:00Z",
    deleted_at: null,
  },
  {
    id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4d02",
    kind: "interaction",
    type: "call",
    title: DONE_TITLE,
    status: "done",
    priority: "normal",
    outcome: "positive",
    occurred_at: "2026-11-25T10:30:00Z",
    due_at: null,
    company_id: COMPANY_ID,
    contact_ids: [CONTACT_ID],
    rescheduled_count: 0,
    completed_at: null,
    updated_at: "2026-11-25T11:00:00Z",
    created_at: "2026-11-25T11:00:00Z",
    deleted_at: null,
  },
  {
    id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4d03",
    kind: "task",
    type: "email",
    title: "Reabrir seguimiento",
    status: "done",
    priority: "normal",
    occurred_at: null,
    due_at: "2026-11-26T09:00:00Z",
    company_id: COMPANY_ID,
    contact_ids: [CONTACT_ID],
    rescheduled_count: 0,
    completed_at: "2026-11-26T10:00:00Z",
    updated_at: "2026-11-26T10:00:00Z",
    created_at: "2026-11-25T11:00:00Z",
    deleted_at: null,
  },
]

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  })
}

function detailResponse(activity: ActivitySummary) {
  return {
    ...activity,
    business_line_id: undefined,
    links: [],
    company: activity.company_id ? { id: COMPANY_ID, name: COMPANY_NAME, domain: null } : null,
    contacts: activity.contact_ids.map((id) => ({ id, full_name: CONTACT_NAME })),
    events: [],
  }
}

function stubApi() {
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input.toString()
    const method = init?.method ?? "GET"
    if (url.startsWith("/api/activities/")) {
      const path = url.split("?")[0]
      const id = path.split("/")[3]
      const activity = ACTIVITIES.find((item) => item.id === id) ?? ACTIVITIES[0]
      if (path.endsWith("/complete")) {
        return jsonResponse({ activity: { ...activity, status: "done" }, next: null })
      }
      if (path.endsWith("/cancel")) {
        return jsonResponse({ ...activity, status: "cancelled" })
      }
      if (method === "PATCH") {
        const body = JSON.parse(String(init?.body ?? "{}")) as Partial<ActivitySummary>
        return jsonResponse({ ...activity, ...body })
      }
      return jsonResponse(detailResponse(activity))
    }
    if (url.startsWith("/api/activities")) {
      return jsonResponse({ items: ACTIVITIES, next_cursor: null, total: ACTIVITIES.length })
    }
    if (url.startsWith("/api/companies")) {
      return jsonResponse({ items: [{ id: COMPANY_ID, name: COMPANY_NAME }], next_cursor: null })
    }
    if (url.startsWith("/api/contacts")) {
      return jsonResponse({
        items: [{ id: CONTACT_ID, full_name: CONTACT_NAME }],
        next_cursor: null,
      })
    }
    return jsonResponse({ code: "not_found", status: 404, message: url })
  })
  vi.stubGlobal("fetch", fetchMock)
  return fetchMock
}

function LocationProbe() {
  const location = useLocation()
  return <output data-testid="location">{location.search}</output>
}

function renderPage(initialEntry = "/activities") {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  })

  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[initialEntry]}>
        <LocationProbe />
        <ActivitiesPage />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("ActivitiesPage", () => {
  it("lists activities with their resolved names and status badges", async () => {
    stubApi()
    renderPage()

    const table = await screen.findByRole("table")
    expect(await within(table).findByText(OPEN_TITLE)).toBeInTheDocument()
    expect(within(table).getByText(DONE_TITLE)).toBeInTheDocument()

    // Los nombres salen del directorio, no del listado (la fila solo trae ids).
    expect(within(table).getAllByText(COMPANY_NAME)).toHaveLength(3)
    expect(within(table).getAllByText(CONTACT_NAME)).toHaveLength(3)

    expect(
      within(table).getByRole("combobox", {
        name: i18n.t("activities:statusSelectLabel", { title: OPEN_TITLE }),
      }),
    ).toHaveValue("open")
    expect(
      within(table).getByRole("combobox", {
        name: i18n.t("activities:statusSelectLabel", { title: "Reabrir seguimiento" }),
      }),
    ).toHaveValue("done")

    expect(screen.getByText(i18n.t("activities:filters.total", { count: 3 }))).toBeInTheDocument()
  })

  it("opens activity detail from its title and keeps it addressable in the URL", async () => {
    stubApi()
    const user = userEvent.setup()
    renderPage()

    await user.click(
      await screen.findByRole("button", {
        name: i18n.t("activities:openDetail", { title: OPEN_TITLE }),
      }),
    )

    expect(await screen.findByText(i18n.t("activities:dialog.editTitle"))).toBeInTheDocument()
    expect(screen.getByTestId("location")).toHaveTextContent(`activity=${ACTIVITIES[0].id}`)
  })

  it("changes a task status from its select using the status API", async () => {
    const fetchMock = stubApi()
    const user = userEvent.setup()
    renderPage()

    await screen.findByRole("table")
    const statusSelect = screen.getByRole("combobox", {
      name: i18n.t("activities:statusSelectLabel", { title: "Reabrir seguimiento" }),
    })
    await user.selectOptions(statusSelect, "open")

    await waitFor(() => {
      const request = fetchMock.mock.calls.find(([input, init]) => {
        const url = typeof input === "string" ? input : input.toString()
        return url.endsWith(`/${ACTIVITIES[2].id}`) && init?.method === "PATCH"
      })
      expect(request).toBeDefined()
      expect(JSON.parse(String(request?.[1]?.body))).toEqual({ status: "open" })
    })
  })

  it("uses completion and cancellation flows when those statuses are selected", async () => {
    const fetchMock = stubApi()
    const user = userEvent.setup()
    renderPage()

    await screen.findByRole("table")
    await user.selectOptions(
      screen.getByRole("combobox", {
        name: i18n.t("activities:statusSelectLabel", { title: OPEN_TITLE }),
      }),
      "done",
    )

    await waitFor(() => {
      expect(
        fetchMock.mock.calls.some(([input]) => {
          const url = typeof input === "string" ? input : input.toString()
          return url.endsWith(`/${ACTIVITIES[0].id}/complete`)
        }),
      ).toBe(true)
    })

    await user.selectOptions(
      screen.getByRole("combobox", {
        name: i18n.t("activities:statusSelectLabel", { title: OPEN_TITLE }),
      }),
      "cancelled",
    )
    await user.click(screen.getByRole("button", { name: i18n.t("activities:cancelDialog.confirm") }))
    expect(screen.getByText(i18n.t("activities:cancelDialog.reasonRequired"))).toBeInTheDocument()
    await user.type(
      screen.getByLabelText(i18n.t("activities:cancelDialog.reasonLabel")),
      "Ya no se necesita",
    )
    await user.click(screen.getByRole("button", { name: i18n.t("activities:cancelDialog.confirm") }))

    await waitFor(() => {
      const request = fetchMock.mock.calls.find(([input]) => {
        const url = typeof input === "string" ? input : input.toString()
        return url.endsWith(`/${ACTIVITIES[0].id}/cancel`)
      })
      expect(request).toBeDefined()
      expect(JSON.parse(String(request?.[1]?.body))).toEqual({ reason: "Ya no se necesita" })
    })
  })

  it("puts the status filter in the URL and asks the API for it", async () => {
    const fetchMock = stubApi()
    const user = userEvent.setup()
    renderPage("/activities")

    await screen.findByRole("table")
    fetchMock.mockClear()

    await user.selectOptions(
      screen.getByLabelText(i18n.t("activities:filters.status")),
      "done",
    )

    await waitFor(() =>
      expect(screen.getByTestId("location")).toHaveTextContent("status=done"),
    )

    const requested = fetchMock.mock.calls
      .map(([input]) => (typeof input === "string" ? input : input.toString()))
      .filter((url) => url.startsWith("/api/activities"))
    expect(requested.some((url) => url.includes("status=done"))).toBe(true)
  })

  it("shows an honest empty state when there is nothing recorded", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: RequestInfo | URL) => {
        const url = typeof input === "string" ? input : input.toString()
        if (url.startsWith("/api/activities")) {
          return jsonResponse({ items: [], next_cursor: null, total: 0 })
        }
        return jsonResponse({ items: [], next_cursor: null })
      }),
    )

    renderPage()

    expect(await screen.findByText(i18n.t("activities:empty.title"))).toBeInTheDocument()
  })
})
