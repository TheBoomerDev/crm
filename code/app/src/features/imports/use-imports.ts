import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query"

import {
  fetchImportJob,
  fetchTwentyStatus,
  previewTwentyImport,
  runTwentyImport,
} from "@/features/imports/api"
import type { ImportJob, TwentyImportRequest, TwentyStatus } from "@/features/imports/types"

/**
 * Estado de servidor de la importación. Todo cuelga de `["imports"]` para que
 * lanzar un job invalide la tarjeta de estado sin listas paralelas.
 *
 * Las mutaciones no cachean el informe: el job que devuelve `preview`/`run` es
 * el resultado de *esa* pulsación, así que vive en el componente. Solo el
 * estado (credenciales/host/último job) y el seguimiento por id son consultas.
 */

export const twentyStatusQueryKey = ["imports", "twenty", "status"] as const

export function importJobQueryKey(id: string | null) {
  return ["imports", "jobs", id] as const
}

/** `GET /api/imports/twenty/status`; un fallo no se reintenta en bucle. */
export function useTwentyStatus() {
  return useQuery<TwentyStatus>({
    queryKey: twentyStatusQueryKey,
    queryFn: ({ signal }) => fetchTwentyStatus(signal),
    retry: false,
    staleTime: 30_000,
  })
}

/** `POST /api/imports/twenty/preview` — no escribe nada. */
export function usePreviewTwentyImport() {
  return useMutation<ImportJob, unknown, TwentyImportRequest>({
    mutationFn: (body) => previewTwentyImport(body),
  })
}

/** `POST /api/imports/twenty/run` — escribe; invalida el estado del origen. */
export function useRunTwentyImport() {
  const queryClient = useQueryClient()

  return useMutation<ImportJob, unknown, TwentyImportRequest>({
    mutationFn: (body) => runTwentyImport(body),
    onSuccess: (job) => {
      queryClient.setQueryData(importJobQueryKey(job.id), job)
      void queryClient.invalidateQueries({ queryKey: twentyStatusQueryKey })
    },
  })
}

/**
 * `GET /api/imports/jobs/:id`.
 *
 * Un job puede tardar minutos (Twenty se lee en lotes de 60 con 100 req/min),
 * así que mientras el servidor diga `running` se refresca cada 2 s. `false` en
 * cualquier otro estado: un job terminado es inmutable y un `failed` no se
 * arregla reintentando la lectura.
 */
export function useImportJob(id: string | null) {
  return useQuery<ImportJob>({
    queryKey: importJobQueryKey(id),
    queryFn: ({ signal }) => fetchImportJob(id as string, signal),
    enabled: Boolean(id),
    retry: false,
    refetchInterval: (query) => (query.state.data?.status === "running" ? 2_000 : false),
  })
}
