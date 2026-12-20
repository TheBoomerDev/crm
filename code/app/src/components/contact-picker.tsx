import { useQuery } from "@tanstack/react-query"
import { CheckIcon, ChevronsUpDownIcon, UserIcon, XIcon } from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"

import { Button } from "@/components/ui/button"
import {
  Command,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command"
import { Label } from "@/components/ui/label"
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover"
import { fetchContacts } from "@/features/contacts/api"
import type { ContactListResponse } from "@/features/contacts/types"
import { useCompanyDirectory } from "@/features/contacts/use-contacts"
import { useDebouncedValue } from "@/hooks/use-debounced-value"
import { cn } from "@/lib/utils"

/**
 * Combobox de contacto compartido (UI_UX §11: `ContactPicker`).
 *
 * Mismas reglas que `CompanyPicker`: búsqueda remota (`GET /api/contacts?q=&limit=8`),
 * 250 ms de debounce, mínimo 2 caracteres, `value`/`onChange` controlados y una
 * salida limpia cuando la API no devuelve nada o falla.
 *
 * La fila muestra nombre, empresa y email. La fila de `ContactSummary` solo
 * trae `company_id`, así que el nombre de la empresa sale del directorio
 * cacheado que ya usa la lista de contactos — nunca de un id pintado como si
 * fuera un nombre. No ofrece crear al vuelo: `POST /api/contacts` exige nombre,
 * apellidos y email, y un único término de búsqueda no puede rellenarlos sin
 * inventar datos ni duplicados.
 */

export type ContactChoice = { id: string; name: string } | null

export type ContactPickerProps = {
  id: string
  label: string
  /** Texto del disparador cuando no hay selección. */
  placeholder?: string
  value: ContactChoice
  onChange: (value: ContactChoice) => void
  disabled?: boolean
  error?: string
  describedBy?: string
}

const MIN_QUERY_LENGTH = 2
const DEBOUNCE_MS = 250
const RESULT_LIMIT = 8

function pickerKey(term: string) {
  return ["contacts", "picker", term] as const
}

/**
 * La lista vive dentro del popover para que el directorio de empresas (una
 * consulta cacheada de pocas páginas) no se pida hasta que el combobox se abre
 * de verdad.
 */
function ContactResults({
  items,
  selectedId,
  onSelect,
}: {
  items: ContactListResponse["items"]
  selectedId: string | undefined
  onSelect: (contact: ContactListResponse["items"][number]) => void
}) {
  const { t } = useTranslation()
  const directory = useCompanyDirectory()

  return (
    <CommandGroup heading={t("contacts:title")}>
      {items.map((contact) => {
        const company = contact.company_id
          ? (directory.data?.get(contact.company_id)?.name ?? null)
          : null
        return (
          <CommandItem
            key={contact.id}
            value={`${contact.full_name} ${contact.email ?? ""} ${company ?? ""}`}
            onSelect={() => onSelect(contact)}
          >
            <UserIcon className="size-4 text-muted-foreground" aria-hidden="true" />
            <span className="min-w-0 flex-1 truncate font-medium">{contact.full_name}</span>
            <span className="hidden max-w-32 truncate text-xs text-muted-foreground sm:inline">
              {company ?? t("contacts:cards.noCompany")}
            </span>
            {contact.email ? (
              <span className="hidden max-w-40 truncate text-xs text-muted-foreground md:inline">
                {contact.email}
              </span>
            ) : null}
            {selectedId === contact.id ? (
              <CheckIcon className="size-4" aria-hidden="true" />
            ) : null}
          </CommandItem>
        )
      })}
    </CommandGroup>
  )
}

export function ContactPicker({
  id,
  label,
  placeholder,
  value,
  onChange,
  disabled = false,
  error,
  describedBy,
}: ContactPickerProps) {
  const { t } = useTranslation()

  const [open, setOpen] = React.useState(false)
  const [term, setTerm] = React.useState("")
  const inputRef = React.useRef<HTMLInputElement>(null)

  const debounced = useDebouncedValue(term.trim(), DEBOUNCE_MS)
  const needle = debounced.length >= MIN_QUERY_LENGTH ? debounced : ""

  const results = useQuery<ContactListResponse>({
    queryKey: pickerKey(needle),
    queryFn: ({ signal }) => fetchContacts({ q: needle, limit: RESULT_LIMIT }, signal),
    enabled: open && needle.length > 0,
    retry: false,
    staleTime: 15_000,
  })

  const items = results.data?.items ?? []

  React.useEffect(() => {
    if (!open) return
    const frame = window.requestAnimationFrame(() => inputRef.current?.focus())
    return () => window.cancelAnimationFrame(frame)
  }, [open])

  const onOpenChange = (next: boolean) => {
    setOpen(next)
    if (!next) setTerm("")
  }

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
                  <ContactResults
                    items={items}
                    selectedId={value?.id}
                    onSelect={(contact) => {
                      onChange({ id: contact.id, name: contact.full_name })
                      onOpenChange(false)
                    }}
                  />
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
    </div>
  )
}
