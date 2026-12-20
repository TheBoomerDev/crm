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
import { Label } from "@/components/ui/label"
import type { DealSummary } from "@/features/deals/types"

type LostReasonDialogProps = {
  deal: DealSummary | null
  open: boolean
  onOpenChange: (open: boolean) => void
  onConfirm: (reason: string) => void
  pending?: boolean
}

/**
 * Motivo de pérdida (`lost_reason` es obligatorio en el backend: mover a
 * `lost` sin él responde `422 rule_violation`).
 *
 * El diálogo no deja que la petición salga con el campo vacío: el botón de
 * confirmar está deshabilitado y el texto explica por qué. Se abre igual desde
 * el arrastre y desde el `<select>` de la tarjeta, así que el invariante vive
 * en un solo sitio.
 */
export function LostReasonDialog({
  deal,
  open,
  onOpenChange,
  onConfirm,
  pending = false,
}: LostReasonDialogProps) {
  const { t } = useTranslation()
  const [reason, setReason] = React.useState("")

  React.useEffect(() => {
    if (open) setReason("")
  }, [open, deal?.id])

  const trimmed = reason.trim()

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={t("actions.close")}>
        <DialogHeader>
          <DialogTitle>{t("pipeline.lost.title")}</DialogTitle>
          <DialogDescription>
            {t("pipeline.lost.description", { title: deal?.title ?? "" })}
          </DialogDescription>
        </DialogHeader>

        <form
          className="space-y-3"
          onSubmit={(event) => {
            event.preventDefault()
            if (trimmed === "") return
            onConfirm(trimmed)
          }}
        >
          <div className="space-y-1.5">
            <Label htmlFor="deal-lost-reason">{t("pipeline.lost.reasonLabel")}</Label>
            <textarea
              id="deal-lost-reason"
              rows={3}
              required
              value={reason}
              aria-describedby="deal-lost-reason-hint"
              placeholder={t("pipeline.lost.reasonPlaceholder")}
              className="w-full min-w-0 rounded-md border border-input bg-transparent px-3 py-2 text-sm shadow-xs outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"
              onChange={(event) => setReason(event.target.value)}
            />
            <p id="deal-lost-reason-hint" className="text-xs text-muted-foreground">
              {t("pipeline.lost.reasonHint")}
            </p>
          </div>

          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              onClick={() => onOpenChange(false)}
              disabled={pending}
            >
              {t("actions.cancel")}
            </Button>
            <Button type="submit" variant="destructive" disabled={pending || trimmed === ""}>
              {pending ? t("pipeline.lost.confirming") : t("pipeline.lost.confirm")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
