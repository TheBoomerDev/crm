import { zodResolver } from "@hookform/resolvers/zod"
import { RefreshCwIcon } from "lucide-react"
import * as React from "react"
import { useForm } from "react-hook-form"
import { useTranslation } from "react-i18next"
import { z } from "zod"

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
import { apiErrorMessage } from "@/features/users/api-error"
import { CopyButton } from "@/features/users/copy-button"
import type { CreateUserInput } from "@/features/users/api"
import { USER_ROLES, type AdminUser, type UserRole } from "@/features/users/types"
import { useCreateUser, useUpdateUser } from "@/features/users/use-users"
import { useToast } from "@/hooks/use-toast"

/** Mismo formato que valida el backend antes de normalizar: una `@` y punto. */
const EMAIL_PATTERN = /^[^\s@]+@[^\s@]+\.[^\s@]{2,}$/

/** Mínimo del servidor (`auth/password.rs`): 12 caracteres. */
const MIN_PASSWORD_CHARS = 12

const ALPHABET = "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789!@#$%&*"

/**
 * Contraseña inicial sugerida. El servidor también sabe generarlas, pero
 * ofrecerla aquí deja al admin elegir entre escribirla él o dejar que el alta
 * devuelva una temporal de un solo uso.
 */
function generatePassword(length = 20) {
  const bytes = new Uint32Array(length)
  crypto.getRandomValues(bytes)
  return Array.from(bytes, (value) => ALPHABET[value % ALPHABET.length]).join("")
}

/**
 * El email solo es obligatorio al crear: en edición es la identidad y llega
 * deshabilitado, así que no se valida. El backend responde `400` si falta, pero
 * el formulario no debe gastar el viaje.
 */
function buildSchema(isEdit: boolean) {
  return z
    .object({
      name: z
        .string()
        .trim()
        .min(1, "users:form.errors.nameRequired")
        .max(120, "users:form.errors.nameTooLong"),
      email: z.string().trim().max(254, "users:form.errors.emailTooLong"),
      role: z.enum(["admin", "member"]),
      kind: z.enum(["human", "agent"]),
      password: z.string(),
    })
    .superRefine((values, ctx) => {
      if (!isEdit && !values.email) {
        ctx.addIssue({
          code: "custom",
          path: ["email"],
          message: "users:form.errors.emailRequired",
        })
      } else if (values.email && !EMAIL_PATTERN.test(values.email)) {
        ctx.addIssue({
          code: "custom",
          path: ["email"],
          message: "users:form.errors.emailInvalid",
        })
      }
      if (values.kind === "human" && values.password && values.password.length < MIN_PASSWORD_CHARS) {
        ctx.addIssue({
          code: "custom",
          path: ["password"],
          message: "users:form.errors.passwordTooShort",
        })
      }
    })
}

type FormValues = z.infer<ReturnType<typeof buildSchema>>

type UserFormDialogProps = {
  open: boolean
  onOpenChange: (open: boolean) => void
  /** Con un usuario, el diálogo edita (`PATCH`) en vez de crear. */
  user?: AdminUser
  onSaved?: (user: AdminUser) => void
}

/**
 * Alta y edición de usuario (API.md §Usuarios).
 *
 * Alta: nombre, email, rol y contraseña inicial opcional. Si se deja vacía, el
 * servidor genera una temporal y la devuelve **una sola vez**; el diálogo se
 * queda abierto para mostrarla con botón de copiar, porque cerrar sin leerla
 * obligaría a otro reset.
 *
 * Edición: el email es la identidad de la cuenta y no se edita; se envían solo
 * los campos que cambiaron para no tocar `updated_by` por un submit vacío.
 */
export function UserFormDialog({ open, onOpenChange, user, onSaved }: UserFormDialogProps) {
  const { t } = useTranslation()
  const { toast } = useToast()
  const create = useCreateUser()
  const update = useUpdateUser()
  const isEdit = Boolean(user)
  const { reset: resetCreate } = create
  const { reset: resetUpdate } = update
  const schema = React.useMemo(() => buildSchema(isEdit), [isEdit])

  const [createdWithTemporary, setCreatedWithTemporary] = React.useState<string | null>(null)

  const {
    register,
    handleSubmit,
    reset,
    setValue,
    watch,
    formState: { errors, isSubmitting },
  } = useForm<FormValues>({
    resolver: zodResolver(schema),
    defaultValues: {
      name: user?.name ?? "",
      email: user?.email ?? "",
      role: user?.role ?? "member",
      kind: user?.kind ?? "human",
      password: "",
    },
  })

  // Cada apertura empieza limpia: sin valores ni la temporal de la vez anterior.
  React.useEffect(() => {
    if (!open) return
    reset({
      name: user?.name ?? "",
      email: user?.email ?? "",
      role: user?.role ?? "member",
      kind: user?.kind ?? "human",
      password: "",
    })
    setCreatedWithTemporary(null)
    resetCreate()
    resetUpdate()
  }, [open, user, reset, resetCreate, resetUpdate])

  const passwordValue = watch("password")
  const accountKind = watch("kind")

  const mutation = isEdit ? update : create
  const failure = mutation.isError
    ? apiErrorMessage(mutation.error, {
        fallback: isEdit ? t("users:form.errors.updateFailed") : t("users:form.errors.generic"),
        forbidden: t("users:error.forbidden"),
      })
    : null

  const onSubmit = handleSubmit(async (values) => {
    const name = values.name.trim()
    const role = values.role as UserRole

    if (user) {
      const patch: { name?: string; role?: UserRole } = {}
      if (name !== user.name) patch.name = name
      if (role !== user.role) patch.role = role

      if (Object.keys(patch).length === 0) {
        onOpenChange(false)
        return
      }

      try {
        const updated = await update.mutateAsync({ id: user.id, patch })
        toast({ title: t("users:toast.updated", { name: updated.name }) })
        onOpenChange(false)
        onSaved?.(updated)
      } catch {
        // La mutación guarda el error; el diálogo lo pinta bajo los campos.
      }
      return
    }

    const input: CreateUserInput = {
      email: values.email.trim().toLowerCase(),
      name,
      role: values.kind === "agent" ? "member" : role,
      kind: values.kind,
    }
    if (values.kind === "human" && values.password) input.password = values.password

    try {
      const result = await create.mutateAsync(input)
      if (result.temporary_password) {
        // Única entrega: no se cierra hasta que el admin la haya copiado.
        setCreatedWithTemporary(result.temporary_password)
        onSaved?.(result.user)
        return
      }
      toast({ title: t("users:toast.created", { name: result.user.name }) })
      onOpenChange(false)
      onSaved?.(result.user)
    } catch {
      // La mutación guarda el error; el diálogo lo pinta bajo los campos.
    }
  })

  const fieldError = (key: keyof FormValues) => {
    const message = errors[key]?.message
    return typeof message === "string" ? t(message) : undefined
  }

  const nameError = fieldError("name")
  const emailError = fieldError("email")
  const passwordError = fieldError("password")

  if (createdWithTemporary) {
    return (
      <Dialog open={open} onOpenChange={onOpenChange}>
        <DialogContent closeLabel={t("actions.close")} className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>{t("users:form.createdTitle")}</DialogTitle>
            <DialogDescription>{t("users:form.createdDescription")}</DialogDescription>
          </DialogHeader>

          <div className="space-y-3">
            <p className="text-sm">{t("users:temporary.warning")}</p>
            <code className="block overflow-x-auto rounded-md border bg-muted px-3 py-2 font-mono text-sm">
              {createdWithTemporary}
            </code>
            <CopyButton
              value={createdWithTemporary}
              label={t("users:temporary.copy")}
              copiedLabel={t("users:temporary.copied")}
              failedLabel={t("users:temporary.copyFailed")}
            />
          </div>

          <DialogFooter>
            <Button type="button" onClick={() => onOpenChange(false)}>
              {t("users:temporary.done")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    )
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={t("actions.close")} className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>
            {isEdit ? t("users:form.editTitle") : t("users:form.title")}
          </DialogTitle>
          <DialogDescription>
            {isEdit ? t("users:form.editDescription") : t("users:form.description")}
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={onSubmit} noValidate className="space-y-4">
          <div className="space-y-1.5">
            <Label htmlFor="user-name">{t("users:form.nameLabel")}</Label>
            <Input
              id="user-name"
              autoComplete="name"
              aria-invalid={nameError ? true : undefined}
              aria-describedby={nameError ? "user-name-error" : undefined}
              {...register("name")}
            />
            {nameError ? (
              <p id="user-name-error" className="text-sm text-destructive">
                {nameError}
              </p>
            ) : null}
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="user-email">{t("users:form.emailLabel")}</Label>
            <Input
              id="user-email"
              type="email"
              inputMode="email"
              autoComplete="email"
              readOnly={isEdit}
              disabled={isEdit}
              aria-invalid={emailError ? true : undefined}
              aria-describedby={isEdit ? "user-email-hint" : emailError ? "user-email-error" : undefined}
              {...register("email")}
            />
            {isEdit ? (
              <p id="user-email-hint" className="text-xs text-muted-foreground">
                {t("users:form.emailLocked")}
              </p>
            ) : null}
            {emailError ? (
              <p id="user-email-error" className="text-sm text-destructive">
                {emailError}
              </p>
            ) : null}
          </div>

          {!isEdit ? (
            <div className="space-y-1.5">
              <Label htmlFor="user-kind">{t("users:form.kindLabel")}</Label>
              <select
                id="user-kind"
                className="h-9 w-full rounded-md border border-input bg-transparent px-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"
                {...register("kind")}
              >
                <option value="human">{t("users:kind.human")}</option>
                <option value="agent">{t("users:kind.agent")}</option>
              </select>
              <p className="text-xs text-muted-foreground">{t(`users:form.kindHint.${accountKind}`)}</p>
            </div>
          ) : null}

          {accountKind === "human" ? (
            <div className="space-y-1.5">
              <Label htmlFor="user-role">{t("users:form.roleLabel")}</Label>
              <select
                id="user-role"
                className="h-9 w-full rounded-md border border-input bg-transparent px-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"
                {...register("role")}
              >
                {USER_ROLES.map((role) => (
                  <option key={role} value={role}>{t(`users:role.${role}`)}</option>
                ))}
              </select>
              <p className="text-xs text-muted-foreground">{t("users:form.roleHint")}</p>
            </div>
          ) : null}

          {isEdit || accountKind === "agent" ? null : (
            <div className="space-y-1.5">
              <Label htmlFor="user-password">
                {t("users:form.passwordLabel")}
                <span className="text-xs font-normal text-muted-foreground">
                  {t("users:form.optional")}
                </span>
              </Label>
              <div className="flex gap-2">
                <Input
                  id="user-password"
                  type="text"
                  autoComplete="new-password"
                  className="font-mono"
                  aria-invalid={passwordError ? true : undefined}
                  aria-describedby={passwordError ? "user-password-error" : "user-password-hint"}
                  {...register("password")}
                />
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  onClick={() => setValue("password", generatePassword(), { shouldValidate: true })}
                >
                  <RefreshCwIcon className="size-4" aria-hidden="true" />
                  {t("users:form.generate")}
                </Button>
              </div>
              {passwordError ? (
                <p id="user-password-error" className="text-sm text-destructive">
                  {passwordError}
                </p>
              ) : (
                <p id="user-password-hint" className="text-xs text-muted-foreground">
                  {passwordValue
                    ? t("users:form.passwordHint")
                    : t("users:form.passwordEmptyHint")}
                </p>
              )}
            </div>
          )}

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
            <Button type="submit" disabled={isSubmitting || mutation.isPending} loading={mutation.isPending}>
              {mutation.isPending
                ? isEdit
                  ? t("users:form.saving")
                  : t("users:form.submitting")
                : isEdit
                  ? t("users:form.saveChanges")
                  : t("users:form.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
