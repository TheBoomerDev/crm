import {
  CalendarClockIcon,
  MailIcon,
  MapPinIcon,
  MessageCircleIcon,
  PhoneIcon,
  StickyNoteIcon,
  UsersIcon,
  type LucideIcon,
} from "lucide-react"
import { useTranslation } from "react-i18next"
import { Link, useLocation } from "react-router-dom"

import { activityHref } from "@/features/dashboard/activity-param"
import {
  formatEventTime,
  formatUtcTime,
  isOverdueEvent,
} from "@/features/calendar/dates"
import type {
  CalendarEvent,
  CalendarEventPriority,
  CalendarEventType,
} from "@/features/calendar/types"
import { cn } from "@/lib/utils"

/**
 * Una línea de evento, compartida por la rejilla y la agenda móvil.
 *
 * El color no es el único canal: el icono dice el **tipo**, el punto la
 * **prioridad**, el borde izquierdo el **kind** (acción sólida / interacción
 * atenuada) y `title` repite todo en texto con la hora UTC (UI_UX §4). Una
 * cancelada se tacha y se queda en el mes: esconderla cambiaría lo que el
 * usuario recuerda haber agendado.
 */

const TYPE_ICONS: Record<CalendarEventType, LucideIcon> = {
  call: PhoneIcon,
  email: MailIcon,
  meeting: UsersIcon,
  visit: MapPinIcon,
  whatsapp: MessageCircleIcon,
  note: StickyNoteIcon,
  other: CalendarClockIcon,
}

const TYPE_COLOR: Record<CalendarEventType, string> = {
  call: "text-type-call",
  email: "text-type-email",
  meeting: "text-type-meeting",
  visit: "text-type-visit",
  whatsapp: "text-type-email",
  note: "text-type-note",
  other: "text-muted-foreground",
}

const PRIORITY_DOT: Record<CalendarEventPriority, string> = {
  high: "bg-destructive",
  normal: "bg-primary",
  low: "bg-muted-foreground/60",
}

export type EventLineProps = {
  event: CalendarEvent
  /** `at` ya interpretado: el mismo instante que usa la rejilla para agrupar. */
  at: Date
  language: string
  /** Referencia para marcar vencidas; se inyecta para que el render sea estable. */
  now: Date
  /**
   * Modo rejilla: **sin hora**. En una celda de ~180 px, la hora se comía el
   * ancho del título y dos acciones del mismo día quedaban como «Enviar pro…»,
   * indistinguibles. En la rejilla manda el título; la hora exacta sigue en el
   * `title` (con la UTC) y en la agenda, que es donde se lee.
   */
  dense?: boolean
  className?: string
}

/**
 * La línea **es un enlace** a `?activity=<id>` sobre la ruta actual, no un
 * `div` con `onClick`: así el detalle se abre en otra pestaña con el botón
 * central o `⌘`/`Ctrl`+clic, el enlace se copia, y el foco y el `Enter` los
 * pone el navegador. Se pinta dentro de la celda del día, que ya no es un
 * `<button>` completo justo por esto: un control dentro de otro control es
 * HTML inválido y rompe el teclado.
 */
export function EventLine({
  event,
  at,
  language,
  now,
  dense = false,
  className,
}: EventLineProps) {
  const { t } = useTranslation()
  const location = useLocation()
  const Icon = TYPE_ICONS[event.type] ?? CalendarClockIcon
  const cancelled = event.status === "cancelled"
  const overdue = isOverdueEvent(event, now)

  const tooltip = [
    event.title,
    t(`calendar:event.type.${event.type}`),
    t(`calendar:event.kind.${event.kind}`),
    t(`calendar:event.priority.${event.priority}`),
    t(`calendar:event.status.${event.status}`),
    t("calendar:event.utc", { time: formatUtcTime(at) }),
  ].join(" · ")

  return (
    <li
      className={cn(
        "min-w-0 rounded-sm border-l-2 text-xs",
        event.kind === "task"
          ? "border-l-primary bg-primary/5"
          : "border-l-muted-foreground/40 bg-muted/40",
        event.status === "done" && "opacity-70",
        overdue && "border-l-destructive bg-destructive/5",
        className
      )}
    >
      <Link
        to={activityHref(location.search, event.id)}
        title={tooltip}
        data-testid={`event-line-${event.id}`}
        className={cn(
          "flex min-w-0 gap-1 rounded-sm py-0.5 pr-1 pl-1 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset",
          dense ? "items-start" : "items-center"
        )}
      >
        <span
          className={cn(
            "size-1.5 shrink-0 rounded-full",
            PRIORITY_DOT[event.priority],
            dense && "mt-1.5"
          )}
          aria-hidden="true"
        />
        <Icon
          className={cn(
            "size-3 shrink-0",
            TYPE_COLOR[event.type],
            dense && "mt-0.5"
          )}
          aria-hidden="true"
        />
        {dense ? null : (
          <time dateTime={event.at} className="shrink-0 tabular-nums text-muted-foreground">
            {formatEventTime(at, language)}
          </time>
        )}
        <span
          className={cn(
            "min-w-0 flex-1",
            // En la rejilla se permiten dos líneas: con una sola, una celda de
            // ~110 px dejaba «Enviar propuesta revisada» en «Enviar pro…» y dos
            // acciones del mismo día eran indistinguibles.
            dense ? "line-clamp-2 leading-tight" : "truncate",
            cancelled && "text-muted-foreground line-through"
          )}
        >
          {event.title}
        </span>
        <span className="sr-only">{t(`calendar:event.status.${event.status}`)}</span>
        <span className="sr-only"> · {t("calendar:event.open")}</span>
      </Link>
    </li>
  )
}
