# INDEX_AGENT

Mapa operativo para agentes que trabajen en este proyecto. La documentación de `docs/` es la verdad de diseño; **el código y los tests serán la verdad de comportamiento** cuando existan.

## Estado

**M2 cerrado**: F1 (cimientos), F2 (auth), F3/F3B (empresas, contactos) y F4
(actividades, calendario, próximas acciones) implementadas y verificadas.
Pendiente: F5 (pipeline/deals), F6 (MCP), F7-F8 (importadores) y F9 (operación).

Cada subproyecto tiene su propia documentación para poder leerse aislado:

| Subproyecto | README | Guía para agentes | Contrato | Pruebas |
|---|---|---|---|---|
| Backend (`code/api`) | [`code/api/README.md`](code/api/README.md) | [`code/api/AGENTS.md`](code/api/AGENTS.md) | [`code/api/ai_docs/SPECS.md`](code/api/ai_docs/SPECS.md) | [`code/api/ai_docs/TESTING.md`](code/api/ai_docs/TESTING.md) |
| Frontend (`code/app`) | [`code/app/README.md`](code/app/README.md) | [`code/app/AGENTS.md`](code/app/AGENTS.md) | [`code/app/ai_docs/SPECS.md`](code/app/ai_docs/SPECS.md) | [`code/app/ai_docs/TESTING.md`](code/app/ai_docs/TESTING.md) |

## Autoridad documental

| Pregunta | Documento |
|---|---|
| ¿Qué hace el producto y qué no? | [`docs/PRD.md`](docs/PRD.md) |
| ¿Cómo está construido y por qué? | [`docs/ARQUITECTURA.md`](docs/ARQUITECTURA.md) |
| ¿Qué colecciones, campos e índices hay? | [`docs/MODELO_DATOS.md`](docs/MODELO_DATOS.md) |
| ¿Qué endpoints y payloads existen? | [`docs/API.md`](docs/API.md) |
| ¿Qué tools MCP y con qué permisos? | [`docs/MCP.md`](docs/MCP.md) |
| ¿Cómo se importa de Twenty/HubSpot/Mailchimp/CSV? | [`docs/IMPORTACION.md`](docs/IMPORTACION.md) |
| ¿Qué pantallas, rutas, i18n y temas? | [`docs/UI_UX.md`](docs/UI_UX.md) |
| ¿Qué versiones y qué se investigó? | [`docs/INVESTIGACION.md`](docs/INVESTIGACION.md) |
| ¿Qué se hace ahora y cómo se verifica? | [`docs/PLAN_FASES.md`](docs/PLAN_FASES.md) |
| ¿Qué tarea concreta toca ahora, con qué gate? | [`docs/BACKLOG.md`](docs/BACKLOG.md) / [`docs/BACKLOG.yaml`](docs/BACKLOG.yaml) |
| ¿Cómo se despacha a subagentes? | [`docs/ORQUESTACION.md`](docs/ORQUESTACION.md) |

Precedencia en caso de conflicto: **código + tests > API/MCP (contrato) > MODELO_DATOS > PRD > resto**. Si el código contradice el diseño, se corrige uno de los dos y se anota; no se deja la contradicción.

## Comandos (verificados el 2026-11-26)

```bash
# desarrollo
make mongo                                 # MongoDB 7 en 127.0.0.1:27027 (compose)
make api                                   # API en 127.0.0.1:8090 (carga .env de la raíz)
make web                                   # UI en 5173
make dev                                   # mongo + api + web en un comando
make demo                                  # siembra 10 empresas, 25 contactos y 17 actividades (idempotente)
make verify                                # arranque real: mongo + seed admin + login + smoke, y limpia

# verificación backend: 303 tests unitarios + suites de integración contra Mongo real
cd code/api && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test

# verificación frontend
cd code/app && bash ../../scripts/env.sh npm run typecheck && bash ../../scripts/env.sh npm run test
cd code/app && bash ../../scripts/env.sh npx playwright test

# gates funcionales
make gate                                  # fmt + clippy + tests + typecheck + i18n + e2e
bash scripts/smoke.sh                      # 12 comprobaciones de M1
/usr/bin/python3 scripts/validate_backlog.py
```

Todos verificados con salida real en esta sesión. `bash ../../scripts/env.sh` es obligatorio: el `node` del PATH es un shim de proto y los scripts npm fallan sin él.

## Reglas para agentes

1. **No inventar endpoints ni campos.** Si falta algo, se añade primero a `docs/API.md` o `docs/MODELO_DATOS.md` y después se implementa.
2. **No hay borrado físico.** Toda "eliminación" es `deleted_at`. Ninguna tool MCP expone delete.
3. **Los invariantes de `activities` se validan en el servicio**, no solo en el handler: MCP y REST comparten servicio.
4. **Tests contra Mongo real** (contenedor efímero en un puerto libre). Prohibido mockear la base para CRUD.
5. **Secretos**: nunca leer ni imprimir `.env` real; trabajar con `.env.example`. La contraseña del admin no aparece en logs ni en respuestas.
6. **No crear repos anidados** hasta que el proyecto se promueva a `grupo2/`; entonces `code/api` y `code/app` se separan con remotos Forgejo.
7. **No ampliar alcance**: campos personalizados, webhooks, adjuntos, sync bidireccional están fuera. Se propone como proyecto aparte.
8. **Frontend**: cargar `taste-gate-frontend` + `frontend-design` antes de tocar UI; shadcn por defecto, sin inventar un design system paralelo.

## Trampas conocidas

| Trampa | Detalle |
|---|---|
| Importes de Twenty | Vienen en **micros** (`amountMicros`); dividir por 1 000 000 antes de guardar |
| Etapas de HubSpot | `dealstage` es un id opaco por cuenta: exige mapeo explícito |
| Fechas | Guardar en UTC (`bson::DateTime`); el locale solo afecta al render |
| `_id` | String UUIDv7, nunca ObjectId: la API y el MCP no deben ver `{"$oid": …}` |
| Índice de texto | Solo uno por colección en Mongo; no añadir un segundo `text` sin quitar el anterior |
| Sesiones | El TTL de Mongo tarda en limpiar (~60 s); no confiar en él para revocación inmediata |
| `mongodb` 3.x | MSRV 1.88 en el manifiesto; el pin está en `rust-toolchain.toml` |

## Criterio de "esto está hecho"

Un cambio está hecho cuando: (1) el contrato está en `docs/`, (2) hay test que lo cubre o gate ejecutado con salida real, (3) `clippy -D warnings`, `tsc --noEmit`, `lint` y `build` pasan, (4) el resultado se reporta con el comando y su salida, no con "debería funcionar".
