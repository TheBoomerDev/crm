import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import { Toaster } from "@/components/ui/toaster"
import { NextActionsList } from "@/features/next-actions/next-actions-list"
import type { NextAction } from "@/features/next-actions/types"

/**
 * La red se simula a nivel de `fetch`, no del hook: el componente habla con la
 * API igual que en producción (mismo `api.ts`, mismas URLs `?horizon_days=`),
 * y las aserciones cubren el cableado —agrupación, días de retraso, mutación
 * optimista y su rollback—, no un doble del componente.
 *
 * Las fechas de los fixtures son fijas y el `bucket` viene del servidor: el
 * render no reinterpreta la fecha, así que el test no depende del huso horario
 * de la máquina. Solo se afirma el texto local de la fecha en el caso de la
 * fila agrupada.
 */

const DUE = "2026-11-26T09:00:00Z"

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

function action(
  id: string,
  title: string,
  overrides: Partial<NextAction> = {}
): NextAction {
  return {
    id,
    kind: "task",
    type: "call",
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

type MockApi = {
  gets: URL[]
  posts: URL[]
  pending: Array<(response: Response) => void>
  setRows: (rows: NextAction[]) => void
  /** Resuelve las peticiones de escritura pendientes con el estado pedido. */
  flush: (body?: unknown, status?: number) => void
}

/**
 * GET responde siempre la lista vigente; POST queda pendiente hasta que el test
 * lo resuelve. Así se puede afirmar que la fila desaparece **antes** de que el
 * servidor conteste, que es justo lo que el patrón optimista promete.
 */
function mockApi(initialRows: NextAction[]): MockApi {
  let rows = initialRows
  const gets: URL[] = []
  const posts: URL[] = []
  const pending: Array<(response: Response) => void> = []

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(String(input), "http://localhost")
      const method = (init?.method ?? "GET").toUpperCase()

      if (method === "GET") {
        gets.push(url)
        return jsonResponse(rows)
      }

      posts.push(url)
      return new Promise<Response>((resolve) => {
        pending.push(resolve)
      })
    })
  )

  return {
    gets,
    posts,
    pending,
    setRows: (next) => {
      rows = next
    },
    flush: (body: unknown = {}, status = 200) => {
      for (const resolve of pending.splice(0)) resolve(jsonResponse(body, status))
    },
  }
}

function renderList(
  props: Partial<React.ComponentProps<typeof NextActionsList>> = {},
  entry = "/next"
) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })

  const view = render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[entry]}>
        <NextActionsList {...props} />
        <Toaster />
      </MemoryRouter>
    </QueryClientProvider>
  )

  return { ...view, queryClient }
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("NextActionsList", () => {
  it("groups four actions in three buckets with a header and a count per section", async () => {
    const api = mockApi([
      action("a", "Send the revised proposal", {
        bucket: "overdue",
        overdue_days: 3,
      }),
      action("b", "Call Marta", {
        bucket: "overdue",
        overdue_days: 1,
        priority: "high",
      }),
      action("c", "Confirm the visit", { bucket: "today" }),
      action("d", "Prepare the demo", { bucket: "this_week" }),
    ])

    renderList()

    await screen.findByTestId("next-action-a")

    // Cabeceras en el orden canónico, y ninguna sección vacía.
    expect(
      screen.getAllByRole("heading", { level: 3 }).map((node) => node.textContent)
    ).toEqual(["Overdue", "Today", "This week"])
    expect(screen.queryByTestId("next-actions-group-tomorrow")).toBeNull()
    expect(screen.queryByTestId("next-actions-group-later")).toBeNull()

    // Cuenta por grupo.
    expect(screen.getByTestId("next-actions-count-overdue")).toHaveTextContent(
      "2 actions"
    )
    expect(screen.getByTestId("next-actions-count-today")).toHaveTextContent(
      "1 action"
    )
    expect(screen.getByTestId("next-actions-count-this_week")).toHaveTextContent(
      "1 action"
    )

    // Días de retraso, en rojo y con plural correcto.
    expect(screen.getByTestId("next-action-overdue-a")).toHaveTextContent(
      "3 days late"
    )
    expect(screen.getByTestId("next-action-overdue-b")).toHaveTextContent(
      "1 day late"
    )
    expect(screen.getByTestId("next-action-overdue-a")).toHaveClass(
      "text-destructive"
    )
    expect(screen.queryByTestId("next-action-overdue-c")).toBeNull()

    // Empresa enlazada a su ficha.
    const rowA = screen.getByTestId("next-action-a")
    expect(within(rowA).getByRole("link", { name: "Acme Iberia" })).toHaveAttribute(
      "href",
      "/companies/company-1"
    )

    // La ventana pedida viaja a la API tal y como la documenta API.md.
    expect(api.gets).toHaveLength(1)
    expect(api.gets[0].pathname).toBe("/api/next-actions")
    expect(api.gets[0].searchParams.get("horizon_days")).toBe("30")
    expect(api.gets[0].searchParams.get("limit")).toBe("50")
    expect(api.gets[0].searchParams.get("include_overdue")).toBe("true")
  })

  it("removes the row on the click, before the mutation resolves", async () => {
    const api = mockApi([
      action("a", "Send the revised proposal"),
      action("b", "Call Marta"),
    ])

    renderList()
    const row = await screen.findByTestId("next-action-a")
    const user = userEvent.setup()

    await user.click(
      within(row).getByRole("button", {
        name: "Complete Send the revised proposal",
      })
    )

    // El POST sigue en vuelo: la fila ya no está en el DOM.
    await waitFor(() => expect(screen.queryByTestId("next-action-a")).toBeNull())
    expect(api.pending).toHaveLength(1)
    expect(api.posts[0].pathname).toBe("/api/activities/a/complete")
    expect(screen.queryByTestId("next-action-a")).toBeNull()
    expect(screen.getByTestId("next-action-b")).toBeInTheDocument()

    // El servidor confirma y la lista revalidada no la trae.
    api.setRows([action("b", "Call Marta")])
    api.flush({ activity: { id: "a" }, next: null })

    await waitFor(() => expect(api.gets.length).toBeGreaterThan(1))
    expect(screen.queryByTestId("next-action-a")).toBeNull()
    expect(screen.getByTestId("next-action-b")).toBeInTheDocument()
  })

  it("brings the row back and warns when the server rejects the completion", async () => {
    const api = mockApi([
      action("a", "Send the revised proposal"),
      action("b", "Call Marta"),
    ])

    renderList()
    const row = await screen.findByTestId("next-action-a")
    const user = userEvent.setup()

    await user.click(
      within(row).getByRole("button", {
        name: "Complete Send the revised proposal",
      })
    )
    await waitFor(() => expect(screen.queryByTestId("next-action-a")).toBeNull())

    api.flush({ code: "internal_error", status: 500, message: "boom" }, 500)

    expect(await screen.findByTestId("next-action-a")).toBeInTheDocument()
    expect(
      await screen.findByText("The action could not be completed")
    ).toBeInTheDocument()
    expect(screen.getByTestId("next-action-b")).toBeInTheDocument()
  })

  it("shows five rows per section and links to the rest", async () => {
    const rows = Array.from({ length: 7 }, (_, index) =>
      action(`row-${index}`, `Follow-up number ${index}`)
    )
    mockApi(rows)

    renderList({ perGroupLimit: 5 })

    await screen.findByTestId("next-action-row-0")
    expect(screen.queryByTestId("next-action-row-5")).toBeNull()
    expect(screen.getByTestId("next-actions-count-today")).toHaveTextContent(
      "7 actions"
    )

    const user = userEvent.setup()
    await user.click(screen.getByRole("button", { name: "Show 2 more" }))

    expect(screen.getByTestId("next-action-row-5")).toBeInTheDocument()
    expect(screen.getByTestId("next-action-row-6")).toBeInTheDocument()

    await user.click(screen.getByRole("button", { name: "Show fewer" }))
    expect(screen.queryByTestId("next-action-row-5")).toBeNull()
  })

  it("links each row to the activity detail and keeps the rest of the search", async () => {
    mockApi([action("a", "Send the revised proposal")])

    renderList({}, "/next?horizon=7")

    const row = await screen.findByTestId("next-action-a")
    const link = within(row).getByTestId("next-action-open-a")

    // Enlace real (no un div con onClick): se copia y se abre en otra pestaña,
    // y el horizonte de la URL viaja con él.
    expect(link.tagName).toBe("A")
    expect(link).toHaveAttribute("href", expect.stringContaining("activity=a"))
    expect(link).toHaveAttribute("href", expect.stringContaining("horizon=7"))
  })

  it("explains the empty horizon and points at the calendar", async () => {
    mockApi([])

    renderList({ horizonDays: 7 })

    expect(
      await screen.findByText("Nothing pending in this horizon")
    ).toBeInTheDocument()
    expect(
      screen.getByText(
        "No open action is due in the next 7 days. Widen the horizon or plan the next step from the calendar."
      )
    ).toBeInTheDocument()
    expect(
      screen.getByRole("link", { name: "Create action from the calendar" })
    ).toHaveAttribute("href", "/")
  })

  it("offers a retry when the list cannot be loaded", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        jsonResponse({ code: "internal_error", status: 503, message: "down" }, 503)
      )
    )

    renderList()

    expect(await screen.findByTestId("next-actions-error")).toBeInTheDocument()
    expect(
      screen.getByRole("button", { name: "Retry" })
    ).toBeInTheDocument()
  })
})
