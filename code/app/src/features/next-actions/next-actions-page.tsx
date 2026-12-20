import * as React from "react"
import { useTranslation } from "react-i18next"
import { useSearchParams } from "react-router-dom"

import { PageHeader } from "@/components/page-header"
import { Skeleton } from "@/components/ui/skeleton"
import { ActivityDetailDialog } from "@/features/dashboard/activity-detail-dialog"
import {
  NEXT_ACTIONS_MAX_LIMIT,
} from "@/features/next-actions/api"
import { countBuckets } from "@/features/next-actions/grouping"
import { NextActionsList } from "@/features/next-actions/next-actions-list"
import { useNextActions } from "@/features/next-actions/use-next-actions"
import { cn } from "@/lib/utils"

/**
 * `/next` — próximas acciones (UI_UX §3 y §4, F4-07).
 *
 * Aquí no hay recorte de cinco filas por sección: la página entera está para
 * recorrer la lista, así que la ventana se pide al máximo del endpoint (200).
 * Los contadores de cabecera salen de esa misma lista, no de un request extra:
 * comparten la clave de caché con el listado, así que se pinta una sola
 * petición para los dos.
 *
 * El horizonte (7, 30, 90 días) vive en la URL (`?horizon=30`): recargar
 * conserva la ventana y el enlace se puede compartir. Sin parámetro se escribe
 * el de por defecto sin apilar una entrada en el historial.
 */

const HORIZONS = [7, 30, 90] as const
/** 30 días: el mismo default que el endpoint (`horizon_days=30`). */
const DEFAULT_HORIZON = 30
const HORIZON_PARAM = "horizon"
/** Un horizonte es un número de **días**: ni 0 ni un año enloquecido. */
const MIN_HORIZON = 1
const MAX_HORIZON = 365

/** La lista completa no se recorta por sección. */
const PAGE_LIMIT = NEXT_ACTIONS_MAX_LIMIT

const SELECT_CLASS =
  "h-9 rounded-md border border-input bg-transparent px-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"

/**
 * `?horizon=` son **días** (7, 30 o cualquier otro entero razonable) y viaja al
 * endpoint como `horizon_days`. Se acepta cualquier valor del rango y no solo
 * los tres presets: antes un `?horizon=14` se caía al default y la URL acababa
 * mintiendo sobre lo que se estaba viendo.
 */
function parseHorizon(raw: string | null): number | null {
  if (raw === null || raw.trim() === "") return null
  const value = Number(raw)
  if (!Number.isInteger(value) || value < MIN_HORIZON || value > MAX_HORIZON) return null
  return value
}

type CounterProps = {
  label: string
  value: number | undefined
  testId: string
  tone?: string
}

function Counter({ label, value, testId, tone }: CounterProps) {
  return (
    <div className="flex items-baseline gap-1.5">
      <dt className="text-muted-foreground">{label}</dt>
      <dd data-testid={testId} className={cn("font-medium tabular-nums", tone)}>
        {value === undefined ? (
          <Skeleton className="inline-block h-3 w-6 align-middle" />
        ) : (
          value
        )}
      </dd>
    </div>
  )
}

export default function NextActionsPage() {
  const { t } = useTranslation()
  const [searchParams, setSearchParams] = useSearchParams()

  const requested = parseHorizon(searchParams.get(HORIZON_PARAM))
  const horizonDays: number = requested ?? DEFAULT_HORIZON

  React.useEffect(() => {
    if (requested) return
    setSearchParams(
      (current) => {
        const next = new URLSearchParams(current)
        next.set(HORIZON_PARAM, String(DEFAULT_HORIZON))
        return next
      },
      { replace: true }
    )
  }, [requested, setSearchParams])

  const changeHorizon = React.useCallback(
    (value: number) => {
      setSearchParams((current) => {
        const next = new URLSearchParams(current)
        next.set(HORIZON_PARAM, String(value))
        return next
      })
    },
    [setSearchParams]
  )

  // Los presets siempre, más el valor que traiga la URL si no es uno de ellos:
  // el `<select>` tiene que poder representar lo que se está viendo.
  const horizonOptions = HORIZONS.includes(horizonDays as (typeof HORIZONS)[number])
    ? [...HORIZONS]
    : [...HORIZONS, horizonDays].sort((left, right) => left - right)

  const query = useNextActions({ horizonDays, limit: PAGE_LIMIT })
  const counts = React.useMemo(
    () => (query.data ? countBuckets(query.data) : undefined),
    [query.data]
  )

  return (
    <div className="space-y-6">
      <PageHeader
        title={t("next-actions:title")}
        description={t("next-actions:description")}
        actions={
          <div className="flex items-center gap-1.5">
            <label
              className="text-xs text-muted-foreground"
              htmlFor="next-actions-horizon"
            >
              {t("next-actions:horizon.label")}
            </label>
            <select
              id="next-actions-horizon"
              value={horizonDays}
              onChange={(event) => changeHorizon(Number(event.target.value))}
              className={cn(SELECT_CLASS, "w-auto")}
            >
              {horizonOptions.map((value) => (
                <option key={value} value={value}>
                  {t("next-actions:horizon.days", { count: value })}
                </option>
              ))}
            </select>
          </div>
        }
      />

      <dl
        role="group"
        aria-label={t("next-actions:counters.label")}
        className="flex flex-wrap items-center gap-x-5 gap-y-1 rounded-lg border bg-muted/20 px-3 py-2 text-xs"
      >
        <Counter
          label={t("next-actions:counters.overdue")}
          value={counts?.overdue}
          testId="next-actions-counter-overdue"
          tone={counts && counts.overdue > 0 ? "text-destructive" : undefined}
        />
        <Counter
          label={t("next-actions:counters.today")}
          value={counts?.today}
          testId="next-actions-counter-today"
        />
        <Counter
          label={t("next-actions:counters.thisWeek")}
          value={counts?.this_week}
          testId="next-actions-counter-this-week"
        />
      </dl>

      <NextActionsList
        horizonDays={horizonDays}
        limit={PAGE_LIMIT}
        perGroupLimit={Number.POSITIVE_INFINITY}
      />

      {/* El detalle vive en `?activity=<id>`: esta página lo monta una vez. */}
      <ActivityDetailDialog />
    </div>
  )
}
