import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { act, render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, beforeEach, describe, expect, it } from "vitest"
import { MemoryRouter } from "react-router-dom"

import { AppShell } from "@/app/shell"
import i18n from "@/lib/i18n"
import { ThemeProvider } from "@/lib/theme"

function renderShell() {
  // El shell monta `GlobalSearch`, que consulta con TanStack Query: igual que
  // en `main.tsx`, necesita un cliente en el árbol.
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } })

  return render(
    <QueryClientProvider client={queryClient}>
      <ThemeProvider>
        <MemoryRouter initialEntries={["/"]}>
          <AppShell />
        </MemoryRouter>
      </ThemeProvider>
    </QueryClientProvider>
  )
}

/** Sidebar entries in `src/app/navigation.ts`, in render order. */
const NAV_LABELS = [
  "Dashboard",
  "Next actions",
  "Companies",
  "Contacts",
  "Pipeline",
  "Offers",
  "Activities",
] as const

describe("AppShell", () => {
  // El colapso se recuerda en localStorage: sin limpiar, un test condiciona al
  // siguiente (y al primero, si otro fichero dejó la clave puesta).
  beforeEach(() => {
    window.localStorage.clear()
  })

  it("renders the primary navigation without errors", () => {
    const { container } = renderShell()

    const nav = screen.getByRole("navigation", { name: "Main navigation" })
    expect(nav).toBeTruthy()

    for (const label of NAV_LABELS) {
      expect(
        screen.getByRole("link", { name: label }),
        `falta el enlace de navegación «${label}»`
      ).toBeTruthy()
    }

    // Settings lives outside <nav>, in the sidebar footer.
    expect(screen.getByRole("link", { name: "Settings" })).toBeTruthy()

    // Six primary items inside <nav>, seven in total with Settings.
    expect(nav.querySelectorAll("a")).toHaveLength(NAV_LABELS.length)
    expect(container.querySelectorAll("aside a")).toHaveLength(NAV_LABELS.length + 1)

    // Accessibility scaffolding of the shell, not just the menu.
    expect(screen.getByRole("link", { name: "Skip to content" }).getAttribute("href")).toBe(
      "#main"
    )
    expect(container.querySelector("main")?.id).toBe("main")
    expect(
      screen.getByRole("button", { name: "Open menu" }),
      "el disparador del menú móvil debe existir para pantallas estrechas"
    ).toBeTruthy()
  })

  it("changes the visible copy when the language changes", async () => {
    renderShell()

    expect(screen.getByRole("link", { name: "Companies" })).toBeTruthy()
    expect(screen.queryByRole("link", { name: "Empresas" })).toBeNull()

    await act(async () => {
      await i18n.changeLanguage("es")
    })

    expect(screen.getByRole("link", { name: "Empresas" })).toBeTruthy()
    expect(screen.getByRole("link", { name: "Próximas" })).toBeTruthy()
    expect(screen.queryByRole("link", { name: "Companies" })).toBeNull()
    expect(
      screen.getByRole("navigation", { name: "Navegación principal" })
    ).toBeTruthy()
    // i18n also drives <html lang>, through the `languageChanged` listener.
    expect(document.documentElement.lang).toBe("es")

    await act(async () => {
      await i18n.changeLanguage("en")
    })

    expect(screen.getByRole("link", { name: "Companies" })).toBeTruthy()
    expect(document.documentElement.lang).toBe("en")
  })

  /**
   * El menú colapsado es una preferencia de UI: los enlaces se quedan en iconos
   * pero **conservan su nombre accesible** (`sr-only`), así que ni el teclado ni
   * un lector de pantalla dependen del tooltip.
   */
  it("collapses to icons, keeping the accessible names", async () => {
    const { container } = renderShell()
    const user = userEvent.setup()

    const aside = container.querySelector("aside")
    expect(aside?.getAttribute("data-collapsed")).toBe("false")

    await user.click(screen.getByRole("button", { name: "Collapse menu" }))

    expect(aside?.getAttribute("data-collapsed")).toBe("true")
    expect(aside?.className).toContain("w-16")
    expect(aside?.className).not.toContain("w-60")

    // Los nombres siguen accesibles aunque el texto esté oculto visualmente.
    for (const label of NAV_LABELS) {
      expect(screen.getByRole("link", { name: label })).toBeTruthy()
    }
    expect(screen.getByRole("link", { name: "Settings" })).toBeTruthy()

    // El botón pasa a ofrecer la acción contraria y anuncia el estado.
    const expand = screen.getByRole("button", { name: "Expand menu" })
    expect(expand.getAttribute("aria-expanded")).toBe("false")

    await user.click(expand)
    expect(aside?.getAttribute("data-collapsed")).toBe("false")
  })

  it("remembers the collapsed preference across renders", async () => {
    window.localStorage.clear()
    const user = userEvent.setup()

    const first = renderShell()
    await user.click(screen.getByRole("button", { name: "Collapse menu" }))
    expect(window.localStorage.getItem("crm:sidebar:collapsed")).toBe("1")
    first.unmount()

    // Un montaje nuevo (recarga) arranca ya colapsado.
    const { container } = renderShell()
    expect(container.querySelector("aside")?.getAttribute("data-collapsed")).toBe("true")
    expect(screen.getByRole("button", { name: "Expand menu" })).toBeTruthy()
  })

  afterEach(() => {
    window.localStorage.clear()
  })
})
