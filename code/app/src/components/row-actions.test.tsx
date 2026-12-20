import { render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { ArchiveIcon, CheckCircleIcon } from "lucide-react"
import { describe, expect, it, vi } from "vitest"

import { RowActions, type RowAction } from "@/components/row-actions"

/**
 * El menú de acciones de una fila: se abre con el icono, ejecuta la opción
 * elegida y deja ver que hay una petición en curso. La pantalla que lo usa no
 * se prueba aquí (cada feature tiene su test de cableado); lo que se fija es el
 * contrato del componente compartido.
 */
function actions(overrides: Partial<RowAction> = {}): RowAction[] {
  return [
    { id: "active", label: "Marcar activo", icon: CheckCircleIcon, onSelect: vi.fn(), ...overrides },
    {
      id: "archive",
      label: "Archivar",
      icon: ArchiveIcon,
      destructive: true,
      onSelect: vi.fn(),
    },
  ]
}

describe("RowActions", () => {
  it("abre el menú y ejecuta la acción elegida", async () => {
    const user = userEvent.setup()
    const list = actions()
    render(<RowActions label="Acciones de la fila" actions={list} />)

    await user.click(screen.getByRole("button", { name: "Acciones de la fila" }))
    await user.click(await screen.findByRole("menuitem", { name: "Marcar activo" }))

    expect(list[0].onSelect).toHaveBeenCalledTimes(1)
    expect(list[1].onSelect).not.toHaveBeenCalled()
  })

  it("no ofrece la acción marcada como oculta y desaparece si no queda ninguna", () => {
    const { container, rerender } = render(
      <RowActions label="Acciones" actions={actions({ hidden: true }).slice(0, 1)} />
    )
    expect(container).toBeEmptyDOMElement()

    rerender(<RowActions label="Acciones" actions={[]} />)
    expect(container).toBeEmptyDOMElement()
  })

  it("se declara ocupado mientras la acción corre", () => {
    render(<RowActions label="Acciones" actions={actions({ pending: true }).slice(0, 1)} />)

    const trigger = screen.getByRole("button", { name: "Acciones" })
    expect(trigger).toHaveAttribute("aria-busy", "true")
  })
})
