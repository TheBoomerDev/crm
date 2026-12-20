import { parseISO } from "date-fns"
import {
  AlertCircleIcon,
  ArrowLeftIcon,
  BuildingIcon,
  CalendarClockIcon,
  ClipboardListIcon,
  HistoryIcon,
  RefreshCwIcon,
} from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"
import { Link, useParams } from "react-router-dom"

import { EmptyState } from "@/components/empty-state"
import { PageHeader } from "@/components/page-header"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Skeleton } from "@/components/ui/skeleton"
import type { ActivitySummary } from "@/features/activities/types"
import { formatMoney } from "@/features/deals/money"
import {
  isDealStage,
  type DealDetail,
  type DealNextActionRef,
  type DealStageEvent,
  type DealSummary,
} from "@/features/deals/types"
import { useDeal } from "@/features/deals/use-deals"
import { formatDay } from "@/lib/dates"
import { cn } from "@/lib/utils"

/**
 * Ficha de oportunidad (`GET /api/deals/:id`).
 *
 * Página **reusable**: la monta el router en la ruta que decida el producto
 * (por ejemplo `/pipeline/:id`) sin acoplarse a un layout concreto. Lee el `id`
 * de la URL, pide `{deal, activities, stage_history}` y pinta tres bloques:
 *
 * 1. Resumen (importe, probabilidad, cierre, origen, notas y próxima acción).
 * 2. Historial de etapas, tal y como lo devuelve `events` (append-only).
 * 3. Actividades abiertas/recientes del deal.
 *
 * El historial no se reinterpreta: una transición sin `from` (la etapa inicial)
 * se pinta como entrada a `to`, no como un cambio inventado.
 */

function formatMoment(iso: string, language: string) {
  const date = parseISO(iso)
  if (Number.isNaN(date.getTime())) return null
  return new Intl.DateTimeFormat(language, {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(date)
}

function isOverdue(iso: string | null) {
  if (!iso) return false
  const at = Date.parse(iso)
  return Number.isFinite(at) && at < Date.now()
}

function DetailSkeleton() {
  return (
    <div className="space-y-6" aria-busy="true">
      <Skeleton className="h-4 w-28" />
      <Skeleton className="h-8 w-80" />
      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
        {Array.from({ length: 4 }, (_, index) => (
          <Skeleton key={index} className="h-20 w-full" />
        ))}
      </div>
      <Skeleton className="h-24 w-full" />
      <Skeleton className="h-40 w-full" />
    </div>
  )
}

function Field({ label, value }: { label: string; value: React.ReactNode }) {
  return (
    <div className="rounded-lg border bg-card px-3 py-2">
      <p className="text-xs text-muted-foreground">{label}</p>
      <p className="text-sm font-medium tabular-nums">{value}</p>
    </div>
  )
}

function StageBadge({ stage }: { stage: DealSummary["stage"] }) {
  const { t } = useTranslation()
  return (
    <Badge
      variant={
        stage === "won" ? "default" : stage === "lost" ? "destructive" : "secondary"
      }
    >
      {t(`pipeline.stages.${stage}`)}
    </Badge>
  )
}

function StageHistory({ events }: { events: DealStageEvent[] }) {
  const { t, i18n } = useTranslation()
  const ordered = React.useMemo(
    () => [...events].sort((left, right) => right.at.localeCompare(left.at)),
    [events]
  )

  const label = (value: string | null) =>
    value && isDealStage(value) ? t(`pipeline.stages.${value}`) : (value ?? "—")

  return (
    <section className="space-y-2" aria-labelledby="deal-history-heading">
      <h2 id="deal-history-heading" className="flex items-center gap-2 text-sm font-semibold">
        <HistoryIcon className="size-4 text-muted-foreground" aria-hidden="true" />
        {t("pipeline.detail.history.title")}
      </h2>

      {ordered.length === 0 ? (
        <p className="text-sm text-muted-foreground">
          {t("pipeline.detail.history.empty")}
        </p>
      ) : (
        <ol className="space-y-2 border-l pl-4">
          {ordered.map((event) => (
            <li key={event.id} className="relative text-sm">
              <span
                aria-hidden="true"
                className="absolute top-1.5 -left-[1.32rem] size-2 rounded-full bg-border"
              />
              <p className="flex flex-wrap items-center gap-1.5">
                {event.from ? (
                  <>
                    <span className="text-muted-foreground">{label(event.from)}</span>
                    <span aria-hidden="true" className="text-muted-foreground">
                      →
                    </span>
                  </>
                ) : null}
                <span className="font-medium">{label(event.to)}</span>
              </p>
              <p className="text-xs text-muted-foreground">
                {formatMoment(event.at, i18n.language) ?? event.at}
              </p>
            </li>
          ))}
        </ol>
      )}
    </section>
  )
}

function ActivityRow({ activity }: { activity: ActivitySummary }) {
  const { t, i18n } = useTranslation()
  const at = activity.due_at ?? activity.occurred_at
  const when = at ? formatMoment(at, i18n.language) : null

  return (
    <li className="flex flex-wrap items-start justify-between gap-2 rounded-md border bg-card px-3 py-2">
      <div className="min-w-0 space-y-0.5">
        <p className="truncate text-sm font-medium">{activity.title}</p>
        <p className="text-xs text-muted-foreground">
          {t(`activities:types.${activity.type}`)}
          {when ? ` · ${when}` : ""}
        </p>
      </div>
      <Badge
        variant={
          activity.status === "done"
            ? "secondary"
            : activity.status === "cancelled"
              ? "outline"
              : "default"
        }
      >
        {t(`activities:status.${activity.status}`)}
      </Badge>
    </li>
  )
}

export function DealDetailPage() {
  const { t } = useTranslation()
  const { id } = useParams<{ id: string }>()
  const query = useDeal(id)

  const backLink = (
    <Link
      to="/pipeline"
      className="inline-flex items-center gap-1.5 rounded-sm text-sm text-muted-foreground underline-offset-2 outline-none hover:text-foreground hover:underline focus-visible:ring-2 focus-visible:ring-ring"
    >
      <ArrowLeftIcon className="size-4" aria-hidden="true" />
      {t("pipeline.detail.back")}
    </Link>
  )

  if (query.isLoading) {
    return (
      <div className="w-full space-y-6">
        {backLink}
        <DetailSkeleton />
      </div>
    )
  }

  if (query.isError || !query.data) {
    const notFound = query.notFound
    return (
      <div className="w-full space-y-6">
        {backLink}
        <EmptyState
          icon={AlertCircleIcon}
          title={
            notFound
              ? t("pipeline.detail.notFoundTitle")
              : t("pipeline.detail.errorTitle")
          }
          description={
            notFound
              ? t("pipeline.detail.notFoundDescription")
              : t("pipeline.detail.errorDescription")
          }
          action={
            notFound ? (
              <Button asChild variant="outline" size="sm">
                <Link to="/pipeline">{t("pipeline.detail.openBoard")}</Link>
              </Button>
            ) : (
              <Button variant="outline" size="sm" onClick={() => void query.refetch()}>
                <RefreshCwIcon aria-hidden="true" />
                {t("pipeline.error.retry")}
              </Button>
            )
          }
        />
      </div>
    )
  }

  return <DealDetailContent detail={query.data} backLink={backLink} />
}

/**
 * `GET /api/deals/:id` devuelve el `DealSummary` del documento, que no siempre
 * trae la referencia `next_action` que sí aplana el tablero. Cuando falta, se
 * deriva de las actividades abiertas que la propia ficha ya trae (tarea con
 * `due_at` más próximo): así nunca se afirma «sin próxima acción» si hay una.
 */
function nextOpenAction(activities: ActivitySummary[]): DealNextActionRef | null {
  const open = activities
    .filter(
      (activity) =>
        activity.kind === "task" && activity.status === "open" && activity.due_at
    )
    .sort((left, right) => (left.due_at as string).localeCompare(right.due_at as string))

  const first = open[0]
  return first ? { id: first.id, title: first.title, due_at: first.due_at } : null
}

function DealDetailContent({
  detail,
  backLink,
}: {
  detail: DealDetail
  backLink: React.ReactNode
}) {
  const { t, i18n } = useTranslation()
  const { deal, activities, stage_history: stageHistory } = detail

  const company = deal.company ?? null
  const businessLine = deal.business_line ?? null
  const amount = formatMoney(deal.value, deal.currency, i18n.language)
  const expectedClose = formatDay(deal.expected_close_date, i18n.language)
  const closedAt = deal.closed_at ? formatMoment(deal.closed_at, i18n.language) : null
  const created = formatMoment(deal.created_at, i18n.language)
  const updated = formatMoment(deal.updated_at, i18n.language)
  const nextAction = deal.next_action ?? nextOpenAction(activities)
  const nextActionDue = nextAction?.due_at
    ? formatMoment(nextAction.due_at, i18n.language)
    : null
  const nextActionOverdue = nextAction ? isOverdue(nextAction.due_at) : false

  return (
    <div className="w-full space-y-6">
      {backLink}

      <PageHeader
        title={deal.title}
        description={company?.name ?? t("pipeline.detail.noCompany")}
        actions={<StageBadge stage={deal.stage} />}
      />

      <div className="flex flex-wrap items-center gap-x-4 gap-y-2 text-sm">
        <Link
          to={`/companies/${deal.company_id}`}
          className="inline-flex items-center gap-1.5 rounded-sm underline-offset-2 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
        >
          <BuildingIcon className="size-4 text-muted-foreground" aria-hidden="true" />
          {t("pipeline.detail.openCompany")}
        </Link>
        {businessLine ? (
          <span className="flex items-center gap-1.5 text-muted-foreground">
            <span
              aria-hidden="true"
              className="size-2.5 rounded-full"
              style={{ backgroundColor: businessLine.color }}
            />
            {businessLine.name}
          </span>
        ) : null}
      </div>

      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <Field
          label={t("pipeline.detail.fields.value")}
          value={amount ?? t("pipeline.card.noValue")}
        />
        <Field
          label={t("pipeline.detail.fields.probability")}
          value={
            deal.probability != null
              ? t("pipeline.card.probability", { value: deal.probability })
              : "—"
          }
        />
        <Field
          label={t("pipeline.detail.fields.expectedClose")}
          value={expectedClose ?? "—"}
        />
        <Field
          label={t("pipeline.detail.fields.closedAt")}
          value={closedAt ?? "—"}
        />
        <Field
          label={t("pipeline.detail.fields.source")}
          value={deal.source ?? "—"}
        />
        <Field
          label={t("pipeline.detail.fields.created")}
          value={created ?? deal.created_at}
        />
        <Field
          label={t("pipeline.detail.fields.updated")}
          value={updated ?? deal.updated_at}
        />
      </div>

      <section
        aria-labelledby="deal-next-action-heading"
        className={cn(
          "rounded-lg border px-4 py-3",
          nextAction
            ? nextActionOverdue
              ? "border-destructive/40 bg-destructive/5"
              : "border-amber-500/40 bg-amber-500/5"
            : "border-dashed"
        )}
      >
        <h2
          id="deal-next-action-heading"
          className="flex items-center gap-1.5 text-xs font-medium tracking-wide text-muted-foreground uppercase"
        >
          <CalendarClockIcon className="size-3.5" aria-hidden="true" />
          {t("pipeline.detail.nextAction.title")}
        </h2>
        {nextAction ? (
          <>
            <p className="text-sm font-medium">{nextAction.title}</p>
            <p className="text-xs text-muted-foreground">
              {nextActionOverdue
                ? t("pipeline.card.overdue")
                : t("pipeline.detail.nextAction.due")}
              {nextActionDue ? ` · ${nextActionDue}` : ""}
            </p>
          </>
        ) : (
          <>
            <p className="text-sm font-medium">{t("pipeline.detail.nextAction.none")}</p>
            <p className="text-xs text-muted-foreground">
              {t("pipeline.detail.nextAction.noneDescription")}
            </p>
          </>
        )}
      </section>

      {deal.stage === "lost" && deal.lost_reason ? (
        <section
          aria-label={t("pipeline.detail.fields.lostReason")}
          className="rounded-lg border border-destructive/40 bg-destructive/5 px-4 py-3"
        >
          <p className="text-xs font-medium tracking-wide text-muted-foreground uppercase">
            {t("pipeline.detail.fields.lostReason")}
          </p>
          <p className="text-sm">{deal.lost_reason}</p>
        </section>
      ) : null}

      <section className="space-y-2" aria-labelledby="deal-notes-heading">
        <h2 id="deal-notes-heading" className="text-sm font-semibold">
          {t("pipeline.detail.notes.title")}
        </h2>
        {deal.notes ? (
          <p className="text-sm whitespace-pre-line text-muted-foreground">
            {deal.notes}
          </p>
        ) : (
          <p className="text-sm text-muted-foreground">
            {t("pipeline.detail.notes.empty")}
          </p>
        )}
      </section>

      <StageHistory events={stageHistory} />

      <section className="space-y-2" aria-labelledby="deal-activities-heading">
        <h2
          id="deal-activities-heading"
          className="flex items-center gap-2 text-sm font-semibold"
        >
          <ClipboardListIcon className="size-4 text-muted-foreground" aria-hidden="true" />
          {t("pipeline.detail.activities.title")}
        </h2>
        {activities.length === 0 ? (
          <p className="text-sm text-muted-foreground">
            {t("pipeline.detail.activities.empty")}
          </p>
        ) : (
          <ul className="space-y-2">
            {activities.map((activity) => (
              <ActivityRow key={activity.id} activity={activity} />
            ))}
          </ul>
        )}
      </section>
    </div>
  )
}

export default DealDetailPage
