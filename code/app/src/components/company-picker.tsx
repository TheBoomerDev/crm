import { useQuery } from "@tanstack/react-query"
import { BuildingIcon, CheckIcon, ChevronsUpDownIcon, PlusIcon, XIcon } from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"

import { Button } from "@/components/ui/button"
import {
  Command,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandSeparator,
} from "@/components/ui/command"
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Label } from "@/components/ui/label"
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover"
import { fetchCompanies } from "@/features/companies/api"
import type { CompanyListResponse } from "@/features/companies/types"
import { useCreateCompany } from "@/features/companies/use-companies"
import { useDebouncedValue } from "@/hooks/use-debounced-value"
import { ApiError } from "@/lib/api"
import { cn } from "@/lib/utils"

/**
 * Combobox de empresa compartido (UI_UX §11: `CompanyPicker`).
 *
 * Reglas que no se negocian:
 *
 * - **Remoto**: filtra el servidor (`GET /api/companies?q=&limit=8`); `cmdk` no
 *   vuelve a filtrar (`shouldFilter={false}`) para que una coincidencia por
 *   dominio que el servidor ya devolvió no desaparezca en el cliente.
 * - **250 ms y 2 caracteres** mínimo: una petición por tecla castiga la API y no
 *   mejora el resultado. Con un carácter el panel explica el mínimo; nunca se
 *   queda en blanco ni rompe.
 * - **Estado controlado**: el formulario manda (`value`/`onChange`). Limpiar la
 *   selección devuelve `null` y no dispara ninguna petición.
 * - **Crear si no existe**: solo cuando la búsqueda no devuelve nada, y siempre
 *   con un diálogo de confirmación. Un typo no crea una empresa a escondidas.
 */

export type CompanyChoice = { id: string; name: string } | null

export type CompanyPickerProps = {
  id: string
  label: string
  /** Texto del disparador cuando no hay selección. */
  placeholder?: string
  value: CompanyChoice
  onChange: (value: CompanyChoice) => void
  /** Ofrece «Crear «X»» cuando la búsqueda no encuentra nada. */
  allowCreate?: boolean
  disabled?: boolean
  error?: string
  describedBy?: string
}

const MIN_QUERY_LENGTH = 2
const DEBOUNCE_MS = 250
const RESULT_LIMIT = 8

/**
 * Clave propia del picker: no comparte caché con la lista paginada ni con la
 * búsqueda global, así que abrir el combobox no revalida la tabla.
 */
function pickerKey(term: string) {
  return ["companies", "picker", term] as const
}

export function CompanyPicker({
  id,
  label,
  placeholder,
  value,
  onChange,
  allowCreate = true,
  disabled = false,
  error,
  describedBy,
}: CompanyPickerProps) {
  const { t } = useTranslation()

  const [open, setOpen] = React.useState(false)
  const [term, setTerm] = React.useState("")
  const [createName, setCreateName] = React.useState<string | null>(null)
  const inputRef = React.useRef<HTMLInputElement>(null)

  const debounced = useDebouncedValue(term.trim(), DEBOUNCE_MS)
  const needle = debounced.length >= MIN_QUERY_LENGTH ? debounced : ""

  const results = useQuery<CompanyListResponse>({
    queryKey: pickerKey(needle),
    queryFn: ({ signal }) => fetchCompanies({ q: needle, limit: RESULT_LIMIT }, signal),
    enabled: open && needle.length > 0,
    retry: false,
    staleTime: 15_000,
  })

  const create = useCreateCompany()
  const { reset: resetCreate } = create

  const items = results.data?.items ?? []
  const trimmedTerm = term.trim()
  const canCreate =
    allowCreate &&
    trimmedTerm.length >= MIN_QUERY_LENGTH &&
    needle.length > 0 &&
    !results.isFetching &&
    !results.isError &&
    items.length === 0

  // `cmdk` no enfoca su input: al abrir, el cursor va al campo para escribir sin
  // tocar el ratón.
  React.useEffect(() => {
    if (!open) return
    const frame = window.requestAnimationFrame(() => inputRef.current?.focus())
    return () => window.cancelAnimationFrame(frame)
  }, [open])

  const onOpenChange = (next: boolean) => {
    setOpen(next)
    if (!next) setTerm("")
  }

  const select = (company: { id: string; name: string }) => {
    onChange({ id: company.id, name: company.name })
    onOpenChange(false)
  }

  const startCreate = () => {
    // El nombre se congela antes de cerrar el popover: cerrar resetea el término
    // y el diálogo tiene que confirmar lo que el usuario vio.
    setCreateName(trimmedTerm)
    setOpen(false)
    setTerm("")
    resetCreate()
  }

  const cancelCreate = () => {
    setCreateName(null)
    resetCreate()
  }

  const confirmCreate = async () => {
    if (!createName) return
    try {
      const created = await create.mutateAsync({ name: createName })
      onChange({ id: created.id, name: created.name })
      setCreateName(null)
    } catch {
      // El fallo se pinta dentro del diálogo; el usuario puede reintentar o
      // cancelar sin perder el nombre escrito.
    }
  }

  const createFailure = create.isError
    ? create.error instanceof ApiError && create.error.isUnauthorized
      ? t("picker.sessionExpired")
      : t("picker.createFailed")
    : null

  return (
    <div className="space-y-1.5">
      <Label id={`${id}-label`} htmlFor={`${id}-trigger`}>
        {label}
      </Label>

      <div className="flex items-center gap-1.5">
        <Popover open={open} onOpenChange={onOpenChange}>
          <PopoverTrigger asChild>
            <Button
              id={`${id}-trigger`}
              type="button"
              variant="outline"
              disabled={disabled}
              aria-haspopup="listbox"
              aria-expanded={open}
              aria-controls={open ? `${id}-listbox` : undefined}
              aria-invalid={error ? true : undefined}
              aria-describedby={error ? describedBy : undefined}
              className="h-9 w-full min-w-0 justify-between px-2.5 font-normal"
            >
              <span className={cn("truncate", !value && "text-muted-foreground")}>
                {value?.name ?? placeholder ?? t("picker.placeholder")}
              </span>
              <ChevronsUpDownIcon className="size-3.5 opacity-50" aria-hidden="true" />
            </Button>
          </PopoverTrigger>

          <PopoverContent
            align="start"
            className="w-(--radix-popover-trigger-width) min-w-56 p-0"
            onOpenAutoFocus={(event) => {
              // El foco va al input del buscador, no al contenedor.
              event.preventDefault()
              inputRef.current?.focus()
            }}
          >
            <Command shouldFilter={false}>
              <CommandInput
                ref={inputRef}
                value={term}
                onValueChange={setTerm}
                placeholder={t("picker.searchPlaceholder")}
                aria-label={label}
              />
              <CommandList id={`${id}-listbox`}>
                {needle.length === 0 ? (
                  <p className="py-6 text-center text-sm text-muted-foreground">
                    {t("picker.minChars")}
                  </p>
                ) : null}

                {results.isFetching && items.length === 0 ? (
                  <p className="py-6 text-center text-sm text-muted-foreground">
                    {t("picker.searching")}
                  </p>
                ) : null}

                {results.isError ? (
                  <p role="status" className="px-2 py-6 text-center text-sm text-muted-foreground">
                    {t("picker.error")}
                  </p>
                ) : null}

                {!results.isError && needle.length > 0 && !results.isFetching && items.length === 0 ? (
                  <p className="px-2 py-3 text-center text-sm text-muted-foreground">
                    {t("picker.noResults", { query: needle })}
                  </p>
                ) : null}

                {items.length > 0 ? (
                  <CommandGroup heading={t("nav:companies")}>
                    {items.map((company) => (
                      <CommandItem
                        key={company.id}
                        value={`${company.name} ${company.domain ?? ""}`}
                        onSelect={() => select(company)}
                      >
                        <BuildingIcon className="size-4 text-muted-foreground" aria-hidden="true" />
                        <span className="min-w-0 flex-1 truncate font-medium">{company.name}</span>
                        {company.domain ? (
                          <span className="hidden truncate text-xs text-muted-foreground sm:inline">
                            {company.domain}
                          </span>
                        ) : null}
                        {value?.id === company.id ? (
                          <CheckIcon className="size-4" aria-hidden="true" />
                        ) : null}
                      </CommandItem>
                    ))}
                  </CommandGroup>
                ) : null}

                {canCreate ? (
                  <>
                    <CommandSeparator />
                    <CommandGroup>
                      <CommandItem
                        // `value` fijo: `shouldFilter` está apagado, pero cmdk
                        // necesita una clave estable por fila.
                        value={`__create__${trimmedTerm}`}
                        onSelect={startCreate}
                      >
                        <PlusIcon className="size-4" aria-hidden="true" />
                        <span className="truncate">
                          {t("picker.createCompany", { name: trimmedTerm })}
                        </span>
                      </CommandItem>
                    </CommandGroup>
                  </>
                ) : null}
              </CommandList>
            </Command>
          </PopoverContent>
        </Popover>

        {value ? (
          <Button
            type="button"
            size="icon-sm"
            variant="ghost"
            className="shrink-0"
            aria-label={t("picker.clear")}
            onClick={() => {
              onChange(null)
              setTerm("")
            }}
          >
            <XIcon className="size-4" aria-hidden="true" />
          </Button>
        ) : null}
      </div>

      {error ? (
        <p id={describedBy} className="text-sm text-destructive">
          {error}
        </p>
      ) : null}

      <Dialog
        open={createName !== null}
        onOpenChange={(next) => {
          if (!next) cancelCreate()
        }}
      >
        <DialogContent closeLabel={t("actions.close")}>
          <DialogHeader>
            <DialogTitle>{t("picker.createTitle", { name: createName ?? "" })}</DialogTitle>
            <DialogDescription>{t("picker.createDescription")}</DialogDescription>
          </DialogHeader>

          {createFailure ? (
            <p role="alert" className="text-sm text-destructive">
              {createFailure}
            </p>
          ) : null}

          <DialogFooter>
            <Button type="button" variant="outline" onClick={cancelCreate}>
              {t("actions.cancel")}
            </Button>
            <Button
              type="button"
              disabled={create.isPending}
              onClick={() => void confirmCreate()}
            >
              {create.isPending ? t("picker.creating") : t("picker.createConfirm")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
