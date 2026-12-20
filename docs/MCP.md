# MCP — acceso de agentes al CRM

Objetivo: que un agente (Hermes, Claude, cualquier cliente MCP) pueda **consultar la cartera y agendar/registrar trabajo** sin abrir la UI, con permisos explícitos y sin herramientas destructivas.

## 1. Transporte y endpoint

> **Estado actual:** el transporte MCP está **activo** en `POST /mcp` del despliegue
> (`https://crm-api.cargoffer.com/mcp`) y se autentica con API key de un usuario
> `kind=agent`. Cada escritura queda con `actor_kind:"api_key"`.

- **Streamable HTTP** en `POST /mcp` del mismo binario (`rmcp` 3.11, feature `transport-streamable-http-server`).
- Autenticación: `Authorization: Bearer crm_live_<prefijo>_<secreto>` (para un agente, key emitida desde Ajustes → Usuarios → API keys del agente).
- Sin API key válida → `401`, sin sesión MCP.
- `GET /mcp` para SSE/streaming de respuestas largas (soportado por el transporte).

Alternativa para clientes que solo hablan stdio: un lanzador trivial `crm-mcp-stdio` que reenvía al endpoint HTTP (no se implementa en MVP; el cliente Hermes admite HTTP directamente).

```json
// configuración de un servidor MCP HTTP
{ "name": "crm", "type": "http", "url": "https://crm.example.com/mcp",
  "headers": { "Authorization": "Bearer crm_live_…" } }
```

## 2. Principios de diseño

1. **Mismos servicios que la API.** Cada tool llama al `service` del dominio; no hay SQL/BSON paralelo ni reglas duplicadas.
2. **Pocas tools, bien nombradas.** El catálogo actual tiene 20 tools: 10 de lectura y 10 de escritura.
3. **Lectura por defecto.** Las tools de escritura requieren `write` en la key; sin él devuelven `insufficient_scope` con mensaje claro.
4. **Sin borrado.** No existe tool para archivar ni borrar. Si un agente debe "quitar" algo, lo cancela o lo anota; el borrado es humano en la UI.
5. **Respuestas compactas.** JSON con los campos que un LLM necesita; nada de documentos BSON completos. Máximo 50 items por llamada.
6. **Fechas explícitas.** Toda tool que acepta fecha exige ISO-8601 con zona u `YYYY-MM-DD`; se interpreta en UTC salvo que se pase `timezone`.

## 3. Tools

### Lectura (scope `read`)

| Tool | Entrada | Salida |
|---|---|---|
| `crm_search` | `{query, entity?: "companies"\|"contacts"\|"deals"\|"activities"\|"all", limit?=10}` | Resultados agrupados con `id`, `label`, `sublabel`, `url` |
| `crm_get_company` | `{company_id}` | Empresa + contactos + deals + próxima acción + últimas 10 actividades |
| `crm_list_companies` | `{query?, relationship?, business_line?, owner?, limit?=25, cursor?}` | Lista paginada compacta |
| `crm_get_contact` | `{contact_id}` | Contacto + empresa + últimas 10 actividades |
| `crm_list_contacts` | `{company_id?, query?, status?, limit?=25, cursor?}` | Lista compacta |
| `crm_agenda` | `{from, to, owner?, business_line?, include_done?=false}` | Eventos por día + contadores |
| `crm_next_actions` | `{limit?=20, horizon_days?=30, owner?, business_line?, include_overdue?=true}` | Acciones ordenadas con `bucket` |
| `crm_pipeline` | `{business_line?, owner?, include_closed?=false}` | Columnas por etapa con conteo y valor |
| `crm_business_lines` | `{}` | Catálogo activo |
| `crm_company_timeline` | `{company_id, limit?=20, cursor?}` | Interacciones y acciones mezcladas |

### Escritura (scope `write`)

| Tool | Entrada | Efecto |
|---|---|---|
| `crm_create_company` | `{name, domain?, industry?, country?, city?, relationship?, business_lines?: [names or ids], notes?}` | Crea o devuelve `conflict` con el `id` existente si el dominio ya está |
| `crm_update_company` | `{company_id, patch}` | Actualiza campos permitidos |
| `crm_create_contact` | `{first_name, last_name, email?, phone?, job_title?, company_id?, role_in_company?}` | Crea; si el email existe, `conflict` con `id` |
| `crm_update_contact` | `{contact_id, patch}` | Cambia solo los campos del `patch`; no expone `consent` ni `external_ids` |
| `crm_log_interaction` | `{company_id?, contact_ids?, type, occurred_at?, title, summary?, outcome?, deal_id?}` | Registra interacción `done` |
| `crm_schedule_task` | `{title, due_at, type?, priority?, company_id?, contact_ids?, deal_id?, summary?, remind_at?}` | Crea acción `open` |
| `crm_complete_task` | `{task_id, completion_outcome?, next_action?}` | Completa y opcionalmente encadena |
| `crm_reschedule_task` | `{task_id, due_at, reason?}` | Reprograma |
| `crm_create_deal` | `{title, company_id, business_line, value?, currency?, expected_close_date?}` | Crea en `new` |
| `crm_move_deal` | `{deal_id, stage, note?}` | Cambia etapa y registra `event` |

**No existen**: `delete_*`, `archive_*`, `purge_*`, gestión de usuarios, creación de API keys, importaciones.

## 4. Recursos MCP

| URI | Contenido |
|---|---|
| `crm://company/{id}` | Ficha de empresa en Markdown (para inyectar contexto) |
| `crm://contact/{id}` | Ficha de contacto |
| `crm://agenda/{YYYY-MM-DD}` | Agenda de un día |
| `crm://pipeline` | Estado actual del pipeline |

Los recursos son de solo lectura y respetan el scope `read`.

## 5. Ejemplos de conversación

**"¿Qué tengo mañana?"**

```json
{ "tool": "crm_agenda", "arguments": { "from": "2026-11-27", "to": "2026-11-27" } }
```
→ `{ "days": { "2026-11-27": [ {"title":"Enviar propuesta revisada","priority":"high","company":"Acme Iberia","type":"email","at":"2026-11-27T09:00:00Z"} ] } }`

**"Acabo de hablar con Marta de Acme; pidió el descuento del 5 % y quedamos en enviar propuesta el jueves."**

```json
{ "tool": "crm_log_interaction", "arguments": {
  "company_id": "0193…", "contact_ids": ["0193…"], "type": "call",
  "title": "Llamada con Marta — descuento 5%", "summary": "Pide 5% y facturación trimestral",
  "outcome": "positive" } }
{ "tool": "crm_schedule_task", "arguments": {
  "title": "Enviar propuesta revisada (5% + trimestral)", "due_at": "2026-12-03T09:00:00Z",
  "type": "email", "priority": "high", "company_id": "0193…", "contact_ids": ["0193…"] } }
```

**"¿Cómo va el pipeline de rutas?"**

```json
{ "tool": "crm_pipeline", "arguments": { "business_line": "rutas" } }
```

## 6. Contrato de salida

- Siempre JSON serializable, sin `null` innecesarios (se omiten campos vacíos).
- Cada item incluye `id` y `url` relativa (`/companies/<id>`) para que la UI pueda enlazarse.
- Los errores siguen el mismo esquema que la API: `{ "error": { "code", "message" } }`.
- `limit` máximo 50; si el agente pide más, se recorta y se devuelve `truncated: true` con `next_cursor`.

## 7. Límites y seguridad

| Aspecto | Regla |
|---|---|
| Rate limit | 300 llamadas/min por API key |
| Escrituras | Solo con `write`; un agente sin `write` puede leer todo |
| `do_not_contact` | `crm_schedule_task` devuelve `403 do_not_contact` si **todos** los contactos lo están; con mezcla, avisa en la respuesta |
| Campos ignorados | Un `patch` con campo desconocido falla (`validation_failed`), no se ignora |
| Auditoría | Toda escritura por agente guarda `actor_kind:"api_key"` y `actor_id` de la key |
| Datos personales | La respuesta no incluye notas internas sensibles salvo `include_notes:true` explícito |

## 8. Verificación

En la fase MCP el gate es un cliente real, no un test unitario:

1. Crear API key con scope `read` → `crm_next_actions` responde; `crm_schedule_task` → `403 insufficient_scope`.
2. Crear key con `read,write` → crear empresa, contacto, interacción y tarea.
3. Comprobar en Mongo y en la UI que los cuatro registros existen con `created_by` correcto.
4. Comprobar que `crm_get_company` devuelve la próxima acción creada.
5. Revocar la key → siguiente llamada `401`.
