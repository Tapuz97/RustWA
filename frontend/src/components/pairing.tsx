import { useEffect, useState } from "react";
import { Dialog, DialogContent, DialogHeader, DialogTitle, DialogDescription, DialogFooter } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Field, FieldGroup, FieldLabel, FieldDescription } from "@/components/ui/field";
import { Tabs, TabsList, TabsTrigger, TabsContent } from "@/components/ui/tabs";
import { QrCode, Smartphone } from "lucide-react";
import PhoneInput, { getCountries, isValidPhoneNumber, type Country } from "react-phone-number-input";
import flags from "react-phone-number-input/flags";
import "react-phone-number-input/style.css";
import { ErrorNote, Loading, Status } from "@/components/common";
import { connected, localPath, request, sessionPath, type Session } from "@/api";

export function PairDialog({ open, onOpenChange, sessionId, onCreated }: {open:boolean; onOpenChange:(value:boolean)=>void; sessionId:string|null; onCreated:(session:Session)=>void}) {
  const [id,setId] = useState(""); const [phone,setPhone] = useState("");
  const [method,setMethod] = useState("qr"); const [session,setSession] = useState<Session|null>(null);
  const [code,setCode] = useState(""); const [busy,setBusy] = useState(false); const [error,setError] = useState("");
  useEffect(()=> { if(open) {setId(sessionId || ""); setSession(null); setPhone(""); setMethod("qr"); setCode("");setError("");} },[open,sessionId]);
  const activeId = session?.id || sessionId;
  useEffect(()=>{
    if (!open || !activeId) return;
    let alive = true;
    const poll = async () => {
      try {
        const fresh = await request<Session>(sessionPath(activeId));
        if (!alive) return;
        setSession(fresh); setError(fresh.error || "");
        if (fresh.pair_code_url && !connected(fresh)) {
          const result = await request<{code?:string;pairing_code?:string}>(fresh.pair_code_url).catch(()=>null);
          if (alive) setCode(result?.code || result?.pairing_code || "");
        } else setCode("");
      } catch (e) { if(alive) setError((e as Error).message); }
    };
    void poll(); const timer=setInterval(()=>void poll(),2000);
    return ()=> {alive=false; clearInterval(timer);};
  },[open,activeId]);
  useEffect(()=>{ if (open && session && connected(session)) onCreated(session); },[open,session,onCreated]);
  async function create(e: React.FormEvent) {
    e.preventDefault(); setError(""); setBusy(true);
    try { if(method==="phone"&&!isValidPhoneNumber(phone))throw new Error("Enter a valid international phone number");const result=await request<Session>("/api/v1/sessions",{id:id.trim(), ...(method==="phone"? {phone_number:phone.replace(/\D/g,"")}:{})}); setSession(result); onCreated(result); }
    catch(e){setError((e as Error).message);} finally{setBusy(false);}
  }
  async function retry(){if(!activeId)return;setBusy(true);setError(""); try {setSession(await request<Session>(`${sessionPath(activeId)}/reconnect`,{}));} catch(e){setError((e as Error).message);} finally{setBusy(false);}}
  const qr = session?.qr_url && session.qr_url.startsWith("/api/v1/") ? `${localPath(session.qr_url)}?t=${session.qr_expires_at || 0}` : "";
  return <Dialog open={open} onOpenChange={onOpenChange}><DialogContent className="max-h-[90vh] overflow-auto sm:max-w-[440px]">
    <DialogHeader><DialogTitle>{activeId ? "Link account" : "Add account"}</DialogTitle><DialogDescription>Link RustWA from WhatsApp on your phone.</DialogDescription></DialogHeader>
    {!activeId ? <form onSubmit={create} className="flex flex-col gap-4"><FieldGroup className="gap-4"><Field><FieldLabel htmlFor="session-id">Session ID</FieldLabel><Input id="session-id" value={id} onChange={e=>setId(e.target.value)} placeholder="business" required pattern="[A-Za-z0-9][A-Za-z0-9_-]{0,63}"/><FieldDescription>A stable identifier for REST and MCP.</FieldDescription></Field>
      <Tabs value={method} onValueChange={setMethod}><TabsList className="grid w-full grid-cols-2"><TabsTrigger value="qr"><QrCode/> QR code</TabsTrigger><TabsTrigger value="phone"><Smartphone/> Phone number</TabsTrigger></TabsList><TabsContent value="qr"><p className="text-muted-foreground text-sm mt-3">Scan the pairing code on your linked devices screen.</p></TabsContent><TabsContent value="phone"><Field className="mt-3"><FieldLabel htmlFor="phone-number">Phone number</FieldLabel><PhoneInput id="phone-number" defaultCountry={browserCountry()} flags={flags} value={phone || undefined} onChange={value=>setPhone(value||"")} placeholder="Phone number" required /></Field></TabsContent></Tabs></FieldGroup>
      <ErrorNote message={error}/><DialogFooter><Button variant="outline" type="button" onClick={()=>onOpenChange(false)}>Cancel</Button><Button disabled={busy || !id.trim() || (method==="phone" && !phone.trim())} type="submit">{busy?"Creating…":"Create account"}</Button></DialogFooter></form>
    : <div className="flex flex-col gap-4"><Status status={session?.status || "connecting"}/>{connected(session) ? <><p className="text-sm font-medium">Account linked</p><Button onClick={()=>onOpenChange(false)}>Done</Button></> : <>
        {code ? <div className="pair-code" aria-label="Pairing code">{code}</div> : qr ? <div className="qr"><img src={qr} alt="WhatsApp linked device QR code" /></div> : <Loading/>}
        <ol className="pair-instructions"><li>Open WhatsApp on your phone</li><li>Open Settings, then Linked devices</li><li>Choose Link a device{code ? ", then Link with phone number instead and enter the code" : " and scan the QR code"}</li></ol>
        <Button variant="outline" onClick={retry} disabled={busy}>Reconnect</Button>
        <ErrorNote message={error}/>
      </>}</div>}
  </DialogContent></Dialog>;
}

function browserCountry(): Country | undefined {
  try {
    const region = new Intl.Locale(navigator.language).maximize().region as Country | undefined;
    return region && getCountries().includes(region) ? region : undefined;
  } catch { return undefined; }
}
