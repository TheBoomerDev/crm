# Goal: CRM open core + managed AI actions

## Objetivo medible
Convertir el CRM en un core público autoalojable y una edición managed privada, con wallet opcional y un sistema de cobro por acciones de agente barato, trazable e idempotente, sin introducir funciones que el CRM no tenga ni romper el flujo single-user.

## Principios cerrados

- El self-hosted funciona sin cuenta BoomerDev, Stripe, wallet ni servicios privados.
- Las lecturas humanas y consultas MCP no se cobran.
- Las acciones de agente `POST`/`PUT` pueden consumir pocos créditos si el catálogo de operaciones es explícito.
- Crear contactos, leads u oportunidades no se factura automáticamente por crear el registro.
- El coste se asocia a la acción realizada por el agente, no a una etiqueta artificial del dato.
- Cada consumo tiene idempotencia, ledger, reserva y reversión ante fallo.
- No se añaden enriquecimiento, email, WhatsApp, investigación o PDF salvo que un subgoal los convierta primero en una funcionalidad aprobada y verificable.
- Un repositorio público no contiene ramas privadas. El código privado vive en repositorios separados.
- Cada release managed fija un tag o digest verificable del core público.

## Árbol de goals

```text
G0 CRM open core + managed AI actions
├── G1 Modelo de cobro basado en acciones actuales
│   ├── G1.1 Inventario de endpoints y tools MCP escribibles
│   ├── G1.2 Catálogo de operaciones y coste por acción
│   └── G1.3 Reglas de UX, límites, ledger y reversión
├── G2 Wallet BoomerDev e integración managed
│   ├── G2.1 Contrato de tres bolsas, refill y bonus
│   ├── G2.2 Contrato de afiliados y estados verificables
│   └── G2.3 Gaps: clawback, emails y límites de autoRefill
├── G3 Repositorios, visibilidad y releases
│   ├── G3.1 Auditoría de historial y allowlist pública
│   ├── G3.2 Diseño de crm-core, crm-managed y crm-ops
│   └── G3.3 Flujo de tags, artefactos, digest y promoción
├── G4 Implementación por slices
│   ├── G4.1 Meter y ledger de acciones de agente
│   ├── G4.2 Flag self-hosted/managed y wallet boundary
│   └── G4.3 Export público limpio y CI/release
└── G5 Verificación independiente y cierre
    ├── G5.1 Verificación de contratos y costes
    ├── G5.2 Auditoría de exposición pública y secretos
    └── G5.3 Smoke managed + self-hosted y release evidence
```

## Dependencias

- G1 y G2 pueden investigarse en paralelo.
- G3 puede investigarse en paralelo, pero su export se ejecuta después de la auditoría.
- G4 empieza solo cuando G1, G2 y G3 tengan contratos cerrados.
- G5 empieza solo cuando G4 tenga artefactos verificables.
- Ningún subgoal puede inventar endpoints, costes, campos o flujos: debe marcar `[GAP]`.

## Definición de hecho del goal raíz

- Existe una especificación de operaciones cobrables basada en endpoints/tools reales.
- El coste de cada acción de agente está versionado y aparece antes o después del consumo.
- `POST`/`PUT` idempotente no duplica el débito al reintentarse.
- Fallos y reversiones devuelven el saldo correctamente.
- Self-hosted no inicializa Stripe ni requiere wallet.
- El core público no contiene datos, secretos ni dependencias privadas.
- Managed fija una versión pública concreta y conserva evidencia de su release.
- Se verifican ambos caminos con comandos y salidas reales.
