# SPECS — contrato del backend

Lo que este binario **garantiza**. Si el código no lo cumple, es un bug; si el
código hace algo que no está aquí, falta documentarlo.

Base: `/api`. Todos los endpoints salvo `/health`, `/api/meta` y el login exigen
sesión (cookie `crm_access`) o `Authorization: Bearer <api_key>`.

## Convenciones transversales

```json
{ "code": "validation_failed", "status": 400, "message": "…" }
```

- `details` es **opcional** y solo existe en errores concretos (hoy: `409` de
  email duplicado y `422` de línea de negocio en uso).
- Listas: `{items, next_cursor, total}`; `limit` 1..200 (400 fuera de rango).
- Fechas: ISO-8601 UTC en el cable. **El agrupado por día usa `CRM_TIMEZONE`**.
- Soft delete: `deleted_at`; `include_archived=true` para verlos.
- Idempotencia: `Idempotency-Key` en `POST` (24 h, mismo cuerpo → misma respuesta).

## Códigos de error

| HTTP | `code` | Cuándo |
|---|---|---|
| 400 | `validation_failed`, `invalid_cursor`, `invalid_sort` | cuerpo/query inválidos |
| 401 | `unauthenticated`, `token_expired`, `invalid_api_key` | sin sesión o caducada |
| 403 | `forbidden`, `insufficient_scope`, `do_not_contact` | rol/scope, o contacto marcado |
| 404 | `not_found` | id inexistente **o archivado** |
| 409 | `conflict`, `already_exists` | email/dominio/slug duplicado |
| 422 | `rule_violation` | invariante de negocio (ver abajo) |
| 429 | `rate_limited` | con `Retry-After` |
| 500 | `internal_error` | fallo no clasificable |
| 503 | `service_unavailable` | Mongo no responde |

## Auth (`/api/auth`)

| Método | Ruta | Notas |
|---|---|---|
| POST | `/login` | `{email,password}` → cookies `crm_access`(15 min) + `crm_refresh`; 401 **idéntico** para email inexistente, contraseña mala y usuario desactivado |
| POST | `/refresh` | rota el refresh y revoca el anterior; 401 si no vale |
| POST | `/logout` | revoca el refresh y borra cookies siempre (204) |
| GET | `/me` | usuario de la sesión |
| PATCH | `/me` | `{name, locale, theme}` del propio usuario |
| POST | `/change-password` | exige la actual; sube `token_version` e invalida access previos |

Rate limit de login: 6 fallos → `429` con `Retry-After`, por **email+IP** (los
fallos contra otro email no bloquean al usuario correcto).

## Agregados

### Empresas `/api/companies`
`GET /` (filtros `q`, `relationship`, `tag`, cursor) · `POST /` · `GET|PATCH|DELETE /:id`
· `POST /:id/restore` · `POST /merge` (mueve contactos/deals y archiva el perdedor)
· `GET /:id/timeline` (actividades reales, deduplicadas por actividad).

- `domain` normalizado y único entre no archivadas.
- `relationship` ∈ `prospect · client · past · partner · other`.
- `business_line_ids` referencian el catálogo; `primary_business_line_id` debe
  estar contenido en la lista.

### Contactos `/api/contacts`
`GET /` (`q`, `company_id`, `status`, `role`, cursor) · `POST /` · `GET|PATCH|DELETE /:id`
· `POST /:id/restore` · `GET /:id/timeline`.

- `email` normalizado (trim+minúsculas) y **único entre no borrados**; el `409`
  trae `details.duplicate {kind,id,email,company_id,company_name}` para que la UI
  enlace sin otra consulta.
- `status` ∈ `active · left · do_not_contact`; `is_primary` es informativo (no
  exclusivo).
- `do_not_contact` **bloquea crear acciones** (`task`) con 403; registrar una
  interacción pasada sí se permite.

### Actividades `/api/activities`
`GET /` (`kind,status,type,company_id,contact_id,owner_id,from,to,sort`, cursor)
· `POST /` · `GET|PATCH /:id` · `POST /:id/complete` `{outcome?, next_action?}`
· `POST /:id/reschedule` `{due_at, reason?}` · `POST /:id/cancel` `{reason}`
· `DELETE /:id` (204, solo interacciones o canceladas) · `POST /:id/restore`.

Invariantes (`422 rule_violation` si se rompen):

| Regla | Detalle |
|---|---|
| `kind=interaction` | exige `occurred_at`, prohíbe `due_at`, nace `done` |
| `kind=task` | exige `due_at`, prohíbe `occurred_at`, nace `open` |
| `status=cancelled` | exige `cancellation_reason` no vacío |
| `contact_ids` | deben existir y no estar archivados |
| `kind` | **no editable** por PATCH: se cancela y se crea otra |

Cada transición escribe un `event` (`created|updated|completed|cancelled|rescheduled|chained`).
`complete` con `next_action` crea la encadenada y devuelve `{activity, next}`.
`reschedule` acumula `rescheduled_count` y guarda `previous_due_at`.

La lista **no acepta `q`** (no hay índice de texto): se filtra por entidad y fecha.

### Calendario y próximas acciones
`GET /api/calendar?month=2026-11` **o** `?from=&to=` → 
`{range, days:{fecha:[item]}, counters:{open,overdue,done_this_month}}`.
Días sin eventos no aparecen; canceladas solo con `include_cancelled=true` y
nunca cuentan en los contadores.

`GET /api/next-actions?limit&horizon_days&include_overdue&owner_id&company_id` →
tareas abiertas con `overdue_days` y `bucket` ∈ `overdue · today · tomorrow ·
this_week · later`, orden por vencimiento y prioridad.

Ambos calculan «hoy» con `CRM_TIMEZONE`. Una tarea de las 23:30 UTC del 26 es
del **27** y `bucket=tomorrow`.

### Líneas de negocio `/api/business-lines`
`GET /` (orden `position`, `name`; `include_archived`) · `POST /` · `GET|PATCH /:id`
· `DELETE /:id` · `POST /:id/restore`.

- `slug` único (parcial), generado del nombre si no se envía (`Consultoría TI` →
  `consultoria-ti`); `color` `#rrggbb`.
- Borrar una línea **en uso** → `422` con `details.in_use: [{id,name}]`; no se
  tocan las empresas.

### Usuarios `/api/users` (solo admin) y API keys `/api/api-keys`
Usuarios: alta, reset de contraseña, desactivación, `token_version`. Protegido:
no se puede degradar/borrar al último admin.
API keys: prefijo + hash, scopes `read`/`write`, `last_used_at` con escritura
como máximo una vez por minuto, revocación idempotente.

## Fuera de contrato (hoy)

- `/mcp`: **activo** (Streamable HTTP, API key de usuario `kind=agent`). Sin key
  devuelve `401`; las tools de escritura exigen scope `write`.
- Importadores: solo **Twenty** (`/api/imports/twenty/{status,preview,run}` y
  `/api/imports/jobs/:id`). CSV, HubSpot y Mailchimp no existen.
- La timeline **no** incluye eventos de auditoría: solo actividades (un cursor
  único sobre fecha efectiva no puede intercalar dos colecciones).
