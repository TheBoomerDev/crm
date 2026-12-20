import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it, vi } from "vitest"

import { ActivityDialog } from "@/features/activities/activity-dialog"
import { toDateTimeInput } from "@/features/activities/dates"
import i18n from "@/lib/i18n"

/**
 * El diálogo se prueba a nivel de `fetch`, como el resto de la app: la
 * validación, la serialización y el cierre son lo que importa, no un doble del
 * hook. Lo que se comprueba aquí es lo que puede romperse en silencio:
 *
 * - un formulario inválido **no** llega a la red (ni un POST que el servidor
 *   rechazaría con 422);
 * - una tarea viaja con `kind=task` y `due_at`, sin `occurred_at`;
 * - una interacción, al revés;
 * - el diálogo se cierra cuando el servidor acepta.
 */

const DAY = "2026-11-26"

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

function summary(overrides: Record<string, unknown> = {}) {
  return {
    id: "activity-1",
    kind: "task",
    type: "call",
    title: "Enviar la propuesta",
    status: "open",
    priority: "normal",
    contact_ids: [],
    rescheduled_count: 0,
    occurred_at: null,
    due_at: new Date(2026, 10, 26, 9, 0).toISOString(),
    completed_at: null,
    deleted_at: null,
    created_at: "2026-11-20T09:00:00Z",
    updated_at: "2026-11-20T09:00:00Z",
    ...overrides,
  }
}

function renderDialog(initialCompany?: { id: string; name: string }) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
  const onOpenChange = vi.fn()

  render(
    <QueryClientProvider client={queryClient}>
      <ActivityDialog
        open
        onOpenChange={onOpenChange}
        initialDay={DAY}
        initialCompany={initialCompany ?? null}
      />
    </QueryClientProvider>
  )

  return { onOpenChange }
}

/** `GET /api/activities/:id`: la ficha completa que precarga la edición. */
function detail(overrides: Record<string, unknown> = {}) {
  return {
    ...summary(),
    summary: "Incluir el descuento del 5 %",
    remind_at: "2026-11-25T07:00:00Z",
    previous_due_at: "2026-11-24T08:00:00Z",
    owner_id: "user-1",
    company: { id: "company-1", name: "Acme Iberia" },
    contact_ids: ["contact-1"],
    contacts: [{ id: "contact-1", full_name: "Marta Ruiz" }],
    links: [{ label: "Propuesta", url: "https://acme.es/propuesta" }],
    external_ids: { demo: "seed" },
    cancellation_reason: "El cliente pidió aplazarlo",
    events: [
      {
        id: "event-1",
        action: "cancelled",
        from: "open",
        to: "cancelled",
        actor_id: "user-1",
        actor_kind: "user",
        at: "2026-11-26T10:00:00Z",
      },
    ],
    ...overrides,
  }
}

function renderEditDialog() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
  const onOpenChange = vi.fn()

  render(
    <QueryClientProvider client={queryClient}>
      <ActivityDialog open onOpenChange={onOpenChange} activityId="activity-1" />
    </QueryClientProvider>
  )

  return { onOpenChange }
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("ActivityDialog", () => {
  it("rejects an empty title without calling the API", async () => {
    const user = userEvent.setup()
    const fetchMock = vi.fn()
    vi.stubGlobal("fetch", fetchMock)

    renderDialog()

    await user.click(
      screen.getByRole("button", { name: i18n.t("activities:dialog.submit") })
    )

    expect(
      await screen.findByText(i18n.t("activities:errors.titleRequired"))
    ).toBeInTheDocument()
    expect(fetchMock).not.toHaveBeenCalled()
  })

  it("creates a task for the day with kind=task and due_at, then closes", async () => {
    const user = userEvent.setup()
    const fetchMock = vi.fn(async () => jsonResponse(summary(), 201))
    vi.stubGlobal("fetch", fetchMock)

    const { onOpenChange } = renderDialog({ id: "company-1", name: "Acme Iberia" })

    await user.click(
      screen.getByRole("tab", { name: i18n.t("activities:dialog.tabs.context") })
    )
    expect(screen.getByLabelText(i18n.t("activities:dialog.companyLabel"))).toHaveTextContent(
      "Acme Iberia"
    )
    await user.click(screen.getByRole("tab", { name: i18n.t("activities:dialog.tabs.general") }))
    await user.type(
      screen.getByLabelText(i18n.t("activities:dialog.titleLabel")),
      "Enviar la propuesta"
    )
    await user.click(
      screen.getByRole("button", { name: i18n.t("activities:dialog.submit") })
    )

    await waitFor(() => expect(onOpenChange).toHaveBeenCalledWith(false))

    expect(fetchMock).toHaveBeenCalledTimes(1)
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]
    expect(String(url)).toBe("/api/activities")
    expect(init.method).toBe("POST")

    const body = JSON.parse(String(init.body))
    expect(body.kind).toBe("task")
    expect(body.title).toBe("Enviar la propuesta")
    // El input es local y la API espera UTC: la 09:00 del día elegido.
    expect(body.due_at).toBe(new Date(2026, 10, 26, 9, 0).toISOString())
    expect(body.occurred_at).toBeUndefined()
    expect(body.company_id).toBe("company-1")
  })

  it("keeps every field when the user moves between tabs", async () => {
    const user = userEvent.setup()
    const fetchMock = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) =>
      jsonResponse(summary(), 201)
    )
    vi.stubGlobal("fetch", fetchMock)

    const { onOpenChange } = renderDialog()

    await user.type(
      screen.getByLabelText(i18n.t("activities:dialog.titleLabel")),
      "Llamada de seguimiento"
    )
    await user.type(
      screen.getByLabelText(new RegExp(i18n.t("activities:dialog.summaryLabel"))),
      "Acordamos hablar el lunes"
    )

    // La pestaña activa desmonta el resto: el valor tiene que sobrevivir.
    await user.click(screen.getByRole("tab", { name: i18n.t("activities:dialog.tabs.planning") }))
    expect(screen.queryByLabelText(i18n.t("activities:dialog.titleLabel"))).not.toBeInTheDocument()

    await user.click(screen.getByRole("tab", { name: i18n.t("activities:dialog.tabs.context") }))
    await user.click(screen.getByRole("tab", { name: i18n.t("activities:dialog.tabs.general") }))

    expect(screen.getByLabelText(i18n.t("activities:dialog.titleLabel"))).toHaveValue(
      "Llamada de seguimiento"
    )
    expect(
      screen.getByLabelText(new RegExp(i18n.t("activities:dialog.summaryLabel")))
    ).toHaveValue("Acordamos hablar el lunes")

    await user.click(screen.getByRole("button", { name: i18n.t("activities:dialog.submit") }))
    await waitFor(() => expect(onOpenChange).toHaveBeenCalledWith(false))

    // La pestaña de planificación pide `/api/users`; el alta es el POST.
    const post = fetchMock.mock.calls.find(
      (call) => (call[1] as RequestInit | undefined)?.method === "POST"
    )
    const body = JSON.parse(String((post?.[1] as RequestInit).body))
    expect(body.title).toBe("Llamada de seguimiento")
    expect(body.summary).toBe("Acordamos hablar el lunes")
  })

  it("asks for the user list only when the planning tab opens", async () => {
    const user = userEvent.setup()
    const fetchMock = vi.fn(async (input: RequestInfo | URL, _init?: RequestInit) =>
      String(input).startsWith("/api/users")
        ? jsonResponse({ items: [{ id: "user-1", name: "Admin", active: true }], total: 1 })
        : jsonResponse(summary(), 201)
    )
    vi.stubGlobal("fetch", fetchMock)

    renderDialog()

    await user.click(screen.getByRole("tab", { name: i18n.t("activities:dialog.tabs.planning") }))

    await waitFor(() => {
      expect(fetchMock.mock.calls.some(([url]) => String(url).startsWith("/api/users"))).toBe(true)
    })
    expect(
      await screen.findByRole("option", { name: "Admin" })
    ).toBeInTheDocument()
    // Y el alta no ha enviado nada por abrir la pestaña.
    expect(
      fetchMock.mock.calls.some(
        (call) => (call[1] as RequestInit | undefined)?.method === "POST"
      )
    ).toBe(false)
  })

  it("creates an interaction with occurred_at and without due_at", async () => {
    const user = userEvent.setup()
    const fetchMock = vi.fn(async () =>
      jsonResponse(summary({ kind: "interaction", status: "done" }), 201)
    )
    vi.stubGlobal("fetch", fetchMock)

    const { onOpenChange } = renderDialog()

    await user.click(
      screen.getByRole("radio", { name: new RegExp(i18n.t("activities:dialog.kind.interaction")) })
    )
    await user.type(
      screen.getByLabelText(i18n.t("activities:dialog.titleLabel")),
      "Llamada con Marta"
    )
    await user.click(
      screen.getByRole("button", { name: i18n.t("activities:dialog.submit") })
    )

    await waitFor(() => expect(onOpenChange).toHaveBeenCalledWith(false))

    const [, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]
    const body = JSON.parse(String(init.body))
    expect(body.kind).toBe("interaction")
    expect(body.occurred_at).toBe(new Date(2026, 10, 26, 9, 0).toISOString())
    expect(body.due_at).toBeUndefined()
  })

  it("preloads the edit form from the detail with the nature locked and the audit in Contexto", async () => {
    const user = userEvent.setup()
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        if (String(input) === "/api/activities/activity-1" && init?.method !== "PATCH") {
          return jsonResponse(detail({ status: "cancelled" }))
        }
        if (String(input).startsWith("/api/users")) {
          return jsonResponse({ items: [{ id: "user-1", name: "Admin", active: true }], total: 1 })
        }
        return jsonResponse(summary(), 200)
      })
    )

    renderEditDialog()

    // Título, resumen y fechas vienen del detalle, no de la fila de lista.
    expect(
      await screen.findByDisplayValue("Enviar la propuesta")
    ).toBeInTheDocument()
    expect(screen.getByDisplayValue("Incluir el descuento del 5 %")).toBeInTheDocument()
    for (const radio of screen.getAllByRole("radio")) {
      expect(radio).toBeDisabled()
    }
    expect(screen.getByText(i18n.t("activities:dialog.kindLocked"))).toBeInTheDocument()

    await user.click(screen.getByRole("tab", { name: i18n.t("activities:dialog.tabs.planning") }))
    expect(
      screen.getByLabelText(new RegExp(i18n.t("activities:dialog.remindLabel")))
    ).toHaveValue(toDateTimeInput(detail().remind_at))
    expect(
      await screen.findByRole("option", { name: "Admin" })
    ).toBeInTheDocument()

    await user.click(screen.getByRole("tab", { name: i18n.t("activities:dialog.tabs.context") }))
    expect(screen.getByText(i18n.t("activities:dialog.cancelled.title"))).toBeInTheDocument()
    expect(screen.getByText("El cliente pidió aplazarlo")).toBeInTheDocument()
    expect(screen.getByDisplayValue("Propuesta")).toBeInTheDocument()
    expect(screen.getByText("seed")).toBeInTheDocument()
    expect(screen.getByTestId("activity-events")).toHaveTextContent(
      i18n.t("activities:dialog.events.action.cancelled")
    )
  })

  it("sends only what changed on edit and never the nature", async () => {
    const user = userEvent.setup()
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      if (String(input) === "/api/activities/activity-1" && init?.method !== "PATCH") {
        return jsonResponse(detail())
      }
      return jsonResponse(summary(), 200)
    })
    vi.stubGlobal("fetch", fetchMock)

    const { onOpenChange } = renderEditDialog()

    const title = await screen.findByDisplayValue("Enviar la propuesta")
    await user.clear(title)
    await user.type(title, "Enviar la propuesta final")
    await user.click(screen.getByRole("button", { name: i18n.t("activities:dialog.save") }))

    await waitFor(() => expect(onOpenChange).toHaveBeenCalledWith(false))

    const patch = fetchMock.mock.calls.find(
      (call) => (call[1] as RequestInit | undefined)?.method === "PATCH"
    )
    expect(patch).toBeDefined()
    expect(JSON.parse(String((patch?.[1] as RequestInit).body))).toEqual({
      title: "Enviar la propuesta final",
    })
  })

  it("opens the tab that holds the invalid field when the form does not validate", async () => {
    const user = userEvent.setup()
    const fetchMock = vi.fn()
    vi.stubGlobal("fetch", fetchMock)

    renderDialog()

    // El título es válido; la fecha de vencimiento se vacía desde otra pestaña.
    await user.type(
      screen.getByLabelText(i18n.t("activities:dialog.titleLabel")),
      "Llamada sin fecha"
    )
    await user.click(screen.getByRole("tab", { name: i18n.t("activities:dialog.tabs.planning") }))
    await user.clear(screen.getByLabelText(i18n.t("activities:dialog.dueLabel")))
    await user.click(screen.getByRole("button", { name: i18n.t("activities:dialog.submit") }))

    expect(
      await screen.findByText(i18n.t("activities:errors.dateRequired"))
    ).toBeInTheDocument()
    expect(
      screen.getByRole("tab", { name: i18n.t("activities:dialog.tabs.planning") })
    ).toHaveAttribute("data-state", "active")
    // La única petición es la lista de usuarios de «Planificación», ninguna de
    // escritura: un formulario inválido no llega al servidor.
    expect(
      fetchMock.mock.calls.some(
        (call) => (call[1] as RequestInit | undefined)?.method === "POST"
      )
    ).toBe(false)
  })
})
