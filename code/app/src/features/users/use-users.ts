import {
  keepPreviousData,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query"

import {
  createUser,
  fetchUsers,
  resetUserPassword,
  updateUser,
  type CreateUserInput,
  type UpdateUserInput,
  type UserListParams,
} from "@/features/users/api"
import type {
  AdminUser,
  CreatedUserResponse,
  ResetPasswordResponse,
  UserListResponse,
} from "@/features/users/types"
import { ApiError } from "@/lib/api"

export type UsersFilters = Pick<UserListParams, "cursor" | "limit">

/**
 * Todas las claves cuelgan de `["users"]`: alta, edición, reset o baja
 * invalidan la lista entera (incluidas las páginas anteriores) sin listas
 * paralelas que se desincronizan.
 */
export function usersQueryKey(filters: UsersFilters = {}) {
  return ["users", "list", filters] as const
}

/**
 * Lista de usuarios, solo `admin`. La clave lleva el cursor, así que volver a
 * una página anterior sale de caché; `keepPreviousData` mantiene las filas
 * visibles mientras llega la siguiente.
 */
export function useUsers(filters: UsersFilters = {}) {
  const query = useQuery<UserListResponse>({
    queryKey: usersQueryKey(filters),
    queryFn: ({ signal }) => fetchUsers(filters, signal),
    placeholderData: keepPreviousData,
  })

  const unauthorized = query.error instanceof ApiError && query.error.isUnauthorized
  const forbidden = query.error instanceof ApiError && query.error.status === 403

  return { ...query, unauthorized, forbidden }
}

function invalidateUsers(queryClient: ReturnType<typeof useQueryClient>) {
  return queryClient.invalidateQueries({ queryKey: ["users"] })
}

/** `POST /api/users`; la respuesta trae la temporal cuando no se envió una. */
export function useCreateUser() {
  const queryClient = useQueryClient()

  return useMutation<CreatedUserResponse, unknown, CreateUserInput>({
    mutationFn: (input) => createUser(input),
    onSuccess: () => invalidateUsers(queryClient),
  })
}

/** `PATCH /api/users/:id` — nombre/rol/estado; invalida la lista al volver. */
export function useUpdateUser() {
  const queryClient = useQueryClient()

  return useMutation<AdminUser, unknown, { id: string; patch: UpdateUserInput }>({
    mutationFn: ({ id, patch }) => updateUser(id, patch),
    onSuccess: () => invalidateUsers(queryClient),
  })
}

/** `POST /api/users/:id/reset-password`; revoca sesiones y devuelve la temporal. */
export function useResetUserPassword() {
  const queryClient = useQueryClient()

  return useMutation<ResetPasswordResponse, unknown, string>({
    mutationFn: (id) => resetUserPassword(id),
    onSuccess: () => invalidateUsers(queryClient),
  })
}
