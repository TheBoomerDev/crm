import { render, screen } from "@testing-library/react"
import { MemoryRouter } from "react-router-dom"
import { describe, expect, it } from "vitest"

import { AppSidebar } from "@/components/app-sidebar"

/**
 * La sección activa del sidebar (UI_UX §3). Los enlaces de sección son prefijos
 * —solo el panel lleva `end`—, así que una ficha (`/companies/:id`) mantiene
 * marcada su sección. Esto se rompe con un `end` de más, y por eso hay un test:
 * `aria-current="page"` es lo que leen el CSS y los lectores de pantalla.
 */

function renderAt(path: string) {
  return render(
    <MemoryRouter initialEntries={[path]}>
      <AppSidebar />
    </MemoryRouter>
  )
}

function link(name: string) {
  return screen.getByRole("link", { name })
}

describe("AppSidebar active section", () => {
  it("marks Companies on the company detail route", () => {
    renderAt("/companies/0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10")

    expect(link("Companies")).toHaveAttribute("aria-current", "page")
    expect(link("Contacts")).not.toHaveAttribute("aria-current")
    expect(link("Dashboard")).not.toHaveAttribute("aria-current")
  })

  it("marks Companies on the list route itself", () => {
    renderAt("/companies")

    expect(link("Companies")).toHaveAttribute("aria-current", "page")
  })

  it("keeps Settings active on a settings child route", () => {
    renderAt("/settings/profile")

    expect(link("Settings")).toHaveAttribute("aria-current", "page")
    expect(link("Companies")).not.toHaveAttribute("aria-current")
  })

  it("marks only the dashboard on the root route", () => {
    renderAt("/")

    expect(link("Dashboard")).toHaveAttribute("aria-current", "page")
    expect(link("Companies")).not.toHaveAttribute("aria-current")
  })
})
