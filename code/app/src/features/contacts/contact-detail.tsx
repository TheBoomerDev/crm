import {
  AlertTriangleIcon,
  ArrowLeftIcon,
  BuildingIcon,
  LinkIcon,
  MailIcon,
  MoreHorizontalIcon,
  NotebookIcon,
  PhoneIcon,
  PlusIcon,
} from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"
import { Link, useParams, useSearchParams } from "react-router-dom"

import { EmptyState } from "@/components/empty-state"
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
import { Label } from "@/components/ui/label"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { Skeleton } from "@/components/ui/skeleton"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { ContactRoleBadge, ContactStatusBadge } from "@/features/contacts/contact-badges"
import { ContactFormDialog } from "@/features/contacts/contact-form-dialog"
import { ActivityDialog } from "@/features/activities/activity-dialog"
import type { ContactCompany, ContactDetail as ContactDetailData } from "@/features/contacts/types"
import {
  useArchiveContact,
  useContactDetail,
  useContactTimeline,
  useRestoreContact,
  useUpdateContact,
} from "@/features/contacts/use-contacts"
import { TimelinePanel } from "@/features/timeline/timeline-panel"
import { useToast } from "@/hooks/use-toast"
import { ApiError } from "@/lib/api"
import { formatDay } from "@/lib/dates"

const CONTACTS_ROUTE = "/contacts"
/** Relaciones de `companies` que la ficha sabe nombrar sin inventar copy. */
const KNOWN_RELATIONSHIPS = ["prospect", "client", "past", "partner", "other"]

/** Separador de un dato ausente: se ve el hueco, no un valor falso. */
const MISSING = "—"

export const CONTACT_TABS = ["summary", "channels", "activity", "notes"] as const
export type ContactTab = (typeof CONTACT_TABS)[number]
export const DEFAULT_CONTACT_TAB: ContactTab = "summary"

/** La pestaña vive en `?tab=`; una desconocida cae en `summary`. */
export function readContactTab(params: URLSearchParams): ContactTab {
  const value = params.get("tab")
  return (CONTACT_TABS as readonly string[]).includes(value ?? "")
    ? (value as ContactTab)
    : DEFAULT_CONTACT_TAB
}

function DetailSkeleton() {
  return (
    <div className="space-y-6" aria-busy="true">
      <Skeleton className="h-8 w-36" />
      <div className="space-y-2">
        <Skeleton className="h-9 w-64" />
        <Skeleton className="h-4 w-80" />
      </div>
      <div className="grid gap-4 lg:grid-cols-[minmax(0,1fr)_18rem]">
        <Skeleton className="h-40 w-full" />
        <Skeleton className="h-40 w-full" />
      </div>
      <Skeleton className="h-32 w-full" />
    </div>
  )
}

/** `tel:` solo con dígitos y el `+` inicial: los espacios rompen el enlace. */
function telHref(phone: string) {
  const digits = phone.replace(/[^\d+]/g, "")
  return `tel:${digits}`
}

/** LinkedIn puede venir como `in/slug`; el enlace siempre necesita esquema. */
function linkedinHref(value: string) {
  if (/^https?:\/\//i.test(value)) return value
  const path = value.replace(/^\/+/, "")
  return path.startsWith("in/") || path.startsWith("company/")
    ? `https://www.linkedin.com/${path}`
    : `https://www.linkedin.com/in/${path}`
}

function ChannelRow({
  icon: Icon,
  label,
  children,
}: {
  icon: typeof MailIcon
  label: string
  children: React.ReactNode
}) {
  return (
    <div className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5 text-sm">
      <span className="flex w-28 shrink-0 items-center gap-1.5 text-xs text-muted-foreground">
        <Icon className="size-3.5" aria-hidden="true" />
        {label}
      </span>
      <span className="min-w-0 break-all">{children}</span>
    </div>
  )
}

/**
 * Canales de contacto: email, teléfono/móvil y LinkedIn. Solo se pinta lo que
 * la ficha trae; un canal vacío se declara, no se rellena con un placeholder
 * que parezca un dato.
 */
function Channels({
  contact,
  onAddChannel,
}: {
  contact: ContactDetailData
  onAddChannel?: () => void
}) {
  const { t } = useTranslation()

  return (
    <section className="space-y-2 rounded-lg border bg-card px-4 py-3">
      <div className="flex items-center justify-between gap-2">
        <h2 className="text-sm font-semibold">{t("contacts:detail.channels.title")}</h2>
        {onAddChannel ? (
          <Button size="sm" variant="outline" onClick={onAddChannel}>
            <PlusIcon className="size-4" aria-hidden="true" />
            {t("contacts:detail.channels.add")}
          </Button>
        ) : null}
      </div>

      <ChannelRow icon={MailIcon} label={t("contacts:detail.channels.email")}>
        {contact.email ? (
          <a href={`mailto:${contact.email}`} className="underline-offset-4 hover:underline">
            {contact.email}
          </a>
        ) : (
          <span className="text-muted-foreground">{t("contacts:detail.channels.noEmail")}</span>
        )}
      </ChannelRow>

      {contact.emails_secondary.length > 0 ? (
        <ChannelRow icon={MailIcon} label={t("contacts:detail.channels.secondaryEmail")}>
          <span className="flex flex-col">
            {contact.emails_secondary.map((email) => (
              <a
                key={email}
                href={`mailto:${email}`}
                className="underline-offset-4 hover:underline"
              >
                {email}
              </a>
            ))}
          </span>
        </ChannelRow>
      ) : null}

      <ChannelRow icon={PhoneIcon} label={t("contacts:detail.channels.phone")}>
        {contact.phone ? (
          <a href={telHref(contact.phone)} className="underline-offset-4 hover:underline">
            {contact.phone}
          </a>
        ) : (
          <span className="text-muted-foreground">{t("contacts:detail.channels.noPhone")}</span>
        )}
      </ChannelRow>

      {contact.mobile ? (
        <ChannelRow icon={PhoneIcon} label={t("contacts:detail.channels.mobile")}>
          <a href={telHref(contact.mobile)} className="underline-offset-4 hover:underline">
            {contact.mobile}
          </a>
        </ChannelRow>
      ) : null}

      <ChannelRow icon={LinkIcon} label={t("contacts:detail.channels.linkedin")}>
        {contact.linkedin ? (
          <a
            href={linkedinHref(contact.linkedin)}
            target="_blank"
            rel="noreferrer noopener"
            className="underline-offset-4 hover:underline"
          >
            {contact.linkedin}
          </a>
        ) : (
          <span className="text-muted-foreground">{t("contacts:detail.channels.noLinkedin")}</span>
        )}
      </ChannelRow>
    </section>
  )
}

/** Bloque de empresa enlazada; sin empresa viva se dice, no se deja vacío. */
function CompanyBlock({ company }: { company: ContactCompany | null }) {
  const { t } = useTranslation()

  return (
    <aside className="space-y-2 rounded-lg border bg-card px-4 py-3">
      <h2 className="flex items-center gap-1.5 text-sm font-semibold">
        <BuildingIcon className="size-4 text-muted-foreground" aria-hidden="true" />
        {t("contacts:detail.company.title")}
      </h2>

      {company ? (
        <div className="space-y-1">
          <Link
            to={`/companies/${company.id}`}
            className="text-sm font-medium underline-offset-4 hover:underline"
          >
            {company.name}
          </Link>
          {company.domain ? (
            <p className="text-xs text-muted-foreground">{company.domain}</p>
          ) : null}
          {company.relationship && KNOWN_RELATIONSHIPS.includes(company.relationship) ? (
            <Badge variant="outline">
              {t(`companies:relationship.${company.relationship}`)}
            </Badge>
          ) : null}
          {company.city || company.country ? (
            <p className="text-xs text-muted-foreground">
              {[company.city, company.country].filter(Boolean).join(" · ")}
            </p>
          ) : null}
        </div>
      ) : (
        <div className="space-y-1">
          <p className="text-sm text-muted-foreground">{t("contacts:detail.company.none")}</p>
          <p className="text-xs text-muted-foreground">{t("contacts:detail.company.noneHint")}</p>
        </div>
      )}
    </aside>
  )
}

/** Fila de la ficha: etiqueta a la izquierda, valor (o `—`) a la derecha. */
function FactRow({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex flex-wrap items-baseline justify-between gap-2 py-1.5">
      <dt className="shrink-0 text-xs text-muted-foreground">{label}</dt>
      <dd className="min-w-0 text-right text-sm">{children}</dd>
    </div>
  )
}

/**
 * Resumen: solo campos que la API devuelve (`job_title`, `company`,
 * `owner_id`, `status`, `tags`). Un campo ausente se pinta como `—` en vez de
 * desaparecer sin explicación: aquí el hueco es información.
 */
function SummaryPanel({ contact }: { contact: ContactDetailData }) {
  const { t } = useTranslation()

  return (
    <section className="space-y-2 rounded-lg border bg-card px-4 py-3">
      <h2 className="text-sm font-semibold">{t("contacts:detail.summary.title")}</h2>
      <dl className="divide-y" data-testid="contact-facts">
        <FactRow label={t("contacts:detail.summary.jobTitle")}>
          {contact.job_title ?? <span className="text-muted-foreground">{MISSING}</span>}
        </FactRow>

        <FactRow label={t("contacts:detail.summary.company")}>
          {/* El enlace vive en el bloque «Empresa» del lateral: repetirlo aquí
              daría dos enlaces con el mismo destino y el mismo nombre. */}
          {contact.company ? (
            contact.company.name
          ) : (
            <span className="text-muted-foreground">{MISSING}</span>
          )}
        </FactRow>

        <FactRow label={t("contacts:detail.summary.owner")}>
          {contact.owner_id ? (
            <span className="font-mono text-xs">{contact.owner_id}</span>
          ) : (
            <span className="text-muted-foreground">{MISSING}</span>
          )}
        </FactRow>

        <FactRow label={t("contacts:detail.summary.status")}>
          {contact.status ? t(`contacts:status.${contact.status}`) : MISSING}
        </FactRow>

        <FactRow label={t("contacts:detail.summary.tags")}>
          {contact.tags.length > 0 ? (
            <span className="flex flex-wrap justify-end gap-1">
              {contact.tags.map((tag) => (
                <Badge key={tag} variant="secondary">
                  {tag}
                </Badge>
              ))}
            </span>
          ) : (
            <span className="text-muted-foreground">{t("contacts:detail.summary.noTags")}</span>
          )}
        </FactRow>
      </dl>
    </section>
  )
}

/**
 * Notas y metadatos: `notes`, `source`, `locale`, `external_ids` y quién lo
 * tocó por última vez. El consentimiento no viaja en el contacto de la API, así
 * que no se pinta: un «sin consentimiento» inventado sería peor que el hueco.
 */
function NotesPanel({
  contact,
  onAddNote,
}: {
  contact: ContactDetailData
  onAddNote?: () => void
}) {
  const { t } = useTranslation()
  const notes = contact.notes?.trim() ?? ""
  const externalIds = Object.entries(contact.external_ids ?? {})
  const hasMeta = Boolean(
    contact.source || contact.locale || externalIds.length > 0 || contact.updated_by
  )

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between gap-2">
        <h2 className="text-sm font-semibold">{t("contacts:detail.notes.title")}</h2>
        {onAddNote ? (
          <Button size="sm" variant="outline" onClick={onAddNote}>
            <PlusIcon className="size-4" aria-hidden="true" />
            {t("contacts:detail.notes.add")}
          </Button>
        ) : null}
      </div>

      {notes === "" && !hasMeta ? (
        <EmptyState
          icon={NotebookIcon}
          title={t("contacts:detail.notes.emptyTitle")}
          description={t("contacts:detail.notes.emptyDescription")}
        />
      ) : null}

      {notes !== "" ? (
        <section className="space-y-2 rounded-lg border bg-card px-4 py-3">
          <p className="text-sm whitespace-pre-wrap">{notes}</p>
        </section>
      ) : null}

      {hasMeta ? (
        <section className="space-y-2 rounded-lg border bg-card px-4 py-3">
          <h3 className="text-sm font-semibold">{t("contacts:detail.notes.metaTitle")}</h3>
          <dl className="divide-y" data-testid="contact-meta">
            {contact.source ? (
              <FactRow label={t("contacts:detail.notes.source")}>{contact.source}</FactRow>
            ) : null}
            {contact.locale ? (
              <FactRow label={t("contacts:detail.notes.locale")}>
                <span className="font-mono text-xs">{contact.locale}</span>
              </FactRow>
            ) : null}
            {contact.updated_by ? (
              <FactRow label={t("contacts:detail.notes.updatedBy")}>
                <span className="font-mono text-xs">{contact.updated_by}</span>
              </FactRow>
            ) : null}
            {externalIds.map(([key, value]) => (
              <FactRow key={key} label={key}>
                <span className="font-mono text-xs">{value}</span>
              </FactRow>
            ))}
          </dl>
        </section>
      ) : null}
    </div>
  )
}

function ContactNotesDialog({
  open,
  onOpenChange,
  contact,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  contact: ContactDetailData
}) {
  const { t } = useTranslation()
  const { toast } = useToast()
  const update = useUpdateContact(contact.id)
  const [note, setNote] = React.useState("")
  const [validationError, setValidationError] = React.useState(false)
  const { reset } = update

  React.useEffect(() => {
    if (!open) return
    setNote("")
    setValidationError(false)
    reset()
  }, [open, reset])

  const onSubmit = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    const addition = note.trim()
    if (!addition) {
      setValidationError(true)
      return
    }

    const existing = contact.notes?.trim() ?? ""
    const notes = existing ? `${existing}\n\n${addition}` : addition
    try {
      await update.mutateAsync({ notes })
      toast({ title: t("contacts:detail.notes.added") })
      onOpenChange(false)
    } catch {
      // Keep the form open and show the mutation error below.
    }
  }

  const failure = update.isError ? t("contacts:detail.notes.addFailed") : null

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={t("actions.close")}>
        <DialogHeader>
          <DialogTitle>{t("contacts:detail.notes.addTitle")}</DialogTitle>
          <DialogDescription>{t("contacts:detail.notes.addDescription")}</DialogDescription>
        </DialogHeader>
        <form className="space-y-4" noValidate onSubmit={(event) => void onSubmit(event)}>
          <div className="space-y-1.5">
            <Label htmlFor="contact-note">{t("contacts:detail.notes.noteLabel")}</Label>
            <textarea
              id="contact-note"
              rows={5}
              value={note}
              onChange={(event) => {
                setNote(event.target.value)
                setValidationError(false)
              }}
              aria-invalid={validationError ? true : undefined}
              aria-describedby={validationError ? "contact-note-error" : undefined}
              className="w-full rounded-md border border-input bg-transparent px-3 py-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"
            />
            {validationError ? (
              <p id="contact-note-error" className="text-sm text-destructive">
                {t("contacts:detail.notes.noteRequired")}
              </p>
            ) : null}
          </div>
          {failure ? <p role="alert" className="text-sm text-destructive">{failure}</p> : null}
          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
              {t("actions.cancel")}
            </Button>
            <Button type="submit" disabled={update.isPending} loading={update.isPending}>
              {update.isPending
                ? t("contacts:detail.notes.saving")
                : t("contacts:detail.notes.save")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}

/**
 * Histórico real del contacto: las actividades en las que aparece, de la más
 * reciente a la más antigua, agrupadas por día y con «Ver más» por cursor. Cada
 * fila enlaza a su empresa y a los contactos que participaron.
 */
function TimelineSection({
  contactId,
  onCreate,
}: {
  contactId: string
  onCreate?: () => void
}) {
  const { t } = useTranslation()
  const timeline = useContactTimeline(contactId)

  return (
    <TimelinePanel
      title={t("contacts:detail.timeline.title")}
      timeline={timeline}
      action={
        onCreate ? (
          <Button size="sm" variant="outline" onClick={onCreate}>
            <PlusIcon className="size-4" aria-hidden="true" />
            {t("contacts:detail.timeline.add")}
          </Button>
        ) : undefined
      }
    />
  )
}

function ArchiveContactDialog({
  open,
  onOpenChange,
  contact,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  contact: { id: string; full_name: string }
}) {
  const { t } = useTranslation()
  const { toast } = useToast()
  const archive = useArchiveContact(contact.id)
  const { reset } = archive

  React.useEffect(() => {
    if (open) reset()
  }, [open, reset])

  const failure = archive.isError
    ? archive.error instanceof ApiError && archive.error.isUnauthorized
      ? t("contacts:error.unauthorized")
      : t("contacts:detail.archive.error")
    : null

  const onConfirm = async () => {
    try {
      const archived = await archive.mutateAsync()
      toast({ title: t("contacts:detail.archive.done", { name: archived.full_name }) })
      onOpenChange(false)
    } catch {
      // El error se pinta bajo la descripción.
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={t("actions.close")}>
        <DialogHeader>
          <DialogTitle>{t("contacts:detail.archive.title", { name: contact.full_name })}</DialogTitle>
          <DialogDescription>{t("contacts:detail.archive.description")}</DialogDescription>
        </DialogHeader>

        {failure ? (
          <p role="alert" className="text-sm text-destructive">
            {failure}
          </p>
        ) : null}

        <DialogFooter>
          <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
            {t("actions.cancel")}
          </Button>
          <Button
            type="button"
            variant="destructive"
            disabled={archive.isPending}
            onClick={() => void onConfirm()}
          >
            {archive.isPending
              ? t("contacts:detail.archive.archiving")
              : t("contacts:detail.archive.confirm")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

/**
 * Ficha de contacto (`GET /api/contacts/:id`, UI_UX §5 para empresas,
 * §Contactos para personas): cabecera con nombre, cargo y badges, y cuatro
 * pestañas —`Resumen`, `Canales`, `Actividad` y `Notas`— con la pestaña activa
 * en `?tab=`, igual que la ficha de empresa: recargar o compartir conserva la
 * vista.
 *
 * Todos los datos salen del endpoint; lo que no viene se pinta como `—` o se
 * omite con criterio (ver `NotesPanel`). Un contacto sin historial se pinta como
 * vacío literal, no como hueco.
 */
export function ContactDetail() {
  const { t, i18n } = useTranslation()
  const { id } = useParams<{ id: string }>()
  const { toast } = useToast()
  const [params, setParams] = useSearchParams()

  const contact = useContactDetail(id)
  const restore = useRestoreContact(id ?? "")
  const tab = readContactTab(params)

  const [editOpen, setEditOpen] = React.useState(false)
  const [archiveOpen, setArchiveOpen] = React.useState(false)
  const [activityOpen, setActivityOpen] = React.useState(false)
  const [notesOpen, setNotesOpen] = React.useState(false)

  const setTab = (next: ContactTab) => {
    const copy = new URLSearchParams(params)
    if (next === DEFAULT_CONTACT_TAB) copy.delete("tab")
    else copy.set("tab", next)
    setParams(copy, { replace: true })
  }

  if (!id || contact.notFound) {
    return (
      <div className="flex min-h-[50vh] flex-col items-center justify-center gap-3 text-center">
        <p className="text-sm font-medium tracking-widest text-muted-foreground">
          {t("contacts:detail.notFound.code")}
        </p>
        <div className="space-y-1">
          <h1 className="text-xl font-semibold tracking-tight">
            {t("contacts:detail.notFound.title")}
          </h1>
          <p className="max-w-md text-sm text-muted-foreground">
            {t("contacts:detail.notFound.description")}
          </p>
        </div>
        <Button asChild size="sm">
          <Link to={CONTACTS_ROUTE}>
            <ArrowLeftIcon className="size-4" aria-hidden="true" />
            {t("contacts:detail.notFound.action")}
          </Link>
        </Button>
      </div>
    )
  }

  if (contact.isPending) return <DetailSkeleton />

  if (contact.isError) {
    return (
      <div className="flex min-h-[50vh] flex-col items-center justify-center gap-3 text-center">
        <EmptyState
          className="border-0"
          icon={AlertTriangleIcon}
          title={t("contacts:detail.error.title")}
          description={
            contact.unauthorized
              ? t("contacts:error.unauthorized")
              : t("contacts:detail.error.description")
          }
          action={
            contact.unauthorized ? (
              <Button asChild size="sm" variant="outline">
                <Link to={CONTACTS_ROUTE}>{t("contacts:detail.notFound.action")}</Link>
              </Button>
            ) : (
              <Button size="sm" variant="outline" onClick={() => void contact.refetch()}>
                {t("contacts:detail.error.retry")}
              </Button>
            )
          }
        />
      </div>
    )
  }

  const data = contact.data
  if (!data) return <DetailSkeleton />

  const archived = Boolean(data.deleted_at)
  const created = formatDay(data.created_at, i18n.language)
  const updated = formatDay(data.updated_at, i18n.language)
  const archivedAt = formatDay(data.deleted_at, i18n.language)

  const onRestore = async () => {
    try {
      const restored = await restore.mutateAsync()
      toast({ title: t("contacts:detail.restore.done", { name: restored.full_name }) })
    } catch {
      toast({ title: t("contacts:detail.restore.error"), variant: "destructive" })
    }
  }

  return (
    <div className="space-y-6">
      <div>
        <Button asChild size="sm" variant="ghost">
          <Link to={CONTACTS_ROUTE}>
            <ArrowLeftIcon className="size-4" aria-hidden="true" />
            {t("contacts:detail.back")}
          </Link>
        </Button>
      </div>

      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-2">
          <div className="flex flex-wrap items-center gap-2">
            <h1 className="text-xl font-semibold tracking-tight">{data.full_name}</h1>
            <ContactStatusBadge status={data.status} />
            {data.role_in_company ? <ContactRoleBadge role={data.role_in_company} /> : null}
            {data.is_primary ? (
              <Badge variant="secondary">{t("contacts:badges.primary")}</Badge>
            ) : null}
            {archived ? (
              <Badge variant="destructive">{t("contacts:badges.archived")}</Badge>
            ) : null}
          </div>

          <p className="text-sm text-muted-foreground">
            {data.job_title ?? t("contacts:cards.noJobTitle")}
          </p>

          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-muted-foreground">
            {created ? <span>{t("contacts:detail.meta.created", { date: created })}</span> : null}
            {updated ? <span>{t("contacts:detail.meta.updated", { date: updated })}</span> : null}
            {archivedAt ? (
              <span>{t("contacts:detail.meta.archived", { date: archivedAt })}</span>
            ) : null}
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {archived ? (
            <Button
              size="sm"
              variant="secondary"
              disabled={restore.isPending}
              onClick={() => void onRestore()}
            >
              {t("contacts:detail.actions.restore")}
            </Button>
          ) : (
            <>
              <Button size="sm" variant="outline" onClick={() => setEditOpen(true)}>
                {t("contacts:detail.actions.edit")}
              </Button>

              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button
                    size="icon-sm"
                    variant="outline"
                    aria-label={t("contacts:detail.actions.more")}
                  >
                    <MoreHorizontalIcon className="size-4" aria-hidden="true" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  <DropdownMenuItem variant="destructive" onSelect={() => setArchiveOpen(true)}>
                    {t("contacts:detail.actions.archive")}
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            </>
          )}
        </div>
      </header>

      <Tabs value={tab} onValueChange={(value) => setTab(value as ContactTab)}>
        <TabsList className="w-full justify-start overflow-x-auto overflow-y-hidden">
          <TabsTrigger value="summary">{t("contacts:detail.tabs.summary")}</TabsTrigger>
          <TabsTrigger value="channels">{t("contacts:detail.tabs.channels")}</TabsTrigger>
          <TabsTrigger value="activity">{t("contacts:detail.tabs.activity")}</TabsTrigger>
          <TabsTrigger value="notes">{t("contacts:detail.tabs.notes")}</TabsTrigger>
        </TabsList>

        <TabsContent value="summary" className="pt-4">
          <div className="grid gap-4 lg:grid-cols-[minmax(0,1fr)_20rem]">
            <SummaryPanel contact={data} />
            <CompanyBlock company={data.company} />
          </div>
        </TabsContent>

        <TabsContent value="channels" className="pt-4">
          <Channels contact={data} onAddChannel={archived ? undefined : () => setEditOpen(true)} />
        </TabsContent>

        <TabsContent value="activity" className="pt-4">
          <TimelineSection
            contactId={data.id}
            onCreate={archived ? undefined : () => setActivityOpen(true)}
          />
        </TabsContent>

        <TabsContent value="notes" className="pt-4">
          <NotesPanel contact={data} onAddNote={archived ? undefined : () => setNotesOpen(true)} />
        </TabsContent>
      </Tabs>

      <ContactFormDialog open={editOpen} onOpenChange={setEditOpen} contact={data} />
      <ActivityDialog
        open={activityOpen}
        onOpenChange={setActivityOpen}
        initialContact={{ id: data.id, name: data.full_name }}
        initialCompany={data.company ? { id: data.company.id, name: data.company.name } : undefined}
      />
      <ContactNotesDialog open={notesOpen} onOpenChange={setNotesOpen} contact={data} />
      <ArchiveContactDialog
        open={archiveOpen}
        onOpenChange={setArchiveOpen}
        contact={{ id: data.id, full_name: data.full_name }}
      />
    </div>
  )
}

export default ContactDetail
