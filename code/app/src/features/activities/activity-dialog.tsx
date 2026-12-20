import { zodResolver } from "@hookform/resolvers/zod"
import * as React from "react"
import { useForm, type FieldErrors } from "react-hook-form"
import { useTranslation } from "react-i18next"
import { z } from "zod"

import { CompanyPicker, type CompanyChoice } from "@/components/company-picker"
import { ContactPicker, type ContactChoice } from "@/components/contact-picker"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { Skeleton } from "@/components/ui/skeleton"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { ActivityEventList, CancellationNotice, ExternalIdsList } from "@/features/activities/activity-events"
import { LinksEditor } from "@/features/activities/activity-links-editor"
import {
  defaultDateTimeInput,
  isoFromDateTimeInput,
  toDateTimeInput,
} from "@/features/activities/dates"
import { useActivityOwners } from "@/features/activities/owners"
import {
  ACTIVITY_KINDS,
  ACTIVITY_PRIORITIES,
  ACTIVITY_TYPES,
  INTERACTION_OUTCOMES,
  type ActivityLink,
  type CreateActivityInput,
  type UpdateActivityInput,
} from "@/features/activities/types"
import {
  useActivityDetail,
  useCreateActivity,
  useUpdateActivity,
} from "@/features/activities/use-activity-mutations"
import { useToast } from "@/hooks/use-toast"
import { ApiError } from "@/lib/api"
import { cn } from "@/lib/utils"

/**
 * Alta y edición de una actividad (UI_UX §11: `ActivityDialog`).
 *
 * Un solo formulario para las dos naturalezas porque comparten el 90 % de los
 * campos; lo que cambia es la fecha (vencimiento vs. ocurrencia), el resultado
 * y la duración, que solo tienen sentido en una interacción ya ocurrida.
 *
 * **Tres pestañas** parten el formulario sin perder un solo campo:
 *
 * | Pestaña | Contenido |
 * |---|---|
 * | `general` | título, resumen, naturaleza, tipo y prioridad |
 * | `planning` | vencimiento/ocurrencia, recordatorio, propietario, resultado y duración |
 * | `context` | empresa, contacto, enlaces, ids externos y —en edición— auditoría y motivo de cancelación |
 *
 * Cuatro decisiones que no son obvias:
 *
 * 1. **`kind` solo se elige al crear.** El backend no lo acepta en `PATCH`
 *    (`400` por campo desconocido) porque cambiar la naturaleza de algo que ya
 *    ocurrió dejaría su estado y sus eventos sin sentido: se cancela y se crea
 *    otra. En edición el selector se pinta bloqueado y con la explicación.
 * 2. **La validación es previa al `fetch` y lleva a su pestaña.** Título vacío,
 *    tarea sin fecha o interacción sin ocurrencia no llegan a la red, y el
 *    primer campo inválido abre la pestaña que lo contiene: un error invisible
 *    en otra pestaña es indistinguible de «no pasa nada al guardar».
 * 3. **Cambiar de pestaña no borra nada.** El formulario es el mismo objeto
 *    (`shouldUnregister: false`) y los pickers/enlaces viven fuera de RHF, así
 *    que lo escrito en «General» sigue ahí al volver desde «Contexto».
 * 4. **En edición se precarga del detalle y solo se envía lo que cambia.** La
 *    fila del calendario no trae resumen, contactos ni duración; y un `PATCH`
 *    con todos los campos escribiría un evento «actualizado» en cada guardado
 *    aunque el usuario no tocara nada.
 */

const TITLE_MAX = 160
const SUMMARY_MAX = 2000
const HTTP_URL = /^https?:\/\//i

const activitySchema = z
  .object({
    kind: z.enum(ACTIVITY_KINDS),
    type: z.enum(ACTIVITY_TYPES),
    title: z
      .string()
      .max(TITLE_MAX, "activities:errors.titleTooLong")
      .refine((value) => value.trim().length > 0, "activities:errors.titleRequired"),
    summary: z.string().max(SUMMARY_MAX, "activities:errors.summaryTooLong"),
    when: z.string(),
    remind: z.string(),
    priority: z.enum(ACTIVITY_PRIORITIES),
    outcome: z.enum(INTERACTION_OUTCOMES).or(z.literal("")),
    duration: z.string(),
  })
  .superRefine((values, ctx) => {
    if (values.when.trim() === "") {
      ctx.addIssue({
        code: "custom",
        path: ["when"],
        message:
          values.kind === "task"
            ? "activities:errors.dateRequired"
            : "activities:errors.occurredRequired",
      })
    }

    const duration = values.duration.trim()
    if (duration === "") return
    if (values.kind !== "interaction") {
      ctx.addIssue({
        code: "custom",
        path: ["duration"],
        message: "activities:errors.durationOnlyInteraction",
      })
      return
    }
    if (!/^\d+$/.test(duration)) {
      ctx.addIssue({
        code: "custom",
        path: ["duration"],
        message: "activities:errors.durationInvalid",
      })
    }
  })

type ActivityFormValues = z.infer<typeof activitySchema>

const TAB_IDS = ["general", "planning", "context"] as const
type TabId = (typeof TAB_IDS)[number]

/** Qué pestaña contiene cada campo: un error tiene que poder verse. */
const FIELD_TABS: Record<keyof ActivityFormValues, TabId> = {
  kind: "general",
  type: "general",
  title: "general",
  summary: "general",
  priority: "general",
  when: "planning",
  remind: "planning",
  outcome: "planning",
  duration: "planning",
}

/** Mismo alto y borde que `Input`, para el textarea que shadcn no trae. */
const TEXTAREA_CLASS =
  "min-h-16 w-full resize-y rounded-md border border-input bg-transparent px-3 py-2 text-base shadow-xs outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 aria-invalid:border-destructive md:text-sm dark:bg-input/30"

/** Select nativo: el sistema de diseño no trae `ui/select.tsx` todavía. */
const SELECT_CLASS =
  "h-9 w-full rounded-md border border-input bg-transparent px-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 aria-invalid:border-destructive dark:bg-input/30"

export type ActivityDialogProps = {
  open: boolean
  onOpenChange: (open: boolean) => void
  /** Día (`yyyy-MM-dd` local) con el que se precarga el alta; hoy si falta. */
  initialDay?: string | null
  /** Con id, el mismo diálogo edita en vez de crear. */
  activityId?: string | null
  /** Empresa ya puesta en el alta (la ficha 360 abre el diálogo desde su botón). */
  initialCompany?: CompanyChoice
  /** Contacto ya puesto en el alta desde una ficha de contacto. */
  initialContact?: ContactChoice
}

function localDayKey(date: Date) {
  const pad = (value: number) => String(value).padStart(2, "0")
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`
}

function blankValues(day: string): ActivityFormValues {
  return {
    kind: "task",
    type: "call",
    title: "",
    summary: "",
    when: defaultDateTimeInput(day),
    remind: "",
    priority: "normal",
    outcome: "",
    duration: "",
  }
}

function sameInstant(left: string | null | undefined, right: string | null) {
  if (!left || !right) return left === right
  return new Date(left).getTime() === new Date(right).getTime()
}

/** `links` se compara entero: el `PATCH` reemplaza la lista, no la mezcla. */
function sameLinks(left: ActivityLink[], right: ActivityLink[]) {
  if (left.length !== right.length) return false
  return left.every(
    (link, index) => link.label === right[index].label && link.url === right[index].url
  )
}

function asLinks(value: ActivityLink[] | undefined): ActivityLink[] {
  return (value ?? []).map((link) => ({ label: link.label ?? "", url: link.url ?? "" }))
}

export function ActivityDialog({
  open,
  onOpenChange,
  initialDay,
  activityId = null,
  initialCompany = null,
  initialContact = null,
}: ActivityDialogProps) {
  const { t } = useTranslation()
  const { toast } = useToast()

  const isEdit = Boolean(activityId)
  const create = useCreateActivity()
  const update = useUpdateActivity(activityId ?? "")
  const detail = useActivityDetail(open ? activityId : null, open)
  const { reset: resetCreate } = create
  const { reset: resetUpdate } = update

  const [tab, setTab] = React.useState<TabId>("general")
  const [company, setCompany] = React.useState<CompanyChoice>(initialCompany)
  const [contact, setContact] = React.useState<ContactChoice>(initialContact)
  const [ownerId, setOwnerId] = React.useState<string>("")
  const [links, setLinks] = React.useState<ActivityLink[]>([])
  const [linksError, setLinksError] = React.useState<string | null>(null)

  const {
    register,
    handleSubmit,
    reset,
    watch,
    setFocus,
    formState: { errors, isSubmitting },
  } = useForm<ActivityFormValues>({
    resolver: zodResolver(activitySchema),
    // Un campo desmontado por el cambio de pestaña conserva su valor: el
    // formulario es uno solo aunque se pinte por partes.
    shouldUnregister: false,
    defaultValues: blankValues(initialDay ?? localDayKey(new Date())),
  })

  const kind = watch("kind")

  // El propietario solo se pide cuando la pestaña que lo pinta está a la vista.
  const owners = useActivityOwners(open && tab === "planning")

  // Primitivos, no el objeto: un `{id, name}` nuevo en cada render del padre
  // reiniciaría el formulario mientras el usuario escribe.
  const presetCompanyId = initialCompany?.id ?? null
  const presetCompanyName = initialCompany?.name ?? null
  const presetContactId = initialContact?.id ?? null
  const presetContactName = initialContact?.name ?? null

  // Un alta empieza limpia en cada apertura: ni valores viejos ni error viejo.
  // En edición el formulario espera al detalle (ver el efecto de abajo): pintar
  // los campos vacíos y rellenarlos después haría parpadear el diálogo.
  React.useEffect(() => {
    if (!open || isEdit) return
    reset(blankValues(initialDay ?? localDayKey(new Date())))
    setTab("general")
    setCompany(
      presetCompanyId ? { id: presetCompanyId, name: presetCompanyName ?? presetCompanyId } : null
    )
    setContact(
      presetContactId
        ? { id: presetContactId, name: presetContactName ?? presetContactId }
        : null
    )
    setOwnerId("")
    setLinks([])
    setLinksError(null)
    resetCreate()
    resetUpdate()
  }, [
    open,
    isEdit,
    initialDay,
    presetCompanyId,
    presetCompanyName,
    presetContactId,
    presetContactName,
    reset,
    resetCreate,
    resetUpdate,
  ])

  // El detalle es la única fuente fiable para precargar una edición.
  React.useEffect(() => {
    if (!open || !isEdit || !detail.data) return
    const data = detail.data
    reset({
      kind: data.kind,
      type: data.type,
      title: data.title,
      summary: data.summary ?? "",
      when: toDateTimeInput(data.kind === "task" ? data.due_at : data.occurred_at),
      remind: toDateTimeInput(data.remind_at),
      priority: data.priority,
      outcome: data.outcome ?? "",
      duration: data.duration_min === undefined ? "" : String(data.duration_min),
    })
    setTab("general")
    setCompany(data.company ? { id: data.company.id, name: data.company.name } : null)
    setContact(
      data.contacts[0]
        ? { id: data.contacts[0].id, name: data.contacts[0].full_name }
        : null
    )
    setOwnerId(data.owner_id ?? "")
    setLinks(asLinks(data.links))
    setLinksError(null)
    resetCreate()
    resetUpdate()
  }, [open, isEdit, detail.data, reset, resetCreate, resetUpdate])

  const mutation = isEdit ? update : create

  const failure = mutation.isError
    ? mutation.error instanceof ApiError
      ? mutation.error.isUnreachable
        ? t("activities:errors.network")
        : mutation.error.isUnauthorized
          ? t("activities:errors.session")
          : mutation.error.status === 403 && mutation.error.code === "do_not_contact"
            ? t("activities:errors.doNotContact")
            : mutation.error.status === 422 && mutation.error.code === "rule_violation"
              ? t("activities:errors.ruleViolation")
              : mutation.error.status === 404
                ? t("activities:errors.notFound")
                : mutation.error.status === 400
                  ? t("activities:errors.validation")
                  : t("activities:errors.generic")
      : t("activities:errors.generic")
    : null

  /** Filas completas: una sin URL no es un enlace y no viaja. */
  const cleanLinks = links
    .map((link) => ({
      label: link.label.trim() || link.url.trim(),
      url: link.url.trim(),
    }))
    .filter((link) => link.url !== "")

  const onSubmit = handleSubmit(
    async (values) => {
      setLinksError(null)

      const badLink = cleanLinks.find((link) => !HTTP_URL.test(link.url))
      if (badLink) {
        setLinksError(t("activities:dialog.links.invalid"))
        setTab("context")
        return
      }

      const iso = isoFromDateTimeInput(values.when)
      if (!iso) return

      const remindIso = values.remind.trim() === "" ? null : isoFromDateTimeInput(values.remind)
      const title = values.title.trim()
      const summary = values.summary.trim()

      if (activityId && detail.data) {
        const current = detail.data
        const payload: UpdateActivityInput = {}

        if (values.type !== current.type) payload.type = values.type
        if (title !== current.title) payload.title = title
        if (summary !== (current.summary ?? "")) payload.summary = summary || null
        if (values.priority !== current.priority) payload.priority = values.priority

        const nextCompany = company?.id ?? null
        if (nextCompany !== (current.company?.id ?? null)) payload.company_id = nextCompany

        const nextContacts = contact ? [contact.id] : []
        if (nextContacts.join(",") !== current.contact_ids.join(",")) {
          payload.contact_ids = nextContacts
        }

        const currentIso = current.kind === "task" ? current.due_at : current.occurred_at
        if (!sameInstant(iso, currentIso)) {
          if (current.kind === "task") payload.due_at = iso
          else payload.occurred_at = iso
        }

        if (!sameInstant(remindIso, current.remind_at ?? null)) {
          payload.remind_at = remindIso
        }

        const nextOwner = ownerId === "" ? null : ownerId
        if (nextOwner !== (current.owner_id ?? null)) payload.owner_id = nextOwner

        if (!sameLinks(cleanLinks, asLinks(current.links))) payload.links = cleanLinks

        if (current.kind === "interaction") {
          const outcome = values.outcome === "" ? null : values.outcome
          if (outcome !== (current.outcome ?? null)) payload.outcome = outcome

          const duration = values.duration.trim() === "" ? null : Number(values.duration)
          if (duration !== (current.duration_min ?? null)) payload.duration_min = duration
        }

        if (Object.keys(payload).length === 0) {
          onOpenChange(false)
          return
        }

        try {
          await update.mutateAsync(payload)
          toast({ title: t("activities:dialog.updated") })
          onOpenChange(false)
        } catch {
          // El error vive en la mutación y se pinta bajo los campos.
        }
        return
      }

      const payload: CreateActivityInput = {
        kind: values.kind,
        type: values.type,
        title,
        priority: values.priority,
      }
      if (summary) payload.summary = summary
      if (company) payload.company_id = company.id
      if (contact) payload.contact_ids = [contact.id]
      if (remindIso) payload.remind_at = remindIso
      if (ownerId !== "") payload.owner_id = ownerId
      if (cleanLinks.length > 0) payload.links = cleanLinks

      if (values.kind === "task") {
        payload.due_at = iso
      } else {
        payload.occurred_at = iso
        if (values.outcome !== "") payload.outcome = values.outcome
        if (values.duration.trim() !== "") payload.duration_min = Number(values.duration)
      }

      try {
        await create.mutateAsync(payload)
        toast({ title: t("activities:dialog.created") })
        onOpenChange(false)
      } catch {
        // El error vive en la mutación y se pinta bajo los campos.
      }
    },
    // Un error en otra pestaña sería invisible: se abre la que lo contiene y se
    // enfoca el primer campo inválido.
    (invalid: FieldErrors<ActivityFormValues>) => {
      const names = Object.keys(invalid) as Array<keyof ActivityFormValues>
      const target = names.map((name) => FIELD_TABS[name]).find(Boolean) ?? "general"
      setTab(target)
      const first = names[0]
      if (first) {
        window.requestAnimationFrame(() => {
          try {
            setFocus(first)
          } catch {
            // El campo aún no está montado: el foco es una mejora, no un requisito.
          }
        })
      }
    }
  )

  const titleError = errors.title?.message
  const whenError = errors.when?.message
  const summaryError = errors.summary?.message
  const durationError = errors.duration?.message
  const remindError = errors.remind?.message

  const isLoadingDetail = isEdit && detail.isPending
  const detailFailed = isEdit && detail.isError
  const locked = isEdit
  const current = detail.data

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        closeLabel={t("actions.close")}
        className="max-h-[90vh] overflow-y-auto sm:max-w-3xl"
      >
        <DialogHeader>
          <DialogTitle>
            {isEdit ? t("activities:dialog.editTitle") : t("activities:dialog.createTitle")}
          </DialogTitle>
          <DialogDescription>
            {isEdit
              ? t("activities:dialog.editDescription")
              : t("activities:dialog.createDescription")}
          </DialogDescription>
        </DialogHeader>

        {isLoadingDetail ? (
          <div className="space-y-2" data-testid="activity-dialog-loading">
            <Skeleton className="h-9 w-full" />
            <Skeleton className="h-9 w-full" />
            <Skeleton className="h-16 w-full" />
          </div>
        ) : detailFailed ? (
          <p role="alert" className="text-sm text-destructive">
            {t("activities:errors.detailFailed")}
          </p>
        ) : (
          <form onSubmit={onSubmit} className="space-y-4" noValidate>
            <Tabs value={tab} onValueChange={(value) => setTab(value as TabId)}>
              <TabsList className="w-full">
                <TabsTrigger value="general">{t("activities:dialog.tabs.general")}</TabsTrigger>
                <TabsTrigger value="planning">{t("activities:dialog.tabs.planning")}</TabsTrigger>
                <TabsTrigger value="context">{t("activities:dialog.tabs.context")}</TabsTrigger>
              </TabsList>

              {/* ── General ─────────────────────────────────────────────── */}
              <TabsContent value="general" className="space-y-4 pt-2">
                <fieldset className="space-y-1.5">
                  <legend className="mb-1.5 text-sm font-medium">
                    {t("activities:dialog.kindLabel")}
                  </legend>
                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                    {ACTIVITY_KINDS.map((value) => (
                      <label
                        key={value}
                        className={cn(
                          "flex cursor-pointer items-start gap-2 rounded-md border p-2.5 text-sm transition-colors",
                          kind === value ? "border-primary bg-primary/5" : "hover:bg-muted/40",
                          locked && "cursor-not-allowed opacity-70"
                        )}
                      >
                        <input
                          type="radio"
                          value={value}
                          disabled={locked}
                          className="mt-0.5 accent-primary"
                          {...register("kind")}
                        />
                        <span className="min-w-0">
                          <span className="block font-medium">
                            {t(`activities:dialog.kind.${value}`)}
                          </span>
                          <span className="block text-xs text-muted-foreground">
                            {t(`activities:dialog.kind.${value}Hint`)}
                          </span>
                        </span>
                      </label>
                    ))}
                  </div>
                  {locked ? (
                    <p className="text-xs text-muted-foreground">
                      {t("activities:dialog.kindLocked")}
                    </p>
                  ) : null}
                </fieldset>

                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <div className="space-y-1.5">
                    <Label htmlFor="activity-type">{t("activities:dialog.typeLabel")}</Label>
                    <select id="activity-type" className={SELECT_CLASS} {...register("type")}>
                      {ACTIVITY_TYPES.map((value) => (
                        <option key={value} value={value}>
                          {t(`calendar:event.type.${value}`)}
                        </option>
                      ))}
                    </select>
                  </div>

                  <div className="space-y-1.5">
                    <Label htmlFor="activity-priority">
                      {t("activities:dialog.priorityLabel")}
                    </Label>
                    <select
                      id="activity-priority"
                      className={SELECT_CLASS}
                      {...register("priority")}
                    >
                      {ACTIVITY_PRIORITIES.map((value) => (
                        <option key={value} value={value}>
                          {t(`calendar:event.priority.${value}`)}
                        </option>
                      ))}
                    </select>
                  </div>
                </div>

                <div className="space-y-1.5">
                  <Label htmlFor="activity-title">{t("activities:dialog.titleLabel")}</Label>
                  <Input
                    id="activity-title"
                    autoComplete="off"
                    aria-invalid={titleError ? true : undefined}
                    aria-describedby={titleError ? "activity-title-error" : undefined}
                    placeholder={t("activities:dialog.titlePlaceholder")}
                    {...register("title")}
                  />
                  {titleError ? (
                    <p id="activity-title-error" className="text-sm text-destructive">
                      {t(titleError)}
                    </p>
                  ) : null}
                </div>

                <div className="space-y-1.5">
                  <Label htmlFor="activity-summary">
                    {t("activities:dialog.summaryLabel")}
                    <span className="text-xs font-normal text-muted-foreground">
                      {t("activities:dialog.optional")}
                    </span>
                  </Label>
                  <textarea
                    id="activity-summary"
                    rows={4}
                    className={TEXTAREA_CLASS}
                    aria-invalid={summaryError ? true : undefined}
                    aria-describedby={summaryError ? "activity-summary-error" : undefined}
                    placeholder={t("activities:dialog.summaryPlaceholder")}
                    {...register("summary")}
                  />
                  {summaryError ? (
                    <p id="activity-summary-error" className="text-sm text-destructive">
                      {t(summaryError)}
                    </p>
                  ) : null}
                </div>
              </TabsContent>

              {/* ── Planificación ───────────────────────────────────────── */}
              <TabsContent value="planning" className="space-y-4 pt-2">
                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <div className="space-y-1.5">
                    <Label htmlFor="activity-when">
                      {kind === "task"
                        ? t("activities:dialog.dueLabel")
                        : t("activities:dialog.occurredLabel")}
                    </Label>
                    <Input
                      id="activity-when"
                      type="datetime-local"
                      aria-invalid={whenError ? true : undefined}
                      aria-describedby={whenError ? "activity-when-error" : undefined}
                      {...register("when")}
                    />
                    {whenError ? (
                      <p id="activity-when-error" className="text-sm text-destructive">
                        {t(whenError)}
                      </p>
                    ) : null}
                    {isEdit && current?.previous_due_at ? (
                      <p className="text-xs text-muted-foreground">
                        {t("activities:dialog.previousDue", {
                          date: toDateTimeInput(current.previous_due_at),
                        })}
                      </p>
                    ) : null}
                  </div>

                  <div className="space-y-1.5">
                    <Label htmlFor="activity-remind">
                      {t("activities:dialog.remindLabel")}
                      <span className="text-xs font-normal text-muted-foreground">
                        {t("activities:dialog.optional")}
                      </span>
                    </Label>
                    <Input
                      id="activity-remind"
                      type="datetime-local"
                      aria-invalid={remindError ? true : undefined}
                      aria-describedby={remindError ? "activity-remind-error" : undefined}
                      {...register("remind")}
                    />
                    {remindError ? (
                      <p id="activity-remind-error" className="text-sm text-destructive">
                        {t(remindError)}
                      </p>
                    ) : null}
                    <p className="text-xs text-muted-foreground">
                      {t("activities:dialog.remindHint")}
                    </p>
                  </div>
                </div>

                <div className="space-y-1.5">
                  <Label htmlFor="activity-owner">{t("activities:dialog.ownerLabel")}</Label>
                  {owners.isError ? (
                    <div className="space-y-1">
                      <p className="font-mono text-xs">
                        {ownerId || t("activities:dialog.ownerUnassigned")}
                      </p>
                      <p className="text-xs text-muted-foreground">
                        {t("activities:dialog.ownerListFailed")}
                      </p>
                    </div>
                  ) : (
                    <select
                      id="activity-owner"
                      className={SELECT_CLASS}
                      value={ownerId}
                      disabled={owners.isLoading}
                      onChange={(event) => setOwnerId(event.target.value)}
                    >
                      <option value="">{t("activities:dialog.ownerUnassigned")}</option>
                      {owners.owners.map((owner) => (
                        <option key={owner.id} value={owner.id}>
                          {owner.name}
                        </option>
                      ))}
                      {/* Un dueño fuera de la lista (desactivado) no desaparece:
                          se pinta su id para no reasignar sin querer. */}
                      {ownerId && !owners.owners.some((owner) => owner.id === ownerId) ? (
                        <option value={ownerId}>{ownerId}</option>
                      ) : null}
                    </select>
                  )}
                  <p className="text-xs text-muted-foreground">
                    {t("activities:dialog.ownerHint")}
                  </p>
                </div>

                {kind === "interaction" ? (
                  <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                    <div className="space-y-1.5">
                      <Label htmlFor="activity-outcome">
                        {t("activities:dialog.outcomeLabel")}
                      </Label>
                      <select
                        id="activity-outcome"
                        className={SELECT_CLASS}
                        {...register("outcome")}
                      >
                        <option value="">{t("activities:dialog.outcomeNone")}</option>
                        {INTERACTION_OUTCOMES.map((value) => (
                          <option key={value} value={value}>
                            {t(`activities:dialog.outcome.${value}`)}
                          </option>
                        ))}
                      </select>
                      <p className="text-xs text-muted-foreground">
                        {t("activities:dialog.outcomeHint")}
                      </p>
                    </div>

                    <div className="space-y-1.5">
                      <Label htmlFor="activity-duration">
                        {t("activities:dialog.durationLabel")}
                        <span className="text-xs font-normal text-muted-foreground">
                          {t("activities:dialog.optional")}
                        </span>
                      </Label>
                      <Input
                        id="activity-duration"
                        type="number"
                        min={0}
                        step={1}
                        inputMode="numeric"
                        aria-invalid={durationError ? true : undefined}
                        aria-describedby={durationError ? "activity-duration-error" : undefined}
                        placeholder={t("activities:dialog.durationPlaceholder")}
                        {...register("duration")}
                      />
                      {durationError ? (
                        <p id="activity-duration-error" className="text-sm text-destructive">
                          {t(durationError)}
                        </p>
                      ) : null}
                    </div>
                  </div>
                ) : (
                  <p className="text-xs text-muted-foreground">
                    {t("activities:dialog.taskHint")}
                  </p>
                )}
              </TabsContent>

              {/* ── Contexto ────────────────────────────────────────────── */}
              <TabsContent value="context" className="space-y-4 pt-2">
                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <CompanyPicker
                    id="activity-company"
                    label={t("activities:dialog.companyLabel")}
                    placeholder={t("activities:dialog.companyPlaceholder")}
                    value={company}
                    onChange={setCompany}
                  />
                  <ContactPicker
                    id="activity-contact"
                    label={t("activities:dialog.contactLabel")}
                    placeholder={t("activities:dialog.contactPlaceholder")}
                    value={contact}
                    onChange={setContact}
                  />
                </div>

                <LinksEditor
                  id="activity-links"
                  label={t("activities:dialog.links.title")}
                  hint={t("activities:dialog.links.hint")}
                  value={links}
                  onChange={(next) => {
                    setLinks(next)
                    if (linksError) setLinksError(null)
                  }}
                  error={linksError}
                />

                {isEdit && current?.status === "cancelled" ? (
                  <CancellationNotice reason={current.cancellation_reason} />
                ) : null}

                {isEdit && current?.external_ids ? (
                  <ExternalIdsList externalIds={current.external_ids} />
                ) : null}

                {isEdit && current ? <ActivityEventList events={current.events ?? []} /> : null}

                {isEdit && current ? (
                  <p className="text-xs text-muted-foreground">
                    <Badge variant="outline" className="mr-1.5">
                      {t(`activities:status.${current.status}`)}
                    </Badge>
                    {t("activities:dialog.contextHint")}
                  </p>
                ) : null}
              </TabsContent>
            </Tabs>

            {failure ? (
              <p
                role="alert"
                className="text-sm text-destructive"
                data-testid="activity-dialog-error"
              >
                {failure}
              </p>
            ) : null}

            <DialogFooter>
              <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
                {t("actions.cancel")}
              </Button>
              <Button type="submit" disabled={isSubmitting || mutation.isPending} loading={mutation.isPending}>
                {mutation.isPending
                  ? isEdit
                    ? t("activities:dialog.saving")
                    : t("activities:dialog.creating")
                  : isEdit
                    ? t("activities:dialog.save")
                    : t("activities:dialog.submit")}
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  )
}
