import * as React from "react"
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query"
import { CopyIcon, KeyRoundIcon, PlusIcon, XIcon } from "lucide-react"
import { useTranslation } from "react-i18next"

import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { api } from "@/lib/api"
import type { AdminUser } from "@/features/users/types"

type KeySummary = { id: string; name: string; prefix: string; scopes: string[]; revoked_at: string | null }
type KeyList = { items: KeySummary[]; total: number }
type CreatedKey = { api_key: KeySummary; key: string }

export function AgentKeysDialog({ agent, onClose }: { agent: AdminUser | null; onClose: () => void }) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const [name, setName] = React.useState("MCP agent")
  const [allowWrite, setAllowWrite] = React.useState(false)
  const [secret, setSecret] = React.useState<string | null>(null)
  const [error, setError] = React.useState(false)
  const query = useQuery({
    queryKey: ["agent-api-keys", agent?.id],
    queryFn: () => api.get<KeyList>(`/api/users/${encodeURIComponent(agent!.id)}/api-keys`),
    enabled: Boolean(agent),
  })
  const create = useMutation({
    mutationFn: () => api.post<CreatedKey>(`/api/users/${encodeURIComponent(agent!.id)}/api-keys`, { name, scopes: allowWrite ? ["read", "write"] : ["read"] }),
    onSuccess: async (result) => { setSecret(result.key); await queryClient.invalidateQueries({ queryKey: ["agent-api-keys", agent?.id] }) },
    onError: () => setError(true),
  })
  const revoke = useMutation({
    mutationFn: (id: string) => api.delete<KeySummary>(`/api/api-keys/${encodeURIComponent(id)}`),
    onSuccess: async () => { await queryClient.invalidateQueries({ queryKey: ["agent-api-keys", agent?.id] }) },
  })
  if (!agent) return null
  return (
    <div role="dialog" aria-modal="true" aria-labelledby="agent-keys-title" className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4" onMouseDown={(event) => { if (event.target === event.currentTarget) onClose() }}>
      <section className="w-full max-w-lg space-y-4 rounded-lg border bg-background p-5 shadow-lg">
        <header className="flex items-start justify-between gap-3">
          <div><h2 id="agent-keys-title" className="text-lg font-semibold">{t("users:agentKeys.title")}</h2><p className="text-sm text-muted-foreground">{agent.name} · {agent.email}</p></div>
          <Button variant="ghost" size="icon-sm" aria-label={t("common:actions.close")} onClick={onClose}><XIcon className="size-4" /></Button>
        </header>
        {secret ? <div className="space-y-2 rounded-md border border-amber-500/50 bg-amber-500/5 p-3"><p className="text-sm font-medium">{t("users:agentKeys.oneTime")}</p><code className="block break-all rounded bg-muted p-2 text-xs">{secret}</code><Button size="sm" variant="outline" onClick={() => void navigator.clipboard?.writeText(secret)}><CopyIcon className="size-4" />{t("users:agentKeys.copy")}</Button><Button size="sm" onClick={() => setSecret(null)}>{t("users:agentKeys.done")}</Button></div> : null}
        <div className="space-y-2">
          <div className="flex gap-2"><Input value={name} onChange={(event) => setName(event.target.value)} aria-label={t("users:agentKeys.name")} /><Button disabled={!name.trim() || create.isPending} onClick={() => { setError(false); create.mutate() }}><PlusIcon className="size-4" />{t("users:agentKeys.create")}</Button></div>
          <label className="flex items-center gap-2 text-sm"><input type="checkbox" checked={allowWrite} onChange={(event) => setAllowWrite(event.target.checked)} />{t("users:agentKeys.allowWrite")}</label>
        </div>
        <p className="text-xs text-muted-foreground">{t("users:agentKeys.scopesReadOnly")}</p>
        {error ? <p role="alert" className="text-sm text-destructive">{t("users:agentKeys.error")}</p> : null}
        {query.isLoading ? <p className="text-sm text-muted-foreground">{t("common:table.loading")}</p> : query.isError ? <p role="alert" className="text-sm text-destructive">{t("users:agentKeys.error")}</p> : <ul className="divide-y rounded-md border">{(query.data?.items ?? []).map((key) => <li key={key.id} className="flex items-center justify-between gap-3 p-3"><div className="min-w-0"><p className="truncate text-sm font-medium">{key.name}</p><p className="font-mono text-xs text-muted-foreground">{key.prefix} · {key.scopes.join(", ")}{key.revoked_at ? ` · ${t("users:agentKeys.revoked")}` : ""}</p></div>{!key.revoked_at ? <Button size="sm" variant="outline" disabled={revoke.isPending} onClick={() => revoke.mutate(key.id)}><KeyRoundIcon className="size-4" />{t("users:agentKeys.revoke")}</Button> : null}</li>)}</ul>}
        <p className="text-xs text-muted-foreground">{t("users:agentKeys.storageNote")}</p>
      </section>
    </div>
  )
}
