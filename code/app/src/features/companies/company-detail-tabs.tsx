import { parseISO } from "date-fns"
import { BriefcaseIcon, HistoryIcon, NotebookIcon, PlusIcon, UsersIcon } from "lucide-react"
import { useTranslation } from "react-i18next"
import { Link } from "react-router-dom"

import { EmptyState } from "@/components/empty-state"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Skeleton } from "@/components/ui/skeleton"
import type { CompanyContact } from "@/features/companies/detail-types"
import {
  useCompanyContacts,
  useCompanyTimeline,
} from "@/features/companies/use-company-detail"
import { TimelinePanel } from "@/features/timeline/timeline-panel"
import { ApiError } from "@/lib/api"

/**
 * Contenido de las pestañas de la ficha 360.
 *
 * Una regla: **cada pestaña pide lo suyo y declara su hueco**. Contactos sale de
 * `GET /api/contacts?company_id=`, Actividades de `/companies/:id/timeline` y
 * Detalles resume ese mismo histórico sin una segunda petición. Oportunidades y
 * Notas no tienen endpoint propio (`/api/deals` responde 404), así que se pintan
 * como vacío honesto: nunca una lista de ejemplo ni un botón que no hace nada.
 */

const CONTACT_SKELETON_ROWS = 3
/** Cuántas actividades caben en el resumen de «Detalles». */
const RECENT_LIMIT = 5

export const COMPANY_TABS = ["details", "contacts", "activities", "deals", "notes"] as const
export type CompanyTab = (typeof COMPANY_TABS)[number]
export const DEFAULT_COMPANY_TAB: CompanyTab = "details"

/**
 * La pestaña vive en `?tab=`. Una pestaña que no existe cae en `details` en vez
 * de romper: el enlace puede venir de una versión anterior de la ficha.
 */
export function readCompanyTab(params: URLSearchParams): CompanyTab {
  const value = params.get("tab")
  return (COMPANY_TABS as readonly string[]).includes(value ?? "")
    ? (value as CompanyTab)
    : DEFAULT_COMPANY_TAB
}

function ContactRow({ contact }: { contact: CompanyContact }) {
  const { t } = useTranslation()
  const role = contact.job_title ?? contact.role_in_company ?? null

  return (
    <li className="flex flex-wrap items-start justify-between gap-2 py-2">
      <div className="min-w-0 space-y-0.5">
        <div className="flex items-center gap-2">
          {/* La ficha del contacto es la ruta `/contacts/:id`; el email sigue
              siendo un `mailto:` para no romper el gesto de escribir. */}
          <Link
            to={`/contacts/${contact.id}`}
            className="truncate text-sm font-medium underline-offset-4 hover:underline"
          >
            {contact.full_name}
          </Link>
          {contact.is_primary ? (
            <Badge variant="secondary">{t("companies:detail.contacts.primary")}</Badge>
          ) : null}
        </div>
        <p className="text-xs text-muted-foreground">
          {role ?? t("companies:detail.contacts.noRole")}
        </p>
      </div>
      {contact.email ? (
        <a
          className="truncate text-sm text-muted-foreground underline-offset-4 hover:underline"
          href={`mailto:${contact.email}`}
        >
          {contact.email}
        </a>
      ) : (
        <span className="text-sm text-muted-foreground">
          {t("companies:detail.contacts.noEmail")}
        </span>
      )}
    </li>
  )
}

export function CompanyContactsPane({
  companyId,
  onCreate,
}: {
  companyId: string
  onCreate: () => void
}) {
  const { t } = useTranslation()
  const contacts = useCompanyContacts(companyId)
  const rows = contacts.data?.items ?? []

  return (
    <div className="space-y-3 pt-2">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h2 className="text-sm font-semibold">{t("companies:detail.tabs.contacts")}</h2>
        <Button size="sm" variant="outline" onClick={onCreate}>
          <PlusIcon className="size-4" aria-hidden="true" />
          {t("companies:detail.contacts.create")}
        </Button>
      </div>

      {contacts.isPending ? (
        <div className="space-y-2 py-2" aria-busy="true">
          {Array.from({ length: CONTACT_SKELETON_ROWS }, (_, index) => (
            <Skeleton key={index} className="h-10 w-full" />
          ))}
        </div>
      ) : null}

      {contacts.isError ? (
        <div className="space-y-2 py-3">
          <p role="alert" className="text-sm text-destructive">
            {contacts.error instanceof ApiError && contacts.error.isUnauthorized
              ? t("companies:error.unauthorized")
              : t("companies:detail.contacts.error")}
          </p>
          {contacts.error instanceof ApiError && contacts.error.isUnauthorized ? null : (
            <Button size="sm" variant="outline" onClick={() => void contacts.refetch()}>
              {t("companies:detail.contacts.retry")}
            </Button>
          )}
        </div>
      ) : null}

      {contacts.isSuccess && rows.length === 0 ? (
        <EmptyState
          className="mt-3"
          icon={UsersIcon}
          title={t("companies:detail.contacts.emptyTitle")}
          description={t("companies:detail.contacts.emptyDescription")}
        />
      ) : null}

      {rows.length > 0 ? (
        <ul className="mt-3 divide-y" aria-label={t("companies:detail.contacts.listLabel")}>
          {rows.map((contact) => (
            <ContactRow key={contact.id} contact={contact} />
          ))}
        </ul>
      ) : null}
    </div>
  )
}

/** Actividades: el histórico completo, agrupado por día y paginado por cursor. */
export function CompanyActivitiesPane({
  companyId,
  onCreate,
}: {
  companyId: string
  onCreate: () => void
}) {
  const { t } = useTranslation()
  const timeline = useCompanyTimeline(companyId)

  return (
    <div className="pt-2">
      <TimelinePanel
        title={t("companies:detail.activities.title")}
        timeline={timeline}
        action={
          <Button size="sm" variant="outline" onClick={onCreate}>
            <PlusIcon className="size-4" aria-hidden="true" />
            {t("companies:detail.activities.create")}
          </Button>
        }
      />
    </div>
  )
}

function recentFormatter(language: string) {
  return new Intl.DateTimeFormat(language, {
    dateStyle: "medium",
    timeStyle: "short",
  })
}

function recentDate(iso: string) {
  const date = parseISO(iso)
  return Number.isNaN(date.getTime()) ? null : date
}

/**
 * Histórico resumido de «Detalles»: las primeras filas del mismo endpoint que
 * pinta la pestaña Actividades (clave de caché compartida, sin petición extra).
 */
export function CompanyRecentActivity({
  companyId,
  onOpenAll,
}: {
  companyId: string
  onOpenAll: () => void
}) {
  const { t, i18n } = useTranslation()
  const timeline = useCompanyTimeline(companyId)
  const total = timeline.data?.pages[0]?.total ?? 0
  const items = timeline.data?.pages[0]?.items.slice(0, RECENT_LIMIT) ?? []
  const formatter = recentFormatter(i18n.language)

  return (
    <section className="space-y-3" aria-labelledby="company-recent-title">
      <div className="flex flex-wrap items-baseline justify-between gap-2">
        <h2 id="company-recent-title" className="text-sm font-semibold">
          {t("companies:detail.recent.title")}
        </h2>
        <Button size="sm" variant="ghost" onClick={onOpenAll}>
          {t("companies:detail.recent.openAll")}
        </Button>
      </div>

      {timeline.isPending ? (
        <div className="space-y-2" aria-busy="true">
          {Array.from({ length: 3 }, (_, index) => (
            <Skeleton key={index} className="h-12 w-full" />
          ))}
        </div>
      ) : null}

      {timeline.isError ? (
        <div className="flex flex-wrap items-center gap-2">
          <p role="alert" className="text-sm text-muted-foreground">
            {t("companies:detail.activities.error")}
          </p>
          <Button size="sm" variant="ghost" onClick={() => void timeline.refetch()}>
            {t("companies:detail.activities.retry")}
          </Button>
        </div>
      ) : null}

      {timeline.isSuccess && items.length === 0 ? (
        <EmptyState
          className="py-6"
          icon={HistoryIcon}
          title={t("companies:detail.recent.emptyTitle")}
          description={t("companies:detail.recent.emptyDescription")}
        />
      ) : null}

      {items.length > 0 ? (
        <ol className="space-y-2">
          {items.map((item) => {
            const at = recentDate(item.at)
            return (
              <li
                key={item.id}
                className="flex flex-wrap items-baseline gap-x-2 gap-y-1 rounded-lg border bg-card px-3 py-2"
              >
                {at ? (
                  <time
                    dateTime={item.at}
                    className="text-xs tabular-nums text-muted-foreground"
                  >
                    {formatter.format(at)}
                  </time>
                ) : null}
                <Badge variant="secondary">{t(`activities:kinds.${item.kind}`)}</Badge>
                <span className="min-w-0 flex-1 truncate text-sm font-medium">{item.title}</span>
                <Badge variant="outline">{t(`activities:status.${item.status}`)}</Badge>
              </li>
            )
          })}
        </ol>
      ) : null}

      {total > RECENT_LIMIT ? (
        <p className="text-xs text-muted-foreground">
          {t("companies:detail.recent.truncated", { shown: RECENT_LIMIT, total })}
        </p>
      ) : null}
    </section>
  )
}

/**
 * Oportunidades: `GET /api/deals` no existe todavía (responde 404), así que la
 * pestaña declara el hueco y ofrece la única salida real: la pantalla de
 * pipeline. Sin botones de «crear oportunidad» que no harían nada.
 */
export function CompanyDealsPane() {
  const { t } = useTranslation()

  return (
    <div className="space-y-3 pt-3">
      <EmptyState
        icon={BriefcaseIcon}
        title={t("companies:detail.deals.emptyTitle")}
        description={t("companies:detail.deals.emptyDescription")}
        action={
          <Button asChild size="sm" variant="outline">
            <Link to="/pipeline">{t("companies:detail.deals.openPipeline")}</Link>
          </Button>
        }
      />
      <p className="flex flex-wrap items-center justify-center gap-2 text-xs text-muted-foreground">
        <Badge variant="outline">{t("companies:detail.pending.badge")}</Badge>
        {t("companies:detail.pending.note")}
      </p>
    </div>
  )
}

/**
 * Notas: `notes` es un campo real de la ficha (lo escribe el importador y el
 * formulario de empresa). Si viene vacío se dice; no se rellena con copy.
 */
export function CompanyNotesPane({ notes }: { notes?: string | null }) {
  const { t } = useTranslation()
  const text = notes?.trim() ?? ""

  if (text === "") {
    return (
      <div className="pt-3">
        <EmptyState
          icon={NotebookIcon}
          title={t("companies:detail.notes.emptyTitle")}
          description={t("companies:detail.notes.emptyDescription")}
        />
      </div>
    )
  }

  return (
    <section className="space-y-2 pt-2" aria-labelledby="company-notes-title">
      <h2 id="company-notes-title" className="sr-only">
        {t("companies:detail.tabs.notes")}
      </h2>
      <p className="max-w-none text-sm whitespace-pre-wrap">{text}</p>
    </section>
  )
}
