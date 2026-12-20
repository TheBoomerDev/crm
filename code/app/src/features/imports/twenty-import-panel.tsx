import { RefreshCwIcon } from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"

import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { buildImportRequest } from "@/features/imports/api"
import { hostFromUrl, isRecent, parseLimit } from "@/features/imports/form-state"
import { ImportReport } from "@/features/imports/import-report"
import {
  IMPORT_ENTITIES,
  IMPORT_POLICIES,
  type ImportEntity,
  type ImportJob,
  type ImportPolicy,
} from "@/features/imports/types"
import { useImportJob, usePreviewTwentyImport, useRunTwentyImport, useTwentyStatus } from "@/features/imports/use-imports"
import { ApiError } from "@/lib/api"
import { formatDay } from "@/lib/dates"

/**
 * Importación desde Twenty (docs/IMPORTACION.md §4).
 *
 * Dos pasos deliberados: **previsualizar** (mismo pipeline, `dry_run`) y
 * **lanzar**, que exige una confirmación explícita con la política elegida. El
 * plan es explícito en que esto es un trabajo auditable y no un botón mágico:
 * cada ejecución deja un `import_job` con contadores e incidencias, y la
 * pantalla enseña ese informe en vez de un «listo».
 *
 * El token de Twenty no se pide aquí nunca: vive en la configuración del
 * servidor y la tarjeta de estado solo cuenta si está configurado y responde.
 */

export function TwentyImportPanel() {
  const { t, i18n } = useTranslation()
  const statusQuery = useTwentyStatus()
  const preview = usePreviewTwentyImport()
  const run = useRunTwentyImport()

  const [selected, setSelected] = React.useState<Record<ImportEntity, boolean>>({
    companies: true,
    contacts: true,
    deals: true,
  })
  const [policy, setPolicy] = React.useState<ImportPolicy>("skip")
  const [limit, setLimit] = React.useState("")
  const [confirmOpen, setConfirmOpen] = React.useState(false)
  const [previewResult, setPreviewResult] = React.useState<ImportJob | null>(null)
  const [runResult, setRunResult] = React.useState<ImportJob | null>(null)

  const limitState = parseLimit(limit)
  const entities = React.useMemo(
    () => IMPORT_ENTITIES.filter((entity) => selected[entity]),
    [selected]
  )
  const busy = preview.isPending || run.isPending
  const canAct = entities.length > 0 && limitState.valid && !busy

  // Solo se hace seguimiento por id cuando el job puede seguir vivo: un job ya
  // terminado es inmutable y una lectura extra no aporta nada.
  const trackingId = runResult && runResult.status === "running" ? runResult.id : null
  const jobQuery = useImportJob(trackingId)
  /** La respuesta de `run` manda hasta que el seguimiento trae algo más nuevo. */
  const job: ImportJob | null = jobQuery.data ?? runResult

  const status = statusQuery.data
  const configured = status?.configured ?? Boolean(status?.base_url)
  const connected = status?.connected ?? configured
  const host = hostFromUrl(status?.base_url)
  const lastJob = status?.last_job ?? null
  const lastFinished = formatDay(lastJob?.finished_at ?? lastJob?.started_at, i18n.language) ?? "—"

  const describeError = React.useCallback(
    (error: unknown): string => {
      if (error instanceof ApiError) {
        if (error.isUnauthorized) return t("imports:error.unauthorized")
        if (error.status === 403) return t("imports:error.forbidden")
        if (error.isUnreachable || error.status === 404 || error.status === 501) {
          return t("imports:error.unavailable")
        }
        return t("imports:error.unknown", { message: error.message })
      }
      const message = error instanceof Error ? error.message : ""
      return t("imports:error.unknown", { message })
    },
    [t]
  )

  const handlePreview = (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    if (!canAct) return
    preview.mutate(
      buildImportRequest({ entities, policy, limit: limitState.value }),
      { onSuccess: (result) => setPreviewResult(result) }
    )
  }

  const handleRun = () => {
    setConfirmOpen(false)
    run.mutate(buildImportRequest({ entities, policy, limit: limitState.value }), {
      onSuccess: (result) => setRunResult(result),
    })
  }

  return (
    <div className="space-y-6">
      <section aria-labelledby="imports-status-heading" className="space-y-3 rounded-lg border p-4">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <h2 id="imports-status-heading" className="text-sm font-medium">
              {t("imports:status.heading")}
            </h2>
            <p className="max-w-xl text-sm text-muted-foreground">{t("imports:status.hint")}</p>
          </div>
          <Button
            type="button"
            size="sm"
            variant="outline"
            onClick={() => void statusQuery.refetch()}
            disabled={statusQuery.isFetching}
            aria-busy={statusQuery.isFetching}
          >
            <RefreshCwIcon aria-hidden="true" />
            {t("imports:status.refresh")}
          </Button>
        </div>

        {statusQuery.isPending ? (
          <p role="status" aria-busy="true" className="text-sm text-muted-foreground">
            {t("imports:status.checking")}
          </p>
        ) : null}

        {statusQuery.isError ? (
          <p role="alert" className="text-sm text-destructive">
            {describeError(statusQuery.error)}
          </p>
        ) : null}

        {status ? (
          <dl className="flex flex-wrap items-center gap-x-6 gap-y-2 text-sm">
            <div className="flex items-center gap-2">
              <dt className="text-muted-foreground">{t("imports:status.label")}</dt>
              <dd>
                <Badge variant={configured ? "secondary" : "outline"}>
                  {configured ? t("imports:status.configured") : t("imports:status.notConfigured")}
                </Badge>
              </dd>
            </div>
            {configured ? (
              <div className="flex items-center gap-2">
                <dt className="text-muted-foreground">{t("imports:status.host")}</dt>
                <dd className="font-mono text-xs">{host ?? t("imports:status.unknownHost")}</dd>
              </div>
            ) : null}
            {configured ? (
              <div className="flex items-center gap-2">
                <dt className="text-muted-foreground">{t("imports:status.reach")}</dt>
                <dd>
                  <Badge variant={connected ? "secondary" : "destructive"}>
                    {connected ? t("imports:status.connected") : t("imports:status.unreachable")}
                  </Badge>
                </dd>
              </div>
            ) : null}
          </dl>
        ) : null}

        {status ? (
          <div className="space-y-1 border-t pt-3 text-sm">
            <p className="font-medium">{t("imports:recent.title")}</p>
            {lastJob ? (
              <p className="text-muted-foreground">
                {lastJob.status === "running"
                  ? t("imports:recent.running", { id: lastJob.id })
                  : lastJob.status === "failed"
                    ? t("imports:recent.failed", { id: lastJob.id })
                    : t("imports:recent.completed", {
                        when: lastFinished,
                        created: lastJob.stats?.created ?? 0,
                        updated: lastJob.stats?.updated ?? 0,
                        skipped: lastJob.stats?.skipped ?? 0,
                      })}
              </p>
            ) : (
              <p className="text-muted-foreground">{t("imports:recent.none")}</p>
            )}
            {lastJob?.status === "completed" && isRecent(lastJob.finished_at ?? lastJob.started_at) ? (
              <p className="text-amber-600 dark:text-amber-400">{t("imports:recent.warning")}</p>
            ) : null}
          </div>
        ) : null}
      </section>

      <section aria-labelledby="imports-form-heading" className="space-y-4 rounded-lg border p-4">
        <h2 id="imports-form-heading" className="text-sm font-medium">
          {t("imports:form.heading")}
        </h2>

        <form className="space-y-4" onSubmit={handlePreview}>
          <fieldset className="space-y-2" disabled={busy}>
            <legend className="text-sm font-medium">{t("imports:form.entitiesLegend")}</legend>
            <div className="grid gap-2 sm:grid-cols-3">
              {IMPORT_ENTITIES.map((entity) => (
                <label
                  key={entity}
                  htmlFor={`imports-entity-${entity}`}
                  className="flex items-center gap-2 rounded-md border px-3 py-2 text-sm"
                >
                  <input
                    id={`imports-entity-${entity}`}
                    type="checkbox"
                    className="size-4 accent-primary"
                    checked={selected[entity]}
                    onChange={(event) =>
                      setSelected((previous) => ({ ...previous, [entity]: event.target.checked }))
                    }
                  />
                  <span>{t(`imports:form.entities.${entity}`)}</span>
                </label>
              ))}
            </div>
            <p className="text-xs text-muted-foreground">{t("imports:form.entitiesHint")}</p>
            {entities.length === 0 ? (
              <p role="alert" className="text-xs text-destructive">
                {t("imports:form.noEntities")}
              </p>
            ) : null}
          </fieldset>

          <div className="grid gap-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label htmlFor="imports-policy">{t("imports:form.policyLegend")}</Label>
              <select
                id="imports-policy"
                value={policy}
                disabled={busy}
                onChange={(event) => setPolicy(event.target.value as ImportPolicy)}
                className="h-9 w-full rounded-md border border-input bg-transparent px-3 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"
              >
                {IMPORT_POLICIES.map((option) => (
                  <option key={option} value={option}>
                    {t(`imports:form.policy.${option}`)}
                  </option>
                ))}
              </select>
              <p className="text-xs text-muted-foreground">{t("imports:form.policyHint")}</p>
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="imports-limit">{t("imports:form.limitLabel")}</Label>
              <Input
                id="imports-limit"
                inputMode="numeric"
                autoComplete="off"
                placeholder={t("imports:form.limitPlaceholder")}
                value={limit}
                disabled={busy}
                aria-invalid={!limitState.valid}
                aria-describedby="imports-limit-help"
                onChange={(event) => setLimit(event.target.value)}
              />
              <p
                id="imports-limit-help"
                className={
                  limitState.valid ? "text-xs text-muted-foreground" : "text-xs text-destructive"
                }
              >
                {limitState.valid ? t("imports:form.limitHint") : t("imports:form.limitInvalid")}
              </p>
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <Button type="submit" variant="outline" disabled={!canAct} aria-busy={preview.isPending}>
              {t("imports:actions.preview")}
            </Button>
            <Button type="button" disabled={!canAct} onClick={() => setConfirmOpen(true)}>
              {t("imports:actions.run")}
            </Button>
            <p className="text-xs text-muted-foreground">{t("imports:note.micros")}</p>
          </div>
        </form>

        {preview.isError ? (
          <p role="alert" className="text-sm text-destructive">
            {describeError(preview.error)}
          </p>
        ) : null}
        {run.isError ? (
          <p role="alert" className="text-sm text-destructive">
            {describeError(run.error)}
          </p>
        ) : null}
      </section>

      <div aria-live="polite" className="space-y-4">
        {!previewResult && !job ? (
          <p className="text-sm text-muted-foreground">{t("imports:preview.empty")}</p>
        ) : null}
        {previewResult ? (
          <ImportReport
            job={previewResult}
            heading={t("imports:preview.heading")}
            description={t("imports:preview.description")}
          />
        ) : null}
        {job ? <ImportReport job={job} heading={t("imports:report.title")} /> : null}
      </div>

      <Dialog open={confirmOpen} onOpenChange={setConfirmOpen}>
        <DialogContent closeLabel={t("common:actions.close")}>
          <DialogHeader>
            <DialogTitle>{t("imports:confirm.title")}</DialogTitle>
            <DialogDescription>
              {t("imports:confirm.description", {
                entities: entities.map((entity) => t(`imports:form.entities.${entity}`)).join(", "),
                policy: t(`imports:form.policy.${policy}`),
              })}
            </DialogDescription>
          </DialogHeader>
          <p className="text-sm text-muted-foreground">{t("imports:confirm.dryRun")}</p>
          <DialogFooter>
            <DialogClose asChild>
              <Button type="button" variant="outline">
                {t("imports:actions.cancel")}
              </Button>
            </DialogClose>
            <Button type="button" onClick={handleRun}>
              {t("imports:actions.confirmRun")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
