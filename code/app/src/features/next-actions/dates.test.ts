import { describe, expect, it } from "vitest"

import {
  bucketForDue,
  overdueDaysFor,
  shiftDue,
  sortNextActions,
} from "@/features/next-actions/dates"
import type { NextAction } from "@/features/next-actions/types"

/**
 * La regla de sección tiene que coincidir con el backend (`bucket_for` en
 * `code/api/src/domain/activities/calendar.rs`): día **UTC**, semana ISO de
 * lunes a domingo. Se replica solo para mover la fila en el acto al
 * reprogramar; si divergiera, la fila saltaría a otra sección al revalidar.
 */

/** Jueves: quedan tres días hasta el domingo, así que `this_week` corta ahí. */
const NOW = new Date("2026-11-26T12:00:00Z")

describe("bucketForDue", () => {
  it("cuts the sections with the UTC day, like the API", () => {
    expect(bucketForDue("2026-11-25T23:59:00Z", NOW)).toBe("overdue")
    expect(bucketForDue("2026-11-26T00:00:00Z", NOW)).toBe("today")
    expect(bucketForDue("2026-11-26T23:59:00Z", NOW)).toBe("today")
    expect(bucketForDue("2026-11-27T08:00:00Z", NOW)).toBe("tomorrow")
    expect(bucketForDue("2026-11-29T21:00:00Z", NOW)).toBe("this_week")
    expect(bucketForDue("2026-11-30T08:00:00Z", NOW)).toBe("later")
  })

  it("falls back to later for an unparseable date", () => {
    expect(bucketForDue("", NOW)).toBe("later")
    expect(bucketForDue("not-a-date", NOW)).toBe("later")
  })
})

describe("overdueDaysFor", () => {
  it("counts whole days late and never goes negative", () => {
    expect(overdueDaysFor("2026-11-23T09:00:00Z", NOW)).toBe(3)
    expect(overdueDaysFor("2026-11-26T01:00:00Z", NOW)).toBe(0)
    expect(overdueDaysFor("2026-12-02T09:00:00Z", NOW)).toBe(0)
  })
})

describe("shiftDue", () => {
  it("keeps the local time when moving the date", () => {
    const original = "2026-06-10T07:30:00Z"
    const shifted = new Date(shiftDue(original, 7))
    const start = new Date(original)

    expect(shifted.getHours()).toBe(start.getHours())
    expect(shifted.getMinutes()).toBe(start.getMinutes())
    expect(shifted.getDate() - start.getDate()).toBe(7)
  })
})

describe("sortNextActions", () => {
  const row = (id: string, dueAt: string, priority: NextAction["priority"]): NextAction => ({
    id,
    kind: "task",
    type: "call",
    title: id,
    due_at: dueAt,
    status: "open",
    priority,
    company: null,
    contact: null,
    overdue_days: 0,
    bucket: "today",
  })

  it("orders by due date with priority as the tie-break", () => {
    const rows = [
      row("low-later", "2026-11-27T09:00:00Z", "low"),
      row("high-first", "2026-11-26T09:00:00Z", "high"),
      row("normal-first", "2026-11-26T09:00:00Z", "normal"),
    ]

    expect(sortNextActions(rows).map((item) => item.id)).toEqual([
      "high-first",
      "normal-first",
      "low-later",
    ])
  })
})
