import * as React from "react"
import { useTranslation } from "react-i18next"

import { Badge } from "@/components/ui/badge"
import { EventLine } from "@/features/calendar/event-line"
import {
  formatDayLabel,
  groupEventsByLocalDay,
  isDateInMonth,
  localDayKey,
  parseDayKey,
  type CalendarEventWithTime,
} from "@/features/calendar/dates"
import type { CalendarEvent, CalendarMonth } from "@/features/calendar/types"
import { cn } from "@/lib/utils"

/**
 * Agenda móvil (F4-05, regla de responsive): por debajo de 768 px la rejilla de
 * 7 columnas no cabe en 390 px. En vez de scroll horizontal se pinta una lista
 * vertical de los días del mes que tienen eventos; cada cabecera de día sigue
 * emitiendo `onSelectDay`, así que el panel del día (F4-06) funciona igual que
 * en escritorio.
 */
export type MonthAgendaProps = {
  month: CalendarMonth
  days: Record<string, CalendarEvent[]>
  language: string
  today: Date
  selectedDay: string | null
  onSelectDay: (date: Date) => void
}

type AgendaEntry = {
  key: string
  date: Date
  events: CalendarEventWithTime[]
}

export function MonthAgenda({
  month,
  days,
  language,
  today,
  selectedDay,
  onSelectDay,
}: MonthAgendaProps) {
  const { t } = useTranslation()
  const byDay = React.useMemo(() => groupEventsByLocalDay(days), [days])

  const entries = React.useMemo(() => {
    const result: AgendaEntry[] = []
    for (const [key, events] of byDay) {
      const date = parseDayKey(key)
      if (!date || !isDateInMonth(date, month)) continue
      result.push({ key, date, events })
    }
    result.sort((left, right) => left.key.localeCompare(right.key))
    return result
  }, [byDay, month.year, month.month]) // eslint-disable-line react-hooks/exhaustive-deps

  const todayKey = localDayKey(today)

  return (
    <div
      data-testid="month-agenda"
      role="group"
      aria-label={t("calendar:agenda.label")}
      className="md:hidden"
    >
      {entries.length === 0 ? (
        <p className="p-4 text-sm text-muted-foreground">{t("calendar:agenda.empty")}</p>
      ) : (
        <div className="divide-y">
          {entries.map((entry) => {
            const isSelected = selectedDay === entry.key
            return (
              <section key={entry.key} className={cn(isSelected && "bg-primary/5")}>
                <button
                  type="button"
                  aria-pressed={isSelected}
                  onClick={() => onSelectDay(entry.date)}
                  className="flex w-full items-center justify-between gap-2 px-3 py-2 text-left outline-none hover:bg-muted/40 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
                >
                  <span className="flex min-w-0 items-center gap-2 text-sm font-medium">
                    <span className="truncate">{formatDayLabel(entry.date, language)}</span>
                    {entry.key === todayKey ? (
                      <Badge variant="secondary" className="text-[10px]">
                        {t("calendar:today")}
                      </Badge>
                    ) : null}
                  </span>
                  <span className="shrink-0 text-xs text-muted-foreground">
                    {t("calendar:agenda.count", { count: entry.events.length })}
                  </span>
                </button>
                <ul className="space-y-1 px-2 pb-2">
                  {entry.events.map(({ event, at }) => (
                    <EventLine
                      key={event.id}
                      event={event}
                      at={at}
                      language={language}
                      now={today}
                    />
                  ))}
                </ul>
              </section>
            )
          })}
        </div>
      )}
    </div>
  )
}
