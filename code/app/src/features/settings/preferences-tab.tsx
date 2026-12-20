import { useTranslation } from "react-i18next"

import { Button } from "@/components/ui/button"
import { Separator } from "@/components/ui/separator"
import { useUpdateProfile } from "@/features/auth/use-auth"
import { useToast } from "@/hooks/use-toast"
import { rememberLanguage, SUPPORTED_LANGUAGES, type Language } from "@/lib/i18n"
import { useTheme, type ThemePreference } from "@/lib/theme"

const THEMES: ThemePreference[] = ["system", "light", "dark"]

/**
 * Pestaña «Preferencias» de `/settings`: idioma y tema.
 *
 * Se aplican al instante y se persisten en el usuario con
 * `PATCH /api/auth/me`, de modo que la elección viaja a otro navegador en el
 * siguiente inicio de sesión. Si el guardado falla, la preferencia local se
 * queda (sigue siendo válida para este navegador) y se avisa.
 */
export function PreferencesTab() {
  const { t, i18n } = useTranslation()
  const { theme, setTheme } = useTheme()
  const { toast } = useToast()
  const updateProfile = useUpdateProfile()

  const current: Language = i18n.resolvedLanguage?.startsWith("es") ? "es" : "en"

  const save = (patch: { locale?: Language; theme?: ThemePreference }) => {
    updateProfile.mutate(patch, {
      onSuccess: () => toast({ title: t("settings:preferences.saved") }),
      onError: () => toast({ title: t("auth:errors.profileSave"), variant: "destructive" }),
    })
  }

  const changeLanguage = async (language: Language) => {
    if (language === current) return
    await i18n.changeLanguage(language)
    rememberLanguage(language)
    save({ locale: language })
  }

  const changeTheme = (next: ThemePreference) => {
    if (next === theme) return
    setTheme(next)
    save({ theme: next })
  }

  return (
    <section className="space-y-6 rounded-lg border bg-card p-4 md:p-6">
      <div className="space-y-1">
        <h2 className="text-sm font-medium">{t("settings:preferences.title")}</h2>
        <p className="max-w-xl text-sm text-muted-foreground">
          {t("settings:preferences.description")}
        </p>
      </div>

      <fieldset className="space-y-2">
        <legend className="text-sm font-medium">{t("settings:preferences.language")}</legend>
        <div className="flex flex-wrap gap-2">
          {SUPPORTED_LANGUAGES.map((language) => (
            <Button
              key={language}
              size="sm"
              variant={current === language ? "default" : "outline"}
              aria-pressed={current === language}
              onClick={() => void changeLanguage(language)}
            >
              {t(`language.${language}`)}
            </Button>
          ))}
        </div>
      </fieldset>

      <Separator />

      <fieldset className="space-y-2">
        <legend className="text-sm font-medium">{t("settings:preferences.theme")}</legend>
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
        <p className="text-xs text-muted-foreground">{t("settings:preferences.hint")}</p>
      </fieldset>
    </section>
  )
}
