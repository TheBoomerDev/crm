import { addDays, endOfWeek, startOfWeek } from "date-fns"
import * as React from "react"
import { useTranslation } from "react-i18next"

import { Skeleton } from "@/components/ui/skeleton"
import { EventLine } from "@/features/calendar/event-line"
import {
  buildMonthWeeks,
  formatDayLabel,
  formatMonthYear,
  formatWeekdayLabels,
  groupEventsByLocalDay,
  isDateInMonth,
  localDayKey,
  monthKey,
  monthStart,
  parseDayKey,
  weekStartsOnFor,
} from "@/features/calendar/dates"
import type { CalendarEvent, CalendarMonth } from "@/features/calendar/types"
import { cn } from "@/lib/utils"

/**
 * Rejilla del mes (UI_UX §4, F4-05).
 *
 * La rejilla se construye con semanas completas: los días del mes anterior y
 * del siguiente se pintan atenuados para que las columnas no se descoloquen.
 * Los eventos llegan agrupados por día **UTC** desde el backend, pero aquí se
 * recolocan por el día **local** de su `at`: la clave de `days` solo es el
 * sobre de transporte. Un evento de las 23:30 UTC del 26 aparece en el 27 si
 * el navegador está en Madrid, y esa celda es la que entiende el usuario.
 */

const MAX_VISIBLE_EVENTS = 2

export type MonthGridProps = {
  month: CalendarMonth
  /** `days` del endpoint, tal cual: `YYYY-MM-DD` UTC → eventos. */
  days: Record<string, CalendarEvent[]>
  language: string
  today: Date
  /** `yyyy-MM-dd` local del día seleccionado, o `null`. */
  selectedDay: string | null
  onSelectDay: (date: Date) => void
  /**
   * Se llama cuando la navegación por teclado sale de la rejilla (por ejemplo
   * ↓ en la última semana). El panel decide si cambia de mes en la URL.
   */
  onMonthStep?: (date: Date) => void
}

function WeekdayHeader({ labels }: { labels: string[] }) {
  return (
    <div role="row" className="grid grid-cols-7 border-b bg-muted/40">
      {labels.map((label, index) => (
        <div
          role="columnheader"
          key={`${label}-${index}`}
          className="px-2 py-2 text-center text-[11px] font-medium tracking-wide text-muted-foreground uppercase"
        >
          {label}
        </div>
      ))}
    </div>
  )
}

export function MonthGrid({
  month,
  days,
  language,
  today,
  selectedDay,
  onSelectDay,
  onMonthStep,
}: MonthGridProps) {
  const { t } = useTranslation()
  const weekStartsOn = weekStartsOnFor(language)

  const weeks = React.useMemo(
    () => buildMonthWeeks(month, weekStartsOn),
    // El mes se compara por valor: el objeto llega nuevo en cada render.
    [month.year, month.month, weekStartsOn] // eslint-disable-line react-hooks/exhaustive-deps
  )

  const labels = React.useMemo(
    () => formatWeekdayLabels(language, weekStartsOn),
    [language, weekStartsOn]
  )

  const byDay = React.useMemo(() => groupEventsByLocalDay(days), [days])

  const todayKey = localDayKey(today)
  const visibleKeys = React.useMemo(
    () => new Set(weeks.flat().map((date) => localDayKey(date))),
    [weeks]
  )

  const defaultFocusKey = React.useMemo(() => {
    if (visibleKeys.has(todayKey)) return todayKey
    const firstOfMonth = localDayKey(monthStart(month))
    if (visibleKeys.has(firstOfMonth)) return firstOfMonth
    return localDayKey(weeks[0][0])
  }, [visibleKeys, todayKey, month.year, month.month, weeks]) // eslint-disable-line react-hooks/exhaustive-deps

  const [focusKey, setFocusKey] = React.useState<string | null>(null)
  const gridRef = React.useRef<HTMLDivElement>(null)
  const previousMonth = React.useRef(monthKey(month))

  const rovingKey = focusKey && visibleKeys.has(focusKey) ? focusKey : defaultFocusKey

  // Al cruzar de mes con las flechas (o con `t`), el botón que tenía el foco
  // desaparece del DOM. Se devuelve el foco al día equivalente ya renderizado.
  React.useEffect(() => {
    if (previousMonth.current === monthKey(month)) return
    previousMonth.current = monthKey(month)
    if (!focusKey) return
    const node = gridRef.current?.querySelector<HTMLButtonElement>(
      `[data-date="${focusKey}"]`
    )
    node?.focus()
  }, [month.year, month.month, focusKey]) // eslint-disable-line react-hooks/exhaustive-deps

  const moveFocus = (date: Date) => {
    const key = localDayKey(date)
    setFocusKey(key)
    const node = gridRef.current?.querySelector<HTMLButtonElement>(`[data-date="${key}"]`)
    if (node) {
      node.focus()
      return
    }
    onMonthStep?.(date)
  }

  const handleKeyDown = (event: React.KeyboardEvent<HTMLButtonElement>) => {
    const raw = event.currentTarget.dataset.date
    const current = raw ? parseDayKey(raw) : null
    if (!current) return

    let target: Date | null = null
    switch (event.key) {
      case "ArrowLeft":
        target = addDays(current, -1)
        break
      case "ArrowRight":
        target = addDays(current, 1)
        break
      case "ArrowUp":
        target = addDays(current, -7)
        break
      case "ArrowDown":
        target = addDays(current, 7)
        break
      case "Home":
        target = startOfWeek(current, { weekStartsOn })
        break
      case "End":
        target = endOfWeek(current, { weekStartsOn })
        break
      case "t":
      case "T":
        target = new Date()
        break
      default:
        return
    }

    event.preventDefault()
    moveFocus(target)
  }

  return (
    <div
      ref={gridRef}
      role="grid"
      aria-label={t("calendar:grid.label", {
        month: formatMonthYear(month, language),
      })}
      data-testid="month-grid"
    >
      <WeekdayHeader labels={labels} />

      {weeks.map((week) => (
        <div role="row" key={localDayKey(week[0])} className="grid grid-cols-7">
          {week.map((date) => {
            const key = localDayKey(date)
            const inMonth = isDateInMonth(date, month)
            const isToday = key === todayKey
            const isSelected = selectedDay === key
            const events = byDay.get(key) ?? []
            const visible = events.slice(0, MAX_VISIBLE_EVENTS)
            const hidden = events.length - visible.length
            const dayLabel = formatDayLabel(date, language)

            return (
              <div
                key={key}
                role="gridcell"
                aria-selected={isSelected}
                className={cn(
                  "min-w-0 border-r border-b last:border-r-0",
                  !inMonth && "bg-muted/20",
                  isSelected && "bg-primary/5 ring-1 ring-primary/40 ring-inset"
                )}
              >
                {/*
                  La celda ya **no** es un `<button>` que envuelve los eventos:
                  cada evento es un enlace al detalle (`?activity=`) y un
                  control dentro de otro control es HTML inválido y deja el
                  teclado sin salida. Abre el panel del día el botón del número
                  (con la navegación por flechas) y el «+N», que es donde el
                  usuario pincha para ver el resto.
                */}
                <div className="flex h-full min-h-26 flex-col">
                  <button
                    type="button"
                    data-date={key}
                    data-selected={isSelected ? "true" : undefined}
                    tabIndex={key === rovingKey ? 0 : -1}
                    aria-current={isToday ? "date" : undefined}
                    onClick={() => onSelectDay(date)}
                    onFocus={() => setFocusKey(key)}
                    onKeyDown={handleKeyDown}
                    className="flex w-full items-center justify-start rounded-sm p-1.5 pb-1 text-left outline-none transition-colors hover:bg-muted/40 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
                  >
                    {/*
                      El nombre accesible del botón sale de su contenido; este
                      prefijo añade la fecha completa y el número de eventos sin
                      ocultar los títulos, que es lo que un `aria-label` haría.
                    */}
                    <span className="sr-only">
                      {events.length === 0
                        ? t("calendar:grid.cellEmpty", { date: dayLabel })
                        : t("calendar:grid.cell", { date: dayLabel, count: events.length })}
                    </span>
                    <span
                      className={cn(
                        "inline-flex size-6 items-center justify-center rounded-full text-xs font-medium tabular-nums",
                        isToday
                          ? "bg-primary text-primary-foreground"
                          : isSelected
                            ? "bg-primary/10 text-primary"
                            : inMonth
                              ? "text-foreground"
                              : "text-muted-foreground/70"
                      )}
                    >
                      {date.getDate()}
                    </span>
                  </button>

                  <ul className="flex-1 space-y-0.5 px-1 pb-1">
                    {visible.map(({ event, at }) => (
                      <EventLine
                        key={event.id}
                        event={event}
                        at={at}
                        language={language}
                        now={today}
                        dense
                      />
                    ))}
                  </ul>

                  {hidden > 0 ? (
                    <button
                      type="button"
                      onClick={() => onSelectDay(date)}
                      className="w-full rounded-sm px-1 pt-0.5 pb-1 text-left text-[11px] font-medium text-muted-foreground outline-none hover:bg-muted/40 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
                    >
                      +{hidden}
                      <span className="sr-only">
                        {" "}
                        {t("calendar:grid.hidden", { count: hidden })}
                      </span>
                    </button>
                  ) : null}
                </div>
              </div>
            )
          })}
        </div>
      ))}
    </div>
  )
}

/**
 * Skeleton con la misma estructura que la rejilla: mismas semanas, misma
 * altura por celda y misma cabecera. Evita el salto de layout al llegar los
 * datos (UI_UX §12).
 */
export function MonthGridSkeleton({
  month,
  language,
}: {
  month: CalendarMonth
  language: string
}) {
  const { t } = useTranslation()
  const weekStartsOn = weekStartsOnFor(language)
  const weeks = React.useMemo(
    () => buildMonthWeeks(month, weekStartsOn),
    [month.year, month.month, weekStartsOn] // eslint-disable-line react-hooks/exhaustive-deps
  )
  const labels = React.useMemo(
    () => formatWeekdayLabels(language, weekStartsOn),
    [language, weekStartsOn]
  )

  return (
    <div
      role="status"
      aria-busy="true"
      aria-label={t("calendar:grid.loading")}
      data-testid="month-grid-skeleton"
    >
      <WeekdayHeader labels={labels} />
      {weeks.map((week) => (
        <div key={localDayKey(week[0])} className="grid grid-cols-7">
          {week.map((date) => (
            <div
              key={localDayKey(date)}
              className="min-h-26 space-y-1 border-r border-b p-1.5 last:border-r-0"
            >
              <Skeleton className="size-6 rounded-full" />
              <Skeleton className="h-3 w-full" />
              <Skeleton className="h-3 w-3/4" />
            </div>
          ))}
        </div>
      ))}
    </div>
  )
}
