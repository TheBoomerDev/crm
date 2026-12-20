import { isRelationship, type Relationship } from "@/features/companies/types"

/** Filter state lives in the URL (UI_UX §7), so a filtered list is shareable. */
export type CompanyFilters = {
  q: string
  relationship: Relationship | ""
  tag: string
  sort: string
}

export const EMPTY_FILTERS: CompanyFilters = { q: "", relationship: "", tag: "", sort: "-updated_at" }

const Q = "q"
const RELATIONSHIP = "relationship"
const TAG = "tag"
const SORT = "sort"
/**
 * Opaque cursors are forward-only: `next_cursor` cannot be reversed. The page
 * keeps the walked path in the URL (`?cursors=<base64 json array>`) so
 * "previous" works, survives a reload and can be shared.
 */
export const CURSORS = "cursors"

export function readFilters(params: URLSearchParams): CompanyFilters {
  const relationship = params.get(RELATIONSHIP)
  return {
    q: params.get(Q)?.trim() ?? "",
    relationship: isRelationship(relationship) ? relationship : "",
    tag: params.get(TAG)?.trim() ?? "",
    sort: params.get(SORT) ?? "-updated_at",
  }
}

export function countActiveFilters(filters: CompanyFilters) {
  return [filters.q, filters.relationship, filters.tag].filter(Boolean).length
}

/** Writes the filters into `params`, resetting pagination (a new filter = page 1). */
export function applyFilters(
  params: URLSearchParams,
  filters: CompanyFilters,
  cursors: string[] = []
): URLSearchParams {
  const next = new URLSearchParams(params)

  for (const key of [Q, RELATIONSHIP, TAG, SORT]) next.delete(key)
  if (filters.q) next.set(Q, filters.q)
  if (filters.relationship) next.set(RELATIONSHIP, filters.relationship)
  if (filters.tag) next.set(TAG, filters.tag)
  if (filters.sort && filters.sort !== "-updated_at") next.set(SORT, filters.sort)

  next.delete(CURSORS)
  const encoded = encodeCursors(cursors)
  if (encoded) next.set(CURSORS, encoded)

  return next
}

export function encodeCursors(cursors: string[]): string | null {
  if (cursors.length === 0) return null
  try {
    return btoa(encodeURIComponent(JSON.stringify(cursors)))
  } catch {
    return null
  }
}

export function decodeCursors(raw: string | null): string[] {
  if (!raw) return []
  try {
    const parsed: unknown = JSON.parse(decodeURIComponent(atob(raw)))
    if (!Array.isArray(parsed)) return []
    return parsed.filter((value): value is string => typeof value === "string" && value.length > 0)
  } catch {
    return []
  }
}

export function readCursors(params: URLSearchParams): string[] {
  return decodeCursors(params.get(CURSORS))
}

/** The cursor to send to the API: the last page walked, or `undefined` on page 1. */
export function currentCursor(cursors: string[]): string | undefined {
  return cursors.length > 0 ? cursors[cursors.length - 1] : undefined
}
