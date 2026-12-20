import { format, parseISO } from "date-fns"
import { enUS, es } from "date-fns/locale"
import {
  FileTextIcon,
  HistoryIcon,
  MailIcon,
  MapPinIcon,
  MessageCircleIcon,
  PhoneIcon,
  StickyNoteIcon,
  UsersIcon,
  type LucideIcon,
} from "lucide-react"
import { useTranslation } from "react-i18next"
import type { ReactNode } from "react"
import { Link } from "react-router-dom"

import { EmptyState } from "@/components/empty-state"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Skeleton } from "@/components/ui/skeleton"

/**
 * Timeline compartida de empresa y contacto (API.md §Empresas/§Contactos).
 *
 * El backend devuelve ya la fila resuelta (`{id, kind, type, title, summary,
 * at, status, priority, company, contacts}`), así que aquí no se pide nada por
 * fila: pintar no dispara N+1. `at` es la **fecha efectiva** (`due_at` en
 * acciones, `occurred_at` en interacciones) y la lista llega descendente; la
 * agrupación por día y el formato de hora son decisiones de presentación y se
 * hacen en la zona del navegador.
 */

export type TimelineCompanyBrief = { id: string; name: string }
export type TimelineContactBrief = { id: string; full_name: string }

export type TimelineKind = "interaction" | "task"
export type TimelineStatus = "open" | "done" | "cancelled"
export type TimelineType =
  | "call"
  | "email"
  | "meeting"
  | "visit"
  | "whatsapp"
  | "note"
  | "other"

export type TimelineItem = {
  id: string
  kind: TimelineKind
  type: TimelineType
  title: string
  summary: string | null
  /** ISO-8601 UTC: fecha efectiva. */
  at: string
  status: TimelineStatus
  priority: "low" | "normal" | "high"
  company: TimelineCompanyBrief | null
  contacts: TimelineContactBrief[]
}

export type TimelinePage = {
  items: TimelineItem[]
  next_cursor: string | null
  total: number
}

/**
 * El backend omite las listas vacías (`skip_serializing_if`), así que
 * `contacts` puede no venir. Normalizar aquí evita `undefined.length` en cada
 * sitio que pinta la timeline — un fallo de render solo visible con datos
 * reales (una actividad sin contactos).
 */
export function normalizeTimelinePage(page: TimelinePage): TimelinePage {
  return {
    ...page,
    items: (page.items ?? []).map((item) => ({
      ...item,
      contacts: item.contacts ?? [],
      company: item.company ?? null,
      summary: item.summary ?? null,
    })),
  }
}

/** Icono por tipo de actividad (UI_UX §4: el tipo se reconoce de un vistazo). */
const TYPE_ICON: Record<TimelineType, LucideIcon> = {
  call: PhoneIcon,
  email: MailIcon,
  meeting: UsersIcon,
  visit: MapPinIcon,
  whatsapp: MessageCircleIcon,
  note: StickyNoteIcon,
  other: FileTextIcon,
}

/** Color por estado: ámbar abierta, verde hecha, gris tachada cancelada. */
const STATUS_STYLE: Record<TimelineStatus, string> = {
  open: "border-amber-500/40 bg-amber-500/10 text-amber-700 dark:text-amber-300",
  done: "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300",
  cancelled: "border-border bg-muted text-muted-foreground line-through",
}

const SKELETON_ROWS = 3

function localeOf(language: string) {
  return language.startsWith("es") ? es : enUS
}

function parseAt(iso: string): Date | null {
  const date = parseISO(iso)
  return Number.isNaN(date.getTime()) ? null : date
}

/** Cabecera del grupo: Hoy, Ayer o la fecha larga del día local. */
function dayLabel(
  date: Date,
  language: string,
  todayKey: string,
  yesterdayKey: string,
  todayLabel: string,
  yesterdayLabel: string,
) {
  const key = format(date, "yyyy-MM-dd")
  if (key === todayKey) return todayLabel
  if (key === yesterdayKey) return yesterdayLabel
  return format(date, "PPPP", { locale: localeOf(language) })
}

type TimelineGroup = { key: string; date: Date; items: TimelineItem[] }

/**
 * Agrupa por día **local** conservando el orden de llegada (ya descendente).
 * Un item con fecha ilegible se descarta en vez de abrir un grupo «Invalid
 * Date»: la respuesta es del servidor y un ISO roto no debe romper la ficha.
 */
function groupByDay(items: TimelineItem[]): TimelineGroup[] {
  const groups: TimelineGroup[] = []
  const index = new Map<string, TimelineGroup>()

  for (const item of items) {
    const date = parseAt(item.at)
    if (!date) continue
    const key = format(date, "yyyy-MM-dd")
    const group = index.get(key)
    if (group) {
      group.items.push(item)
    } else {
      const created = { key, date, items: [item] }
      index.set(key, created)
      groups.push(created)
    }
  }

  return groups
}

function TimelineRow({ item }: { item: TimelineItem }) {
  const { t } = useTranslation()
  const Icon = TYPE_ICON[item.type] ?? FileTextIcon
  const date = parseAt(item.at)
  const time = date ? format(date, "HH:mm") : null

  return (
    <li
      className="flex gap-3 rounded-lg border bg-card px-3 py-2"
      data-testid={`timeline-item-${item.id}`}
      data-status={item.status}
    >
      {/* El icono lleva el tipo como nombre accesible: el color y la forma no
          son la única pista de qué actividad es. */}
      <span
        role="img"
        aria-label={t(`activities:types.${item.type}`)}
        title={t(`activities:types.${item.type}`)}
        className="mt-0.5 flex size-8 shrink-0 items-center justify-center rounded-full bg-muted text-muted-foreground"
      >
        <Icon className="size-4" aria-hidden="true" />
      </span>

      <div className="min-w-0 flex-1 space-y-1">
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
          {time ? (
            <time
              className="text-xs text-muted-foreground tabular-nums"
              dateTime={item.at}
            >
              {time}
            </time>
          ) : null}
          <Badge
            variant="outline"
            className={STATUS_STYLE[item.status]}
            title={t(`activities:status.${item.status}`)}
          >
            {t(`activities:status.${item.status}`)}
          </Badge>
          <Badge variant="secondary">{t(`activities:kinds.${item.kind}`)}</Badge>
          <span className="truncate text-sm font-medium">{item.title}</span>
        </div>

        {item.summary ? (
          <p className="line-clamp-2 text-xs text-muted-foreground">{item.summary}</p>
        ) : null}

        {item.company || (item.contacts ?? []).length > 0 ? (
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
            {item.company ? (
              <Link
                to={`/companies/${item.company.id}`}
                className="underline-offset-4 hover:text-foreground hover:underline"
              >
                {item.company.name}
              </Link>
            ) : null}
            {item.contacts.map((contact) => (
              <Link
                key={contact.id}
                to={`/contacts/${contact.id}`}
                className="underline-offset-4 hover:text-foreground hover:underline"
              >
                {contact.full_name}
              </Link>
            ))}
          </div>
        ) : null}
      </div>
    </li>
  )
}

/**
 * Subconjunto de `useInfiniteQuery` que la lista necesita. Se declara aquí y no
 * como `UseInfiniteQueryResult<…>` para que la ficha no arrastre los genéricos
 * de la clave: lo único que importa es que haya páginas y un «siguiente».
 */
export type TimelineQuery = {
  data?: { pages: TimelinePage[] }
  isPending: boolean
  isError: boolean
  isSuccess: boolean
  hasNextPage: boolean
  isFetchingNextPage: boolean
  isFetchNextPageError: boolean
  refetch: () => unknown
  fetchNextPage: () => unknown
}

type TimelinePanelProps = {
  title: string
  timeline: TimelineQuery
  action?: ReactNode
}

/**
 * Lista real con carga, error, vacío y «Ver más» por cursor.
 *
 * Las páginas las pide `useInfiniteQuery` en la ficha con el `next_cursor` que
 * devuelve el backend, tal cual; aquí solo se pintan y se agrupan por día.
 */
export function TimelinePanel({ title, timeline, action }: TimelinePanelProps) {
  const { t, i18n } = useTranslation()

  const items = timeline.data?.pages.flatMap((page) => page.items) ?? []
  const total = timeline.data?.pages[0]?.total ?? 0
  const days = groupByDay(items)
  const today = format(new Date(), "yyyy-MM-dd")
  const yesterdayDate = new Date()
  yesterdayDate.setDate(yesterdayDate.getDate() - 1)
  const yesterday = format(yesterdayDate, "yyyy-MM-dd")

  return (
    <section className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h2 className="text-sm font-semibold">{title}</h2>
        <div className="flex flex-wrap items-center gap-3">
          {total > 0 ? (
            <span className="text-xs text-muted-foreground">
              {t("activities:filters.total", { count: total })}
            </span>
          ) : null}
          {action}
        </div>
      </div>

      {timeline.isPending ? (
        <div className="space-y-2" aria-busy="true">
          {Array.from({ length: SKELETON_ROWS }, (_, index) => (
            <Skeleton key={index} className="h-16 w-full" />
          ))}
        </div>
      ) : null}

      {timeline.isError ? (
        <div className="flex flex-wrap items-center gap-2">
          <p role="alert" className="text-sm text-muted-foreground">
            {t("common:timeline.error")}
          </p>
          <Button size="sm" variant="ghost" onClick={() => void timeline.refetch()}>
            {t("common:table.retry")}
          </Button>
        </div>
      ) : null}

      {timeline.isSuccess && days.length === 0 ? (
        <EmptyState
          className="py-8"
          icon={HistoryIcon}
          title={t("common:timeline.empty")}
          description={t("common:timeline.emptyHint")}
        />
      ) : null}

      {days.map((day) => (
        <div key={day.key} className="space-y-2">
          <h3 className="text-xs font-medium tracking-wide text-muted-foreground uppercase">
            {dayLabel(
              day.date,
              i18n.language,
              today,
              yesterday,
              t("common:timeline.today"),
              t("common:timeline.yesterday"),
            )}
          </h3>
          <ol className="space-y-2">
            {day.items.map((item) => (
              <TimelineRow key={item.id} item={item} />
            ))}
          </ol>
        </div>
      ))}

      {timeline.hasNextPage ? (
        <div className="flex items-center gap-2">
          <Button
            size="sm"
            variant="outline"
            disabled={timeline.isFetchingNextPage}
            onClick={() => void timeline.fetchNextPage()}
          >
            {timeline.isFetchingNextPage
              ? t("common:timeline.loadingMore")
              : t("common:timeline.loadMore")}
          </Button>
          {timeline.isFetchNextPageError ? (
            <span role="alert" className="text-xs text-destructive">
              {t("common:timeline.loadMoreError")}
            </span>
          ) : null}
        </div>
      ) : null}
    </section>
  )
}
