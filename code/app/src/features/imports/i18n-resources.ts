import i18n from "@/lib/i18n"

import en from "@/locales/en/imports.json"
import es from "@/locales/es/imports.json"

/**
 * Namespace `imports` (EN/ES).
 *
 * El registro canónico de namespaces vive en `@/lib/i18n`, que en esta tarea
 * está fuera del alcance acordado (otros cambios en vuelo lo tocan). Mientras
 * tanto el namespace se añade aquí, al importar la pantalla, con el mismo
 * `addResourceBundle` que usa i18next internamente: las claves son las mismas
 * y `scripts/i18n_check.mjs` ya valida la paridad EN/ES leyendo `src/locales`.
 *
 * Integración definitiva (una línea por idioma en `src/lib/i18n.ts`):
 *   imports: enImports,   // dentro de `en`
 *   imports: esImports,   // dentro de `es`
 */
const BUNDLES = { en, es } as const

for (const [language, bundle] of Object.entries(BUNDLES)) {
  if (!i18n.hasResourceBundle(language, "imports")) {
    i18n.addResourceBundle(language, "imports", bundle, true, true)
  }
}

export const IMPORTS_NS = "imports" as const
