import { SearchIcon, XIcon } from "lucide-react"
import * as React from "react"
import { useTranslation } from "react-i18next"

import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import type { CompanyFilters } from "@/features/companies/company-filters"
import { RELATIONSHIPS, type Relationship } from "@/features/companies/types"
import { useDebouncedValue } from "@/hooks/use-debounced-value"

type CompaniesFilterBarProps = {
  filters: CompanyFilters
  onSearchChange: (value: string) => void
  onRelationshipChange: (value: Relationship | "") => void
  onTagChange: (value: string) => void
  onClear: () => void
}

type Chip = { key: string; label: string; onRemove: () => void }

/**
 * Filter bar of UI_UX §7: text search, relationship and tag, plus removable
 * chips that show exactly what is narrowing the list. State lives in the URL;
 * this component only reports intent, and the text field debounces its own
 * keystrokes before committing them.
 */
export function CompaniesFilterBar({
  filters,
  onSearchChange,
  onRelationshipChange,
  onTagChange,
  onClear,
}: CompaniesFilterBarProps) {
  const { t } = useTranslation()
  const [searchDraft, setSearchDraft] = React.useState(filters.q)
  const [tagDraft, setTagDraft] = React.useState(filters.tag)
  const committedSearch = React.useRef(filters.q)

  // The URL is the source of truth: clearing a chip must clear the inputs too.
  React.useEffect(() => {
    committedSearch.current = filters.q
    setSearchDraft(filters.q)
  }, [filters.q])

  React.useEffect(() => {
    setTagDraft(filters.tag)
  }, [filters.tag])

  const debouncedSearch = useDebouncedValue(searchDraft, 250)

  React.useEffect(() => {
    if (debouncedSearch === committedSearch.current) return
    committedSearch.current = debouncedSearch
    onSearchChange(debouncedSearch)
  }, [debouncedSearch, onSearchChange])

  const commitTag = () => {
    const next = tagDraft.trim()
    if (next !== filters.tag) onTagChange(next)
  }

  const chips: Chip[] = []
  if (filters.q) {
    chips.push({
      key: "q",
      label: t("companies:filters.chip.q", { value: filters.q }),
      onRemove: () => onSearchChange(""),
    })
  }
  if (filters.relationship) {
    chips.push({
      key: "relationship",
      label: t("companies:filters.chip.relationship", {
        value: t(`companies:relationship.${filters.relationship}`),
      }),
      onRemove: () => onRelationshipChange(""),
    })
  }
  if (filters.tag) {
    chips.push({
      key: "tag",
      label: t("companies:filters.chip.tag", { value: filters.tag }),
      onRemove: () => onTagChange(""),
    })
  }

  return (
    <div className="space-y-3">
      <div className="flex flex-col gap-3 lg:flex-row lg:items-end">
        <div className="w-full space-y-1.5 lg:max-w-xs">
          <Label htmlFor="companies-search">{t("companies:searchPlaceholder")}</Label>
          <div className="relative">
            <SearchIcon
              className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
              aria-hidden="true"
            />
            <Input
              id="companies-search"
              type="search"
              value={searchDraft}
              onChange={(event) => setSearchDraft(event.target.value)}
              placeholder={t("companies:searchPlaceholder")}
              className="pl-8"
            />
          </div>
        </div>

        <div className="space-y-1.5">
          <span id="companies-relationship-label" className="text-sm leading-none font-medium">
            {t("companies:filters.relationship")}
          </span>
          <div
            role="group"
            aria-labelledby="companies-relationship-label"
            className="flex flex-wrap gap-1.5"
          >
            <Button
              type="button"
              size="sm"
              variant={filters.relationship === "" ? "secondary" : "ghost"}
              aria-pressed={filters.relationship === ""}
              onClick={() => onRelationshipChange("")}
            >
              {t("companies:filters.allRelationships")}
            </Button>
            {RELATIONSHIPS.map((value) => (
              <Button
                key={value}
                type="button"
                size="sm"
                variant={filters.relationship === value ? "secondary" : "ghost"}
                aria-pressed={filters.relationship === value}
                onClick={() => onRelationshipChange(value)}
              >
                {t(`companies:relationship.${value}`)}
              </Button>
            ))}
          </div>
        </div>

        <div className="w-full space-y-1.5 lg:max-w-44">
          <Label htmlFor="companies-tag">{t("companies:filters.tag")}</Label>
          <Input
            id="companies-tag"
            value={tagDraft}
            onChange={(event) => setTagDraft(event.target.value)}
            onBlur={commitTag}
            onKeyDown={(event) => {
              if (event.key === "Enter") {
                event.preventDefault()
                commitTag()
              }
            }}
            placeholder={t("companies:filters.tagPlaceholder")}
          />
        </div>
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
                aria-label={t("companies:filters.remove", { label: chip.label })}
                className="rounded-full p-0.5 text-muted-foreground hover:bg-background hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
              >
                <XIcon className="size-3" aria-hidden="true" />
              </button>
            </span>
          ))}
          <Button type="button" size="sm" variant="link" onClick={onClear}>
            {t("companies:filters.clear")}
          </Button>
        </div>
      ) : null}
    </div>
  )
}
