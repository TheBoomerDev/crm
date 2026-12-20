import { useEffect, useState, type FormEvent } from "react"
import { BadgePercentIcon, PlusIcon } from "lucide-react"
import { useTranslation } from "react-i18next"

import { PageHeader } from "@/components/page-header"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { api } from "@/lib/api"

type CatalogItem = { _id: string; code: string; name: string; kind: string; unit: string; base_price: string; currency: string }
type DiscountRule = { _id: string; name: string; kind: string; value: string; priority: number; approval_mode: string }

export default function OffersPage() {
  const { t } = useTranslation()
  const [catalog, setCatalog] = useState<CatalogItem[]>([])
  const [rules, setRules] = useState<DiscountRule[]>([])
  const [catalogForm, setCatalogForm] = useState({ code: "", name: "", unit: "unit", base_price: "", currency: "EUR" })
  const [ruleForm, setRuleForm] = useState({ name: "", kind: "percent_max", value: "", priority: "50" })
  const [error, setError] = useState<string | null>(null)

  const load = async () => {
    try {
      const [items, discountRules] = await Promise.all([
        api.get<CatalogItem[]>("/api/catalog-items"),
        api.get<DiscountRule[]>("/api/discount-rules"),
      ])
      setCatalog(items)
      setRules(discountRules)
      setError(null)
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : t("offers:loadError"))
    }
  }

  useEffect(() => { void load() }, [])

  const createCatalogItem = async (event: FormEvent) => {
    event.preventDefault()
    await api.post("/api/catalog-items", catalogForm)
    setCatalogForm({ code: "", name: "", unit: "unit", base_price: "", currency: "EUR" })
    await load()
  }

  const createRule = async (event: FormEvent) => {
    event.preventDefault()
    await api.post("/api/discount-rules", { ...ruleForm, priority: Number(ruleForm.priority) })
    setRuleForm({ name: "", kind: "percent_max", value: "", priority: "50" })
    await load()
  }

  return (
    <div className="space-y-6">
      <PageHeader title={t("offers:title")} description={t("offers:description")} />
      {error ? <p role="alert" className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm">{error}</p> : null}
      <div className="grid gap-6 xl:grid-cols-2">
        <section className="space-y-4 rounded-lg border bg-card p-4" aria-labelledby="catalog-heading">
          <div className="flex items-center justify-between"><div><h2 id="catalog-heading" className="font-medium">{t("offers:catalog")}</h2><p className="text-sm text-muted-foreground">{t("offers:catalogDescription")}</p></div><Badge variant="secondary">{catalog.length}</Badge></div>
          <form onSubmit={createCatalogItem} className="grid gap-2 sm:grid-cols-2">
            <Input required placeholder={t("offers:code")} value={catalogForm.code} onChange={(e) => setCatalogForm({ ...catalogForm, code: e.target.value })} />
            <Input required placeholder={t("offers:name")} value={catalogForm.name} onChange={(e) => setCatalogForm({ ...catalogForm, name: e.target.value })} />
            <Input required placeholder={t("offers:price")} inputMode="decimal" value={catalogForm.base_price} onChange={(e) => setCatalogForm({ ...catalogForm, base_price: e.target.value })} />
            <Input required placeholder={t("offers:unit")} value={catalogForm.unit} onChange={(e) => setCatalogForm({ ...catalogForm, unit: e.target.value })} />
            <Button type="submit" className="sm:col-span-2"><PlusIcon className="mr-2 size-4" />{t("offers:addItem")}</Button>
          </form>
          <div className="divide-y rounded-md border">{catalog.map((item) => <div key={item._id} className="flex items-center justify-between gap-3 p-3"><div><p className="font-medium">{item.name}</p><p className="text-xs text-muted-foreground">{item.code} · {item.unit}</p></div><span className="tabular-nums">{item.base_price} {item.currency}</span></div>)}{catalog.length === 0 ? <p className="p-4 text-sm text-muted-foreground">{t("offers:emptyCatalog")}</p> : null}</div>
        </section>
        <section className="space-y-4 rounded-lg border bg-card p-4" aria-labelledby="rules-heading">
          <div className="flex items-center justify-between"><div><h2 id="rules-heading" className="font-medium">{t("offers:rules")}</h2><p className="text-sm text-muted-foreground">{t("offers:rulesDescription")}</p></div><Badge variant="secondary">{rules.length}</Badge></div>
          <form onSubmit={createRule} className="grid gap-2 sm:grid-cols-2">
            <Input required className="sm:col-span-2" placeholder={t("offers:ruleName")} value={ruleForm.name} onChange={(e) => setRuleForm({ ...ruleForm, name: e.target.value })} />
            <Input required placeholder={t("offers:discountValue")} inputMode="decimal" value={ruleForm.value} onChange={(e) => setRuleForm({ ...ruleForm, value: e.target.value })} />
            <Input required placeholder={t("offers:priority")} inputMode="numeric" value={ruleForm.priority} onChange={(e) => setRuleForm({ ...ruleForm, priority: e.target.value })} />
            <Button type="submit" className="sm:col-span-2"><BadgePercentIcon className="mr-2 size-4" />{t("offers:addRule")}</Button>
          </form>
          <div className="divide-y rounded-md border">{rules.map((rule) => <div key={rule._id} className="flex items-center justify-between gap-3 p-3"><div><p className="font-medium">{rule.name}</p><p className="text-xs text-muted-foreground">{rule.kind} · {t("offers:priority")} {rule.priority}</p></div><Badge variant={rule.approval_mode === "automatic" ? "secondary" : "outline"}>{rule.value}</Badge></div>)}{rules.length === 0 ? <p className="p-4 text-sm text-muted-foreground">{t("offers:emptyRules")}</p> : null}</div>
        </section>
      </div>
    </div>
  )
}
