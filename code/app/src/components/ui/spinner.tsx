import { Loader2Icon } from "lucide-react"

import { cn } from "@/lib/utils"

/**
 * Indicador de petición en curso. Del tamaño de un icono para que quepa en el
 * hueco exacto del icono que sustituye: la fila no salta al empezar la petición.
 * Siempre decorativo (`aria-hidden`); el estado se anuncia en el `aria-busy` o
 * el `aria-label` del control que lo contiene.
 */
export function Spinner({ className }: { className?: string }) {
  return <Loader2Icon className={cn("size-4 animate-spin", className)} aria-hidden="true" />
}
