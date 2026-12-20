import {
  ArchiveIcon,
  BanIcon,
  CheckCircleIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  LogOutIcon,
  PlusIcon,
  SearchXIcon,
  UsersIcon,
} from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"
import { Link, useNavigate, useSearchParams } from "react-router-dom"

import { DataTable, type DataTableColumn } from "@/components/data-table"
import { PageHeader } from "@/components/page-header"
import { RowActions } from "@/components/row-actions"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { ContactStatusBadge } from "@/features/contacts/contact-badges"
import {
  EMPTY_CONTACT_FILTERS,
  applyContactFilters,
  countActiveContactFilters,
  currentContactCursor,
  readContactCursors,
  readContactFilters,
  type ContactFilters,
} from "@/features/contacts/contact-filters"
import { ContactFormDialog } from "@/features/contacts/contact-form-dialog"
import { ContactsFilterBar } from "@/features/contacts/contacts-filters"
import type {
  ContactStatus,
  ContactSummary,
  RoleInCompany,
} from "@/features/contacts/types"
import {
  useArchiveContactRow,
  useCompanyDirectory,
  useContacts,
  useSetContactStatus,
} from "@/features/contacts/use-contacts"

const CONTACTS_ROUTE = "/contacts"

/**
 * `/contacts` (UI_UX §3, §7): lista paginada por cursor, filtros en la URL,
 * tabla desde 768 px y tarjetas por debajo. El nombre de la empresa llega en la
 * propia fila (`company_name`, lo resuelve la API con un `$lookup`); el
 * directorio de empresas queda solo como respaldo para filas sin ese campo y
 * nunca se pide si todas lo traen. Sin `company_id` no hay empresa que enlazar.
 */
export default function ContactsPage() {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const [searchParams, setSearchParams] = useSearchParams()
  const [dialogOpen, setDialogOpen] = React.useState(false)

  const filters = readContactFilters(searchParams)
  const cursors = readContactCursors(searchParams)

  const commit = React.useCallback(
    (build: (current: URLSearchParams) => URLSearchParams, replace: boolean) => {
      setSearchParams((current) => build(current), { replace })
    },
    [setSearchParams]
  )

  const updateFilters = React.useCallback(
    (patch: Partial<ContactFilters>) => {
      commit((current) => applyContactFilters(current, { ...readContactFilters(current), ...patch }), true)
    },
    [commit]
  )

  const changePage = React.useCallback(
    (stack: string[]) => {
      commit((current) => applyContactFilters(current, readContactFilters(current), stack), false)
    },
    [commit]
  )

  const onSearchChange = React.useCallback(
    (value: string) => updateFilters({ q: value }),
    [updateFilters]
  )
  const onStatusChange = React.useCallback(
    (value: ContactStatus | "") => updateFilters({ status: value }),
    [updateFilters]
  )
  const onRoleChange = React.useCallback(
    (value: RoleInCompany | "") => updateFilters({ role: value }),
    [updateFilters]
  )
  const onCompanyChange = React.useCallback(
    (value: { id: string; name: string } | null) =>
      updateFilters({ companyId: value?.id ?? "", companyName: value?.name ?? "" }),
    [updateFilters]
  )
  const onClearFilters = React.useCallback(
    () => updateFilters({ ...EMPTY_CONTACT_FILTERS }),
    [updateFilters]
  )

  const contacts = useContacts({
    q: filters.q,
    status: filters.status,
    role: filters.role,
    companyId: filters.companyId,
    cursor: currentContactCursor(cursors),
    sort: filters.sort,
  })

  const rows = contacts.data?.items ?? []
  /**
   * El directorio solo hace falta si alguna fila con empresa no trae nombre. Con
   * la API actual (que ya resuelve `company_name`) no se pide ni una vez, así
   * que la lista no depende de las primeras 600 empresas del CRM.
   */
  const directory = useCompanyDirectory({
    enabled: rows.some((row) => Boolean(row.company_id) && !row.company_name),
  })
  const setStatus = useSetContactStatus()
  const archive = useArchiveContactRow()


  /**
   * Acciones de fila: cambiar estado sin abrir la ficha y archivar. El estado
   * actual no se ofrece (marcar «activo» un contacto ya activo no es una
   * acción); el resto va con icono y tooltip, nunca con un diálogo.
   */
  const rowActions = (row: ContactSummary) => {
    const pendingStatus = setStatus.isPending && setStatus.variables?.id === row.id
    const pendingArchive = archive.isPending && archive.variables?.id === row.id
    const statusAction = (status: ContactStatus, label: string, icon: typeof BanIcon) => ({
      id: status,
      label,
      icon,
      hidden: row.status === status,
      pending: pendingStatus && setStatus.variables?.status === status,
      onSelect: () => setStatus.mutateAsync({ id: row.id, status }),
    })

    return (
      <RowActions
        label={t("contacts:row.actionsFor", { name: row.full_name })}
        actions={[
          statusAction("active", t("contacts:row.markActive"), CheckCircleIcon),
          statusAction("do_not_contact", t("contacts:row.markDoNotContact"), BanIcon),
          statusAction("left", t("contacts:row.markLeft"), LogOutIcon),
          {
            id: "archive",
            label: t("contacts:row.archive"),
            icon: ArchiveIcon,
            destructive: true,
            pending: pendingArchive,
            onSelect: () => archive.mutateAsync({ id: row.id }),
          },
        ]}
      />
    )
  }

  const total = contacts.data?.total ?? 0
  const nextCursor = contacts.data?.next_cursor ?? null
  const hasFilters = countActiveContactFilters(filters) > 0

  const sortBy = (field: string) => {
    const next = filters.sort === field ? `-${field}` : field
    updateFilters({ sort: next })
  }

  const sortHeader = (label: string, field: string) => (
    <button type="button" className="font-medium hover:text-primary" onClick={() => sortBy(field)}>
      {label} {filters.sort.replace("-", "") === field
        ? (filters.sort.startsWith("-") ? "↓" : "↑")
        : "↕"}
    </button>
  )

  /**
   * Nombre de la empresa de una fila: primero el `company_name` que sirve la
   * lista; el directorio cacheado es solo respaldo para filas antiguas sin ese
   * campo. Un contacto sin `company_id` no tiene empresa (null, no un id).
   */
  const companyLabel = React.useCallback(
    (row: ContactSummary) => {
      if (!row.company_id) return null
      const fromRow = row.company_name?.trim()
      if (fromRow) return fromRow
      return directory.data?.get(row.company_id)?.name ?? null
    },
    [directory.data]
  )

  const errorMessage = contacts.isError
    ? contacts.unauthorized
      ? t("contacts:error.unauthorized")
      : t("contacts:error.description")
    : null

  const empty = hasFilters
    ? {
        icon: SearchXIcon,
        title: t("contacts:noResults.title"),
        description: t("contacts:noResults.description"),
        action: (
          <Button size="sm" variant="outline" onClick={onClearFilters}>
            {t("contacts:filters.clear")}
          </Button>
        ),
      }
    : {
        icon: UsersIcon,
        title: t("contacts:empty.title"),
        description: t("contacts:empty.description"),
        action: (
          <Button size="sm" variant="outline" onClick={() => setDialogOpen(true)}>
            {t("contacts:empty.action")}
          </Button>
        ),
      }

  const columns: DataTableColumn<ContactSummary>[] = [
    {
      id: "name",
      header: sortHeader(t("contacts:columns.name"), "name"),
      cell: (row) => (
        <span className="flex min-w-0 items-center gap-1.5">
          <span className="truncate font-medium">{row.full_name}</span>
          {row.is_primary ? (
            <Badge variant="secondary" className="shrink-0">
              {t("contacts:badges.primary")}
            </Badge>
          ) : null}
        </span>
      ),
    },
    {
      id: "jobTitle",
      header: sortHeader(t("contacts:columns.jobTitle"), "job_title"),
      cell: (row) => (
        <span className="text-muted-foreground">{row.job_title ?? t("contacts:cards.noJobTitle")}</span>
      ),
    },
    {
      id: "company",
      header: sortHeader(t("contacts:columns.company"), "company_id"),
      cell: (row) =>
        row.company_id ? (
          <Link
            to={`/companies/${row.company_id}`}
            className="underline-offset-4 hover:underline"
            title={row.company_domain ?? undefined}
            onClick={(event) => event.stopPropagation()}
          >
            {companyLabel(row) ?? t("contacts:company.open")}
          </Link>
        ) : (
          <span className="text-muted-foreground">{t("contacts:cards.noCompany")}</span>
        ),
    },
    {
      id: "email",
      header: sortHeader(t("contacts:columns.email"), "email"),
      cell: (row) =>
        row.email ? (
          <a
            href={`mailto:${row.email}`}
            className="text-muted-foreground underline-offset-4 hover:underline"
            onClick={(event) => event.stopPropagation()}
          >
            {row.email}
          </a>
        ) : (
          <span className="text-muted-foreground">{t("contacts:cards.noEmail")}</span>
        ),
    },
    {
      id: "status",
      header: sortHeader(t("contacts:columns.status"), "status"),
      cell: (row) => <ContactStatusBadge status={row.status} />,
    },
    {
      id: "phone",
      header: sortHeader(t("contacts:columns.phone"), "phone"),
      cell: (row) => (
        <span className="text-muted-foreground">
          {row.phone ?? row.mobile ?? t("contacts:cards.noPhone")}
        </span>
      ),
    },
  ]

  const renderCard = (row: ContactSummary) => (
    <div className="space-y-1">
      <div className="flex items-start justify-between gap-2">
        <span className="flex min-w-0 items-center gap-1.5">
          <span className="truncate font-medium">{row.full_name}</span>
          {row.is_primary ? (
            <Badge variant="secondary" className="shrink-0">
              {t("contacts:badges.primary")}
            </Badge>
          ) : null}
        </span>
        <ContactStatusBadge status={row.status} className="shrink-0" />
      </div>
      <p className="text-sm text-muted-foreground">
        {row.job_title ?? t("contacts:cards.noJobTitle")}
      </p>
      <p className="truncate text-xs text-muted-foreground">
        {row.company_id
          ? (companyLabel(row) ?? t("contacts:company.open"))
          : t("contacts:cards.noCompany")}
      </p>
      <p className="truncate text-xs text-muted-foreground">{row.email ?? t("contacts:cards.noEmail")}</p>
    </div>
  )

  const footer = (
    <div className="flex flex-wrap items-center justify-between gap-2 border-t px-3 py-2">
      <p className="text-sm text-muted-foreground">
        {t("contacts:pagination.summary", { total })}
      </p>
      <div className="flex items-center gap-2">
        <Button
          size="sm"
          variant="outline"
          disabled={cursors.length === 0}
          onClick={() => changePage(cursors.slice(0, -1))}
        >
          <ChevronLeftIcon className="size-4" aria-hidden="true" />
          {t("contacts:pagination.previous")}
        </Button>
        <Button
          size="sm"
          variant="outline"
          disabled={!nextCursor}
          onClick={() => {
            if (nextCursor) changePage([...cursors, nextCursor])
          }}
        >
          {t("contacts:pagination.next")}
          <ChevronRightIcon className="size-4" aria-hidden="true" />
        </Button>
      </div>
    </div>
  )

  return (
    <div className="space-y-6">
      <PageHeader
        title={t("contacts:title")}
        description={t("contacts:description")}
        onRefresh={() => void contacts.refetch()}
        isRefreshing={contacts.isFetching && !contacts.isPending}
        refreshLabel={t("common:refresh")}
        actions={
          <Button size="sm" onClick={() => setDialogOpen(true)}>
            <PlusIcon className="size-4" aria-hidden="true" />
            {t("contacts:actions.new")}
          </Button>
        }
      />

      <section className="space-y-3">
        <ContactsFilterBar
          filters={filters}
          onSearchChange={onSearchChange}
          onStatusChange={onStatusChange}
          onRoleChange={onRoleChange}
          onCompanyChange={onCompanyChange}
          onClear={onClearFilters}
        />

        <DataTable
          ariaLabel={t("contacts:title")}
          columns={columns}
          rows={rows}
          getRowId={(row) => row.id}
          onRowClick={(row) => navigate(`${CONTACTS_ROUTE}/${row.id}`)}
          renderCard={renderCard}
          rowActions={rowActions}
          rowActionsLabel={t("contacts:row.actionsLabel")}
          isLoading={contacts.isPending}
          error={errorMessage}
          onRetry={contacts.unauthorized ? undefined : () => void contacts.refetch()}
          empty={empty}
          footer={rows.length > 0 && !contacts.isError ? footer : undefined}
        />
      </section>

      <ContactFormDialog
        open={dialogOpen}
        onOpenChange={setDialogOpen}
        onCreated={() => changePage([])}
      />

    </div>
  )
}
