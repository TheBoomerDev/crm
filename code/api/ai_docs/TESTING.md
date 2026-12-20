# TESTING — backend

**Regla única: nunca se mockea la base de datos.** Los tests de integración
levantan un `mongo:7` efímero por test, aplican los índices de producción y usan
los servicios reales. Un mock de Mongo confirma el mock, no el producto.

## Estrategia por capa

| Capa | Cómo se prueba | Dónde |
|---|---|---|
| Reglas de negocio (invariantes, transiciones) | servicio contra Mongo real | `tests/activities_domain.rs`, `tests/companies_domain.rs` |
| Contrato HTTP (status, cuerpo, cabeceras) | router de producción con `tower::ServiceExt::oneshot` | `tests/*_routes.rs` |
| Cableado del router (`/api/*` montado, auth, 404 JSON) | `router::build` completo | `tests/router_wiring.rs` |
| Auth y sesiones | login→me→refresh→logout con cookies reales | `tests/auth_e2e.rs`, `tests/auth_sessions.rs` |
| Aceptación del PRD | los casos P1-P6 / A1-A6 / C1-C8 tal cual | `tests/*_acceptance.rs` |
| Índices | `ensure_indexes` idempotente + tabla esperada | `tests/db_indexes.rs` |
| CLI | el binario compilado (`CARGO_BIN_EXE_crm`) | `tests/seed.rs` |

## Arnés: contenedor efímero

`tests/common/mod.rs` expone `MongoContainer::start()` (puerto libre + nombre
único) y `remove()`; cada fixture lo llama en `Drop`, así que el contenedor
desaparece aunque el test falle por pánico:

```rust
struct Harness { container: MongoContainer, db: Database }

impl Harness {
    async fn start() -> Self {
        let container = MongoContainer::start();
        container.wait_until_ready().await;
        let connection = connect_with(&container.uri(), DATABASE).await.unwrap();
        ensure_indexes(&connection.db).await.unwrap();
        Self { container, db: connection.db }
    }
}

impl Drop for Harness {
    fn drop(&mut self) { self.container.remove(); }
}
```

Después de la suite completa: `docker ps -a --format '{{.Names}}' | grep -c crm-`
debe devolver **0**.

## Qué NO asertar

- **Estado global del host**: «no hay contenedores ajenos», «el puerto 8090 está
  libre», «no hay procesos crm». En paralelo con otras suites falla sin que el
  test tenga un bug. Comprueba solo tu contenedor; el estado global lo mira el
  gate con la máquina en reposo.
- **Reloj real** en tests de calendario: usa `CalendarService::with_clock(db, now)`
  con un instante fijo (`2026-11-26T12:00:00Z`). Si no, «hoy/mañana/vencida»
  cambian según cuándo se ejecute la suite.
- **Orden de campos en JSON**: compara valores, no cadenas serializadas.
- **Tiempos como umbral duro con el host cargado**: mide, imprime el valor y deja
  holgura (p. ej. 5.000 actividades en un mes → 240-271 ms medidos, umbral 500 ms).

## Cobertura por umbrales

Los volúmenes que el PRD exige se miden de verdad y se imprimen:

| Caso | Medido | Umbral |
|---|---|---|
| 10.000 empresas, `GET /api/companies?limit=50` | 45-53 ms | < 200 ms |
| 10.000 contactos, `GET /api/contacts?limit=50` | 36-46 ms | < 200 ms |
| 5.000 actividades en un mes, `GET /api/calendar` | 240-271 ms | < 500 ms |

## Añadir un test

1. Elige la capa: ¿regla de negocio (servicio) o contrato (ruta)? No mezcles.
2. Copia el `Harness` de la suite vecina; no inventes otro arnés.
3. Nombra el test con la **regla**, no con el método: `do_not_contact_blocks_a_new_task_but_not_a_past_interaction`.
4. Si el test descubre un comportamiento que contradice la doc, actualiza la doc
   (`ai_docs/SPECS.md` y `docs/API.md`) en el mismo cambio.
5. Ejecuta la suite sola (`cargo test --test <nombre>`) y luego `cargo test`
   completo: un test puede pasar aislado y romper por contaminación de estado.
