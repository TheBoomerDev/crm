# Migraciones de esquema

MongoDB no impone esquema, pero un cambio de datos (un campo nuevo, un dominio
normalizado, un valor de enum renombrado) sí tiene que ejecutarse **una sola
vez** y quedar registrado. Esta carpeta contiene esos cambios.

## Convención

- Un archivo por cambio: `NNNN_slug.json`.
  - `NNNN`: cuatro dígitos, sin huecos (`0001`, `0002`, …).
  - `slug`: minúsculas, dígitos y `_` (`backfill_domain`, `normalize_emails_v2`).
- Los archivos se aplican en orden de número, al arrancar la API, después de
  `ensure_indexes()`.
- Cada archivo aplicado se registra en la colección `schema_migrations`
  (`_id` = nombre sin `.json`, `version`, `name`, `description`, `steps`,
  `applied_at`). Un archivo ya registrado se salta: el arranque es idempotente.
- No se escribe JavaScript: `mongod` no acepta `$where`/`eval` del lado servidor
  desde 4.2. Los pasos son declarativos y los ejecuta el driver.

## Formato

```json
{
  "description": "Normaliza el dominio de las empresas importadas de Twenty",
  "steps": [
    {
      "collection": "companies",
      "filter": { "source": "twenty", "domain": { "$exists": true } },
      "update": { "$set": { "domain": "REEMPLAZAR" } }
    }
  ]
}
```

- `description` (opcional): texto libre para humanos; se copia al registro.
- `steps` (obligatorio, no vacío): lista de escrituras **en orden**.
  - `collection`: colección destino.
  - `filter` (opcional, por defecto `{}`): qué documentos tocar.
  - `update`: **uno** de
    - `update`: documento de operadores (`$set`, `$unset`, `$rename`, …);
    - `pipeline`: array de etapas de agregación (`$set` con expresiones, …).

## Reglas de redacción

1. **Idempotente**: si el script se aplica dos veces (porque un paso falló y el
   proceso se reinició antes de registrar el archivo), el resultado debe ser el
   mismo. Prefiere `$set` calculado, evita `$inc`.
2. **Sin transacciones**: un `mongod` suelto (el de `docker-compose` en
   desarrollo) no es replica set, así que no hay `session.start_transaction()`.
   Los pasos se ejecutan de forma secuencial y `schema_migrations` se escribe
   solo cuando **todos** los pasos terminaron: si uno falla, el archivo queda
   pendiente y se reintenta en el siguiente arranque.
3. **Nunca borra**: igual que la política de importación, una migración no
   elimina documentos; como mucho marca (`deleted_at`) o rellena.
4. **Sin secretos**: el archivo se versiona. Nada de cadenas de conexión ni
   credenciales.

## Desarrollo

```bash
# levantado el Mongo de desarrollo (27027)
cd code/api && cargo run   # aplica pendientes al arrancar
```

El directorio se resuelve en este orden: `CRM_MIGRATIONS_DIR`, la carpeta
`migrations/` del crate y, si no existe, `./migrations` relativa al directorio
de trabajo (útil dentro del contenedor).

Los tests de integración (`tests/db_indexes.rs`) montan un `mongo:7` efímero,
aplican una migración de ejemplo desde un directorio temporal y comprueban que
la segunda pasada no reaplica nada.
