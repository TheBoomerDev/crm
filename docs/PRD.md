# PRD — CRM mínimo de registro y calendario

## 1. Problema

Gestionamos relaciones con empresas y personas en hojas de cálculo, notas sueltas y la memoria. Eso produce tres fallos concretos:

1. **Se pierde el histórico**: quién nos contactó, cuándo, qué dijimos, qué quedó pendiente.
2. **Se cae el seguimiento**: acciones acordadas que nadie agenda, y leads que se enfrían sin que nadie lo note.
3. **No hay una vista única del día**: el calendario personal no sabe nada de empresas, y el CRM no sabe nada del calendario.

Los CRM existentes resuelven esto con 40 pantallas que no usamos. El benchmark de referencia (Marmelab 2026) define el núcleo irreducible como *contacts, companies, deals, notes, attach­ments, import/export*; en las comunidades de self-hosting el dolor repetido es el mismo: demasiadas features, configuración interminable, y alternativas que acaban siendo una hoja de cálculo.

**Nuestra hipótesis**: con 5 entidades bien modeladas y un calendario como pantalla principal, cubrimos el 90 % del uso real de un equipo pequeño.

## 2. Usuarios

| Rol | Quién | Qué necesita |
|---|---|---|
| `admin` | El usuario | Todo. Crear usuarios, gestionar líneas de negocio, lanzar importaciones, gestionar API keys. |
| `member` | Colaborador | Ver y editar toda la cartera, registrar actividad, cerrar acciones. No gestiona usuarios ni importaciones. |
| `agent` (sin login web) | Agentes Hermes | Leer y escribir mediante MCP con API key y scope explícito. |

**No hay aislamiento por propietario.** Es un único espacio de trabajo: todos ven todo. `owner_id` existe para asignar y filtrar, no para restringir.

## 3. Jobs to be done

- **J1** "Antes de llamar a alguien, quiero ver en 5 segundos qué pasó la última vez y qué quedó pendiente."
- **J2** "Quiero abrir el mes y ver qué acciones tengo, día por día, y moverlas."
- **J3** "Quiero registrar una llamada o una reunión en 20 segundos, desde el móvil, sin buscar la empresa primero."
- **J4** "Quiero saber qué empresas son leads, cuáles son clientes y en qué línea de negocio."
- **J5** "Quiero que un agente consulte la agenda y me cree seguimientos sin abrir la UI."
- **J6** "Quiero traerme lo que ya tengo en Twenty/HubSpot/CSV sin deduplicar a mano."

## 4. Alcance funcional

### 4.1 Empresas (C)

| ID | Función | Criterio de aceptación |
|---|---|---|
| C1 | Crear empresa | Nombre obligatorio; `domain` normalizado (minúsculas, sin `www.`, sin path) y único si existe |
| C2 | Editar empresa | Todos los campos editables; `updated_at` y `updated_by` actualizados |
| C3 | Estado de relación | Uno de `prospect · client · past · partner · other`; por defecto `prospect` |
| C4 | Líneas de negocio | N:M con `business_lines`, con la opción de marcar una principal |
| C5 | Ficha 360 | Muestra contactos, oportunidades, actividades y próxima acción en una pantalla |
| C6 | Búsqueda y filtros | Por texto (nombre/dominio/notas), relación, línea de negocio, responsable, etiqueta |
| C7 | Archivar | Soft delete (`deleted_at`); no aparece en listas, sí se puede restaurar |
| C8 | Fusionar duplicados | Elegir registro ganador; mover contactos/actividades/deals; el perdedor queda archivado con `merged_into` |

### 4.2 Contactos (P)

| ID | Función | Criterio de aceptación |
|---|---|---|
| P1 | Crear contacto | Email normalizado y único global si existe; empresa opcional (contacto huérfano permitido) |
| P2 | Editar contacto | Nombre, apellidos, cargo, email(s), teléfono(s), LinkedIn, idioma, notas |
| P3 | Estado | `active · left · do_not_contact`; `do_not_contact` bloquea **crear una acción nueva** (`kind=task`) con 403 y no impide registrar una interacción ya ocurrida |
| P4 | Rol en la empresa | `decision_maker · champion · influencer · gatekeeper · user · other` |
| P5 | Historial | Timeline de actividades del contacto, más antiguo→reciente |
| P6 | Contacto principal | Un contacto marcado como principal por empresa (a nivel informativo, no exclusivo) |

### 4.3 Actividades e interacciones (A)

Un único concepto con dos naturalezas:

- `kind = interaction` → **ya ocurrió**. Tiene `occurred_at`, resumen y resultado.
- `kind = task` → **acción pendiente**. Tiene `due_at`, estado y prioridad.

| ID | Función | Criterio de aceptación |
|---|---|---|
| A1 | Registrar interacción | Tipo (`call · email · meeting · visit · whatsapp · note · other`), fecha/hora, empresa y/o contacto(s), resumen; nace en estado `done` |
| A2 | Crear acción | Título, tipo, `due_at`, prioridad (`low · normal · high`), empresa/contacto; estado `open` |
| A3 | Completar acción | Pasa a `done`, guarda `completed_at`, `outcome` y `completed_by`; opcionalmente genera la siguiente acción encadenada |
| A4 | Posponer / reprogramar | Cambia `due_at`; guarda `rescheduled_count` y `previous_due_at` (una entrada, no histórico completo) |
| A5 | Cancelar | `cancelled` con motivo obligatorio |
| A6 | Timeline unificado | Interacciones y acciones de una empresa/contacto en un solo hilo cronológico, distinguidas visualmente |
| A7 | Recordatorio | `remind_at` opcional; en MVP solo se muestra como aviso en la UI (sin notificaciones push/email) |
| A8 | Vínculo con oportunidad | `deal_id` opcional, para saber a qué lead sirve la acción |

### 4.4 Líneas de negocio y oportunidades (D)

| ID | Función | Criterio de aceptación |
|---|---|---|
| D1 | Catálogo de líneas | Nombre único, color, orden, activa/inactiva; no se borran si tienen datos (se desactivan) |
| D2 | Crear oportunidad | Empresa + línea de negocio + título; etapa inicial `new` |
| D3 | Etapa | `new · contacted · qualified · proposal · won · lost`; al pasar a `won`/`lost` se fija `closed_at` |
| D4 | Valor | `value` decimal + `currency` ISO-4217; opcional (no bloquea) |
| D5 | Probabilidad | 0–100; sugerida por etapa, editable |
| D6 | Motivo de pérdida | Obligatorio al pasar a `lost` |
| D7 | Vista pipeline | Columnas por etapa, agrupables por línea de negocio, totales por columna |
| D8 | Cierre automático | No se inventa lógica: `won`/`lost` es decisión humana; el sistema no cierra por inactividad (solo marca "frío" en vistas) |

### 4.5 Calendario y próximas acciones (K)

| ID | Función | Criterio de aceptación |
|---|---|---|
| K1 | Calendario mensual | Rejilla del mes; navegación mes anterior/siguiente, selector de mes/año, botón "hoy" |
| K2 | Eventos por día | Acciones (`due_at`), interacciones (`occurred_at`) y recordatorios; color/icono por tipo; máximo 3 visibles + "N más" |
| K3 | Panel del día | Al seleccionar un día: lista completa del día, con acciones rápidas (completar, posponer, abrir ficha) |
| K4 | Próximas acciones | Lista ordenada por `due_at` ascendente; secciones `Vencidas`, `Hoy`, `Mañana`, `Esta semana`, `Más adelante` |
| K5 | Filtros | Por responsable, línea de negocio, empresa y tipo |
| K6 | Crear desde calendario | Click en un día → crear acción con esa fecha precargada |
| K7 | Zona horaria | Fechas guardadas en UTC; renderizadas en la zona del usuario (por defecto la del navegador) |

### 4.6 Usuarios y seguridad (U)

| ID | Función | Criterio de aceptación |
|---|---|---|
| U1 | Login | Email + contraseña; error genérico ("credenciales incorrectas"), sin enumeración de usuarios |
| U2 | Sesión | Cookie `httpOnly`, `Secure`, `SameSite=Lax`; access token corto + refresh en Mongo con hash |
| U3 | Bootstrap admin | Solo si `users` está vacía; credenciales desde `.env`; nunca re-crea ni resetea |
| U4 | Alta de usuarios | Solo `admin`; invitación por contraseña temporal generada o definida; `must_change_password` |
| U5 | Roles | `admin` / `member`; el rol se aplica en backend, no solo en la UI |
| U6 | Baja | Desactivar usuario (`active=false`) conserva autoría histórica; nunca se borra |
| U7 | API keys | Crear/listar/revocar; se muestra una vez; hash en BD; `last_used_at` |
| U8 | Cambio de contraseña | Requiere la actual; invalida sesiones previas |

### 4.7 Importación (I)

| ID | Función | Criterio de aceptación |
|---|---|---|
| I1 | Import CSV | Subida con previsualización, mapeo de columnas y modo `dry-run` que reporta sin escribir |
| I2 | Import Twenty | Con URL self-hosted + API key; empresas, personas y oportunidades |
| I3 | Import HubSpot | Private app token; contacts, companies, deals (lectura) |
| I4 | Import Mailchimp | API key + `list_id`; solo miembros → contactos con etiqueta de lista y consentimiento |
| I5 | Idempotencia | Reimportar no duplica: clave por email/dominio/external_id |
| I6 | Informe | `import_jobs`: creados, actualizados, omitidos, errores con fila y motivo |
| I7 | Reversión | Un job puede revertir los registros que **creó** (no los que actualizó) |

Detalle campo a campo en [`IMPORTACION.md`](IMPORTACION.md).

## 5. Reglas de negocio transversales

1. **Email** se compara en minúsculas y sin espacios; el original se conserva en `email_raw` si difiere.
2. **Dominio** se normaliza a `host` sin esquema, sin `www.`, sin puerto, sin path.
3. **Fechas** en UTC (`bson::DateTime`); el frontend decide la zona de render.
4. **Soft delete** en empresas, contactos, oportunidades y actividades; nunca borrado físico desde la UI.
5. **Autoría** obligatoria: `created_by` / `updated_by` en toda escritura de usuario o agente (el agente tiene un `user_id` de servicio).
6. **Un contacto `do_not_contact`** no puede recibir acciones nuevas; se avisa y se exige confirmación explícita.
7. **Etapas**: retroceder está permitido; el histórico de cambios de etapa vive en `deal_stage_events` (append-only), no en el documento.
8. **Nada se borra al importar.** Los conflictos se reportan y se resuelven a mano o con política elegida (`skip` por defecto).

## 6. Requisitos no funcionales

| Área | Requisito |
|---|---|
| Rendimiento | Listados < 200 ms con 10 000 contactos; calendario del mes < 150 ms |
| Arranque | Binario único; `/health` responde `ok` con ping a Mongo |
| Disponibilidad | Reintento de conexión a Mongo con backoff al arrancar; el proceso no muere por un blip |
| Seguridad | Argon2id, tokens firmados, rate limit en login, CORS con allowlist, cabeceras de seguridad |
| Accesibilidad | Navegación por teclado en calendario y tablas, foco visible, contraste AA |
| i18n | Cero cadenas visibles hardcodeadas; EN y ES completos; fechas localizadas |
| Datos | Backup diario `mongodump` con retención 14 días; script de restore probado |
| Observabilidad | Logs estructurados (`tracing`), `request_id`, sin PII en logs |

## 7. Métricas de éxito (uso real, no vanity)

1. Registrar una interacción cuesta **≤ 20 s** desde "nuevo".
2. El 100 % de las empresas activas tienen **próxima acción o estado explícito** (`sin seguimiento` visible).
3. Ninguna acción vencida con más de 14 días sin decisión (completar/reprogramar/cancelar).
4. Un agente puede responder "¿qué tengo mañana?" vía MCP en una sola llamada.

## 8. Fuera de alcance por diseño

Automatizaciones, scoring, campañas, secuencias, email integrado, telefonía, firma, facturación, portal cliente, multi-empresa, permisos por registro, campos personalizados ilimitados, adjuntos binarios. Si algo de esto aparece, se evalúa como proyecto aparte.
