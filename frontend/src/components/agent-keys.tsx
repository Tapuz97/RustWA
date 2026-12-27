import { useEffect, useState } from "react";
import { Copy, Eye, EyeOff, KeyRound, RefreshCw, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { nameOf, request, sessionPath, type Deployment, type Session } from "@/api";
import { AgentConnections, type AgentConnection } from "@/components/agent-connections";
import { LoginUsers } from "@/components/login-users";
import { ErrorNote, Loading, Panel, useResource } from "@/components/common";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Field, FieldDescription, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";

interface AgentKey {
  configured: boolean;
  allow_send: boolean;
  token?: string;
  agent_url?: string;
  last_used_at?: number;
  login_url?: string | null;
  connections?: AgentConnection[];
}

const confirmations = {
  rotate: {
    label: "Rotate key",
    detail: "The current manual key will stop working immediately. Update each client using that key. Plugin sign-ins keep their own keys.",
  },
  revoke: {
    label: "Revoke key",
    detail: "Clients using the manual key will lose access. To end a plugin sign-in, revoke its connection separately.",
  },
  send: {
    label: "Allow sending",
    detail: "Anyone with this key will be able to send real WhatsApp messages from this account.",
  },
};

async function copy(value: string, label: string) {
  try {
    await navigator.clipboard.writeText(value);
    toast.success(`${label} copied`);
  } catch {
    toast.error("Clipboard unavailable. Select the text to copy it manually.");
  }
}

interface AgentKeysProps {
  sessions: Session[];
  selectedId: string | null;
  deployment: Deployment;
}

export function AgentKeys({ sessions, selectedId, deployment }: AgentKeysProps) {
  const [accountId, setAccountId] = useState(selectedId);
  const [loginEnabled, setLoginEnabled] = useState(false);
  const [revision, setRevision] = useState(0);
  const session = sessions.find(item => item.id === accountId) ?? sessions[0];
  return <>
    <Panel title="Agent keys" detail="Manage MCP and REST access for each WhatsApp account.">
      {session ? <>
        <Field>
          <FieldLabel htmlFor="agent-account">WhatsApp account</FieldLabel>
          <select id="agent-account" className="select-control" value={session.id}
            onChange={event => setAccountId(event.target.value)}>
            {sessions.map(item => <option key={item.id} value={item.id}>{nameOf(item)} ({item.status})</option>)}
          </select>
        </Field>
        <AccountKeys key={`${session.id}:${revision}`} session={session} deployment={deployment}
          onLoginEnabled={setLoginEnabled}/>
      </> : <FieldDescription>Add a WhatsApp account in Accounts to manage its keys.</FieldDescription>}
    </Panel>
    {session && loginEnabled && <LoginUsers sessions={sessions} onChange={() => setRevision(value => value + 1)}/>}
  </>;
}

function AccountKeys({ session, deployment, onLoginEnabled }: {
  session: Session;
  deployment: Deployment;
  onLoginEnabled: (enabled: boolean) => void;
}) {
  const path = `${sessionPath(session.id)}/agent-key`;
  const { data, loading, error, reload } = useResource<AgentKey>(path);
  const localHost = deployment.mcp_url.replace(/\/mcp$/, "") || "http://127.0.0.1:18093";
  const base = (data?.agent_url || localHost).replace(/\/+$/, "").replace(/\/agent$/, "");
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [confirmation, setConfirmation] = useState<keyof typeof confirmations | null>(null);
  const [failure, setFailure] = useState("");

  useEffect(() => {
    if (data) onLoginEnabled(!!data.login_url);
  }, [data, onLoginEnabled]);

  useEffect(() => {
    function hide() {
      if (document.hidden) setToken("");
    }
    document.addEventListener("visibilitychange", hide);
    return () => document.removeEventListener("visibilitychange", hide);
  }, []);

  async function reveal() {
    setBusy(true);
    setFailure("");
    try {
      const result = await request<AgentKey>(`${path}?reveal=true`);
      if (!result.token) {
        reload();
        return;
      }
      if (!document.hidden) setToken(result.token);
    } catch (err) {
      setFailure((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  async function change(action: "generate" | "read" | keyof typeof confirmations) {
    setConfirmation(null);
    setBusy(true);
    setFailure("");
    setToken("");
    try {
      if (action === "revoke") {
        await request<AgentKey>(`${path}/revoke`, {});
      } else if (action === "send" || action === "read") {
        await request<AgentKey>(`${path}/permissions`, { allow_send: action === "send" });
      } else {
        await request<AgentKey>(path, { allow_send: action === "rotate" && !!data?.allow_send });
      }
      toast.success(action === "revoke" ? "Key revoked" : action === "generate" ? "Key generated" :
        action === "rotate" ? "Key rotated" : "Permissions updated");
    } catch (err) {
      setFailure((err as Error).message);
    } finally {
      reload();
      setBusy(false);
    }
  }

  return <>
    <ErrorNote message={error} onRetry={reload}/>
    <ErrorNote message={failure}/>
    {loading && <Loading/>}
    {data && <AgentConnections path={path} loginUrl={data.login_url} connections={data.connections ?? []}
      reload={reload} copy={copy} disabled={busy}/>}
    {data && <h3 className="text-sm font-medium">Manual key</h3>}
    {data && !data.configured && <>
      <FieldDescription>Generate a read-only key for clients that authenticate directly with a bearer token.</FieldDescription>
      <Button className="self-start" disabled={busy} onClick={() => void change("generate")}><KeyRound/> Generate key</Button>
    </>}
    {data?.configured && <>
      <Field>
        <FieldLabel htmlFor="agent-key">Bearer key</FieldLabel>
        <div className="flex gap-2">
          <Input id="agent-key" readOnly value={token || "••••••••••••••••"} autoComplete="off" spellCheck={false}
            className="mono" onFocus={event => event.target.select()}/>
          <Button variant="outline" size="icon" aria-label={token ? "Hide key" : "Show key"} disabled={busy}
            onClick={() => token ? setToken("") : void reveal()}>
            {token ? <EyeOff/> : <Eye/>}
          </Button>
          <Button variant="outline" size="icon" aria-label="Copy key" disabled={!token || busy}
            onClick={() => void copy(token, "Key")}><Copy/></Button>
        </div>
        <FieldDescription>Use this key for direct REST or MCP requests. Plugin sign-ins receive separate keys.</FieldDescription>
        {data.last_used_at && <FieldDescription>Last used {new Date(data.last_used_at * 1000).toLocaleString()}</FieldDescription>}
      </Field>
      <Field>
        <FieldLabel htmlFor="agent-permission">Permissions</FieldLabel>
        <select id="agent-permission" className="select-control" disabled={busy}
          value={data.allow_send ? "send" : "read"}
          onChange={event => event.target.value === "send" ? setConfirmation("send") : void change("read")}>
          <option value="read">Read conversations and messages</option>
          <option value="send">Read and send messages</option>
        </select>
      </Field>
      <div className="flex flex-wrap gap-2">
        <Button variant="outline" size="sm" disabled={busy} onClick={() => setConfirmation("rotate")}><RefreshCw/> Rotate key</Button>
        <Button variant="outline" size="sm" disabled={busy} onClick={() => setConfirmation("revoke")}><Trash2/> Revoke key</Button>
      </div>
    </>}
    <div className="border-t pt-4">
      <h3 className="mb-2 text-sm font-medium">{data?.agent_url ? "Agent endpoints" : "Endpoints on the RustWA host"}</h3>
      {[["MCP", "mcp"], ["REST API", "api/v1"]].map(([label, suffix]) => {
        const endpoint = `${base}/agent/${suffix}`;
        return <div key={suffix} className="flex flex-wrap items-center gap-2 py-1 text-sm">
          <span className="w-16">{label}</span>
          <code className="mono min-w-0 flex-1 break-all">{endpoint}</code>
          <Button size="icon-sm" variant="ghost" aria-label={`Copy ${label} endpoint`}
            onClick={() => void copy(endpoint, label)}><Copy/></Button>
        </div>;
      })}
      <FieldDescription className="mt-2">{data?.agent_url
        ? "Use these endpoints with a bearer key."
        : "For external agents, use a separate HTTPS proxy that forwards only these agent routes. The dashboard URL is private."}</FieldDescription>
    </div>
    <Dialog open={!!confirmation} onOpenChange={open => { if (!open) setConfirmation(null); }}>
      {confirmation && <DialogContent>
        <DialogHeader>
          <DialogTitle>{confirmations[confirmation].label} for {nameOf(session)}?</DialogTitle>
          <DialogDescription>{confirmations[confirmation].detail}</DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button variant="outline" onClick={() => setConfirmation(null)}>Cancel</Button>
          <Button variant={confirmation === "revoke" ? "destructive" : "default"} disabled={busy}
            onClick={() => void change(confirmation)}>{confirmations[confirmation].label}</Button>
        </DialogFooter>
      </DialogContent>}
    </Dialog>
  </>;
}
