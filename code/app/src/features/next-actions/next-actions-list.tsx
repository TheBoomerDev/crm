import {
  AlertTriangleIcon,
  CalendarClockIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronUpIcon,
  MoreHorizontalIcon,
} from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"
import { Link, useLocation } from "react-router-dom"

import { EmptyState } from "@/components/empty-state"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { Skeleton } from "@/components/ui/skeleton"
import { activityHref } from "@/features/dashboard/activity-param"
import {
  NEXT_ACTIONS_DEFAULT_HORIZON_DAYS,
  NEXT_ACTIONS_DEFAULT_LIMIT,
} from "@/features/next-actions/api"
import { formatDueParts, shiftDue } from "@/features/next-actions/dates"
import {
  groupNextActions,
  type NextActionGroup,
} from "@/features/next-actions/grouping"
import type {
  NextAction,
  NextActionPriority,
} from "@/features/next-actions/types"
import {
  useCompleteNextAction,
  useNextActions,
  useRescheduleNextAction,
} from "@/features/next-actions/use-next-actions"
import { cn } from "@/lib/utils"

/**
 * Lista de próximas acciones agrupada por urgencia (UI_UX §4, F4-07).
 *
 * Se monta en `/next` y, debajo del calendario, en el dashboard. Por defecto
 * cada sección enseña cinco filas y un enlace «ver el resto»; la pantalla
 * completa pasa `perGroupLimit={Infinity}` porque ahí el scroll es la página,
 * no la tarjeta.
 *
 * Lo que la fila **no** hace: preguntar. Completar es una pulsación y la fila
 * se va en el acto (mutación optimista); si el servidor falla, vuelve y un
 * toast lo explica. Reprogramar a mañana o a la próxima semana sale de un menú
 * y recoloca la fila en su sección sin recargar.
 */

const VISIBLE_PER_GROUP = 5

const PRIORITY_VARIANT: Record<
  NextActionPriority,
  React.ComponentProps<typeof Badge>["variant"]
> = {
  high: "destructive",
  normal: "secondary",
  low: "outline",
}

export type NextActionsListProps = {
  /** Ventana en días hacia delante (`horizon_days`); 30 por defecto. */
  horizonDays?: number
  /** Filas máximas pedidas a la API; 50 por defecto (máximo 200). */
  limit?: number
  className?: string
  /**
   * Filas visibles por sección antes del enlace «ver el resto». `Infinity`
   * desactiva el recorte (pantalla `/next`). Va como opcional junto a las tres
   * props del contrato: el dashboard no lo necesita.
   */
  perGroupLimit?: number
}

type RowHandlers = {
  onComplete: (id: string) => void
  onReschedule: (id: string, dueAt: string) => void
  completingId: string | undefined
}

type RowProps = RowHandlers & {
  action: NextAction
  language: string
}

function NextActionRow({
  action,
  language,
  onComplete,
  onReschedule,
  completingId,
}: RowProps) {
  const { t } = useTranslation()
  const location = useLocation()
  const due = formatDueParts(action.due_at, language)
  const overdue = action.overdue_days > 0
  const completeLabel = t("next-actions:row.complete", { title: action.title })

  return (
    <li
      data-testid={`next-action-${action.id}`}
      className={cn(
        "flex items-start gap-2 py-2",
        overdue && "border-l-2 border-l-destructive pl-2"
      )}
    >
      <Button
        type="button"
        size="icon-xs"
        variant="ghost"
        className="mt-0.5 rounded-full border border-border"
        aria-label={completeLabel}
        title={completeLabel}
        disabled={completingId === action.id}
        onClick={() => onComplete(action.id)}
      >
        <CheckIcon aria-hidden="true" />
      </Button>

      <div className="min-w-0 flex-1 space-y-0.5">
        {/*
          El título es un enlace real a `?activity=<id>` sobre la ruta actual
          (`/` o `/next?horizon=…`): se abre en otra pestaña, se copia y
          recargar en frío reabre la misma ficha. Completar y reprogramar
          siguen siendo botones: son acciones, no navegación.
        */}
        <p className="truncate text-sm font-medium">
          <Link
            to={activityHref(location.search, action.id)}
            title={action.title}
            data-testid={`next-action-open-${action.id}`}
            className="rounded-sm underline-offset-2 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
          >
            {action.title}
            <span className="sr-only"> · {t("next-actions:row.open")}</span>
          </Link>
        </p>
        <p className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-xs text-muted-foreground">
          <span>{t(`next-actions:type.${action.type}`)}</span>
          {action.company ? (
            <>
              <span aria-hidden="true">·</span>
              <Link
                to={`/companies/${action.company.id}`}
                className="max-w-48 truncate underline-offset-2 hover:text-foreground hover:underline"
              >
                {action.company.name}
              </Link>
            </>
          ) : null}
          {action.contact ? (
            <>
              <span aria-hidden="true">·</span>
              <span className="max-w-48 truncate">{action.contact.full_name}</span>
            </>
          ) : null}
        </p>

        {/*
          Fecha, retraso y prioridad van **bajo el título**, no a la derecha:
          en la columna lateral del dashboard (~320 px) el bloque de la derecha
          medía más que la fila entera y el `flex-1` del título se quedaba en
          0 px — el título desaparecía. Aquí la fila cede ancho al título y
          estos tres datos se envuelven cuando no caben.
        */}
        <p className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs">
          {due ? (
            <time
              dateTime={action.due_at}
              className="whitespace-nowrap tabular-nums text-muted-foreground"
            >
              {due.day} {due.time}
            </time>
          ) : null}

          {overdue ? (
            <span
              data-testid={`next-action-overdue-${action.id}`}
              className="font-medium whitespace-nowrap tabular-nums text-destructive"
            >
              {t("next-actions:row.overdue", { count: action.overdue_days })}
            </span>
          ) : null}

          <Badge
            variant={PRIORITY_VARIANT[action.priority]}
            className="text-[10px]"
          >
            {t(`next-actions:priority.${action.priority}`)}
          </Badge>
        </p>
      </div>

      <div className="flex shrink-0 items-center">
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              type="button"
              size="icon-xs"
              variant="ghost"
              aria-label={t("next-actions:row.reschedule", {
                title: action.title,
              })}
            >
              <MoreHorizontalIcon aria-hidden="true" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            <DropdownMenuItem
              onSelect={() => onReschedule(action.id, shiftDue(action.due_at, 1))}
            >
              {t("next-actions:actions.tomorrow")}
            </DropdownMenuItem>
            <DropdownMenuItem
              onSelect={() => onReschedule(action.id, shiftDue(action.due_at, 7))}
            >
              {t("next-actions:actions.nextWeek")}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    </li>
  )
}

type GroupProps = RowHandlers & {
  group: NextActionGroup
  language: string
  perGroupLimit: number
}

function GroupSection({
  group,
  language,
  perGroupLimit,
  ...handlers
}: GroupProps) {
  const { t } = useTranslation()
  const [expanded, setExpanded] = React.useState(false)
  const { bucket, actions } = group
  const headingId = `next-actions-heading-${bucket}`
  const visible = expanded ? actions : actions.slice(0, perGroupLimit)
  const hidden = actions.length - visible.length

  return (
    <section
      aria-labelledby={headingId}
      data-testid={`next-actions-group-${bucket}`}
      className="space-y-1"
    >
      <div className="flex items-baseline justify-between gap-2 border-b pb-1">
        <h3
          id={headingId}
          className={cn(
            "text-sm font-semibold",
            bucket === "overdue" && "text-destructive"
          )}
        >
          {t(`next-actions:buckets.${bucket}`)}
        </h3>
        <span
          data-testid={`next-actions-count-${bucket}`}
          className="text-xs tabular-nums text-muted-foreground"
        >
          {t("next-actions:group.count", { count: actions.length })}
        </span>
      </div>

      <ul className="divide-y">
        {visible.map((action) => (
          <NextActionRow key={action.id} action={action} language={language} {...handlers} />
        ))}
      </ul>

      {hidden > 0 || expanded ? (
        <Button
          type="button"
          variant="ghost"
          size="xs"
          aria-expanded={expanded}
          onClick={() => setExpanded((current) => !current)}
        >
          {expanded ? (
            <ChevronUpIcon aria-hidden="true" />
          ) : (
            <ChevronDownIcon aria-hidden="true" />
          )}
          {expanded
            ? t("next-actions:group.showLess")
            : t("next-actions:group.showAll", { count: hidden })}
        </Button>
      ) : null}
    </section>
  )
}

function ListSkeleton() {
  const { t } = useTranslation()

  return (
    <div role="status" aria-live="polite" className="space-y-2">
      <span className="sr-only">{t("next-actions:loading")}</span>
      {Array.from({ length: VISIBLE_PER_GROUP }, (_, index) => (
        <Skeleton key={index} className="h-11 w-full" />
      ))}
    </div>
  )
}

export function NextActionsList({
  horizonDays = NEXT_ACTIONS_DEFAULT_HORIZON_DAYS,
  limit = NEXT_ACTIONS_DEFAULT_LIMIT,
  className,
  perGroupLimit = VISIBLE_PER_GROUP,
}: NextActionsListProps) {
  const { t, i18n } = useTranslation()
  const language = i18n.resolvedLanguage ?? i18n.language ?? "en"

  const query = useNextActions({ horizonDays, limit })
  const complete = useCompleteNextAction()
  const reschedule = useRescheduleNextAction()

  const actions = query.data ?? []
  const groups = React.useMemo(() => groupNextActions(actions), [actions])
  const isEmpty = query.isSuccess && groups.length === 0

  const completingId =
    complete.isPending && typeof complete.variables === "string"
      ? complete.variables
      : undefined

  const handlers: RowHandlers = {
    completingId,
    onComplete: (id) => complete.mutate(id),
    onReschedule: (id, dueAt) => reschedule.mutate({ id, dueAt }),
  }

  return (
    <section
      aria-label={t("next-actions:listLabel")}
      aria-busy={query.isPending}
      data-testid="next-actions-list"
      className={cn("space-y-4", className)}
    >
      {query.isPending ? <ListSkeleton /> : null}

      {query.isError ? (
        <div
          role="alert"
          data-testid="next-actions-error"
          className="flex flex-col items-center gap-3 rounded-lg border border-dashed px-6 py-12 text-center"
        >
          <span className="flex size-10 items-center justify-center rounded-full bg-destructive/10 text-destructive">
            <AlertTriangleIcon className="size-5" aria-hidden="true" />
          </span>
          <div className="space-y-1">
            <p className="text-sm font-medium">{t("next-actions:error.title")}</p>
            <p className="mx-auto max-w-sm text-sm text-muted-foreground">
              {query.unauthorized
                ? t("next-actions:error.unauthorized")
                : t("next-actions:error.description")}
            </p>
          </div>
          {query.unauthorized ? null : (
            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={query.isFetching}
              onClick={() => void query.refetch()}
            >
              {t("next-actions:error.retry")}
            </Button>
          )}
        </div>
      ) : null}

      {isEmpty ? (
        <EmptyState
          icon={CalendarClockIcon}
          title={t("next-actions:empty.title")}
          description={t("next-actions:empty.description", { days: horizonDays })}
          action={
            <Button asChild size="sm" variant="outline">
              <Link to="/">{t("next-actions:empty.action")}</Link>
            </Button>
          }
        />
      ) : null}

      {groups.map((group) => (
        <GroupSection
          key={group.bucket}
          group={group}
          language={language}
          perGroupLimit={perGroupLimit}
          {...handlers}
        />
      ))}
    </section>
  )
}
