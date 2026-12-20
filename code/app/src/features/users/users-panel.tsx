import {
  ChevronLeftIcon,
  ChevronRightIcon,
  KeyRoundIcon,
  PencilIcon,
  PlusIcon,
  SearchIcon,
  SearchXIcon,
  UserCheckIcon,
  UserRoundIcon,
  UserXIcon,
} from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"

import { EmptyState } from "@/components/empty-state"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Skeleton } from "@/components/ui/skeleton"
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table"
import { ResetPasswordDialog } from "@/features/users/reset-password-dialog"
import type { AdminUser } from "@/features/users/types"
import { isCurrentUser, RoleBadge, StatusBadge } from "@/features/users/user-badges"
import { UserFormDialog } from "@/features/users/user-form-dialog"
import { UserStatusDialog } from "@/features/users/user-status-dialog"
import { AgentKeysDialog } from "@/features/users/agent-keys-dialog"
import { useUsers } from "@/features/users/use-users"
import { useSession } from "@/features/auth/session"
import { formatDay } from "@/lib/dates"

/**
 * Lista de administración de usuarios (API.md §Usuarios).
 *
 * - `GET /api/users` paginado por cursor; el buscador filtra en cliente sobre
 *   las filas ya cargadas (nombre, email y rol, incluido el rótulo traducido).
 * - Alta, edición, reset y activar/desactivar viven en diálogos propios: el
 *   reset y el alta sin contraseña devuelven una temporal que solo se muestra
 *   una vez, así que no pueden cerrarse antes de que se lea.
 * - El error de la API se pinta con su mensaje: `422 rule_violation` (último
 *   admin) se explica solo y el admin no tiene que adivinarlo.
 */
export function UsersPanel() {
  const { t, i18n } = useTranslation()
  const { user: currentUser } = useSession()

  const [search, setSearch] = React.useState("")
  const [cursors, setCursors] = React.useState<string[]>([])
  const [createOpen, setCreateOpen] = React.useState(false)
  const [editing, setEditing] = React.useState<AdminUser | null>(null)
  const [resetting, setResetting] = React.useState<AdminUser | null>(null)
  const [toggling, setToggling] = React.useState<AdminUser | null>(null)
  const [managingKeys, setManagingKeys] = React.useState<AdminUser | null>(null)

  const cursor = cursors[cursors.length - 1]
  const query = useUsers({ cursor })

  const items = React.useMemo(() => query.data?.items ?? [], [query.data])
  const total = query.data?.total ?? 0
  const nextCursor = query.data?.next_cursor ?? null

  const needle = search.trim().toLowerCase()
  const rows = React.useMemo(() => {
    if (!needle) return items
    return items.filter((row) =>
      [row.name, row.email, row.role, row.kind ?? "human", t(`users:role.${row.role}`), t(`users:kind.${row.kind ?? "human"}`)].some((value) =>
        value.toLowerCase().includes(needle)
      )
    )
  }, [items, needle, t])

  const errorMessage = query.isError
    ? query.unauthorized
      ? t("users:error.unauthorized")
      : query.forbidden
        ? t("users:error.forbidden")
        : t("users:error.list")
    : null

  const lastLogin = (row: AdminUser) =>
    formatDay(row.last_login_at, i18n.language) ?? t("users:table.never")

  const rowActions = (row: AdminUser) => {
    const self = isCurrentUser(row, currentUser?.id)
    return (
      <div className="flex items-center justify-end gap-1">
        <Button
          type="button"
          size="icon-sm"
          variant="ghost"
          aria-label={t("users:actions.edit", { name: row.name })}
          title={t("users:actions.edit", { name: row.name })}
          onClick={() => setEditing(row)}
        >
          <PencilIcon className="size-4" aria-hidden="true" />
        </Button>
        {row.kind === "agent" ? (
          <Button
            type="button"
            size="icon-sm"
            variant="ghost"
            aria-label={t("users:agentKeys.manageFor", { name: row.name })}
            title={t("users:agentKeys.manageFor", { name: row.name })}
            onClick={() => setManagingKeys(row)}
          ><KeyRoundIcon className="size-4" aria-hidden="true" /></Button>
        ) : (
          <Button
            type="button"
            size="icon-sm"
            variant="ghost"
            aria-label={t("users:actions.reset", { name: row.name })}
            title={t("users:actions.reset", { name: row.name })}
            onClick={() => setResetting(row)}
          ><KeyRoundIcon className="size-4" aria-hidden="true" /></Button>
        )}
        <Button
          type="button"
          size="icon-sm"
          variant="ghost"
          disabled={row.active && self}
          aria-label={
            row.active
              ? t("users:actions.deactivate", { name: row.name })
              : t("users:actions.activate", { name: row.name })
          }
          title={
            row.active && self
              ? t("users:actions.cannotDeactivateSelf")
              : row.active
                ? t("users:actions.deactivate", { name: row.name })
                : t("users:actions.activate", { name: row.name })
          }
          onClick={() => setToggling(row)}
        >
          {row.active ? (
            <UserXIcon className="size-4" aria-hidden="true" />
          ) : (
            <UserCheckIcon className="size-4" aria-hidden="true" />
          )}
        </Button>
      </div>
    )
  }

  const header = (
    <div className="flex flex-wrap items-center gap-2">
      <div className="relative min-w-56 flex-1">
        <SearchIcon
          className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
          aria-hidden="true"
        />
        <Input
          type="search"
          value={search}
          onChange={(event) => setSearch(event.target.value)}
          placeholder={t("users:search.placeholder")}
          aria-label={t("users:search.label")}
          className="pl-8"
        />
      </div>
      {!query.isPending && !query.isError ? (
        <p className="text-sm text-muted-foreground">
          {t("users:table.count", { shown: rows.length, total })}
        </p>
      ) : null}
      <Button size="sm" onClick={() => setCreateOpen(true)}>
        <PlusIcon className="size-4" aria-hidden="true" />
        {t("users:actions.new")}
      </Button>
    </div>
  )

  const body = () => {
    if (query.isPending) {
      return (
        <div
          role="status"
          aria-busy="true"
          aria-label={t("table.loading")}
          className="divide-y rounded-lg border bg-card"
        >
          {Array.from({ length: 5 }).map((_, index) => (
            <div key={index} className="flex h-10 items-center gap-4 px-3">
              <Skeleton className="h-3 w-40" />
              <Skeleton className="h-3 w-48" />
              <Skeleton className="ml-auto h-3 w-20" />
            </div>
          ))}
        </div>
      )
    }

    if (errorMessage) {
      return (
        <div
          role="alert"
          className="flex flex-col items-center gap-3 rounded-lg border border-dashed px-6 py-12 text-center"
        >
          <div className="space-y-1">
            <p className="text-sm font-medium">{t("table.errorTitle")}</p>
            <p className="mx-auto max-w-sm text-sm text-muted-foreground">{errorMessage}</p>
          </div>
          {query.unauthorized || query.forbidden ? null : (
            <Button size="sm" variant="outline" onClick={() => void query.refetch()}>
              {t("table.retry")}
            </Button>
          )}
        </div>
      )
    }

    if (rows.length === 0) {
      if (needle) {
        return (
          <EmptyState
            icon={SearchXIcon}
            title={t("users:noResults.title")}
            description={t("users:noResults.description")}
            action={
              <Button size="sm" variant="outline" onClick={() => setSearch("")}>
                {t("users:noResults.action")}
              </Button>
            }
          />
        )
      }

      return (
        <EmptyState
          icon={UserRoundIcon}
          title={t("users:empty.title")}
          description={t("users:empty.description")}
          action={
            <Button size="sm" variant="outline" onClick={() => setCreateOpen(true)}>
              {t("users:empty.action")}
            </Button>
          }
        />
      )
    }

    return (
      <div className="rounded-lg border bg-card">
        <div className="hidden max-h-[calc(100dvh-22rem)] overflow-y-auto md:block">
          <Table aria-label={t("users:title")}>
            <TableHeader className="sticky top-0 z-10 bg-card">
              <TableRow className="hover:bg-transparent">
                <TableHead className="h-10 px-3">{t("users:table.name")}</TableHead>
                <TableHead className="h-10 px-3">{t("users:table.email")}</TableHead>
                <TableHead className="h-10 px-3">{t("users:table.role")}</TableHead>
                <TableHead className="h-10 px-3">{t("users:table.status")}</TableHead>
                <TableHead className="h-10 px-3">{t("users:table.lastLogin")}</TableHead>
                <TableHead className="h-10 px-3 text-right">
                  {t("users:table.actions")}
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((row) => (
                <TableRow key={row.id} className="h-10">
                  <TableCell className="max-w-56 px-3">
                    <span className="flex min-w-0 items-center gap-1.5">
                      <span className="truncate font-medium">{row.name}</span>
                      {row.kind === "agent" ? <span className="shrink-0 rounded-full border px-1.5 py-0.5 text-[10px] text-muted-foreground">{t("users:kind.agent")}</span> : null}
                      {isCurrentUser(row, currentUser?.id) ? (
                        <span className="shrink-0 text-xs text-muted-foreground">
                          {t("users:table.you")}
                        </span>
                      ) : null}
                    </span>
                  </TableCell>
                  <TableCell className="max-w-64 px-3">
                    <span className="block truncate text-muted-foreground">{row.email}</span>
                  </TableCell>
                  <TableCell className="px-3">
                    <RoleBadge role={row.role} />
                  </TableCell>
                  <TableCell className="px-3">
                    <StatusBadge active={row.active} />
                  </TableCell>
                  <TableCell className="px-3 text-muted-foreground">{lastLogin(row)}</TableCell>
                  <TableCell className="px-3">{rowActions(row)}</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>

        <ul className="space-y-2 p-3 md:hidden">
          {rows.map((row) => (
            <li key={row.id} className="space-y-2 rounded-lg border bg-card p-3">
              <div className="flex items-start justify-between gap-2">
                <div className="min-w-0">
                  <p className="truncate text-sm font-medium">{row.name}</p>
                  <p className="truncate text-xs text-muted-foreground">{row.email}</p>
                </div>
                <StatusBadge active={row.active} />
              </div>
              <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                <RoleBadge role={row.role} />
                <span>{lastLogin(row)}</span>
              </div>
              {rowActions(row)}
            </li>
          ))}
        </ul>

        <div className="flex flex-wrap items-center justify-between gap-2 border-t px-3 py-2">
          <p className="text-sm text-muted-foreground">
            {t("users:pagination.summary", { count: total })}
          </p>
          <div className="flex items-center gap-2">
            <Button
              size="sm"
              variant="outline"
              disabled={cursors.length === 0}
              onClick={() => setCursors(cursors.slice(0, -1))}
            >
              <ChevronLeftIcon className="size-4" aria-hidden="true" />
              {t("users:pagination.previous")}
            </Button>
            <Button
              size="sm"
              variant="outline"
              disabled={!nextCursor}
              onClick={() => {
                if (nextCursor) setCursors([...cursors, nextCursor])
              }}
            >
              {t("users:pagination.next")}
              <ChevronRightIcon className="size-4" aria-hidden="true" />
            </Button>
          </div>
        </div>
      </div>
    )
  }

  return (
    <section className="space-y-3">
      {header}
      {body()}

      {createOpen ? (
        <UserFormDialog open onOpenChange={setCreateOpen} onSaved={() => setCursors([])} />
      ) : null}
      {editing ? (
        <UserFormDialog open user={editing} onOpenChange={(open) => !open && setEditing(null)} />
      ) : null}
      {resetting ? (
        <ResetPasswordDialog
          open
          user={resetting}
          onOpenChange={(open) => !open && setResetting(null)}
        />
      ) : null}
      {managingKeys ? <AgentKeysDialog agent={managingKeys} onClose={() => setManagingKeys(null)} /> : null}
      {toggling ? (
        <UserStatusDialog
          open
          user={toggling}
          onOpenChange={(open) => {
            if (!open) setToggling(null)
          }}
          onDone={() => setToggling(null)}
        />
      ) : null}
    </section>
  )
}
