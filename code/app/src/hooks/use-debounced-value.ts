import * as React from "react"

/**
 * Trailing-edge debounce. Used by the list search so typing stays instant while
 * the URL (and therefore the request) only changes 250 ms after the last key
 * (UI_UX §12 fixes 200 ms for the command palette; lists use 250 ms).
 */
export function useDebouncedValue<T>(value: T, delay = 250) {
  const [debounced, setDebounced] = React.useState(value)

  React.useEffect(() => {
    const timer = window.setTimeout(() => setDebounced(value), delay)
    return () => window.clearTimeout(timer)
  }, [value, delay])

  return debounced
}
