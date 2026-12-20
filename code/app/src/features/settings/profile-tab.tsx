import { zodResolver } from "@hookform/resolvers/zod"
import * as React from "react"
import { useForm } from "react-hook-form"
import { useTranslation } from "react-i18next"
import { useNavigate } from "react-router-dom"
import { z } from "zod"

import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { Separator } from "@/components/ui/separator"
import { useSession } from "@/features/auth/session"
import { useChangePassword, useLogout, useUpdateProfile } from "@/features/auth/use-auth"
import { useToast } from "@/hooks/use-toast"
import { ApiError } from "@/lib/api"
import { rememberLanguage, SUPPORTED_LANGUAGES, type Language } from "@/lib/i18n"
import { useTheme, type ThemePreference } from "@/lib/theme"

const THEMES: ThemePreference[] = ["system", "light", "dark"]

const nameSchema = z.object({
  name: z.string().trim().min(1, "auth:profile.nameRequired"),
})

const passwordSchema = z
  .object({
    current: z.string().min(1, "auth:validation.currentPasswordRequired"),
    next: z.string().min(12, "auth:validation.newPasswordTooShort"),
    confirm: z.string().min(1, "auth:validation.confirmRequired"),
  })
  .refine((values) => values.next === values.confirm, {
    path: ["confirm"],
    message: "auth:validation.confirmMismatch",
  })

type NameValues = z.infer<typeof nameSchema>
type PasswordValues = z.infer<typeof passwordSchema>

function SectionHeading({ title, description }: { title: string; description: string }) {
  return (
    <div className="space-y-1">
      <h2 className="text-sm font-medium">{title}</h2>
      <p className="max-w-xl text-sm text-muted-foreground">{description}</p>
    </div>
  )
}

/**
 * Pestaña «Perfil» de `/settings`: la cuenta **del usuario actual**, no la
 * empresa y sin saltar a otra pantalla.
 *
 * Nombre, email (identidad, solo lectura), rol, idioma, tema y cambio de
 * contraseña. Idioma y tema se aplican al instante y se persisten con
 * `PATCH /api/auth/me` en el mismo gesto, así que la elección viaja al
 * siguiente inicio de sesión en otro dispositivo.
 */
export function ProfileTab() {
  const { t, i18n } = useTranslation()
  const { user } = useSession()
  const { theme, setTheme } = useTheme()
  const { toast } = useToast()
  const navigate = useNavigate()

  const updateProfile = useUpdateProfile()
  const changePassword = useChangePassword()
  const signOut = useLogout()

  const {
    reset: resetName,
    register: registerName,
    handleSubmit: handleNameSubmit,
    formState: { errors: nameErrors, isSubmitting: savingName },
  } = useForm<NameValues>({
    resolver: zodResolver(nameSchema),
    defaultValues: { name: user?.name ?? "" },
  })

  const {
    reset: resetPassword,
    register: registerPassword,
    handleSubmit: handlePasswordSubmit,
    formState: { errors: passwordErrors, isSubmitting: changingPassword },
  } = useForm<PasswordValues>({
    resolver: zodResolver(passwordSchema),
    defaultValues: { current: "", next: "", confirm: "" },
  })

  const userName = user?.name ?? ""

  // La copia del servidor manda al cargar; el campo conserva lo que se escribe
  // porque `reset` solo se dispara cuando cambia el nombre.
  React.useEffect(() => {
    resetName({ name: userName })
  }, [resetName, userName])

  const currentLanguage: Language = i18n.resolvedLanguage?.startsWith("es") ? "es" : "en"

  const savePreferences = (patch: { locale?: Language; theme?: ThemePreference }) => {
    updateProfile.mutate(patch, {
      onSuccess: () => toast({ title: t("auth:profile.preferencesSaved") }),
      onError: () => toast({ title: t("auth:errors.profileSave"), variant: "destructive" }),
    })
  }

  const changeLanguage = async (language: Language) => {
    if (language === currentLanguage) return
    await i18n.changeLanguage(language)
    rememberLanguage(language)
    savePreferences({ locale: language })
  }

  const changeTheme = (next: ThemePreference) => {
    if (next === theme) return
    setTheme(next)
    savePreferences({ theme: next })
  }

  const onSubmitName = handleNameSubmit(async (values) => {
    try {
      await updateProfile.mutateAsync({ name: values.name.trim() })
      toast({ title: t("auth:profile.saved") })
    } catch {
      toast({ title: t("auth:errors.profileSave"), variant: "destructive" })
    }
  })

  const onSubmitPassword = handlePasswordSubmit(async (values) => {
    try {
      await changePassword.mutateAsync({
        current_password: values.current,
        new_password: values.next,
      })
      resetPassword()
      // `change-password` sube `token_version` y emite cookies nuevas: cerrar
      // sesión revoca esa sesión nueva para que la siguiente pantalla sea el
      // login de verdad y no una sesión que solo parece válida.
      await signOut.mutateAsync()
      toast({ title: t("auth:profile.saved") })
      navigate("/login?changed=1", { replace: true })
    } catch {
      // Se pinta bajo los campos con `passwordFailure`.
    }
  })

  const passwordFailure = React.useMemo(() => {
    if (!changePassword.isError) return null
    if (changePassword.error instanceof ApiError) {
      if (changePassword.error.status === 429) return t("auth:errors.rateLimited")
      if (changePassword.error.status === 400) return t("auth:errors.currentPasswordWrong")
    }
    return t("auth:errors.passwordChange")
  }, [changePassword.isError, changePassword.error, t])

  if (!user) return null

  const nameError = nameErrors.name?.message
  const currentError = passwordErrors.current?.message
  const nextError = passwordErrors.next?.message
  const confirmError = passwordErrors.confirm?.message

  return (
    <div className="grid grid-cols-1 items-start gap-4 lg:grid-cols-2 xl:grid-cols-3">
      <section className="space-y-5 rounded-lg border bg-card p-4 xl:col-span-2 lg:p-6">
        <SectionHeading
          title={t("settings:profile.title")}
          description={t("settings:profile.description")}
        />

        <div className="flex flex-wrap items-center gap-2 text-sm">
          <span className="text-muted-foreground">{t("settings:profile.role")}</span>
          <Badge variant={user.role === "admin" ? "default" : "secondary"}>
            {t(`users:role.${user.role}`)}
          </Badge>
        </div>

        <form onSubmit={onSubmitName} noValidate className="grid gap-4 xl:grid-cols-2">
          <div className="space-y-1.5">
            <Label htmlFor="settings-profile-name">{t("auth:profile.name")}</Label>
            <Input
              id="settings-profile-name"
              autoComplete="name"
              aria-invalid={nameError ? true : undefined}
              aria-describedby={nameError ? "settings-profile-name-error" : undefined}
              {...registerName("name")}
            />
            {nameError ? (
              <p id="settings-profile-name-error" className="text-xs text-destructive">
                {t(nameError)}
              </p>
            ) : null}
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="settings-profile-email">{t("auth:profile.email")}</Label>
            <Input
              id="settings-profile-email"
              type="email"
              value={user.email}
              readOnly
              disabled
            />
            <p className="text-xs text-muted-foreground">{t("auth:profile.emailHint")}</p>
          </div>

          <div className="xl:col-span-2">
            <Button type="submit" size="sm" disabled={savingName}>
              {t("auth:profile.save")}
            </Button>
          </div>
        </form>
      </section>

      <section className="space-y-5 rounded-lg border bg-card p-4 md:p-6">
        <SectionHeading
          title={t("settings:preferences.title")}
          description={t("auth:profile.preferencesDescription")}
        />

        <fieldset className="space-y-2">
          <legend className="text-sm font-medium">{t("auth:profile.language")}</legend>
          <div className="flex flex-wrap gap-2">
            {SUPPORTED_LANGUAGES.map((language) => (
              <Button
                key={language}
                size="sm"
                variant={currentLanguage === language ? "default" : "outline"}
                aria-pressed={currentLanguage === language}
                onClick={() => void changeLanguage(language)}
              >
                {t(`language.${language}`)}
              </Button>
            ))}
          </div>
        </fieldset>

        <Separator />

        <fieldset className="space-y-2">
          <legend className="text-sm font-medium">{t("auth:profile.theme")}</legend>
          <div className="flex flex-wrap gap-2">
            {THEMES.map((option) => (
              <Button
                key={option}
                size="sm"
                variant={theme === option ? "default" : "outline"}
                aria-pressed={theme === option}
                onClick={() => changeTheme(option)}
              >
                {t(`theme.${option}`)}
              </Button>
            ))}
          </div>
        </fieldset>
      </section>

      <section className="space-y-5 rounded-lg border bg-card p-4 lg:col-span-2 lg:p-6 xl:col-span-3">
        <SectionHeading
          title={t("auth:profile.security")}
          description={t("auth:profile.securityDescription")}
        />

        <form onSubmit={onSubmitPassword} noValidate className="grid gap-4 lg:grid-cols-3">
          {passwordFailure ? (
            <p
              role="alert"
              className="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-destructive lg:col-span-3"
            >
              {passwordFailure}
            </p>
          ) : null}

          <div className="space-y-1.5">
            <Label htmlFor="settings-profile-current-password">
              {t("auth:profile.currentPassword")}
            </Label>
            <Input
              id="settings-profile-current-password"
              type="password"
              autoComplete="current-password"
              aria-invalid={currentError ? true : undefined}
              aria-describedby={currentError ? "settings-profile-current-password-error" : undefined}
              {...registerPassword("current")}
            />
            {currentError ? (
              <p id="settings-profile-current-password-error" className="text-xs text-destructive">
                {t(currentError)}
              </p>
            ) : null}
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="settings-profile-new-password">
              {t("auth:profile.newPassword")}
            </Label>
            <Input
              id="settings-profile-new-password"
              type="password"
              autoComplete="new-password"
              aria-invalid={nextError ? true : undefined}
              aria-describedby={nextError ? "settings-profile-new-password-error" : undefined}
              {...registerPassword("next")}
            />
            {nextError ? (
              <p id="settings-profile-new-password-error" className="text-xs text-destructive">
                {t(nextError)}
              </p>
            ) : null}
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="settings-profile-confirm-password">
              {t("auth:profile.confirmPassword")}
            </Label>
            <Input
              id="settings-profile-confirm-password"
              type="password"
              autoComplete="new-password"
              aria-invalid={confirmError ? true : undefined}
              aria-describedby={confirmError ? "settings-profile-confirm-password-error" : undefined}
              {...registerPassword("confirm")}
            />
            {confirmError ? (
              <p id="settings-profile-confirm-password-error" className="text-xs text-destructive">
                {t(confirmError)}
              </p>
            ) : null}
          </div>

          <div className="lg:col-span-3">
            <Button
              type="submit"
              size="sm"
              variant="outline"
              disabled={changingPassword || signOut.isPending}
            >
              {changingPassword
                ? t("auth:profile.changingPassword")
                : t("auth:profile.changePassword")}
            </Button>
          </div>
        </form>
      </section>
    </div>
  )
}
