import { useState, type FormEvent } from "react";
import { Pencil, Trash2, UserPlus } from "lucide-react";
import { toast } from "sonner";
import { connected, nameOf, request, type Session } from "@/api";
import { ErrorNote, Loading, Panel, useResource } from "@/components/common";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Field, FieldDescription, FieldLabel, FieldLegend, FieldSet } from "@/components/ui/field";
import { Input } from "@/components/ui/input";

interface LoginUser {
  username: string;
  accounts: { id: string; allow_send: boolean }[];
}

type Action = { type: "create" } | { type: "edit" | "revoke"; user: LoginUser };
const endpoint = "/api/v1/login-users";

export function LoginUsers({ sessions, onChange }: { sessions: Session[]; onChange: () => void }) {
  const { data, loading, error, reload } = useResource<{ users: LoginUser[] }>(endpoint);
  const [action, setAction] = useState<Action | null>(null);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState("");
  const user = action && action.type !== "create" ? action.user : null;
  const accounts = sessions.map(session => ({ id: session.id, name: nameOf(session), offline: !connected(session) }));
  // Keep existing grants visible even when the account inventory has changed.
  for (const grant of user?.accounts ?? []) {
    if (!accounts.some(account => account.id === grant.id)) {
      accounts.push({ id: grant.id, name: grant.id, offline: true });
    }
  }

  function open(next: Action) {
    setFailure("");
    setAction(next);
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!action || busy) return;
    const form = event.currentTarget;
    const fields = new FormData(form);
    setFailure("");
    setBusy(true);
    try {
      if (action.type === "revoke") {
        const path = `${endpoint}/${encodeURIComponent(action.user.username)}/revoke`;
        const result = await request<{ revoked: boolean }>(path, {});
        if (!result.revoked) throw new Error("RustWA could not revoke this login.");
      } else {
        const grants = accounts.flatMap(({ id }) => {
          const permission = fields.get(`access-${id}`);
          return permission === "read" || permission === "send" ? [{ id, allow_send: permission === "send" }] : [];
        });
        if (!grants.length) {
          setFailure("Select at least one WhatsApp account.");
          return;
        }
        const password = String(fields.get("password") ?? "");
        const length = new TextEncoder().encode(password).length;
        if ((!user || password) && (length < 12 || length > 1024)) {
          setFailure("Enter a password of 12–1,024 UTF-8 bytes.");
          return;
        }
        const username = user?.username ?? String(fields.get("username"));
        if (!user && data?.users.some(login => login.username === username)) {
          setFailure("This username already exists. Edit the existing login instead.");
          return;
        }
        await request(endpoint, { username, accounts: grants, ...(password && { password }) });
      }
      toast.success(action.type === "revoke" ? "Login revoked" : action.type === "create" ? "Login created" : "Login updated");
      setAction(null);
      reload();
      onChange();
    } catch (err) {
      setFailure((err as Error).message);
    } finally {
      const passwordField = form.elements.namedItem("password");
      if (passwordField instanceof HTMLInputElement) passwordField.value = "";
      setBusy(false);
    }
  }

  return <Panel title="Plugin logins" detail="Manage users and their access across all WhatsApp accounts."
    actions={<Button size="sm" disabled={!data || busy} onClick={() => open({ type: "create" })}>
      <UserPlus/> Add login
    </Button>}>
    {loading && <Loading/>}
    <ErrorNote message={error} onRetry={reload}/>
    {data?.users.length === 0 && <FieldDescription>No plugin logins yet.</FieldDescription>}
    {data && <ul className="divide-y">
      {data.users.map(login => <li key={login.username} className="flex flex-wrap items-start gap-3 py-3">
        <div className="min-w-0 flex-1 basis-48 break-words text-sm">
          <strong>{login.username}</strong>
          {login.accounts.map(grant => <p key={grant.id} className="text-muted-foreground">
            <bdi>{accounts.find(account => account.id === grant.id)?.name ?? grant.id}</bdi>
            {" · "}{grant.allow_send ? "Read and send" : "Read only"}
          </p>)}
        </div>
        <div className="flex gap-2">
          <Button size="sm" variant="outline" aria-label={`Edit login for ${login.username}`}
            onClick={() => open({ type: "edit", user: login })}><Pencil/> Edit</Button>
          <Button size="sm" variant="outline" aria-label={`Revoke login for ${login.username}`}
            onClick={() => open({ type: "revoke", user: login })}><Trash2/> Revoke</Button>
        </div>
      </li>)}
    </ul>}
    <Dialog open={!!action} onOpenChange={value => { if (!value && !busy) setAction(null); }}>
      {action && <DialogContent className="max-h-[90dvh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>{action.type === "revoke" ? "Revoke plugin login?" : user ? "Edit plugin login" : "Add plugin login"}</DialogTitle>
          <DialogDescription className="min-w-0 break-words">
            {action.type === "revoke"
              ? `Remove ${action.user.username} and revoke all of their plugin connections.`
              : user ? "Changing permissions or the password revokes this user’s existing connections. They’ll need to sign in again."
              : "Give this user a login for the selected WhatsApp accounts."}
          </DialogDescription>
        </DialogHeader>
        <form className="flex min-w-0 flex-col gap-4" onSubmit={submit} autoComplete="off">
          {action.type !== "revoke" && <>
            <Field>
              <FieldLabel htmlFor="login-username">Username</FieldLabel>
              <Input id="login-username" name="username" readOnly={!!user} defaultValue={user?.username}
                required maxLength={64} pattern="[a-zA-Z0-9@._\-]+" autoComplete="off" disabled={busy}/>
              {!user && <FieldDescription>Use letters, digits, periods, underscores, hyphens or @.</FieldDescription>}
            </Field>
            <Field>
              <FieldLabel htmlFor="login-password">{user ? "New password" : "Password"}</FieldLabel>
              <Input id="login-password" name="password" type="password" required={!user}
                autoComplete="new-password" disabled={busy}/>
              <FieldDescription>{user ? "Leave blank to keep the current password. " : ""}Use 12–1,024 UTF-8 bytes.</FieldDescription>
            </Field>
            <FieldSet className="gap-3">
              <FieldLegend variant="label">WhatsApp access</FieldLegend>
              {accounts.map(account => {
                const grant = user?.accounts.find(item => item.id === account.id);
                return <Field key={account.id}>
                  <FieldLabel htmlFor={`login-access-${account.id}`} className="break-words">
                    <bdi>{account.name}</bdi>{account.offline && " (offline)"}
                  </FieldLabel>
                  <select id={`login-access-${account.id}`} name={`access-${account.id}`}
                    className="select-control" disabled={busy}
                    defaultValue={!grant ? "none" : grant.allow_send ? "send" : "read"}>
                    <option value="none">No access</option>
                    <option value="read">Read only</option>
                    <option value="send">Read and send</option>
                  </select>
                </Field>;
              })}
            </FieldSet>
          </>}
          <ErrorNote message={failure}/>
          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={() => setAction(null)}>Cancel</Button>
            <Button type="submit" disabled={busy} variant={action.type === "revoke" ? "destructive" : "default"}>
              {action.type === "revoke" ? "Revoke login" : user ? "Save changes" : "Create login"}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>}
    </Dialog>
  </Panel>;
}
