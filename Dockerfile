# syntax=docker/dockerfile:1
#
# Imagen única: SPA compilada + API Rust + (más adelante) MCP en el mismo
# proceso y el mismo puerto. Es el artefacto de F9-01 de docs/PLAN_FASES.md.
#
# Por qué multi-stage y no `cargo run` en la imagen:
# - el runtime no lleva toolchain (la imagen final pesa ~90 MB, no ~1,5 GB);
# - el binario corre como usuario sin privilegios (uid 10001);
# - el front se compila aparte para no necesitar node en el runtime.
#
# La capa de dependencias se cachea compilando un `main.rs` vacío antes de
# copiar el código: sin eso, cualquier cambio en `src/` recompila axum y mongodb
# (varios minutos) en cada build.

ARG RUST_VERSION=1.93
ARG NODE_VERSION=22

# ─── Frontend ──────────────────────────────────────────────────────────────
FROM node:${NODE_VERSION}-bookworm-slim AS web
WORKDIR /build

# Lockfiles fuera del repo (`.gitignore`): el comodín copia `package.json` y, si
# existe en el contexto, también el lockfile. Con lock se usa `npm ci` (build
# reproducible); sin él, `npm install`, que resuelve y funciona igual en la
# imagen. Copiar `package-lock.json` a pelo rompía el build en un clon limpio.
COPY code/app/package*.json ./
RUN if [ -f package-lock.json ]; then npm ci --no-audit --no-fund; \
    else npm install --no-audit --no-fund; fi

COPY code/app/ ./
# Versión que se pinta en el pie del menú y en `<meta name="crm-version">`.
# El despliegue la pasa con `--build-arg` (dentro de la imagen no hay `.git`);
# si no llega, Vite cae a `package.json`.
ARG CRM_VERSION=""
ENV CRM_VERSION=${CRM_VERSION}
# `npm run build` = tsc --noEmit && vite build: los tipos se comprueban aquí y
# no en el runtime. Salida en /build/dist.
RUN npm run build

# ─── API ───────────────────────────────────────────────────────────────────
FROM rust:${RUST_VERSION}-bookworm AS api
WORKDIR /src

# Capa cacheable: solo el manifiesto, un main y una lib vacíos, y las deps.
# El crate declara `[lib]` y `[[bin]]`, así que Cargo exige AMBOS ficheros para
# compilar el paquete; con solo `main.rs` falla con "couldn't read src/lib.rs".
# `Cargo.lock` no se versiona: si está en el contexto se usa, y si no Cargo
# genera uno en esta capa que reutiliza el build real.
COPY code/api/Cargo.tom[l] ./
RUN mkdir -p src \
    && printf 'fn main() {}\n' > src/main.rs \
    && : > src/lib.rs \
    && cargo build --release \
    && rm -rf src

# Código real. `touch` a TODOS los `.rs` es obligatorio: `COPY` conserva los
# mtimes del host, que son más antiguos que el `rlib` vacío compilado en la capa
# anterior, y Cargo reutilizaría esa lib vacía dando "no `cli` in the root" en
# `main.rs`. Tocar los fuentes invalida el fingerprint sin perder las deps.
COPY code/api/src ./src
RUN find src -name '*.rs' -exec touch {} + && cargo build --release

# ─── Runtime ───────────────────────────────────────────────────────────────
FROM debian:bookworm-slim

# ca-certificates: TLS contra MongoDB Atlas o cualquier HTTPS.
# curl: healthcheck del contenedor sin meter un binario propio.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --shell /usr/sbin/nologin crm

WORKDIR /app

COPY --from=api /src/target/release/crm /usr/local/bin/crm
COPY --from=web /build/dist /app/dist

# `CRM_STATIC_DIR` es lo que hace que el mismo binario sirva la SPA: sin él
# buscaría `../app/dist` relativo al cwd, que aquí no existe.
ENV CRM_STATIC_DIR=/app/dist \
    CRM_BIND=0.0.0.0:8090 \
    RUST_LOG=info

USER crm
EXPOSE 8090

# Arranca sin `serve` no funcionaría: el binario sin argumentos ya sirve, pero
# ser explícito evita sorpresas si el CLI cambia.
HEALTHCHECK --interval=10s --timeout=3s --start-period=15s --retries=12 \
    CMD curl -fsS http://127.0.0.1:8090/health || exit 1

CMD ["crm", "serve"]
