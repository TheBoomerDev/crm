import {
  AlertTriangleIcon,
  CalendarDaysIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  PlusIcon,
} from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"
import { useSearchParams } from "react-router-dom"

import { EmptyState } from "@/components/empty-state"
import { Button } from "@/components/ui/button"
import { Skeleton } from "@/components/ui/skeleton"
import { ActivityDialog } from "@/features/activities/activity-dialog"
import {
  currentMonth,
  formatMonthName,
  groupEventsByLocalDay,
  isDateInMonth,
  isSameMonth,
  localDayKey,
  monthKey,
  monthOf,
  parseDayKey,
  parseMonthKey,
  shiftMonth,
  type CalendarEventWithTime,
} from "@/features/calendar/dates"
import { DayPanel } from "@/features/calendar/day-panel"
import { MonthAgenda } from "@/features/calendar/month-agenda"
import { MonthGrid, MonthGridSkeleton } from "@/features/calendar/month-grid"
import type { CalendarEvent, CalendarMonth } from "@/features/calendar/types"
import { useCalendar } from "@/features/calendar/use-calendar"
import { useActivityParam } from "@/features/dashboard/activity-param"
import { cn } from "@/lib/utils"

/**
 * Pantalla del calendario (UI_UX §4, F4-05) con el panel del día (F4-06).
 *
 * El mes visible vive en la URL (`?month=YYYY-MM`): recargar conserva el mes y
 * el enlace se puede compartir. Sin parámetro se usa el mes actual **local**;
 * el efecto de abajo canonicaliza la URL para que nunca falte.
 *
 * Zona horaria: la petición pide un mes al servidor, que agrupa por día UTC;
 * la rejilla y la agenda recolocan cada evento por el día local de su `at`
 * (ver `month-grid.tsx`). Los contadores no se recalculan aquí: son los del
 * endpoint, que además usa una granularidad distinta (`done_this_month` puede
 * contar trabajo completado en el rango que no cae en ningún día visible).
 *
 * El día seleccionado solo vive en el estado del componente: `?month=` es
 * compartible, un día concreto no aporta nada al enlace y ensuciaría el
 * historial del navegador a cada click.
 *
 * El **detalle** de una acción sí va a la URL (`?activity=<id>`, ver
 * `features/dashboard/activity-param.ts`): cada evento de la rejilla y de la
 * agenda es un enlace, y el panel del día también navega al detalle. El
 * diálogo de edición lo monta la página de la ruta, no esta vista, para que
 * haya uno solo por pantalla.
 */

const MONTH_PARAM = "month"

/** Sin datos todavía: constante estable para no invalidar los memos. */
const NO_DAYS: Record<string, CalendarEvent[]> = {}
const NO_EVENTS: CalendarEventWithTime[] = []

/** Select nativo: el sistema de diseño no trae `ui/select.tsx` todavía. */
const SELECT_CLASS =
  "h-9 rounded-md border border-input bg-transparent px-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"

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

export type CalendarViewProps = {
  /**
   * Obsoleto desde F4-06 y **se ignora a propósito**: la vista abre su propio
   * `ActivityDialog`, así que ya no necesita que el llamador le preste un
   * callback. Se mantiene en el tipo (opcional) porque el dashboard todavía
   * pasa ahí su aviso provisional y un botón que solo avisa «llega con la
   * conexión» no puede seguir existiendo cuando el alta funciona de verdad.
   */
  onCreateAction?: () => void
}

export function CalendarView({ onCreateAction: _onCreateAction }: CalendarViewProps) {
  const { t, i18n } = useTranslation()
  const [searchParams, setSearchParams] = useSearchParams()
  const { activityId, openActivity, closeActivity } = useActivityParam()
  const [selectedDay, setSelectedDay] = React.useState<string | null>(null)
  const [dialogOpen, setDialogOpen] = React.useState(false)
  const [dialogDay, setDialogDay] = React.useState<string | null>(null)
  const monthSelectId = React.useId()
  const yearSelectId = React.useId()

  const today = new Date()
  const todayKey = localDayKey(today)
  const language = i18n.resolvedLanguage ?? i18n.language ?? "en"

  const requested = parseMonthKey(searchParams.get(MONTH_PARAM))
  const month: CalendarMonth = requested ?? currentMonth(today)
  const key = monthKey(month)

  // La URL es la fuente de verdad: si llega sin `month` (o con basura) se
  // escribe el mes actual sin apilar una entrada en el historial.
  React.useEffect(() => {
    if (requested) return
    setSearchParams(
      (current) => {
        const next = new URLSearchParams(current)
        next.set(MONTH_PARAM, key)
        return next
      },
      { replace: true }
    )
  }, [requested, key, setSearchParams])

  const writeMonth = React.useCallback(
    (next: CalendarMonth, replace = false) => {
      setSearchParams(
        (current) => {
          const params = new URLSearchParams(current)
          params.set(MONTH_PARAM, monthKey(next))
          return params
        },
        { replace }
      )
    },
    [setSearchParams]
  )

  const goToMonth = React.useCallback(
    (next: CalendarMonth) => {
      setSelectedDay(null)
      writeMonth(next)
    },
    [writeMonth]
  )

  const stepMonth = React.useCallback(
    (delta: number) => {
      goToMonth(shiftMonth(month, delta))
    },
    [goToMonth, month.year, month.month] // eslint-disable-line react-hooks/exhaustive-deps
  )

  const goToToday = React.useCallback(() => {
    const now = new Date()
    setSelectedDay(localDayKey(now))
    writeMonth(currentMonth(now))
  }, [writeMonth])

  // Seleccionar un día de los meses vecinos cambia de mes sin perder el día
  // elegido: el panel derecho siempre habla del día que se ve.
  const handleSelectDay = React.useCallback(
    (date: Date) => {
      setSelectedDay(localDayKey(date))
      if (!isDateInMonth(date, month)) writeMonth(monthOf(date))
    },
    [month.year, month.month, writeMonth] // eslint-disable-line react-hooks/exhaustive-deps
  )

  const handleMonthStep = React.useCallback(
    (date: Date) => writeMonth(monthOf(date)),
    [writeMonth]
  )

  const calendar = useCalendar(key)
  const days = calendar.data?.days ?? NO_DAYS
  const counters = calendar.data?.counters
  const isEmptyMonth = Object.values(days).every((events) => events.length === 0)

  const byDay = React.useMemo(() => groupEventsByLocalDay(days), [days])
  const selectedDate = selectedDay ? parseDayKey(selectedDay) : null
  const selectedEvents = selectedDay ? (byDay.get(selectedDay) ?? NO_EVENTS) : NO_EVENTS

  const openCreate = React.useCallback(
    (day: string) => {
      // Crear limpia `?activity=`: si el detalle de otra acción estuviera
      // abierto en la URL, el diálogo de alta se convertiría en edición.
      if (activityId !== null) closeActivity()
      setDialogDay(day)
      setDialogOpen(true)
    },
    [activityId, closeActivity]
  )

  const openCreateForSelection = React.useCallback(() => {
    openCreate(selectedDay ?? todayKey)
  }, [openCreate, selectedDay, todayKey])

  /**
   * Editar es **navegar**: el detalle vive en `?activity=<id>` sobre la ruta
   * actual, así que el enlace se comparte y se abre en otra pestaña. El
   * diálogo lo monta la página dueña de la ruta (el dashboard en `/`, la
   * pantalla de pendientes en `/next`); aquí solo se escribe la URL.
   */
  const openEdit = React.useCallback(
    (event: CalendarEvent) => {
      openActivity(event.id)
    },
    [openActivity]
  )

  const handleDialogOpenChange = React.useCallback((next: boolean) => {
    setDialogOpen(next)
  }, [])

  const year = month.year
  const firstYear = Math.min(today.getFullYear() - 5, year)
  const lastYear = Math.max(today.getFullYear() + 5, year)
  const years = Array.from({ length: lastYear - firstYear + 1 }, (_, index) => firstYear + index)

  const monthIsCurrent = isSameMonth(month, currentMonth(today))

  return (
    <>
      <section
        aria-label={t("calendar:title")}
        className="@container w-full min-w-0 overflow-hidden rounded-lg border bg-card"
        data-testid="calendar-view"
      >
        <div className="flex flex-wrap items-center justify-between gap-2 border-b px-3 py-2">
          <div className="flex items-center gap-1">
            <Button
              type="button"
              size="icon-sm"
              variant="ghost"
              aria-label={t("calendar:previousMonth")}
              onClick={() => stepMonth(-1)}
            >
              <ChevronLeftIcon aria-hidden="true" />
            </Button>
            <Button
              type="button"
              size="icon-sm"
              variant="ghost"
              aria-label={t("calendar:nextMonth")}
              onClick={() => stepMonth(1)}
            >
              <ChevronRightIcon aria-hidden="true" />
            </Button>
            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={monthIsCurrent}
              onClick={goToToday}
            >
              {t("calendar:today")}
            </Button>
          </div>

          <div className="flex items-center gap-1.5">
            <label className="sr-only" htmlFor={monthSelectId}>
              {t("calendar:monthSelect")}
            </label>
            <select
              id={monthSelectId}
              value={month.month}
              onChange={(event) =>
                goToMonth({ year, month: Number(event.target.value) })
              }
              className={cn(SELECT_CLASS, "w-auto")}
            >
              {Array.from({ length: 12 }, (_, index) => index + 1).map((value) => (
                <option key={value} value={value}>
                  {formatMonthName(value, language)}
                </option>
              ))}
            </select>

            <label className="sr-only" htmlFor={yearSelectId}>
              {t("calendar:yearSelect")}
            </label>
            <select
              id={yearSelectId}
              value={year}
              onChange={(event) => goToMonth({ year: Number(event.target.value), month: month.month })}
              className={cn(SELECT_CLASS, "w-auto")}
            >
              {years.map((value) => (
                <option key={value} value={value}>
                  {value}
                </option>
              ))}
            </select>

            {/* Secundario, no primario: UI_UX §4 admite un solo CTA primario por
                pantalla y ese vive en la cabecera del dashboard. En el mes vacío
                se oculta: el estado vacío ya trae su propio CTA y dos botones
                idénticos en la misma pantalla no son dos caminos, son ruido. */}
            {isEmptyMonth || calendar.isError ? null : (
              <Button type="button" size="sm" variant="outline" onClick={openCreateForSelection}>
                <PlusIcon aria-hidden="true" />
                {t("calendar:dayPanel.create")}
              </Button>
            )}
          </div>
        </div>

        {calendar.isError ? null : (
          <dl
            role="group"
            aria-label={t("calendar:counters.label")}
            className="flex flex-wrap items-center gap-x-5 gap-y-1 border-b bg-muted/20 px-3 py-2 text-xs"
          >
            <Counter
              label={t("calendar:counters.open")}
              value={counters?.open}
              testId="calendar-counter-open"
            />
            <Counter
              label={t("calendar:counters.overdue")}
              value={counters?.overdue}
              testId="calendar-counter-overdue"
              tone={counters && counters.overdue > 0 ? "text-destructive" : undefined}
            />
            <Counter
              label={t("calendar:counters.doneThisMonth")}
              value={counters?.done_this_month}
              testId="calendar-counter-done"
            />
          </dl>
        )}

        {calendar.isPending ? (
          <MonthGridSkeleton month={month} language={language} />
        ) : calendar.isError ? (
          <div role="alert" className="flex flex-col items-center gap-3 px-6 py-12 text-center">
            <span className="flex size-10 items-center justify-center rounded-full bg-destructive/10 text-destructive">
              <AlertTriangleIcon className="size-5" aria-hidden="true" />
            </span>
            <div className="space-y-1">
              <p className="text-sm font-medium">{t("calendar:error.title")}</p>
              <p className="mx-auto max-w-sm text-sm text-muted-foreground">
                {calendar.unauthorized
                  ? t("calendar:error.unauthorized")
                  : t("calendar:error.description")}
              </p>
            </div>
            {calendar.unauthorized ? null : (
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={calendar.isFetching}
                onClick={() => void calendar.refetch()}
              >
                {t("table.retry")}
              </Button>
            )}
          </div>
        ) : isEmptyMonth ? (
          <div className="p-4">
            <EmptyState
              icon={CalendarDaysIcon}
              title={t("calendar:empty.title")}
              description={t("calendar:empty.description")}
              action={
                <Button type="button" size="sm" variant="outline" onClick={openCreateForSelection}>
                  {t("calendar:empty.action")}
                </Button>
              }
            />
          </div>
        ) : (
          <div className="@3xl:flex @3xl:items-stretch">
            <div className="min-w-0 @3xl:flex-1">
              <div className="hidden md:block">
                <MonthGrid
                  month={month}
                  days={days}
                  language={language}
                  today={today}
                  selectedDay={selectedDay}
                  onSelectDay={handleSelectDay}
                  onMonthStep={handleMonthStep}
                />
              </div>
              <MonthAgenda
                month={month}
                days={days}
                language={language}
                today={today}
                selectedDay={selectedDay}
                onSelectDay={handleSelectDay}
              />
            </div>

            {selectedDate ? (
              <DayPanel
                date={selectedDate}
                events={selectedEvents}
                language={language}
                now={today}
                onClose={() => setSelectedDay(null)}
                onCreate={(date) => openCreate(localDayKey(date))}
                onEdit={openEdit}
              />
            ) : null}
          </div>
        )}
      </section>

      {/*
        Solo el **alta**. El detalle/edición de una acción no se abre desde
        aquí: vive en `?activity=<id>` y lo monta la página de la ruta (ver
        `ActivityDetailDialog`), para que el enlace sea compartible y para que
        haya un único diálogo por pantalla.
      */}
      <ActivityDialog
        open={dialogOpen}
        onOpenChange={handleDialogOpenChange}
        initialDay={dialogDay}
      />
    </>
  )
}