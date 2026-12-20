import { api } from "@/lib/api"

export type WalletLedgerEntry = {
  entry_type: string
  units: number
  at: string
}

export type WalletResponse = {
  available: number
  ledger: WalletLedgerEntry[]
  approved_pack_ids: string[]
}

type CheckoutResponse = { url: string; session_id: string }

export const billingApi = {
  wallet: () => api.get<WalletResponse>("/api/billing/wallet"),
  checkout: (pack_id: string) =>
    api.post<CheckoutResponse>("/api/billing/checkout", { pack_id }),
}
