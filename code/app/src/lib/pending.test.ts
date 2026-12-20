import { act, renderHook } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"

import { useDeferredPending } from "@/lib/pending"

/**
 * El temporizador decide si el usuario ve un esqueleto o un destello. Se prueba
 * con reloj falso porque el valor está justo en los bordes (150 ms de espera,
 * 300 ms de permanencia) y un test con `sleep` real sería frágil.
 */
describe("useDeferredPending", () => {
  beforeEach(() => {
    vi.useFakeTimers()
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  it("no pinta esqueleto en una respuesta rápida", () => {
    const { result } = renderHook(() => useDeferredPending(true))

    act(() => {
      vi.advanceTimersByTime(120)
    })
    expect(result.current).toBe(false)

    // La respuesta llega antes del umbral: nunca hubo esqueleto.
    const { result: done } = renderHook(() => useDeferredPending(false))
    expect(done.current).toBe(false)
  })

  it("pinta esqueleto si la carga pasa del umbral", () => {
    const { result } = renderHook(() => useDeferredPending(true))

    act(() => {
      vi.advanceTimersByTime(150)
    })
    expect(result.current).toBe(true)
  })

  it("mantiene el esqueleto el mínimo aunque la respuesta llegue antes", () => {
    const { result, rerender } = renderHook(({ pending }) => useDeferredPending(pending), {
      initialProps: { pending: true },
    })

    act(() => {
      vi.advanceTimersByTime(150)
    })
    expect(result.current).toBe(true)

    rerender({ pending: false })
    act(() => {
      vi.advanceTimersByTime(100)
    })
    expect(result.current).toBe(true)

    act(() => {
      vi.advanceTimersByTime(210)
    })
    expect(result.current).toBe(false)
  })

  it("respeta umbrales distintos", () => {
    const { result } = renderHook(() =>
      useDeferredPending(true, { delay: 400, minVisible: 0 })
    )

    act(() => {
      vi.advanceTimersByTime(300)
    })
    expect(result.current).toBe(false)

    act(() => {
      vi.advanceTimersByTime(120)
    })
    expect(result.current).toBe(true)
  })
})
