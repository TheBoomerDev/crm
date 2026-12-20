import { AlertCircleIcon, CalendarClockIcon } from "lucide-react"
import type { KeyboardEvent } from "react"
import { useTranslation } from "react-i18next"
import { Link } from "react-router-dom"

import { Badge } from "@/components/ui/badge"
import { formatMoney } from "@/features/deals/money"
import {
  ACTIVE_DEAL_STAGES,
  DEAL_STAGES,
  type DealStage,
  type DealSummary,
} from "@/features/deals/types"
import { formatDay } from "@/lib/dates"
import { cn } from "@/lib/utils"

type DealCardProps = {
  deal: DealSummary
  onMove: (deal: DealSummary, stage: DealStage) => void
  onDragStart: (deal: DealSummary) => void
  onDragEnd: () => void
  showBusinessLine?: boolean
}

const MOVE_SELECT_CLASS =
  "h-7 w-full min-w-0 rounded-md border border-input bg-transparent px-1.5 text-xs text-muted-foreground shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"

function isOverdue(iso: string | null) {
  if (!iso) return false
  const at = Date.parse(iso)
  return Number.isFinite(at) && at < Date.now()
}

/**
 * Tarjeta del tablero.
 *
 * Dos caminos para mover la etapa, y los dos son reales:
 *
 * 1. **Ratón**: la tarjeta es `draggable`; la columna recibe el `drop`.
 * 2. **Teclado**: el `<select>` del pie cambia de etapa con las flechas y
 *    `Enter` — el mismo `PATCH` que el arrastre. Además, con la tarjeta
 *    enfocada, `Alt+←/→` recorre las etapas vivas (nunca salta a `lost`).
 *
 * El valor y la próxima acción se leen tal cual vienen: no se inventan ceros ni
 * una acción que no existe; si no hay ninguna, se dice con un aviso.
 */
export function DealCard({
  deal,
  onMove,
  onDragStart,
  onDragEnd,
  showBusinessLine = true,
}: DealCardProps) {
  const { t, i18n } = useTranslation()

  const company = deal.company ?? null
  const businessLine = deal.business_line ?? null
  const amount = formatMoney(deal.value, deal.currency, i18n.language)
  const closeDate = formatDay(deal.expected_close_date, i18n.language)
  const nextDue = deal.next_action
    ? formatDay(deal.next_action.due_at, i18n.language)
    : null
  const overdue = deal.next_action ? isOverdue(deal.next_action.due_at) : false

  const moveTo = (stage: DealStage) => {
    if (stage !== deal.stage) onMove(deal, stage)
  }

  const handleKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (!event.altKey || event.target !== event.currentTarget) return
    if (event.key !== "ArrowRight" && event.key !== "ArrowLeft") return

    const index = (ACTIVE_DEAL_STAGES as readonly DealStage[]).indexOf(deal.stage)
    if (index === -1) return

    const nextIndex =
      event.key === "ArrowRight"
        ? Math.min(index + 1, ACTIVE_DEAL_STAGES.length - 1)
        : Math.max(index - 1, 0)
    const nextStage = ACTIVE_DEAL_STAGES[nextIndex]
    if (nextStage && nextStage !== deal.stage) {
      event.preventDefault()
      moveTo(nextStage)
    }
  }

  return (
    <article
      tabIndex={0}
      draggable
      aria-label={t("pipeline.card.aria", {
        title: deal.title,
        company: company?.name ?? t("pipeline.card.noCompany"),
      })}
      data-testid={`deal-card-${deal.id}`}
      className={cn(
        "group/card cursor-grab space-y-2 rounded-md border bg-background p-2.5 shadow-xs transition-colors",
        "hover:border-ring/60 focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/40 focus-visible:outline-none",
        "active:cursor-grabbing"
      )}
      onDragStart={(event) => {
        event.dataTransfer.effectAllowed = "move"
        event.dataTransfer.setData("text/plain", deal.id)
        onDragStart(deal)
      }}
      onDragEnd={onDragEnd}
      onKeyDown={handleKeyDown}
    >
      <div className="flex items-start justify-between gap-2">
        <Link
          to={`/pipeline/${deal.id}`}
          className="rounded-sm text-sm leading-snug font-medium underline-offset-2 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
        >
          {deal.title}
        </Link>
        {amount ? (
          <span className="shrink-0 text-xs font-medium tabular-nums">{amount}</span>
        ) : null}
      </div>

      <div className="space-y-0.5">
        {company ? (
          <Link
            to={`/companies/${company.id}`}
            className="block truncate rounded-sm text-xs text-muted-foreground underline-offset-2 outline-none hover:text-foreground hover:underline focus-visible:ring-2 focus-visible:ring-ring"
          >
            {company.name}
          </Link>
        ) : (
          <p className="truncate text-xs text-muted-foreground">
            {t("pipeline.card.noCompany")}
          </p>
        )}
        {showBusinessLine && businessLine ? (
          <p className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
            <span
              aria-hidden="true"
              className="size-2 shrink-0 rounded-full"
              style={{ backgroundColor: businessLine.color }}
            />
            <span className="truncate">{businessLine.name}</span>
          </p>
        ) : null}
      </div>

      <div className="flex flex-wrap items-center gap-1.5">
        {deal.probability != null ? (
          <Badge variant="outline" className="tabular-nums">
            {t("pipeline.card.probability", { value: deal.probability })}
          </Badge>
        ) : null}
        {closeDate ? (
          <Badge variant="ghost" className="text-muted-foreground">
            <CalendarClockIcon aria-hidden="true" />
            {closeDate}
          </Badge>
        ) : null}
      </div>

      {deal.next_action ? (
        <div
          className={cn(
            "rounded-sm border px-2 py-1.5 text-xs",
            overdue
              ? "border-destructive/40 bg-destructive/5 text-destructive"
              : "bg-muted/40 text-muted-foreground"
          )}
        >
          <p className="line-clamp-2 font-medium text-foreground">
            {deal.next_action.title}
          </p>
          <p className="flex flex-wrap items-center gap-1">
            {overdue ? (
              <span className="font-medium">{t("pipeline.card.overdue")}</span>
            ) : null}
            {nextDue ? <span>{nextDue}</span> : null}
          </p>
        </div>
      ) : (
        <p className="flex items-center gap-1.5 rounded-sm border border-dashed px-2 py-1.5 text-xs text-muted-foreground">
          <AlertCircleIcon className="size-3.5 shrink-0" aria-hidden="true" />
          {t("pipeline.card.noNextAction")}
        </p>
      )}

      {deal.stage === "lost" && deal.lost_reason ? (
        <p className="text-xs text-muted-foreground">
          <span className="font-medium">{t("pipeline.card.lostReason")}: </span>
          {deal.lost_reason}
        </p>
      ) : null}

      <label className="sr-only" htmlFor={`deal-move-${deal.id}`}>
        {t("pipeline.card.moveTo")}
      </label>
      <select
        id={`deal-move-${deal.id}`}
        className={MOVE_SELECT_CLASS}
        value={deal.stage}
        onChange={(event) => moveTo(event.target.value as DealStage)}
      >
        {DEAL_STAGES.map((stage) => (
          <option key={stage} value={stage}>
            {t(`pipeline.stages.${stage}`)}
          </option>
        ))}
      </select>
    </article>
  )
}
