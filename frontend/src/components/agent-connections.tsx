import { useState } from "react";
import { Copy, RefreshCw, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { request } from "@/api";
import { ErrorNote } from "@/components/common";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Field, FieldDescription } from "@/components/ui/field";

export interface AgentConnection {
  id: string;
  client_name: string;
  username: string;
  allow_send: boolean;
  created_at: number;
  last_used_at: number | null;
}

interface Props {
  path: string;
  loginUrl?: string | null;
  connections: AgentConnection[];
  reload: () => void;
  copy: (value: string, label: string) => Promise<void>;
  disabled: boolean;
}

function formatTime(seconds: number) {
  return new Date(seconds * 1000).toLocaleString();
}

export function AgentConnections({ path, loginUrl, connections, reload, copy, disabled }: Props) {
  const [selected, setSelected] = useState<AgentConnection | null>(null);
  const [revoking, setRevoking] = useState(false);
  const [error, setError] = useState("");

  async function revoke() {
    if (!selected || revoking) return;
    setRevoking(true);
    setError("");
    try {
      const result = await request<{ revoked: boolean }>(
        `${path}/connections/${encodeURIComponent(selected.id)}/revoke`, {},
      );
      if (!result.revoked) throw new Error("RustWA could not revoke this connection.");
      setSelected(null);
      toast.success("Connection revoked");
      reload();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setRevoking(false);
    }
  }

  if (!loginUrl && !connections.length) return null;
  return <section className="flex min-w-0 flex-col gap-4 border-b pb-4">
    {loginUrl && <Field>
      <h3 className="text-sm font-medium">Plugin login URL</h3>
      <div className="flex items-center gap-2">
        <code className="mono min-w-0 flex-1 break-all text-sm">{loginUrl}</code>
        <Button variant="ghost" size="icon-sm" aria-label="Copy login URL"
          onClick={() => void copy(loginUrl, "Login URL")}><Copy/></Button>
      </div>
      <FieldDescription>Enter this URL in the RustWA plugin to sign in. Each connection gets its own key.</FieldDescription>
    </Field>}
    <div className="flex items-center justify-between gap-2">
      <h3 className="text-sm font-medium">Connected clients</h3>
      <Button variant="ghost" size="sm" disabled={disabled || revoking} onClick={reload}>
        <RefreshCw/> Refresh
      </Button>
    </div>
    {connections.length === 0
      ? <FieldDescription>No plugin connections for this account.</FieldDescription>
      : <ul className="flex flex-col divide-y">
        {connections.map(connection => <li key={connection.id} className="flex flex-wrap items-center gap-3 py-3">
          <div className="min-w-0 flex-1 basis-48 break-words text-sm">
            <strong dir="auto" className="break-all">{connection.client_name}</strong>
            <p><bdi>{connection.username}</bdi> · {connection.allow_send ? "Read and send messages" : "Read only"}</p>
            <p className="text-xs text-muted-foreground">Connected {formatTime(connection.created_at)}</p>
            <p className="text-xs text-muted-foreground">
              {connection.last_used_at ? `Last used ${formatTime(connection.last_used_at)}` : "Never used"}
            </p>
          </div>
          <Button variant="outline" size="sm" disabled={disabled || revoking}
            aria-label={`Revoke connection for ${connection.client_name}`}
            onClick={() => { setError(""); setSelected(connection); }}>
            <Trash2/> Revoke
          </Button>
        </li>)}
      </ul>}
    <Dialog open={!!selected} onOpenChange={open => { if (!open && !revoking) setSelected(null); }}>
      {selected && <DialogContent>
        <DialogHeader>
          <DialogTitle>Revoke connection?</DialogTitle>
          <DialogDescription className="min-w-0 break-words">
            <bdi>{selected.client_name}</bdi> will lose access for <bdi>{selected.username}</bdi> immediately.
            Other connections keep their keys.
          </DialogDescription>
        </DialogHeader>
        <ErrorNote message={error}/>
        <DialogFooter>
          <Button variant="outline" disabled={revoking} onClick={() => setSelected(null)}>Cancel</Button>
          <Button variant="destructive" disabled={revoking} onClick={() => void revoke()}>
            {revoking ? "Revoking…" : "Revoke connection"}
          </Button>
        </DialogFooter>
      </DialogContent>}
    </Dialog>
  </section>;
}
