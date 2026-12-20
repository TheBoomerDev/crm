import { execSync } from "node:child_process"
import { readFileSync } from "node:fs"
import path from "node:path"
import { fileURLToPath } from "node:url"

import tailwindcss from "@tailwindcss/vite"
import react from "@vitejs/plugin-react"
import { defineConfig } from "vite"

const rootDir = path.dirname(fileURLToPath(import.meta.url))
const apiTarget = "http://127.0.0.1:8090"

/**
 * Versión que se escribe en `<meta name="crm-version">` y pinta el pie del menú.
 *
 * Orden: `CRM_VERSION` del entorno (lo pasa `docker build --build-arg` en el
 * despliegue, donde no hay `.git`), si no `versión de package.json + sha corto`,
 * y si tampoco hay git, la versión pelada. Así cada commit produce una versión
 * distinta sin que nadie la escriba a mano.
 */
function buildVersion(): string {
  const pkg = JSON.parse(readFileSync(path.join(rootDir, "package.json"), "utf8")) as {
    version: string
  }
  const fromEnv = process.env.CRM_VERSION?.trim()
  if (fromEnv) return fromEnv
  try {
    const sha = execSync("git rev-parse --short=7 HEAD", {
      cwd: rootDir,
      stdio: ["ignore", "pipe", "ignore"],
    })
      .toString()
      .trim()
    const dirty =
      execSync("git status --porcelain --untracked-files=no", {
        cwd: rootDir,
        stdio: ["ignore", "pipe", "ignore"],
      })
        .toString()
        .trim() !== ""
    return `${pkg.version}+${sha}${dirty ? ".dirty" : ""}`
  } catch {
    return pkg.version
  }
}

const version = buildVersion()

// Dev server proxies the API and the MCP endpoint to the Rust binary so the
// browser keeps a single origin (no CORS in development either).
export default defineConfig({
  plugins: [
    react(),
    tailwindcss(),
    {
      name: "crm-version-meta",
      transformIndexHtml(html: string) {
        return html.replaceAll("%CRM_VERSION%", version)
      },
    },
  ],
  resolve: {
    alias: {
      "@": path.resolve(rootDir, "src"),
    },
  },
  server: {
    port: 5173,
    proxy: {
      "/api": { target: apiTarget, changeOrigin: false },
      "/mcp": { target: apiTarget, changeOrigin: false },
    },
  },
})
