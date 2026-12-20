import type { LucideIcon } from "lucide-react"
import { MoreHorizontalIcon } from "lucide-react"

import { Button } from "@/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { Spinner } from "@/components/ui/spinner"
import { cn } from "@/lib/utils"

export type RowAction = {
  id: string
  /** Texto del menú; ya traducido por la pantalla. */
  label: string
  icon: LucideIcon
  /** Se ejecuta al elegir la opción. Puede ser async: el spinner del icono sigue. */
  onSelect: () => void | Promise<unknown>
  /** Rojo: archivar, vetar, cerrar. */
  destructive?: boolean
  disabled?: boolean
  /** Petición en curso para ESTA acción: icono → spinner y opción bloqueada. */
  pending?: boolean
  /** No se pinta (p. ej. restaurar sólo si está archivado). */
  hidden?: boolean
}

/**
 * Acciones de una fila del listado: un solo icono (`⋯`) con menú, sin diálogo.
 *
 * Reglas del producto que aplica:
 * - **Icono, no texto**: el disparador no gasta ancho de columna; el nombre de
 *   cada acción vive en el menú y en el `title` del disparador.
 * - **Carga visible**: mientras una acción corre, el disparador pasa a spinner y
 *   esa opción queda deshabilitada; el resto del menú sigue legible.
 * - **Clic propio**: el disparador no propaga el clic a la fila, que abre la
 *   ficha.
 *
 * El tooltip del disparador es el `title` nativo a propósito: Radix no permite
 * anidar dos `asChild` sobre el mismo nodo y un `Tooltip` alrededor del
 * `DropdownMenuTrigger` rompe el foco del menú.
 */
export function RowActions({
  label,
  actions,
  className,
}: {
  /** Nombre accesible del disparador, p. ej. «Acciones de la fila». */
  label: string
  actions: RowAction[]
  className?: string
}) {
  const visible = actions.filter((action) => !action.hidden)
  if (visible.length === 0) return null

  const busy = visible.some((action) => action.pending)

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          size="icon"
          className={cn("size-8 text-muted-foreground hover:text-foreground", className)}
          aria-label={label}
          title={label}
          aria-busy={busy || undefined}
          onClick={(event) => event.stopPropagation()}
          onKeyDown={(event) => event.stopPropagation()}
        >
          {busy ? <Spinner className="size-4" /> : <MoreHorizontalIcon className="size-4" aria-hidden="true" />}
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-56" onClick={(event) => event.stopPropagation()}>
        {visible.map((action) => (
          <DropdownMenuItem
            key={action.id}
            disabled={action.disabled || action.pending}
            className={cn("gap-2", action.destructive && "text-destructive focus:text-destructive")}
            onSelect={(event) => {
              event.preventDefault()
              void action.onSelect()
            }}
          >
            {action.pending ? (
              <Spinner className="size-4" />
            ) : (
              <action.icon className="size-4" aria-hidden="true" />
            )}
            <span>{action.label}</span>
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  )
}
