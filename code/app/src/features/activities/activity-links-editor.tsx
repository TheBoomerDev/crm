import { PlusIcon, Trash2Icon } from "lucide-react"
import { useTranslation } from "react-i18next"

import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import type { ActivityLink } from "@/features/activities/types"

/**
 * Editor de `links` (API.md §Actividades: `LinkInput = {label, url}`).
 *
 * El `PATCH` **reemplaza la lista entera**, así que el estado vive en el
 * diálogo y aquí solo se editan las filas. Una fila sin URL no viaja (no es un
 * enlace); una URL sin esquema se marca y la validación del diálogo impide
 * enviarla, en lugar de mandar `acme.es` y esperar un `400` del servidor.
 */

export type LinksEditorProps = {
  id: string
  label: string
  hint?: string
  value: ActivityLink[]
  onChange: (links: ActivityLink[]) => void
  /** Mensaje de error ya traducido; se pinta bajo la lista. */
  error?: string | null
}

export function LinksEditor({ id, label, hint, value, onChange, error }: LinksEditorProps) {
  const { t } = useTranslation()

  const update = (index: number, patch: Partial<ActivityLink>) => {
    onChange(value.map((link, at) => (at === index ? { ...link, ...patch } : link)))
  }

  return (
    <fieldset className="space-y-2">
      <legend className="text-sm font-medium">{label}</legend>
      {hint ? <p className="text-xs text-muted-foreground">{hint}</p> : null}

      {value.length === 0 ? (
        <p className="text-xs text-muted-foreground" data-testid={`${id}-empty`}>
          {t("activities:dialog.links.empty")}
        </p>
      ) : (
        <ul className="space-y-2">
          {value.map((link, index) => (
            <li key={index} className="flex flex-wrap items-end gap-2">
              <div className="min-w-0 flex-1 space-y-1">
                <Label htmlFor={`${id}-label-${index}`} className="text-xs">
                  {t("activities:dialog.links.labelField")}
                </Label>
                <Input
                  id={`${id}-label-${index}`}
                  value={link.label}
                  placeholder={t("activities:dialog.links.labelPlaceholder")}
                  autoComplete="off"
                  onChange={(event) => update(index, { label: event.target.value })}
                />
              </div>
              <div className="min-w-0 flex-[2] space-y-1">
                <Label htmlFor={`${id}-url-${index}`} className="text-xs">
                  {t("activities:dialog.links.urlField")}
                </Label>
                <Input
                  id={`${id}-url-${index}`}
                  value={link.url}
                  placeholder={t("activities:dialog.links.urlPlaceholder")}
                  autoComplete="off"
                  inputMode="url"
                  onChange={(event) => update(index, { url: event.target.value })}
                />
              </div>
              <Button
                type="button"
                size="icon-sm"
                variant="ghost"
                aria-label={t("activities:dialog.links.remove", { label: link.label || link.url })}
                onClick={() => onChange(value.filter((_, at) => at !== index))}
              >
                <Trash2Icon className="size-4" aria-hidden="true" />
              </Button>
            </li>
          ))}
        </ul>
      )}

      {error ? (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      ) : null}

      <Button
        type="button"
        size="sm"
        variant="outline"
        onClick={() => onChange([...value, { label: "", url: "" }])}
      >
        <PlusIcon className="size-4" aria-hidden="true" />
        {t("activities:dialog.links.add")}
      </Button>
    </fieldset>
  )
}
