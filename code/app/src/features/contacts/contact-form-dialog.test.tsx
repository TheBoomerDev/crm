import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import { ContactFormDialog } from "@/features/contacts/contact-form-dialog"
import type { ContactDetail } from "@/features/contacts/types"
import i18n from "@/lib/i18n"

/**
 * El formulario valida en cliente antes de tocar la red: un email mal formado
 * no debe provocar ni un `POST`. Con un email válido se comprueba que viaja
 * normalizado (minúsculas) y, en un `409`, que la empresa del duplicado se
 * enlaza cuando el cuerpo la trae.
 */

const COMPANY_ID = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10"
const COMPANY_NAME = "Acme Iberia"

const CREATED: ContactDetail = {
  id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c01",
  first_name: "Marta",
  last_name: "Ruiz",
  full_name: "Marta Ruiz",
  email: "marta.ruiz@acme.es",
  is_primary: false,
  status: "active",
  tags: [],
  updated_at: "2026-11-26T10:00:00Z",
  created_at: "2026-11-26T10:00:00Z",
  deleted_at: null,
  emails_secondary: [],
  company: null,
}

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

function renderDialog(initialCompany?: { id: string; name: string }) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } })

  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={["/contacts"]}>
        <ContactFormDialog
          open
          onOpenChange={() => {}}
          initialCompany={initialCompany ?? null}
        />
      </MemoryRouter>
    </QueryClientProvider>
  )
}

function form() {
  return screen.getByRole("button", { name: i18n.t("contacts:form.submit") })
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("ContactFormDialog", () => {
  it("rejects an invalid email without calling the API", async () => {
    const user = userEvent.setup()
    const fetchMock = vi.fn(async () => jsonResponse(CREATED, 201))
    vi.stubGlobal("fetch", fetchMock)

    renderDialog()

    await user.type(screen.getByLabelText(i18n.t("contacts:form.firstNameLabel")), "Marta")
    await user.type(screen.getByLabelText(i18n.t("contacts:form.lastNameLabel")), "Ruiz")
    await user.type(screen.getByLabelText(i18n.t("contacts:form.emailLabel")), "marta@")
    await user.click(form())

    expect(
      await screen.findByText(i18n.t("contacts:form.errors.emailInvalid"))
    ).toBeInTheDocument()
    expect(fetchMock).not.toHaveBeenCalled()
  })

  it("sends the email normalized to lowercase", async () => {
    const user = userEvent.setup()
    const fetchMock = vi.fn(async () => jsonResponse(CREATED, 201))
    vi.stubGlobal("fetch", fetchMock)

    renderDialog()

    await user.type(screen.getByLabelText(i18n.t("contacts:form.firstNameLabel")), "Marta")
    await user.type(screen.getByLabelText(i18n.t("contacts:form.lastNameLabel")), "Ruiz")
    await user.type(
      screen.getByLabelText(i18n.t("contacts:form.emailLabel")),
      "Marta.Ruiz@Acme.ES"
    )
    await user.click(form())

    await waitFor(() => {
      expect(fetchMock).toHaveBeenCalledTimes(1)
    })

    const [path, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]
    expect(path).toBe("/api/contacts")
    expect(init.method).toBe("POST")
    expect(JSON.parse(String(init.body))).toMatchObject({
      first_name: "Marta",
      last_name: "Ruiz",
      email: "marta.ruiz@acme.es",
      status: "active",
    })
  })

  it("prefills and sends the company when created from a company detail", async () => {
    const user = userEvent.setup()
    const fetchMock = vi.fn(async () => jsonResponse({ ...CREATED, company_id: COMPANY_ID }, 201))
    vi.stubGlobal("fetch", fetchMock)

    renderDialog({ id: COMPANY_ID, name: COMPANY_NAME })

    expect(screen.getByLabelText(i18n.t("contacts:form.companyLabel"))).toHaveTextContent(
      COMPANY_NAME
    )
    await user.type(screen.getByLabelText(i18n.t("contacts:form.firstNameLabel")), "Marta")
    await user.type(screen.getByLabelText(i18n.t("contacts:form.lastNameLabel")), "Ruiz")
    await user.type(
      screen.getByLabelText(i18n.t("contacts:form.emailLabel")),
      "marta.ruiz@acme.es"
    )
    await user.click(form())

    await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(1))
    const [path, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]
    expect(path).toBe("/api/contacts")
    expect(JSON.parse(String(init.body))).toMatchObject({ company_id: COMPANY_ID })
  })

  it("links the duplicate's company on a 409 when the body carries it", async () => {
    const user = userEvent.setup()
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        jsonResponse(
          {
            code: "conflict",
            status: 409,
            message: "ya existe un contacto con el email «marta.ruiz@acme.es»",
            details: {
              duplicate: {
                kind: "contact",
                id: "019a0000-0000-7000-8000-00000000c001",
                email: "marta.ruiz@acme.es",
                company_id: COMPANY_ID,
                company_name: COMPANY_NAME,
              },
            },
          },
          409
        )
      )
    )

    renderDialog()

    await user.type(screen.getByLabelText(i18n.t("contacts:form.firstNameLabel")), "Marta")
    await user.type(screen.getByLabelText(i18n.t("contacts:form.lastNameLabel")), "Ruiz")
    await user.type(
      screen.getByLabelText(i18n.t("contacts:form.emailLabel")),
      "marta.ruiz@acme.es"
    )
    await user.click(form())

    expect(await screen.findByRole("alert")).toHaveTextContent(
      i18n.t("contacts:form.errors.conflict")
    )
    expect(
      screen.getByRole("link", {
        name: i18n.t("contacts:form.errors.conflictCompany", { name: COMPANY_NAME }),
      })
    ).toHaveAttribute("href", `/companies/${COMPANY_ID}`)
  })
})
