import { useState } from "react";
import { Copy, Pencil, RefreshCw, Smartphone } from "lucide-react";
import { toast } from "sonner";
import { request, sessionPath, type Profile } from "@/api";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, DialogTrigger } from "@/components/ui/dialog";
import { Field, FieldDescription, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";

function phoneEditor(path: string) {
  const session = document.querySelector<HTMLMetaElement>('meta[name="rustwa-business-session"]')?.content;
  const link = document.querySelector<HTMLMetaElement>('meta[name="rustwa-business-editor"]')?.content;
  if (!session || path !== sessionPath(session) || !link?.startsWith("/") || /[\\\s]/.test(link)) return;
  const url = new URL(link, location.origin);
  if (url.origin === location.origin) return url.href;
}

type Props = {
  path: string;
  name: string | null | undefined;
  onChange: (name: string) => void;
  disabled: boolean;
};

export function BusinessName({ path, name, onChange, disabled }: Props) {
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState("");
  const [checking, setChecking] = useState(false);
  const [status, setStatus] = useState("");
  const editor = phoneEditor(path);
  const desired = draft.trim();
  const length = Array.from(desired).length;
  const valid = length > 0 && length <= 75;

  async function copyName() {
    try {
      await navigator.clipboard.writeText(desired);
      toast.success("Business name copied");
    } catch {
      setStatus("Select the name and copy it manually.");
    }
  }

  async function checkName() {
    setChecking(true);
    setStatus("");
    try {
      const profile = await request<Profile>(`${path}/profile`);
      const current = profile.business_name?.trim();
      if (!current) {
        setStatus("WhatsApp did not return a business name. Check again later.");
        return;
      }
      onChange(current);
      if (open) {
        setStatus(current === desired
          ? "WhatsApp confirms this business name."
          : "WhatsApp still reports a different business name. Check again after saving on the phone.");
      } else {
        toast.success("Business name refreshed");
      }
    } catch (error) {
      setStatus((error as Error).message);
    } finally {
      setChecking(false);
    }
  }

  return <Field>
    <FieldLabel>Business name</FieldLabel>
    <div className="flex flex-wrap items-center gap-2">
      <span className="min-w-0 flex-1 break-words" dir="auto">{name || "Unavailable from WhatsApp"}</span>
      <Dialog open={open} onOpenChange={value => {
        setOpen(value);
        setDraft(name || "");
        setStatus("");
      }}>
        <DialogTrigger asChild>
          <Button type="button" variant="outline" size="sm" disabled={disabled || checking}>
            <Pencil/> Edit
          </Button>
        </DialogTrigger>
        <DialogContent className="max-h-[90dvh] overflow-y-auto">
          <DialogHeader>
            <DialogTitle>Edit business name</DialogTitle>
            <DialogDescription>Save the public name in WhatsApp Business on your primary phone.</DialogDescription>
          </DialogHeader>
          <Field>
            <FieldLabel htmlFor="business-name">New business name</FieldLabel>
            <div className="flex items-center gap-2">
              <Input id="business-name" dir="auto" required value={draft} disabled={checking}
                aria-invalid={!valid} onChange={event => {
                  setDraft(event.target.value);
                  setStatus("");
                }}/>
              <Button type="button" variant="outline" disabled={!valid || checking} onClick={copyName}>
                <Copy/> Copy
              </Button>
            </div>
            <FieldDescription>{valid ? `${length} of 75 characters` : "Enter 1–75 characters."}</FieldDescription>
          </Field>
          <ol className="list-decimal space-y-2 pl-5 text-sm">
            <li>Open WhatsApp Business on the primary phone. Go to <strong>Settings → Profile → Business name</strong>.</li>
            <li>Enter the name above and tap <strong>Save</strong>.</li>
            <li>Return here and check the name WhatsApp reports.</li>
          </ol>
          {editor && <Button asChild variant="outline">
            <a href={editor} target="_blank" rel="noopener noreferrer"><Smartphone/> Open phone editor</a>
          </Button>}
          <p className="min-w-0 break-words text-sm">Reported by WhatsApp <strong dir="auto">{name || "Unavailable"}</strong></p>
          <p className="text-sm" role="status">{status}</p>
          <DialogFooter showCloseButton>
            <Button type="button" disabled={!valid || checking} onClick={checkName}>
              <RefreshCw/> {checking ? "Checking…" : "Check WhatsApp"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
      <Button type="button" variant="outline" size="sm" onClick={checkName} disabled={disabled || checking}>
        <RefreshCw/> Refresh
      </Button>
    </div>
    <FieldDescription>Customers may see this name on your WhatsApp business profile.</FieldDescription>
    {!open && status && <p className="text-sm" role="status">{status}</p>}
  </Field>;
}
