import * as React from "react"
import { useTranslation } from "react-i18next"

import { Badge } from "@/components/ui/badge"
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table"
import { statsTotal, type ImportJob } from "@/features/imports/types"

/**
 * Informe de un job (`import_jobs`, docs/IMPORTACION.md §2).
 *
 * Es el mismo componente para la previsualización y para la ejecución real: el
 * pipeline es idéntico y lo único que cambia es `dry_run`, que se anuncia en
 * lugar de esconderse. Los contadores se pintan siempre los cinco —creados,
 * actualizados, omitidos, fallidos, total— porque un informe sin ceros no
 * distingue «no se omitió nada» de «el servidor no lo contó».
 *
 * Las incidencias se cortan a {@link MAX_VISIBLE_ISSUES}: un job grande puede
 * traer cientos y la pantalla no es un visor de logs.
 */

export const MAX_VISIBLE_ISSUES = 20

const STATUS_VARIANT = {
  running: "secondary",
  completed: "default",
  failed: "destructive",
} as const

export function ImportReport({
  job,
  heading,
  description,
}: {
  job: ImportJob
  heading: string
  description?: string
}) {
  const { t } = useTranslation()
  const headingId = React.useId()

  const stats = job.stats ?? { created: 0, updated: 0, skipped: 0, failed: 0 }
  const issues = Array.isArray(job.issues) ? job.issues : []
  const visibleIssues = issues.slice(0, MAX_VISIBLE_ISSUES)
  const status = job.status ?? "running"

  const counters: Array<{ key: string; label: string; value: number }> = [
    { key: "created", label: t("imports:report.created"), value: stats.created ?? 0 },
    { key: "updated", label: t("imports:report.updated"), value: stats.updated ?? 0 },
    { key: "skipped", label: t("imports:report.skipped"), value: stats.skipped ?? 0 },
    { key: "failed", label: t("imports:report.failed"), value: stats.failed ?? 0 },
    { key: "total", label: t("imports:report.total"), value: statsTotal(stats) },
  ]

  return (
    <section aria-labelledby={headingId} className="space-y-4 rounded-lg border p-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="space-y-1">
          <h2 id={headingId} className="text-sm font-medium">
            {heading}
          </h2>
          {description ? <p className="max-w-xl text-sm text-muted-foreground">{description}</p> : null}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Badge variant={STATUS_VARIANT[status]}>{t(`imports:report.status.${status}`)}</Badge>
          {job.dry_run ? <Badge variant="outline">{t("imports:report.dryRun")}</Badge> : null}
        </div>
      </div>

      <dl className="grid grid-cols-2 gap-3 sm:grid-cols-5">
        {counters.map((counter) => (
          <div key={counter.key} className="rounded-md border px-3 py-2">
            <dt className="text-xs text-muted-foreground">{counter.label}</dt>
            <dd className="text-lg font-semibold tabular-nums">{counter.value}</dd>
          </div>
        ))}
      </dl>

      <p className="text-xs text-muted-foreground">
        {t("imports:report.jobLabel")}: <span className="font-mono">{job.id}</span>
      </p>

      {status === "running" ? (
        <p role="status" className="text-sm text-muted-foreground">
          {t("imports:report.pending")}
        </p>
      ) : null}

      {job.error ? (
        <p role="alert" className="text-sm text-destructive">
          {t("imports:report.error", { message: job.error })}
        </p>
      ) : null}

      <div className="space-y-2">
        <h3 className="text-sm font-medium">{t("imports:report.issues")}</h3>
        {visibleIssues.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("imports:report.noIssues")}</p>
        ) : (
          <>
            <Table aria-label={t("imports:report.issues")}>
              <TableHeader>
                <TableRow>
                  <TableHead>{t("imports:report.issueColumns.entity")}</TableHead>
                  <TableHead>{t("imports:report.issueColumns.externalId")}</TableHead>
                  <TableHead>{t("imports:report.issueColumns.code")}</TableHead>
                  <TableHead>{t("imports:report.issueColumns.message")}</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {visibleIssues.map((issue, index) => (
                  <TableRow key={`${issue.entity}-${issue.external_id ?? index}-${issue.code}`}>
                    <TableCell className="whitespace-nowrap">{issue.entity}</TableCell>
                    <TableCell className="font-mono text-xs">{issue.external_id ?? "—"}</TableCell>
                    <TableCell className="whitespace-nowrap font-mono text-xs">{issue.code}</TableCell>
                    <TableCell>{issue.message}</TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
            {issues.length > visibleIssues.length ? (
              <p className="text-xs text-muted-foreground">
                {t("imports:report.issuesTruncated", {
                  shown: visibleIssues.length,
                  total: issues.length,
                })}
              </p>
            ) : null}
          </>
        )}
      </div>
    </section>
  )
}
