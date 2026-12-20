import { useEffect, useRef, useState } from "react";
import { Avatar, AvatarImage, AvatarFallback } from "@/components/ui/avatar";
import { humanJid, imageUrl, request, sessionPath } from "@/api";

interface Entry { url: string | null; expires: number; pending?: Promise<string | null> }
const avatars = new Map<string, Entry>();
const MAX_AVATARS = 240;

function loadAvatar(session: string, chat: string): Promise<string | null> {
  const key = `${session}\0${chat}`;
  const cached = avatars.get(key);
  if (cached?.pending) return cached.pending;
  if (cached && cached.expires > Date.now()) return Promise.resolve(cached.url);
  if (avatars.size >= MAX_AVATARS) avatars.delete(avatars.keys().next().value!);
  const entry: Entry = { url: null, expires: Date.now() + 60_000 };
  avatars.set(key, entry);
  entry.pending = request<{url:string|null;status:string}>(`${sessionPath(session)}/chats/${encodeURIComponent(chat)}/avatar`)
    .then(data => imageUrl(data.url)).catch(()=>null).then(url => {
      entry.url = url; entry.pending = undefined; entry.expires = Date.now() + (url ? 600_000 : 120_000); return url;
    });
  return entry.pending;
}

export function ChatAvatar({ session, chat, immediate=false }: {session:string;chat:string;immediate?:boolean}) {
  const ref = useRef<HTMLSpanElement>(null);
  const [image,setImage]=useState<string|null>(null);
  useEffect(()=>{
    let alive=true; setImage(null);
    const fetchAvatar=()=>void loadAvatar(session,chat).then(url=>{if(alive)setImage(url)});
    if(immediate || typeof IntersectionObserver === "undefined") {fetchAvatar(); return()=>{alive=false;};}
    const observer=new IntersectionObserver(entries=>{if(entries.some(entry=>entry.isIntersecting)){observer.disconnect();fetchAvatar();}},{rootMargin:"80px"});
    if(ref.current)observer.observe(ref.current);
    return()=>{alive=false;observer.disconnect();};
  },[session,chat,immediate]);
  return <span ref={ref} className="chat-avatar"><Avatar className="size-10 rounded-lg">{image&&<AvatarImage src={image} alt="" onLoadingStatusChange={status=>{if(status==="error")setImage(null);}}/>}<AvatarFallback className="rounded-lg text-xs">{humanJid(chat).slice(0,2).toUpperCase()}</AvatarFallback></Avatar></span>;
}
