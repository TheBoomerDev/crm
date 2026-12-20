/**
 * Pages Function: proxy `/api/*` to the Rust backend.
 *
 * Why a proxy and not an absolute API base:
 *
 * - The SPA uses relative paths (`fetch("/api/…", { credentials: "include" })`)
 *   and the crate issues `SameSite=Lax; HttpOnly` cookies. Serving the SPA from
 *   Pages and the API from another host would turn every call into a cross-site
 *   request: the cookie would not travel and the login would break.
 * - With this function the browser only ever talks to the Pages origin, so the
 *   cookie stays first-party and no CORS preflight exists.
 *
 * Contract: `API_ORIGIN` is a Pages environment variable (production and
 * preview), e.g. `https://crm-api.example.com`, with no trailing slash and no
 * path. Without it the function fails loudly instead of silently proxying to
 * nothing.
 *
 * Scope: only `/api/*` is proxied. `/mcp`, `/health` and the static assets are
 * served by Pages (assets) or must be called against the backend host directly.
 */

const HOP_BY_HOP = new Set([
  "connection",
  "keep-alive",
  "proxy-authenticate",
  "proxy-authorization",
  "te",
  "trailer",
  "transfer-encoding",
  "upgrade",
  "content-length",
  "host",
]);

function jsonError(status, code, message) {
  return new Response(JSON.stringify({ code, status, message }), {
    status,
    headers: { "content-type": "application/json; charset=utf-8" },
  });
}

export async function onRequest(context) {
  const { request, env } = context;

  const origin = typeof env.API_ORIGIN === "string" ? env.API_ORIGIN.trim() : "";
  if (!origin) {
    // 500 and not 502: the deployment is misconfigured, the backend is fine.
    return jsonError(
      500,
      "api_origin_missing",
      "API_ORIGIN no está configurado en el proyecto de Pages",
    );
  }

  const incoming = new URL(request.url);
  const upstream = new URL(incoming.pathname + incoming.search, origin);

  const headers = new Headers();
  for (const [name, value] of request.headers) {
    if (!HOP_BY_HOP.has(name.toLowerCase())) {
      headers.set(name, value);
    }
  }
  // The backend's CSRF guard compares `Origin` with CRM_CORS_ORIGINS; keep the
  // browser's value (the Pages origin) and let the backend decide.
  const originHeader = request.headers.get("origin");
  if (originHeader) headers.set("origin", originHeader);
  // Tell the backend who the client really talked to (logs and redirects).
  headers.set("x-forwarded-host", incoming.host);
  headers.set("x-forwarded-proto", incoming.protocol.replace(":", ""));

  const method = request.method.toUpperCase();
  const hasBody = method !== "GET" && method !== "HEAD";
  // El cuerpo se buferea en vez de reenviar el ReadableStream: en el runtime de
  // Workers el stream funcionaría, pero Node (y por tanto `wrangler pages dev` o
  // cualquier prueba local) exige `duplex: "half"`. La API no tiene subidas
  // grandes —el import por fichero no está implementado—, así que el coste es
  // despreciable y el proxy se comporta igual en los dos entornos.
  const body = hasBody ? await request.arrayBuffer() : undefined;

  let response;
  try {
    response = await fetch(upstream.toString(), {
      method,
      headers,
      body,
      // The SPA handles redirects itself (401 → /login?next=…): never follow.
      redirect: "manual",
    });
  } catch (error) {
    return jsonError(
      502,
      "service_unavailable",
      `el backend no responde: ${error instanceof Error ? error.message : "error"}`,
    );
  }

  const out = new Headers();
  for (const [name, value] of response.headers) {
    if (name.toLowerCase() === "set-cookie") continue;
    out.set(name, value);
  }
  // `set-cookie` must be appended one by one so multiple cookies survive.
  const cookies =
    typeof response.headers.getSetCookie === "function"
      ? response.headers.getSetCookie()
      : [response.headers.get("set-cookie")].filter(Boolean);
  for (const cookie of cookies) out.append("set-cookie", cookie);

  return new Response(response.body, {
    status: response.status,
    statusText: response.statusText,
    headers: out,
  });
}
