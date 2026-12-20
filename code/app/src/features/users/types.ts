import type { Role, SessionUser } from "@/features/auth/types"

/**
 * Contrato de `users` (docs/API.md §Usuarios y code/api/src/domain/users).
 *
 * `GET /api/users` proyecta el documento con la misma forma que la sesión
 * (`AdminUser` en Rust): nunca incluye `password_hash` ni `token_version`.
 * Reutilizar `SessionUser` evita que las dos proyecciones se desincronicen.
 */
export type AdminUser = SessionUser

export type UserRole = Role

/** Página por cursor, igual que el resto de listas (API.md §Convenciones). */
export type UserListResponse = {
  items: AdminUser[]
  next_cursor: string | null
  total: number
}

/** `POST /api/users` (`201`). La temporal solo viaja si no se envió contraseña. */
export type CreatedUserResponse = {
  user: AdminUser
  temporary_password?: string
}

/** `POST /api/users/:id/reset-password`: única entrega de la contraseña. */
export type ResetPasswordResponse = {
  user: AdminUser
  temporary_password: string
}

/**
 * Tamaño de página. La lista se filtra en cliente, así que se pide el máximo
 * práctico del backend (200) para que el buscador cubra a todo el equipo; el
 * cursor sigue gobernando el caso de una organización más grande.
 */
export const USERS_PAGE_SIZE = 200

export const USER_ROLES: readonly UserRole[] = ["admin", "member"] as const
