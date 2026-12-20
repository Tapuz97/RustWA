import { useCallback, useEffect, useState, type ReactNode } from "react";
import { AlertCircle, Inbox, LoaderCircle } from "lucide-react";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Avatar, AvatarFallback, AvatarImage } from "@/components/ui/avatar";
import { Button } from "@/components/ui/button";
import { imageUrl, request } from "@/api";

export function ErrorNote({ message, onRetry }: {message?: string | null; onRetry?: () => void}) {
  if (!message) return null;
  return <Alert variant="destructive" className="flex items-start gap-2"><AlertCircle size={16}/><AlertDescription className="flex-1">{message}{onRetry && <Button variant="link" size="sm" onClick={onRetry}>Retry</Button>}</AlertDescription></Alert>;
}
export function Empty({ title, detail, children }: {title: string; detail?: string; children?: ReactNode}) {
  return <div className="empty-state"><Inbox size={24} strokeWidth={1.5}/><h3>{title}</h3>{detail && <p>{detail}</p>}{children}</div>;
}
export function Loading() { return <div className="loading" role="status"><LoaderCircle className="animate-spin" size={16}/> Loading…</div>; }
export function Status({ status }: {status?: string}) {
  const value = status || "unknown";
  return <span className="connection-status"><i className={`status-dot ${value === "connected" || value === "running" ? "online" : /pair|connect|wait/i.test(value) && !/disconnected/i.test(value) ? "pending" : "offline"}`}/>{value.replaceAll("_", " ")}</span>;
}
export function PersonAvatar({ name, picture }: {name: string; picture?: string | null}) {
  const src = imageUrl(picture);
  return <Avatar className="size-10 rounded-lg">{src && <AvatarImage src={src} alt=""/>}<AvatarFallback className="rounded-lg text-xs">{name.slice(0,2).toUpperCase() || "WA"}</AvatarFallback></Avatar>;
}
export function useResource<T>(path: string | null) {
  const [state, setState] = useState<{data: T | null; error: string; loading: boolean}>({data:null,error:"",loading:!!path});
  const [revision, setRevision] = useState(0);
  const reload = useCallback(() => setRevision((v) => v + 1), []);
  useEffect(() => {
    let alive = true;
    setState({data:null,error:"",loading:!!path});
    if (path) request<T>(path).then(data => { if (alive) setState({data,error:"",loading:false}); }).catch(e => { if (alive) setState({data:null,error:String(e.message || e),loading:false}); });
    return () => {alive = false;};
  }, [path, revision]);
  return { ...state, reload };
}
export function Panel({ title, detail, children, actions }: {title:string; detail?:string; children:ReactNode; actions?:ReactNode}) {
  return <section className="settings-panel"><div className="panel-heading"><div><h2>{title}</h2>{detail && <p>{detail}</p>}</div>{actions}</div><div className="panel-body">{children}</div></section>;
}
