import { zodResolver } from "@hookform/resolvers/zod"
import * as React from "react"
import { useForm } from "react-hook-form"
import { useTranslation } from "react-i18next"
import { z } from "zod"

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
import type { CreateCompanyInput, UpdateCompanyInput } from "@/features/companies/api"
import type { CompanyDetail } from "@/features/companies/detail-types"
import { useUpdateCompany } from "@/features/companies/use-company-detail"
import { useCreateCompany } from "@/features/companies/use-companies"
import type { CompanySummary } from "@/features/companies/types"
import { useToast } from "@/hooks/use-toast"
import { ApiError } from "@/lib/api"

/**
 * Domain accepts a bare host or a full URL: the API normalizes
 * `https://www.acme.es/x` to `acme.es` (API.md §Empresas).
 */
const DOMAIN_PATTERN =
  /^(?:https?:\/\/)?[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)+(?:\/\S*)?$/i

const companySchema = z.object({
  name: z
    .string()
    .min(1, "companies:form.errors.nameRequired")
    .max(160, "companies:form.errors.nameTooLong"),
  legal_name: z.string(),
  domain: z
    .string()
    .max(255, "companies:form.errors.domainTooLong")
    .refine(
      (value) => value === "" || DOMAIN_PATTERN.test(value),
      "companies:form.errors.domainInvalid"
    ),
  website: z.string(),
  industry: z.string(),
  size: z.string(),
  country: z.string(),
  city: z.string(),
  address: z.string(),
  postal_code: z.string(),
  phone: z.string(),
  relationship: z.enum(["prospect", "client", "past", "partner", "other"]),
  owner_id: z.string(),
  source: z.string(),
  tags: z.string(),
  notes: z.string(),
})

type CompanyFormValues = z.infer<typeof companySchema>

type CompanyFormDialogProps = {
  open: boolean
  onOpenChange: (open: boolean) => void
  onCreated?: (company: CompanySummary) => void
  /**
   * Cuando llega una empresa, el mismo diálogo edita (`PATCH`) en vez de crear:
   * la ficha reutiliza el formulario de alta y no hay dos verdades que
   * mantener sincronizadas.
   */
  company?: CompanyDetail
  onUpdated?: (company: CompanyDetail) => void
}

/**
 * Alta y edición de empresa: react-hook-form + zod, el mismo shape que acepta
 * la API. En edición solo se envían los campos que cambian, y un dominio
 * vaciado viaja como `null` (borrarlo), no como `""` (que el backend
 * rechazaría al normalizar).
 */
export function CompanyFormDialog({
  open,
  onOpenChange,
  onCreated,
  company,
  onUpdated,
}: CompanyFormDialogProps) {
  const { t } = useTranslation()
  const { toast } = useToast()
  const create = useCreateCompany()
  const update = useUpdateCompany(company?.id ?? "")
  const { reset: resetCreate } = create
  const { reset: resetUpdate } = update
  const isEdit = Boolean(company)

  const {
    register,
    handleSubmit,
    reset,
    formState: { errors, isSubmitting },
  } = useForm<CompanyFormValues>({
    resolver: zodResolver(companySchema),
    defaultValues: {
      name: "",
      legal_name: "",
      domain: "",
      website: "",
      industry: "",
      size: "",
      country: "",
      city: "",
      address: "",
      postal_code: "",
      phone: "",
      relationship: "prospect",
      owner_id: "",
      source: "",
      tags: "",
      notes: "",
    },
  })

  // Every opening starts clean: no stale values, no stale server error. In edit
  // mode the fields start from the company that was opened.
  React.useEffect(() => {
    if (open) {
      reset({
        name: company?.name ?? "",
        legal_name: company?.legal_name ?? "",
        domain: company?.domain ?? "",
        website: company?.website ?? "",
        industry: company?.industry ?? "",
        size: company?.size ?? "",
        country: company?.country ?? "",
        city: company?.city ?? "",
        address: company?.address ?? "",
        postal_code: company?.postal_code ?? "",
        phone: company?.phone ?? "",
        relationship: company?.relationship ?? "prospect",
        owner_id: company?.owner_id ?? "",
        source: company?.source ?? "",
        tags: company?.tags.join(", ") ?? "",
        notes: company?.notes ?? "",
      })
      resetCreate()
      if (isEdit) resetUpdate()
    }
  }, [open, company, isEdit, reset, resetCreate, resetUpdate])

  const mutation = isEdit ? update : create

  const failure = mutation.isError
    ? mutation.error instanceof ApiError &&
      (mutation.error.status === 409 || mutation.error.code === "conflict")
      ? t("companies:form.errors.conflict")
      : isEdit
        ? t("companies:form.errors.updateFailed")
        : t("companies:form.errors.generic")
    : null

  const onSubmit = handleSubmit(async (values) => {
    const name = values.name.trim()
    const domain = values.domain.trim()

    if (company) {
      const payload: UpdateCompanyInput = {}
      if (name !== company.name) payload.name = name
      if (values.legal_name.trim() !== (company.legal_name ?? "")) {
        payload.legal_name = values.legal_name.trim() || null
      }
      const domain = values.domain.trim()
      if ((domain || null) !== (company.domain ?? null)) payload.domain = domain || null

      const stringFields = [
        "website",
        "industry",
        "size",
        "country",
        "city",
        "address",
        "postal_code",
        "phone",
        "owner_id",
        "source",
        "notes",
      ] as const
      for (const field of stringFields) {
        const next = values[field].trim()
        if (next !== (company[field] ?? "")) payload[field] = next || null
      }
      if (values.relationship !== company.relationship) payload.relationship = values.relationship
      const tags = values.tags
        .split(",")
        .map((tag) => tag.trim())
        .filter(Boolean)
      if (JSON.stringify(tags) !== JSON.stringify(company.tags)) payload.tags = tags

      if (Object.keys(payload).length === 0) {
        onOpenChange(false)
        return
      }

      try {
        const updated = await update.mutateAsync(payload)
        toast({ title: t("companies:form.updated", { name: updated.name }) })
        onOpenChange(false)
        onUpdated?.(updated)
      } catch {
        // The mutation holds the error; the dialog renders it below the fields.
      }
      return
    }

    const input: CreateCompanyInput = { name }
    if (domain) input.domain = domain

    try {
      const created = await create.mutateAsync(input)
      toast({ title: t("companies:form.created", { name: created.name }) })
      onOpenChange(false)
      onCreated?.(created)
    } catch {
      // The mutation holds the error; the dialog renders it below the fields.
    }
  })

  const stringFields = [
    ["legal_name", "legalName"],
    ["website", "website"],
    ["industry", "industry"],
    ["size", "size"],
    ["country", "country"],
    ["city", "city"],
    ["address", "address"],
    ["postal_code", "postalCode"],
    ["phone", "phone"],
    ["owner_id", "ownerId"],
    ["source", "source"],
  ] as const
  const nameError = errors.name?.message
  const domainError = errors.domain?.message

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={t("actions.close")} className="max-h-[90dvh] max-w-3xl overflow-y-auto">
        <DialogHeader>
          <DialogTitle>
            {isEdit ? t("companies:form.editTitle") : t("companies:form.title")}
          </DialogTitle>
          <DialogDescription>
            {isEdit ? t("companies:form.editDescription") : t("companies:form.description")}
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={onSubmit} className="space-y-4" noValidate>
          <div className="space-y-1.5">
            <Label htmlFor="company-name">{t("companies:form.nameLabel")}</Label>
            <Input
              id="company-name"
              autoComplete="organization"
              aria-invalid={nameError ? true : undefined}
              aria-describedby={nameError ? "company-name-error" : undefined}
              placeholder={t("companies:form.namePlaceholder")}
              {...register("name")}
            />
            {nameError ? (
              <p id="company-name-error" className="text-sm text-destructive">
                {t(nameError)}
              </p>
            ) : null}
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="company-domain">
              {t("companies:form.domainLabel")}
              <span className="text-xs font-normal text-muted-foreground">
                {t("companies:form.optional")}
              </span>
            </Label>
            <Input
              id="company-domain"
              inputMode="url"
              aria-invalid={domainError ? true : undefined}
              aria-describedby={domainError ? "company-domain-error" : undefined}
              placeholder={t("companies:form.domainPlaceholder")}
              {...register("domain")}
            />
            {domainError ? (
              <p id="company-domain-error" className="text-sm text-destructive">
                {t(domainError)}
              </p>
            ) : null}
          </div>

          {isEdit ? (
            <div className="space-y-4">
              <div className="grid gap-4 sm:grid-cols-2">
                {stringFields.map(([name, label]) => (
                  <div key={name} className="space-y-1.5">
                    <Label htmlFor={`company-${name}`}>
                      {t(`companies:form.fields.${label}`)}
                    </Label>
                    <Input
                      id={`company-${name}`}
                      autoComplete={name === "legal_name" ? "organization" : undefined}
                      {...register(name)}
                    />
                  </div>
                ))}
                <div className="space-y-1.5">
                  <Label htmlFor="company-relationship">
                    {t("companies:form.fields.relationship")}
                  </Label>
                  <select
                    id="company-relationship"
                    className="h-9 w-full rounded-md border border-input bg-transparent px-3 py-1 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"
                    {...register("relationship")}
                  >
                    {(["prospect", "client", "past", "partner", "other"] as const).map(
                      (value) => (
                        <option key={value} value={value}>
                          {t(`companies:relationship.${value}`)}
                        </option>
                      )
                    )}
                  </select>
                </div>
                <div className="space-y-1.5">
                  <Label htmlFor="company-tags">{t("companies:form.fields.tags")}</Label>
                  <Input id="company-tags" {...register("tags")} />
                  <p className="text-xs text-muted-foreground">
                    {t("companies:form.fields.tagsHint")}
                  </p>
                </div>
              </div>
              <div className="space-y-1.5">
                <Label htmlFor="company-notes">{t("companies:form.fields.notes")}</Label>
                <textarea
                  id="company-notes"
                  rows={4}
                  className="w-full min-w-0 rounded-md border border-input bg-transparent px-3 py-2 text-sm shadow-xs outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"
                  {...register("notes")}
                />
              </div>
            </div>
          ) : null}

          {failure ? (
            <p role="alert" className="text-sm text-destructive">
              {failure}
            </p>
          ) : null}

          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
              {t("actions.cancel")}
            </Button>
            <Button type="submit" disabled={isSubmitting || mutation.isPending} loading={mutation.isPending}>
              {mutation.isPending
                ? isEdit
                  ? t("companies:form.saving")
                  : t("companies:form.submitting")
                : isEdit
                  ? t("companies:form.saveChanges")
                  : t("companies:form.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
