import { zodResolver } from "@hookform/resolvers/zod"
import * as React from "react"
import { useForm } from "react-hook-form"
import { useTranslation } from "react-i18next"
import { Link, useNavigate, useSearchParams } from "react-router-dom"
import { z } from "zod"

import { LanguageSwitcher } from "@/components/language-switcher"
import { ThemeToggle } from "@/components/theme-toggle"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { safeNextTarget } from "@/features/auth/require-session"
import { useLogin } from "@/features/auth/use-auth"
import { ApiError } from "@/lib/api"
import { SignIn } from "@clerk/clerk-react"
import { managedAuthEnabled } from "@/features/auth/managed-clerk"

/**
 * Validation messages are i18n keys, translated where they are rendered — the
 * same convention as `CompanyFormDialog`, so a message never freezes in the
 * language that happened to be active when the schema was built.
 */
const EMAIL_PATTERN = /^[^\s@]+@[^\s@]+\.[^\s@]+$/

const loginSchema = z.object({
  email: z
    .string()
    .trim()
    .min(1, "auth:validation.emailRequired")
    .regex(EMAIL_PATTERN, "auth:validation.emailInvalid"),
  password: z.string().min(1, "auth:validation.passwordRequired"),
})

type LoginValues = z.infer<typeof loginSchema>

/**
 * Login (docs/UI_UX §3: `/login`, no shell).
 *
 * The submitted credentials travel in the body and the API answers with
 * `httpOnly` cookies; nothing is written to `localStorage`. Every failure is
 * rendered with the same copy — the API also refuses to tell an unknown email
 * from a wrong password, and the UI must not reintroduce that oracle.
 */
export default function LoginPage() {
  if (managedAuthEnabled) {
    return <div className="grid min-h-dvh place-items-center bg-muted/30 p-4"><SignIn routing="path" path="/login" signUpUrl="/sign-up" fallbackRedirectUrl="/" /></div>
  }
  const { t } = useTranslation()
  const [searchParams] = useSearchParams()
  const navigate = useNavigate()
  const signIn = useLogin()

  const next = safeNextTarget(searchParams.get("next"))
  const passwordChanged = searchParams.get("changed") === "1"

  const {
    register,
    handleSubmit,
    formState: { errors, isSubmitting },
  } = useForm<LoginValues>({
    resolver: zodResolver(loginSchema),
    defaultValues: { email: "", password: "" },
  })

  const failure = React.useMemo(() => {
    if (!signIn.isError) return null
    if (signIn.error instanceof ApiError) {
      if (signIn.error.status === 429) return t("auth:errors.rateLimited")
      if (signIn.error.status === 401 || signIn.error.status === 400) {
        return t("auth:errors.invalidCredentials")
      }
    }
    return t("auth:errors.generic")
  }, [signIn.isError, signIn.error, t])

  const onSubmit = handleSubmit(async (values) => {
    signIn.reset()
    try {
      await signIn.mutateAsync({ email: values.email.trim(), password: values.password })
      navigate(next, { replace: true })
    } catch {
      // The mutation holds the error; it is rendered above the form.
    }
  })

  const emailError = errors.email?.message
  const passwordError = errors.password?.message

  return (
    <div className="relative grid min-h-dvh place-items-center bg-muted/30 px-4 py-10">
      <div className="absolute top-4 right-4 flex items-center gap-1">
        <LanguageSwitcher />
        <ThemeToggle />
      </div>

      <div className="w-full max-w-sm space-y-6">
        <div className="space-y-1 text-center">
          <p className="text-xs font-medium tracking-wide text-muted-foreground uppercase">
            {t("app.name")}
          </p>
          <h1 className="text-2xl font-semibold tracking-tight">{t("auth:login.title")}</h1>
          <p className="text-sm text-muted-foreground">{t("auth:login.description")}</p>
        </div>

        {passwordChanged ? (
          <p
            role="status"
            className="rounded-md border bg-background px-3 py-2 text-sm text-muted-foreground"
          >
            {t("auth:login.passwordChanged")}
          </p>
        ) : null}

        <form
          onSubmit={onSubmit}
          noValidate
          className="space-y-4 rounded-lg border bg-card p-6 shadow-sm"
        >
          {failure ? (
            <p
              role="alert"
              className="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-destructive"
            >
              {failure}
            </p>
          ) : null}

          <div className="space-y-1.5">
            <Label htmlFor="login-email">{t("auth:login.email")}</Label>
            <Input
              id="login-email"
              type="email"
              autoComplete="email"
              autoFocus
              aria-invalid={emailError ? true : undefined}
              aria-describedby={emailError ? "login-email-error" : undefined}
              {...register("email")}
            />
            {emailError ? (
              <p id="login-email-error" className="text-xs text-destructive">
                {t(emailError)}
              </p>
            ) : null}
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="login-password">{t("auth:login.password")}</Label>
            <Input
              id="login-password"
              type="password"
              autoComplete="current-password"
              aria-invalid={passwordError ? true : undefined}
              aria-describedby={passwordError ? "login-password-error" : undefined}
              {...register("password")}
            />
            {passwordError ? (
              <p id="login-password-error" className="text-xs text-destructive">
                {t(passwordError)}
              </p>
            ) : null}
          </div>

          <Button type="submit" className="w-full" disabled={isSubmitting}>
            {isSubmitting ? t("auth:login.submitting") : t("auth:login.submit")}
          </Button>
          <p className="text-center text-sm text-muted-foreground">
            {t("auth:login.noAccount")} {" "}
            <Link className="font-medium text-foreground underline-offset-4 hover:underline" to="/sign-up">
              {t("auth:login.createAccount")}
            </Link>
          </p>
        </form>
      </div>
    </div>
  )
}
