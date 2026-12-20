import { SearchIcon, XIcon } from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"

import { CompanyPicker, type CompanyChoice } from "@/components/company-picker"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import type { ContactFilters } from "@/features/contacts/contact-filters"
import {
  CONTACT_ROLES,
  CONTACT_STATUSES,
  type ContactStatus,
  type RoleInCompany,
} from "@/features/contacts/types"
import { useDebouncedValue } from "@/hooks/use-debounced-value"
import { cn } from "@/lib/utils"

type ContactsFilterBarProps = {
  filters: ContactFilters
  onSearchChange: (value: string) => void
  onStatusChange: (value: ContactStatus | "") => void
  onRoleChange: (value: RoleInCompany | "") => void
  onCompanyChange: (value: CompanyChoice) => void
  onClear: () => void
}

type Chip = { key: string; label: string; onRemove: () => void }

/** Select nativo: el sistema de diseño no trae `ui/select.tsx` todavía. */
const SELECT_CLASS =
  "h-9 w-full rounded-md border border-input bg-transparent px-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"

/**
 * Barra de filtros de UI_UX §7: búsqueda, estado, papel y empresa, con chips
 * removibles que dicen exactamente qué está acotando la lista. El estado vive
 * en la URL; este componente solo comunica intención y debouncea la búsqueda.
 */
export function ContactsFilterBar({
  filters,
  onSearchChange,
  onStatusChange,
  onRoleChange,
  onCompanyChange,
  onClear,
}: ContactsFilterBarProps) {
  const { t } = useTranslation()
  const [searchDraft, setSearchDraft] = React.useState(filters.q)
  const committedSearch = React.useRef(filters.q)

  // La URL manda: quitar un chip también limpia el campo.
  React.useEffect(() => {
    committedSearch.current = filters.q
    setSearchDraft(filters.q)
  }, [filters.q])

  const debouncedSearch = useDebouncedValue(searchDraft, 250)

  React.useEffect(() => {
    if (debouncedSearch === committedSearch.current) return
    committedSearch.current = debouncedSearch
    onSearchChange(debouncedSearch)
  }, [debouncedSearch, onSearchChange])

  const chips: Chip[] = []
  if (filters.q) {
    chips.push({
      key: "q",
      label: t("contacts:filters.chip.q", { value: filters.q }),
      onRemove: () => onSearchChange(""),
    })
  }
  if (filters.status) {
    chips.push({
      key: "status",
      label: t("contacts:filters.chip.status", {
        value: t(`contacts:status.${filters.status}`),
      }),
      onRemove: () => onStatusChange(""),
    })
  }
  if (filters.role) {
    chips.push({
      key: "role",
      label: t("contacts:filters.chip.role", { value: t(`contacts:role.${filters.role}`) }),
      onRemove: () => onRoleChange(""),
    })
  }
  if (filters.companyId) {
    chips.push({
      key: "company",
      label: t("contacts:filters.chip.company", {
        value: filters.companyName || filters.companyId,
      }),
      onRemove: () => onCompanyChange(null),
    })
  }

  return (
    <div className="space-y-3">
      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-[minmax(0,1.4fr)_repeat(2,minmax(0,0.7fr))_minmax(0,1fr)]">
        <div className="space-y-1.5">
          <Label htmlFor="contacts-search">{t("contacts:searchPlaceholder")}</Label>
          <div className="relative">
            <SearchIcon
              className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
              aria-hidden="true"
            />
            <Input
              id="contacts-search"
              type="search"
              value={searchDraft}
              onChange={(event) => setSearchDraft(event.target.value)}
              placeholder={t("contacts:searchPlaceholder")}
              className="pl-8"
            />
          </div>
        </div>

        <div className="space-y-1.5">
          <Label htmlFor="contacts-status">{t("contacts:filters.status")}</Label>
          <select
            id="contacts-status"
            className={cn(SELECT_CLASS)}
            value={filters.status}
            onChange={(event) => onStatusChange(event.target.value as ContactStatus | "")}
          >
            <option value="">{t("contacts:filters.allStatuses")}</option>
            {CONTACT_STATUSES.map((status) => (
              <option key={status} value={status}>
                {t(`contacts:status.${status}`)}
              </option>
            ))}
          </select>
        </div>

        <div className="space-y-1.5">
          <Label htmlFor="contacts-role">{t("contacts:filters.role")}</Label>
          <select
            id="contacts-role"
            className={cn(SELECT_CLASS)}
            value={filters.role}
            onChange={(event) => onRoleChange(event.target.value as RoleInCompany | "")}
          >
            <option value="">{t("contacts:filters.allRoles")}</option>
            {CONTACT_ROLES.map((role) => (
              <option key={role} value={role}>
                {t(`contacts:role.${role}`)}
              </option>
            ))}
          </select>
        </div>

        <CompanyPicker
          id="contacts-company-filter"
          label={t("contacts:filters.company")}
          placeholder={t("contacts:filters.companyPlaceholder")}
          allowCreate={false}
          value={
            filters.companyId
              ? { id: filters.companyId, name: filters.companyName || filters.companyId }
              : null
          }
          onChange={(choice) => onCompanyChange(choice)}
        />
      </div>

      {chips.length > 0 ? (
        <div className="flex flex-wrap items-center gap-2">
          {chips.map((chip) => (
            <span
              key={chip.key}
              className="inline-flex items-center gap-1 rounded-full border bg-muted/50 py-0.5 pr-1 pl-2.5 text-xs"
            >
              <span className="max-w-56 truncate">{chip.label}</span>
              <button
                type="button"
                onClick={chip.onRemove}
                aria-label={t("contacts:filters.remove", { label: chip.label })}
                className="rounded-full p-0.5 text-muted-foreground hover:bg-background hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
              >
                <XIcon className="size-3" aria-hidden="true" />
              </button>
            </span>
          ))}
          <Button type="button" size="sm" variant="link" onClick={onClear}>
            {t("contacts:filters.clear")}
          </Button>
        </div>
      ) : null}
    </div>
  )
}
