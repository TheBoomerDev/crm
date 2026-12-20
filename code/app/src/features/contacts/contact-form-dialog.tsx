import { zodResolver } from "@hookform/resolvers/zod"
import * as React from "react"
import { useForm } from "react-hook-form"
import { useTranslation } from "react-i18next"
import { Link } from "react-router-dom"
import { z } from "zod"

import { Button } from "@/components/ui/button"
import { CompanyPicker, type CompanyChoice } from "@/components/company-picker"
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
import type { CreateContactInput, UpdateContactInput } from "@/features/contacts/api"
import {
  CONTACT_ROLES,
  CONTACT_STATUSES,
  type ContactCompany,
  type ContactDetail,
  type ContactStatus,
  type RoleInCompany,
} from "@/features/contacts/types"
import {
  duplicateCompanyFrom,
  useCreateContact,
  useUpdateContact,
} from "@/features/contacts/use-contacts"
import { useToast } from "@/hooks/use-toast"
import { ApiError } from "@/lib/api"

/**
 * Formato de email: una sola `@`, un punto en el dominio y sin espacios. El
 * backend normaliza a minúsculas y valida con más detalle; esto evita el viaje
 * inútil y da el error junto al campo.
 */
const EMAIL_PATTERN = /^[^\s@]+@[^\s@]+\.[^\s@]{2,}$/

const contactSchema = z.object({
  first_name: z
    .string()
    .trim()
    .min(1, "contacts:form.errors.firstNameRequired")
    .max(80, "contacts:form.errors.firstNameTooLong"),
  last_name: z
    .string()
    .trim()
    .min(1, "contacts:form.errors.lastNameRequired")
    .max(120, "contacts:form.errors.lastNameTooLong"),
  email: z
    .string()
    .trim()
    .min(1, "contacts:form.errors.emailRequired")
    .max(254, "contacts:form.errors.emailTooLong")
    .refine((value) => EMAIL_PATTERN.test(value), "contacts:form.errors.emailInvalid"),
  job_title: z.string().max(120, "contacts:form.errors.jobTitleTooLong"),
  phone: z.string().max(40, "contacts:form.errors.phoneTooLong"),
  mobile: z.string().max(40, "contacts:form.errors.phoneTooLong"),
  emails_secondary: z
    .string()
    .max(5000, "contacts:form.errors.secondaryEmailsTooLong")
    .refine(
      (value) =>
        value
          .split(/[\n,;]/)
          .map((email) => email.trim())
          .filter(Boolean)
          .every((email) => email.length <= 254 && EMAIL_PATTERN.test(email)),
      "contacts:form.errors.secondaryEmailInvalid"
    ),
  linkedin: z.string().max(255, "contacts:form.errors.linkedinTooLong"),
  role_in_company: z.union([z.literal(""), z.enum(CONTACT_ROLES)]),
  status: z.enum(CONTACT_STATUSES),
})

type ContactFormValues = {
  first_name: string
  last_name: string
  email: string
  job_title: string
  phone: string
  mobile: string
  emails_secondary: string
  linkedin: string
  role_in_company: RoleInCompany | ""
  status: ContactStatus
}

/** Campos de la ficha que rellena el formulario en modo edición. */
export type EditableContact = Pick<
  ContactDetail,
  | "id"
  | "first_name"
  | "last_name"
  | "email"
  | "job_title"
  | "phone"
  | "mobile"
  | "emails_secondary"
  | "linkedin"
  | "role_in_company"
  | "status"
  | "company"
  | "company_id"
>

type ContactFormDialogProps = {
  open: boolean
  onOpenChange: (open: boolean) => void
  onCreated?: (contact: ContactDetail) => void
  /** Con un contacto, el mismo diálogo edita (`PATCH`) en vez de crear. */
  contact?: EditableContact
  onUpdated?: (contact: ContactDetail) => void
  /** Empresa que se preselecciona al abrir el diálogo desde su ficha. */
  initialCompany?: CompanyChoice
}

function initialCompanyForContact(
  contact?: EditableContact,
  fallback: CompanyChoice = null
): CompanyChoice {
  if (contact?.company) return { id: contact.company.id, name: contact.company.name }
  if (contact?.company_id) return { id: contact.company_id, name: contact.company_id }
  return fallback
}

/**
 * Alta y edición de contacto: react-hook-form + zod con el mismo shape que
 * acepta la API. El email se envía ya normalizado (minúsculas y sin espacios
 * exteriores) porque es la clave de deduplicación del backend; si choca con
 * otro contacto, el `409` se explica y, cuando el cuerpo trae la empresa del
 * duplicado, se enlaza para resolverlo sin buscar a mano.
 */
export function ContactFormDialog({
  open,
  onOpenChange,
  onCreated,
  contact,
  onUpdated,
  initialCompany: presetCompany = null,
}: ContactFormDialogProps) {
  const { t } = useTranslation()
  const { toast } = useToast()
  const create = useCreateContact()
  const update = useUpdateContact(contact?.id ?? "")
  const { reset: resetCreate } = create
  const { reset: resetUpdate } = update
  const isEdit = Boolean(contact)
  const presetCompanyId = presetCompany?.id ?? null
  const presetCompanyName = presetCompany?.name ?? null

  const [company, setCompany] = React.useState<CompanyChoice>(() =>
    initialCompanyForContact(contact, presetCompany)
  )

  const {
    register,
    handleSubmit,
    reset,
    formState: { errors, isSubmitting },
  } = useForm<ContactFormValues>({
    resolver: zodResolver(contactSchema),
    defaultValues: {
      first_name: "",
      last_name: "",
      email: "",
      job_title: "",
      phone: "",
      mobile: "",
      emails_secondary: "",
      linkedin: "",
      role_in_company: "",
      status: "active",
    },
  })

  // Cada apertura empieza limpia: sin valores ni errores de la vez anterior.
  React.useEffect(() => {
    if (!open) return
    reset({
      first_name: contact?.first_name ?? "",
      last_name: contact?.last_name ?? "",
      email: contact?.email ?? "",
      job_title: contact?.job_title ?? "",
      phone: contact?.phone ?? "",
      mobile: contact?.mobile ?? "",
      emails_secondary: (contact?.emails_secondary ?? []).join("\n"),
      linkedin: contact?.linkedin ?? "",
      role_in_company: contact?.role_in_company ?? "",
      status: contact?.status ?? "active",
    })
    setCompany(
      initialCompanyForContact(
        contact,
        presetCompanyId
          ? { id: presetCompanyId, name: presetCompanyName ?? presetCompanyId }
          : null
      )
    )
    resetCreate()
    if (isEdit) resetUpdate()
  }, [
    open,
    contact,
    isEdit,
    presetCompanyId,
    presetCompanyName,
    reset,
    resetCreate,
    resetUpdate,
  ])

  const mutation = isEdit ? update : create
  const duplicateCompany: ContactCompany | null = duplicateCompanyFrom(mutation.error)

  const failure = mutation.isError
    ? mutation.error instanceof ApiError &&
      (mutation.error.status === 409 || mutation.error.code === "conflict")
      ? t("contacts:form.errors.conflict")
      : isEdit
        ? t("contacts:form.errors.updateFailed")
        : t("contacts:form.errors.generic")
    : null

  const onSubmit = handleSubmit(async (values) => {
    const first_name = values.first_name.trim()
    const last_name = values.last_name.trim()
    const email = values.email.trim().toLowerCase()
    const job_title = values.job_title.trim()
    const phone = values.phone.trim()
    const mobile = values.mobile.trim()
    const emails_secondary = values.emails_secondary
      .split(/[\n,;]/)
      .map((email) => email.trim())
      .filter(Boolean)
    const linkedin = values.linkedin.trim()
    const role_in_company = values.role_in_company || null
    const status = values.status
    const companyId = company?.id ?? null

    if (contact) {
      const payload: UpdateContactInput = {}
      if (first_name !== contact.first_name) payload.first_name = first_name
      if (last_name !== contact.last_name) payload.last_name = last_name
      if (email !== (contact.email ?? "")) payload.email = email
      if ((job_title || null) !== (contact.job_title ?? null)) payload.job_title = job_title || null
      if ((phone || null) !== (contact.phone ?? null)) payload.phone = phone || null
      if ((mobile || null) !== (contact.mobile ?? null)) payload.mobile = mobile || null
      if (
        emails_secondary.length !== contact.emails_secondary.length ||
        emails_secondary.some((email, index) => email !== contact.emails_secondary[index])
      ) {
        payload.emails_secondary = emails_secondary
      }
      if ((linkedin || null) !== (contact.linkedin ?? null)) payload.linkedin = linkedin || null
      if (role_in_company !== (contact.role_in_company ?? null)) {
        payload.role_in_company = role_in_company
      }
      if (companyId !== (contact.company_id ?? null)) payload.company_id = companyId
      if (status !== contact.status) payload.status = status

      if (Object.keys(payload).length === 0) {
        onOpenChange(false)
        return
      }

      try {
        const updated = await update.mutateAsync(payload)
        toast({ title: t("contacts:form.updated", { name: updated.full_name }) })
        onOpenChange(false)
        onUpdated?.(updated)
      } catch {
        // La mutación guarda el error; el diálogo lo pinta bajo los campos.
      }
      return
    }

    const input: CreateContactInput = { first_name, last_name, email, status }
    if (job_title) input.job_title = job_title
    if (phone) input.phone = phone
    if (mobile) input.mobile = mobile
    if (emails_secondary.length > 0) input.emails_secondary = emails_secondary
    if (linkedin) input.linkedin = linkedin
    if (role_in_company) input.role_in_company = role_in_company
    if (companyId) input.company_id = companyId

    try {
      const created = await create.mutateAsync(input)
      toast({ title: t("contacts:form.created", { name: created.full_name }) })
      onOpenChange(false)
      onCreated?.(created)
    } catch {
      // La mutación guarda el error; el diálogo lo pinta bajo los campos.
    }
  })

  const fieldError = (key: keyof ContactFormValues) => {
    const message = errors[key]?.message
    return typeof message === "string" ? t(message) : undefined
  }

  const firstNameError = fieldError("first_name")
  const lastNameError = fieldError("last_name")
  const emailError = fieldError("email")
  const jobTitleError = fieldError("job_title")
  const phoneError = fieldError("phone")
  const mobileError = fieldError("mobile")
  const secondaryEmailsError = fieldError("emails_secondary")
  const linkedinError = fieldError("linkedin")

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={t("actions.close")} className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>
            {isEdit ? t("contacts:form.editTitle") : t("contacts:form.title")}
          </DialogTitle>
          <DialogDescription>
            {isEdit ? t("contacts:form.editDescription") : t("contacts:form.description")}
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={onSubmit} className="space-y-4" noValidate>
          <div className="grid gap-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label htmlFor="contact-first-name">{t("contacts:form.firstNameLabel")}</Label>
              <Input
                id="contact-first-name"
                autoComplete="given-name"
                aria-invalid={firstNameError ? true : undefined}
                aria-describedby={firstNameError ? "contact-first-name-error" : undefined}
                placeholder={t("contacts:form.firstNamePlaceholder")}
                {...register("first_name")}
              />
              {firstNameError ? (
                <p id="contact-first-name-error" className="text-sm text-destructive">
                  {firstNameError}
                </p>
              ) : null}
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="contact-last-name">{t("contacts:form.lastNameLabel")}</Label>
              <Input
                id="contact-last-name"
                autoComplete="family-name"
                aria-invalid={lastNameError ? true : undefined}
                aria-describedby={lastNameError ? "contact-last-name-error" : undefined}
                placeholder={t("contacts:form.lastNamePlaceholder")}
                {...register("last_name")}
              />
              {lastNameError ? (
                <p id="contact-last-name-error" className="text-sm text-destructive">
                  {lastNameError}
                </p>
              ) : null}
            </div>
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="contact-email">{t("contacts:form.emailLabel")}</Label>
            <Input
              id="contact-email"
              type="email"
              inputMode="email"
              autoComplete="email"
              aria-invalid={emailError ? true : undefined}
              aria-describedby={emailError ? "contact-email-error" : undefined}
              placeholder={t("contacts:form.emailPlaceholder")}
              {...register("email")}
            />
            {emailError ? (
              <p id="contact-email-error" className="text-sm text-destructive">
                {emailError}
              </p>
            ) : null}
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="contact-secondary-emails">
              {t("contacts:form.secondaryEmailsLabel")}
              <span className="text-xs font-normal text-muted-foreground">
                {t("contacts:form.optional")}
              </span>
            </Label>
            <textarea
              id="contact-secondary-emails"
              rows={2}
              aria-invalid={secondaryEmailsError ? true : undefined}
              aria-describedby={
                secondaryEmailsError ? "contact-secondary-emails-error" : undefined
              }
              placeholder={t("contacts:form.secondaryEmailsPlaceholder")}
              className="w-full rounded-md border border-input bg-transparent px-3 py-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"
              {...register("emails_secondary")}
            />
            {secondaryEmailsError ? (
              <p id="contact-secondary-emails-error" className="text-sm text-destructive">
                {secondaryEmailsError}
              </p>
            ) : null}
          </div>

          <div className="grid gap-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label htmlFor="contact-job-title">
                {t("contacts:form.jobTitleLabel")}
                <span className="text-xs font-normal text-muted-foreground">
                  {t("contacts:form.optional")}
                </span>
              </Label>
              <Input
                id="contact-job-title"
                autoComplete="organization-title"
                aria-invalid={jobTitleError ? true : undefined}
                aria-describedby={jobTitleError ? "contact-job-title-error" : undefined}
                placeholder={t("contacts:form.jobTitlePlaceholder")}
                {...register("job_title")}
              />
              {jobTitleError ? (
                <p id="contact-job-title-error" className="text-sm text-destructive">
                  {jobTitleError}
                </p>
              ) : null}
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="contact-phone">
                {t("contacts:form.phoneLabel")}
                <span className="text-xs font-normal text-muted-foreground">
                  {t("contacts:form.optional")}
                </span>
              </Label>
              <Input
                id="contact-phone"
                type="tel"
                inputMode="tel"
                autoComplete="tel"
                aria-invalid={phoneError ? true : undefined}
                aria-describedby={phoneError ? "contact-phone-error" : undefined}
                placeholder={t("contacts:form.phonePlaceholder")}
                {...register("phone")}
              />
              {phoneError ? (
                <p id="contact-phone-error" className="text-sm text-destructive">
                  {phoneError}
                </p>
              ) : null}
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="contact-mobile">
                {t("contacts:form.mobileLabel")}
                <span className="text-xs font-normal text-muted-foreground">
                  {t("contacts:form.optional")}
                </span>
              </Label>
              <Input
                id="contact-mobile"
                type="tel"
                inputMode="tel"
                autoComplete="tel-national"
                aria-invalid={mobileError ? true : undefined}
                aria-describedby={mobileError ? "contact-mobile-error" : undefined}
                placeholder={t("contacts:form.mobilePlaceholder")}
                {...register("mobile")}
              />
              {mobileError ? (
                <p id="contact-mobile-error" className="text-sm text-destructive">
                  {mobileError}
                </p>
              ) : null}
            </div>
          </div>

          <CompanyPicker
            id="contact-company"
            label={t("contacts:form.companyLabel")}
            placeholder={t("contacts:form.companyPlaceholder")}
            value={company}
            onChange={setCompany}
          />

          <div className="grid gap-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label htmlFor="contact-role">{t("contacts:form.roleLabel")}</Label>
              <select
                id="contact-role"
                className="h-9 w-full rounded-md border border-input bg-transparent px-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"
                {...register("role_in_company")}
              >
                <option value="">{t("contacts:form.roleEmpty")}</option>
                {CONTACT_ROLES.map((role) => (
                  <option key={role} value={role}>
                    {t(`contacts:role.${role}`)}
                  </option>
                ))}
              </select>
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="contact-status">{t("contacts:form.statusLabel")}</Label>
              <select
                id="contact-status"
                className="h-9 w-full rounded-md border border-input bg-transparent px-2 text-sm shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"
                {...register("status")}
              >
                {CONTACT_STATUSES.map((status) => (
                  <option key={status} value={status}>
                    {t(`contacts:status.${status}`)}
                  </option>
                ))}
              </select>
            </div>
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="contact-linkedin">
              {t("contacts:form.linkedinLabel")}
              <span className="text-xs font-normal text-muted-foreground">
                {t("contacts:form.optional")}
              </span>
            </Label>
            <Input
              id="contact-linkedin"
              inputMode="url"
              autoComplete="url"
              aria-invalid={linkedinError ? true : undefined}
              aria-describedby={linkedinError ? "contact-linkedin-error" : undefined}
              placeholder={t("contacts:form.linkedinPlaceholder")}
              {...register("linkedin")}
            />
            {linkedinError ? (
              <p id="contact-linkedin-error" className="text-sm text-destructive">
                {linkedinError}
              </p>
            ) : null}
          </div>

          {failure ? (
            <div role="alert" className="space-y-1 text-sm text-destructive">
              <p>{failure}</p>
              {duplicateCompany ? (
                <p>
                  <Link
                    to={`/companies/${duplicateCompany.id}`}
                    className="underline underline-offset-4"
                  >
                    {t("contacts:form.errors.conflictCompany", { name: duplicateCompany.name })}
                  </Link>
                </p>
              ) : null}
            </div>
          ) : null}

          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
              {t("actions.cancel")}
            </Button>
            <Button type="submit" disabled={isSubmitting || mutation.isPending} loading={mutation.isPending}>
              {mutation.isPending
                ? isEdit
                  ? t("contacts:form.saving")
                  : t("contacts:form.submitting")
                : isEdit
                  ? t("contacts:form.saveChanges")
                  : t("contacts:form.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
