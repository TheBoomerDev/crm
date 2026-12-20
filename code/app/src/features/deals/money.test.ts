import { describe, expect, it } from "vitest"

import { formatMoney, sumByCurrency } from "@/features/deals/money"

/**
 * La suma del tablero (vista optimista) tiene que ser exacta: los importes
 * viajan como strings decimales y no pueden pasar por un `Number` que convierta
 * `0.1 + 0.2` en `0.30000000000000004`.
 */
describe("deals money", () => {
  it("suma decimales por moneda sin perder céntimos", () => {
    expect(
      sumByCurrency([
        { value: "0.10", currency: "EUR" },
        { value: "0.20", currency: "EUR" },
      ])
    ).toEqual({ EUR: "0.30" })

    expect(
      sumByCurrency([
        { value: "1.5", currency: "EUR" },
        { value: "2.25", currency: "EUR" },
      ])
    ).toEqual({ EUR: "3.75" })

    expect(
      sumByCurrency([
        { value: "10.00", currency: "EUR" },
        { value: "5.50", currency: "USD" },
      ])
    ).toEqual({ EUR: "10.00", USD: "5.50" })
  })

  it("ignora importes ausentes o no decimales y no inventa monedas", () => {
    expect(sumByCurrency([])).toEqual({})
    expect(
      sumByCurrency([
        { value: null, currency: "EUR" },
        { value: "", currency: "EUR" },
        { value: "n/a", currency: "EUR" },
      ])
    ).toEqual({})
  })

  it("formatea con Intl y cae al texto plano si la moneda no es válida", () => {
    expect(formatMoney("14500.00", "EUR", "en")).toContain("14,500.00")
    expect(formatMoney(null, "EUR", "en")).toBeNull()
    expect(formatMoney("10.00", "NOPE", "en")).toBe("10.00 NOPE")
  })
})
