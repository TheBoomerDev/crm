import {
  CalendarClockIcon,
  CheckIcon,
  PencilIcon,
  PlusIcon,
  RotateCcwIcon,
  XIcon,
} from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"

import { Button } from "@/components/ui/button"
import { Badge } from "@/components/ui/badge"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { fromDateTimeInput, toDateTimeInput } from "@/features/activities/dates"
import type { ActivityStatus } from "@/features/activities/types"
import {
  useCancelActivity,
  useCompleteActivity,
  useRescheduleActivity,
} from "@/features/activities/use-activity-mutations"
import {
  formatDayLabel,
  formatEventTime,
  isOverdueEvent,
  type CalendarEventWithTime,
} from "@/features/calendar/dates"
import type { CalendarEvent } from "@/features/calendar/types"
import { useToast } from "@/hooks/use-toast"
import { ApiError } from "@/lib/api"
import { cn } from "@/lib/utils"

/**
 * Panel del día (UI_UX §4, F4-06).
 *
 * Lateral en escritorio y hoja inferior en móvil, pero **un solo** componente:
 * duplicarlo por breakpoint obligaría a mantener dos veces las acciones en
 * línea. El contenedor cambia de posición con `md:`; la lógica no cambia.
 *
 * Decisiones:
 *
 * - **Los eventos llegan ya agrupados y ordenados** por `calendar-view` (con la
 *   misma recolocación por día local que usa la rejilla). El panel no reinterpreta
 *   zonas horarias: si lo hiciera, el mismo evento podría caer en dos días según
 *   dónde se mire.
 * - **Completar, reprogramar y cancelar se hacen aquí**, sin abrir el diálogo:
 *   son las tres acciones del día a día y merecen un formulario en línea. El
 *   diálogo queda para editar el contenido.
 * - **Cancelar exige motivo y confirmación explícita**: el motivo es obligatorio
 *   en el backend (`422 rule_violation` si va en blanco) y la cancelación no se
 *   deshace, así que el botón que envía es distinto del que abre el formulario.
 * - Solo se ofrecen acciones sobre tareas abiertas: una interacción ya ocurrió
 *   (`status=done`) y una cancelada no se reabre por esta puerta.
 */

export type DayPanelProps = {
  /** Día seleccionado (medianoche local). */
  date: Date
  /** Eventos de ese día, ordenados por hora. */
  events: CalendarEventWithTime[]
  language: string
  /** Referencia estable para marcar vencidas. */
  now: Date
  onClose: () => void
  /** Abrir el alta con la fecha de este día. */
  onCreate: (date: Date) => void
  /** Abrir la edición de una actividad. */
  onEdit: (event: CalendarEvent) => void
}

type ActionMode = "complete" | "reschedule" | "cancel"

const TEXTAREA_CLASS =
  "min-h-14 w-full resize-y rounded-md border border-input bg-transparent px-3 py-2 text-sm shadow-xs outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"

const STATUS_BADGE: Record<ActivityStatus, "secondary" | "default" | "outline"> = {
  open: "secondary",
  done: "default",
  cancelled: "outline",
}

export function DayPanel({
  date,
  events,
  language,
  now,
  onClose,
  onCreate,
  onEdit,
}: DayPanelProps) {
  const { t } = useTranslation()
  const { toast } = useToast()

  const complete = useCompleteActivity()
  const reschedule = useRescheduleActivity()
  const cancel = useCancelActivity()

  const [mode, setMode] = React.useState<ActionMode | null>(null)
  const [activeId, setActiveId] = React.useState<string | null>(null)
  const [outcome, setOutcome] = React.useState("")
  const [newDate, setNewDate] = React.useState("")
  const [reason, setReason] = React.useState("")

  const dayStamp = date.getTime()

  // Cambiar de día cierra el formulario en línea: dejarlo abierto apuntando a
  // una actividad de otro día invita a cancelar lo que no se está mirando.
  React.useEffect(() => {
    setMode(null)
    setActiveId(null)
    setOutcome("")
    setNewDate("")
    setReason("")
  }, [dayStamp])

  const busy = complete.isPending || reschedule.isPending || cancel.isPending

  const describeFailure = React.useCallback(
    (error: unknown) => {
      if (!(error instanceof ApiError)) return t("activities:errors.generic")
      if (error.isUnreachable) return t("activities:errors.network")
      if (error.isUnauthorized) return t("activities:errors.session")
      if (error.status === 403 && error.code === "do_not_contact") {
        return t("activities:errors.doNotContact")
      }
      if (error.status === 422) return t("activities:errors.ruleViolation")
      if (error.status === 404) return t("activities:errors.notFound")
      if (error.status === 400) return t("activities:errors.validation")
      return t("activities:errors.generic")
    },
    [t]
  )

  const startAction = (event: CalendarEvent, next: ActionMode) => {
    if (activeId === event.id && mode === next) {
      setMode(null)
      return
    }
    setActiveId(event.id)
    setMode(next)
    setOutcome("")
    setReason("")
    setNewDate(toDateTimeInput(event.at))
  }

  const submitComplete = async (id: string) => {
    const text = outcome.trim()
    try {
      await complete.mutateAsync({ id, input: text ? { outcome: text } : {} })
      toast({ title: t("calendar:dayPanel.completed") })
      setMode(null)
      setActiveId(null)
      setOutcome("")
    } catch (error) {
      toast({ variant: "destructive", title: describeFailure(error) })
    }
  }

  const submitReschedule = async (id: string) => {
    const parsed = fromDateTimeInput(newDate)
    if (!parsed) return
    try {
      await reschedule.mutateAsync({ id, input: { due_at: parsed.toISOString() } })
      toast({ title: t("calendar:dayPanel.rescheduled") })
      setMode(null)
      setActiveId(null)
    } catch (error) {
      toast({ variant: "destructive", title: describeFailure(error) })
    }
  }

  const submitCancel = async (id: string) => {
    const text = reason.trim()
    if (text === "") return
    try {
      await cancel.mutateAsync({ id, reason: text })
      toast({ title: t("calendar:dayPanel.cancelled") })
      setMode(null)
      setActiveId(null)
      setReason("")
    } catch (error) {
      toast({ variant: "destructive", title: describeFailure(error) })
    }
  }

  const heading = formatDayLabel(date, language)
  const isToday = date.toDateString() === now.toDateString()

  return (
    <>
      {/* Velo solo en móvil: la hoja inferior tapa contenido y hay que poder salir. */}
      <div
        className="fixed inset-0 z-30 bg-black/40 md:hidden"
        aria-hidden="true"
        onClick={onClose}
      />

      <aside
        aria-label={t("calendar:dayPanel.title")}
        data-testid="day-panel"
        className="fixed inset-x-0 bottom-0 z-40 max-h-[75vh] overflow-y-auto rounded-t-xl border-t bg-background shadow-lg md:static md:z-auto md:max-h-none md:overflow-visible md:rounded-none md:border-l-0 md:shadow-none @3xl:w-80 @3xl:shrink-0 @3xl:border-t-0 @3xl:border-l"
      >
        <header className="flex items-start justify-between gap-2 border-b px-3 py-2.5">
          <div className="min-w-0">
            <h2 className="truncate text-sm font-semibold">{heading}</h2>
            <p className="text-xs text-muted-foreground">
              {events.length === 0
                ? t("calendar:dayPanel.empty")
                : t("calendar:dayPanel.count", { count: events.length })}
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-1">
            {isToday ? (
              <Badge variant="secondary" className="text-[10px]">
                {t("calendar:today")}
              </Badge>
            ) : null}
            <Button
              type="button"
              size="icon-sm"
              variant="ghost"
              aria-label={t("calendar:dayPanel.close")}
              onClick={onClose}
            >
              <XIcon aria-hidden="true" />
            </Button>
          </div>
        </header>

        <div className="space-y-3 p-3">
          {events.length === 0 ? (
            <div className="space-y-2 rounded-md border border-dashed p-3 text-center">
              <CalendarClockIcon className="mx-auto size-5 text-muted-foreground" aria-hidden="true" />
              <p className="text-sm font-medium">{t("calendar:dayPanel.emptyTitle")}</p>
              <p className="text-xs text-muted-foreground">
                {t("calendar:dayPanel.emptyDescription")}
              </p>
            </div>
          ) : (
            <ul className="space-y-3">
              {events.map(({ event, at }) => {
                const overdue = isOverdueEvent(event, now)
                const canAct = event.kind === "task" && event.status === "open"
                const isActive = activeId === event.id

                return (
                  <li
                    key={event.id}
                    data-testid="day-panel-event"
                    className="space-y-2 border-b pb-3 last:border-b-0 last:pb-0"
                  >
                    <div className="flex items-start gap-2">
                      <time
                        dateTime={event.at}
                        className="mt-0.5 shrink-0 text-xs tabular-nums text-muted-foreground"
                      >
                        {formatEventTime(at, language)}
                      </time>
                      <div className="min-w-0 flex-1">
                        {/*
                          El título abre el detalle por URL (`?activity=…`), que
                          es lo que pidió el usuario: la fila entera es el
                          blanco, no una nota de texto muerta. Se queda el botón
                          «Editar» porque repetir el destino con nombre explícito
                          no es ruido: es la acción que se busca de un vistazo.
                        */}
                        <button
                          type="button"
                          data-testid={`day-panel-open-${event.id}`}
                          onClick={() => onEdit(event)}
                          className={cn(
                            "w-full rounded-sm text-left text-sm leading-snug font-medium underline-offset-2 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset",
                            event.status === "cancelled" &&
                              "text-muted-foreground line-through"
                          )}
                        >
                          {event.title}
                        </button>
                        <p className="truncate text-xs text-muted-foreground">
                          {event.company?.name ?? t("calendar:dayPanel.noCompany")}
                          {" · "}
                          {t(`calendar:event.type.${event.type}`)}
                        </p>
                      </div>
                      <div className="flex shrink-0 flex-col items-end gap-1">
                        {overdue ? (
                          <Badge variant="destructive" className="text-[10px]">
                            {t("calendar:counters.overdue")}
                          </Badge>
                        ) : (
                          <Badge variant={STATUS_BADGE[event.status]} className="text-[10px]">
                            {t(`calendar:event.status.${event.status}`)}
                          </Badge>
                        )}
                      </div>
                    </div>

                    <div className="flex flex-wrap gap-1">
                      {canAct ? (
                        <>
                          <Button
                            type="button"
                            size="xs"
                            variant={isActive && mode === "complete" ? "secondary" : "outline"}
                            aria-expanded={isActive && mode === "complete"}
                            onClick={() => startAction(event, "complete")}
                          >
                            <CheckIcon aria-hidden="true" />
                            {t("calendar:dayPanel.actions.complete")}
                          </Button>
                          <Button
                            type="button"
                            size="xs"
                            variant={isActive && mode === "reschedule" ? "secondary" : "outline"}
                            aria-expanded={isActive && mode === "reschedule"}
                            onClick={() => startAction(event, "reschedule")}
                          >
                            <RotateCcwIcon aria-hidden="true" />
                            {t("calendar:dayPanel.actions.reschedule")}
                          </Button>
                          <Button
                            type="button"
                            size="xs"
                            variant={isActive && mode === "cancel" ? "secondary" : "outline"}
                            aria-expanded={isActive && mode === "cancel"}
                            onClick={() => startAction(event, "cancel")}
                          >
                            <XIcon aria-hidden="true" />
                            {t("calendar:dayPanel.actions.cancel")}
                          </Button>
                        </>
                      ) : null}
                      <Button
                        type="button"
                        size="xs"
                        variant="ghost"
                        onClick={() => onEdit(event)}
                      >
                        <PencilIcon aria-hidden="true" />
                        {t("calendar:dayPanel.actions.edit")}
                      </Button>
                    </div>

                    {isActive && mode === "complete" ? (
                      <div className="space-y-2 rounded-md border bg-muted/20 p-2">
                        <Label htmlFor={`complete-${event.id}`} className="text-xs">
                          {t("calendar:dayPanel.outcomeLabel")}
                        </Label>
                        <textarea
                          id={`complete-${event.id}`}
                          rows={2}
                          className={TEXTAREA_CLASS}
                          value={outcome}
                          placeholder={t("calendar:dayPanel.outcomePlaceholder")}
                          onChange={(change) => setOutcome(change.target.value)}
                        />
                        <div className="flex justify-end gap-1">
                          <Button
                            type="button"
                            size="xs"
                            variant="ghost"
                            onClick={() => setMode(null)}
                          >
                            {t("calendar:dayPanel.dismiss")}
                          </Button>
                          <Button
                            type="button"
                            size="xs"
                            disabled={busy}
                            onClick={() => void submitComplete(event.id)}
                          >
                            {t("calendar:dayPanel.actions.confirmComplete")}
                          </Button>
                        </div>
                      </div>
                    ) : null}

                    {isActive && mode === "reschedule" ? (
                      <div className="space-y-2 rounded-md border bg-muted/20 p-2">
                        <Label htmlFor={`reschedule-${event.id}`} className="text-xs">
                          {t("calendar:dayPanel.newDateLabel")}
                        </Label>
                        <Input
                          id={`reschedule-${event.id}`}
                          type="datetime-local"
                          className="h-8 text-xs"
                          value={newDate}
                          onChange={(change) => setNewDate(change.target.value)}
                        />
                        <div className="flex justify-end gap-1">
                          <Button
                            type="button"
                            size="xs"
                            variant="ghost"
                            onClick={() => setMode(null)}
                          >
                            {t("calendar:dayPanel.dismiss")}
                          </Button>
                          <Button
                            type="button"
                            size="xs"
                            disabled={busy || newDate.trim() === ""}
                            onClick={() => void submitReschedule(event.id)}
                          >
                            {t("calendar:dayPanel.actions.confirmReschedule")}
                          </Button>
                        </div>
                      </div>
                    ) : null}

                    {isActive && mode === "cancel" ? (
                      <div className="space-y-2 rounded-md border border-destructive/30 bg-destructive/5 p-2">
                        <Label htmlFor={`cancel-${event.id}`} className="text-xs">
                          {t("calendar:dayPanel.reasonLabel")}
                        </Label>
                        <Input
                          id={`cancel-${event.id}`}
                          className="h-8 text-xs"
                          value={reason}
                          aria-describedby={`cancel-${event.id}-hint`}
                          onChange={(change) => setReason(change.target.value)}
                        />
                        <p
                          id={`cancel-${event.id}-hint`}
                          className="text-[11px] text-muted-foreground"
                        >
                          {t("calendar:dayPanel.cancelHint")}
                        </p>
                        <div className="flex justify-end gap-1">
                          <Button
                            type="button"
                            size="xs"
                            variant="ghost"
                            onClick={() => setMode(null)}
                          >
                            {t("calendar:dayPanel.dismiss")}
                          </Button>
                          <Button
                            type="button"
                            size="xs"
                            variant="destructive"
                            disabled={busy || reason.trim() === ""}
                            onClick={() => void submitCancel(event.id)}
                          >
                            {t("calendar:dayPanel.actions.cancelConfirm")}
                          </Button>
                        </div>
                      </div>
                    ) : null}
                  </li>
                )
              })}
            </ul>
          )}

          <Button
            type="button"
            size="sm"
            variant="outline"
            className="w-full"
            onClick={() => onCreate(date)}
          >
            <PlusIcon aria-hidden="true" />
            {t("calendar:dayPanel.createForDay")}
          </Button>
        </div>
      </aside>
    </>
  )
}