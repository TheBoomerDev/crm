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
import { apiErrorMessage } from "@/features/users/api-error"
import type { AdminUser } from "@/features/users/types"
import { useUpdateUser } from "@/features/users/use-users"
import { useToast } from "@/hooks/use-toast"

type UserStatusDialogProps = {
  open: boolean
  onOpenChange: (open: boolean) => void
  /** Se activa o desactiva según `user.active`, nunca al revés. */
  user: AdminUser
  onDone?: (user: AdminUser) => void
}

/**
 * Confirmación de activar/desactivar (`PATCH /api/users/:id` con `active`).
 *
 * Desactivar revoca las sesiones del usuario (el backend sube `token_version`),
 * así que nunca ocurre por un clic accidental. Si el objetivo es el último
 * admin activo, la API responde `422 rule_violation` y su mensaje se muestra
 * tal cual: es la explicación exacta de por qué no se puede.
 */
export function UserStatusDialog({ open, onOpenChange, user, onDone }: UserStatusDialogProps) {
  const { t } = useTranslation()
  const { toast } = useToast()
  const update = useUpdateUser()
  const { reset: resetMutation } = update
  const nextActive = !user.active

  React.useEffect(() => {
    if (!open) return
    resetMutation()
  }, [open, resetMutation])

  const failure = update.isError
    ? apiErrorMessage(update.error, {
        fallback: t("users:statusDialog.error"),
        forbidden: t("users:error.forbidden"),
      })
    : null

  const onConfirm = async () => {
    try {
      const updated = await update.mutateAsync({ id: user.id, patch: { active: nextActive } })
      toast({
        title: nextActive
          ? t("users:toast.activated", { name: updated.name })
          : t("users:toast.deactivated", { name: updated.name }),
      })
      onOpenChange(false)
      onDone?.(updated)
    } catch {
      // La mutación guarda el error; se pinta bajo la descripción.
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={t("actions.close")} className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>
            {nextActive ? t("users:statusDialog.activateTitle") : t("users:statusDialog.deactivateTitle")}
          </DialogTitle>
          <DialogDescription>
            {nextActive
              ? t("users:statusDialog.activateDescription", { name: user.name })
              : t("users:statusDialog.deactivateDescription", { name: user.name })}
          </DialogDescription>
        </DialogHeader>

        {failure ? (
          <p
            role="alert"
            className="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-destructive"
          >
            {failure}
          </p>
        ) : null}

        <DialogFooter>
          <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
            {t("actions.cancel")}
          </Button>
          <Button
            type="button"
            variant={nextActive ? "default" : "destructive"}
            onClick={() => void onConfirm()}
            disabled={update.isPending}
          >
            {update.isPending
              ? t("users:statusDialog.working")
              : nextActive
                ? t("users:statusDialog.confirmActivate")
                : t("users:statusDialog.confirmDeactivate")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
