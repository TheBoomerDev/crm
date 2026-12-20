import { zodResolver } from "@hookform/resolvers/zod"
import * as React from "react"
import { useForm } from "react-hook-form"
import { useTranslation } from "react-i18next"
import { z } from "zod"

import { CompanyPicker, type CompanyChoice } from "@/components/company-picker"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import {
  ACTIVE_DEAL_STAGES,
  DEAL_CURRENCIES,
  type CreateDealInput,
} from "@/features/deals/types"
import { useBusinessLines, useCreateDeal } from "@/features/deals/use-deals"
import { useToast } from "@/hooks/use-toast"
import { ApiError } from "@/lib/api"

const TITLE_MAX = 160
const NOTES_MAX = 2000
const DECIMAL = /^\d+(?:\.\d{1,2})?$/

const SELECT_CLASS =
  "h-9 w-full rounded-md border border-input bg-transparent px-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 aria-invalid:border-destructive dark:bg-input/30"

const dealSchema = z.object({
  title: z
    .string()
    .max(TITLE_MAX, "pipeline.form.errors.titleTooLong")
    .refine((value) => value.trim().length > 0, "pipeline.form.errors.titleRequired"),
  stage: z.enum(ACTIVE_DEAL_STAGES),
  value: z
    .string()
    .refine(
      (value) => value.trim() === "" || DECIMAL.test(value.trim()),
      "pipeline.form.errors.valueInvalid"
    ),
  currency: z.string(),
  probability: z
    .string()
    .refine((value) => {
      const text = value.trim()
      if (text === "") return true
      if (!/^\d+$/.test(text)) return false
      const probability = Number(text)
      return probability >= 0 && probability <= 100
    }, "pipeline.form.errors.probabilityInvalid"),
  expected_close_date: z.string(),
  source: z.string(),
  notes: z.string().max(NOTES_MAX, "pipeline.form.errors.notesTooLong"),
})

type DealFormValues = z.infer<typeof dealSchema>

type DealFormDialogProps = {
  open: boolean
  onOpenChange: (open: boolean) => void
}

/**
 * Alta de oportunidad (`POST /api/deals`).
 *
 * Solo `title`, `company_id` y `business_line_id` son obligatorios; el resto
 * viaja únicamente si el usuario lo escribe, para no mandar un `""` donde el
 * backend espera `null` o ausencia. `value` se envía como **string decimal**,
 * no como número: el dominio lo guarda en `Decimal128` y un float perdería
 * céntimos.
 *
 * `lost` no se ofrece al crear: una oportunidad no nace perdida y el alta no
 * acepta `lost_reason`, así que el backend la rechazaría por la regla de
 * cierre. Para eso está el tablero, que sí pide el motivo.
 */
export function DealFormDialog({ open, onOpenChange }: DealFormDialogProps) {
  const { t } = useTranslation()
  const { toast } = useToast()
  const create = useCreateDeal()
  const { reset: resetCreate } = create
  const businessLines = useBusinessLines(open)

  const [company, setCompany] = React.useState<CompanyChoice>(null)
  const [companyError, setCompanyError] = React.useState<string | null>(null)
  const [lineId, setLineId] = React.useState("")
  const [lineError, setLineError] = React.useState<string | null>(null)

  const activeLines = React.useMemo(
    () => (businessLines.data?.items ?? []).filter((line) => line.active),
    [businessLines.data]
  )

  const {
    register,
    handleSubmit,
    reset,
    formState: { errors, isSubmitting },
  } = useForm<DealFormValues>({
    resolver: zodResolver(dealSchema),
    defaultValues: {
      title: "",
      stage: "new",
      value: "",
      currency: "EUR",
      probability: "",
      expected_close_date: "",
      source: "",
      notes: "",
    },
  })

  React.useEffect(() => {
    if (!open) return
    reset({
      title: "",
      stage: "new",
      value: "",
      currency: "EUR",
      probability: "",
      expected_close_date: "",
      source: "",
      notes: "",
    })
    setCompany(null)
    setCompanyError(null)
    setLineError(null)
    resetCreate()
    setLineId("")
  }, [open, reset, resetCreate])

  // La línea es obligatoria: cuando el catálogo llega, se preselecciona la
  // primera activa. Si el usuario la cambia, el efecto no la vuelve a pisar.
  React.useEffect(() => {
    if (!open || lineId !== "" || activeLines.length === 0) return
    setLineId(activeLines[0].id)
  }, [open, lineId, activeLines])

  const onSubmit = handleSubmit((values) => {
    let invalid = false

    if (!company) {
      setCompanyError("pipeline.form.errors.companyRequired")
      invalid = true
    } else {
      setCompanyError(null)
    }

    if (lineId === "") {
      setLineError("pipeline.form.errors.lineRequired")
      invalid = true
    } else {
      setLineError(null)
    }

    if (invalid || !company || lineId === "") return

    const value = values.value.trim()
    const probability = values.probability.trim()
    const input: CreateDealInput = {
      title: values.title.trim(),
      company_id: company.id,
      business_line_id: lineId,
      stage: values.stage,
      currency: values.currency,
    }
    if (value !== "") input.value = value
    if (probability !== "") input.probability = Number(probability)
    if (values.expected_close_date.trim() !== "") {
      input.expected_close_date = values.expected_close_date.trim()
    }
    if (values.source.trim() !== "") input.source = values.source.trim()
    if (values.notes.trim() !== "") input.notes = values.notes.trim()

    create.mutate(input, {
      onSuccess: () => {
        toast({
          title: t("pipeline.form.created"),
          description: t("pipeline.form.createdDescription", { title: input.title }),
        })
        onOpenChange(false)
      },
    })
  })

  const failure = create.isError
    ? create.error instanceof ApiError &&
      (create.error.status === 422 || create.error.code === "rule_violation")
      ? t("pipeline.form.errors.ruleViolation")
      : t("pipeline.form.errors.createFailed")
    : null

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        closeLabel={t("actions.close")}
        className="max-h-[90dvh] max-w-2xl overflow-y-auto"
      >
        <DialogHeader>
          <DialogTitle>{t("pipeline.form.title")}</DialogTitle>
          <DialogDescription>{t("pipeline.form.description")}</DialogDescription>
        </DialogHeader>

        <form className="space-y-4" onSubmit={onSubmit} noValidate>
          <div className="space-y-1.5">
            <Label htmlFor="deal-title">{t("pipeline.form.fields.title")}</Label>
            <Input
              id="deal-title"
              autoFocus
              aria-invalid={errors.title ? true : undefined}
              aria-describedby={errors.title ? "deal-title-error" : undefined}
              placeholder={t("pipeline.form.placeholders.title")}
              {...register("title")}
            />
            {errors.title?.message ? (
              <p id="deal-title-error" className="text-sm text-destructive">
                {t(errors.title.message)}
              </p>
            ) : null}
          </div>

          <div className="space-y-1.5">
            <CompanyPicker
              id="deal-company"
              label={t("pipeline.form.fields.company")}
              placeholder={t("pipeline.form.placeholders.company")}
              value={company}
              onChange={(value) => {
                setCompany(value)
                if (value) setCompanyError(null)
              }}
              allowCreate
              error={companyError ? t(companyError) : undefined}
            />
          </div>

          <div className="grid gap-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label htmlFor="deal-line">{t("pipeline.form.fields.businessLine")}</Label>
              <select
                id="deal-line"
                className={SELECT_CLASS}
                value={lineId}
                disabled={businessLines.isLoading || activeLines.length === 0}
                aria-invalid={lineError ? true : undefined}
                aria-describedby={lineError ? "deal-line-error" : undefined}
                onChange={(event) => {
                  setLineId(event.target.value)
                  if (event.target.value !== "") setLineError(null)
                }}
              >
                <option value="">{t("picker.placeholder")}</option>
                {activeLines.map((line) => (
                  <option key={line.id} value={line.id}>
                    {line.name}
                  </option>
                ))}
              </select>
              {lineError ? (
                <p id="deal-line-error" className="text-sm text-destructive">
                  {t(lineError)}
                </p>
              ) : businessLines.isError ? (
                <p className="text-sm text-destructive">
                  {t("pipeline.form.errors.linesUnavailable")}
                </p>
              ) : null}
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="deal-stage">{t("pipeline.form.fields.stage")}</Label>
              <select id="deal-stage" className={SELECT_CLASS} {...register("stage")}>
                {ACTIVE_DEAL_STAGES.map((stage) => (
                  <option key={stage} value={stage}>
                    {t(`pipeline.stages.${stage}`)}
                  </option>
                ))}
              </select>
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="deal-value">{t("pipeline.form.fields.value")}</Label>
              <Input
                id="deal-value"
                inputMode="decimal"
                placeholder={t("pipeline.form.placeholders.value")}
                aria-invalid={errors.value ? true : undefined}
                aria-describedby={errors.value ? "deal-value-error" : "deal-value-hint"}
                {...register("value")}
              />
              {errors.value?.message ? (
                <p id="deal-value-error" className="text-sm text-destructive">
                  {t(errors.value.message)}
                </p>
              ) : (
                <p id="deal-value-hint" className="text-xs text-muted-foreground">
                  {t("pipeline.form.hints.value")}
                </p>
              )}
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="deal-currency">{t("pipeline.form.fields.currency")}</Label>
              <select id="deal-currency" className={SELECT_CLASS} {...register("currency")}>
                {DEAL_CURRENCIES.map((currency) => (
                  <option key={currency} value={currency}>
                    {currency}
                  </option>
                ))}
              </select>
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="deal-probability">
                {t("pipeline.form.fields.probability")}
              </Label>
              <Input
                id="deal-probability"
                inputMode="numeric"
                placeholder={t("pipeline.form.placeholders.probability")}
                aria-invalid={errors.probability ? true : undefined}
                aria-describedby={
                  errors.probability ? "deal-probability-error" : undefined
                }
                {...register("probability")}
              />
              {errors.probability?.message ? (
                <p id="deal-probability-error" className="text-sm text-destructive">
                  {t(errors.probability.message)}
                </p>
              ) : null}
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="deal-expected-close">
                {t("pipeline.form.fields.expectedClose")}
              </Label>
              <Input
                id="deal-expected-close"
                type="date"
                {...register("expected_close_date")}
              />
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="deal-source">{t("pipeline.form.fields.source")}</Label>
              <Input
                id="deal-source"
                placeholder={t("pipeline.form.placeholders.source")}
                {...register("source")}
              />
            </div>
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="deal-notes">{t("pipeline.form.fields.notes")}</Label>
            <textarea
              id="deal-notes"
              rows={3}
              className="w-full min-w-0 rounded-md border border-input bg-transparent px-3 py-2 text-sm shadow-xs outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"
              placeholder={t("pipeline.form.placeholders.notes")}
              {...register("notes")}
            />
            {errors.notes?.message ? (
              <p className="text-sm text-destructive">{t(errors.notes.message)}</p>
            ) : null}
          </div>

          {failure ? (
            <p role="alert" className="text-sm text-destructive">
              {failure}
            </p>
          ) : null}

          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
              {t("actions.cancel")}
            </Button>
            <Button
              type="submit"
              disabled={isSubmitting || create.isPending || businessLines.isLoading}
              loading={create.isPending}
            >
              {create.isPending
                ? t("pipeline.form.submitting")
                : t("pipeline.form.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
