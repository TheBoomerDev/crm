# API REST

Base: `/api`. Todas las respuestas son JSON. Autenticación por cookie de sesión (web) o `Authorization: Bearer <api_key>` (agentes).

## Convenciones

- **IDs**: string UUIDv7. Nunca ObjectId.
- **Fechas**: ISO-8601 UTC con `Z` (`2026-11-27T09:00:00Z`). Fechas sin hora (`expected_close_date`) en `YYYY-MM-DD`.
- **Decimales**: `value` se transporta como **string** (`"14500.00"`), nunca float.
- **Paginación**: `?limit=50&cursor=<opaque>`; respuesta `{ "items": [...], "next_cursor": "…" | null, "total": 123 }`. `limit` por defecto 50, máximo 200.
- **Orden**: `?sort=-updated_at` (`-` = descendente). Campos permitidos por entidad; cualquier otro → `400`.
- **Filtros de texto**: `?q=acme` busca el término **en cualquier posición** de los campos de texto de la entidad (no está anclado al inicio: `garcia` encuentra `Transportes García`). En contactos incluye nombre, email, teléfono, móvil y nombre de la empresa.
- **Soft delete**: las listas excluyen borrados salvo `?include_archived=true`.
- **Idempotencia**: `Idempotency-Key` solo aparece en la documentación y en la lista CORS de headers permitidos; no hay middleware, extractor ni almacenamiento que lo aplique hoy. Los `POST` no deduplican por ese header. Las operaciones que sí tienen idempotencia propia (por ejemplo, importación por `external_ids.twenty` o merge por par de empresas) se documentan en su sección.
- **Errores** (sobre plano real del backend, `AppError`):

```json
{ "code": "validation_failed", "status": 400, "message": "email inválido" }
```

Algunos errores añaden un `details` opcional con datos que el cliente usaría en otra consulta. Hoy solo lo usa el `409` de email duplicado:

```json
{
  "code": "conflict",
  "status": 409,
  "message": "ya existe un contacto con el email «marta.ruiz@acme.es» (id 019a…)",
  "details": {
    "duplicate": {
      "kind": "contact",
      "id": "019a…",
      "email": "marta.ruiz@acme.es",
      "company_id": "019a…",
      "company_name": "Acme Iberia SL"
    }
  }
}
```

`details` es opcional por diseño: un cliente no puede exigirlo. `duplicate.id` es el **contacto**; el enlace a la empresa usa `duplicate.company_id`, nunca `duplicate.id`.

El `request_id` viaja en la cabecera `x-request-id`, no en el cuerpo, para que un error no dependa de que el cliente lea el body.

| HTTP | `code` |
|---|---|
| 400 | `validation_failed`, `invalid_cursor`, `invalid_sort` |
| 401 | `unauthenticated`, `token_expired`, `invalid_api_key` |
| 403 | `forbidden`, `insufficient_scope`, `do_not_contact` |
| 404 | `not_found` |
| 409 | `conflict` (email/dominio duplicado), `already_exists` |
| 422 | `rule_violation` (p. ej. `lost` sin motivo) |
| 429 | `rate_limited` (con `Retry-After`) |
| 500 | `internal_error` |

`do_not_contact` (403) solo se aplica al **crear una acción** (`POST /api/activities` con `kind=task`). Registrar una interacción ya ocurrida con ese contacto sí se permite: el histórico no puede ocultar hechos pasados.

## Autenticación

| Método | Ruta | Descripción |
|---|---|---|
| POST | `/api/auth/login` | `{email, password}` → `Set-Cookie: crm_access` + `{user}` |
| POST | `/api/auth/refresh` | Rota refresh (cookie) y emite access nuevo |
| POST | `/api/auth/logout` | Revoca la sesión actual |
| GET | `/api/auth/me` | Usuario, rol, locale, preferencias |
| POST | `/api/auth/change-password` | `{current_password, new_password}`; invalida otras sesiones |
| PATCH | `/api/auth/me` | `{name?, locale?, theme?}` |

Login fallido: `401 {"error":{"code":"unauthenticated","message":"Credenciales incorrectas"}}` — mismo mensaje para email inexistente y contraseña errónea.

**Alcance del logout**: `POST /api/auth/logout` revoca el *refresh token* en servidor y borra ambas cookies. El access token ya emitido sigue siendo válido hasta su expiración (15 min) porque es un JWT sin estado; un cliente que conserve una copia del token mantiene acceso durante ese margen. Es el compromiso habitual de JWT de vida corta. Para corte inmediato existe `POST /api/auth/change-password`, que sube `token_version` e invalida **todos** los tokens emitidos.

## Usuarios (solo `admin`)

| Método | Ruta | Descripción |
|---|---|---|
| GET | `/api/users` | Lista; `?q=&active=` |
| POST | `/api/users` | `{email, name, role, kind?, password?}`; `kind` es `human` (default) o `agent`; los agentes usan rol `member` y no llevan contraseña. Sin contraseña en una cuenta humana, se entrega una temporal una sola vez. |
| PATCH | `/api/users/:id` | `{name?, role?, locale?, active?}`; desactivar un agente revoca sus keys activas |
| POST | `/api/users/:id/reset-password` | Devuelve contraseña temporal **una vez** |
| GET | `/api/api-keys` | Propias; admin ve todas |
| POST | `/api/api-keys` | `{name, scopes:["read","write"]}` → `{key:"crm_live_…"}` una sola vez |
| DELETE | `/api/api-keys/:id` | Revoca |
| GET | `/api/users/:id/api-keys` | Lista los metadatos de las keys de un agente (solo admin) |
| POST | `/api/users/:id/api-keys` | `{name, scopes}`; emite una key atribuida al agente, con secreto visible una vez (solo admin) |

## Empresas

| Método | Ruta | Descripción |
|---|---|---|
| GET | `/api/companies` | Filtros: `q, relationship, business_line_id, owner_id, tag, include_archived, sort, cursor, limit` |
| POST | `/api/companies` | `{name, domain?, relationship?, business_line_ids?, owner_id?, …}` |
| GET | `/api/companies/:id` | Ficha con `counts` y `next_action` |
| PATCH | `/api/companies/:id` | Parcial; `domain` se renormaliza |
| DELETE | `/api/companies/:id` | Soft delete |
| POST | `/api/companies/:id/restore` | Restaura |
| GET | `/api/companies/:id/timeline` | Actividades + events, descendente, paginado |
| POST | `/api/companies/merge` | `{winner_id, loser_id, keep_notes?}` |

```bash
curl -s localhost:8090/api/companies \
  -H "Authorization: Bearer $CRM_API_KEY" \
  -G --data-urlencode "q=acme" --data-urlencode "relationship=prospect"
```

## Contactos

Orden de la lista: `name`, `job_title`, `company_id`, `email`, `status`, `phone`, `updated_at` y `created_at`; el prefijo `-` invierte el orden. La paginación por cursor conserva el campo y la dirección seleccionados.

| Método | Ruta | Descripción |
|---|---|---|
| GET | `/api/contacts` | Filtros: `q, company_id, status, role_in_company, owner_id, sort, cursor` |
| POST | `/api/contacts` | `{first_name, last_name, email?, company_id?, …}` |
| GET | `/api/contacts/:id` | Ficha con empresa y timeline resumido |
| PATCH | `/api/contacts/:id` | Parcial |
| DELETE | `/api/contacts/:id` | Soft delete |
| POST | `/api/contacts/:id/restore` | Restaura |
| GET | `/api/contacts/:id/timeline` | Actividades del contacto |

### Timeline de empresa y contacto

Ambas rutas devuelven la misma forma y **solo actividades**: interacciones ya
ocurridas y acciones (tareas) en cualquier estado, sin duplicar la actividad
cuando tiene varios contactos.

```json
{
  "items": [
    { "id": "…", "kind": "task", "type": "email", "title": "Enviar propuesta",
      "summary": null, "at": "2026-11-26T09:00:00Z", "status": "open",
      "priority": "high",
      "company": { "id": "…", "name": "Acme Iberia" },
      "contacts": [{ "id": "…", "full_name": "Marta Ruiz" }] }
  ],
  "next_cursor": "…",
  "total": 42
}
```

- `at` es la **fecha efectiva**: `due_at` en tareas y `occurred_at` en
  interacciones. La lista va descendente por ese instante y desempata por `_id`.
- `GET /api/companies/:id/timeline` filtra por `activities.company_id`; la del
  contacto, por `contact_ids`. Una actividad con dos contactos es **una** fila.
- `?limit=&cursor=`: el cursor es opaco (el mismo de `/api/activities`); `total`
  cuenta las filas del filtro, no las de la página.

## Líneas de negocio

| Método | Ruta | Descripción |
|---|---|---|
| GET | `/api/business-lines` | `?include_inactive=true` |
| POST | `/api/business-lines` | `{name, color?, description?}` |
| PATCH | `/api/business-lines/:id` | Incluye `active` y `position` |
| DELETE | `/api/business-lines/:id` | Solo si no tiene deals ni empresas; si no, `422` con la lista de uso |

## Oportunidades y pipeline

| Método | Ruta | Descripción |
|---|---|---|
| GET | `/api/deals` | `?stage=&business_line_id=&company_id=&owner_id=&q=&sort=` |
| POST | `/api/deals` | `{title, company_id, business_line_id, stage?, value?, currency?, …}` |
| GET | `/api/deals/:id` | Ficha + actividades + stage history |
| PATCH | `/api/deals/:id` | Campos editables; cambiar `stage` exige `note` opcional y registra `event` |
| POST | `/api/deals/:id/close` | `{result:"won"|"lost", lost_reason?}` |
| GET | `/api/pipeline` | `?business_line_id=&owner_id=` → `{columns:[{stage,count,value_by_currency,items:[…]}]}` |

## Actividades (interacciones y acciones)

Notas de contrato:
- La lista **no acepta `q`**: `ActivityFilters` es cerrado y no hay índice de texto sobre `activities`. Para texto libre se filtra en el cliente; para acotar, `company_id`/`contact_id`/rango de fechas.
- `POST /api/activities` devuelve la fila de lista (`ActivitySummary`) y cabecera `Location`; los campos solo-de-ficha (`completion_outcome`, `cancellation_reason`, `links`, `previous_due_at`, `remind_at`, `created_by`, `external_ids`) llegan en `GET /api/activities/:id`, junto a la empresa, los contactos y los últimos 20 eventos.
- `POST /:id/complete` acepta `{outcome?, next_action?}`: el nombre es `outcome`, no `completion_outcome`.
- `POST /:id/cancel` exige `{reason}` no vacío: sin campo → 400, en blanco → 422 `rule_violation`.

| Método | Ruta | Descripción |
|---|---|---|
| GET | `/api/activities` | `?kind=&status=&type=&from=&to=&company_id=&contact_id=&deal_id=&owner_id=&sort=due_at` |
| POST | `/api/activities` | Crea interacción (`occurred_at`) o acción (`due_at`) |
| GET | `/api/activities/:id` | Detalle |
| PATCH | `/api/activities/:id` | Parcial, con validación de invariantes |
| POST | `/api/activities/:id/complete` | `{outcome?, next_action?}`; `next_action` crea la siguiente encadenada |
| POST | `/api/activities/:id/reschedule` | `{due_at, reason?}`; incrementa `rescheduled_count` |
| POST | `/api/activities/:id/cancel` | `{reason}` obligatorio |
| DELETE | `/api/activities/:id` | Soft delete (solo interacciones o acciones canceladas) |

```bash
# Registrar una llamada
curl -s -X POST localhost:8090/api/activities \
  -H "Authorization: Bearer $CRM_API_KEY" -H 'Content-Type: application/json' \
  -d '{"kind":"interaction","type":"call","title":"Llamada con Marta",
       "occurred_at":"2026-11-26T10:30:00Z","company_id":"<id>",
       "contact_ids":["<id>"],"summary":"Pide descuento 5%","outcome":"positive"}'
```

## Calendario y próximas acciones (solo lectura)

**Los días son locales, no UTC.** El servidor agrupa con `CRM_TIMEZONE` (por defecto `Europe/Madrid`): una tarea a las 23:30 UTC del 26 pertenece al **27** y su `bucket` es `tomorrow`. Agrupar en UTC la habría puesto en «Hoy» con fecha de mañana. `from`/`to` aceptan `YYYY-MM-DD` (día local); si llega un ISO completo se interpreta como instante y se lleva a esa zona.

| Método | Ruta | Descripción |
|---|---|---|
| GET | `/api/calendar` | `?month=2026-11` **o** `?from=&to=` → días con eventos (acciones, interacciones, recordatorios) |
| GET | `/api/next-actions` | `?limit=50&horizon_days=30&owner_id=&business_line_id=&include_overdue=true` |

`/api/calendar` respuesta:

```json
{
  "range": { "from": "2026-11-01", "to": "2026-11-30" },
  "days": {
    "2026-11-26": [
      { "id": "…", "kind": "task", "type": "email", "title": "Enviar propuesta",
        "at": "2026-11-26T09:00:00Z", "status": "open", "priority": "high",
        "company": { "id": "…", "name": "Acme Iberia" } }
    ]
  },
  "counters": { "open": 12, "overdue": 3, "done_this_month": 41 }
}
```

`/api/next-actions` respuesta: `[{...activity, company, contact, overdue_days, bucket:"overdue|today|tomorrow|this_week|later"}]` ordenado por `due_at` ascendente y `priority` como desempate.

## Importación

Implementado (F9 / docs/IMPORTACION.md §4). **Todas las rutas exigen
`RequireAdmin`**: un `member` recibe `403 forbidden`.

| Método | Ruta | Descripción |
|---|---|---|
| GET | `/api/imports/twenty/status` | `{configured, connected, base_url, entities[], last_job}`; no escribe |
| POST | `/api/imports/twenty/preview` | Recorre y matchea; **no escribe** ni crea job (`dry_run: true`) |
| POST | `/api/imports/twenty/run` | Importa y deja un `import_jobs` durable (`id` = job) |
| GET | `/api/imports/jobs/:id` | Informe del job: contadores, `issues` por fila, `created_ids` |

Cuerpo de `preview` y `run`:

```json
{ "entities": ["companies", "contacts", "deals", "tasks", "notes", "timeline"],
  "policy": "skip | update_empty | overwrite",
  "limit_per_entity": 500,
  "deal_business_lines": { "tw-opportunity-id": "rutas" },
  "deal_business_line_default": "software" }
```

`policy` por defecto `skip`; `limit_per_entity` es opcional. La deduplicación va
por `external_ids.twenty`, después dominio (empresas) o email (contactos).

`deal_business_lines` (mapa `id de oportunidad en Twenty → slug`) y
`deal_business_line_default` son opcionales y **solo** afectan a `deals`:
permiten resolver `deals.business_line_id`, que Twenty no aporta, contra una
línea de negocio existente y activa. La etapa se traduce con una tabla cerrada
(`NEW`→`new`, `SCREENING`/`MEETING`→`contacted`, `PROPOSAL`→`proposal`,
`CUSTOMER`→`won`); cualquier otra etapa, un slug inexistente o una empresa no
importada dejan una incidencia por fila con código estable
(`deal_stage_unmapped`, `deal_business_line_unknown`, `deal_company_unresolved`)
y no escriben ese deal. Sin mapa ni default, `deals` sigue **bloqueada a
propósito**: el informe devuelve `blocked` con `deal_business_line_unmapped` y no
se escribe nada. La reimportación es idempotente por `external_ids.twenty`.

`tasks`, `notes` y `timeline` se materializan en `activities` con las invariantes
del dominio de actividades: tareas con `due_at` y estado `open`/`done`; notas y
eventos de timeline como interacciones (`type=note` / `type=other`) fechadas con
su fecha de origen, de modo que el histórico no genera pendientes. Una fila sin
los campos que el modelo exige deja una incidencia por fila
(`task_due_at_missing`, `task_company_unresolved`, `note_company_unresolved`,
`timeline_target_unresolved`) y no se escribe.

La configuración del origen vive en el entorno del servidor
(`CRM_TWENTY_BASE_URL`, `CRM_TWENTY_API_KEY`), **no** en el cuerpo de la petición:
la clave nunca viaja al cliente ni se persiste. Del origen solo se guarda el host.

Pendiente (no implementado todavía): CSV, HubSpot, Mailchimp, historial
paginado (`GET /api/imports`) y reversión (`POST /api/imports/:id/revert`). No
los llames: devolverán `404`.

## Sistema

| Método | Ruta | Descripción |
|---|---|---|
| GET | `/health` | `{status, mongo, version, uptime_s}`; `503` si Mongo no responde |
| GET | `/api/meta` | Versión, locale por defecto, contadores globales (para el shell de la UI) |
| GET | `/api/openapi.json` | OpenAPI 3.1 generado con `utoipa` (útil para agentes) |

## Rate limits

- Login: 5 intentos / 15 min por IP+email.
- API con API key: 600 req/min por key.
- Importaciones: 1 job concurrente por usuario.

## Notas de contrato

1. Ningún endpoint devuelve `password_hash`, `key_hash`, `refresh_hash` ni `token_version`.
2. `PATCH` con campo desconocido → `400` (no se ignoran campos en silencio: evita typos que pierden datos).
3. Los cambios de etapa, completados y cancelaciones **siempre** generan un `event`.
4. `DELETE` nunca borra físicamente desde HTTP.
