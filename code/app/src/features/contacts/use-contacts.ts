import {
  keepPreviousData,
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query"
import type { QueryClient } from "@tanstack/react-query"

import {
  archiveContact,
  createContact,
  fetchCompanyDirectory,
  fetchContact,
  fetchContactTimeline,
  fetchContacts,
  restoreContact,
  updateContact,
  type CreateContactInput,
  type UpdateContactInput,
} from "@/features/contacts/api"
import {
  CONTACTS_PAGE_SIZE,
  type ContactDetail,
  type ContactListResponse,
  type ContactStatus,
  type ContactSummary,
  type ContactTimeline,
  type RoleInCompany,
} from "@/features/contacts/types"
import { ApiError } from "@/lib/api"
import { patchLists, removeFromLists, restoreLists, snapshotLists, type Snapshot } from "@/lib/optimistic"
import { toast } from "@/hooks/use-toast"
import { useTranslation } from "react-i18next"

export type ContactsFilters = {
  q: string
  status: ContactStatus | ""
  role: RoleInCompany | ""
  companyId: string
  cursor?: string
  sort?: string
}

/**
 * Todas las claves cuelgan de `["contacts"]`: una mutación de contacto
 * invalida lista y ficha de una vez, sin listas paralelas que se desincronizan.
 */
export function contactsQueryKey(filters: ContactsFilters) {
  return ["contacts", "list", filters] as const
}

export function contactDetailKey(id: string | undefined) {
  return ["contacts", "detail", id ?? "missing"] as const
}

export function contactTimelineKey(id: string | undefined) {
  return ["contacts", "detail", id ?? "missing", "timeline"] as const
}

export function companyDirectoryKey() {
  return ["companies", "directory"] as const
}

/**
 * Estado de servidor de la lista. La clave lleva los filtros, así que volver a
 * un filtro anterior sale de caché, y `keepPreviousData` mantiene las filas
 * visibles mientras llega la página siguiente.
 */
export function useContacts(filters: ContactsFilters) {
  const query = useQuery<ContactListResponse>({
    queryKey: contactsQueryKey(filters),
    queryFn: ({ signal }) =>
      fetchContacts(
        {
          q: filters.q || undefined,
          status: filters.status || undefined,
          role_in_company: filters.role || undefined,
          company_id: filters.companyId || undefined,
          cursor: filters.cursor,
          sort: filters.sort,
          limit: CONTACTS_PAGE_SIZE,
        },
        signal
      ),
    placeholderData: keepPreviousData,
  })

  const unauthorized = query.error instanceof ApiError && query.error.isUnauthorized

  return { ...query, unauthorized }
}

/**
 * Nombres de empresa para las filas que **no** traen `company_name`
 * (`company_id` → nombre). Es un respaldo, no la fuente: la lista ya sirve el
 * nombre en cada fila, así que la consulta solo se habilita cuando a alguna fila
 * le falta el campo (backend anterior o empresa borrada). Una sola consulta
 * cacheada durante cinco minutos: navegar entre páginas no repite el directorio.
 */
export function useCompanyDirectory(options: { enabled?: boolean } = {}) {
  return useQuery({
    queryKey: companyDirectoryKey(),
    queryFn: ({ signal }) => fetchCompanyDirectory(signal),
    staleTime: 5 * 60 * 1000,
    enabled: options.enabled ?? true,
  })
}

/**
 * La ficha distingue tres fallos que se pintan distinto: `404` (no existe o
 * está archivado), `401` (sesión caducada, sin reintento) y el resto.
 */
export function useContactDetail(id: string | undefined) {
  const query = useQuery<ContactDetail>({
    queryKey: contactDetailKey(id),
    queryFn: ({ signal }) => fetchContact(id as string, signal),
    enabled: Boolean(id),
  })

  return {
    ...query,
    notFound: query.error instanceof ApiError && query.error.status === 404,
    unauthorized: query.error instanceof ApiError && query.error.isUnauthorized,
  }
}

/** Timeline del contacto por cursor: el `next_cursor` se pasa tal cual. */
export function useContactTimeline(id: string | undefined) {
  return useInfiniteQuery<ContactTimeline>({
    queryKey: contactTimelineKey(id),
    initialPageParam: null as string | null,
    queryFn: ({ pageParam, signal }) =>
      fetchContactTimeline(id as string, pageParam as string | null, signal),
    getNextPageParam: (last) => last.next_cursor,
    enabled: Boolean(id),
  })
}

/** `POST /api/contacts`; invalida todas las páginas de la lista. */
export function useCreateContact() {
  const queryClient = useQueryClient()

  return useMutation<ContactDetail, unknown, CreateContactInput>({
    mutationFn: (input) => createContact(input),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: ["contacts"] }),
  })
}

export function useUpdateContact(id: string) {
  const queryClient = useQueryClient()

  return useMutation<ContactDetail, unknown, UpdateContactInput>({
    mutationFn: (input) => updateContact(id, input),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: ["contacts"] }),
  })
}

/**
 * `GET /api/contacts/:id` responde `404` para un contacto archivado, así que
 * tras archivar se escribe la respuesta (`deleted_at` con fecha) en caché en
 * vez de invalidar: invalidar mandaría al 404 justo cuando el usuario acaba de
 * archivar y perdería el botón de restaurar.
 */
function invalidateContactLists(queryClient: QueryClient) {
  return queryClient.invalidateQueries({
    queryKey: ["contacts"],
    predicate: (query) => query.queryKey[1] !== "detail",
  })
}

export function useArchiveContact(id: string) {
  const queryClient = useQueryClient()

  return useMutation<ContactDetail, unknown, void>({
    mutationFn: () => archiveContact(id),
    onSuccess: (archived) => {
      queryClient.setQueryData(contactDetailKey(id), archived)
      void invalidateContactLists(queryClient)
    },
  })
}

export function useRestoreContact(id: string) {
  const queryClient = useQueryClient()

  return useMutation<ContactDetail, unknown, void>({
    mutationFn: () => restoreContact(id),
    onSuccess: (restored) => {
      queryClient.setQueryData(contactDetailKey(id), restored)
      void invalidateContactLists(queryClient)
    },
  })
}

/**
 * Mutaciones de las acciones de fila del listado de contactos.
 *
 * Van por `id` en las variables (no por hook-por-fila, que no se puede llamar
 * dentro de un map) y son **optimistas**: el badge de estado cambia al instante
 * y la fila desaparece al archivar antes de que responda el servidor. Si la
 * petición falla, se restaura la copia y la pantalla enseña el error.
 */
export function useSetContactStatus() {
  const queryClient = useQueryClient()
  const { t } = useTranslation()

  return useMutation<ContactDetail, unknown, { id: string; status: ContactStatus }, { previous: Snapshot }>({
    mutationFn: ({ id, status }) => updateContact(id, { status }),
    onMutate: async ({ id, status }) => {
      const previous = snapshotLists(queryClient, ["contacts", "list"])
      patchLists<ContactSummary>(queryClient, ["contacts", "list"], (row) =>
        row.id === id ? { ...row, status, updated_at: new Date().toISOString() } : row
      )
      return { previous }
    },
    onError: (_error, _variables, context) => restoreLists(queryClient, context?.previous),
    onSuccess: () => {
      toast({ title: t("contacts:row.statusUpdated") })
      queryClient.invalidateQueries({ queryKey: ["contacts"], predicate: (query) => query.queryKey[1] !== "detail" })
    },
  })
}

export function useArchiveContactRow() {
  const queryClient = useQueryClient()
  const { t } = useTranslation()

  return useMutation<ContactDetail, unknown, { id: string }, { previous: Snapshot }>({
    mutationFn: ({ id }) => archiveContact(id),
    onMutate: async ({ id }) => {
      const previous = snapshotLists(queryClient, ["contacts", "list"])
      removeFromLists<ContactSummary>(queryClient, ["contacts", "list"], id)
      return { previous }
    },
    onError: (_error, _variables, context) => restoreLists(queryClient, context?.previous),
    onSuccess: () => {
      toast({ title: t("contacts:row.archived") })
      queryClient.invalidateQueries({ queryKey: ["contacts"], predicate: (query) => query.queryKey[1] !== "detail" })
    },
  })
}

/**
 * Empresa del duplicado cuando el `409` la trae en el cuerpo.
 * El backend (`AppError::with_details`) envía
 * `{"duplicate": {"kind": "contact", "id": <contacto>, "email", "company_id"}}`.
 * El enlace tiene que apuntar a la EMPRESA, nunca al contacto: `duplicate.id` es
 * el id del contacto y usarlo como empresa llevaría a un 404.
 * Si el duplicado no tiene empresa (contacto huérfano) no hay enlace que pintar.
 */
export function duplicateCompanyFrom(error: unknown) {
  if (!(error instanceof ApiError) || error.status !== 409) return null

  const details = error.details
  if (!details || typeof details !== "object") return null
  const record = details as Record<string, unknown>

  const nested =
    record.duplicate && typeof record.duplicate === "object"
      ? (record.duplicate as Record<string, unknown>)
      : record.company && typeof record.company === "object"
        ? (record.company as Record<string, unknown>)
        : null

  const id =
    (nested && typeof nested.company_id === "string" ? nested.company_id : undefined) ??
    (typeof record.company_id === "string" ? record.company_id : undefined) ??
    (nested && nested.kind === "company" && typeof nested.id === "string"
      ? nested.id
      : undefined)

  if (!id) return null

  const name =
    (nested && typeof nested.company_name === "string" ? nested.company_name : undefined) ??
    (typeof record.company_name === "string" ? record.company_name : undefined) ??
    id

  return { id, name }
}
