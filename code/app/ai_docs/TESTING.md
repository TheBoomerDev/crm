# TESTING — frontend

Dos niveles, y cada uno prueba lo suyo:

| Nivel | Qué cubre | Herramienta |
|---|---|---|
| Componente/pantalla | cableado: URLs de la API, filtros en la URL, estados, mutaciones | **vitest + Testing Library** |
| Bundle real | arranque, guardas de sesión, formulario de login | **Playwright** contra `vite preview` |

## Regla: se simula la red, no el negocio

Nunca se mockean hooks ni componentes internos. Se sustituye `fetch` y se
devuelve el **mismo JSON que produce la API**:

```ts
function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  })
}

vi.stubGlobal("fetch", vi.fn(async (input) => {
  const url = String(input)
  if (url.startsWith("/api/activities")) return jsonResponse({ items: ACTIVITIES, next_cursor: null, total: 2 })
  return jsonResponse({ items: [], next_cursor: null })
}))

afterEach(() => vi.unstubAllGlobals())
```

Y se envuelve igual que la app real:

```tsx
<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
  <MemoryRouter initialEntries={["/activities"]}>
    <ActivitiesPage />
  </MemoryRouter>
</QueryClientProvider>
```

`retry: false` es obligatorio: si no, un test de error tarda segundos en fallar.

## Qué sí merece un test

1. **URL de la petición**: que un filtro acabe en `?status=done` y en la query
   string de `/api/activities`.
2. **Fixture que omite lo que omite el serializador**: si el backend no envía
   una lista vacía, el fixture del test **tampoco** debe incluirla. Un fixture
   siempre completo esconde el `undefined.length` que solo aparece con datos
   reales (pasó con `emails_secondary` en la ficha de contacto: pantalla en
   blanco con datos de verdad, verde en la suite).
3. **Mutación optimista real**: la fila desaparece del DOM **antes** de que
   resuelva la promesa; si falla, reaparece.
4. **Estados**: carga (skeleton), vacío (con CTA) y error (con reintento).
5. **Reglas de formulario**: título vacío no llama a `fetch`; email inválido no
   envía; `kind=task` exige fecha.
6. **Enlaces**: un `409` con `details.duplicate.company_id` enlaza a la empresa.
7. **Zona/formatos**: el mismo ISO se pinta distinto en `es` y en `en` sin romper.

## Qué no merece un test

- Estilos, colores o márgenes: eso se verifica en el navegador (ver abajo).
- Que shadcn renderice un `<button>`.
- Snapshots completos de páginas: cambian con cada copy y no protegen nada.
- Datos mock de negocio metidos en el componente: si el test necesita inventar
  un hook, la pantalla está mal factorizada.

## Playwright (2 tests)

Corren contra `vite preview` **sin backend**, así que prueban lo que el bundle
puede demostrar solo: la app monta, el título es correcto, la guarda manda a
`/login`, el formulario valida sin red y no hay excepciones JS (los errores de
red esperados se filtran del registro de consola).

```bash
bash ../../scripts/env.sh npx playwright test
```

## Verificación visual con datos reales

Los tests no ven layout. Para una pantalla nueva, con el CRM levantado:

1. Login con `fetch('/api/auth/login', {credentials:'include'})` desde la propia
   página (cookies `httpOnly`; no se teclea la contraseña).
2. Comprobar el DOM con medidas reales, no a ojo:
   `el.scrollWidth > el.clientWidth + 1` detecta truncado;
   `document.documentElement.scrollWidth === clientWidth` descarta scroll lateral.
3. Captura a 1400 px y a 390 px. En móvil debe verse la variante de tarjetas o la
   agenda, nunca la tabla de 7 columnas.

## Comandos

```bash
bash ../../scripts/env.sh npm run test        # 98 tests
bash ../../scripts/env.sh npm run test:watch
bash ../../scripts/env.sh npm run typecheck
cd ../.. && make i18n                         # paridad ES/EN
make gate                                     # todo, incluido Playwright
```
