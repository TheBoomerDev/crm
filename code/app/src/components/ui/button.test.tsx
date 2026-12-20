import { render, screen } from "@testing-library/react"
import { describe, expect, it } from "vitest"

import { Button } from "@/components/ui/button"

/**
 * El botón es el único sitio donde un spinner va DENTRO del control (los
 * listados usan esqueleto). Lo que fija este test es que el estado de carga no
 * cambia el nombre accesible ni borra el texto: la acción sigue siendo la misma,
 * sólo que ocupada (docs/UI_UX §12).
 */
describe("Button", () => {
  it("se anuncia ocupado sin perder su nombre accesible", () => {
    render(<Button loading>Guardar</Button>)

    const button = screen.getByRole("button", { name: "Guardar" })
    expect(button).toHaveAttribute("aria-busy", "true")
    expect(button).toHaveClass("pointer-events-none")
    // El spinner es decorativo: un único icono oculto a lectores.
    expect(button.querySelector("svg")).toHaveAttribute("aria-hidden", "true")
  })

  it("sin carga no anuncia aria-busy", () => {
    render(<Button>Guardar</Button>)
    expect(screen.getByRole("button", { name: "Guardar" })).not.toHaveAttribute("aria-busy")
  })

  it("con asChild no inyecta hijos extra en el nodo del enlace", () => {
    render(
      <Button asChild loading>
        <a href="/contacts">Contactos</a>
      </Button>
    )

    const link = screen.getByRole("link", { name: "Contactos" })
    expect(link).toHaveAttribute("aria-busy", "true")
    expect(link.querySelector("svg")).toBeNull()
  })
})
