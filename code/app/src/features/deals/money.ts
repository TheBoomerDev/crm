/**
 * Importes del pipeline.
 *
 * El backend manda `value` y `value_by_currency` como **strings decimales**
 * para no perder céntimos en un float. El cliente no reescribe esa verdad: solo
 * la formatea con `Intl`. La suma existe para la vista optimista de un
 * movimiento (la tarjeta cambia de columna antes de que responda el servidor);
 * se hace con `BigInt` sobre la escala decimal máxima de cada moneda, así que
 * `0.10 + 0.20` no produce `0.30000000000000004`.
 */

const DECIMAL = /^\d+(?:\.\d+)?$/

function decimalsOf(value: string): number {
  const dot = value.indexOf(".")
  return dot === -1 ? 0 : value.length - dot - 1
}

function toMinorUnits(value: string, scale: number): bigint {
  const [integer, fraction = ""] = value.split(".")
  const padded = `${integer}${fraction.padEnd(scale, "0")}`.replace(/^0+(?=\d)/, "")
  return BigInt(padded || "0")
}

function fromMinorUnits(total: bigint, scale: number): string {
  if (scale === 0) return total.toString()
  const digits = total.toString().padStart(scale + 1, "0")
  const cut = digits.length - scale
  return `${digits.slice(0, cut)}.${digits.slice(cut)}`
}

/** Suma importes decimales por moneda; las entradas inválidas se ignoran. */
export function sumByCurrency(
  items: ReadonlyArray<{ value: string | null; currency: string }>
): Record<string, string> {
  const scales = new Map<string, number>()
  const totals = new Map<string, bigint>()

  for (const item of items) {
    if (item.value == null || !DECIMAL.test(item.value)) continue
    const scale = Math.max(scales.get(item.currency) ?? 0, decimalsOf(item.value))
    scales.set(item.currency, scale)
  }

  for (const item of items) {
    if (item.value == null || !DECIMAL.test(item.value)) continue
    const scale = scales.get(item.currency) ?? 0
    const current = totals.get(item.currency) ?? 0n
    totals.set(item.currency, current + toMinorUnits(item.value, scale))
  }

  const result: Record<string, string> = {}
  for (const [currency, total] of totals) {
    result[currency] = fromMinorUnits(total, scales.get(currency) ?? 0)
  }
  return result
}

/**
 * `14500.00 EUR` → `14.500,00 €` (o `€14,500.00`, según el idioma). Un código
 * que `Intl` no reconozca se pinta tal cual en vez de romper el render.
 */
export function formatMoney(
  value: string | null | undefined,
  currency: string,
  language: string
): string | null {
  if (value == null || value.trim() === "") return null
  const amount = Number(value)
  if (!Number.isFinite(amount)) return `${value} ${currency}`

  const fractionDigits = ["JPY", "KRW", "CLP"].includes(currency.toUpperCase()) ? 0 : 2
  try {
    return new Intl.NumberFormat(language, {
      style: "currency",
      currency,
      minimumFractionDigits: fractionDigits,
      maximumFractionDigits: fractionDigits,
    }).format(amount)
  } catch {
    return `${value} ${currency}`
  }
}
