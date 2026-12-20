import { useMutation, useQueryClient } from "@tanstack/react-query"

import {
  changePassword,
  login,
  logout,
  register,
  updateProfile,
} from "@/features/auth/api"
import { useManagedAuth } from "@/features/auth/managed-clerk"
import { resetUserCache, sessionQueryKey } from "@/features/auth/session"
import type {
  ChangePasswordInput,
  LoginInput,
  ProfilePatch,
  RegisterInput,
  SessionUser,
} from "@/features/auth/types"

/**
 * `POST /api/auth/login`. On success the returned user goes straight into the
 * session cache, so the guard lets the redirect through without a second
 * `/api/auth/me` round trip.
 */
export function useLogin() {
  const queryClient = useQueryClient()

  return useMutation({
    mutationFn: (input: LoginInput) => login(input),
    onSuccess: (user) => {
      resetUserCache(queryClient)
      queryClient.setQueryData(sessionQueryKey, user)
    },
  })
}

export function useRegister() {
  const queryClient = useQueryClient()

  return useMutation({
    mutationFn: (input: RegisterInput) => register(input),
    onSuccess: (user) => {
      resetUserCache(queryClient)
      queryClient.setQueryData(sessionQueryKey, user)
    },
  })
}

/**
 * `POST /api/auth/logout`. `onSettled`, not `onSuccess`: a failed request still
 * ends with the cookies cleared server-side, and the browser must not keep
 * showing a session the API may already have revoked.
 */
export function useLogout() {
  const queryClient = useQueryClient()
  const managedAuth = useManagedAuth()

  return useMutation({
    mutationFn: () => managedAuth.signOut ? managedAuth.signOut() : logout(),
    onSettled: () => {
      resetUserCache(queryClient)
    },
  })
}

/**
 * `PATCH /api/auth/me`.
 *
 * The response is merged with the requested patch on purpose: for a theme-only
 * change the API returns the user document it read *before* writing `theme`, so
 * trusting the body would apply the previous theme again and undo the click.
 */
export function useUpdateProfile() {
  const queryClient = useQueryClient()

  return useMutation({
    mutationFn: (patch: ProfilePatch) => updateProfile(patch),
    onSuccess: (user, patch) => {
      queryClient.setQueryData<SessionUser | null>(sessionQueryKey, (current) =>
        current ? { ...current, ...user, ...patch } : { ...user, ...patch }
      )
    },
  })
}

/**
 * `POST /api/auth/change-password`. The server bumps `token_version`, so every
 * access token — including this tab's — is dead; the page signs out afterwards
 * instead of pretending the session is still valid.
 */
export function useChangePassword() {
  return useMutation({
    mutationFn: (input: ChangePasswordInput) => changePassword(input),
  })
}
