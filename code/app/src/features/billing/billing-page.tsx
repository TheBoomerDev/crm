import { useEffect, useState } from "react"
import { CreditCardIcon, WalletCardsIcon } from "lucide-react"
import { useTranslation } from "react-i18next"

import { PageHeader } from "@/components/page-header"
import { Button } from "@/components/ui/button"
import { billingApi, type WalletResponse } from "@/features/billing/api"
import { ApiError } from "@/lib/api"

export default function BillingPage() {
  const { t } = useTranslation()
  const [wallet, setWallet] = useState<WalletResponse | null>(null)
  const [loading, setLoading] = useState(true)
  const [checkoutPack, setCheckoutPack] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)

  const load = async () => {
    setLoading(true)
    try {
      setWallet(await billingApi.wallet())
      setError(null)
    } catch (reason) {
      setError(reason instanceof ApiError && reason.code === "billing_disabled"
        ? t("billing:disabled")
        : t("billing:loadError"))
    } finally {
      setLoading(false)
    }
  }

  useEffect(() => { void load() }, [])

  const checkout = async (packId: string) => {
    setCheckoutPack(packId)
    try {
      const result = await billingApi.checkout(packId)
      window.location.assign(result.url)
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : t("billing:checkoutError"))
      setCheckoutPack(null)
    }
  }

  return (
    <div className="space-y-6">
      <PageHeader title={t("billing:title")} description={t("billing:description")} />
      {loading ? <p className="text-sm text-muted-foreground" role="status">{t("billing:loading")}</p> : null}
      {error ? <p role="alert" className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm">{error}</p> : null}
      {!loading && wallet ? (
        <>
          <section className="rounded-lg border bg-card p-5" aria-labelledby="wallet-heading">
            <div className="flex items-center gap-3">
              <WalletCardsIcon className="size-5 text-primary" aria-hidden="true" />
              <div>
                <h2 id="wallet-heading" className="font-medium">{t("billing:wallet")}</h2>
                <p className="text-3xl font-semibold tabular-nums">{wallet.available}</p>
              </div>
            </div>
          </section>
          <section className="space-y-3" aria-labelledby="packs-heading">
            <h2 id="packs-heading" className="font-medium">{t("billing:packs")}</h2>
            {wallet.approved_pack_ids.length === 0 ? (
              <p className="rounded-md border p-4 text-sm text-muted-foreground">{t("billing:emptyPacks")}</p>
            ) : (
              <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
                {wallet.approved_pack_ids.map((packId) => (
                  <div key={packId} className="flex items-center justify-between gap-3 rounded-lg border bg-card p-4">
                    <span className="font-medium">{packId}</span>
                    <Button type="button" size="sm" loading={checkoutPack === packId} disabled={checkoutPack !== null} onClick={() => void checkout(packId)}>
                      <CreditCardIcon className="size-4" aria-hidden="true" />
                      {t("billing:buy")}
                    </Button>
                  </div>
                ))}
              </div>
            )}
          </section>
          <section className="space-y-3" aria-labelledby="ledger-heading">
            <h2 id="ledger-heading" className="font-medium">{t("billing:ledger")}</h2>
            {wallet.ledger.length === 0 ? <p className="rounded-md border p-4 text-sm text-muted-foreground">{t("billing:emptyLedger")}</p> : (
              <div className="divide-y rounded-lg border">
                {wallet.ledger.map((entry, index) => <div key={`${entry.at}-${index}`} className="flex justify-between gap-4 p-3 text-sm"><span>{entry.entry_type}</span><span className="tabular-nums">{entry.units}</span></div>)}
              </div>
            )}
          </section>
        </>
      ) : null}
    </div>
  )
}
