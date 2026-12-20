# AGENTS — `code/api` (backend)

Guía para trabajar en este subproyecto **sin leer el resto del repo**. Si algo
de aquí no coincide con el código, gana el código: actualiza este fichero en el
mismo cambio.

## Qué es

Un binario Rust (axum 0.8 + MongoDB 7) que sirve:

- la API REST bajo `/api/*` (auth por cookie de sesión o API key),
- el frontend compilado (`CRM_STATIC_DIR`, por defecto `../app/dist`),
- `/mcp` (Streamable HTTP, autenticado por API key; montado con
  `Router::route_service` porque `any()` no acepta un tower `Service`).

Detalle de contrato en [`ai_docs/SPECS.md`](ai_docs/SPECS.md). Cómo se prueba en
[`ai_docs/TESTING.md`](ai_docs/TESTING.md). Arranque y despliegue en
[`README.md`](README.md).

## Mapa del código

```
src/
├── main.rs          CLI (serve | seed-demo | admin reset-password | version | help)
├── lib.rs           módulos públicos (los tests importan esto, no el binario)
├── config.rs        Config validada: falla al arrancar, nunca imprime secretos
├── error.rs         AppError { code, status, message, details? } — el sobre único
├── state.rs         AppState { config, db, uptime } — lo que llevan los handlers
├── router.rs        composición: /api/<agregado>, capas de auth y rate limit
├── seed.rs          bootstrap del admin (solo si `users` está vacía)
├── demo_seed.rs     datos de demostración (empresas, contactos, agenda, líneas)
├── cli/             parseo de argumentos
├── auth/            password (Argon2id), jwt, extractores (AuthUser, ApiKeyAuth), rutas, rate limit
├── db/              conexión con reintentos, índices idempotentes, migraciones
├── http/            health, meta, middleware (CSRF/origen, rate limit), SPA fallback
└── domain/
    ├── users/           admin-only: alta, reset, desactivar, token_version
    ├── companies/       + timeline.rs (histórico compartido con contactos)
    ├── contacts/        email único, do_not_contact, empresa opcional
    ├── activities/      interacciones y tareas + events append-only
    │   └── calendar.rs  /api/calendar y /api/next-actions (día LOCAL)
    ├── business_lines/  catálogo: slug, color, borrado bloqueado si está en uso
    └── api_keys/        scopes read/write, last_used_at con doble freno
```

Cada dominio repite el mismo patrón: `model.rs` (documento Mongo), `dto.rs`
(cuerpos HTTP), `repo.rs` (consultas + cursor), `service.rs` (**invariantes y
reglas de negocio**), `routes.rs` (capa fina: extrae, llama, serializa).

## Reglas que no se negocian

1. **Las invariantes viven en el servicio.** Un handler no valida reglas de
   negocio: si lo hiciera, el MCP o la importación podrían saltárselas.
2. **`AppError` es el único error HTTP.** `{code, status, message, details?}`;
   `details` es opcional y va boxeado (si no, `result_large_err` estalla en todo
   el crate). Códigos: `validation_failed`, `invalid_cursor`, `unauthenticated`,
   `forbidden`, `insufficient_scope`, `do_not_contact`, `not_found`, `conflict`,
   `rule_violation` (422), `rate_limited`, `internal_error`, `service_unavailable`.
3. **Soft delete con `deleted_at`.** Las listas excluyen borrados salvo
   `include_archived`; los índices únicos son **parciales** (`deleted_at: null`)
   para que archivar libere el slug/email/dominio.
4. **Paginación por cursor keyset** (base64url del último documento), nunca
   `skip`. Cada repo implementa el mismo formato.
5. **`events` es append-only.** No hay `update` ni `delete` sobre esa colección;
   cada transición de una actividad escribe un evento.
6. **Los días del calendario son locales** (`CRM_TIMEZONE`), no UTC. Si tocas
   `calendar.rs`, el test `the_calendar_groups_by_local_day_not_utc` debe seguir
   verde: una tarea a las 23:30 UTC pertenece al día siguiente en Madrid.
7. **Nada de secretos en logs.** El seed y `reset-password` nunca escriben
   contraseñas ni hashes; `Debug` de `Config` redacta.

## Añadir un dominio nuevo (receta)

1. `src/domain/<nombre>/{mod,model,dto,repo,service,routes}.rs` copiando
   `business_lines/` (el más pequeño) o `companies/` (el más completo).
2. Registra `pub mod <nombre>;` en `src/domain/mod.rs`.
3. Índices en `src/db/indexes.rs` (idempotentes) y **actualiza
   `tests/db_indexes.rs`** (tabla de índices esperados) — hay un test de deriva.
4. Monta el subrouter en `src/router.rs` con `.nest("/<nombre>", ...)` dentro del
   subrouter `/api`, para heredar auth, rate limit y el 404 JSON.
5. Tests de integración en `tests/<nombre>.rs` con Mongo real: 401 sin sesión,
   CRUD, duplicados, borrado lógico y el caso de negocio que justifica el
   dominio.
6. Si el dominio lo usa la UI, actualiza `docs/API.md` (raíz) en el mismo commit.

## Verificación

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test                       # 489 tests, Mongo real por contenedor
docker ps -a --format '{{.Names}}' | grep -c crm-    # debe ser 0
```

El gate del repo entero es `make gate` (añade typecheck, vitest, i18n y
Playwright del front).

## Trampas que ya han costado tiempo

- **`docker ps -a | grep crm-` debe quedar a 0** tras los tests. Si un test falla
  antes del `Drop`, el contenedor queda; bórralo a mano antes de commitear.
- **No asertar estado global del host** en un test (p. ej. «no hay contenedores
  ajenos»): en paralelo con otras suites falla sin que el test tenga un bug.
- **`jsonwebtoken` con `aws_lc_rs` compila C**: la imagen de build usa
  `rust:bookworm` (no `-slim`) porque trae `cmake` y `clang`.
- **En el Dockerfile**, la capa de caché necesita `src/lib.rs` *y* `src/main.rs`
  (el crate declara `[lib]` y `[[bin]]`), y hay que `touch` todos los `.rs`
  después del `COPY`: los mtimes del host son más antiguos que el `rlib` vacío y
  Cargo reutilizaría una librería vacía.
- **`do_not_contact` frena crear `task`, no registrar interacciones pasadas**:
  negarse a guardar una llamada ya hecha deja el histórico mintiendo.
- **`POST /api/activities` devuelve la fila de lista**; los campos de ficha
  (`cancellation_reason`, `links`, `previous_due_at`, eventos) están en
  `GET /:id`.

## Documentos relacionados

- [`../../docs/API.md`](../../docs/API.md) — contrato HTTP completo.
- [`../../docs/MODELO_DATOS.md`](../../docs/MODELO_DATOS.md) — documentos e índices.
- [`../../docs/ORQUESTACION.md`](../../docs/ORQUESTACION.md) — reglas de trabajo en paralelo.
- [`../../docs/BACKLOG.yaml`](../../docs/BACKLOG.yaml) — tareas y oleadas.
