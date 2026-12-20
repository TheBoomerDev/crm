# Modelo de datos

MongoDB 7, base `crm`. Todos los documentos comparten:

- `_id`: **string UUIDv7** (generado en la app; ordenable por tiempo, JSON limpio).
- `created_at`, `updated_at`: `bson::DateTime` (UTC).
- `created_by`, `updated_by`: `_id` de usuario (o usuario de servicio del agente).
- `deleted_at`: `null` o fecha (soft delete).

Nomenclatura: `snake_case` en Mongo **y** en la API. No se traduce entre capas.

## Colecciones

```
users               sesiones y credenciales
sessions
api_keys
companies           empresas
contacts            personas / empleados
business_lines      catálogo de líneas de negocio
deals               oportunidades (leads cualificados)
activities          interacciones (kind=interaction) y acciones (kind=task)
events              append-only: cambios de etapa, auditoría
import_jobs         ejecuciones de importación
schema_migrations   versión de esquema aplicada
```

## 1. `companies`

```json
{
  "_id": "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10",
  "name": "Acme Iberia SL",
  "legal_name": "Acme Iberia Sociedad Limitada",
  "domain": "acme.es",
  "website": "https://acme.es",
  "industry": "Logística",
  "size": "51-200",
  "country": "ES",
  "city": "Valencia",
  "address": "C/ Mayor 12",
  "postal_code": "46001",
  "phone": "+34960000000",
  "relationship": "prospect",
  "business_line_ids": ["…"],
  "primary_business_line_id": "…",
  "owner_id": "…",
  "source": "manual",
  "tags": ["feria-2026", "inbound"],
  "notes": "Contacto vía feria. Interesados en módulo de rutas.",
  "external_ids": { "twenty": "abc-123", "hubspot": "987654321" },
  "merged_into": null,
  "created_at": "2026-11-20T09:00:00Z",
  "updated_at": "2026-11-25T16:31:00Z",
  "created_by": "…",
  "updated_by": "…",
  "deleted_at": null
}
```

`relationship` ∈ `prospect · client · past · partner · other`. Es el **estado relacional**; el estado comercial fino vive en `deals.stage`.

`domain` se normaliza (host, minúsculas, sin `www.`, sin path) y es **único entre no borrados** cuando existe.

## 2. `contacts`

```json
{
  "_id": "…",
  "first_name": "Marta",
  "last_name": "Ruiz",
  "full_name": "Marta Ruiz",
  "email": "marta.ruiz@acme.es",
  "email_raw": "Marta.Ruiz@Acme.es",
  "emails_secondary": ["m.ruiz@acme.es"],
  "phone": "+34600111222",
  "mobile": null,
  "job_title": "Directora de Operaciones",
  "company_id": "…",
  "role_in_company": "decision_maker",
  "is_primary": true,
  "linkedin": "https://www.linkedin.com/in/…",
  "locale": "es",
  "status": "active",
  "consent": null,
  "tags": ["operaciones"],
  "notes": "Prefiere llamadas por la mañana.",
  "source": "twenty",
  "external_ids": { "twenty": "person-xyz" },
  "created_at": "…", "updated_at": "…",
  "created_by": "…", "updated_by": "…", "deleted_at": null
}
```

- `email` normalizado (trim + minúsculas) y **único entre no borrados** cuando existe.
- `company_id` puede ser `null` (contacto huérfano, típico de Mailchimp).
- `status` ∈ `active · left · do_not_contact`.
- `role_in_company` ∈ `decision_maker · champion · influencer · gatekeeper · user · other`.
- `is_primary` es **informativo, no exclusivo**: varios contactos de la misma empresa pueden estar marcados. La UI muestra el primero; el servicio no lo impone.
- `consent` ∈ `null | { "marketing": true|false, "source": "mailchimp", "at": "…" }`.

## 3. `business_lines`

```json
{
  "_id": "…",
  "name": "Rutas y optimización",
  "slug": "rutas",
  "color": "#0ea5e9",
  "position": 10,
  "active": true,
  "description": "Software de planificación de rutas.",
  "created_at": "…", "updated_at": "…"
}
```

Seed inicial: tres líneas genéricas (`Software`, `Consultoría`, `Mantenimiento`), editables. Nombres únicos (case-insensitive). Desactivar, no borrar, si tienen `deals` o `companies` asociadas.

## 4. `deals`

```json
{
  "_id": "…",
  "title": "Implantación rutas Valencia",
  "company_id": "…",
  "business_line_id": "…",
  "stage": "qualified",
  "value": 14500.00,
  "currency": "EUR",
  "probability": 55,
  "expected_close_date": "2026-12-20",
  "owner_id": "…",
  "primary_contact_id": "…",
  "source": "referral",
  "external_ids": { "twenty": "tw-opportunity-1" },
  "lost_reason": null,
  "closed_at": null,
  "notes": "Necesitan integración con su TMS.",
  "created_at": "…", "updated_at": "…",
  "created_by": "…", "updated_by": "…", "deleted_at": null
}
```

- `stage` ∈ `new · contacted · qualified · proposal · won · lost`.
- `value` se guarda como `Decimal128` (`bson::Decimal128`) para no perder céntimos; la API lo expone como string decimal ("14500.00") para evitar flotantes.
- Probabilidad sugerida por etapa (20/40/60/80/100/0) si no se envía.
- `lost_reason` obligatorio al entrar en `lost`.
- `closed_at` se fija al entrar en `won`/`lost` y se limpia si se reabre.
- `external_ids.<source>` es la clave de idempotencia de la importación (un deal
  importado de Twenty guarda el id de la oportunidad y una segunda pasada lo
  matchea en vez de duplicarlo); un alta manual lo deja vacío.

## 5. `activities`

Una colección, dos naturalezas.

### Interacción ya ocurrida

```json
{
  "_id": "…",
  "kind": "interaction",
  "type": "call",
  "title": "Llamada con Marta — estado de la propuesta",
  "summary": "Pide descuento del 5 % y facturación trimestral.",
  "outcome": "positive",
  "occurred_at": "2026-11-25T10:30:00Z",
  "due_at": null,
  "status": "done",
  "priority": "normal",
  "company_id": "…",
  "contact_ids": ["…"],
  "deal_id": "…",
  "business_line_id": "…",
  "owner_id": "…",
  "duration_min": 18,
  "links": [{ "label": "Propuesta v3", "url": "https://drive…" }],
  "created_at": "…", "updated_at": "…",
  "created_by": "…", "updated_by": "…", "deleted_at": null
}
```

### Acción pendiente

```json
{
  "_id": "…",
  "kind": "task",
  "type": "email",
  "title": "Enviar propuesta revisada",
  "summary": "Incluir descuento 5 % y pago trimestral.",
  "status": "open",
  "priority": "high",
  "due_at": "2026-11-27T09:00:00Z",
  "remind_at": "2026-11-27T08:00:00Z",
  "occurred_at": null,
  "company_id": "…",
  "contact_ids": ["…"],
  "deal_id": "…",
  "owner_id": "…",
  "rescheduled_count": 1,
  "previous_due_at": "2026-11-26T09:00:00Z",
  "completed_at": null,
  "completion_outcome": null,
  "created_at": "…", "updated_at": "…",
  "created_by": "…", "updated_by": "…", "deleted_at": null
}
```

- `kind` ∈ `interaction · task`.
- `type` ∈ `call · email · meeting · visit · whatsapp · note · other`.
- `status` ∈ `open · done · cancelled` (tasks); las interacciones nacen `done`.
- `priority` ∈ `low · normal · high`.
- `outcome` ∈ `positive · neutral · negative · no_answer` (interacciones); `completion_outcome` texto libre en tasks.
- Invariantes:
  - `kind=interaction` ⇒ `occurred_at` obligatorio, `due_at` nulo, `status=done`.
  - `kind=task` ⇒ `due_at` obligatorio, `occurred_at` nulo.
  - `status=cancelled` ⇒ `cancellation_reason` no vacío.
  - `contact_ids` deben existir y no estar borrados (validación en servicio).

## 6. `users`

```json
{
  "_id": "…",
  "email": "admin@example.com",
  "name": "Admin",
  "password_hash": "$argon2id$v=19$m=19456,t=2,p=1$…",
  "role": "admin",
  "locale": "es",
  "theme": "system",
  "active": true,
  "must_change_password": false,
  "last_login_at": "2026-11-26T07:40:00Z",
  "token_version": 3,
  "created_at": "…", "updated_at": "…"
}
```

`token_version` se incrementa al cambiar contraseña o al desactivar: invalida todos los access/refresh emitidos.

## 7. `sessions`

```json
{
  "_id": "…",
  "user_id": "…",
  "refresh_hash": "sha256-hex",
  "user_agent": "…",
  "ip": "…",
  "expires_at": "…",
  "revoked_at": null,
  "created_at": "…"
}
```

Índice **TLL** sobre `expires_at` (`expireAfterSeconds: 0`) para que Mongo limpie sesiones caducadas.

## 8. `api_keys`

```json
{
  "_id": "…",
  "name": "Hermes agent",
  "prefix": "crm_live_a1b2c3",
  "key_hash": "sha256-hex",
  "scopes": ["read", "write"],
  "user_id": "…",
  "created_by": "…",
  "last_used_at": null,
  "revoked_at": null,
  "created_at": "…"
}
```

El secreto completo se muestra **una vez** al crearla. En BD solo `prefix` (buscable) y `key_hash`.

## 9. `events` (append-only)

```json
{
  "_id": "…",
  "entity_type": "deal",
  "entity_id": "…",
  "action": "stage_changed",
  "from": "qualified",
  "to": "proposal",
  "actor_id": "…",
  "actor_kind": "user",
  "meta": { "note": "Enviada por email" },
  "at": "2026-11-26T08:12:00Z"
}
```

Acciones previstas: `created`, `updated`, `stage_changed`, `completed`, `cancelled`, `merged`, `imported`, `login`, `password_changed`. Nunca se actualiza ni se borra.

## 10. `import_jobs`

```json
{
  "_id": "…",
  "source": "twenty",
  "status": "completed",
  "started_at": "…",
  "finished_at": "…",
  "created_by": "…",
  "config": { "base_url": "http://localhost:3000", "entities": ["companies","people","opportunities"] },
  "stats": { "companies_created": 120, "companies_updated": 4, "contacts_created": 310, "skipped": 12, "errors": 2 },
  "created_ids": { "companies": ["…"], "contacts": ["…"], "deals": ["…"] },
  "errors": [{ "row": 14, "entity": "contacts", "reason": "email inválido", "raw": "…" }]
}
```

`created_ids` habilita la reversión de un job (solo borra lo que ese job creó).

## 11. Índices (creados por `ensure_indexes`)

```js
// companies
{ domain: 1 }                         unique, partial: { domain: {$type:"string"}, deleted_at: null }
{ name: "text", notes: "text" }
{ relationship: 1, updated_at: -1 }
{ business_line_ids: 1 }
{ owner_id: 1, updated_at: -1 }
{ tags: 1 }
{ domain: 1 }                         orden cursor por dominio
{ tags.0: 1 }                         orden cursor por primera etiqueta

// contacts
{ email: 1 }                          unique, partial: { email: {$type:"string"}, deleted_at: null }
{ company_id: 1, status: 1 }
{ full_name: "text", notes: "text" }
{ owner_id: 1, updated_at: -1 }
{ external_ids.twenty: 1 }            sparse
{ full_name: 1, _id: 1 }               orden cursor
{ job_title: 1, _id: 1 }               orden cursor
{ company_id: 1, _id: 1 }              orden cursor
{ email: 1, _id: 1 }                   orden cursor
{ status: 1, _id: 1 }                  orden cursor
{ phone: 1, _id: 1 }                   orden cursor

// activities
{ kind: 1, status: 1, due_at: 1 }
{ due_at: 1, status: 1 }
{ occurred_at: -1 }
{ company_id: 1, occurred_at: -1 }
{ contact_ids: 1, occurred_at: -1 }
{ owner_id: 1, kind: 1, status: 1, due_at: 1 }
{ title: "text", summary: "text" }

// deals
{ company_id: 1, stage: 1 }
{ business_line_id: 1, stage: 1 }
{ stage: 1, expected_close_date: 1 }
{ owner_id: 1, updated_at: -1 }
{ external_ids.twenty: 1 }            sparse

// users / sessions / api_keys
{ email: 1 } unique
{ user_id: 1, revoked_at: 1 }
{ expires_at: 1 } TTL 0
{ prefix: 1 } unique

// events
{ entity_type: 1, entity_id: 1, at: -1 }
{ at: -1 }

// import_jobs
{ status: 1, started_at: -1 }
```

Índice de texto: Mongo permite **un** índice de texto por colección; los `$text` se limitan a los campos listados. Los tres índices de texto usan `default_language: "none"` (sin stemming) porque la cartera mezcla español e inglés y un stemmer fijo degradaría el otro idioma. Para búsqueda por prefijo en UI se usa regex anclada sobre campo indexado (`^term`), no `$text`.

## 12. Deduplicación

| Entidad | Clave primaria de dedupe | Clave secundaria |
|---|---|---|
| Empresa | `domain` normalizado | `external_ids.<source>` |
| Contacto | `email` normalizado | `external_ids.<source>` |
| Oportunidad | `external_ids.<source>` | `(company_id, business_line_id, title)` |
| Actividad | `external_ids.<source>` | `(kind, type, due_at/occurred_at, company_id, title)` |

Política por defecto en importación: **skip** (no sobrescribir). Opciones: `skip · update_empty · overwrite`. Nunca borra.

## 13. Derivaciones (no almacenadas)

- "Empresa sin seguimiento": tiene `relationship=prospect` o deals abiertos y ninguna `activity` tipo `task` con `status=open`.
- "Lead frío": deal abierto sin actividad en los últimos 30 días.
- "Próxima acción" de una empresa: la `task` abierta con `due_at` mínimo.
- Contadores del pipeline: agregación por `stage` y `business_line_id`.

Se calculan en consulta; si el rendimiento lo exige, se materializan en una vista/colección `company_stats` reconstruible.
