# SPECS — contrato de la interfaz

Qué pantalla existe, qué endpoint usa y qué garantiza. Si una pantalla hace algo
distinto, es un bug o esta lista está desactualizada.

## Rutas

| Ruta | Pantalla | Datos | Notas |
|---|---|---|---|
| `/login` | acceso | `POST /api/auth/login` | `GuestOnly`: con sesión redirige a `/` |
| `/` | **Panel** | `GET /api/calendar`, `GET /api/next-actions` | calendario del mes + próximas acciones |
| `/next` | Próximas acciones | `GET /api/next-actions` | horizonte en la URL (7/30/90) |
| `/companies` | Empresas | `GET /api/companies` | filtros `q`, relación, tag; cursor |
| `/companies/:id` | Ficha 360 | `GET /api/companies/:id` + `/timeline` + `/contacts` | contadores, próxima acción; pestañas en `?tab=` |
| `/contacts` | Contactos | `GET /api/contacts` | filtros `q`, empresa, estado, rol |
| `/contacts/:id` | Ficha de contacto | `GET /api/contacts/:id` + `/timeline` | empresa, canales, histórico; pestañas en `?tab=` |
| `/activities` | Histórico | `GET /api/activities` | filtros `kind`, `status`, `type`, `from`, `to` |
| `/pipeline` | Pipeline | — | **placeholder**: `/api/deals` no existe (F5) |
| `/settings` | Ajustes | `PATCH /api/auth/me`, `GET /api/users` (solo admin) | pestañas en `?tab=profile/preferences/users`; «Perfil» es la cuenta actual |
| `/settings/users` | Usuarios (admin) | `GET/POST /api/users`, `PATCH /api/users/:id`, `POST /api/users/:id/reset-password` | tabla, buscador, alta, reset y activar/desactivar |
| `/settings/profile` | — | — | redirige a `/settings` (`Navigate replace`): enlaces guardados siguen vivos |
| `*` | 404 | — | enlace de vuelta |

Todo lo que no es `/login` está tras `RequireSession`: sin sesión se redirige a
`/login?next=<ruta>` y se conserva el destino.

## Panel (`/`)

- **Calendario del mes** con navegación anterior/siguiente/Hoy, selector de
  mes+año y `?month=YYYY-MM` en la URL (recargar conserva el mes).
- Contadores **del endpoint** (`open`, `overdue`, `done_this_month`), nunca
  calculados en cliente: si divergen, el bug está en el backend.
- Hasta 2 eventos por celda + «+N»; los cancelados se ven tachados y los
  vencidos con borde rojo. En móvil (<768 px) se sustituye por lista por días.
- Clic en un día abre el **panel del día** (lateral en escritorio, hoja inferior
  en móvil) con: completar (con resultado), reprogramar, cancelar (motivo
  obligatorio) y editar.
- **Detalle de una acción en la URL** (`?activity=<id>` sobre la ruta actual):
  cada evento de la rejilla y de la agenda es un enlace, el título del panel del
  día navega al detalle y la lista de próximas acciones enlaza igual. Cerrar el
  diálogo quita el parámetro con `replace`; un id inexistente muestra el error
  del propio diálogo (`404`), nunca una pantalla en blanco.
- **Próximas acciones a la derecha** desde 1280 px (`grid` de 1 columna por
  debajo): columna lateral de 20 rem con scroll propio; debajo del calendario en
  pantallas estrechas. El calendario ocupa todo el ancho de su columna y el
  panel del día pasa a ir **bajo la rejilla** cuando el contenedor mide menos de
  48 rem (container query), para no dejar celdas de 7 columnas en 40 px.
- Debajo, **próximas acciones** agrupadas por `bucket` (Vencidas, Hoy, Mañana,
  Esta semana, Más adelante) con completar optimista.
- «Crear acción» (cabecera y estado vacío) abre el diálogo real con la fecha del
  día seleccionado.

## Fichas

**Empresa**: cabecera (nombre, dominio enlazado, relación, tags, propietario) fija
y cinco pestañas con la activa en `?tab=` (recargar y compartir conservan la
vista; una pestaña desconocida cae en `detalles`):

| `?tab=` | Contenido | Endpoint |
|---|---|---|
| `details` (por defecto) | contadores (`contacts`, `deals`, `open_deals`, `open_tasks`), próxima acción con alta real, datos y **histórico resumido** | `GET /api/companies/:id` + `/timeline` |
| `contacts` | lista de contactos con rol y email | `GET /api/contacts?company_id=` |
| `activities` | histórico completo agrupado por día, «Ver más» por cursor | `GET /api/companies/:id/timeline` |
| `deals` | vacío honesto: `/api/deals` responde 404; CTA al pipeline | — |
| `notes` | `notes` si viene; si no, vacío explícito | `GET /api/companies/:id` |

Acciones: editar, archivar, restaurar y fusionar (con confirmación explícita).
Nota: un `GET /:id` de una empresa **archivada** responde 404, así que tras
archivar la ficha se conserva desde la mutación y solo se ofrece «Restaurar».

**Contacto**: cabecera con cargo y badges, y cuatro pestañas con `?tab=`:

| `?tab=` | Contenido |
|---|---|
| `summary` (por defecto) | cargo, empresa, propietario (`owner_id`), estado, etiquetas y bloque de empresa enlazada |
| `channels` | email, emails secundarios, teléfono, móvil y LinkedIn |
| `activity` | histórico real (`/timeline`) |
| `notes` | `notes`, fuente, idioma, `updated_by` y `external_ids` |

Los campos ausentes se pintan como `—` o se omiten con criterio; el
consentimiento no viaja en el contacto, así que no se inventa.
Un `409` de email muestra el mensaje y, si el cuerpo trae
`details.duplicate.company_id`, enlaza a esa empresa (nunca al contacto:
`duplicate.id` es el contacto).

## Listas

- **Filtros en la URL** (`useSearchParams`), con chips removibles y botón de
  limpiar: un enlace a «las llamadas de la semana pasada» es compartible.
- `q` con debounce 250 ms; el backend busca por **prefijo anclado** en campos
  indexados (no a mitad de palabra).
- Paginación por **cursor** (`next_cursor`), sin `skip`; la tabla muestra
  «Anterior/Siguiente» o «Ver más» según el caso.
- En móvil las tablas pasan a tarjetas; nunca scroll horizontal.

## Formularios

- React Hook Form + zod; validan **antes** de enviar (título no vacío, tarea con
  vencimiento, interacción con ocurrencia y sin vencimiento). Si algo falla, la
  pestaña que contiene el primer campo inválido se abre sola.
- El diálogo de actividad se reparte en tres pestañas sin perder campos:
  `General` (título, resumen, naturaleza, tipo, prioridad), `Planificación`
  (vencimiento/ocurrencia, recordatorio, propietario, resultado y duración) y
  `Contexto` (empresa, contacto, enlaces y —en edición— ids externos, motivo de
  cancelación y auditoría). Cambiar de pestaña no borra lo escrito.
- El propietario se elige de `GET /api/users`, que solo se pide al abrir
  «Planificación»; si la lista falla se muestra el id actual y se explica.
- Email se normaliza a minúsculas antes de enviar.
- Errores del servidor mapeados: `422 rule_violation` → regla de negocio,
  `403 do_not_contact` → aviso con enlace al contacto, `409` → duplicado con
  enlace, `400 validation_failed` → mensaje del campo cuando se puede.
- `kind` no se edita: en modo edición el selector queda fijo y se explica.
- Los pickers de empresa/contacto buscan en remoto (mínimo 2 caracteres) y
  `CompanyPicker` permite crear al vuelo **con confirmación**.

## Ajustes (`/settings`)

- Pestañas reales en la URL (`?tab=profile|preferences|users`): recargar o
  compartir el enlace conserva la pestaña.
- «Perfil» es la cuenta del **usuario actual** (nombre, email de solo lectura,
  rol, idioma, tema y cambio de contraseña). No navega a otra pantalla; la
  antigua `/settings/profile` redirige aquí con `Navigate replace`.
- Cambiar la contraseña sube `token_version`: la sesión se cierra y la pantalla
  termina en `/login?changed=1`.
- «Usuarios» y `/settings/users` son solo `admin`: el disparador se oculta a un
  `member` y `AdminOnly` explica el `403` sin pedir una lista condenada.
- Alta sin contraseña y reset muestran la temporal **una sola vez**, con botón
  de copiar y aviso de que no se puede recuperar. Los errores de la API se
  pintan con su mensaje (`422 rule_violation` al tocar al último admin).

## Comportamiento transversal

- **Idioma**: ES/EN, persiste en el usuario (`PATCH /api/auth/me`) y se aplica al
  instante; los formatos de fecha siguen el locale activo.
- **Tema**: `system | light | dark`, persistido y reactivo a
  `prefers-color-scheme` cuando está en `system`.
- **Buscador global** (⌘K / Ctrl+K): empresas por prefijo, teclado, Enter abre la
  ficha, Escape cierra; error silencioso (no rompe el shell).
- **Sesión**: cookies `httpOnly`; el front no guarda tokens. Un `401` en
  cualquier petición dispara `crm:unauthorized` → `/login?next=…`.
- **Zona horaria**: se pinta en la del navegador; el agrupado por día del
  servidor usa `CRM_TIMEZONE`. Si el equipo está en otro huso que el navegador,
  un evento puede cambiar de día visualmente: es la decisión documentada, no un
  bug.

## Fuera de alcance hoy

- Pipeline/deals reales (placeholder honesto, sin botones muertos).
- Drag & drop de etapas, motivos de pérdida, valor por columna.
- MCP e importadores: no tienen superficie en la UI todavía.
- Selección múltiple con acciones en lote: los endpoints no existen.
