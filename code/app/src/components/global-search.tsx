import { useQuery } from "@tanstack/react-query"
import { BuildingIcon, SearchIcon } from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"
import { useNavigate } from "react-router-dom"

import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import {
  CommandDialog,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command"
import { fetchCompanies } from "@/features/companies/api"
import type { CompanyListResponse } from "@/features/companies/types"
import { useDebouncedValue } from "@/hooks/use-debounced-value"

/**
 * Global search (UI_UX §3 y §12).
 *
 * Busca empresas contra el endpoint que ya existe (`GET /api/companies?q=`), sin
 * inventar API nueva: el servidor filtra (`q`) y limita (`limit`); la UI solo
 * debouncea y pinta. Reglas fijadas:
 *
 * - **⌘K / Ctrl+K** abre la paleta y enfoca el input; Escape la cierra (lo hace
 *   `Dialog`).
 * - **250 ms** de debounce y **2 caracteres** mínimo: una petición por tecla
 *   castiga a la API y no mejora el resultado.
 * - **Enter** abre la empresa seleccionada (`/companies/:id`); flechas arriba y
 *   abajo y el resto de la navegación por teclado las pone `cmdk`.
 * - **Error silencioso**: si la API falla, la paleta se queda sin resultados y
 *   el shell sigue vivo. Un atajo no puede tumbar la aplicación.
 *
 * El filtro local de `cmdk` sigue activo: el `value` de cada fila incluye
 * nombre, dominio y relación, así que no esconde un resultado que el servidor
 * ya devolvió.
 */

const MIN_QUERY_LENGTH = 2
const DEBOUNCE_MS = 250
const RESULT_LIMIT = 8

/** Query key propia: no comparte caché con la lista paginada ni con la ficha. */
function globalSearchKey(term: string) {
  return ["companies", "global-search", term] as const
}

export function GlobalSearch() {
  const { t } = useTranslation()
  const navigate = useNavigate()

  const [open, setOpen] = React.useState(false)
  const [query, setQuery] = React.useState("")
  const inputRef = React.useRef<HTMLInputElement>(null)

  const debounced = useDebouncedValue(query.trim(), DEBOUNCE_MS)
  const term = debounced.length >= MIN_QUERY_LENGTH ? debounced : ""

  const results = useQuery<CompanyListResponse>({
    queryKey: globalSearchKey(term),
    queryFn: ({ signal }) => fetchCompanies({ q: term, limit: RESULT_LIMIT }, signal),
    // Solo con la paleta abierta y con un término útil: abrirla y cerrarla no
    // dispara peticiones.
    enabled: open && term.length > 0,
    retry: false,
    staleTime: 15_000,
  })

  // Un error se trata como "sin resultados": ni banner, ni toast, ni excepción
  // que llegue al shell.
  const items = results.data?.items ?? []

  React.useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key.toLowerCase() === "k" && (event.metaKey || event.ctrlKey)) {
        event.preventDefault()
        setOpen((current) => !current)
      }
    }
    window.addEventListener("keydown", onKeyDown)
    return () => window.removeEventListener("keydown", onKeyDown)
  }, [])

  // `cmdk` no enfoca el input por sí mismo: al abrir (click o ⌘K) el foco va al
  // campo para poder escribir sin tocar el ratón.
  React.useEffect(() => {
    if (!open) return
    const frame = window.requestAnimationFrame(() => inputRef.current?.focus())
    return () => window.cancelAnimationFrame(frame)
  }, [open])

  const onOpenChange = (next: boolean) => {
    setOpen(next)
    if (!next) setQuery("")
  }

  const openCompany = (id: string) => {
    onOpenChange(false)
    navigate(`/companies/${id}`)
  }

  const showSearching = results.isFetching && items.length === 0

  return (
    <>
      <Button
        variant="outline"
        size="sm"
        className="h-9 w-9 justify-center gap-2 px-0 font-normal text-muted-foreground md:w-64 md:justify-start md:px-3"
        onClick={() => setOpen(true)}
        aria-label={t("search.title")}
        aria-keyshortcuts="Meta+K Control+K"
      >
        <SearchIcon className="size-4" aria-hidden="true" />
        <span className="hidden truncate md:inline">{t("search.placeholder")}</span>
        <kbd className="ml-auto hidden rounded border bg-muted px-1.5 py-0.5 font-sans text-[10px] font-medium text-muted-foreground md:inline-flex">
          {t("search.shortcut")}
        </kbd>
      </Button>

      <CommandDialog
        open={open}
        onOpenChange={onOpenChange}
        title={t("search.title")}
        description={t("search.description")}
        showCloseButton={false}
      >
        <CommandInput
          ref={inputRef}
          value={query}
          onValueChange={setQuery}
          placeholder={t("search.placeholder")}
          aria-label={t("search.title")}
        />
        <CommandList>
          {showSearching ? (
            <p className="py-6 text-center text-sm text-muted-foreground">
              {t("search.searching")}
            </p>
          ) : (
            <CommandEmpty>
              {term.length === 0 ? t("search.minChars") : t("search.noResults", { query: term })}
            </CommandEmpty>
          )}

          {items.length > 0 ? (
            <CommandGroup heading={t("nav:companies")}>
              {items.map((company) => (
                <CommandItem
                  key={company.id}
                  // El filtro local de `cmdk` busca en este texto: incluir el
                  // dominio evita que una coincidencia por dominio desaparezca
                  // de la lista que el servidor ya devolvió.
                  value={`${company.name} ${company.domain ?? ""} ${company.relationship}`}
                  onSelect={() => openCompany(company.id)}
                >
                  <BuildingIcon className="size-4 text-muted-foreground" aria-hidden="true" />
                  <span className="min-w-0 flex-1 truncate font-medium">{company.name}</span>
                  {company.domain ? (
                    <span className="hidden text-xs text-muted-foreground sm:inline">
                      {company.domain}
                    </span>
                  ) : null}
                  <Badge variant="outline">
                    {t(`companies:relationship.${company.relationship}`)}
                  </Badge>
                </CommandItem>
              ))}
            </CommandGroup>
          ) : null}
        </CommandList>
        <div className="flex items-center justify-between gap-2 border-t px-3 py-2 text-xs text-muted-foreground">
          <span className="truncate">{t("search.hint")}</span>
          <kbd className="rounded border bg-muted px-1.5 py-0.5 font-sans text-[10px] font-medium">
            {t("search.escapeKey")}
          </kbd>
        </div>
      </CommandDialog>
    </>
  )
}
