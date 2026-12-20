import { QueryClient } from "@tanstack/react-query"

import { ApiError } from "@/lib/api"

/**
 * A 4xx that is not 429 will not get better by asking again: retrying a 401/403/
 * 404 only multiplies failed requests. 5xx and network errors get one retry.
 */
function shouldRetry(failureCount: number, error: unknown) {
  if (error instanceof ApiError) {
    if (error.isUnreachable) return failureCount < 1
    if (error.status === 429) return failureCount < 2
    if (error.status >= 400 && error.status < 500) return false
  }
  return failureCount < 1
}

/**
 * Shared defaults for server state (UI_UX §2): short stale window, no refetch
 * on every window focus, and a retry policy that respects HTTP semantics. The
 * app is a CRM worked in long sessions — polling for its own sake is noise.
 */
export function createQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: {
        retry: shouldRetry,
        staleTime: 30_000,
        gcTime: 5 * 60_000,
        refetchOnWindowFocus: false,
        refetchOnReconnect: false,
        /**
         * Same-origin API: never park a request because `navigator.onLine`
         * guesses. A failure has to become an error with a retry button.
         */
        networkMode: "always",
      },
      mutations: {
        retry: false,
        networkMode: "always",
      },
    },
  })
}
