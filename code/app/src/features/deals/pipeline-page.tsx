import { AlertTriangleIcon, KanbanIcon, PlusIcon, RefreshCwIcon } from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"

import { EmptyState } from "@/components/empty-state"
import { PageHeader } from "@/components/page-header"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Skeleton } from "@/components/ui/skeleton"
import { DealCard } from "@/features/deals/deal-card"
import { DealFormDialog } from "@/features/deals/deal-form-dialog"
import { LostReasonDialog } from "@/features/deals/lost-reason-dialog"
import { formatMoney, sumByCurrency } from "@/features/deals/money"
import {
  DEAL_STAGES,
  type DealBusinessLineRef,
  type DealStage,
  type DealSummary,
  type PipelineColumn,
} from "@/features/deals/types"
import { useMoveDeal, usePipeline } from "@/features/deals/use-deals"
import { cn } from "@/lib/utils"

/**
 * `/pipeline` — tablero de oportunidades (F5).
 *
 * Lo que la pantalla no hace:
 * - **No recalcula las sumas de la API**: `value_by_currency` llega calculado.
 *   Solo la vista optimista de un movimiento reintenta la suma, y lo hace con
 *   decimales exactos (`money.ts`), nunca con floats.
 * - **No inventa un cierre**: `closed_at` lo fija el backend; mover a `won` o
 *   `lost` es un `PATCH {stage}` y nada más.
 * - **No mueve a `lost` sin motivo**: arrastrar o elegir «Perdida» abre el
 *   diálogo obligatorio de `lost_reason`; sin él no sale ninguna petición.
 *
 * El tablero se puede agrupar por línea de negocio (una fila de seis columnas
 * por línea). El progreso se anuncia en una región `aria-live` y cada tarjeta
 * ofrece un `<select>` de etapa para teclado, además del arrastre.
 */
const EMPTY_COLUMN: PipelineColumn = {
  stage: "new",
  count: 0,
  value_by_currency: {},
  items: [],
}

function orderedColumns(columns: PipelineColumn[]): PipelineColumn[] {
  return DEAL_STAGES.map(
    (stage) =>
      columns.find((column) => column.stage === stage) ?? {
        ...EMPTY_COLUMN,
        stage,
      }
  )
}

function groupByBusinessLine(columns: PipelineColumn[]) {
  const unknownLine: DealBusinessLineRef = { id: "__none__", name: "", color: "" }
  const groups = new Map<
    string,
    { line: DealBusinessLineRef; items: DealSummary[] }
  >()

  for (const column of columns) {
    for (const item of column.items) {
      const line = item.business_line ?? unknownLine
      const group = groups.get(line.id)
      if (group) {
        group.items.push(item)
      } else {
        groups.set(line.id, { line, items: [item] })
      }
    }
  }

  return [...groups.values()].map(({ line, items }) => ({
    line,
    columns: orderedColumns(
      DEAL_STAGES.map((stage) => {
        const stageItems = items.filter((item) => item.stage === stage)
        return {
          stage,
          count: stageItems.length,
          value_by_currency: sumByCurrency(stageItems),
          items: stageItems,
        }
      })
    ),
  }))
}

function findDeal(columns: PipelineColumn[], id: string | null) {
  if (!id) return null
  for (const column of columns) {
    const found = column.items.find((item) => item.id === id)
    if (found) return found
  }
  return null
}

function PipelineSkeleton() {
  return (
    <div className="flex w-full gap-3 overflow-hidden" aria-busy="true">
      {DEAL_STAGES.map((stage) => (
        <div
          key={stage}
          className="flex min-h-[22rem] min-w-56 flex-1 basis-0 flex-col rounded-lg border bg-card"
        >
          <div className="border-b px-3 py-2.5">
            <Skeleton className="h-4 w-24" />
          </div>
          <div className="space-y-2 p-2">
            <Skeleton className="h-24 w-full" />
            <Skeleton className="h-24 w-full" />
          </div>
        </div>
      ))}
    </div>
  )
}

type ColumnProps = {
  column: PipelineColumn
  onMove: (deal: DealSummary, stage: DealStage) => void
  onDragStart: (deal: DealSummary) => void
  onDragEnd: () => void
  onDropOnStage: (stage: DealStage) => void
  onDragOverStage: (stage: DealStage | null) => void
  isDropTarget: boolean
  dragActive: boolean
  showBusinessLine: boolean
  headingLevel?: 2 | 3
}

function PipelineColumnView({
  column,
  onMove,
  onDragStart,
  onDragEnd,
  onDropOnStage,
  onDragOverStage,
  isDropTarget,
  dragActive,
  showBusinessLine,
  headingLevel = 2,
}: ColumnProps) {
  const { t, i18n } = useTranslation()
  const headingId = `pipeline-stage-${column.stage}`
  const totals = Object.entries(column.value_by_currency)
  const Heading = headingLevel === 3 ? "h3" : "h2"

  return (
    <section
      aria-labelledby={headingId}
      data-testid={`pipeline-column-${column.stage}`}
      className={cn(
        "flex min-h-[22rem] min-w-56 flex-1 basis-0 flex-col rounded-lg border bg-muted/20 transition-colors",
        isDropTarget && "border-ring bg-accent/40"
      )}
      onDragOver={(event) => {
        if (!dragActive) return
        event.preventDefault()
        event.dataTransfer.dropEffect = "move"
        onDragOverStage(column.stage)
      }}
      onDragLeave={(event) => {
        if (!dragActive) return
        if (event.currentTarget.contains(event.relatedTarget as Node | null)) return
        onDragOverStage(null)
      }}
      onDrop={(event) => {
        if (!dragActive) return
        event.preventDefault()
        onDropOnStage(column.stage)
      }}
    >
      <header className="flex items-center justify-between gap-2 border-b px-3 py-2.5">
        <Heading id={headingId} className="truncate text-sm font-medium">
          {t(`pipeline.stages.${column.stage}`)}
        </Heading>
        <Badge variant="secondary" className="tabular-nums">
          {column.count}
        </Badge>
      </header>

      {totals.length > 0 ? (
        <dl
          aria-label={t("pipeline.column.value")}
          className="flex flex-wrap gap-x-3 gap-y-0.5 border-b px-3 py-1.5 text-xs text-muted-foreground"
        >
          {totals.map(([currency, value]) => (
            <div key={currency} className="flex items-baseline gap-1">
              <dt className="sr-only">{currency}</dt>
              <dd className="tabular-nums">
                {formatMoney(value, currency, i18n.language) ?? `${value} ${currency}`}
              </dd>
            </div>
          ))}
        </dl>
      ) : null}

      <div
        role="list"
        aria-label={t(`pipeline.stages.${column.stage}`)}
        className="flex-1 space-y-2 overflow-y-auto p-2"
      >
        {column.items.map((deal) => (
          <div role="listitem" key={deal.id}>
            <DealCard
              deal={deal}
              onMove={onMove}
              onDragStart={onDragStart}
              onDragEnd={onDragEnd}
              showBusinessLine={showBusinessLine}
            />
          </div>
        ))}
      </div>

      {column.count === 0 ? (
        <p className="px-4 pb-4 text-center text-xs text-muted-foreground">
          {t("pipeline.emptyColumn")}
        </p>
      ) : null}
    </section>
  )
}

export default function PipelinePage() {
  const { t } = useTranslation()
  const pipeline = usePipeline()
  const moveDeal = useMoveDeal()

  const [createOpen, setCreateOpen] = React.useState(false)
  const [pendingLost, setPendingLost] = React.useState<DealSummary | null>(null)
  const [draggingId, setDraggingId] = React.useState<string | null>(null)
  const [dropStage, setDropStage] = React.useState<DealStage | null>(null)
  const [groupedByLine, setGroupedByLine] = React.useState(false)
  const [announcement, setAnnouncement] = React.useState("")

  const columns = React.useMemo(
    () => orderedColumns(pipeline.data?.columns ?? []),
    [pipeline.data]
  )
  const totalDeals = React.useMemo(
    () => columns.reduce((total, column) => total + column.items.length, 0),
    [columns]
  )
  const groups = React.useMemo(
    () => (groupedByLine ? groupByBusinessLine(columns) : []),
    [groupedByLine, columns]
  )

  const announceMove = React.useCallback(
    (deal: DealSummary, stage: DealStage) => {
      setAnnouncement(
        t("pipeline.card.moved", {
          title: deal.title,
          stage: t(`pipeline.stages.${stage}`),
        })
      )
    },
    [t]
  )

  const requestMove = React.useCallback(
    (deal: DealSummary, stage: DealStage) => {
      if (stage === deal.stage) return
      if (stage === "lost") {
        setPendingLost(deal)
        return
      }
      announceMove(deal, stage)
      moveDeal.mutate({ id: deal.id, stage })
    },
    [announceMove, moveDeal]
  )

  const confirmLost = React.useCallback(
    (reason: string) => {
      if (!pendingLost) return
      const deal = pendingLost
      announceMove(deal, "lost")
      moveDeal.mutate(
        { id: deal.id, stage: "lost", lost_reason: reason },
        {
          onSuccess: () => setPendingLost(null),
          onError: () => setPendingLost(null),
        }
      )
    },
    [announceMove, moveDeal, pendingLost]
  )

  const handleDrop = React.useCallback(
    (stage: DealStage) => {
      const deal = findDeal(columns, draggingId)
      setDraggingId(null)
      setDropStage(null)
      if (deal) requestMove(deal, stage)
    },
    [columns, draggingId, requestMove]
  )

  const board = (
    boardColumns: PipelineColumn[],
    showBusinessLine: boolean,
    headingLevel: 2 | 3 = 2
  ) => (
    <div className="flex w-full gap-3 overflow-x-auto pb-2">
      {boardColumns.map((column) => (
        <PipelineColumnView
          key={column.stage}
          column={column}
          onMove={requestMove}
          onDragStart={(deal) => setDraggingId(deal.id)}
          onDragEnd={() => {
            setDraggingId(null)
            setDropStage(null)
          }}
          onDropOnStage={handleDrop}
          onDragOverStage={setDropStage}
          isDropTarget={draggingId !== null && dropStage === column.stage}
          dragActive={draggingId !== null}
          showBusinessLine={showBusinessLine}
          headingLevel={headingLevel}
        />
      ))}
    </div>
  )

  let content: React.ReactNode = null

  if (pipeline.isLoading) {
    content = <PipelineSkeleton />
  } else if (pipeline.isError) {
    const notAvailable = pipeline.notFound
    content = (
      <EmptyState
        icon={AlertTriangleIcon}
        title={
          notAvailable
            ? t("pipeline.error.notAvailableTitle")
            : t("pipeline.error.title")
        }
        description={
          notAvailable
            ? t("pipeline.error.notAvailableDescription")
            : t("pipeline.error.description")
        }
        action={
          <Button variant="outline" size="sm" onClick={() => void pipeline.refetch()}>
            <RefreshCwIcon aria-hidden="true" />
            {t("pipeline.error.retry")}
          </Button>
        }
      />
    )
  } else if (totalDeals === 0) {
    content = (
      <EmptyState
        icon={KanbanIcon}
        title={t("pipeline.emptyTitle")}
        description={t("pipeline.empty")}
        action={
          <Button size="sm" onClick={() => setCreateOpen(true)}>
            <PlusIcon aria-hidden="true" />
            {t("pipeline.actions.create")}
          </Button>
        }
      />
    )
  } else if (groupedByLine) {
    content = (
      <div className="space-y-6">
        {groups.map((group) => (
          <section
            key={group.line.id}
            aria-label={group.line.name || t("pipeline.card.noBusinessLine")}
            className="space-y-2"
          >
            <h2 className="flex items-center gap-2 text-sm font-semibold">
              {group.line.color ? (
                <span
                  aria-hidden="true"
                  className="size-2.5 rounded-full"
                  style={{ backgroundColor: group.line.color }}
                />
              ) : null}
              {group.line.name || t("pipeline.card.noBusinessLine")}
            </h2>
            {board(group.columns, false, 3)}
          </section>
        ))}
      </div>
    )
  } else {
    content = board(columns, true)
  }

  return (
    <div className="w-full space-y-6">
      <PageHeader
        title={t("pipeline.title")}
        description={t("pipeline.description")}
        actions={
          <div className="flex flex-wrap items-center gap-3">
            <label className="flex items-center gap-2 text-sm text-muted-foreground">
              <input
                type="checkbox"
                className="size-4 accent-primary"
                checked={groupedByLine}
                disabled={totalDeals === 0}
                onChange={(event) => setGroupedByLine(event.target.checked)}
              />
              {t("pipeline.groupByLine")}
            </label>
            <Button size="sm" onClick={() => setCreateOpen(true)}>
              <PlusIcon aria-hidden="true" />
              {t("pipeline.actions.create")}
            </Button>
          </div>
        }
      />

      <p className="sr-only" role="status" aria-live="polite">
        {announcement}
      </p>

      {content}

      <DealFormDialog open={createOpen} onOpenChange={setCreateOpen} />
      <LostReasonDialog
        deal={pendingLost}
        open={pendingLost !== null}
        onOpenChange={(open) => {
          if (!open) setPendingLost(null)
        }}
        onConfirm={confirmLost}
        pending={moveDeal.isPending}
      />
    </div>
  )
}
