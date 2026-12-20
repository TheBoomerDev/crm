import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter, useLocation } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import NextActionsPage from "@/features/next-actions/next-actions-page"
import type { NextAction } from "@/features/next-actions/types"

/**
 * `/next` (F4-07): horizonte en la URL, contadores de cabecera y lista sin el
 * recorte de cinco filas por sección. La red se simula en `fetch`.
 */

const DUE = "2026-11-26T09:00:00Z"

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

/** Ficha mínima que el diálogo de detalle sabe pintar. */
function activityDetail(id: string, title: string) {
  return {
    id,
    kind: "task",
    type: "email",
    title,
    summary: "",
    status: "open",
    priority: "normal",
    occurred_at: null,
    due_at: DUE,
    contact_ids: [],
    rescheduled_count: 0,
    completed_at: null,
    updated_at: DUE,
    created_at: DUE,
    deleted_at: null,
    links: [],
    company: null,
    contacts: [],
    events: [],
  }
}

function action(
  id: string,
  title: string,
  overrides: Partial<NextAction> = {}
): NextAction {
  return {
    id,
    kind: "task",
    type: "email",
    title,
    due_at: DUE,
    status: "open",
    priority: "normal",
    company: { id: "company-1", name: "Acme Iberia" },
    contact: null,
    overdue_days: 0,
    bucket: "today",
    ...overrides,
  }
}

/**
 * La lista responde a `/api/next-actions`; cualquier `/api/activities/:id` se
 * responde con la ficha del id pedido, para poder afirmar que el deep link
 * `?activity=` la ha pedido de verdad.
 */
function mockApi(rows: NextAction[]) {
  const gets: URL[] = []
  const detailGets: string[] = []

  const api = {
    gets,
    detailGets,
    detail: null as { id: string; title: string } | null,
  }

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      const url = new URL(String(input), "http://localhost")
      if (url.pathname.startsWith("/api/activities/")) {
        const id = url.pathname.split("/").pop() as string
        detailGets.push(url.pathname)
        if (!api.detail || api.detail.id !== id) {
          return jsonResponse({ code: "not_found", status: 404, message: "nope" }, 404)
        }
        return jsonResponse(activityDetail(api.detail.id, api.detail.title))
      }
      gets.push(url)
      return jsonResponse(rows)
    })
  )

  return api
}

function LocationProbe() {
  const location = useLocation()
  return <output data-testid="location">{location.search}</output>
}

function renderPage(entry = "/next") {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })

  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[entry]}>
        <LocationProbe />
        <NextActionsPage />
      </MemoryRouter>
    </QueryClientProvider>
  )
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("NextActionsPage", () => {
  it("reads the horizon from the URL and shows the counters of the whole list", async () => {
    const rows = [
      action("overdue-1", "Send the revised proposal", {
        bucket: "overdue",
        overdue_days: 4,
      }),
      action("overdue-2", "Call the warehouse", {
        bucket: "overdue",
        overdue_days: 2,
      }),
      ...Array.from({ length: 6 }, (_, index) =>
        action(`today-${index}`, `Follow-up number ${index}`)
      ),
    ]
    const api = mockApi(rows)

    renderPage("/next?horizon=7")

    await screen.findByTestId("next-action-today-0")

    expect(api.gets[0].pathname).toBe("/api/next-actions")
    expect(api.gets[0].searchParams.get("horizon_days")).toBe("7")
    // La pantalla completa pide el máximo del endpoint...
    expect(api.gets[0].searchParams.get("limit")).toBe("200")
    // ...y una sola vez: contadores y lista comparten la clave de caché.
    expect(api.gets).toHaveLength(1)

    expect(screen.getByTestId("next-actions-counter-overdue")).toHaveTextContent(
      "2"
    )
    expect(screen.getByTestId("next-actions-counter-today")).toHaveTextContent("6")
    expect(
      screen.getByTestId("next-actions-counter-this-week")
    ).toHaveTextContent("0")

    // Sin recorte por sección: las seis filas de hoy están en el DOM y no hay
    // enlace de «ver el resto».
    for (const index of [0, 1, 2, 3, 4, 5]) {
      expect(screen.getByTestId(`next-action-today-${index}`)).toBeInTheDocument()
    }
    expect(screen.queryByRole("button", { name: /Show \d+ more/ })).toBeNull()
  })

  it("canonicalises the URL with the default horizon when none is given", async () => {
    const api = mockApi([])

    renderPage("/next")

    await waitFor(() =>
      expect(screen.getByTestId("location")).toHaveTextContent("horizon=30")
    )
    expect(api.gets[0].searchParams.get("horizon_days")).toBe("30")
    expect(
      await screen.findByText("Nothing pending in this horizon")
    ).toBeInTheDocument()
  })

  it("sends ?horizon=30 to the API as horizon_days=30", async () => {
    const api = mockApi([action("a", "Send the revised proposal")])

    renderPage("/next?horizon=30")

    await screen.findByTestId("next-action-a")

    // `horizon` son días y el endpoint lo llama `horizon_days`: un solo nombre
    // en la URL, el del contrato en la petición.
    expect(api.gets[0].pathname).toBe("/api/next-actions")
    expect(api.gets[0].searchParams.get("horizon_days")).toBe("30")
    expect(api.gets[0].searchParams.get("include_overdue")).toBe("true")
    expect(screen.getByTestId("location")).toHaveTextContent("horizon=30")
  })

  it("respects a horizon that is not one of the presets", async () => {
    const api = mockApi([action("a", "Send the revised proposal")])

    renderPage("/next?horizon=14")

    await screen.findByTestId("next-action-a")

    // Antes se caía al default y la URL mentía sobre lo que se estaba viendo.
    expect(api.gets[0].searchParams.get("horizon_days")).toBe("14")
    const select = screen.getByLabelText("Horizon") as HTMLSelectElement
    expect(select.value).toBe("14")
    expect(screen.getByTestId("location")).toHaveTextContent("horizon=14")
  })

  it("writes the new horizon in the URL and refetches with it", async () => {
    const user = userEvent.setup()
    const api = mockApi([action("a", "Send the revised proposal")])

    renderPage("/next?horizon=30")
    await screen.findByTestId("next-action-a")

    await user.selectOptions(screen.getByLabelText("Horizon"), "90")

    await waitFor(() =>
      expect(screen.getByTestId("location")).toHaveTextContent("horizon=90")
    )
    await waitFor(() =>
      expect(api.gets.at(-1)?.searchParams.get("horizon_days")).toBe("90")
    )
  })

  it("opens the detail of the action named in the URL", async () => {
    const api = mockApi([action("a", "Send the revised proposal")])
    api.detail = { id: "a", title: "Send the revised proposal" }

    renderPage("/next?horizon=30&activity=a")

    // El diálogo de detalle se monta en la página, sobre el parámetro.
    expect(await screen.findByRole("dialog")).toBeInTheDocument()
    await waitFor(() => expect(api.detailGets).toContain("/api/activities/a"))
  })
})
