import { useTranslation } from "react-i18next"
import { Link } from "react-router-dom"

import { LanguageSwitcher } from "@/components/language-switcher"
import { ThemeToggle } from "@/components/theme-toggle"
import { Button } from "@/components/ui/button"

export default function NotFoundPage() {
  const { t } = useTranslation()

  return (
    <div className="flex min-h-[60vh] flex-col items-center justify-center gap-4 text-center">
      <p className="text-sm font-medium tracking-widest text-muted-foreground">
        {t("notFound.code")}
      </p>
      <div className="space-y-1">
        <h1 className="text-xl font-semibold tracking-tight">
          {t("notFound.title")}
        </h1>
        <p className="max-w-md text-sm text-muted-foreground">
          {t("notFound.description")}
        </p>
      </div>
      <div className="flex items-center gap-2">
        <Button asChild size="sm">
          <Link to="/">{t("notFound.action")}</Link>
        </Button>
        <div className="flex items-center gap-1">
          <LanguageSwitcher />
          <ThemeToggle />
        </div>
      </div>
    </div>
  )
}
