import { api } from "@/lib/api"

import type {
  ChangePasswordInput,
  LoginInput,
  ProfilePatch,
  RegisterInput,
  SessionResponse,
  SessionUser,
} from "@/features/auth/types"

/**
 * `GET /api/auth/me`. A `401` means "no session", which is the normal answer for
 * an anonymous visitor; the query layer turns that into the anonymous state and
 * never retries it (see `lib/query-client.ts`).
 */
export async function fetchSession(signal?: AbortSignal): Promise<SessionUser> {
  const body = await api.get<SessionResponse>("/api/auth/me", { signal })
  return body.user
}

/** `POST /api/auth/login` — the API sets the session cookies in the response. */
export async function login(input: LoginInput): Promise<SessionUser> {
  const body = await api.post<SessionResponse>("/api/auth/login", input)
  return body.user
}

/** `POST /api/auth/register` — creates a member and starts a session. */
export async function register(input: RegisterInput): Promise<SessionUser> {
  const body = await api.post<SessionResponse>("/api/auth/register", input)
  return body.user
}

/** `POST /api/auth/logout` — revokes the refresh session and clears the cookies. */
export function logout(): Promise<void> {
  return api.post<void>("/api/auth/logout")
}

/** `PATCH /api/auth/me` — the owner's own name, locale and theme. */
export async function updateProfile(patch: ProfilePatch): Promise<SessionUser> {
  const body = await api.patch<SessionResponse>("/api/auth/me", patch)
  return body.user
}

/** `POST /api/auth/change-password` — bumps `token_version` on the server. */
export function changePassword(input: ChangePasswordInput): Promise<void> {
  return api.post<void>("/api/auth/change-password", input)
}
