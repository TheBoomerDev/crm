# UI / UX

## 1. Principio

El CRM se abre para **trabajar el día**, no para explorar datos. La pantalla de entrada es el calendario del mes; todo lo demás está a un click y nunca a más de dos.

Reglas visuales (no negociables):

1. **Una paleta neutra + un acento.** Sin degradados, sin sombras de colores, sin emojis en la interfaz. Iconos: Lucide.
2. **Densidad legible.** Filas de 40 px, no de 28. El CRM se lee, no se escanea como un log.
3. **Un solo CTA primario por pantalla.** El resto son secundarios silenciosos.
4. **Estados vacíos que enseñan**: "Aún no hay empresas. Crea la primera o importa un CSV."
5. **Nada decorativo que oculte información**: sin gráficos que no se puedan accionar.
6. **shadcn/ui por defecto**, sin recolorear cada componente. Solo tokens: `background`, `foreground`, `muted`, `border`, `primary`, `destructive`.

Al implementar la UI, cargar además `taste-gate-frontend` y `frontend-design` para criterio visual y verificación responsive.

## 2. Arquitectura del frontend

```
src/
├── main.tsx                 # QueryClientProvider, ThemeProvider, I18nProvider, Router
├── app/router.tsx
├── app/shell.tsx            # sidebar + topbar + outlet
├── components/ui/           # shadcn (generado, no editado a mano salvo necesidad)
├── components/              # propios: CompanyPicker, ActivityDialog, MonthGrid…
├── features/
│   ├── auth/                # login, sesión, guard
│   ├── companies/
│   ├── contacts/
│   ├── activities/
│   ├── deals/
│   ├── calendar/
│   ├── settings/
│   └── imports/
├── lib/
│   ├── api.ts               # fetch tipado, manejo de 401, errores normalizados
│   ├── i18n.ts
│   ├── theme.ts
│   └── dates.ts             # UTC ↔ local, inicio de semana por locale
└── locales/{en,es}/*.json
```

- Estado de servidor: **TanStack Query** (cache por clave `['companies', filters]`).
- Estado local de UI: `useState`/`useReducer`. **Sin Redux.**
- Formularios: `react-hook-form` + `zod` (schemas compartidos con los tipos de la API).
- Rutas: `react-router-dom` 7, lazy por feature.

## 3. Rutas

| Ruta | Pantalla |
|---|---|
| `/login` | Login (sin shell) |
| `/` | **Calendario del mes** + panel del día + contadores |
| `/next` | Próximas acciones (lista) — también accesible como pestaña del dashboard |
| `/companies` | Lista de empresas con filtros |
| `/companies/:id` | Ficha 360 de empresa |
| `/contacts` | Lista de contactos |
| `/contacts/:id` | Ficha de contacto |
| `/pipeline` | Tablero por etapas y línea de negocio |
| `/deals/:id` | Detalle de oportunidad |
| `/activities` | Histórico filtrable (interacciones y acciones) |
| `/settings` | Ajustes con pestañas `?tab=profile/preferences/users` (perfil del usuario actual) |
| `/settings/users` | Usuarios (solo admin) |
| `/settings/profile` | Redirige a `/settings` (enlaces antiguos) |
| `/settings/business-lines` | Líneas de negocio |
| `/settings/imports` | Importar + historial de jobs |
| `/settings/api-keys` | API keys para agentes |

Búsqueda global con `⌘K` / `Ctrl+K` (command palette): busca empresas, contactos y acciones; `Enter` navega, `⌘Enter` crea.

## 4. Pantalla principal: calendario

```
┌────────────────────────────────────────────────────────────────────────┐
│  ← [Noviembre 2026 ▾] → [Hoy]            Sin seguimiento: 4   ⏰ 3 vencidas │
├───────────────────────────────────────────┬────────────────────────────┤
│  L    M    X    J    V    S    D          │  Jueves 26 de noviembre    │
│  …                                        │  ───────────────────────   │
│  24   25   26   27   28   29   30         │  ● 09:00  Enviar propuesta │
│  ·    ·●   ·●●  ·●   ·    ·    ·          │     Acme Iberia · email    │
│                                           │     [Completar] [Posponer]  │
│                                           │  ○ 12:30  Comida con Luis  │
│                                           │     Nortec · meeting       │
│                                           │  ── Interacciones ──       │
│                                           │  ✓ 10:30 Llamada Marta     │
│                                           │     Acme Iberia · call     │
└───────────────────────────────────────────┴────────────────────────────┘
```

Especificación:

| Elemento | Comportamiento |
|---|---|
| Rejilla | 7 columnas; inicio de semana por locale (ES: lunes; EN: domingo). 5–6 filas según el mes |
| Cabecera | Nombre de mes + año con selector (mes/año); flechas ◀ ▶; botón "Hoy" deshabilitado si ya estamos en el mes actual |
| Día | Número; hoy con acento; fuera del mes en gris atenuado; click selecciona y abre panel derecho |
| Eventos en celda | Hasta 3; icono por tipo + hora + título truncado; punto de color por prioridad; "N más" |
| Color | Por **tipo** de actividad (call/email/meeting/visit/note), no por empresa (evita ruido) |
| Vencidas | Borde izquierdo `destructive`; nunca se ocultan |
| Panel del día | Lista completa, acciones rápidas por fila: completar, posponer (+1d, +3d, +1w, fecha), abrir ficha |
| Teclado | ←→ mes, ↑↓ semana, `t` hoy, `n` nueva acción en el día seleccionado |
| Zona horaria | Render local; tooltip con hora UTC en hover del evento |
| Estado vacío | "Nada agendado este día" + botón "Crear acción" |

### Próximas acciones (`/next` y pestaña)

- Secciones: **Vencidas** (rojo), **Hoy**, **Mañana**, **Esta semana**, **Más adelante**.
- Por fila: checkbox completar, título, empresa · contacto, tipo, fecha, días de retraso, prioridad.
- Orden: `due_at` ascendente, prioridad como desempate.
- Acción en línea: completar con resultado; posponer; reasignar.
- Filtros en topbar: responsable, línea de negocio, empresa, tipo.
- Vacío: "Sin acciones pendientes. Buen momento para revisar el pipeline."

## 5. Ficha de empresa

Layout de dos columnas:

- **Izquierda (principal)**: cabecera (nombre, dominio enlazado, relación, tags, owner), próxima acción destacada, timeline unificado (interacciones y acciones), y pestañas `Contactos`, `Oportunidades`, `Notas`.
- **Derecha (contexto)**: datos de empresa, líneas de negocio, contactos principales, último contacto, total pipeline abierto.
- Acciones de cabecera: `Registrar interacción`, `Nueva acción`, `Editar`, menú `…` → archivar, fusionar.

## 6. Pipeline

- Tablero de columnas por etapa con `count` y suma por moneda.
- Tarjeta de deal: título, empresa, línea de negocio, valor, próxima acción (o "sin acción" en ámbar), días sin actividad.
- Drag & drop entre columnas → `PATCH stage` + `event`. Si cae en `lost`, modal pidiendo motivo.
- Toggle "agrupar por línea de negocio".
- Sin gráficos circulares.

## 7. Listas (empresas / contactos / actividades)

- Tabla con cabecera sticky, fila clicable, selección múltiple para acciones en lote (asignar owner, etiquetar, archivar).
- Columnas configurables (persistidas en `localStorage` por usuario).
- Orden por columna; filtros en una barra superior con chips removibles.
- **Móvil**: tabla → tarjetas (no scroll horizontal). Ver `responsive-table-cards`.

## 8. Temas

- Clases `light` / `dark` sobre `<html>`; por defecto `system` (sigue `prefers-color-scheme`).
- Preferencia: `localStorage` + `users.theme` (sincroniza entre dispositivos al hacer login).
- Sin destello en la carga: script inline en `index.html` que aplica la clase antes de montar React.
- Tokens definidos con `@theme` de Tailwind 4; el switcher solo alterna clase, no reescribe variables.
- Contraste AA en ambos temas (verificar con axe en CI).

## 9. i18n

- `i18next` + `react-i18next`, recursos en `src/locales/{en,es}/{common,auth,companies,contacts,activities,deals,calendar,settings,imports}.json`.
- `fallbackLng: 'en'`; `supportedLngs: ['en','es']`.
- Idioma inicial: `users.locale` → `localStorage` → `navigator.language` → `en`.
- Fechas: `date-fns` con `es` / `enUS`; primer día de semana derivado del locale.
- Formatos: `dd MMM yyyy` en listas, `EEEE d 'de' MMMM` en panel del día (ES), equivalentes EN.
- **Gate**: script `npm run i18n:check` que falla si hay claves usadas en código ausentes en algún locale o literales de UI fuera de `t()` (heurística sobre JSX text nodes).

## 10. Accesibilidad

- Foco visible en todos los interactivos (`focus-visible:ring`).
- Calendario navegable por teclado con roles ARIA de grid.
- Formularios con `label` real (no placeholder como etiqueta) y errores asociados por `aria-describedby`.
- Diálogos con `Dialog` de shadcn (focus trap y `Esc`).
- Contraste mínimo AA; probado con `axe` en las 6 pantallas principales.

## 11. Componentes propios (los que shadcn no da)

| Componente | Función |
|---|---|
| `MonthGrid` | Rejilla del mes con eventos y navegación por teclado |
| `DayPanel` | Detalle del día seleccionado con acciones rápidas |
| `NextActionsList` | Lista agrupada por urgencia |
| `ActivityDialog` | Crear/editar interacción o acción en un solo formulario con toggle `kind` |
| `CompanyPicker` / `ContactPicker` | Combobox con búsqueda remota y "crear si no existe" |
| `BusinessLineChips` | Selección múltiple con color |
| `Timeline` | Hilo cronológico mixto (interacción vs acción) |
| `ImportWizard` | Pasos: fuente → credenciales → preview → mapeo → dry-run → importar → informe |
| `EmptyState` | Icono + una frase + un CTA |

## 12. Rendimiento percibido

El objetivo no es «ir rápido» sino **parecerlo sin mentir**: la interfaz dice lo que está pasando, cuando está pasando, con el mínimo movimiento posible.

| Espera | Qué se pinta |
|---|---|
| < 150 ms | Nada. Ni esqueleto ni spinner: un destello se lee como un fallo. |
| 150 ms – 2 s | Esqueleto con la forma del contenido en listas y fichas; spinner sólo dentro del control que disparó la acción (botón, menú de fila). |
| > 2 s o proceso | Estado explícito con texto («preparando vista previa», «importando»), nunca un spinner girando sin información. |

Reglas que sostienen la tabla:

- **Esqueleto con la forma real** (`DataTable` pinta un hueso por columna). Un placeholder genérico provoca salto de layout al llegar los datos.
- **Sin parpadeo**: `useDeferredPending` retrasa el esqueleto 150 ms y lo mantiene 300 ms mínimo. Si la respuesta llega antes del umbral, el usuario ve contenido, no un flash.
- **Refrescar no vacía la pantalla**: los datos se quedan; el `PageHeader` gira su icono y la `RefreshBar` (2 px, borde superior) avanza. El esqueleto es sólo para la primera carga.
- **Optimistic update** al completar/posponer acciones, cambiar estado desde la fila y archivar (con rollback si falla).
- **Fundido de 160 ms** al entrar contenido nuevo (tabla, estado vacío, cambio de ruta): opacidad, sin desplazar nada.
- **Presupuesto de movimiento**: UI ≤ 200 ms, sólo `transform` y `opacity`; entrada con `cubic-bezier(0.23, 1, 0.32, 1)`; nunca `ease-in`; nunca animar acciones de teclado ni hover a `scale` grande.
- **Menos movimiento se respeta**: `prefers-reduced-motion` apaga duraciones y desplazamientos (los cambios de color siguen siendo instantáneos y legibles).
- Búsqueda global con debounce 200 ms y mínimo 2 caracteres; rutas lazy; el dashboard carga solo el mes visible.

## 13. Qué no se construye en la UI (a propósito)

Kanban genérico para todo, constructor de campos, editor de plantillas de email, informes personalizables, dashboards con widgets arrastrables, onboarding con tutorial de 8 pasos. Si hace falta, se añade cuando el uso lo pida — no antes.
