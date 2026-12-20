import * as React from "react"
import { ClerkProvider, useAuth, useClerk } from "@clerk/clerk-react"
import { useQueryClient } from "@tanstack/react-query"

import { sessionQueryKey } from "@/features/auth/session"
import { setApiTokenGetter } from "@/lib/api"

const key = import.meta.env.VITE_CLERK_PUBLISHABLE_KEY as string | undefined
export const managedEdition = import.meta.env.VITE_BILLING_MODE === "managed"
export const managedAuthEnabled = managedEdition && Boolean(key)

type ManagedAuthContextValue = {
  isManaged: boolean
  signOut: (() => Promise<void>) | null
}

const ManagedAuthContext = React.createContext<ManagedAuthContextValue>({
  isManaged: false,
  signOut: null,
})

/** Auth actions shared by the shell without importing Clerk in self_hosted. */
export function useManagedAuth() {
  return React.useContext(ManagedAuthContext)
}

function ClerkTokenBridge({ children }: { children: React.ReactNode }) {
  const { getToken, isLoaded, userId } = useAuth()
  const clerk = useClerk()
  const queryClient = useQueryClient()

  React.useEffect(() => {
    if (!isLoaded) return
    setApiTokenGetter(() => getToken())
    // The first `/me` request can finish before Clerk has restored its session.
    // Re-fetch it when Clerk becomes ready or the signed-in user changes.
    void queryClient.invalidateQueries({ queryKey: sessionQueryKey })
  }, [getToken, isLoaded, queryClient, userId])

  React.useEffect(() => () => setApiTokenGetter(null), [])

  const value = React.useMemo<ManagedAuthContextValue>(
    () => ({
      isManaged: true,
      signOut: async () => {
        await clerk.signOut({ redirectUrl: "/login" })
        queryClient.removeQueries({ predicate: (query) => query.queryKey[0] !== sessionQueryKey[0] })
        queryClient.setQueryData(sessionQueryKey, null)
      },
    }),
    [clerk, queryClient],
  )

  return <ManagedAuthContext.Provider value={value}>{children}</ManagedAuthContext.Provider>
}

export function ManagedClerkProvider({ children }: { children: React.ReactNode }) {
  if (!managedEdition || !key) return <>{children}</>
  return (
    <ClerkProvider publishableKey={key} signInUrl="/login" signUpUrl="/sign-up">
      <ClerkTokenBridge>{children}</ClerkTokenBridge>
    </ClerkProvider>
  )
}
