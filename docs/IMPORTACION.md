# Importación y migración desde otros CRM

Objetivo: traer al CRM lo que ya existe en hojas de cálculo, Twenty, HubSpot o Mailchimp **una vez**, de forma repetible, sin duplicar y sin sobrescribir por accidente.

Principio rector: **importar es un trabajo auditable, no un botón mágico**. Cada ejecución produce un `import_job` con contadores, errores por fila y la lista de IDs creados.

## 1. Orden de implementación

| Orden | Fuente | Motivo |
|---|---|---|
| 1 | **CSV genérico** | Cubre cualquier exportación (Airtable, Notion, Excel, nuestro `cargo-crm`). Es el denominador común y valida el pipeline entero |
| 2 | **Twenty** | Lo tenemos en Docker (`twentycrm/twenty:v2.38.1`) y es el CRM más cercano a nuestro modelo |
| 3 | **HubSpot** | Origen habitual de carteras heredadas |
| 4 | **Mailchimp** | Solo aporta personas y consentimiento; útil como enriquecimiento |
| 5 | Pipedrive / Airtable | Diferidos; el diseño los admite sin tocar el núcleo |

## 2. Pipeline común

```
fuente → lector (paginado) → normalizador → matcher (dedupe) → escritor → job report
                                   │
                          email/dominio/fecha/importe normalizados
```

- **Lector**: itera la fuente con paginación y reintentos (3 intentos, backoff). Nunca carga todo en memoria: se procesa por lotes de 100–500.
- **Normalizador**: aplica las reglas de [`MODELO_DATOS.md`](MODELO_DATOS.md#12-deduplicación) (email minúsculas, dominio como host, fechas a UTC, importes a Decimal).
- **Matcher**: busca clave primaria (dominio/email/external_id) y secundaria. Política por defecto `skip`.
- **Escritor**: inserciones/actualizaciones; registra `created_ids` y errores con fila.
- **Report**: `stats` + `errors` + duración; nunca aborta el job entero por una fila mala (salvo error de autenticación o de esquema).

### Políticas de conflicto

| Política | Comportamiento |
|---|---|
| `skip` (por defecto) | Si existe, no toca nada; cuenta como `skipped` |
| `update_empty` | Rellena solo campos vacíos del registro existente |
| `overwrite` | Sobrescribe campos importados (nunca `created_by`, `_id`, notas locales) |

Nunca se borra en una importación. Nunca se pisan `notes` locales.

### Dry run

Toda importación admite `dry_run: true`: recorre, normaliza, matchea y devuelve el mismo informe **sin escribir**. La UI lo usa para la previsualización y el usuario debe confirmar.

### Idempotencia

- `external_ids.<source>` se guarda en cada registro importado.
- Reimportar la misma fuente actualiza por `external_ids` aunque haya cambiado el email.
- La UI avisa si ya existe un job `completed` de la misma fuente en las últimas 24 h.

## 3. CSV genérico

### Formato

Un archivo por entidad, UTF-8, coma, cabecera obligatoria. Plantillas descargables desde la UI:

**`companies.csv`**

```csv
name,domain,industry,country,city,phone,website,relationship,notes,tags
Acme Iberia SL,acme.es,Logística,ES,Valencia,+34960000000,https://acme.es,prospect,Contacto vía feria,feria-2026;inbound
```

**`contacts.csv`**

```csv
first_name,last_name,email,phone,job_title,company_domain,company_name,role_in_company,status,notes
Marta,Ruiz,marta.ruiz@acme.es,+34600111222,Directora de Operaciones,acme.es,Acme Iberia SL,decision_maker,active,Prefiere mañanas
```

**`activities.csv`**

```csv
kind,type,title,summary,occurred_at,due_at,status,priority,company_domain,contact_email,outcome
interaction,call,Llamada con Marta,Pide descuento 5%,2026-11-25T10:30:00Z,,done,normal,acme.es,marta.ruiz@acme.es,positive
task,email,Enviar propuesta revisada,Incluir 5% y trimestral,,2026-11-27T09:00:00Z,open,high,acme.es,marta.ruiz@acme.es,
```

**`deals.csv`**

```csv
title,company_domain,business_line,stage,value,currency,expected_close_date,lost_reason
Implantación rutas Valencia,acme.es,Rutas y optimización,qualified,14500.00,EUR,2026-12-20,
```

### Mapeo

- `POST /api/imports/csv/preview` devuelve cabeceras detectadas + mapeo sugerido (heurística por sinónimos: `email`/`e-mail`/`correo`, `company`/`empresa`/`organización`, `phone`/`teléfono`).
- La UI permite corregir el mapeo columna→campo antes de importar.
- Columnas desconocidas: se ignoran con aviso (no rompen el job). Columnas obligatorias ausentes: error de validación antes de empezar.
- Separador alternativo (`,` `;` `\t`) autodetectado; BOM tolerado; comillas escapadas estándar.

### Resolución de relaciones

1. `company_domain` → busca empresa por dominio.
2. Si no, `company_name` → coincidencia exacta normalizada; si hay ambigüedad, `skipped` con motivo.
3. Sin coincidencia → se crea empresa mínima (`name` = `company_name`) si `create_missing_companies=true` (por defecto `true` en CSV).

## 4. Twenty (self-hosted)

Instancia local: `twentycrm/twenty:v2.38.1`. API documentada: **schema-per-tenant**, `/{rest|graphql}/` con la misma base URL del workspace, autenticación `Authorization: Bearer <api_key>`, paginación por cursor, lotes de 60 y **100 req/min**.

### Endpoints que usaremos

| Entidad Twenty | Ruta | Notas |
|---|---|---|
| Empresas | `GET /rest/companies?limit=60&starting_after=<id>` | `depth=1` si necesitamos relaciones |
| Personas | `GET /rest/people?limit=60&starting_after=<id>` | |
| Oportunidades | `GET /rest/opportunities?limit=60&starting_after=<id>` | |
| Notas | `GET /rest/notes` | Importables como interacciones `type=note` |
| Tareas | `GET /rest/tasks` | Importables como `kind=task` |
| Timeline | `GET /rest/timelineActivities` | Histórico; interacciones, nunca pendientes |
| Vínculos de tarea | `GET /rest/taskTargets` | `taskId` → empresa/persona/oportunidad |
| Vínculos de nota | `GET /rest/noteTargets` | `noteId` → empresa/persona/oportunidad |

Se pide `fields=` explícito para no arrastrar 200 campos por registro.

### Mapeo

| Twenty | CRM | Transformación |
|---|---|---|
| `companies.name` | `companies.name` | — |
| `companies.domainName.primaryLinkUrl` | `companies.domain` | quitar `https://`, `www.`, path |
| `companies.address.addressCity` | `companies.city` | — |
| `companies.address.addressCountry` | `companies.country` | ISO-2 si se puede mapear |
| `companies.id` | `companies.external_ids.twenty` | — |
| `people.name.firstName` / `.lastName` | `contacts.first_name` / `.last_name` | — |
| `people.emails.primaryEmail` | `contacts.email` | normalizar |
| `people.phones.primaryPhoneNumber` | `contacts.phone` | conservar `+` |
| `people.jobTitle` | `contacts.job_title` | — |
| `people.linkedinLink.primaryLinkUrl` | `contacts.linkedin` | — |
| `people.companyId` | `contacts.company_id` | resolver por `external_ids.twenty` de la empresa |
| `people.id` | `contacts.external_ids.twenty` | — |
| `opportunities.name` | `deals.title` | — |
| `opportunities.amount.amountMicros` | `deals.value` | **dividir por 1 000 000**, Decimal128 |
| `opportunities.amount.currencyCode` | `deals.currency` | ISO-4217; nulo → `EUR` |
| `opportunities.stage` | `deals.stage` | tabla cerrada: `NEW`→`new`, `SCREENING`/`MEETING`→`contacted`, `PROPOSAL`→`proposal`, `CUSTOMER`→`won`; el resto, incidencia por fila |
| `opportunities.closeDate` | `deals.expected_close_date` | `YYYY-MM-DD` (se recorta la hora) |
| `opportunities.companyId` | `deals.company_id` | resolver por `external_ids.twenty` de la empresa |
| `opportunities.id` | `deals.external_ids.twenty` | clave de idempotencia |
| `tasks.title` | `activities.title` | — |
| `tasks.bodyV2.markdown` | `activities.summary` | contexto de la tarea |
| `tasks.dueAt` | `activities.due_at` | **obligatorio**: sin fecha la fila no entra |
| `tasks.status` | `activities.status` | tabla cerrada `TODO`→`open`, `DONE`→`done` |
| `taskTargets.targetCompanyId` | `activities.company_id` | resolver por `external_ids.twenty`; sin empresa no se escribe |
| `taskTargets.targetPersonId` | `activities.contact_ids` | solo si la persona está importada; activa la puerta `do_not_contact` |
| `tasks.id` | `activities.external_ids.twenty` | clave de idempotencia |
| `notes.title` | `activities.title` | — |
| `notes.bodyV2.markdown` | `activities.summary` | contexto comercial |
| `notes.createdAt` | `activities.occurred_at` | es contexto fechado, no una llamada |
| `noteTargets.*` | `activities.company_id` / `contact_ids` | resolver por `external_ids.twenty` |
| `notes.id` | `activities.external_ids.twenty` | clave de idempotencia |
| `timelineActivities.happensAt` | `activities.occurred_at` | fecha del evento, **en el pasado** |
| `timelineActivityTypeSnapshot.name` | `activities.summary` | nombre del evento de Twenty |
| `timelineActivityTypeSnapshot.label` | `activities.title` | etiqueta legible del evento |
| `timelineActivities.target*` | `activities.company_id` / `contact_ids` | empresa, persona, oportunidad, nota o tarea enlazada |
| `timelineActivities.id` | `activities.external_ids.twenty` | clave de idempotencia |

**Verificado contra Twenty v2.38.1** (no contra la tabla anterior, que citaba
campos inexistentes): `companies` **no** tiene `employees` ni `industry`, así que
`companies.size`/`companies.industry` se dejan ausentes. La API admite páginas de
hasta **200** filas, ignora silenciosamente `fields=` y devuelve `totalCount`, que
el importador usa como verificación de completitud (si lo leído no coincide,
aborta en vez de truncar).

**`deals` exige mapeo explícito de línea de negocio**: `deals.business_line_id`
es obligatorio y Twenty no aporta una línea de negocio equivalente. El cuerpo de
`preview`/`run` acepta `deal_business_lines` (mapa `id de oportunidad → slug`) y
`deal_business_line_default` (slug para las que no estén en el mapa). Con
cualquiera de los dos, cada oportunidad entra como deal con su empresa resuelta
por `external_ids.twenty`, la línea resuelta por slug **activo** y la etapa de la
tabla de arriba. Sin mapa ni default, la entidad sigue bloqueada con el código
`deal_business_line_unmapped`: elegir una línea por defecto inventaría la
relación comercial. Una fila que no puede entrar (slug inexistente o inactivo,
empresa no importada, etapa desconocida) deja una incidencia con código estable
(`deal_business_line_unknown`, `deal_company_unresolved`,
`deal_stage_unmapped`) y **no** escribe nada; el resto del lote continúa.

### Actividades: tareas, notas y timeline

`tasks`, `notes` y `timeline` se materializan en la colección `activities`
respetando las invariantes de `ActivityService` (no las del importador):
`kind=task` exige `due_at` y no admite `occurred_at`; `kind=interaction` exige
`occurred_at`, no admite `due_at` y nace `done`.

- **`tasks`** → `kind=task, type=other`. `dueAt` es obligatorio: si falta o es
  ilegible, la fila deja una incidencia (`task_due_at_missing` /
  `task_due_at_invalid`) y **no se escribe**. El estado usa una tabla cerrada
  (`TODO`→`open`, `DONE`→`done`; cualquier otro valor es
  `task_status_unmapped`). La empresa se resuelve por `taskTargets`
  (`targetCompanyId`, o la empresa de la persona/oportunidad enlazada) contra
  `external_ids.twenty` de las empresas del CRM; sin empresa la fila no entra
  (`task_company_unresolved`, equivalente a `deal_company_unresolved`).
- **`notes`** → `kind=interaction, type=note`. `ActivityType::Note` ya existe en
  el modelo, así que una nota se registra como interacción de tipo `note` con
  `occurred_at = notes.createdAt`: no se inventa ningún tipo nuevo ni se
  disfraza de llamada. Si en el futuro el enum dejara de admitir `note`, la
  decisión sería dejarlas fuera con `note_type_unsupported` en vez de falsear
  una interacción. Una nota que apunta a una empresa o persona no importada
  entra como contexto sin empresa con la incidencia `note_company_unresolved`:
  no se pierde el texto.
- **`timeline`** → `kind=interaction, type=other`, con
  `occurred_at = timelineActivities.happensAt` (nunca `now()`), título = etiqueta
  del evento y resumen con el nombre de Twenty (`recordCreated`, `noteLinked`…).
  Es histórico: no crea tareas ni mueve la agenda de hoy. Un evento que no
  apunta a nada importable (`company`, `contact`, `deal`) **no se pierde**: desde
  0.1.4 entra como interacción sin empresa/contacto con el aviso
  `timeline_target_unresolved` (20 casos en la migración real). Antes se
  descartaba; el histórico es contexto y tirarlo empobrece el timeline.

Las tres entidades comparten `limit_per_entity` (limita las filas leídas de la
entidad, no las tablas de vínculo) y la política de conflicto: `skip` no toca
una actividad ya importada; `update_empty`/`overwrite` solo refrescan los campos
descriptivos (`title`, `summary`, `company_id`, `contact_ids`), nunca fechas ni
estados. La idempotencia es `external_ids.twenty` (índice sparse
`activities_external_twenty`): una segunda pasada cuenta `skipped`. La regla
`do_not_contact` se hereda de `ActivityService::create`: frena tareas nuevas con
un contacto bloqueado (`403 do_not_contact` → incidencia de la fila) pero no
impide registrar interacciones pasadas.

### API implementada

| Método | Ruta | Efecto |
|---|---|---|
| GET | `/api/imports/twenty/status` | configuración, conectividad y último job |
| POST | `/api/imports/twenty/preview` | recorre y matchea; no escribe ni crea job |
| POST | `/api/imports/twenty/run` | importa y deja un `import_jobs` durable |
| GET | `/api/imports/jobs/{id}` | informe del job |

Las cuatro exigen `RequireAdmin`. Cuerpo de `preview`/`run`:
`{"entities":["companies","contacts","deals","tasks","notes","timeline"],"policy":"skip|update_empty|overwrite","limit_per_entity":100,"deal_business_lines":{"<id oportunidad Twenty>":"<slug línea>"},"deal_business_line_default":"<slug>"}`.
Los dos campos de línea son opcionales: sin ellos `deals` sigue bloqueada.
La política por defecto es `skip`; `update_empty` solo rellena huecos y
`overwrite` sustituye los campos importados, nunca `notes` ni la autoría. La
reimportación matchea por `external_ids.twenty` y, si falta, por dominio
(empresas) o email (contactos).

**Trampa documentada**: Twenty guarda importes en *micros*. Si se importa sin dividir, los valores salen ×1 000 000. Está en el checklist de verificación del job: comparar un deal conocido contra la UI de Twenty.

**Licencia**: Twenty es AGPL-3.0. Solo consumimos su API por HTTP; no se copia código ni se enlaza la biblioteca.

## 5. HubSpot

Autenticación: **private app token** (`Authorization: Bearer pat-…`) con scopes de lectura `crm.objects.contacts.read`, `crm.objects.companies.read`, `crm.objects.deals.read`.

### Endpoints

| Entidad | Ruta | Paginación |
|---|---|---|
| Contactos | `GET /crm/v3/objects/contacts?limit=100&properties=email,firstname,lastname,phone,jobtitle,company,lifecyclestage,hs_lead_status` | `paging.next.after` |
| Empresas | `GET /crm/v3/objects/companies?limit=100&properties=name,domain,industry,city,country,phone,numberofemployees` | ídem |
| Deals | `GET /crm/v3/objects/deals?limit=100&properties=dealname,amount,dealstage,closedate,hs_currency_code` | ídem |
| Asociaciones deal→company | `GET /crm/v4/objects/deals/{id}/associations/companies` | — |
| Notas | `GET /crm/v3/objects/notes?properties=hs_note_body,hs_timestamp` | ídem |

HubSpot está migrando la superficie a `/crm/objects/{version}/{objectTypeId}` (p. ej. `0-1` contactos, `0-2` empresas). **Encapsular la construcción de la ruta en una sola función** del importador, para cambiar de superficie sin tocar el mapeo.

Límite de private apps: ~100 req / 10 s por cuenta. El lector respeta `429` + `Retry-After`.

### Mapeo

| HubSpot | CRM |
|---|---|
| `company.properties.name` | `companies.name` |
| `company.properties.domain` | `companies.domain` (normalizado) |
| `company.properties.industry` | `companies.industry` |
| `company.properties.city` / `country` | `companies.city` / `country` |
| `company.properties.numberofemployees` | `companies.size` (bucket) |
| `contact.properties.email` | `contacts.email` |
| `contact.properties.firstname` / `lastname` | `contacts.first_name` / `last_name` |
| `contact.properties.phone` | `contacts.phone` |
| `contact.properties.jobtitle` | `contacts.job_title` |
| `contact.properties.company` | solo si no hay asociación → resolver por nombre |
| `contact.lifecyclestage` | `companies.relationship` heurístico (`customer→client`, `opportunity→prospect`, resto `prospect`) — **solo si la empresa no existe** |
| `deal.properties.dealname` | `deals.title` |
| `deal.properties.amount` | `deals.value` (string decimal; HubSpot ya devuelve unidad, no micros) |
| `deal.properties.dealstage` | `deals.stage` vía mapeo configurable (los ids de etapa son internos de cada cuenta: `appSettings` necesario o mapeo manual en UI) |
| `deal.properties.closedate` | `deals.expected_close_date` |
| `deal` asociación `companies` | `deals.company_id` |

**Trampa**: `dealstage` es un identificador opaco por cuenta (`appointmentscheduled`, `closedwon`…). La UI de importación muestra los valores encontrados y permite mapearlos a nuestras 6 etapas. Sin mapeo explícito, los deals entran como `new` y se avisa.

Notas y llamadas (`engagements`/`notes`/`calls`) se importan como `activities` con `type=note|call`, `kind=interaction`, conservando `hs_timestamp` como `occurred_at`.

## 6. Mailchimp

Autenticación: API key (`Authorization: Bearer <key>` o Basic `user:key`). El sufijo de la key indica el datacenter (`us21`), que forma parte de la URL base.

| Dato | Ruta | Notas |
|---|---|---|
| Listas | `GET /3.0/lists` | elegir `list_id` |
| Miembros | `GET /3.0/lists/{list_id}/members?count=1000&offset=0` | paginación por `offset`/`total_items` |
| Etiquetas de miembro | `GET /3.0/lists/{list_id}/members/{subscriber_hash}/tags` | `subscriber_hash` = MD5 del email en minúsculas |

Mapeo:

| Mailchimp | CRM |
|---|---|
| `email_address` | `contacts.email` |
| `merge_fields.FNAME` / `LNAME` | `contacts.first_name` / `last_name` |
| `merge_fields.PHONE` | `contacts.phone` |
| `status` (`subscribed`/`unsubscribed`/`cleaned`/`pending`) | `contacts.consent.marketing` (`subscribed→true`, resto `false`) |
| `tags[].name` | `contacts.tags` + tag `list:<nombre-lista>` |
| `timestamp_opt` | `contacts.consent.at` |
| `id` (member id) | `contacts.external_ids.mailchimp` |

Mailchimp **no tiene empresas**: los contactos entran huérfanos (`company_id: null`), agrupados por tag de lista. Se pueden asignar a empresas después desde la UI (o vía un CSV de enlace `email,company_domain`).

La API nueva de *Audiences (BETA)* (`/audiences/{id}/contacts`) existe pero está marcada como beta inestable: no se usa en el MVP.

## 7. Desde nuestros propios proyectos

| Origen | Camino |
|---|---|
| `grupo2/cargo-crm` (Express + Mongo) | Export a CSV con `mongoexport` + importador CSV; o script `migrations/cargo_crm.rs` que lee la misma instancia de Mongo y mapea `contacts`/`activities` (su modelo ya distingue `activities.type/status`) |
| Hojas de cálculo / Notion / Airtable | Exportación CSV → importador CSV |
| Otro CRM con API | Se añade un lector nuevo implementando el trait `Source` (≈200 líneas) sin tocar el resto |

## 8. Trait `Source` (contrato de importadores)

```rust
#[async_trait]
pub trait Source {
    fn name(&self) -> &'static str;
    async fn fetch_companies(&self, page: Page, tx: Sender<RawCompany>) -> Result<()>;
    async fn fetch_contacts(&self, page: Page, tx: Sender<RawContact>) -> Result<()>;
    async fn fetch_deals(&self, page: Page, tx: Sender<RawDeal>) -> Result<()>;
    async fn fetch_activities(&self, page: Page, tx: Sender<RawActivity>) -> Result<()>;
    fn default_mapping(&self) -> Mapping;
}
```

Cada implementación solo traduce su API a los tipos `Raw*`. Normalización, dedupe, escritura y reporte son compartidos. Añadir Pipedrive = implementar 4 métodos.

## 9. Verificación por fase (gate real, no declarativo)

| Gate | Cómo se comprueba |
|---|---|
| CSV dry-run | Importar 10 filas con `dry_run=true` → `stats.created=10`, `collections.countDocuments()` sin cambios |
| CSV real | Importar las mismas 10 → 10 creados; reimportar → 10 `skipped`, 0 creados |
| Twenty | Traer 5 empresas/personas/oportunidades; comparar `value` de un deal contra la UI de Twenty (micros ÷ 1 000 000) |
| HubSpot | Traer 5 contactos con email + empresa asociada; verificar que `dealstage` mapeado no cae todo en `new` |
| Mailchimp | Traer miembros de una lista; verificar `consent.marketing` y tag de lista |
| Reversión | Revertir un job → los `created_ids` quedan con `deleted_at`, no desaparecen de la BD |
| Auditoría | Cada registro importado tiene `external_ids.<source>` y `created_by` del usuario que lanzó el job |

## 10. Riesgos

| Riesgo | Mitigación |
|---|---|
| Duplicados por email con mayúsculas/espacios | Normalización única y tests con casos sucios |
| Importes ×1 000 000 (Twenty) | Test dedicado con valor conocido |
| Etapas opacas (HubSpot) | Mapeo explícito en UI, nunca adivinado |
| Rate limits → jobs eternos | Lotes + backoff + reanudable por cursor guardado en `import_jobs.config` |
| Credenciales en logs | Nunca se loguea el token; se redacta en errores (`***`) |
| Importar datos personales sin base legal | Campo `source` + `consent`; exportación y borrado por contacto disponibles |
