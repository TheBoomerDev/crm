# CRM (nombre de trabajo)

CRM propio, mínimo y operativo: **registro y calendario de lo que hacemos y de lo que tenemos que hacer** con empresas, contactos y oportunidades.

No es un CRM de producto ni un clon de HubSpot. Es una herramienta interna de una sola cartera: empresas, sus empleados/contactos, las interacciones que hemos tenido, los leads y líneas de negocio abiertas con cada una, y las próximas acciones en calendario.

| | |
|---|---|
| **Estado** | **M1 cerrado** (API + Mongo + SPA + auth base), **M2 en curso** (usuarios, empresas, contactos) |
| **Ubicación** | `potencialesProyectos/crm/` (si se promueve → `grupo2/`, herramienta interna) |
| **Backend** | Rust · axum 0.8 · MongoDB 7 · driver oficial `mongodb` 3.x |
| **Frontend** | Vite 8 · React 19 · TypeScript · Tailwind 4 · shadcn/ui |
| **Agentes** | MCP server (rmcp 3.x, Streamable HTTP) en el mismo binario |
| **Idiomas** | EN / ES |
| **Temas** | system · light · dark |

## Qué entra en el MVP

1. **Empresas** — ficha única por empresa, estado de relación y línea(s) de negocio.
2. **Contactos** — empleados/personas dentro de una empresa, con rol y canal preferido.
3. **Actividades** — una sola entidad para *interacciones ya ocurridas* y *acciones pendientes*.
4. **Leads / oportunidades** — pipeline corto por línea de negocio, con etapa y valor.
5. **Calendario** — mes actual navegable (mes/año, "hoy"), acciones pendientes visibles por día.
6. **Próximas acciones** — lista ordenada por urgencia, con vencidas arriba.
7. **Usuarios** — login, roles `admin`/`member`, alta de usuarios por el admin, usuario base desde `.env`.
8. **MCP** — consultar y escribir desde agentes con alcance controlado (read / write).
9. **Importación** — CSV genérico + Twenty + HubSpot + Mailchimp (una sola dirección, idempotente).

## Qué NO entra (explícito)

- Email/IMAP, envío de campañas, OCR, facturación, presupuestos, inventario, almacenes.
- Multi-tenant, portales de cliente, widgets web, formularios públicos.
- Automatizaciones tipo workflow builder, reglas, webhooks salientes (fase posterior como mucho).
- Adjuntos binarios; se guardan **enlaces** (Drive, URL) en notas.
- Sync bidireccional con otros CRM. Solo importación repetible.

## Documentación

| Documento | Autoridad sobre |
|---|---|
| [`docs/PRD.md`](docs/PRD.md) | Alcance funcional, historias, reglas de negocio, criterios de aceptación |
| [`docs/ARQUITECTURA.md`](docs/ARQUITECTURA.md) | Stack, topología de repos, capas, seguridad, despliegue, veredicto Rust |
| [`docs/CLERK_MANAGED_AUTH.md`](docs/CLERK_MANAGED_AUTH.md) | Frontera managed con Clerk, JWT, mapeo de tenant y operación |
| [`docs/MODELO_DATOS.md`](docs/MODELO_DATOS.md) | Colecciones, campos, índices, invariantes, deduplicación |
| [`docs/API.md`](docs/API.md) | Contrato REST: rutas, payloads, errores, paginación, auth |
| [`docs/MCP.md`](docs/MCP.md) | Tools MCP, esquemas, scopes, límites |
| [`docs/IMPORTACION.md`](docs/IMPORTACION.md) | Fuentes, mapeos campo a campo, idempotencia, verificación |
| [`docs/AUDITORIA_MIGRACION_TWENTY.md`](docs/AUDITORIA_MIGRACION_TWENTY.md) | Recuentos Twenty ↔ CRM, excepciones y cierre de la migración |
| [`docs/PLAN_COMERCIAL_CONTACTOS.md`](docs/PLAN_COMERCIAL_CONTACTOS.md) | Plan por contacto (2.153) y tareas calendarizadas |
| [`docs/ENRIQUECIMIENTO_OSINT.md`](docs/ENRIQUECIMIENTO_OSINT.md) | Cola, prioridades y tandas nocturnas de relleno de datos |
| [`docs/OFERTAS-DESCUENTOS.md`](docs/OFERTAS-DESCUENTOS.md) | Catálogo de productos/servicios, ofertas versionadas y reglas de descuento |
| [`docs/OPEN-SOURCE-MARKET-ANALYSIS.md`](docs/OPEN-SOURCE-MARKET-ANALYSIS.md) | Mercado open source, alcance real del wallet y posicionamiento AI-first |
| [`docs/PUBLIC-PRIVATE-REPOSITORY-TOPOLOGY.md`](docs/PUBLIC-PRIVATE-REPOSITORY-TOPOLOGY.md) | Separación del core público, managed privado y operaciones privadas |
| [`docs/UI_UX.md`](docs/UI_UX.md) | Rutas, pantallas, especificación del calendario, i18n, temas |
| [`docs/INVESTIGACION.md`](docs/INVESTIGACION.md) | Fuentes consultadas, versiones reales, evidencia del spike |
| [`docs/PLAN_FASES.md`](docs/PLAN_FASES.md) | Fases, gates verificables, orden de trabajo |
| [`docs/BACKLOG.md`](docs/BACKLOG.md) | **Backlog ejecutable**: 59 tareas, 24 oleadas, 6 milestones (generado) |
| [`docs/BACKLOG.yaml`](docs/BACKLOG.yaml) | Fuente de verdad del backlog, legible por agentes |
| [`docs/ORQUESTACION.md`](docs/ORQUESTACION.md) | Cómo despachar las tareas a subagentes: contratos, colisiones, verificación |

## Versión y releases

La versión semántica vive en `code/api/Cargo.toml` y se refleja en `code/app/package.json`.
Se pinta en el **pie del menú** y en `<meta name="crm-version">`, con el sufijo `+sha` del
commit con el que se construyó el bundle: dos builds del mismo número no se confunden.

- **Se sube sola** al hacer merge en `release`: el hook versionado `.githooks/post-merge`
  llama a `scripts/bump_version.sh` y commitea `chore(release): X.Y.Z`. Se activa una vez por
  copia con `bash scripts/install-git-hooks.sh`.
- **Se incrusta en la imagen** con `bash scripts/build_image.sh [tag]`, que pasa
  `--build-arg CRM_VERSION="<versión>+<sha>"` (dentro de Docker no hay `.git`, así que sin ese
  argumento el front caería a la versión de `package.json`, sin sha).
- **Se despliega con `bash scripts/deploy.sh`** (o `--front` / `--api`): son **dos superficies**.
  El front va a **Cloudflare Pages** (`wrangler pages deploy dist`, proyecto `crm`, rama `dev`,
  cuenta Cargoffer) y la API a **Coolify** (imagen `dhrio.deploy.cargoffer.com/crm`). Desplegar
  solo la imagen deja el front viejo: pasó al subir 0.1.6 — Pages seguía en el build del 30-nov,
  sin acciones de fila y sin `<meta name="crm-version">`.

## Ejecución por fases

El trabajo está dividido en **59 tareas** agrupadas en **24 oleadas** de como máximo 3 subagentes concurrentes. El camino hasta tenerlo usable a diario es M1 → M2:

| Milestone | Qué entrega |
|---|---|
| **M1** Arranca | `docker compose up` + `cargo run` + `/health` + shell UI con tema e idioma |
| **M2** Usable a diario | Login, empresas, contactos, actividades y calendario con datos reales |
| M3 Comercial | Líneas de negocio y pipeline por etapas |
| M4 Agentes | MCP en `/mcp` verificado con cliente real |
| M5 Migración | Importación CSV, Twenty, HubSpot, Mailchimp |
| M6 Entrega | Imagen única, backup probado, deploy, a11y/i18n, E2E |

```bash
# validar el backlog (IDs, dependencias, ciclos, gates)
/usr/bin/python3 scripts/validate_backlog.py

# regenerar el Markdown desde el YAML
/usr/bin/python3 scripts/render_backlog.py
```

## Verificación

Con la API levantada (`make api` en una terminal):

```bash
bash scripts/smoke.sh
```

Comprueba en un solo paso: `/health` 200 con `mongo=up`, `/api/meta`, SPA servida en `/`, fallback de SPA en rutas profundas, 404 JSON en `/api/*`, `/mcp` pidiendo credencial (401 sin API key) y cabeceras de seguridad. Sale 0 si todo pasa.

El script **detecta solo** contra qué está hablando. Si `/health` responde JSON, prueba el binario Rust (API + SPA + `/mcp` + cabeceras). Si responde HTML, prueba el front de Cloudflare Pages (SPA, `<meta name="crm-version">`, fallback y proxy `/api/*`) y marca como `n/a` lo que sólo existe en el binario. Así el mismo smoke vale para las dos superficies desplegadas:

```bash
BASE_URL=https://crm-api.cargoffer.com bash scripts/smoke.sh   # API
BASE_URL=https://crm.cargoffer.com     bash scripts/smoke.sh   # front
```

| Comprobación | Comando |
|---|---|
| **Todo antes de commitear** | `make gate` (fmt + clippy + tests API + typecheck + tests web + i18n + e2e + contenedores) |
| **Arranque real** | `make verify` (mongo + seed del admin + login con el `.env` + sesión + smoke) |
| Backend | `cd code/api && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test` |
| Frontend | `cd code/app && bash ../../scripts/env.sh npm run typecheck && bash ../../scripts/env.sh npm run test` |
| E2E shell | `cd code/app && bash ../../scripts/env.sh npx playwright test` |
| i18n | `make i18n` |
| Backlog | `/usr/bin/python3 scripts/validate_backlog.py` |

`INDEX_AGENT.md` es el mapa operativo para agentes (dónde está la verdad, qué comando verifica qué).

## Arranque local

Requisitos: Docker con Compose v2, Rust 1.93 (`cargo`), Node 22 y `make`.

```bash
# 1. entorno: variables + secreto de firma
cp .env.example .env && openssl rand -base64 48   # pega la salida en CRM_JWT_SECRET

# 2. Mongo (docker) + API (cargo) + web (vite) de una vez
make dev

# 3. comprobar
curl -s http://127.0.0.1:8090/health
```

Salida esperada del paso 3: `{"status":"ok"}` (en F1-04 el `/health` todavía no
consulta Mongo; a partir de F1-03 devuelve `{"status":"ok","mongo":"up"}`).
La UI queda en <http://localhost:5173> (Vite proxya `/api` y `/mcp` a `:8090`).

### Datos de demostración

Con el CRM recién instalado la app está vacía. Para tener algo con lo que probar
filtros, fichas y (cuando llegue F4) el calendario:

```bash
make demo
# crm seed-demo: 10 empresas y 25 contactos creados.
```

Es idempotente: las filas llevan `source = "demo"` y una segunda ejecución no
escribe nada. Cubre las 5 relaciones y los 3 estados de contacto, así que los
filtros de la UI se pueden probar de verdad.

> **PATH y `node`:** en este host `node` en PATH es el shim de
> `~/.proto/shims/node` y los scripts de npm mueren con
> `proto::commands::run::fallback_loop`. Por eso todos los targets de node del
> `Makefile` pasan por [`scripts/env.sh`](scripts/env.sh), que pone
> `/usr/bin:/bin:/usr/local/bin` delante. Si ejecutas npm a mano:
> `source scripts/env.sh` primero.

Targets disponibles (`make help` los lista):

| Target | Qué hace |
|---|---|
| `make dev` | `deps` + `mongo` + API (`cargo run`) + Vite en un solo comando |
| `make demo` | datos de demostración (10 empresas, 25 contactos) sobre Mongo |
| `make deps` | `npm install` (web) y `cargo fetch` (api) |
| `make api` / `make web` / `make mongo` | cada pieza por separado |
| `make test` | `cargo test` + `tsc --noEmit` |
| `make lint` | `cargo clippy -D warnings` + `tsc --noEmit` |
| `make fmt` | `cargo fmt` |
| `make build` | `cargo build` + `npm run build` |
| `make down` | para los contenedores, **conserva** el volumen `crm_mongo_data` |
| `make reset` | pide escribir `borrar` y entonces sí elimina el volumen |

`docker compose up -d mongo` levanta solo la base (`127.0.0.1:27027`, volumen
`crm_mongo_data`, `restart: unless-stopped`); útil si prefieres correr la API o
Vite fuera de `make dev`.

## Tests

Ningún test mockea MongoDB: `code/api/tests/common/mod.rs` levanta un `mongo:7`
real con `docker run -d --rm` en un puerto libre entre 27100 y 27199 (nunca el
27027 de desarrollo), espera a que `ping` conteste y lo elimina con `Drop`
aunque el test falle a mitad.

```bash
# API — integración contra Mongo real, sin restos
cd code/api && cargo test                       # todas las suites
cd code/api && cargo test --test db_indexes     # una suite
cd code/api && cargo test --test smoke_http     # smoke HTTP (/health = 200)
cd code/api && cargo test health -- --nocapture # un test concreto, con logs

# Web — unitarios y de componente (vitest + jsdom)
cd code/app && bash ../../scripts/env.sh npm run test
cd code/app && bash ../../scripts/env.sh npm run test:watch
cd code/app && bash ../../scripts/env.sh npx vitest run src/app/shell.test.tsx -t "language"

# E2E — Playwright (chromium) sobre el build servido por `vite preview` en 4173
cd code/app && bash ../../scripts/env.sh npx playwright install chromium  # una vez
cd code/app && bash ../../scripts/env.sh npm run e2e
```

Comprobación de que la batería no dejó contenedores:
`docker ps -a --format '{{.Names}}' | grep -c crm-` debe devolver `0`.

## Credenciales y primer arranque (diseño)

El primer arranque, con la colección `users` vacía, crea **un único admin** a partir de `.env`:

```env
CRM_ADMIN_EMAIL=admin@example.com
CRM_ADMIN_PASSWORD=<mínimo 12 caracteres, no reutilizada>
CRM_ADMIN_NAME=Admin
```

- Se hashea con Argon2id en el seed; la contraseña en claro nunca se escribe en Mongo ni en logs.
- Si ya existe al menos un usuario, el seed **no hace nada** (no resetea contraseñas).
- `.env` va en `.gitignore`; `.env.example` solo lleva placeholders.
- Rotación de contraseña del admin: `crm admin reset-password --email …` (CLI del propio binario), nunca editando Mongo a mano.

## Puertos previstos

| Servicio | Dev | Notas |
|---|---|---|
| API / MCP | `127.0.0.1:8090` | `/api/*` REST, `/mcp` MCP, `/health` |
| MongoDB | `127.0.0.1:27027` | aislado del 27017 del host |
| Web (Vite) | `5173` | proxy `/api` y `/mcp` → 8090 |

## Decisiones abiertas (no bloquean el diseño)

1. **Nombre de producto.** `crm` es nombre de trabajo. Candidatos: `nexo`, `trato`, `bitácora`. Decidir antes del primer deploy con dominio.
2. **Etapas de pipeline fijas o configurables.** MVP: fijas (`new → contacted → qualified → proposal → won/lost`). Configurables solo si aparece fricción real.
3. **Pipedrive/Airtable como importadores.** Diferidos; la arquitectura de importadores los admite sin cambios.
4. **Adjuntos.** Fuera hasta que haga falta de verdad.
