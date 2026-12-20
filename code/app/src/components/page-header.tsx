import { RefreshCwIcon } from "lucide-react"
import type { ReactNode } from "react"

import { Button } from "@/components/ui/button"
import { cn } from "@/lib/utils"

type PageHeaderProps = {
  title: string
  description?: string
  actions?: ReactNode
  /** Refresco manual del listado; si no llega, no se pinta el botón. */
  onRefresh?: () => void
  /** `true` mientras hay una petición en vuelo: el icono pasa a spinner. */
  isRefreshing?: boolean
  /** Nombre accesible del botón de refresco, ya traducido. */
  refreshLabel?: string
}

export function PageHeader({
  title,
  description,
  actions,
  onRefresh,
  isRefreshing = false,
  refreshLabel,
}: PageHeaderProps) {
  return (
    <header className="flex flex-wrap items-start justify-between gap-3">
      <div className="space-y-1">
        <h1 className="text-xl font-semibold tracking-tight">{title}</h1>
        {description ? (
          <p className="max-w-2xl text-sm text-muted-foreground">{description}</p>
        ) : null}
      </div>
      {actions || onRefresh ? (
        <div className="flex items-center gap-2">
          {onRefresh ? (
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="size-8 text-muted-foreground hover:text-foreground"
              onClick={onRefresh}
              disabled={isRefreshing}
              aria-label={refreshLabel}
              title={refreshLabel}
              aria-busy={isRefreshing || undefined}
            >
              <RefreshCwIcon
                className={cn("size-4", isRefreshing && "animate-spin")}
                aria-hidden="true"
              />
              <span className="sr-only">{refreshLabel}</span>
            </Button>
          ) : null}
          {actions}
        </div>
      ) : null}
    </header>
  )
}
