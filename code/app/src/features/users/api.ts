import { api } from "@/lib/api"

import {
  USERS_PAGE_SIZE,
  type AdminUser,
  type CreatedUserResponse,
  type ResetPasswordResponse,
  type UserListResponse,
  type UserRole,
} from "@/features/users/types"

/**
 * `POST /api/users`. `password` es opcional: sin ella el servidor genera una
 * temporal y la devuelve **una vez** junto a `must_change_password`.
 */
export type CreateUserInput = {
  email: string
  name: string
  role: UserRole
  kind?: "human" | "agent"
  password?: string
}

/**
 * `PATCH /api/users/:id`. Parcial y sin email: la identidad de la cuenta no se
 * edita. Desactivar es `active: false` (no hay `DELETE`).
 */
export type UpdateUserInput = {
  name?: string
  role?: UserRole
  active?: boolean
  locale?: string
}

export type UserListParams = {
  q?: string
  active?: boolean
  cursor?: string
  /** En tests interesa forzar páginas pequeñas; en la pantalla manda el tope. */
  limit?: number
}

function userPath(id: string) {
  return `/api/users/${encodeURIComponent(id)}`
}

/**
 * `GET /api/users` (`?q=&active=&cursor=&limit=`). Los filtros vacíos se omiten
 * para que la URL del request sea canónica y la clave de caché no se duplique.
 */
export function fetchUsers(params: UserListParams = {}, signal?: AbortSignal) {
  const entries: Array<[string, string]> = []
  if (params.q) entries.push(["q", params.q])
  if (params.active !== undefined) entries.push(["active", String(params.active)])
  if (params.cursor) entries.push(["cursor", params.cursor])
  entries.push(["limit", String(params.limit ?? USERS_PAGE_SIZE)])

  const query = new URLSearchParams(entries).toString()
  return api.get<UserListResponse>(`/api/users?${query}`, { signal })
}

/** `POST /api/users` — `201` con el usuario y, quizá, su contraseña temporal. */
export function createUser(input: CreateUserInput) {
  return api.post<CreatedUserResponse>("/api/users", input)
}

/** `PATCH /api/users/:id` — nombre, rol, locale o `active`. */
export function updateUser(id: string, patch: UpdateUserInput) {
  return api.patch<AdminUser>(userPath(id), patch)
}

/**
 * `POST /api/users/:id/reset-password`. El cuerpo va vacío (`{}`): el servidor
 * elige la contraseña y rechaza cualquier campo, incluido `password`.
 */
export function resetUserPassword(id: string) {
  return api.post<ResetPasswordResponse>(`${userPath(id)}/reset-password`, {})
}
