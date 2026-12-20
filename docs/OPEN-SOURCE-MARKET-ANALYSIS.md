# Mercado de un CRM open source AI-first

**Fecha de investigación:** 2026-12-20
**Decisión:** evaluar la conversión del CRM interno en proyecto open source + servicio gestionado pay-per-use.

## Veredicto ejecutivo

Sí existe mercado, pero no para otro CRM genérico con MCP. La categoría de CRM open source agent-first ya tiene varios proyectos visibles y algunos crecen rápido. El producto debe diferenciarse como:

> **El CRM open source donde los agentes gestionan oportunidades, preparan ofertas y aplican reglas de descuento auditables.**

La tesis comercial recomendada es **open core + managed execution**:

- Self-hosted: aplicación completa para una cartera o usuario, sin monedero, Stripe, afiliados ni dependencia de Cargoffer.
- Gestionado: workspace alojado, agentes y conectores incluidos, monedero de créditos para acciones de pago y sistema de afiliados.
- Cobrar por acciones que generan coste o valor medible, no por cada consulta CRUD.

## 1. Evidencia de mercado

### La categoría existe y se está formando

GitHub API, consultada el 2026-12-19, muestra estos repositorios:

| Proyecto | Estrellas | Licencia publicada | Señal |
|---|---:|---|---|
| Twenty | 62.450 | `NOASSERTION` en API; revisar licencia antes de reutilizar | Líder open source generalista |
| SuiteCRM | 5.926 | AGPL-3.0 | Producto maduro y amplio |
| EspoCRM | 3.741 | AGPL-3.0 | CRM self-hosted consolidado |
| Relaticle | 1.980 | AGPL-3.0 | CRM AI con MCP y multi-workspace |
| Comp AI CRM | 12.492 | MIT | Competidor directo agent-first |
| NakatomiCRM | 15 | MIT | Headless, MCP, REST y A2A |
| ANOSF CRM | 0 | MIT | CRM agent-native reciente |
| Open CRM | 1 | MIT | MCP, esquema dinámico y undo |

Estas cifras prueban interés y competencia, no demanda pagadora. Las estrellas son una señal de atención, no ingresos ni retención.

### Competencia directa

- **Comp AI CRM** ya comunica “open source CRM designed for AI agents” y usa un agente persistente como usuario principal.
- **Relaticle** ofrece MCP integrado, REST, Claude, ChatGPT, multi-workspace y aprobación humana.
- **NakatomiCRM** ocupa el espacio de CRM headless agent-first con MCP, REST, A2A, políticas y auditoría.
- **ANOSF CRM** combina UI, REST, MCP y CLI con un único servicio, permisos y auditoría reversible.
- **Open CRM** añade MCP, claves con scopes, esquema configurable, webhooks y undo de cambios de agentes.
- **Twenty** ha convertido AI y créditos de workspace en parte de su oferta gestionada: publica $9 por usuario/mes en Pro, $39 en Organization y un nivel Enterprise desde $50k/año.

Conclusión: “MCP integrado”, “self-hosted” y “AI-first” ya son mensajes ocupados.

## 2. Espacio de diferenciación

El CRM interno tiene una pieza defendible que los competidores revisados no presentan como eje principal:

### Sistema comercial de ofertas y descuentos

- Catálogo de productos y servicios.
- Ofertas ligadas a oportunidades.
- Líneas con cantidades, precio, moneda y descuento.
- Versiones inmutables.
- Histórico de enviado, aceptado y rechazado.
- Reglas automáticas con prioridad, vigencia y límites.
- Explicación de por qué una regla se aplicó o fue rechazada.
- Excepciones bloqueadas hasta aprobación.

La posición no debe ser “CRM para agentes”, sino:

> **Sales execution system for agents: customer memory + opportunity state + governed commercial actions.**

En español:

> **CRM comercial para agentes: memoria de clientes, oportunidades y ofertas con descuentos controlados.**

Esto permite vender un resultado empresarial: el agente prepara una propuesta válida dentro de las reglas comerciales y deja evidencia revisable.

## 3. Cliente inicial probable

### Segmento P0

- Fundadores y equipos B2B pequeños.
- Agencias y consultoras con venta basada en propuestas.
- Equipos de 1–10 personas que venden servicios repetibles.
- Empresas que ya usan Claude, ChatGPT, Cursor o agentes propios.
- Equipos que quieren datos en su servidor y no desean pagar por asiento.

### Segmento P1

- Partners de implementación que necesitan un CRM extensible.
- Equipos comerciales de transporte y logística.
- Empresas con tarifas, excepciones y descuentos que requieren autorización.
- Integradores que quieran desplegar instancias para sus clientes.

### Segmentos que no conviene perseguir al principio

- Enterprise que exige SSO, SLA, auditorías y procurement desde el primer día.
- Equipos que solo buscan un CRM tradicional con marketing automation.
- Usuarios que no tienen un agente ni una API que automatizar.
- Empresas que esperan WhatsApp, email marketing, facturación e inventario en el MVP.

## 4. Modelo de producto

### Self-hosted open source

Debe funcionar sin cuenta BoomerDev y sin red externa:

- Un usuario o una cartera pequeña.
- MongoDB local o empaquetado con Docker Compose.
- MCP local y API local.
- Saldo deshabilitado.
- Créditos ilimitados o coste cero para acciones locales.
- Importación y exportación disponibles.
- Datos demo reproducibles.

El self-hosted no debe parecer una versión mutilada. Debe resolver de verdad el caso single-user.

### Gestionado por BoomerDev

- Workspace alojado.
- Backups, actualizaciones y observabilidad.
- MCP remoto con onboarding sencillo.
- Conectores que consumen servicios externos.
- Acciones de investigación, enriquecimiento, generación o envío con coste.
- Créditos y límites por workspace.
- Aprobaciones, roles y auditoría ampliados.
- Afiliados y reparto de comisión.

## 5. Monedero y créditos

El monedero no forma parte del código actual del CRM. La auditoría Kanban `t_050d69a6` verificó el wallet operativo de BoomerDev en `grupo2/email-template-engine`, pero esa lógica aún no está integrada en este repositorio.

### Hechos verificados del wallet de BoomerDev

- Tres bolsas: `planBalance`, `promoBalance` y `packsBalance`.
- Consumo en orden `planBalance → promoBalance → packsBalance`.
- Reserva en dos fases: `pending → confirmed` o `pending → reverted`.
- Refund de una operación fallida devuelve cada importe a su bolsa de origen.
- AutoRefill opt-in, con pack, umbral, PaymentIntent `off_session` y ventana mínima de 10 minutos.
- Bonus de fidelidad del 5% por mes consecutivo, limitado a 6 meses (+30%).
- El bonus se basa en el pack configurado para AutoRefill y caduca a los 90 días.
- Packs verificados: 500/9 €, 2.000/29 €, 5.000/69 €, 10.000/119 € y 25.000/249 €.
- Referidos: 100 créditos para cada parte al aplicar el código; 500 créditos para el afiliado después de la primera factura pagada.
- Compras, webhooks y recompensas tienen claves de idempotencia separadas.
- No se localizó un clawback operativo para créditos de un pack después de un refund monetario de Stripe.
- No se localizaron emails transaccionales operativos para refill, bonus, saldo bajo, expiración, pago fallido o afiliados.

Estas reglas pertenecen al wallet de BoomerDev y no deben atribuirse al CRM hasta diseñar su integración multi-tenant y sus límites de despliegue.

### Alcance real del CRM actual

El repositorio implementa actualmente:

- Empresas, contactos, oportunidades, actividades y próximas acciones.
- API REST y MCP con lectura y escritura controladas.
- Catálogo de productos o servicios.
- Ofertas vinculadas a oportunidades.
- Versiones de oferta e histórico de eventos.
- Reglas de descuento, simulación y límites de aprobación.

El repositorio no implementa actualmente:

- Enriquecimiento externo.
- Investigación web.
- Envío de email, WhatsApp u otros canales.
- Jobs autónomos de agentes con facturación.
- Generación de PDF como operación facturable.
- Wallet, Stripe, afiliados o auto-refill.

Por tanto, no deben presentarse como funcionalidades monetizables existentes las acciones de investigación, enriquecimiento, envío o generación externa. Son posibilidades futuras y requieren producto, coste operativo y código propio.

### Candidatos de cobro que sí encajan con el alcance actual

| Evento | Encaje | Decisión provisional |
|---|---|---|
| Leer, buscar o escribir datos | Bajo | Incluir en self-hosted y managed; no cobrar por operación |
| Simular descuento | Bajo | Incluir; es necesario para trabajar sin fricción |
| Crear borradores de oferta | Bajo | Incluir; los usuarios pueden iterar |
| Crear una versión final de oferta | Medio | Candidato para una cuota incluida o un límite amplio |
| Enviar o aceptar una oferta | Medio | Solo si el flujo gestionado añade una acción real de servicio |
| Crear un contacto | Bajo | No cobrar |
| Crear un lead u oportunidad | Bajo | No cobrar; es un registro de negocio |
| Día activo de un agente MCP | Medio | Candidato simple para managed, pendiente de definir y medir |

La primera versión gestionada debería tener un solo medidor, si se decide usar créditos. No conviene cobrar a la vez por usuario, lead, oferta, llamada MCP y evento de auditoría.

La hipótesis más limpia para validar es una mensualidad con créditos incluidos y un medidor de **día activo de agente**. Ese día debe contar solo para un agente que realiza actividad MCP significativa, no por abrir la UI ni por crear manualmente un contacto. Debe incluir un límite mensual y mostrar el consumo antes de aplicar el cobro.

La creación de un lead no debe ser un evento facturable. La aplicación no debe penalizar la higiene de datos ni empujar a retrasar el registro de una oportunidad. Si en el futuro se añade una acción explícita de calificación, se evaluará como una funcionalidad separada y no como consecuencia automática de cambiar el estado del lead.

Para el CRM, las unidades de cobro siguen pendientes de decisión. El wallet de BoomerDev aporta la infraestructura de saldo, refill, bonus e idempotencia; no decide qué eventos del CRM deben consumir créditos. Tampoco aporta emails transaccionales listos para reutilizar.

Stripe documenta los billing credits como créditos prepagados o promocionales para productos de uso medido. No deben presentarse como dinero electrónico, saldo transferible o medio de pago para terceros.

### Afiliados

La comisión monetaria debe vivir solo en la versión gestionada:

- Código o enlace de afiliado.
- Atribución con ventana definida.
- Comisión solo tras pago cobrado y fuera de reembolso.
- Estado `lead → converted → payable → paid → clawed_back`.
- Ledger de comisión separado del wallet del cliente.
- Stripe Connect solo después de comprobar fiscalidad, KYC, refunds y chargebacks.

La recompensa inicial puede ser crédito del producto. Es más simple que pagar dinero y reduce el coste operativo del programa.

## 6. Open source y licencias

La Open Source Definition exige redistribución libre, obras derivadas y ausencia de discriminación por campo de uso. Por tanto, si se llama open source, no se puede impedir que un tercero aloje el software o cobre por servicios alrededor de él.

Recomendación:

- **Apache-2.0** para el core si se busca adopción por integradores.
- MIT para SDKs, ejemplos y wrappers pequeños.
- Código privado para billing gestionado, conectores operados por BoomerDev, afiliados y control plane.
- No mezclar secretos, dominios, datos de Cargoffer ni configuraciones internas.
- Revisar la licencia de cada dependencia antes de publicar.

AGPL sería válida como open source, pero reduce la libertad de integradores comerciales y complica una estrategia de ecosistema amplio. No es la opción recomendada para el core si queremos que consultoras lo redistribuyan.

## 7. Posicionamiento SEO/GEO/AEO AI-first

### Mensaje principal

**H1 recomendado:**

> Open Source AI CRM with MCP for Agent-Driven Sales

**Subtítulo:**

> Self-host a CRM where AI agents manage companies, contacts, opportunities and governed offers. Use the managed cloud when you need hosted agents, external actions and pay-per-use credits.

**Versión española:**

> CRM open source con MCP para ventas dirigidas por agentes. Aloja tus datos, deja que los agentes gestionen oportunidades y controla ofertas y descuentos con reglas auditables.

### Mensajes de búsqueda prioritarios

P0:

- open source AI CRM
- self-hosted AI CRM
- CRM with MCP server
- CRM for AI agents
- agent-native CRM
- open source CRM for Claude and ChatGPT
- self-hosted CRM for small business
- AI sales CRM open source

P1 diferenciadores:

- AI CRM with quote approval
- CRM discount rules
- agentic sales pipeline
- open source quote management CRM
- CRM offer versioning
- governed AI sales agent
- CRM with audit trail for AI agents
- MCP CRM for proposals and discounts

P2 verticales:

- logistics sales CRM open source
- freight quote CRM
- transport pricing approval CRM
- agency proposal CRM with AI agents

### Arquitectura de contenido

Cada página debe responder una pregunta concreta y contener documentación ejecutable:

1. `/open-source-ai-crm/` — categoría principal.
2. `/self-hosted-ai-crm/` — instalación, Docker y límites.
3. `/mcp-crm/` — tools, scopes, ejemplos y seguridad.
4. `/crm-for-ai-agents/` — modelo mental agent-first.
5. `/ai-sales-crm/` — pipeline, tareas y ofertas.
6. `/crm-discount-rules/` — reglas, límites, aprobaciones y simulación.
7. `/open-source-crm-vs-twenty/` — comparación verificable.
8. `/open-source-crm-vs-relaticle/` — comparación verificable.
9. `/open-source-crm-vs-suitecrm/` — licencias, complejidad y despliegue.
10. `/managed-ai-crm-pricing/` — créditos, ejemplos y límites.

La página debe ofrecer respuesta directa en el primer párrafo, tablas comparables, ejemplos curl/MCP, JSON-LD, `llms.txt`, `llms-full.txt`, OpenAPI y enlaces a GitHub.

### Query fan-out que debemos cubrir

- ¿Qué CRM open source tiene MCP?
- ¿Qué CRM self-hosted pueden usar Claude o ChatGPT?
- ¿Cuál permite que un agente cree y actualice oportunidades?
- ¿Cómo controlo los descuentos que aplica un agente de ventas?
- ¿Cómo audito una oferta generada por IA?
- ¿Puedo autoalojar el CRM sin pagar por usuario?
- ¿Qué CRM cobra por uso de agentes en lugar de por asiento?
- ¿Qué diferencia hay entre un CRM AI-first y un CRM con chatbot?

## 8. Go-to-market de validación

No asumiría que las estrellas se convierten en clientes. Validaría en cuatro gates:

### Gate 1 — Atención técnica

- Landing y GitHub públicos.
- Docker Compose funcionando en menos de 10 minutos.
- MCP conectado en Claude Code, ChatGPT o Cursor.
- 20 usuarios técnicos que completen el quickstart.

### Gate 2 — Uso repetido

- 10 instalaciones reales.
- 5 usuarios que vuelvan durante cuatro semanas.
- 3 usuarios que conecten un agente real.
- 3 casos de uso de oferta/descuento documentados.

### Gate 3 — Disposición a pagar

- Ofrecer managed beta a 10 equipos.
- Cobrar por créditos desde el primer uso de acciones externas.
- Medir activación, créditos consumidos, margen y repetición.
- No regalar indefinidamente las acciones costosas.

### Gate 4 — Afiliados

- Activarlo solo cuando haya pagos repetidos.
- Empezar con crédito de producto, no comisión monetaria.
- Añadir Stripe Connect tras verificar volumen, refunds y requisitos fiscales.

## 9. Métricas que decidirían continuar

| Métrica | Señal para continuar |
|---|---:|
| Instalaciones que completan quickstart | ≥ 30% de quienes empiezan |
| Conexión MCP tras instalar | ≥ 25% |
| Usuarios activos a 30 días | ≥ 15% de instalaciones identificables |
| Equipos que crean una oferta | ≥ 20% de activados |
| Conversión self-hosted → managed | ≥ 3–5% inicial |
| Margen bruto por workspace gestionado | ≥ 70% antes de afiliados |
| Uso repetido de acciones pagadas | ≥ 2 ciclos mensuales |

Son umbrales de decisión internos, no benchmarks de mercado.

## 10. Recomendación final

Proceder, pero con un producto distinto al CRM interno:

1. Crear un repositorio público neutral y genérico.
2. Mantener el CRM Cargoffer como distribución privada.
3. Hacer que el primer diferenciador sea **governed agentic sales**, no simplemente MCP.
4. Abrir el core self-hosted single-user con coste cero.
5. Reservar wallet, conectores costosos, ejecución remota y afiliados para managed.
6. Validar primero con una beta pequeña y pay-per-use real.
7. No invertir todavía en una gran campaña SEO; publicar primero documentación, GitHub, MCP y dos casos de uso medibles.

La oportunidad es razonable, pero la categoría agent-first ya se está llenando. La ventaja de BoomerDev será la ejecución comercial concreta: ofertas, descuentos, aprobaciones, trazabilidad y créditos con costes claros.

## Fuentes

- S-001 — GitHub API, repositorios y metadatos: `https://api.github.com/repos/trycompai/crm`, `https://api.github.com/repos/relaticle/relaticle`, `https://api.github.com/repos/twentyhq/twenty`, `https://api.github.com/repos/espocrm/espocrm`, `https://api.github.com/repos/suitecrm/SuiteCRM`, consultado 2026-12-19.
- S-002 — Comp AI CRM README: `https://github.com/trycompai/crm`.
- S-003 — Relaticle README: `https://github.com/relaticle/relaticle`.
- S-004 — NakatomiCRM README: `https://github.com/mrdulasolutions/NakatomiCRM`.
- S-005 — ANOSF CRM README: `https://github.com/anosf/crm`.
- S-006 — Open CRM README: `https://github.com/housewithbricks/open-crm`.
- S-007 — Twenty pricing: `https://twenty.com/pricing`.
- S-008 — EspoCRM open source: `https://www.espocrm.com/open-source/`.
- S-009 — SuiteCRM pricing: `https://suitecrm.com/pricing/`.
- S-010 — Stripe billing credits: `https://docs.stripe.com/billing/subscriptions/usage-based/billing-credits`.
- S-011 — Stripe Connect charges: `https://docs.stripe.com/connect/charges`.
- S-012 — Open Source Initiative, Open Source Definition: `https://opensource.org/osd`.
- S-013 — GitHub, open source funding trends: `https://github.blog/open-source/maintainers/4-trends-shaping-open-source-funding-and-what-they-mean-for-maintainers/`.
- S-014 — BoomerDev read-only consultation, wallet evidence: `grupo1/socialcutter/code/src/services/wallet_service.py`, `grupo1/onelink/code/api/src/models/wallet.ts`, `grupo1/onelink/code/api/src/models/walletLedger.ts`, `grupo1/onelink/code/api/src/routes/stripe.ts`, consultation record dated 2026-12-20.

## Límites

- GitHub stars miden atención pública, no ingresos.
- No se dispone de una encuesta primaria de compradores para este producto.
- Las cifras de mercado publicadas por consultoras no se usan como TAM porque sus definiciones y denominadores no son comparables.
- El programa de afiliados monetario de `onelink` no quedó verificado como código operativo.
- Los precios de créditos son hipótesis para validar, no precios finales.
