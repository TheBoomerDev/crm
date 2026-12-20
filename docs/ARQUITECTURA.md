# Arquitectura

## 1. Forma general

Un **único binario Rust** sirve tres superficies sobre el mismo estado:

```
                    ┌─────────────────────────────────────────┐
  Navegador ───────►│  axum 0.8                               │
  (React SPA)       │   /            → dist/ (SPA fallback)   │
                    │   /api/*       → REST JSON              │
  Agentes  ────────►│   /mcp         → MCP Streamable HTTP    │
  (Hermes/MCP)      │   /health      → ping Mongo             │
                    └──────────────┬──────────────────────────┘
                                   │ mongodb driver 3.x (async, tokio)
                            ┌──────▼──────┐
                            │  MongoDB 7  │
                            └─────────────┘
```

Un solo contenedor, un solo origen, cero CORS en producción, un único artefacto que versionar y desplegar. El frontend se compila aparte y sus estáticos entran en la imagen.

## 2. Stack decidido (versiones verificadas el 2026‑11‑26)

### Backend

| Crate | Versión | Uso |
|---|---|---|
| `axum` | 0.8.9 | HTTP, routing, extractores |
| `tokio` | 1.54.1 | runtime async |
| `mongodb` | 3.10.2 | driver oficial (BSON incluido vía `bson`) |
| `rmcp` | 3.11.0 | SDK MCP oficial; features `server`, `macros`, `transport-streamable-http-server`, `schemars` |
| `serde` / `serde_json` | 1.0.229 / 1.x | DTOs |
| `jsonwebtoken` | 12.0.0 | access tokens (HS256) |
| `argon2` | 0.6.0 | hash de contraseñas (Argon2id) |
| `tower-http` | 0.7.1 | CORS, trace, compression, `ServeDir` |
| `tracing` + `tracing-subscriber` | 0.1 / 0.3 | logs estructurados |
| `utoipa` | 6.0.0 | OpenAPI generado (opcional, útil para agentes) |
| `validator` | 0.21.0 | validación de payloads |
| `uuid` | 1.29.3 | IDs `UUIDv7` |
| `chrono` | 0.4.45 | fechas en dominio; persistencia en `bson::DateTime` |
| `dotenvy` + `envy` | — | configuración desde `.env` tipada |

MSRV: `mongodb` 3.10.2 declara `rust-version = "1.88"`; el host tiene 1.93.1 y compila (verificado). Fijar `rust-toolchain.toml` a `1.93.1` para reproducibilidad y subir solo con prueba.

### Frontend

| Paquete | Versión |
|---|---|
| `vite` | 8.3.8 |
| `react` / `react-dom` | 19.3.1 |
| `typescript` | 7.0.2 |
| `tailwindcss` | 4.3.5 (`@tailwindcss/vite`) |
| `shadcn` (CLI) | 4.23.1 |
| `react-router-dom` | 7.18.7 |
| `@tanstack/react-query` | 5.108.4 |
| `react-hook-form` + `zod` | 7.92.0 / 4.6.7 |
| `i18next` + `react-i18next` | 27.2.9 / 18.0.3 |
| `date-fns` | 4.4.0 |

## 3. Topología de repositorio

Mientras viva en `potencialesProyectos/`, un solo árbol versionado en el repo contenedor de BoomerDev:

```
crm/
├── code/
│   ├── api/                  # Rust: binario `crm`
│   │   ├── Cargo.toml
│   │   ├── rust-toolchain.toml
│   │   ├── migrations/       # índices y seeds versionados (JSON/shell)
│   │   ├── src/
│   │   └── tests/
│   └── app/                  # Vite + React + shadcn
│       ├── package.json
│       ├── vite.config.ts
│       └── src/
├── docs/
├── .env.example
└── docker-compose.yml
```

Al promoverlo a `grupo2/`: `code/api` → `git.dev.theboomer.dev/BoomerDev/crm-api.git` y `code/app` → `…/crm-app.git`, cada uno con su rama `dev → release → main`. El MCP **no** es repo aparte: vive dentro de la API porque comparte dominio, auth y modelos.

## 4. Módulos Rust

```
src/
├── main.rs                # bootstrap: config, mongo, índices, seed admin, router, serve
├── config.rs              # Config desde env, validada al arrancar (falla rápido)
├── state.rs               # AppState { db, config, clock }
├── error.rs               # AppError → (StatusCode, JSON {error, code, details})
├── auth/
│   ├── password.rs        # argon2id hash/verify, política de longitud
│   ├── jwt.rs             # issue/verify access token
│   ├── session.rs         # refresh token opaco, hash SHA-256 en BD
│   ├── api_key.rs         # prefijo visible + hash, scopes, last_used_at
│   └── extractors.rs      # AuthUser (cookie|bearer), ApiKeyAuth, RequireAdmin
├── domain/
│   ├── companies/         # model.rs, dto.rs, service.rs, routes.rs, repo.rs
│   ├── contacts/
│   ├── activities/
│   ├── deals/
│   ├── business_lines/
│   ├── users/
│   ├── imports/
│   └── calendar/          # queries de agenda y próximas acciones (solo lectura)
├── db/
│   ├── mongo.rs           # cliente, ping, reconexión
│   ├── indexes.rs         # ensure_indexes() idempotente
│   └── pagination.rs      # cursor/offset común
├── mcp/
│   ├── server.rs          # StreamableHttpService montado en /mcp
│   ├── tools/             # un archivo por tool, contrato tipado con schemars
│   └── context.rs         # actor, scopes, límites
├── importer/
│   ├── csv.rs
│   ├── twenty.rs
│   ├── hubspot.rs
│   ├── mailchimp.rs
│   └── mapping.rs         # normalización de email/dominio/fechas, dedupe
├── events.rs              # append de `events` (auditoría y cambios de etapa)
└── seed.rs                # admin bootstrap + líneas de negocio por defecto
```

Capas por dominio: `routes` (HTTP + validación) → `service` (reglas) → `repo` (Mongo). El servicio no conoce `axum`; el repo no conoce HTTP. Esto permite que **MCP llame a los mismos `service`** que la API, sin duplicar reglas.

## 5. Decisiones de diseño

| # | Decisión | Motivo | Alternativa descartada |
|---|---|---|---|
| D1 | Un binario sirve SPA + API + MCP | Un origen, un deploy, sin CORS en prod, MCP siempre a la par de la API | Servicios separados (más superficie, más auth duplicada) |
| D2 | `_id` = string `UUIDv7` | JSON limpio para UI y agentes, ordenable por tiempo, sin helpers BSON | `ObjectId` (serializa como `{"$oid":…}` y obliga a mapear) |
| D3 | Una colección `activities` con `kind: interaction|task` | Un solo timeline, un solo calendario, una sola tabla que mantener | `interactions` + `tasks` separadas (dos CRUD, dos timelines que unir) |
| D4 | Single workspace | El usuario es uno y el equipo pequeño; multi-tenant multiplica auth, índices y tests | `workspace_id` en todo (YAGNI) |
| D5 | Etapas de pipeline fijas (enum) | El pipeline corto cubre el uso; configurable es un constructor de formularios | Etapas editables en BD |
| D6 | Sesión con cookie `httpOnly` + refresh en BD; agentes con API key | Seguridad web estándar; los agentes no pueden manejar cookies | JWT en `localStorage` (XSS) |
| D7 | Importación one-shot idempotente, no sync | El valor está en traer los datos una vez; el sync bidireccional es otro producto | Webhooks + reconciliación continua |
| D8 | Soft delete en todo | Un CRM nunca debe perder historia por un click | Borrado físico |
| D9 | `events` append-only para cambios de etapa y auditoría | Historial sin inflar el documento principal | Array de etapas dentro de `deals` |
| D10 | Estáticos compilados dentro de la imagen | Un artefacto, versión única de front+back | Cloudflare Pages separado (dos deploys que se desincronizan) |

## 6. Seguridad

- **Contraseñas**: Argon2id (parámetros por defecto del crate), mínimo 12 caracteres, comparación en tiempo constante, mensajes de error genéricos.
- **Login**: rate limit por IP+email (p. ej. 5 intentos / 15 min, ventana deslizante en memoria del proceso o colección `login_attempts`), y bloqueo temporal.
- **Tokens**: access 15 min (HS256, `CRM_JWT_SECRET` ≥ 32 bytes), refresh 30 días opaco y rotativo; el refresh se guarda con SHA-256, nunca en claro.
- **Cookies**: `httpOnly`, `Secure` en prod, `SameSite=Lax`, `Path=/`. CSRF mitigado por `SameSite` + comprobación de `Origin` en métodos mutantes.
- **API keys**: formato `crm_<env>_<prefix>_<secret>`; en BD solo prefijo + hash; scopes `read`, `write`, `admin`; revocables; `last_used_at`.
- **CORS**: solo en desarrollo (5173 → 8090). En producción no se habilita.
- **Cabeceras**: `X-Content-Type-Options`, `X-Frame-Options: DENY`, `Referrer-Policy`, CSP razonable para SPA propia.
- **Logs**: `tracing` sin cuerpos de petición con datos personales; `request_id` por petición.
- **Secretos**: `.env` fuera de git; `.env.example` con placeholders; nunca se imprime el valor de una variable sensible al arrancar.
- **RGPD**: el CRM guarda datos de personas de contacto con base legítima de relación comercial; incluir en ajustes un campo `source` y `consent` en contactos importados desde Mailchimp, y exportación/borrado por contacto.

## 7. Configuración

```env
# .env.example
CRM_BIND=0.0.0.0:8090
CRM_ENV=dev
MONGODB_URI=mongodb://127.0.0.1:27027
MONGODB_DB=crm
CRM_JWT_SECRET=change-me-32-bytes-minimum
CRM_ADMIN_EMAIL=admin@example.com
CRM_ADMIN_PASSWORD=change-me-min-12-chars
CRM_ADMIN_NAME=Admin
CRM_DEFAULT_LOCALE=es
CRM_CORS_ORIGINS=http://localhost:5173
CRM_PUBLIC_URL=
RUST_LOG=info
```

Validación al arrancar: si falta `CRM_JWT_SECRET` o mide menos de 32 bytes, o si el primer arranque no tiene `CRM_ADMIN_*`, el proceso **no arranca** y explica qué falta. Nunca arranca en silencio con valores inseguros por defecto.

## 8. Persistencia y migraciones

- `ensure_indexes()` se ejecuta al arrancar, es idempotente y crea solo índices que faltan.
- Cambios de esquema: Mongo es flexible, pero los campos se documentan en [`MODELO_DATOS.md`](MODELO_DATOS.md). Cuando un cambio requiera backfill, se añade un script en `migrations/` con número y se registra en `schema_migrations`.
- Conexión: `Client::with_uri_str` + `ping` con reintentos (backoff exponencial, 5 intentos, luego error fatal con mensaje claro). El servidor HTTP no se abre hasta que Mongo responde, para no servir un `/health` mentiroso.

## 9. Empaquetado y despliegue

`Dockerfile` multi-stage:

1. `rust:1.93-slim` → `cargo build --release` (cachear dependencias con `cargo-chef` o `--mount=type=cache`).
2. `node:22-slim` → `npm ci && npm run build` en `code/app`.
3. `debian:bookworm-slim` → copia el binario + `dist/`, usuario no root, `HEALTHCHECK` contra `/health`.

`docker-compose.yml` para desarrollo: `mongo:7` en `27027` con volumen, API y (opcional) `vite dev` fuera de compose.

Producción: Coolify en `dev.theboomer.dev`, un contenedor + Mongo gestionado o contenedor con volumen. Backup `mongodump` diario a disco + retención 14 días, y `restore` probado una vez antes de dar el proyecto por terminado.

## 10. Veredicto sobre Rust (con datos del spike)

**Spike ejecutado** (código en `~/.hermes/profiles/boomerdev/cache/scratch/crm-spike`, no forma parte del proyecto):

| Medida | Valor real |
|---|---|
| `cargo build` desde cero (debug, axum+mongodb+tokio+rustls) | **62,26 s** |
| Arranque hasta `/health` OK | < 3 s |
| `/health` con `ping` a Mongo | `200 {"status":"ok","mongo":"up"}` |
| Lectura real de `companies` | `200` con el documento insertado |
| `cargo build --release` | **134,14 s** (2m 14s) |
| Tamaño binario debug / release | 136 MB / **14 MB** |

**A favor**: un binario, memoria baja, tipos que impiden payloads mal formados, `rmcp` oficial para MCP, despliegue trivial, cero `node_modules` en servidor.

**En contra**: compilación inicial de ~1 min (y más en release), iteración más lenta que Node, el driver de Mongo es más verboso que Mongoose (no hay "modelos" con hooks), y el equipo escribirá más código para el mismo CRUD. El binario debug es grande; el release es el que se despliega.

**Mitigación**: `cargo watch -x run` en desarrollo, capa `repo` delgada y repetitiva (un patrón, cinco veces), `schemars` para generar esquemas MCP sin duplicar definiciones, y tests de integración contra Mongo real (nunca mocks de base de datos).

**Conclusión**: viable y adecuado para este tamaño. El riesgo no es el rendimiento, es la **velocidad de iteración**; se compensa con fases pequeñas y gates verificables.
