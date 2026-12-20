import { CheckIcon, CopyIcon } from "lucide-react"
import * as React from "react"

import { Button } from "@/components/ui/button"

/**
 * Copia al portapapeles con un fallback para navegadores sin `navigator.clipboard`
 * (o sin contexto seguro): el valor está a la vista, pero un botón que a veces
 * no hace nada es peor que no tenerlo.
 */
async function writeToClipboard(value: string) {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(value)
      return true
    }
  } catch {
    // Sigue con el fallback.
  }

  try {
    const area = document.createElement("textarea")
    area.value = value
    area.setAttribute("readonly", "")
    area.style.position = "fixed"
    area.style.opacity = "0"
    document.body.appendChild(area)
    area.select()
    const copied = typeof document.execCommand === "function" && document.execCommand("copy")
    document.body.removeChild(area)
    return copied
  } catch {
    return false
  }
}

type CopyButtonProps = {
  value: string
  label: string
  copiedLabel: string
  /** Se anuncia por lector de pantalla cuando el portapapeles no responde. */
  failedLabel: string
}

/** Botón de copiar con confirmación visible y anuncio para lectores de pantalla. */
export function CopyButton({ value, label, copiedLabel, failedLabel }: CopyButtonProps) {
  const [state, setState] = React.useState<"idle" | "copied" | "failed">("idle")
  const timer = React.useRef<ReturnType<typeof setTimeout> | null>(null)

  React.useEffect(
    () => () => {
      if (timer.current) clearTimeout(timer.current)
    },
    []
  )

  const onClick = async () => {
    const ok = await writeToClipboard(value)
    setState(ok ? "copied" : "failed")
    if (timer.current) clearTimeout(timer.current)
    timer.current = setTimeout(() => setState("idle"), 2000)
  }

  return (
    <div className="flex items-center gap-2">
      <Button type="button" size="sm" variant="outline" onClick={() => void onClick()}>
        {state === "copied" ? (
          <CheckIcon className="size-4" aria-hidden="true" />
        ) : (
          <CopyIcon className="size-4" aria-hidden="true" />
        )}
        {state === "copied" ? copiedLabel : label}
      </Button>
      <span role="status" aria-live="polite" className="text-xs text-muted-foreground">
        {state === "failed" ? failedLabel : ""}
      </span>
    </div>
  )
}
