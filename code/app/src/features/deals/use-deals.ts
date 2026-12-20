import {
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query"
import { useTranslation } from "react-i18next"

import {
  createDeal,
  fetchBusinessLines,
  fetchDeal,
  fetchPipeline,
  updateDeal,
  type PipelineFilters,
} from "@/features/deals/api"
import { sumByCurrency } from "@/features/deals/money"
import {
  BUSINESS_LINES_QUERY_KEY,
  DEAL_QUERY_ROOT,
  PIPELINE_QUERY_KEY,
  type BusinessLineList,
  type CreateDealInput,
  type DealDetail,
  type DealStage,
  type DealSummary,
  type PipelineColumn,
  type PipelineResponse,
  type UpdateDealInput,
} from "@/features/deals/types"
import { useToast } from "@/hooks/use-toast"
import { ApiError } from "@/lib/api"

/** Clave por filtros: el tablero filtrado y el completo no comparten caché. */
export function pipelineQueryKey(filters: PipelineFilters = {}) {
  return [...PIPELINE_QUERY_KEY, filters] as const
}

export function dealQueryKey(id: string | undefined) {
  return [DEAL_QUERY_ROOT, id ?? "missing"] as const
}

export function usePipeline(filters: PipelineFilters = {}) {
  const query = useQuery<PipelineResponse>({
    queryKey: pipelineQueryKey(filters),
    queryFn: ({ signal }) => fetchPipeline(filters, signal),
  })

  return {
    ...query,
    notFound: query.error instanceof ApiError && query.error.status === 404,
    unauthorized: query.error instanceof ApiError && query.error.isUnauthorized,
  }
}

export function useDeal(id: string | undefined) {
  const query = useQuery<DealDetail>({
    queryKey: dealQueryKey(id),
    queryFn: ({ signal }) => fetchDeal(id as string, signal),
    enabled: Boolean(id),
  })

  return {
    ...query,
    notFound: query.error instanceof ApiError && query.error.status === 404,
    unauthorized: query.error instanceof ApiError && query.error.isUnauthorized,
  }
}

/** Catálogo de líneas para el alta y para agrupar el tablero. */
export function useBusinessLines(enabled = true) {
  return useQuery<BusinessLineList>({
    queryKey: BUSINESS_LINES_QUERY_KEY,
    queryFn: ({ signal }) => fetchBusinessLines(signal),
    staleTime: 5 * 60_000,
    enabled,
  })
}

export function useCreateDeal() {
  const queryClient = useQueryClient()

  return useMutation<DealSummary, unknown, CreateDealInput>({
    mutationFn: (input) => createDeal(input),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: PIPELINE_QUERY_KEY }),
  })
}

/**
 * Recoloca una tarjeta en la caché del tablero y recalcula `count` y
 * `value_by_currency` con los `items` que quedan. Es la vista optimista del
 * cambio de etapa: el `PATCH` sigue siendo la fuente de verdad y `onSettled`
 * vuelve a pedir el pipeline.
 */
export function moveDealInPipeline(
  pipeline: PipelineResponse,
  id: string,
  stage: DealStage,
  lostReason?: string
): PipelineResponse {
  const moved = pipeline.columns
    .flatMap((column) => column.items)
    .find((item) => item.id === id)

  if (!moved) return pipeline

  const withoutDeal = pipeline.columns.map((column) => {
    const items = column.items.filter((item) => item.id !== id)
    return items.length === column.items.length ? column : { ...column, items }
  })

  const nextDeal: DealSummary = {
    ...moved,
    stage,
    lost_reason: stage === "lost" ? (lostReason ?? moved.lost_reason) : null,
    closed_at:
      stage === "won" || stage === "lost"
        ? (moved.closed_at ?? new Date().toISOString())
        : null,
  }

  const withTarget = withoutDeal.some((column) => column.stage === stage)
    ? withoutDeal.map((column) =>
        column.stage === stage
          ? { ...column, items: [...column.items, nextDeal] }
          : column
      )
    : [
        ...withoutDeal,
        { stage, count: 0, value_by_currency: {}, items: [nextDeal] },
      ]

  return {
    columns: withTarget.map(
      (column): PipelineColumn => ({
        ...column,
        count: column.items.length,
        value_by_currency: sumByCurrency(column.items),
      })
    ),
  }
}

type MoveDealVariables = {
  id: string
  stage: DealStage
  lost_reason?: string
}

/**
 * `PATCH /api/deals/:id` con cambio de etapa.
 *
 * - La tarjeta se mueve en el acto (`onMutate`); si el servidor rechaza (por
 *   ejemplo `422` al mover a `lost` sin motivo), `onError` restaura la copia.
 * - Al terminar se invalida el pipeline **y** la ficha, que también pinta la
 *   etapa: no hay dos verdades.
 * - A `lost` solo viaja `lost_reason`; el resto de campos no se tocan, así que
 *   mover no reescribe la oportunidad ni inventa campos que el backend
 *   rechazaría.
 */
export function useMoveDeal() {
  const queryClient = useQueryClient()
  const { toast } = useToast()
  const { t } = useTranslation()

  return useMutation<DealSummary, unknown, MoveDealVariables, { snapshots: Array<[readonly unknown[], PipelineResponse | undefined]> }>({
    mutationFn: ({ id, stage, lost_reason }) => {
      const input: UpdateDealInput = { stage }
      if (stage === "lost") input.lost_reason = lost_reason
      return updateDeal(id, input)
    },
    onMutate: async ({ id, stage, lost_reason }) => {
      await queryClient.cancelQueries({ queryKey: PIPELINE_QUERY_KEY })

      const snapshots = queryClient.getQueriesData<PipelineResponse>({
        queryKey: PIPELINE_QUERY_KEY,
      })

      queryClient.setQueriesData<PipelineResponse>(
        { queryKey: PIPELINE_QUERY_KEY },
        (current) =>
          current ? moveDealInPipeline(current, id, stage, lost_reason) : current
      )

      return { snapshots }
    },
    onError: (error, _variables, context) => {
      for (const [key, data] of context?.snapshots ?? []) {
        queryClient.setQueryData(key, data)
      }
      const isRuleViolation =
        error instanceof ApiError && (error.status === 422 || error.code === "rule_violation")
      toast({
        variant: "destructive",
        title: t("pipeline.errors.moveTitle"),
        description: isRuleViolation
          ? t("pipeline.errors.moveRuleViolation")
          : t("pipeline.errors.moveDescription"),
      })
    },
    onSettled: (_data, _error, { id }) => {
      void queryClient.invalidateQueries({ queryKey: PIPELINE_QUERY_KEY })
      void queryClient.invalidateQueries({ queryKey: [DEAL_QUERY_ROOT, id] })
    },
  })
}
