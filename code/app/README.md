# crm — Frontend (React + Vite + shadcn)

SPA del CRM. Se compila a `dist/` y la sirve **el binario Rust** en el mismo
origen que la API (no hay servidor de estáticos en producción). En desarrollo,
Vite hace proxy de `/api` y `/mcp` al backend.

- **React 19** + **TypeScript** + **Vite** · **Tailwind 4** + **shadcn/ui**
- **TanStack Query** (datos) · **react-router-dom** (rutas) · **react-hook-form +
  zod** (formularios) · **i18next** (ES/EN)
- ~17.650 líneas de `src/`; **98 tests** (vitest + Testing Library) y 2 de
  Playwright contra el build

## Requisitos

- Node 22 (en este host **`node` del PATH es un shim de proto y rompe npm**; usa
  siempre el envoltorio del repo).

```bash
bash ../../scripts/env.sh npm install     # o `make deps` desde la raíz
```

## Arranque en local

```bash
# 1. backend arriba (ver code/api/README.md); deja Mongo y la API en 8090
# 2. front con recarga en caliente:
bash ../../scripts/env.sh npm run dev      # http://localhost:5173
```

El proxy de `vite.config.ts` manda `/api` a `127.0.0.1:8090`
(`VITE_API_TARGET` para cambiarlo). Sin backend, la app redirige a `/login` y
muestra el error de credenciales: no es un fallo del front.

## Build y despliegue

```bash
bash ../../scripts/env.sh npm run build    # tsc --noEmit + vite build → dist/
```

`dist/` lo sirve el binario: en local con `CRM_STATIC_DIR=../app/dist`; en la
imagen Docker se copia a `/app/dist`. **No hay deploy separado del front**: el
`Dockerfile` de la raíz compila esta carpeta y el backend en una sola imagen.

Orden de las variables: la URL de la API es **mismo origen** siempre; no hay
`VITE_API_URL` que configurar en producción (ese es el bug clásico de dejar
`localhost:8090` en el bundle). En desarrollo lo resuelve el proxy.

## Scripts

| Script | Qué hace |
|---|---|
| `npm run dev` | Vite con HMR en 5173 |
| `npm run build` | `tsc --noEmit` **y** build de producción (los tipos son puerta) |
| `npm run preview` | sirve `dist/` (lo usa Playwright) |
| `npm run typecheck` | solo tipos |
| `npm run test` / `test:watch` | vitest |
| `npm run e2e` | Playwright contra `vite preview` |
| `npm run i18n:check` | paridad ES/EN y literales sin traducir |

## Estructura

```
src/
├── app/          router, shell, navegación (sidebar/topbar)
├── components/   ui/ (shadcn) + piezas compartidas: data-table, page-header,
│                 empty-state, global-search (⌘K), company-picker, contact-picker
├── features/     un directorio por pantalla/agregado
│   ├── auth/         login, sesión, guarda de rutas, perfil
│   ├── dashboard/    calendario + próximas acciones
│   ├── calendar/     MonthGrid, agenda móvil, panel del día
│   ├── activities/   diálogo de actividad, histórico /activities
│   ├── next-actions/ lista agrupada por urgencia
│   ├── companies/    lista, ficha 360, formulario
│   ├── contacts/     lista, ficha, formulario
│   ├── timeline/     histórico reutilizado por empresa y contacto
│   ├── deals/        placeholder (F5: pipeline)
│   └── settings/     ajustes y perfil
├── hooks/        use-debounced-value, use-not-wired (solo placeholders)
├── lib/          api (fetch tipado), query-client, i18n, theme, dates, env
└── locales/      es/ y en/ — 9 namespaces, mismas claves en ambos
```

## Idiomas y temas

- **ES/EN** con `i18next`; el namespace se elige por pantalla
  (`t("companies:title")`). El idioma sigue la preferencia del usuario y se
  puede cambiar en `/settings?tab=profile` (la antigua `/settings/profile`
  redirige allí).
- **Tema** `system | light | dark` en `lib/theme.tsx` (persistido y respetando
  `prefers-color-scheme`).
- **Nada de literales en JSX**: `npm run i18n:check` falla si aparece texto sin
  traducir o si ES y EN no tienen las mismas claves.

## Documentación para agentes

- [`AGENTS.md`](AGENTS.md) — mapa, convenciones y trampas del front.
- [`ai_docs/SPECS.md`](ai_docs/SPECS.md) — contrato por pantalla (endpoints,
  estados, filtros).
- [`ai_docs/TESTING.md`](ai_docs/TESTING.md) — vitest con fetch simulado y e2e.
