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
import { CopyButton } from "@/features/users/copy-button"
import type { AdminUser, ResetPasswordResponse } from "@/features/users/types"
import { useResetUserPassword } from "@/features/users/use-users"
import { useToast } from "@/hooks/use-toast"

type ResetPasswordDialogProps = {
  open: boolean
  onOpenChange: (open: boolean) => void
  user: AdminUser
}

/**
 * Reset de contraseña (API.md §Usuarios).
 *
 * El servidor devuelve la temporal **una sola vez**; por eso el diálogo no se
 * limita a un toast: la deja en pantalla con botón de copiar y avisa de que no
 * se puede recuperar. Pedir otro reset es la única forma de ver una nueva.
 */
export function ResetPasswordDialog({ open, onOpenChange, user }: ResetPasswordDialogProps) {
  const { t } = useTranslation()
  const { toast } = useToast()
  const reset = useResetUserPassword()
  const { reset: resetMutation } = reset
  const [result, setResult] = React.useState<ResetPasswordResponse | null>(null)

  React.useEffect(() => {
    if (!open) return
    setResult(null)
    resetMutation()
  }, [open, resetMutation])

  const failure = reset.isError
    ? apiErrorMessage(reset.error, {
        fallback: t("users:reset.error"),
        forbidden: t("users:error.forbidden"),
      })
    : null

  const onConfirm = async () => {
    try {
      const response = await reset.mutateAsync(user.id)
      setResult(response)
      toast({ title: t("users:toast.reset", { name: user.name }) })
    } catch {
      // La mutación guarda el error; se pinta bajo la descripción.
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={t("actions.close")} className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>
            {result ? t("users:reset.doneTitle") : t("users:reset.title")}
          </DialogTitle>
          <DialogDescription>
            {result
              ? t("users:reset.doneDescription", { name: user.name })
              : t("users:reset.description", { name: user.name })}
          </DialogDescription>
        </DialogHeader>

        {result ? (
          <div className="space-y-3">
            <p className="text-sm">{t("users:temporary.warning")}</p>
            <code className="block overflow-x-auto rounded-md border bg-muted px-3 py-2 font-mono text-sm">
              {result.temporary_password}
            </code>
            <CopyButton
              value={result.temporary_password}
              label={t("users:temporary.copy")}
              copiedLabel={t("users:temporary.copied")}
              failedLabel={t("users:temporary.copyFailed")}
            />
          </div>
        ) : (
          <div className="space-y-3">
            <p className="rounded-md border border-dashed px-3 py-2 text-sm text-muted-foreground">
              {t("users:reset.sessions")}
            </p>
            {failure ? (
              <p
                role="alert"
                className="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-destructive"
              >
                {failure}
              </p>
            ) : null}
          </div>
        )}

        <DialogFooter>
          {result ? (
            <Button type="button" onClick={() => onOpenChange(false)}>
              {t("users:temporary.done")}
            </Button>
          ) : (
            <>
              <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
                {t("actions.cancel")}
              </Button>
              <Button type="button" onClick={() => void onConfirm()} disabled={reset.isPending}>
                {reset.isPending ? t("users:reset.resetting") : t("users:reset.confirm")}
              </Button>
            </>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
