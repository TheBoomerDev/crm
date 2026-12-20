import {
  ArchiveIcon,
  BuildingIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  CircleIcon,
  HandshakeIcon,
  HistoryIcon,
  PlusIcon,
  SearchIcon,
  SearchXIcon,
  UserCheckIcon,
} from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"
import { useNavigate, useSearchParams } from "react-router-dom"

import { DataTable, type DataTableColumn } from "@/components/data-table"
import { PageHeader } from "@/components/page-header"
import { RowActions } from "@/components/row-actions"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import {
  EMPTY_FILTERS,
  applyFilters,
  countActiveFilters,
  currentCursor,
  readCursors,
  readFilters,
  type CompanyFilters,
} from "@/features/companies/company-filters"
import { CompaniesFilterBar } from "@/features/companies/companies-filters"
import { CompanyFormDialog } from "@/features/companies/company-form-dialog"
import type { CompanySummary, Relationship } from "@/features/companies/types"
import { useArchiveCompanyRow, useCompanies, useUpdateCompanyRow } from "@/features/companies/use-companies"
import { formatDay } from "@/lib/dates"

/**
 * `/companies` (UI_UX §3, §7): cursor-paginated list with filters in the URL,
 * cards below 768 px and a create dialog that refreshes the list on success.
 * No mock data: while the API is unreachable the screen says so and offers a
 * retry.
 */
export default function CompaniesPage() {
  const { t, i18n } = useTranslation()
  const navigate = useNavigate()
  const [searchParams, setSearchParams] = useSearchParams()
  const [selectedIds, setSelectedIds] = React.useState<string[]>([])
  const [dialogOpen, setDialogOpen] = React.useState(false)

  const filters = readFilters(searchParams)
  const cursors = readCursors(searchParams)

  const commit = React.useCallback(
    (build: (current: URLSearchParams) => URLSearchParams, replace: boolean) => {
      setSearchParams((current) => build(current), { replace })
    },
    [setSearchParams]
  )

  const updateFilters = React.useCallback(
    (patch: Partial<CompanyFilters>) => {
      setSelectedIds([])
      commit(
        (current) => applyFilters(current, { ...readFilters(current), ...patch }, []),
        true
      )
    },
    [commit]
  )

  const changePage = React.useCallback(
    (stack: string[]) => {
      setSelectedIds([])
      commit((current) => applyFilters(current, readFilters(current), stack), false)
    },
    [commit]
  )

  const onSearchChange = React.useCallback(
    (value: string) => updateFilters({ q: value }),
    [updateFilters]
  )
  const onRelationshipChange = React.useCallback(
    (value: Relationship | "") => updateFilters({ relationship: value }),
    [updateFilters]
  )
  const onTagChange = React.useCallback(
    (value: string) => updateFilters({ tag: value }),
    [updateFilters]
  )
  const onClearFilters = React.useCallback(
    () => updateFilters({ ...EMPTY_FILTERS }),
    [updateFilters]
  )

  const companies = useCompanies({
    q: filters.q,
    relationship: filters.relationship,
    tag: filters.tag,
    cursor: currentCursor(cursors),
    sort: filters.sort,
  })

  const rows = companies.data?.items ?? []
  const total = companies.data?.total ?? 0
  const nextCursor = companies.data?.next_cursor ?? null
  const hasFilters = countActiveFilters(filters) > 0
  const updateRow = useUpdateCompanyRow()
  const archiveRow = useArchiveCompanyRow()

  /**
   * Acciones de fila: estado relacional y archivar, sin abrir la ficha. El
   * estado actual no se ofrece. Como en contactos, la petición se ve en el
   * icono (spinner) y la fila se actualiza antes de la respuesta.
   */
  const rowActions = (row: CompanySummary) => {
    const pendingUpdate = updateRow.isPending && updateRow.variables?.id === row.id
    const pendingArchive = archiveRow.isPending && archiveRow.variables?.id === row.id
    const relationshipAction = (
      relationship: Relationship,
      label: string,
      icon: typeof SearchIcon
    ) => ({
      id: relationship,
      label,
      icon,
      hidden: row.relationship === relationship,
      pending: pendingUpdate && updateRow.variables?.relationship === relationship,
      onSelect: () => updateRow.mutateAsync({ id: row.id, relationship }),
    })

    return (
      <RowActions
        label={t("companies:row.actionsFor", { name: row.name })}
        actions={[
          relationshipAction("prospect", t("companies:row.prospect"), SearchIcon),
          relationshipAction("client", t("companies:row.client"), UserCheckIcon),
          relationshipAction("partner", t("companies:row.partner"), HandshakeIcon),
          relationshipAction("past", t("companies:row.past"), HistoryIcon),
          relationshipAction("other", t("companies:row.other"), CircleIcon),
          {
            id: "archive",
            label: t("companies:row.archive"),
            icon: ArchiveIcon,
            destructive: true,
            pending: pendingArchive,
            onSelect: () => archiveRow.mutateAsync({ id: row.id }),
          },
        ]}
      />
    )
  }

  const sortBy = (field: string) => {
    const next = filters.sort === field ? `-${field}` : field
    updateFilters({ sort: next })
  }

  const relationshipClass: Record<Relationship, string> = {
    prospect: "border-sky-300 bg-sky-100 text-sky-900 dark:border-sky-800 dark:bg-sky-950 dark:text-sky-200",
    client: "border-emerald-300 bg-emerald-100 text-emerald-900 dark:border-emerald-800 dark:bg-emerald-950 dark:text-emerald-200",
    past: "border-slate-300 bg-slate-100 text-slate-700 dark:border-slate-700 dark:bg-slate-900 dark:text-slate-300",
    partner: "border-violet-300 bg-violet-100 text-violet-900 dark:border-violet-800 dark:bg-violet-950 dark:text-violet-200",
    other: "border-amber-300 bg-amber-100 text-amber-900 dark:border-amber-800 dark:bg-amber-950 dark:text-amber-200",
  }

  const errorMessage = companies.isError
    ? companies.unauthorized
      ? t("companies:error.unauthorized")
      : t("companies:error.description")
    : null

  const empty = hasFilters
    ? {
        icon: SearchXIcon,
        title: t("companies:noResults.title"),
        description: t("companies:noResults.description"),
        action: (
          <Button size="sm" variant="outline" onClick={onClearFilters}>
            {t("companies:filters.clear")}
          </Button>
        ),
      }
    : {
        icon: BuildingIcon,
        title: t("companies:empty.title"),
        description: t("companies:empty.description"),
        action: (
          <Button size="sm" variant="outline" onClick={() => setDialogOpen(true)}>
            {t("companies:empty.action")}
          </Button>
        ),
      }

  const columns: DataTableColumn<CompanySummary>[] = [
    {
      id: "name",
      header: <button type="button" className="font-medium hover:text-primary" onClick={() => sortBy("name")}>{t("companies:columns.name")} {filters.sort.replace("-", "") === "name" ? (filters.sort.startsWith("-") ? "↓" : "↑") : "↕"}</button>,
      cell: (row) => <span className="font-medium">{row.name}</span>,
    },
    {
      id: "domain",
      header: <button type="button" className="font-medium hover:text-primary" onClick={() => sortBy("domain")}>{t("companies:columns.domain")} {filters.sort.replace("-", "") === "domain" ? (filters.sort.startsWith("-") ? "↓" : "↑") : "↕"}</button>,
      cell: (row) => <span className="text-muted-foreground">{row.domain ?? "—"}</span>,
    },
    {
      id: "relationship",
      header: <button type="button" className="font-medium hover:text-primary" onClick={() => sortBy("relationship")}>{t("companies:columns.relationship")} {filters.sort.replace("-", "") === "relationship" ? (filters.sort.startsWith("-") ? "↓" : "↑") : "↕"}</button>,
      cell: (row) => (
        <Badge className={relationshipClass[row.relationship]}>{t(`companies:relationship.${row.relationship}`)}</Badge>
      ),
    },
    {
      id: "tags",
      header: <button type="button" className="font-medium hover:text-primary" onClick={() => sortBy("tags")}>{t("companies:columns.tags")} {filters.sort.replace("-", "") === "tags" ? (filters.sort.startsWith("-") ? "↓" : "↑") : "↕"}</button>,
      cell: (row) =>
        row.tags.length > 0 ? (
          <span className="flex flex-wrap gap-1">
            {row.tags.map((tag) => (
              <Badge key={tag} variant="secondary">
                {tag}
              </Badge>
            ))}
          </span>
        ) : (
          <span className="text-muted-foreground">—</span>
        ),
    },
    {
      id: "updated",
      header: <button type="button" className="font-medium hover:text-primary" onClick={() => sortBy("updated_at")}>{t("companies:columns.updated")} {filters.sort.replace("-", "") === "updated_at" ? (filters.sort.startsWith("-") ? "↓" : "↑") : "↕"}</button>,
      cell: (row) => (
        <span className="text-muted-foreground">
          {formatDay(row.updated_at, i18n.language) ?? "—"}
        </span>
      ),
    },
  ]

  const renderCard = (row: CompanySummary) => (
    <div className="space-y-1">
      <div className="flex items-start justify-between gap-2">
        <span className="font-medium">{row.name}</span>
        <Badge className={relationshipClass[row.relationship]}>{t(`companies:relationship.${row.relationship}`)}</Badge>
      </div>
      {row.domain ? <p className="text-sm text-muted-foreground">{row.domain}</p> : null}
      <p className="text-xs text-muted-foreground">
        {t("companies:cards.updated", {
          date: formatDay(row.updated_at, i18n.language) ?? "—",
        })}
      </p>
    </div>
  )

  const footer = (
    <div className="flex flex-wrap items-center justify-between gap-2 border-t px-3 py-2">
      <p className="text-sm text-muted-foreground">
        {t("companies:pagination.summary", { total })}
      </p>
      <div className="flex items-center gap-2">
        <Button
          size="sm"
          variant="outline"
          disabled={cursors.length === 0}
          onClick={() => changePage(cursors.slice(0, -1))}
        >
          <ChevronLeftIcon className="size-4" aria-hidden="true" />
          {t("companies:pagination.previous")}
        </Button>
        <Button
          size="sm"
          variant="outline"
          disabled={!nextCursor}
          onClick={() => {
            if (nextCursor) changePage([...cursors, nextCursor])
          }}
        >
          {t("companies:pagination.next")}
          <ChevronRightIcon className="size-4" aria-hidden="true" />
        </Button>
      </div>
    </div>
  )

  return (
    <div className="space-y-6">
      <PageHeader
        title={t("companies:title")}
        description={t("companies:description")}
        onRefresh={() => void companies.refetch()}
        isRefreshing={companies.isFetching && !companies.isPending}
        refreshLabel={t("common:refresh")}
        actions={
          <Button size="sm" onClick={() => setDialogOpen(true)}>
            <PlusIcon className="size-4" aria-hidden="true" />
            {t("companies:actions.new")}
          </Button>
        }
      />

      <section className="space-y-3">
        <CompaniesFilterBar
          filters={filters}
          onSearchChange={onSearchChange}
          onRelationshipChange={onRelationshipChange}
          onTagChange={onTagChange}
          onClear={onClearFilters}
        />

        {selectedIds.length > 0 ? (
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border bg-muted/40 px-3 py-2 text-sm">
            <span>{t("companies:selection.count", { count: selectedIds.length })}</span>
            <Button size="sm" variant="ghost" onClick={() => setSelectedIds([])}>
              {t("companies:selection.clear")}
            </Button>
          </div>
        ) : null}

        <DataTable
          ariaLabel={t("companies:title")}
          columns={columns}
          rows={rows}
          getRowId={(row) => row.id}
          onRowClick={(row) => navigate(`/companies/${row.id}`)}
          renderCard={renderCard}
          rowActions={rowActions}
          rowActionsLabel={t("companies:row.actionsLabel")}
          selectable
          selectedIds={selectedIds}
          onSelectionChange={setSelectedIds}
          isLoading={companies.isPending}
          error={errorMessage}
          onRetry={companies.unauthorized ? undefined : () => void companies.refetch()}
          empty={empty}
          footer={rows.length > 0 && !companies.isError ? footer : undefined}
        />
      </section>

      <CompanyFormDialog
        open={dialogOpen}
        onOpenChange={setDialogOpen}
        onCreated={() => changePage([])}
      />
    </div>
  )
}
