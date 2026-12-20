import { useTranslation } from "react-i18next"

import { useToast } from "@/hooks/use-toast"

/**
 * Placeholder feedback for call-to-action buttons whose backend endpoint is not
 * part of this phase. Keeps the shell usable without inventing behaviour.
 */
export function useNotWired() {
  const { t } = useTranslation()
  const { toast } = useToast()

  return () => {
    toast({ title: t("notice.notWired") })
  }
}
