import type { LucideIcon } from "lucide-react"
import { AlertTriangleIcon } from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"

import { EmptyState } from "@/components/empty-state"
import { Button } from "@/components/ui/button"
import { Skeleton } from "@/components/ui/skeleton"
import {
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table"
import { cn } from "@/lib/utils"

export type DataTableColumn<T> = {
  id: string
  header: React.ReactNode
  cell: (row: T) => React.ReactNode
  headerClassName?: string
  cellClassName?: string
}

export type DataTableEmpty = {
  icon: LucideIcon
  title: string
  description: string
  action?: React.ReactNode
}

/**
 * Anchos de los huesos del esqueleto, uno por columna (cicla para que ninguna
 * fila parezca calcada). Un esqueleto con la forma del contenido se percibe más
 * rápido que un spinner y evita el salto de layout al llegar los datos
 * (docs/UI_UX §12).
 */
const SKELETON_WIDTHS = ["w-40", "w-24", "w-32", "w-20", "w-28"]

type DataTableProps<T> = {
  /** Accessible name of the table, e.g. the page title. */
  ariaLabel: string
  columns: DataTableColumn<T>[]
  rows: T[]
  getRowId: (row: T) => string
  onRowClick?: (row: T) => void
  /** Card rendering for <768 px: the table never scrolls horizontally (UI_UX §7). */
  renderCard?: (row: T) => React.ReactNode
  /**
   * Acciones de la fila (menú de iconos). Se pinta en la última columna, pegada
   * a la derecha, y en la esquina de la tarjeta en móvil. La pantalla decide qué
   * ofrece; la tabla sólo reserva el hueco y el nombre accesible.
   */
  rowActions?: (row: T) => React.ReactNode
  rowActionsLabel?: string
  selectable?: boolean
  selectedIds?: string[]
  onSelectionChange?: (ids: string[]) => void
  isLoading?: boolean
  loadingRows?: number
  /** Already-translated failure message; `null` while everything is fine. */
  error?: string | null
  onRetry?: () => void
  empty: DataTableEmpty
  footer?: React.ReactNode
  className?: string
}

const DEFAULT_SKELETON_ROWS = 6

/**
 * The table every list screen shares (UI_UX §7): sticky header, 40 px rows,
 * clickable rows, optional multi-select, skeleton while loading, empty state
 * with a CTA, error state with retry, and cards instead of horizontal scroll on
 * narrow screens. It owns layout and states, never data or copy that belongs to
 * a feature — those arrive through props.
 */
export function DataTable<T>({
  ariaLabel,
  columns,
  rows,
  getRowId,
  onRowClick,
  renderCard,
  rowActions,
  rowActionsLabel,
  selectable = false,
  selectedIds = [],
  onSelectionChange,
  isLoading = false,
  loadingRows = DEFAULT_SKELETON_ROWS,
  error = null,
  onRetry,
  empty,
  footer,
  className,
}: DataTableProps<T>) {
  const { t } = useTranslation()

  if (isLoading) {
    return (
      <div
        role="status"
        aria-busy="true"
        aria-label={t("table.loading")}
        className={cn("divide-y rounded-lg border bg-card", className)}
      >
        {Array.from({ length: loadingRows }).map((_, rowIndex) => (
          <div key={rowIndex} className="flex h-10 items-center gap-4 px-3">
            {columns.map((column, columnIndex) => (
              <Skeleton
                key={column.id}
                className={cn(
                  "h-3",
                  SKELETON_WIDTHS[(rowIndex + columnIndex) % SKELETON_WIDTHS.length]
                )}
              />
            ))}
            {rowActions ? <Skeleton className="ml-auto h-3 w-8" /> : null}
          </div>
        ))}
      </div>
    )
  }

  if (error) {
    return (
      <div
        role="alert"
        className={cn(
          "flex flex-col items-center gap-3 rounded-lg border border-dashed px-6 py-12 text-center",
          className
        )}
      >
        <span className="flex size-10 items-center justify-center rounded-full bg-destructive/10 text-destructive">
          <AlertTriangleIcon className="size-5" aria-hidden="true" />
        </span>
        <div className="space-y-1">
          <p className="text-sm font-medium">{t("table.errorTitle")}</p>
          <p className="mx-auto max-w-sm text-sm text-muted-foreground">{error}</p>
        </div>
        {onRetry ? (
          <Button size="sm" variant="outline" onClick={onRetry}>
            {t("table.retry")}
          </Button>
        ) : null}
      </div>
    )
  }

  if (rows.length === 0) {
    return <EmptyState {...empty} className={className} />
  }

  const visibleIds = rows.map(getRowId)
  const selected = new Set(selectedIds)
  const allSelected = visibleIds.length > 0 && visibleIds.every((id) => selected.has(id))
  const someSelected = visibleIds.some((id) => selected.has(id))

  const toggleAll = () => {
    if (!onSelectionChange) return
    onSelectionChange(allSelected ? [] : visibleIds)
  }

  const toggleRow = (id: string) => {
    if (!onSelectionChange) return
    const next = new Set(selected)
    if (next.has(id)) next.delete(id)
    else next.add(id)
    onSelectionChange(visibleIds.filter((candidate) => next.has(candidate)))
  }

  const handleRowClick = (event: React.MouseEvent, row: T) => {
    if (!onRowClick) return
    const target = event.target as HTMLElement
    // A checkbox, link or button inside the row owns its own click.
    if (target.closest("a,button,input,label")) return
    onRowClick(row)
  }

  return (
    <div className={cn("animate-content-in rounded-lg border bg-card", className)}>
      <div className="hidden max-h-[calc(100dvh-22rem)] overflow-y-auto md:block">
        <table className="w-full caption-bottom text-sm" aria-label={ariaLabel}>
          <TableHeader className="sticky top-0 z-10 bg-card">
            <TableRow className="hover:bg-transparent">
              {selectable ? (
                <TableHead className="w-10 pl-3">
                  <input
                    type="checkbox"
                    className="size-4 rounded border-input accent-primary"
                    checked={allSelected}
                    ref={(node) => {
                      if (node) node.indeterminate = someSelected && !allSelected
                    }}
                    onChange={toggleAll}
                    aria-label={t("table.selectAll")}
                  />
                </TableHead>
              ) : null}
              {columns.map((column) => (
                <TableHead key={column.id} className={cn("h-10 px-3", column.headerClassName)}>
                  {column.header}
                </TableHead>
              ))}
              {rowActions ? (
                <TableHead className="sticky right-0 z-20 h-10 w-10 bg-card px-1">
                  <span className="sr-only">{rowActionsLabel ?? t("common:actions.openMenu")}</span>
                </TableHead>
              ) : null}
            </TableRow>
          </TableHeader>
          <TableBody>
            {rows.map((row) => {
              const id = getRowId(row)
              return (
                <TableRow
                  key={id}
                  className={cn(
                    "h-10",
                    onRowClick ? "cursor-pointer focus-visible:bg-muted/50 focus-visible:outline-none" : null
                  )}
                  tabIndex={onRowClick ? 0 : undefined}
                  onClick={(event) => handleRowClick(event, row)}
                  onKeyDown={(event) => {
                    if (!onRowClick) return
                    if (event.key === "Enter" || event.key === " ") {
                      event.preventDefault()
                      onRowClick(row)
                    }
                  }}
                >
                  {selectable ? (
                    <TableCell className="w-10 pl-3">
                      <input
                        type="checkbox"
                        className="size-4 rounded border-input accent-primary"
                        checked={selected.has(id)}
                        onChange={() => toggleRow(id)}
                        aria-label={t("table.selectRow")}
                      />
                    </TableCell>
                  ) : null}
                  {columns.map((column) => (
                    <TableCell key={column.id} className={cn("px-3", column.cellClassName)}>
                      {column.cell(row)}
                    </TableCell>
                  ))}
                  {rowActions ? (
                    // Pegada a la derecha: con siete columnas la tabla se sale
                    // del ancho y una acción al final quedaría fuera de la
                    // vista. El fondo evita que el texto pase por debajo.
                    <TableCell className="sticky right-0 z-10 w-10 bg-card px-1 text-right">
                      {rowActions(row)}
                    </TableCell>
                  ) : null}
                </TableRow>
              )
            })}
          </TableBody>
        </table>
      </div>

      {renderCard ? (
        <ul className="space-y-2 p-3 md:hidden">
          {rows.map((row) => {
            const id = getRowId(row)
            return (
              <li key={id} className="rounded-lg border bg-card">
                <div className="flex items-start gap-2 p-3">
                  {selectable ? (
                    <input
                      type="checkbox"
                      className="mt-1 size-4 rounded border-input accent-primary"
                      checked={selected.has(id)}
                      onChange={() => toggleRow(id)}
                      aria-label={t("table.selectRow")}
                    />
                  ) : null}
                  <button
                    type="button"
                    onClick={() => onRowClick?.(row)}
                    className="flex-1 text-left focus-visible:outline-none"
                  >
                    {renderCard(row)}
                  </button>
                  {rowActions ? <div className="shrink-0">{rowActions(row)}</div> : null}
                </div>
              </li>
            )
          })}
        </ul>
      ) : null}

      {footer}
    </div>
  )
}
