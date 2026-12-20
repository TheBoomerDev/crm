import { describe, expect, it } from "vitest"

import {
  buildMonthWeeks,
  groupEventsByLocalDay,
  isOverdueEvent,
  localDayKey,
  monthKey,
  parseMonthKey,
  shiftMonth,
} from "@/features/calendar/dates"
import type { CalendarEvent, CalendarMonth } from "@/features/calendar/types"

/**
 * La fecha de la rejilla se construye en local y se serializa: así el test
 * mide la decisión (`at` manda sobre la clave del servidor) y no la zona
 * horaria de la máquina que lo ejecuta.
 */
function eventAt(iso: string, overrides: Partial<CalendarEvent> = {}): CalendarEvent {
  return {
    id: iso,
    kind: "task",
    type: "call",
    title: "Event",
    at: iso,
    status: "open",
    priority: "normal",
    company: null,
    ...overrides,
  }
}

describe("month keys", () => {
  it("reads only a strict YYYY-MM", () => {
    expect(parseMonthKey("2026-11")).toEqual({ year: 2026, month: 11 })
    expect(parseMonthKey(" 2026-11 ")).toEqual({ year: 2026, month: 11 })
    expect(parseMonthKey("2026-13")).toBeNull()
    expect(parseMonthKey("2026-1")).toBeNull()
    expect(parseMonthKey("noviembre")).toBeNull()
    expect(parseMonthKey(null)).toBeNull()
  })

  it("writes a zero-padded key and steps across the year", () => {
    expect(monthKey({ year: 2026, month: 11 })).toBe("2026-11")
    expect(monthKey({ year: 2026, month: 3 })).toBe("2026-03")
    expect(shiftMonth({ year: 2026, month: 1 }, -1)).toEqual({ year: 2025, month: 12 })
    expect(shiftMonth({ year: 2026, month: 12 }, 1)).toEqual({ year: 2027, month: 1 })
  })
})

describe("buildMonthWeeks", () => {
  const november: CalendarMonth = { year: 2026, month: 11 }

  it("uses six rows with a Monday start and five with a Sunday start", () => {
    const mondayFirst = buildMonthWeeks(november, 1)
    expect(mondayFirst).toHaveLength(6)
    expect(localDayKey(mondayFirst[0][0])).toBe("2026-10-26")
    expect(localDayKey(mondayFirst[5][6])).toBe("2026-12-06")

    const sundayFirst = buildMonthWeeks(november, 0)
    expect(sundayFirst).toHaveLength(5)
    expect(localDayKey(sundayFirst[0][0])).toBe("2026-11-01")
    expect(localDayKey(sundayFirst[4][6])).toBe("2026-12-05")
  })

  it("keeps seven columns and every day of the month", () => {
    const weeks = buildMonthWeeks(november, 1)
    expect(weeks.every((week) => week.length === 7)).toBe(true)
    const keys = weeks.flat().map(localDayKey)
    expect(keys.filter((key) => key.startsWith("2026-11"))).toHaveLength(30)
    expect(new Set(keys).size).toBe(keys.length)
  })

  it("pads a four-week month to five rows so the grid does not change height", () => {
    // Febrero de 2027 empieza en lunes y tiene 28 días: exactamente 4 semanas.
    const weeks = buildMonthWeeks({ year: 2027, month: 2 }, 1)
    expect(weeks).toHaveLength(5)
    expect(localDayKey(weeks[0][0])).toBe("2027-02-01")
    expect(weeks.every((week) => week.length === 7)).toBe(true)
  })
})

describe("groupEventsByLocalDay", () => {
  it("regroups by the local day of `at`, not by the server bucket key", () => {
    // Las 23:30 locales del 26 son el 26 para el usuario aunque el backend las
    // haya metido en otro día UTC (aquí se simula con la clave del 27).
    const lateAt = new Date(2026, 10, 26, 23, 30).toISOString()
    const grouped = groupEventsByLocalDay({
      "2026-11-27": [eventAt(lateAt, { id: "late" })],
    })

    expect(grouped.has("2026-11-26")).toBe(true)
    expect(grouped.has("2026-11-27")).toBe(false)
    expect(grouped.get("2026-11-26")?.[0].event.id).toBe("late")
  })

  it("sorts each day by time and drops impossible dates", () => {
    const morning = new Date(2026, 10, 10, 9, 0).toISOString()
    const evening = new Date(2026, 10, 10, 18, 0).toISOString()
    const grouped = groupEventsByLocalDay({
      "2026-11-10": [
        eventAt(evening, { id: "evening" }),
        eventAt("not-a-date", { id: "broken" }),
        eventAt(morning, { id: "morning" }),
      ],
    })

    expect(grouped.get("2026-11-10")?.map((entry) => entry.event.id)).toEqual([
      "morning",
      "evening",
    ])
  })
})

describe("isOverdueEvent", () => {
  const now = new Date("2026-11-26T12:00:00Z")

  it("marks only open tasks whose UTC day already passed", () => {
    expect(
      isOverdueEvent(eventAt("2026-11-25T09:00:00Z", { kind: "task", status: "open" }), now)
    ).toBe(true)
    // Vence hoy: está «para hoy», no vencida (misma granularidad que el backend).
    expect(
      isOverdueEvent(eventAt("2026-11-26T09:00:00Z", { kind: "task", status: "open" }), now)
    ).toBe(false)
  })

  it("never marks interactions or finished actions", () => {
    expect(
      isOverdueEvent(
        eventAt("2026-11-25T09:00:00Z", { kind: "interaction", status: "done" }),
        now
      )
    ).toBe(false)
    expect(
      isOverdueEvent(eventAt("2026-11-25T09:00:00Z", { kind: "task", status: "done" }), now)
    ).toBe(false)
    expect(
      isOverdueEvent(eventAt("2026-11-25T09:00:00Z", { kind: "task", status: "cancelled" }), now)
    ).toBe(false)
  })
})
