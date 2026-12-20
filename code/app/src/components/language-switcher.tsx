import { GlobeIcon } from "lucide-react"
import { useTranslation } from "react-i18next"

import { Button } from "@/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { useToast } from "@/hooks/use-toast"
import {
  rememberLanguage,
  SUPPORTED_LANGUAGES,
  type Language,
} from "@/lib/i18n"

export function LanguageSwitcher() {
  const { t, i18n } = useTranslation()
  const { toast } = useToast()

  const current: Language = i18n.resolvedLanguage?.startsWith("es") ? "es" : "en"

  const change = async (language: string) => {
    const next: Language = language === "es" ? "es" : "en"
    await i18n.changeLanguage(next)
    rememberLanguage(next)
    toast({ title: i18n.t("language.changed") })
  }

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          className="gap-1.5 px-2 font-normal"
          aria-label={t("language.label")}
          title={t("language.label")}
        >
          <GlobeIcon className="size-4" aria-hidden="true" />
          <span className="text-xs font-medium uppercase tracking-wide">
            {current}
          </span>
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-40">
        <DropdownMenuLabel>{t("language.label")}</DropdownMenuLabel>
        <DropdownMenuRadioGroup value={current} onValueChange={change}>
          {SUPPORTED_LANGUAGES.map((language) => (
            <DropdownMenuRadioItem key={language} value={language}>
              {t(`language.${language}`)}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}
