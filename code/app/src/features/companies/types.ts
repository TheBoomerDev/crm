/**
 * Company list contract (docs/API.md §Empresas): the API returns
 * `{ items, next_cursor, total }` with keyset pagination, and the row shape is
 * `CompanySummary` — never the raw document.
 */
export const RELATIONSHIPS = ["prospect", "client", "past", "partner", "other"] as const

export type Relationship = (typeof RELATIONSHIPS)[number]

export type CompanySummary = {
  id: string
  name: string
  legal_name?: string
  domain?: string
  industry?: string
  city?: string
  country?: string
  relationship: Relationship
  owner_id?: string
  business_line_ids: string[]
  primary_business_line_id?: string
  tags: string[]
  updated_at: string
  created_at: string
  deleted_at: string | null
}

export type CompanyListResponse = {
  items: CompanySummary[]
  next_cursor: string | null
  total: number
}

export type CompanyListParams = {
  q?: string
  relationship?: Relationship
  tag?: string
  cursor?: string
  sort?: string
  limit?: number
}

export const COMPANIES_PAGE_SIZE = 50

export function isRelationship(value: string | null | undefined): value is Relationship {
  return value != null && (RELATIONSHIPS as readonly string[]).includes(value)
}
