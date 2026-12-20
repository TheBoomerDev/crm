import "@testing-library/jest-dom/vitest"

import { cleanup } from "@testing-library/react"
import { afterEach, beforeAll } from "vitest"

// The real i18n instance (same resources and options as production). Tests that
// assert on copy therefore fail when a locale file loses a key, instead of a
// fake translator hiding the regression.
import i18n from "@/lib/i18n"
import { LANGUAGE_STORAGE_KEY } from "@/lib/i18n"

// jsdom implements neither matchMedia nor the observers Radix relies on, so the
// theme provider and the dialog primitives would throw on mount.
if (typeof window.matchMedia !== "function") {
  window.matchMedia = ((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addListener: () => {},
    removeListener: () => {},
    addEventListener: () => {},
    removeEventListener: () => {},
    dispatchEvent: () => false,
  })) as unknown as typeof window.matchMedia
}

if (typeof globalThis.ResizeObserver !== "function") {
  class ResizeObserverStub {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  globalThis.ResizeObserver = ResizeObserverStub as unknown as typeof ResizeObserver
}

// jsdom no implementa `scrollIntoView` y `cmdk` lo llama al mover la selección
// con las flechas: sin el stub, cualquier test de teclado de la paleta revienta
// con un TypeError que no tiene nada que ver con el componente.
if (typeof Element.prototype.scrollIntoView !== "function") {
  Element.prototype.scrollIntoView = () => {}
}

// Every test starts in English; a test that changes the language must not leak
// it into the next one.
beforeAll(async () => {
  await i18n.changeLanguage("en")
})

afterEach(async () => {
  cleanup()
  try {
    window.localStorage.removeItem(LANGUAGE_STORAGE_KEY)
  } catch {
    // Storage can be unavailable; nothing to reset in that case.
  }
  await i18n.changeLanguage("en")
})
