/**
 * Session contract (docs/API.md §Autenticación).
 *
 * `GET /api/auth/me`, `POST /api/auth/login` and `PATCH /api/auth/me` all answer
 * `{ "user": { … } }`; the user shape is what the API projects for the owner
 * (`AdminUser` in the Rust service). Nothing here is stored in `localStorage`:
 * the session lives in `httpOnly` cookies and this object is only the cached
 * copy of the server state.
 */
export const ROLES = ["admin", "member"] as const

export type Role = (typeof ROLES)[number]

export type SessionUser = {
  id: string
  email: string
  name: string
  role: Role
  kind?: "human" | "agent"
  locale: string
  theme: string
  active: boolean
  must_change_password: boolean
  last_login_at: string | null
  created_at: string
  updated_at: string
}

export type SessionResponse = {
  user: SessionUser
}

export type LoginInput = {
  email: string
  password: string
}

export type RegisterInput = {
  email: string
  name: string
  password: string
}

export type ProfilePatch = {
  name?: string
  locale?: string
  theme?: string
}

export type ChangePasswordInput = {
  current_password: string
  new_password: string
}
