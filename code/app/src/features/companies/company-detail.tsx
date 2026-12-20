import {
  AlertTriangleIcon,
  ArrowLeftIcon,
  CalendarClockIcon,
  MoreHorizontalIcon,
} from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"
import { Link, useParams, useSearchParams } from "react-router-dom"

import { EmptyState } from "@/components/empty-state"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { Skeleton } from "@/components/ui/skeleton"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { ActivityDialog } from "@/features/activities/activity-dialog"
import { ArchiveCompanyDialog, MergeCompanyDialog } from "@/features/companies/company-dialogs"
import {
  CompanyActivitiesPane,
  CompanyContactsPane,
  CompanyDealsPane,
  CompanyNotesPane,
  CompanyRecentActivity,
  DEFAULT_COMPANY_TAB,
  readCompanyTab,
  type CompanyTab,
} from "@/features/companies/company-detail-tabs"
import { CompanyFormDialog } from "@/features/companies/company-form-dialog"
import type { CompanyDetail as CompanyDetailData } from "@/features/companies/detail-types"
import {
  useCompanyDetail,
  useRestoreCompany,
} from "@/features/companies/use-company-detail"
import { ContactFormDialog } from "@/features/contacts/contact-form-dialog"
import { useToast } from "@/hooks/use-toast"
import { formatDay } from "@/lib/dates"

/** El listado es la ruta que ya existe: volver nunca apunta a un enlace muerto. */
const COMPANIES_ROUTE = "/companies"

function DetailSkeleton() {
  return (
    <div className="space-y-6" aria-busy="true">
      <Skeleton className="h-8 w-40" />
      <div className="space-y-2">
        <Skeleton className="h-9 w-72" />
        <Skeleton className="h-4 w-96" />
      </div>
      <Skeleton className="h-24 w-full" />
      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
        {Array.from({ length: 4 }, (_, index) => (
          <Skeleton key={index} className="h-20 w-full" />
        ))}
      </div>
      <Skeleton className="h-10 w-full" />
      <Skeleton className="h-40 w-full" />
    </div>
  )
}

function CountCard({ label, value }: { label: string; value: number }) {
  return (
    <div className="rounded-lg border bg-card px-3 py-2">
      <p className="text-xs text-muted-foreground">{label}</p>
      <p className="text-xl font-semibold tabular-nums">{value}</p>
    </div>
  )
}

function NextActionBlock({
  company,
  onCreate,
}: {
  company: CompanyDetailData
  onCreate: () => void
}) {
  const { t, i18n } = useTranslation()
  const action = company.next_action
  const due = action?.due_at ? formatDay(action.due_at, i18n.language) : null

  return (
    <section className="rounded-lg border border-amber-500/40 bg-amber-500/5 px-4 py-3">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="space-y-1">
          <p className="flex items-center gap-1.5 text-xs font-medium tracking-wide text-muted-foreground uppercase">
            <CalendarClockIcon className="size-3.5" aria-hidden="true" />
            {t("companies:detail.nextAction.title")}
          </p>
          {action ? (
            <>
              <p className="text-sm font-medium">
                {action.title ?? t("companies:detail.nextAction.untitled")}
              </p>
              {due ? (
                <p className="text-xs text-muted-foreground">
                  {t("companies:detail.nextAction.due", { date: due })}
                </p>
              ) : null}
            </>
          ) : (
            <>
              <p className="text-sm font-medium">{t("companies:detail.nextAction.none")}</p>
              <p className="text-xs text-muted-foreground">
                {t("companies:detail.nextAction.noneDescription")}
              </p>
            </>
          )}
        </div>

        {/* El alta de actividad es real desde F4: el botón abre el diálogo con
            la empresa ya puesta en «Contexto», no una promesa de fase futura. */}
        <Button size="sm" onClick={onCreate}>
          {t("companies:detail.nextAction.create")}
        </Button>
      </div>
    </section>
  )
}

function CompanyFacts({ company }: { company: CompanyDetailData }) {
  const { t } = useTranslation()

  const rows: Array<{ key: string; label: string; value: string }> = []
  const push = (key: string, label: string, value: string | null | undefined) => {
    if (value) rows.push({ key, label, value })
  }

  push("legalName", t("companies:detail.facts.legalName"), company.legal_name)
  push("website", t("companies:detail.facts.website"), company.website)
  push("industry", t("companies:detail.facts.industry"), company.industry)
  push("size", t("companies:detail.facts.size"), company.size)
  push("city", t("companies:detail.facts.city"), company.city)
  push("country", t("companies:detail.facts.country"), company.country)
  push("phone", t("companies:detail.facts.phone"), company.phone)
  push("address", t("companies:detail.facts.address"), company.address)
  push("postalCode", t("companies:detail.facts.postalCode"), company.postal_code)
  push("source", t("companies:detail.facts.source"), company.source)

  return (
    <aside className="space-y-2 rounded-lg border bg-card px-4 py-3">
      <h2 className="text-sm font-semibold">{t("companies:detail.facts.title")}</h2>
      {rows.length === 0 ? (
        <p className="text-xs text-muted-foreground">{t("companies:detail.facts.empty")}</p>
      ) : (
        <dl className="space-y-1.5">
          {rows.map((row) => (
            <div key={row.key} className="flex justify-between gap-3 text-sm">
              <dt className="shrink-0 text-muted-foreground">{row.label}</dt>
              <dd className="truncate text-right">{row.value}</dd>
            </div>
          ))}
        </dl>
      )}
    </aside>
  )
}

/**
 * Ficha 360 (UI_UX §5, API.md §Empresas).
 *
 * La cabecera (nombre, dominio, propietario, etiquetas y acciones) queda fija y
 * el resto se reparte en cinco pestañas: `Detalles`, `Contactos`, `Actividades`,
 * `Oportunidades` y `Notas`. La pestaña activa vive en `?tab=` y por eso
 * sobrevive a un recargado y se puede pegar en un chat; una pestaña desconocida
 * cae en `detalles` en vez de dejar la ficha en blanco.
 *
 * Cada pestaña pide su endpoint y declara su estado: Contactos,
 * `/api/contacts?company_id=`; Actividades, `/companies/:id/timeline` (que
 * también alimenta el resumen de Detalles, sin segunda petición). Oportunidades
 * no tiene endpoint (`/api/deals` responde 404): vacío honesto con la única
 * salida real, el pipeline. Notas pinta `notes`, que es un campo de verdad.
 */
export function CompanyDetail() {
  const { t, i18n } = useTranslation()
  const { id } = useParams<{ id: string }>()
  const { toast } = useToast()
  const [params, setParams] = useSearchParams()

  const company = useCompanyDetail(id)
  const restore = useRestoreCompany(id ?? "")
  const tab = readCompanyTab(params)

  const [editOpen, setEditOpen] = React.useState(false)
  const [archiveOpen, setArchiveOpen] = React.useState(false)
  const [mergeOpen, setMergeOpen] = React.useState(false)
  const [activityOpen, setActivityOpen] = React.useState(false)
  const [contactOpen, setContactOpen] = React.useState(false)

  /**
   * `replace` para no llenar el historial con cada pestaña; el enlace sigue
   * siendo compartible y el recargado conserva la pestaña. La pestaña por
   * defecto no ensucia la URL (`/companies/:id` == `?tab=details`).
   */
  const setTab = (next: CompanyTab) => {
    const copy = new URLSearchParams(params)
    if (next === DEFAULT_COMPANY_TAB) copy.delete("tab")
    else copy.set("tab", next)
    setParams(copy, { replace: true })
  }

  if (!id || company.notFound) {
    return (
      <div className="flex min-h-[50vh] flex-col items-center justify-center gap-3 text-center">
        <p className="text-sm font-medium tracking-widest text-muted-foreground">
          {t("companies:detail.notFound.code")}
        </p>
        <div className="space-y-1">
          <h1 className="text-xl font-semibold tracking-tight">
            {t("companies:detail.notFound.title")}
          </h1>
          <p className="max-w-md text-sm text-muted-foreground">
            {t("companies:detail.notFound.description")}
          </p>
        </div>
        <Button asChild size="sm">
          <Link to={COMPANIES_ROUTE}>
            <ArrowLeftIcon className="size-4" aria-hidden="true" />
            {t("companies:detail.notFound.action")}
          </Link>
        </Button>
      </div>
    )
  }

  if (company.isPending) {
    return <DetailSkeleton />
  }

  if (company.isError) {
    return (
      <div className="flex min-h-[50vh] flex-col items-center justify-center gap-3 text-center">
        <EmptyState
          className="border-0"
          icon={AlertTriangleIcon}
          title={t("companies:detail.error.title")}
          description={
            company.unauthorized
              ? t("companies:error.unauthorized")
              : t("companies:detail.error.description")
          }
          action={
            company.unauthorized ? (
              <Button asChild size="sm" variant="outline">
                <Link to={COMPANIES_ROUTE}>{t("companies:detail.notFound.action")}</Link>
              </Button>
            ) : (
              <Button size="sm" variant="outline" onClick={() => void company.refetch()}>
                {t("companies:detail.error.retry")}
              </Button>
            )
          }
        />
      </div>
    )
  }

  const data = company.data
  if (!data) return <DetailSkeleton />

  const archived = Boolean(data.deleted_at)
  const domainHref = data.domain ? (data.website ?? `https://${data.domain}`) : null
  const created = formatDay(data.created_at, i18n.language)
  const updated = formatDay(data.updated_at, i18n.language)
  const archivedAt = formatDay(data.deleted_at, i18n.language)

  const onRestore = async () => {
    try {
      const restored = await restore.mutateAsync()
      toast({ title: t("companies:detail.restore.done", { name: restored.name }) })
    } catch {
      toast({ title: t("companies:detail.restore.error"), variant: "destructive" })
    }
  }

  return (
    <div className="space-y-6">
      {/* Miga de pan (F3-06): la ficha cuelga del listado, y el primer tramo es
          el enlace de vuelta. El nombre se toma de la ficha ya cargada, no de un
          título inventado mientras carga. */}
      <nav
        aria-label={t("breadcrumb.label")}
        className="flex min-w-0 flex-wrap items-center gap-1.5 text-sm text-muted-foreground"
      >
        <Link
          to={COMPANIES_ROUTE}
          className="inline-flex shrink-0 items-center gap-1 rounded-md px-1.5 py-1 hover:bg-accent hover:text-accent-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none"
        >
          <ArrowLeftIcon className="size-3.5" aria-hidden="true" />
          {t("nav:companies")}
        </Link>
        <span aria-hidden="true">/</span>
        <span aria-current="page" className="truncate font-medium text-foreground">
          {data.name}
        </span>
      </nav>

      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 space-y-2">
          <div className="flex flex-wrap items-center gap-2">
            <h1 className="text-xl font-semibold tracking-tight">{data.name}</h1>
            <Badge variant="outline">{t(`companies:relationship.${data.relationship}`)}</Badge>
            {archived ? (
              <Badge variant="destructive">{t("companies:detail.meta.archivedBadge")}</Badge>
            ) : null}
          </div>

          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-sm text-muted-foreground">
            {domainHref ? (
              <a
                href={domainHref}
                target="_blank"
                rel="noreferrer noopener"
                className="underline-offset-4 hover:underline"
              >
                {data.domain}
              </a>
            ) : (
              <span>{t("companies:detail.meta.noDomain")}</span>
            )}
            <span>
              {t("companies:detail.meta.owner")}
              {": "}
              {data.owner_id ? (
                <span className="font-mono text-xs text-foreground">{data.owner_id}</span>
              ) : (
                t("companies:detail.meta.unassignedOwner")
              )}
            </span>
            {created ? (
              <span>{t("companies:detail.meta.created", { date: created })}</span>
            ) : null}
            {updated ? (
              <span>{t("companies:detail.meta.updated", { date: updated })}</span>
            ) : null}
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            <span className="text-xs text-muted-foreground">
              {t("companies:detail.meta.tagsLabel")}
            </span>
            {data.tags.length > 0 ? (
              data.tags.map((tag) => (
                <Badge key={tag} variant="secondary">
                  {tag}
                </Badge>
              ))
            ) : (
              <span className="text-xs text-muted-foreground">
                {t("companies:detail.meta.noTags")}
              </span>
            )}
          </div>

          {archivedAt ? (
            <p className="text-xs text-muted-foreground">
              {t("companies:detail.meta.archived", { date: archivedAt })}
            </p>
          ) : null}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {archived ? (
            <Button
              size="sm"
              variant="secondary"
              disabled={restore.isPending}
              onClick={() => void onRestore()}
            >
              {t("companies:detail.actions.restore")}
            </Button>
          ) : (
            <>
              <Button size="sm" variant="outline" onClick={() => setEditOpen(true)}>
                {t("companies:detail.actions.edit")}
              </Button>

              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button
                    size="icon-sm"
                    variant="outline"
                    aria-label={t("companies:detail.actions.more")}
                  >
                    <MoreHorizontalIcon className="size-4" aria-hidden="true" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  <DropdownMenuItem onSelect={() => setMergeOpen(true)}>
                    {t("companies:detail.actions.merge")}
                  </DropdownMenuItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem
                    variant="destructive"
                    onSelect={() => setArchiveOpen(true)}
                  >
                    {t("companies:detail.actions.archive")}
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            </>
          )}
        </div>
      </header>

      <Tabs value={tab} onValueChange={(value) => setTab(value as CompanyTab)}>
        <TabsList className="w-full justify-start overflow-x-auto overflow-y-hidden">
          <TabsTrigger value="details">{t("companies:detail.tabs.details")}</TabsTrigger>
          <TabsTrigger value="contacts">
            {t("companies:detail.tabs.contacts")}
            <span className="text-xs text-muted-foreground tabular-nums">
              {data.counts.contacts}
            </span>
          </TabsTrigger>
          <TabsTrigger value="activities">{t("companies:detail.tabs.activities")}</TabsTrigger>
          <TabsTrigger value="deals">
            {t("companies:detail.tabs.deals")}
            <span className="text-xs text-muted-foreground tabular-nums">
              {data.counts.deals}
            </span>
          </TabsTrigger>
          <TabsTrigger value="notes">{t("companies:detail.tabs.notes")}</TabsTrigger>
        </TabsList>

        <TabsContent value="details" className="space-y-6 pt-4">
          <NextActionBlock company={data} onCreate={() => setActivityOpen(true)} />

          <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4" data-testid="company-counts">
            <CountCard
              label={t("companies:detail.counts.contacts")}
              value={data.counts.contacts}
            />
            <CountCard label={t("companies:detail.counts.deals")} value={data.counts.deals} />
            <CountCard
              label={t("companies:detail.counts.openDeals")}
              value={data.counts.open_deals}
            />
            <CountCard
              label={t("companies:detail.counts.openTasks")}
              value={data.counts.open_tasks}
            />
          </div>

          <div className="grid gap-6 lg:grid-cols-[minmax(0,1fr)_20rem]">
            <CompanyRecentActivity
              companyId={data.id}
              onOpenAll={() => setTab("activities")}
            />
            <CompanyFacts company={data} />
          </div>
        </TabsContent>

        <TabsContent value="contacts" className="pt-2">
          <CompanyContactsPane companyId={data.id} onCreate={() => setContactOpen(true)} />
        </TabsContent>

        <TabsContent value="activities" className="pt-2">
          <CompanyActivitiesPane companyId={data.id} onCreate={() => setActivityOpen(true)} />
        </TabsContent>

        <TabsContent value="deals" className="pt-2">
          <CompanyDealsPane />
        </TabsContent>

        <TabsContent value="notes" className="pt-2">
          <CompanyNotesPane notes={data.notes} />
        </TabsContent>
      </Tabs>

      <CompanyFormDialog
        open={editOpen}
        onOpenChange={setEditOpen}
        company={data}
      />
      <ArchiveCompanyDialog
        open={archiveOpen}
        onOpenChange={setArchiveOpen}
        company={{ id: data.id, name: data.name }}
      />
      <MergeCompanyDialog
        open={mergeOpen}
        onOpenChange={setMergeOpen}
        winner={{ id: data.id, name: data.name }}
      />
      <ContactFormDialog
        open={contactOpen}
        onOpenChange={setContactOpen}
        initialCompany={{ id: data.id, name: data.name }}
      />
      <ActivityDialog
        open={activityOpen}
        onOpenChange={setActivityOpen}
        initialCompany={{ id: data.id, name: data.name }}
      />
    </div>
  )
}

export default CompanyDetail
