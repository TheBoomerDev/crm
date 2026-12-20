import { format, parseISO } from "date-fns"
import { enUS, es } from "date-fns/locale"
import { useTranslation } from "react-i18next"

import type { ActivityEvent } from "@/features/activities/types"

/**
 * Piezas de solo lectura de la pestaña «Contexto» del diálogo.
 *
 * Todo sale del `GET /api/activities/:id`: `events` (últimos 20, más reciente
 * primero), `cancellation_reason` y `external_ids`. No se deduce nada que el
 * backend no haya escrito; una acción desconocida se pinta tal cual (el enum de
 * `action` es abierto a propósito) en vez de esconder el evento.
 */

/** Acciones canónicas del dominio (model.rs §actions). */
const KNOWN_ACTIONS = [
  "created",
  "updated",
  "completed",
  "cancelled",
  "rescheduled",
  "chained",
] as const

function actionLabel(action: string, t: (key: string) => string) {
  return (KNOWN_ACTIONS as readonly string[]).includes(action)
    ? t(`activities:dialog.events.action.${action}`)
    : action
}

function dateTimeLabel(iso: string, language: string) {
  const date = parseISO(iso)
  if (Number.isNaN(date.getTime())) return null
  return format(date, "dd MMM yyyy HH:mm", { locale: language.startsWith("es") ? es : enUS })
}

export function CancellationNotice({ reason }: { reason: string | null | undefined }) {
  const { t } = useTranslation()

  return (
    <section className="space-y-1 rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2">
      <h3 className="text-sm font-medium text-destructive">{t("activities:dialog.cancelled.title")}</h3>
      <p className="text-sm">
        <span className="text-muted-foreground">{t("activities:dialog.cancelled.reason")}</span>{" "}
        {reason?.trim() ? reason : t("activities:dialog.cancelled.noReason")}
      </p>
      <p className="text-xs text-muted-foreground">{t("activities:dialog.cancelled.hint")}</p>
    </section>
  )
}

export function ActivityEventList({ events }: { events: ActivityEvent[] }) {
  const { t, i18n } = useTranslation()

  return (
    <section className="space-y-2" aria-labelledby="activity-events-title">
      <div className="flex items-baseline justify-between gap-2">
        <h3 id="activity-events-title" className="text-sm font-medium">
          {t("activities:dialog.events.title")}
        </h3>
        <span className="text-xs text-muted-foreground">
          {t("activities:dialog.events.count", { count: events.length })}
        </span>
      </div>

      {events.length === 0 ? (
        <p className="text-xs text-muted-foreground">{t("activities:dialog.events.empty")}</p>
      ) : (
        <ol className="space-y-1.5" data-testid="activity-events">
          {events.map((event) => {
            const when = dateTimeLabel(event.at, i18n.language)
            return (
              <li
                key={event.id}
                className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5 rounded-md border bg-muted/30 px-2.5 py-1.5 text-xs"
              >
                <span className="font-medium">{actionLabel(event.action, t)}</span>
                {event.from || event.to ? (
                  <span className="text-muted-foreground">
                    {event.from ?? "—"} → {event.to ?? "—"}
                  </span>
                ) : null}
                <span className="text-muted-foreground">
                  {t(`activities:dialog.events.actor.${event.actor_kind}`, {
                    defaultValue: event.actor_kind,
                  })}
                </span>
                {when ? (
                  <time dateTime={event.at} className="ml-auto tabular-nums text-muted-foreground">
                    {when}
                  </time>
                ) : null}
              </li>
            )
          })}
        </ol>
      )}
    </section>
  )
}

export function ExternalIdsList({ externalIds }: { externalIds: Record<string, string> }) {
  const { t } = useTranslation()
  const entries = Object.entries(externalIds)

  return (
    <section className="space-y-1.5">
      <h3 className="text-sm font-medium">{t("activities:dialog.externalIds.title")}</h3>
      <p className="text-xs text-muted-foreground">{t("activities:dialog.externalIds.hint")}</p>
      {entries.length === 0 ? (
        <p className="text-xs text-muted-foreground">{t("activities:dialog.externalIds.empty")}</p>
      ) : (
        <dl className="space-y-1">
          {entries.map(([key, value]) => (
            <div key={key} className="flex flex-wrap justify-between gap-2 text-sm">
              <dt className="font-mono text-xs text-muted-foreground">{key}</dt>
              <dd className="truncate font-mono text-xs">{value}</dd>
            </div>
          ))}
        </dl>
      )}
    </section>
  )
}
