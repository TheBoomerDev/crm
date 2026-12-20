# crm — API (Rust + axum + MongoDB)

Backend del CRM. Un **único binario** sirve la API REST (`/api/*`), el frontend
compilado (`/`) y el servidor MCP (`/mcp`, Streamable HTTP con API key de un
usuario `kind=agent`). No hay proceso aparte para el front: el mismo binario
sirve `dist/`.

- **Rust** 1.93 · **axum** 0.8 · **MongoDB** 7 (driver 3.x)
- ~25.500 líneas de `src/` y ~20.500 de `tests/`; **489 tests** (unitarios y de
  integración con Mongo real)

## Requisitos

| Herramienta | Versión | Nota |
|---|---|---|
| Rust | 1.93 (`rust-toolchain.toml`) | incluye `clippy` y `rustfmt` |
| Docker | cualquiera reciente | solo para MongoDB y para la imagen final |
| OpenSSL | — | para generar `CRM_JWT_SECRET` |

## Arranque en local

```bash
cd ../..                       # raíz del repo
cp .env.example .env           # rellena CRM_JWT_SECRET y CRM_ADMIN_*
openssl rand -base64 48        # pega la salida en CRM_JWT_SECRET

make mongo                     # MongoDB 7 en 127.0.0.1:27027
cd code/api && cargo run       # API en 127.0.0.1:8090
```

`cargo run` lee `.env` (del directorio actual o de la raíz del repo) y **no
arranca** si falta configuración obligatoria: un CRM sin secreto de firma o sin
administrador inicial no debe quedar escuchando.

Comprobación:

```bash
curl -s localhost:8090/health          # {"status":"ok","mongo":"up",...}
curl -s localhost:8090/api/meta        # versión y locale por defecto
```

### Datos de demostración

```bash
cargo run -- seed-demo
# crm seed-demo: 10 empresas, 25 contactos, 17 actividades y 3 líneas de negocio creados.
```

Idempotente **por colección**: se puede ejecutar en cada arranque sin duplicar.
Cubre todos los estados que la UI sabe pintar (relaciones, estados de contacto,
acciones vencidas/hoy/futuras/completadas/canceladas).

## Comandos

| Comando | Qué hace |
|---|---|
| `cargo run` / `cargo run -- serve` | arranca API + SPA |
| `cargo run -- seed-demo` | siembra datos de demostración (idempotente) |
| `cargo run -- admin reset-password --email <e>` | imprime **una vez** una contraseña temporal |
| `cargo run -- version` / `help` | no tocan `.env` ni Mongo |
| `cargo test` | 489 tests; los de integración levantan su propio `mongo:7` |
| `cargo fmt --check` · `cargo clippy --all-targets -- -D warnings` | gate de estilo |

El gate completo del repo es `make gate` (fmt + clippy + tests + front + i18n +
Playwright + contenedores residuales).

## Variables de entorno

| Variable | Obligatoria | Por defecto | Para qué |
|---|---|---|---|
| `MONGODB_URI` | sí | — | cadena de conexión |
| `MONGODB_DB` | no | `crm` | base de datos |
| `CRM_JWT_SECRET` | sí | — | firma HS256; mínimo 32 bytes |
| `CRM_ADMIN_EMAIL` / `CRM_ADMIN_PASSWORD` | sí si `users` está vacía | — | administrador inicial |
| `CRM_ADMIN_NAME` | no | `Admin` | nombre visible |
| `CRM_BIND` | no | `0.0.0.0:8090` | dirección del listener |
| `CRM_DEFAULT_LOCALE` | no | `es` | idioma por defecto de la UI |
| `CRM_TIMEZONE` | no | `Europe/Madrid` | zona que decide el **día** de cada acción |
| `CRM_ENV` | no | `dev` | `prod` añade `Secure` a las cookies (exige HTTPS) |
| `CRM_CORS_ORIGINS` | no | — | orígenes permitidos en desarrollo (Vite) |
| `CRM_STATIC_DIR` | no | `../app/dist` | dónde está el front compilado |
| `RUST_LOG` | no | `info` | `tracing` |

Un `CRM_TIMEZONE` inválido **aborta el arranque**: seguir agrupando en UTC sin
avisar sería peor que fallar.

## Despliegue

La imagen vive en la **raíz del repo** (`Dockerfile` multi-stage: front con
`npm ci` + build, API en release, runtime `debian-slim` como usuario 10001).

```bash
cd ../..
docker compose -f docker-compose.prod.yml up -d --build
docker compose -f docker-compose.prod.yml exec crm crm seed-demo   # opcional
```

Detalles que importan en producción:

- El contenedor sirve API + SPA en `8090`; publica solo en loopback por defecto,
  así que va detrás de un proxy con TLS.
- `CRM_ENV=prod` marca las cookies `Secure`: sin HTTPS delante, el login no
  funciona. En una prueba en LAN sin TLS hay que poner `dev` conscientemente.
- Mongo no publica puerto; solo lo ve el contenedor `crm`.
- Cambiar el código exige `--build`: no hay recarga en caliente.

## Problemas típicos

| Síntoma | Causa |
|---|---|
| `service_unavailable … MongoDB no respondió` | Mongo caído o `MONGODB_URI` a otro puerto (compose usa **27027**) |
| El proceso sale con 1 al arrancar | falta `CRM_JWT_SECRET`/admin, o `CRM_TIMEZONE` inválido: lee el mensaje |
| Login 401 con credenciales correctas | el usuario existe con otra contraseña: `cargo run -- admin reset-password --email …` |
| El navegador no pasa de `/login` con `CRM_ENV=prod` | cookies `Secure` sin HTTPS |
| `crm seed-demo` dice que ya hay datos | es idempotente; borra el volumen con `make reset` si quieres empezar de cero |

## Documentación para agentes

- [`AGENTS.md`](AGENTS.md) — mapa del código, convenciones y trampas.
- [`ai_docs/SPECS.md`](ai_docs/SPECS.md) — contrato: rutas, errores, invariantes.
- [`ai_docs/TESTING.md`](ai_docs/TESTING.md) — cómo se prueba contra Mongo real.
- Contrato global del producto: [`../../docs/`](../../docs/).
