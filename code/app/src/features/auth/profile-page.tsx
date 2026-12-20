import { zodResolver } from "@hookform/resolvers/zod"
import * as React from "react"
import { useForm } from "react-hook-form"
import { useTranslation } from "react-i18next"
import { useNavigate } from "react-router-dom"
import { z } from "zod"

import { PageHeader } from "@/components/page-header"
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
 * `/settings/profile` (docs/UI_UX §3): name, language, theme and password.
 *
 * Language and theme apply on click and are persisted with `PATCH /api/auth/me`
 * in the same breath, so the choice follows the user to another device on the
 * next login (UI_UX §8 and §9). A failed patch leaves the local choice in place
 * — it is still a valid browser preference — and reports it.
 */
export default function ProfilePage() {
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

  // The server copy wins on load; the field keeps what the user is typing
  // because `reset` only runs when the name itself changes.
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
      // `change-password` bumps `token_version` and issues a fresh cookie pair;
      // logging out revokes that new session so the next screen really is a
      // login instead of a session that only looks valid.
      await signOut.mutateAsync()
      toast({ title: t("auth:profile.saved") })
      navigate("/login?changed=1", { replace: true })
    } catch {
      // Rendered below the fields through `passwordFailure`.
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
    <div className="space-y-6">
      <PageHeader
        title={t("auth:profile.title")}
        description={t("auth:profile.description")}
      />

      <section className="space-y-5 rounded-lg border bg-card p-4 md:p-6">
        <form onSubmit={onSubmitName} noValidate className="grid max-w-md gap-4">
          <div className="space-y-1.5">
            <Label htmlFor="profile-name">{t("auth:profile.name")}</Label>
            <Input
              id="profile-name"
              autoComplete="name"
              aria-invalid={nameError ? true : undefined}
              aria-describedby={nameError ? "profile-name-error" : undefined}
              {...registerName("name")}
            />
            {nameError ? (
              <p id="profile-name-error" className="text-xs text-destructive">
                {t(nameError)}
              </p>
            ) : null}
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="profile-email">{t("auth:profile.email")}</Label>
            <Input id="profile-email" type="email" value={user.email} readOnly disabled />
            <p className="text-xs text-muted-foreground">{t("auth:profile.emailHint")}</p>
          </div>

          <div>
            <Button type="submit" size="sm" disabled={savingName}>
              {t("auth:profile.save")}
            </Button>
          </div>
        </form>
      </section>

      <section className="space-y-5 rounded-lg border bg-card p-4 md:p-6">
        <SectionHeading
          title={t("settings:appearance.title")}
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

      <section className="space-y-5 rounded-lg border bg-card p-4 md:p-6">
        <SectionHeading
          title={t("auth:profile.security")}
          description={t("auth:profile.securityDescription")}
        />

        <form onSubmit={onSubmitPassword} noValidate className="grid max-w-md gap-4">
          {passwordFailure ? (
            <p
              role="alert"
              className="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-destructive"
            >
              {passwordFailure}
            </p>
          ) : null}

          <div className="space-y-1.5">
            <Label htmlFor="profile-current-password">
              {t("auth:profile.currentPassword")}
            </Label>
            <Input
              id="profile-current-password"
              type="password"
              autoComplete="current-password"
              aria-invalid={currentError ? true : undefined}
              aria-describedby={currentError ? "profile-current-password-error" : undefined}
              {...registerPassword("current")}
            />
            {currentError ? (
              <p id="profile-current-password-error" className="text-xs text-destructive">
                {t(currentError)}
              </p>
            ) : null}
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="profile-new-password">{t("auth:profile.newPassword")}</Label>
            <Input
              id="profile-new-password"
              type="password"
              autoComplete="new-password"
              aria-invalid={nextError ? true : undefined}
              aria-describedby={nextError ? "profile-new-password-error" : undefined}
              {...registerPassword("next")}
            />
            {nextError ? (
              <p id="profile-new-password-error" className="text-xs text-destructive">
                {t(nextError)}
              </p>
            ) : null}
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="profile-confirm-password">
              {t("auth:profile.confirmPassword")}
            </Label>
            <Input
              id="profile-confirm-password"
              type="password"
              autoComplete="new-password"
              aria-invalid={confirmError ? true : undefined}
              aria-describedby={confirmError ? "profile-confirm-password-error" : undefined}
              {...registerPassword("confirm")}
            />
            {confirmError ? (
              <p id="profile-confirm-password-error" className="text-xs text-destructive">
                {t(confirmError)}
              </p>
            ) : null}
          </div>

          <div>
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
