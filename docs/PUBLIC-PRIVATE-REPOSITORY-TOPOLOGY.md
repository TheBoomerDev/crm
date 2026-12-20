# Topología pública y privada del CRM

## Decisión

El repositorio público y el desarrollo privado no deben convivir como ramas ocultas dentro del mismo repositorio público. En un repositorio público, las ramas, commits, pull requests y objetos alcanzables forman parte de la superficie pública.

La separación correcta es:

1. Un repositorio público para el core del CRM.
2. Un repositorio privado para el servicio gestionado y sus extensiones propietarias.
3. Un espacio privado de operaciones para despliegues, secretos, datos, backups y configuración por cliente.

## Repositorios

### `crm-core` — público

Contiene el producto que cualquier persona puede instalar y contribuir:

- Backend Rust, frontend y MCP.
- Empresas, contactos, oportunidades y actividades.
- Catálogo, ofertas, versiones e histórico.
- Reglas de descuento y simulación.
- Autorizaciones y auditoría genérica.
- Docker Compose local.
- Datos demo no sensibles.
- Documentación de instalación, API y MCP.
- CI reproducible sin credenciales privadas.

No contiene datos reales, dominios internos, claves, campañas, handoffs operativos, configuraciones de Coolify ni lógica comercial privada.

### `crm-managed` — privado

Contiene lo que permite operar el servicio gestionado:

- Billing y wallet.
- Refill, bonus y afiliados cuando estén verificados.
- Límites de workspace.
- Integraciones propietarias.
- Automatizaciones específicas de BoomerDev.
- Adaptadores que no se quieran publicar.
- Configuración de la oferta gestionada.
- Migraciones propias del servicio.

El managed debe consumir una versión etiquetada de `crm-core`. No debe mantener un fork privado permanente del core, porque eso crea dos productos que divergen sin control.

### `crm-ops` — privado

Contiene únicamente operación:

- Despliegues y manifests.
- Variables de entorno referenciadas, nunca valores secretos.
- Configuración de Coolify, Cloudflare y dominios.
- Backups y procedimientos de recuperación.
- Inventario de entornos.
- Datos comerciales y migraciones privadas.
- Evidencia de releases.

## Ramas y versiones

### Repositorio público

- `main`: última versión estable publicada.
- `dev`: integración de cambios aceptados.
- `feature/*`: trabajo público y colaboraciones.
- Tags `vX.Y.Z`: releases instalables.

Toda colaboración externa ocurre mediante pull request contra `dev`. Un release se prepara en `dev`, se verifica y se etiqueta desde `main`.

### Repositorio privado managed

- `main`: producción del servicio gestionado.
- `dev`: integración privada.
- `release/*`: candidato gestionado que fija una versión de `crm-core`.
- `feature/managed/*`: funcionalidades privadas.

### Repositorio privado ops

- `main`: operación aprobada.
- `env/dev`, `env/release` y `env/prod`: configuración no secreta por entorno.
- Los secretos viven en el gestor de secretos o en Coolify, nunca en Git.

## Cómo se comparte el core

La opción recomendada es que `crm-managed` consuma una imagen o artefacto versionado de `crm-core`:

```text
crm-core v0.2.0  →  build verificado  →  crm-managed release
```

Para extensiones privadas, preferir un servicio externo que use la API o MCP del core. Así el core sigue siendo instalable sin BoomerDev y la funcionalidad privada no se mezcla con la instalación local.

Si una extensión tiene que vivir dentro del binario, debe entrar primero como una interfaz pública estable o como un módulo opcional con una frontera clara. No se debe esconder una dependencia privada dentro del código que el self-hosted necesita para funcionar.

## Flujo de colaboración

1. Un colaborador propone un cambio en `crm-core` mediante una rama pública o un fork.
2. El cambio pasa revisión y CI públicos.
3. Se fusiona en `dev` y se crea un tag cuando está listo.
4. `crm-managed` actualiza explícitamente la versión del core.
5. `crm-managed` ejecuta sus verificaciones privadas.
6. `crm-ops` promueve el artefacto al entorno correspondiente.
7. La release registra el tag público, el commit privado y el digest desplegado.

## Migración desde el repositorio actual

El repositorio actual no debe hacerse público directamente. Su historial contiene documentación operativa y referencias internas. Primero hay que:

1. Clasificar archivos públicos, privados y mixtos.
2. Auditar el historial completo, no solo el árbol actual.
3. Crear un export limpio del core permitido.
4. Eliminar datos, handoffs y referencias de perfiles privados.
5. Crear el repositorio público desde ese baseline.
6. Añadir una política de contribución y un `SECURITY.md`.
7. Verificar que el build público no necesita credenciales de BoomerDev.
8. Crear una release inicial con versión propia.
9. Conectar `crm-managed` al tag público elegido.

No se debe hacer `git push --mirror` del repositorio actual hacia un repositorio público antes de completar esa auditoría.

## Regla de producto

El core público debe poder funcionar como CRM single-user sin wallet, Stripe, afiliados ni servicios privados. El managed puede añadir monetización y operación mediante servicios separados, pero no puede ser un requisito oculto del core.
