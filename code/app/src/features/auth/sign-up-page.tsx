import { zodResolver } from "@hookform/resolvers/zod"
import { useForm } from "react-hook-form"
import { useTranslation } from "react-i18next"
import { useNavigate } from "react-router-dom"
import { z } from "zod"

import { LanguageSwitcher } from "@/components/language-switcher"
import { ThemeToggle } from "@/components/theme-toggle"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { managedAuthEnabled } from "@/features/auth/managed-clerk"
import { useRegister } from "@/features/auth/use-auth"
import { ApiError } from "@/lib/api"
import { SignUp } from "@clerk/clerk-react"

const registerSchema = z.object({
  name: z.string().trim().min(1, "auth:validation.nameRequired"),
  email: z.string().trim().min(1, "auth:validation.emailRequired").email("auth:validation.emailInvalid"),
  password: z.string().min(12, "auth:validation.passwordTooShort"),
})
type RegisterValues = z.infer<typeof registerSchema>

export default function SignUpPage() {
  if (managedAuthEnabled) {
    return <div className="grid min-h-dvh place-items-center bg-muted/30 p-4"><SignUp routing="path" path="/sign-up" signInUrl="/login" fallbackRedirectUrl="/" /></div>
  }

  const { t } = useTranslation()
  const navigate = useNavigate()
  const registerUser = useRegister()
  const { register, handleSubmit, formState: { errors, isSubmitting } } = useForm<RegisterValues>({
    resolver: zodResolver(registerSchema),
    defaultValues: { name: "", email: "", password: "" },
  })

  const failure = registerUser.error instanceof ApiError && registerUser.error.status === 409
    ? t("auth:errors.registrationConflict")
    : registerUser.isError ? t("auth:errors.registrationGeneric") : null

  const onSubmit = handleSubmit(async (values) => {
    registerUser.reset()
    try {
      await registerUser.mutateAsync({ ...values, name: values.name.trim(), email: values.email.trim() })
      navigate("/", { replace: true })
    } catch {
      // The mutation error is rendered above the form.
    }
  })

  return (
    <div className="relative grid min-h-dvh place-items-center bg-muted/30 px-4 py-10">
      <div className="absolute top-4 right-4 flex items-center gap-1"><LanguageSwitcher /><ThemeToggle /></div>
      <div className="w-full max-w-sm space-y-6">
        <div className="space-y-1 text-center">
          <h1 className="text-2xl font-semibold tracking-tight">{t("auth:register.title")}</h1>
          <p className="text-sm text-muted-foreground">{t("auth:register.description")}</p>
        </div>
        <form onSubmit={onSubmit} noValidate className="space-y-4 rounded-lg border bg-card p-6 shadow-sm">
          {failure ? <p role="alert" className="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-destructive">{failure}</p> : null}
          <div className="space-y-1.5">
            <Label htmlFor="register-name">{t("auth:register.name")}</Label>
            <Input id="register-name" autoComplete="name" aria-invalid={errors.name ? true : undefined} {...register("name")} />
            {errors.name?.message ? <p className="text-xs text-destructive">{t(errors.name.message)}</p> : null}
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="register-email">{t("auth:register.email")}</Label>
            <Input id="register-email" type="email" autoComplete="email" aria-invalid={errors.email ? true : undefined} {...register("email")} />
            {errors.email?.message ? <p className="text-xs text-destructive">{t(errors.email.message)}</p> : null}
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="register-password">{t("auth:register.password")}</Label>
            <Input id="register-password" type="password" autoComplete="new-password" aria-invalid={errors.password ? true : undefined} {...register("password")} />
            {errors.password?.message ? <p className="text-xs text-destructive">{t(errors.password.message)}</p> : null}
          </div>
          <Button type="submit" className="w-full" disabled={isSubmitting}>{isSubmitting ? t("auth:register.submitting") : t("auth:register.submit")}</Button>
        </form>
      </div>
    </div>
  )
}
