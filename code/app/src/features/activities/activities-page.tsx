import { HistoryIcon, PlusIcon } from "lucide-react"
import { useState, type FormEvent } from "react"
import { useTranslation } from "react-i18next"
import { useSearchParams } from "react-router-dom"

import { EmptyState } from "@/components/empty-state"
import { PageHeader } from "@/components/page-header"
import { Badge } from "@/components/ui/badge"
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
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Label } from "@/components/ui/label"
import { ActivityDialog } from "@/features/activities/activity-dialog"
import { useCancelActivity, useCompleteActivity, useSetActivityStatus } from "@/features/activities/use-activity-mutations"
import {
  useActivityDirectory,
  useActivityList,
  type ActivityListFilters,
} from "@/features/activities/use-activities-list"
import {
  ACTIVITY_STATUSES,
  ACTIVITY_TYPES,
  type ActivityStatus,
  type ActivitySummary,
} from "@/features/activities/types"
import { ActivityDetailDialog } from "@/features/dashboard/activity-detail-dialog"
import { useActivityParam } from "@/features/dashboard/activity-param"
import { ApiError } from "@/lib/api"
import { useToast } from "@/hooks/use-toast"
import { cn } from "@/lib/utils"

const FILTER_KEYS = ["kind", "status", "type", "from", "to"] as const

function filtersFrom(params: URLSearchParams): ActivityListFilters {
  const filters: ActivityListFilters = {}
  for (const key of FILTER_KEYS) {
    const value = params.get(key)
    if (value) filters[key] = value
  }
  return filters
}

/**
 * Fecha efectiva de la fila: `due_at` en tareas y `occurred_at` en
 * interacciones. Es la misma regla que usa el backend para agrupar días, así que
 * lo que se ve aquí y lo que se ve en el calendario coinciden.
 */
function activityAt(activity: ActivitySummary): Date | null {
  const iso = activity.kind === "task" ? activity.due_at : activity.occurred_at
  return iso ? new Date(iso) : null
}

const STATUS_TONE: Record<string, string> = {
  open: "bg-primary/10 text-primary",
  done: "bg-emerald-500/10 text-emerald-600 dark:text-emerald-400",
  cancelled: "bg-muted text-muted-foreground line-through",
}

/**
 * `/activities` — histórico completo (docs/UI_UX §6).
 *
 * Es el registro: todo lo que ocurrió y todo lo que está agendado, filtrable.
 * El calendario responde «qué toca este mes»; esta pantalla responde «qué hemos
 * hecho», que es la otra mitad del CRM. Los filtros van en la URL para que un
 * enlace a «las llamadas de la semana pasada» sea compartible.
 */
export default function ActivitiesPage() {
  const { t, i18n } = useTranslation()
  const [params, setParams] = useSearchParams()
  const [dialogOpen, setDialogOpen] = useState(false)
  const [cancelTarget, setCancelTarget] = useState<ActivitySummary | null>(null)
  const [cancelReason, setCancelReason] = useState("")
  const [cancelReasonError, setCancelReasonError] = useState(false)
  const { openActivity } = useActivityParam()
  const { toast } = useToast()
  const complete = useCompleteActivity()
  const cancel = useCancelActivity()
  const setStatus = useSetActivityStatus()

  const filters = filtersFrom(params)
  const list = useActivityList(filters)
  const directory = useActivityDirectory()

  const items = list.data?.pages.flatMap((page) => page.items) ?? []
  const total = list.data?.pages[0]?.total ?? 0
  const hasFilters = Object.keys(filters).length > 0

  const dateFormat = new Intl.DateTimeFormat(i18n.language, {
    dateStyle: "short",
    timeStyle: "short",
  })

  function setFilter(key: string, value: string) {
    const next = new URLSearchParams(params)
    if (value) next.set(key, value)
    else next.delete(key)
    setParams(next, { replace: true })
  }

  function describeFailure(error: unknown) {
    if (!(error instanceof ApiError)) return t("activities:errors.generic")
    if (error.isUnreachable) return t("activities:errors.network")
    if (error.isUnauthorized) return t("activities:errors.session")
    if (error.status === 422) return t("activities:errors.ruleViolation")
    if (error.status === 404) return t("activities:errors.notFound")
    if (error.status === 400) return t("activities:errors.validation")
    return t("activities:errors.generic")
  }

  async function changeStatus(activity: ActivitySummary, status: ActivityStatus) {
    if (status === activity.status) return
    if (status === "cancelled") {
      setCancelTarget(activity)
      setCancelReason("")
      setCancelReasonError(false)
      return
    }

    try {
      if (status === "done") await complete.mutateAsync({ id: activity.id })
      else await setStatus.mutateAsync({ id: activity.id, status })
      toast({ title: status === "done" ? t("calendar:dayPanel.completed") : t("activities:dialog.updated") })
    } catch (error) {
      toast({ variant: "destructive", title: describeFailure(error) })
    }
  }

  async function submitCancellation(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!cancelTarget) return
    const reason = cancelReason.trim()
    if (!reason) {
      setCancelReasonError(true)
      return
    }

    try {
      await cancel.mutateAsync({ id: cancelTarget.id, reason })
      toast({ title: t("calendar:dayPanel.cancelled") })
      setCancelTarget(null)
      setCancelReason("")
      setCancelReasonError(false)
    } catch (error) {
      toast({ variant: "destructive", title: describeFailure(error) })
    }
  }

  return (
    <div className="space-y-6">
      <PageHeader
        title={t("activities:title")}
        description={t("activities:description")}
        actions={
          <Button size="sm" onClick={() => setDialogOpen(true)}>
            <PlusIcon className="size-4" aria-hidden="true" />
            {t("activities:newAction")}
          </Button>
        }
      />

      <section className="space-y-3 rounded-lg border bg-card">
        <div className="flex flex-wrap items-end gap-3 border-b p-3">
          <label className="grid gap-1 text-xs">
            <span className="text-muted-foreground">{t("activities:filters.kind")}</span>
            <select
              className="h-9 rounded-md border bg-background px-2 text-sm"
              value={filters.kind ?? ""}
              onChange={(event) => setFilter("kind", event.target.value)}
            >
              <option value="">{t("activities:filters.all")}</option>
              <option value="interaction">{t("activities:kinds.interaction")}</option>
              <option value="task">{t("activities:kinds.task")}</option>
            </select>
          </label>

          <label className="grid gap-1 text-xs">
            <span className="text-muted-foreground">{t("activities:filters.status")}</span>
            <select
              className="h-9 rounded-md border bg-background px-2 text-sm"
              value={filters.status ?? ""}
              onChange={(event) => setFilter("status", event.target.value)}
            >
              <option value="">{t("activities:filters.all")}</option>
              {ACTIVITY_STATUSES.map((status) => (
                <option key={status} value={status}>
                  {t(`activities:status.${status}`)}
                </option>
              ))}
            </select>
          </label>

          <label className="grid gap-1 text-xs">
            <span className="text-muted-foreground">{t("activities:filters.type")}</span>
            <select
              className="h-9 rounded-md border bg-background px-2 text-sm"
              value={filters.type ?? ""}
              onChange={(event) => setFilter("type", event.target.value)}
            >
              <option value="">{t("activities:filters.all")}</option>
              {ACTIVITY_TYPES.map((type) => (
                <option key={type} value={type}>
                  {t(`activities:types.${type}`)}
                </option>
              ))}
            </select>
          </label>

          <label className="grid gap-1 text-xs">
            <span className="text-muted-foreground">{t("activities:filters.from")}</span>
            <Input
              type="date"
              className="h-9 w-40"
              value={filters.from ?? ""}
              onChange={(event) => setFilter("from", event.target.value)}
            />
          </label>

          <label className="grid gap-1 text-xs">
            <span className="text-muted-foreground">{t("activities:filters.to")}</span>
            <Input
              type="date"
              className="h-9 w-40"
              value={filters.to ?? ""}
              onChange={(event) => setFilter("to", event.target.value)}
            />
          </label>

          {hasFilters ? (
            <Button variant="ghost" size="sm" onClick={() => setParams({}, { replace: true })}>
              {t("activities:filters.clear")}
            </Button>
          ) : null}

          <span className="ml-auto text-xs text-muted-foreground">
            {t("activities:filters.total", { count: total })}
          </span>
        </div>

        {list.isError ? (
          <div className="p-6 text-sm">
            <p className="font-medium">{t("activities:error.title")}</p>
            <p className="text-muted-foreground">{t("activities:error.description")}</p>
            <Button className="mt-3" size="sm" variant="outline" onClick={() => list.refetch()}>
              {t("activities:error.retry")}
            </Button>
          </div>
        ) : list.isLoading ? (
          <div className="space-y-2 p-3" data-testid="activities-skeleton">
            {Array.from({ length: 6 }).map((_, index) => (
              <Skeleton key={index} className="h-9 w-full" />
            ))}
          </div>
        ) : items.length === 0 ? (
          <EmptyState
            className="border-0"
            icon={HistoryIcon}
            title={t("activities:empty.title")}
            description={t("activities:empty.description")}
            action={
              <Button size="sm" variant="outline" onClick={() => setDialogOpen(true)}>
                {t("activities:empty.action")}
              </Button>
            }
          />
        ) : (
          <>
            <div className="overflow-x-auto">
              <Table>
                <TableHeader>
                  <TableRow className="hover:bg-transparent">
                    {(["date", "type", "title", "company", "contact", "status"] as const).map(
                      (column) => (
                        <TableHead key={column} className="h-10 whitespace-nowrap">
                          {t(`activities:columns.${column}`)}
                        </TableHead>
                      ),
                    )}
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {items.map((activity) => {
                    const at = activityAt(activity)
                    const company = directory.companyName(activity.company_id)
                    const contact = activity.contact_ids
                      .map((id) => directory.contactName(id))
                      .find(Boolean)
                    return (
                      <TableRow key={activity.id} className="align-top">
                        <TableCell className="whitespace-nowrap text-xs text-muted-foreground">
                          {at ? dateFormat.format(at) : "—"}
                        </TableCell>
                        <TableCell className="whitespace-nowrap text-xs">
                          {t(`activities:types.${activity.type}`)}
                        </TableCell>
                        <TableCell className="max-w-[22rem]">
                          <button
                            type="button"
                            aria-label={t("activities:openDetail", { title: activity.title })}
                            onClick={() => openActivity(activity.id)}
                            className="block max-w-full truncate rounded-sm text-left font-medium underline-offset-2 hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                          >
                            {activity.title}
                          </button>
                          {activity.summary ? (
                            <span className="block truncate text-xs text-muted-foreground">
                              {activity.summary}
                            </span>
                          ) : null}
                        </TableCell>
                        <TableCell className="whitespace-nowrap text-xs">
                          {company ?? <span className="text-muted-foreground">—</span>}
                        </TableCell>
                        <TableCell className="whitespace-nowrap text-xs">
                          {contact ?? <span className="text-muted-foreground">—</span>}
                        </TableCell>
                        <TableCell>
                          {activity.kind === "task" && activity.status !== "cancelled" ? (
                            <select
                              aria-label={t("activities:statusSelectLabel", { title: activity.title })}
                              className="h-8 max-w-full rounded-md border bg-background px-2 text-xs focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                              value={activity.status}
                              disabled={setStatus.isPending || complete.isPending || cancel.isPending}
                              onChange={(event) =>
                                void changeStatus(activity, event.target.value as ActivityStatus)
                              }
                            >
                              {ACTIVITY_STATUSES.map((status) => (
                                <option key={status} value={status}>
                                  {t(`activities:status.${status}`)}
                                </option>
                              ))}
                            </select>
                          ) : (
                            <Badge
                              variant="outline"
                              className={cn("border-0 text-xs", STATUS_TONE[activity.status])}
                            >
                              {t(`activities:status.${activity.status}`)}
                            </Badge>
                          )}
                        </TableCell>
                      </TableRow>
                    )
                  })}
                </TableBody>
              </Table>
            </div>

            {list.hasNextPage ? (
              <div className="flex justify-center border-t p-3">
                <Button
                  variant="outline"
                  size="sm"
                  disabled={list.isFetchingNextPage}
                  onClick={() => list.fetchNextPage()}
                >
                  {list.isFetchingNextPage
                    ? t("activities:pagination.loading")
                    : t("activities:pagination.more")}
                </Button>
              </div>
            ) : null}
          </>
        )}
      </section>

      <ActivityDialog open={dialogOpen} onOpenChange={setDialogOpen} />
      <ActivityDetailDialog />
      <Dialog
        open={cancelTarget !== null}
        onOpenChange={(open) => {
          if (open || cancel.isPending) return
          setCancelTarget(null)
          setCancelReason("")
          setCancelReasonError(false)
        }}
      >
        <DialogContent>
          <form onSubmit={(event) => void submitCancellation(event)}>
            <DialogHeader>
              <DialogTitle>
                {t("activities:cancelDialog.title", { title: cancelTarget?.title ?? "" })}
              </DialogTitle>
              <DialogDescription>{t("activities:cancelDialog.description")}</DialogDescription>
            </DialogHeader>
            <div className="grid gap-2 py-4">
              <Label htmlFor="activity-cancellation-reason">
                {t("activities:cancelDialog.reasonLabel")}
              </Label>
              <textarea
                id="activity-cancellation-reason"
                name="cancellationReason"
                value={cancelReason}
                aria-invalid={cancelReasonError}
                aria-describedby={cancelReasonError ? "activity-cancellation-error" : undefined}
                onChange={(event) => {
                  setCancelReason(event.target.value)
                  if (event.target.value.trim()) setCancelReasonError(false)
                }}
                className="min-h-20 w-full resize-y rounded-md border border-input bg-background px-3 py-2 text-sm outline-none placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-ring"
              />
              {cancelReasonError ? (
                <p id="activity-cancellation-error" role="alert" className="text-sm text-destructive">
                  {t("activities:cancelDialog.reasonRequired")}
                </p>
              ) : null}
            </div>
            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                disabled={cancel.isPending}
                onClick={() => setCancelTarget(null)}
              >
                {t("activities:cancelDialog.back")}
              </Button>
              <Button type="submit" variant="destructive" disabled={cancel.isPending}>
                {cancel.isPending
                  ? t("activities:cancelDialog.saving")
                  : t("activities:cancelDialog.confirm")}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  )
}
