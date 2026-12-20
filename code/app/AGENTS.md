# AGENTS — `code/app` (frontend)

Guía para trabajar en el front **sin leer el resto del repo**. Si algo no
coincide con el código, gana el código: corrige este fichero en el mismo cambio.

## Qué es

SPA React 19 + Vite + Tailwind 4 + shadcn/ui que habla con la API por el **mismo
origen**. En desarrollo Vite proxya `/api` a `127.0.0.1:8090`; en producción la
sirve el binario Rust.

Contrato por pantalla en [`ai_docs/SPECS.md`](ai_docs/SPECS.md). Pruebas en
[`ai_docs/TESTING.md`](ai_docs/TESTING.md). Arranque en [`README.md`](README.md).

## Mapa

```
src/app/router.tsx        rutas lazy + guardas (GuestOnly / RequireSession)
src/app/shell.tsx         sidebar + topbar + <main>
src/lib/api.ts            fetch tipado; ApiError con status/code/details
src/lib/query-client.ts   política de TanStack Query (retry solo 5xx/red)
src/lib/i18n.ts           recursos y namespaces (9)
src/lib/theme.tsx         system|light|dark
src/components/ui/*       primitivas shadcn (no se editan a la ligera)
src/components/*          data-table, page-header, empty-state, pickers, buscador
src/features/<x>/         api.ts + types.ts + hooks + componentes + tests
```

## Convenciones

1. **Datos con TanStack Query**, nunca `useEffect` + `fetch`. Cada feature expone
   su `queryKey` y su hook; las mutaciones invalidan por prefijo (`calendar`,
   `next-actions`, `activities`, `companies`, `contacts`).
2. **Errores**: siempre `ApiError` (`status`, `code`, `details`). `401` emite el
   evento `crm:unauthorized`, que el `AuthProvider` convierte en redirección a
   `/login?next=…`. No dupliques esa lógica en cada pantalla.
3. **Estados explícitos**: carga con `Skeleton` que respeta el layout, vacío con
   `EmptyState` + CTA, error con reintento. Nunca una lista vacía sin explicar.
4. **Nada de literales visibles**: `t("ns:clave")`. Al añadir claves, **las dos**
   lenguas (`src/locales/{es,en}`) o `make i18n` falla.
5. **Fechas**: la API entrega ISO UTC; se pinta en la zona del navegador con
   `Intl`. El servidor agrupa días con `CRM_TIMEZONE`, así que un evento puede
   venir en la clave del 26 y pertenecer al 27 local: usa `at` para la hora y
   recoloca por día local cuando pintes una agenda.
6. **Sin scroll horizontal**: la tabla se convierte en tarjetas por debajo de
   768 px (`data-table` ya lo hace; respétalo en las pantallas nuevas).
7. **`import { useSearchParams } from "react-router-dom"`** — no de
   `react-router`: el `MemoryRouter` de los tests y el router de la app viven en
   `react-router-dom`, y mezclar los dos rompe el contexto.

## Añadir una pantalla

1. `src/features/<x>/`: `types.ts` (espejo del JSON real), `api.ts` (usa
   `api.get/post/patch/del`), `use-<x>.ts` (query + mutaciones con clave propia).
2. Componente de página con `PageHeader` (título, descripción, acción) y los
   estados de carga/vacío/error.
3. Ruta lazy en `src/app/router.tsx` dentro de `RequireSession`; si es hija,
   comprueba que el sidebar marca la sección (ya compara por prefijo).
4. Claves i18n en `es` y `en` (namespace nuevo → regístralo en `lib/i18n.ts`).
5. Test de página con fetch simulado: render con datos, filtro en la URL y
   estado vacío. Si hay mutación, comprueba que la fila desaparece **antes** de
   que resuelva la promesa (optimista de verdad).

## Trampas que ya han costado tiempo

- **`node` del PATH es un shim de proto**: `npm run …` muere con
  `proto::commands::run::fallback_loop`. Prefija siempre
  `bash ../../scripts/env.sh` (o usa `make web`/`make gate`).
- **`npm run build` ejecuta `tsc --noEmit`**: un WIP con tipos rotos hace fallar
  el build (y el `docker build`) aunque Vite compilaría igual.
- **`datetime-local` no se rellena escribiendo**: `fill_input`/`user.type`
  teclea por segmentos y produce fechas corruptas (`61127-02-20T09:00`). Usa el
  setter nativo + `input`/`change`, o el helper de los tests.
- **Plurales**: usa `clave_one`/`clave_other` (i18next + `Intl.PluralRules`).
  `i18n_check.mjs` ya entiende plurales; una clave `count` simple no.
- **Truncado en la rejilla del calendario**: con una sola línea, un título de 20
  caracteres queda en `Enviar pro…`. La rejilla usa `line-clamp-2` y deja la hora
  al tooltip; mide `scrollWidth > clientWidth` antes de dar por bueno un cambio.
- **`global-search` y el buscador del topbar** usan `/api/companies?q=` (prefijo
  anclado): no buscan a mitad de palabra. Es contrato del backend, no un bug.
- **Radix no responde a `element.click()` sintético**: los `Tabs` se activan por
  `onMouseDown`/foco, así que un `.click()` desde la consola **no** cambia de
  pestaña y parece que la URL no se escribe. Verifica con un clic real por
  coordenadas (o `fireEvent.pointerDown` en test) antes de declarar que un tab
  está roto.
- **`?tab=` y `?activity=` son el estado compartible**: la pestaña activa de una
  ficha y el detalle de una acción viven en la URL (`replace`, para no llenar el
  historial). Un cambio de vista que no actualice la query rompe el «abrir en
  otra pestaña» que el producto promete.
- **Nada de mocks de negocio**: en tests se simula **la red** (fetch), no los
  hooks ni los componentes internos.

## Verificación antes de commitear

```bash
bash ../../scripts/env.sh npm run build     # tipos + build
bash ../../scripts/env.sh npm run test      # 98 tests
bash ../../scripts/env.sh npm run typecheck
cd ../.. && make i18n                       # paridad ES/EN
```

El gate completo del repo es `make gate` (añade backend, Playwright y
contenedores residuales).

## Documentos relacionados

- [`../../docs/UI_UX.md`](../../docs/UI_UX.md) — sistema visual y flujos.
- [`../../docs/API.md`](../../docs/API.md) — contrato HTTP que consume el front.
- [`../../docs/PLAN_FASES.md`](../../docs/PLAN_FASES.md) — qué falta (pipeline, MCP, importadores).
