import * as React from "react"
import { useTranslation } from "react-i18next"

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
import { resolveCompanyId } from "@/features/companies/api"
import type { CompanyDetail, MergeResult } from "@/features/companies/detail-types"
import {
  useArchiveCompany,
  useMergeCompany,
} from "@/features/companies/use-company-detail"
import { useToast } from "@/hooks/use-toast"
import { ApiError } from "@/lib/api"

type CompanyIdentity = Pick<CompanyDetail, "id" | "name">

type ArchiveCompanyDialogProps = {
  open: boolean
  onOpenChange: (open: boolean) => void
  company: CompanyIdentity
  onArchived?: (company: CompanyDetail) => void
}

/**
 * Archivar es reversible (`POST /restore`), pero cambia lo que el equipo ve en
 * todas las listas: el diálogo pide confirmación explícita y dice exactamente
 * qué empresa se archiva.
 */
export function ArchiveCompanyDialog({
  open,
  onOpenChange,
  company,
  onArchived,
}: ArchiveCompanyDialogProps) {
  const { t } = useTranslation()
  const { toast } = useToast()
  const archive = useArchiveCompany(company.id)
  const { reset } = archive

  React.useEffect(() => {
    if (open) reset()
  }, [open, reset])

  const onConfirm = async () => {
    try {
      const archived = await archive.mutateAsync()
      toast({ title: t("companies:detail.archive.done", { name: archived.name }) })
      onOpenChange(false)
      onArchived?.(archived)
    } catch {
      // The mutation error is rendered below the description.
    }
  }

  const failure = archive.isError
    ? archive.error instanceof ApiError && archive.error.isUnauthorized
      ? t("companies:error.unauthorized")
      : t("companies:detail.archive.error")
    : null

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={t("actions.close")}>
        <DialogHeader>
          <DialogTitle>
            {t("companies:detail.archive.title", { name: company.name })}
          </DialogTitle>
          <DialogDescription>{t("companies:detail.archive.description")}</DialogDescription>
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
              ? t("companies:detail.archive.archiving")
              : t("companies:detail.archive.confirm")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

type MergeCompanyDialogProps = {
  open: boolean
  onOpenChange: (open: boolean) => void
  /** La empresa abierta es siempre la que sobrevive: el perdedor se busca. */
  winner: CompanyIdentity
  onMerged?: (result: MergeResult) => void
}

/**
 * Fusionar es la única acción sin vuelta atrás razonable: mueve contactos,
 * acciones y oportunidades al ganador y archiva al perdedor con `merged_into`.
 * Por eso el formulario pide el perdedor **y** una confirmación aparte, y no
 * acepta un resultado difuso de búsqueda: id o dominio exactos.
 */
export function MergeCompanyDialog({
  open,
  onOpenChange,
  winner,
  onMerged,
}: MergeCompanyDialogProps) {
  const { t } = useTranslation()
  const { toast } = useToast()
  const merge = useMergeCompany(winner.id)
  const { reset } = merge
  const [term, setTerm] = React.useState("")
  const [keepNotes, setKeepNotes] = React.useState(true)
  const [confirmed, setConfirmed] = React.useState(false)
  const [lookupError, setLookupError] = React.useState<string | null>(null)
  const [resolving, setResolving] = React.useState(false)

  React.useEffect(() => {
    if (!open) return
    reset()
    setTerm("")
    setKeepNotes(true)
    setConfirmed(false)
    setLookupError(null)
    setResolving(false)
  }, [open, reset])

  const canSubmit = term.trim().length > 0 && confirmed && !resolving && !merge.isPending

  const onSubmit = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    if (!canSubmit) return

    setLookupError(null)
    setResolving(true)
    try {
      const loser = await resolveCompanyId(term)
      if (!loser) {
        setLookupError(t("companies:detail.merge.notFound"))
        return
      }
      if (loser.id === winner.id) {
        setLookupError(t("companies:detail.merge.sameCompany"))
        return
      }

      const result = await merge.mutateAsync({ loser_id: loser.id, keep_notes: keepNotes })
      const moved = result.moved.contacts + result.moved.activities + result.moved.deals
      toast({
        title: result.already_merged
          ? t("companies:detail.merge.alreadyMerged")
          : t("companies:detail.merge.done", { records: moved, name: loser.name }),
      })
      onOpenChange(false)
      onMerged?.(result)
    } catch (error) {
      setLookupError(
        error instanceof ApiError && error.status === 404
          ? t("companies:detail.merge.notFound")
          : t("companies:detail.merge.error")
      )
    } finally {
      setResolving(false)
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={t("actions.close")}>
        <DialogHeader>
          <DialogTitle>
            {t("companies:detail.merge.title", { name: winner.name })}
          </DialogTitle>
          <DialogDescription>
            {t("companies:detail.merge.description", { name: winner.name })}
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={(event) => void onSubmit(event)} className="space-y-4">
          <div className="space-y-1.5">
            <Label htmlFor="merge-loser">{t("companies:detail.merge.loserLabel")}</Label>
            <Input
              id="merge-loser"
              value={term}
              onChange={(event) => setTerm(event.target.value)}
              placeholder={t("companies:detail.merge.loserPlaceholder")}
              autoComplete="off"
              aria-invalid={lookupError ? true : undefined}
              aria-describedby={lookupError ? "merge-loser-error" : undefined}
            />
          </div>

          <div className="flex items-start gap-2">
            <input
              id="merge-keep-notes"
              type="checkbox"
              className="mt-0.5 size-4 rounded border-input accent-primary"
              checked={keepNotes}
              onChange={(event) => setKeepNotes(event.target.checked)}
            />
            <Label htmlFor="merge-keep-notes" className="font-normal">
              {t("companies:detail.merge.keepNotes")}
            </Label>
          </div>

          <div className="flex items-start gap-2">
            <input
              id="merge-confirm"
              type="checkbox"
              className="mt-0.5 size-4 rounded border-input accent-primary"
              checked={confirmed}
              onChange={(event) => setConfirmed(event.target.checked)}
            />
            <Label htmlFor="merge-confirm" className="font-normal">
              {t("companies:detail.merge.confirmLabel")}
            </Label>
          </div>

          {lookupError ? (
            <p id="merge-loser-error" role="alert" className="text-sm text-destructive">
              {lookupError}
            </p>
          ) : null}

          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
              {t("actions.cancel")}
            </Button>
            <Button type="submit" variant="destructive" disabled={!canSubmit}>
              {resolving || merge.isPending
                ? t("companies:detail.merge.submitting")
                : t("companies:detail.merge.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
