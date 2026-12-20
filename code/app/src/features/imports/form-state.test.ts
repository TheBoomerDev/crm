import { describe, expect, it } from "vitest"

import { buildImportRequest } from "@/features/imports/api"
import { hostFromUrl, isRecent, MAX_LIMIT_PER_ENTITY, parseLimit } from "@/features/imports/form-state"

/**
 * Reglas de formulario de la importación. Son puras a propósito: el tope de
 * filas y el cuerpo de la petición deciden *qué* se importa, así que se prueban
 * sin montar la pantalla.
 */

describe("buildImportRequest", () => {
  it("keeps the canonical entity order whatever the selection order was", () => {
    expect(
      buildImportRequest({ entities: ["deals", "companies"], policy: "skip" })
    ).toEqual({ entities: ["companies", "deals"], policy: "skip" })
  })

  it("omits limit_per_entity when there is no cap", () => {
    const body = buildImportRequest({ entities: ["contacts"], policy: "update_empty", limit: null })

    expect(body).toEqual({ entities: ["contacts"], policy: "update_empty" })
    expect("limit_per_entity" in body).toBe(false)
  })

  it("sends an integer cap when one was typed", () => {
    expect(
      buildImportRequest({ entities: ["companies"], policy: "overwrite", limit: 250.9 })
    ).toEqual({ entities: ["companies"], policy: "overwrite", limit_per_entity: 250 })
  })

  it("ignores zero and negative caps instead of sending a write-less job", () => {
    expect(
      buildImportRequest({ entities: ["companies"], policy: "skip", limit: 0 })
    ).toEqual({ entities: ["companies"], policy: "skip" })
    expect(
      buildImportRequest({ entities: ["companies"], policy: "skip", limit: -5 })
    ).toEqual({ entities: ["companies"], policy: "skip" })
  })
})

describe("parseLimit", () => {
  it("treats an empty field as «all rows»", () => {
    expect(parseLimit("")).toEqual({ value: null, valid: true })
    expect(parseLimit("   ")).toEqual({ value: null, valid: true })
  })

  it("accepts whole numbers within the cap", () => {
    expect(parseLimit("1")).toEqual({ value: 1, valid: true })
    expect(parseLimit(" 120 ")).toEqual({ value: 120, valid: true })
    expect(parseLimit(String(MAX_LIMIT_PER_ENTITY))).toEqual({
      value: MAX_LIMIT_PER_ENTITY,
      valid: true,
    })
  })

  it("rejects anything that is not a whole number in range", () => {
    for (const raw of ["0", "-3", "12.5", "abc", "1e3", String(MAX_LIMIT_PER_ENTITY + 1)]) {
      expect(parseLimit(raw), raw).toEqual({ value: null, valid: false })
    }
  })
})

describe("hostFromUrl", () => {
  it("returns the host without scheme or path", () => {
    expect(hostFromUrl("https://twenty.example.com/rest/companies")).toBe("twenty.example.com")
    expect(hostFromUrl("http://10.0.0.4:3000")).toBe("10.0.0.4:3000")
  })

  it("survives a value without scheme", () => {
    expect(hostFromUrl("twenty.example.com/api")).toBe("twenty.example.com")
  })

  it("returns null for an empty value", () => {
    expect(hostFromUrl(null)).toBeNull()
    expect(hostFromUrl("  ")).toBeNull()
  })
})

describe("isRecent", () => {
  const now = Date.parse("2026-11-28T12:00:00Z")

  it("flags a job finished in the last 24 hours", () => {
    expect(isRecent("2026-11-28T09:00:00Z", now)).toBe(true)
  })

  it("does not flag an older job, a future date or a missing one", () => {
    expect(isRecent("2026-11-26T09:00:00Z", now)).toBe(false)
    expect(isRecent("2026-11-29T09:00:00Z", now)).toBe(false)
    expect(isRecent(null, now)).toBe(false)
    expect(isRecent("not-a-date", now)).toBe(false)
  })
})
