import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { createRoot } from "react-dom/client";
import { Toaster, toast } from "sonner";
import { ArrowLeft, Check, CheckCheck, ChevronLeft, ChevronRight, Code2, Copy, MessageCircle, MoreHorizontal, Plus, RefreshCw, Search, Send, Settings2, Smartphone } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Field, FieldLabel } from "@/components/ui/field";
import { Empty, ErrorNote, Loading, PersonAvatar, Status } from "@/components/common";
import { ChatAvatar } from "@/components/chat-avatar";
import { PairDialog } from "@/components/pairing";
import { PhoneNumberField, normalizedPhone } from "@/components/phone-number-field";
import { isPossiblePhoneNumber } from "react-phone-number-input";
import { SettingsView } from "@/components/settings";
import { connected, humanJid, mcpUrl, nameOf, recipient, request, sessionPath, timestamp, type Chat, type Health, type Message, type Session } from "@/api";
import logo from "../../brand/rustwa-mark.svg?inline";
import "./index.css";
import "./layout.css";

type MobilePanel = "accounts" | "chats" | "thread";
const apiTools = ["health", "list_sessions", "get_session", "create_session", "reconnect_session", "disconnect_session", "list_chats", "list_messages", "send_message"];

function ApiDialog({open,onOpenChange}:{open:boolean;onOpenChange:(o:boolean)=>void}) {
  return <Dialog open={open} onOpenChange={onOpenChange}><DialogContent className="sm:max-w-[560px] max-h-[85vh] overflow-auto"><DialogHeader><DialogTitle>API &amp; MCP</DialogTitle><DialogDescription>Connect an agent to RustWA using Streamable HTTP.</DialogDescription></DialogHeader><Field><FieldLabel>MCP endpoint</FieldLabel><div className="flex gap-2"><Input aria-label="MCP endpoint" readOnly value={mcpUrl} className="font-mono"/><Button variant="outline" size="icon" aria-label="Copy MCP endpoint" onClick={()=>void navigator.clipboard.writeText(mcpUrl).then(()=>toast.success("Copied"),()=>toast.error("Clipboard unavailable"))}><Copy/></Button></div></Field><p className="text-muted-foreground text-sm">For a remote instance, use an SSH tunnel to the server. REST and MCP share the same linked account sessions.</p><div className="code-example"><code>codex mcp add rustwa --url {mcpUrl}</code></div><h3 className="font-medium">Messaging tools</h3><div className="tool-list">{apiTools.map(t=><code key={t}>{t}</code>)}</div><a href="https://github.com/Tapuz97/RustWA#connect-an-ai-agent" target="_blank" rel="noopener noreferrer" className="text-primary text-sm underline underline-offset-4">Connection guide and REST reference</a></DialogContent></Dialog>;
}

function NewChatDialog({open,onOpenChange,onSelect}:{open:boolean;onOpenChange:(open:boolean)=>void;onSelect:(jid:string)=>void}){
  const [phone,setPhone]=useState("");
  const [value,setValue]=useState("");
  const [useJid,setUseJid]=useState(false);
  const [error,setError]=useState("");
  useEffect(()=>{if(open){setPhone("");setValue("");setUseJid(false);setError("");}},[open]);
  function submit(e:FormEvent){
    e.preventDefault();
    const number=normalizedPhone(phone);
    const jid=useJid?recipient(value):isPossiblePhoneNumber(number)?`${number.slice(1)}@s.whatsapp.net`:"";
    if(!jid||!/@(?:s\.whatsapp\.net|lid|g\.us)$/.test(jid)){
      setError(useJid?"Enter a direct or group chat JID":"Enter a valid phone number");return;
    }
    onSelect(jid);onOpenChange(false);
  }
  return <Dialog open={open} onOpenChange={onOpenChange}>
    <DialogContent><DialogHeader><DialogTitle>New conversation</DialogTitle><DialogDescription>Enter the recipient’s phone number or chat JID.</DialogDescription></DialogHeader>
      <form className="flex flex-col gap-4" onSubmit={submit}>
        <Field data-invalid={!!error}>
          <div className="flex items-center justify-between gap-2">
            <FieldLabel htmlFor="recipient">{useJid?"Chat JID":"Recipient"}</FieldLabel>
            <Button variant="link" size="xs" type="button" className="h-auto px-0" onClick={()=>{setUseJid(!useJid);setError("");}}>{useJid?"Use phone number":"Use chat JID"}</Button>
          </div>
          {useJid?<Input id="recipient" value={value} required onChange={e=>setValue(e.target.value)} placeholder="123456789@g.us" aria-invalid={!!error}/>:
            <PhoneNumberField id="recipient" value={phone} required invalid={!!error} onChange={setPhone}/>}
        </Field>
        <ErrorNote message={error}/><DialogFooter><Button type="button" variant="outline" onClick={()=>onOpenChange(false)}>Cancel</Button><Button type="submit">Open conversation</Button></DialogFooter>
      </form>
    </DialogContent>
  </Dialog>;
}

function ChatActions({open,onOpenChange,session,chat,refresh}:{open:boolean;onOpenChange:(o:boolean)=>void;session:string;chat:string;refresh:()=>void}){
  const [busy,setBusy]=useState(false),[error,setError]=useState("");
  async function apply(action:string,extra?:object){setBusy(true);setError("");try{await request(`${sessionPath(session)}/chats/${encodeURIComponent(chat)}/actions`,{action,...extra});toast.success(`Applied ${action}`);refresh();onOpenChange(false);}catch(e){setError((e as Error).message);}finally{setBusy(false);}}
  return <Dialog open={open} onOpenChange={onOpenChange}><DialogContent><DialogHeader><DialogTitle>Chat actions</DialogTitle><DialogDescription>{humanJid(chat)}</DialogDescription></DialogHeader><div className="grid grid-cols-2 gap-2">{[["archive","Archive"],["unarchive","Unarchive"],["pin","Pin"],["unpin","Unpin"],["read","Mark read"],["unread","Mark unread"],["mute","Mute for 8 hours"],["unmute","Unmute"]].map(([action,label])=><Button variant="outline" key={action} disabled={busy} onClick={()=>void apply(action,action==="mute"?{mute_until_ms:Date.now()+8*3600*1000}:undefined)}>{label}</Button>)}</div><ErrorNote message={error}/></DialogContent></Dialog>;
}

function App(){
  const [settingsSection,setSettingsSection]=useState<"deployment"|"accounts">("deployment");
  const [view,setView]=useState<"messages"|"settings">("messages"),[mobile,setMobile]=useState<MobilePanel>("accounts");
  const [health,setHealth]=useState<Health|null>(null),[sessions,setSessions]=useState<Session[]>([]),[selected,setSelected]=useState<string|null>(null);
  const [chats,setChats]=useState<Chat[]>([]),[chat,setChat]=useState<string|null>(null),[messages,setMessages]=useState<Message[]>([]);
  const [sessionError,setSessionError]=useState(""),[chatError,setChatError]=useState(""),[messageError,setMessageError]=useState("");
  const [query,setQuery]=useState(""),[draft,setDraft]=useState(""),[sending,setSending]=useState(false),[pairOpen,setPairOpen]=useState(false),[pairId,setPairId]=useState<string|null>(null);
  const [newChat,setNewChat]=useState(false),[apiOpen,setApiOpen]=useState(false),[actionOpen,setActionOpen]=useState(false),[revision,setRevision]=useState(0);
  const session=sessions.find(s=>s.id===selected);
  const scrollRef=useRef<HTMLDivElement>(null);const lastMessageKey=useRef("");const selection=useRef({selected,chat});selection.current={selected,chat};
  const refresh=useCallback(()=>setRevision(r=>r+1),[]);
  const selectAccount=useCallback((id:string)=>{if(selection.current.selected!==id){setSelected(id);setChat(null);setChats([]);setMessages([]);setDraft("");setQuery("");}setMobile("chats");},[]);
  const selectChat=useCallback((id:string)=>{if(selection.current.chat!==id){setChat(id);setMessages([]);setDraft("");}setMobile("thread");},[]);
  const openChat=useCallback((sessionId:string,jid:string)=>{setSelected(sessionId);setChat(jid);setMessages([]);setDraft("");setView("messages");setMobile("thread");},[]);
  const openPair=useCallback((id:string|null)=>{setPairId(id);setPairOpen(true);},[]);
  const onCreated=useCallback((next:Session)=>{setSessions(prev=>[...prev.filter(s=>s.id!==next.id),next]);setSelected(next.id);setChat(null);setMobile("chats");},[]);
  useEffect(()=>{
    let alive=true;let running=false;
    const tick=async()=>{if(running)return;running=true;
      try {const [h,s]=await Promise.all([request<Health>("/api/v1/health"),request<{sessions:Session[]}>("/api/v1/sessions")]);
        if(!alive)return;setHealth(h);setSessions(s.sessions); setSessionError("");
        const current=selection.current.selected;
        if(!current || !s.sessions.some(item=>item.id===current)){setSelected(s.sessions[0]?.id||null);setChat(null);setChats([]);setMessages([]);}
      }catch(e){if(alive){setHealth(null);setSessionError((e as Error).message);}}finally{running=false;}};
    void tick();const timer=setInterval(()=>void tick(),3000);return()=>{alive=false;clearInterval(timer);};
  },[revision]);
  useEffect(()=>{
    if(!selected || view!=="messages")return;
    let alive=true; let running=false;
    const tick=async()=>{if(running)return;running=true;try{const data=await request<{chats:Chat[]}>(`${sessionPath(selected)}/chats`);if(alive){setChats(data.chats);setChatError("");}}catch(e){if(alive)setChatError((e as Error).message);}finally{running=false;}};
    void tick();const timer=setInterval(()=>void tick(),2500);return()=>{alive=false;clearInterval(timer);};
  },[selected,revision,view]);
  useEffect(()=>{
    if(!selected||!chat||view!=="messages")return;
    let alive=true;let running=false;const path=`${sessionPath(selected)}/messages?${new URLSearchParams({chat,limit:"100"})}`;
    const tick=async()=>{if(running)return;running=true;try{const data=await request<{messages:Message[]}>(path);if(alive){setMessages(data.messages.slice().sort((a,b)=>a.timestamp-b.timestamp));const canonical=data.messages[0]?.chat;if(canonical&&canonical!==chat&&data.messages.every(message=>message.chat===canonical))setChat(canonical);setMessageError("");}}catch(e){if(alive)setMessageError((e as Error).message);}finally{running=false;}};
    void tick();const timer=setInterval(()=>void tick(),2200);return()=>{alive=false;clearInterval(timer);};
  },[selected,chat,revision,view]);
  useEffect(()=>{const key=`${selected}:${chat}:${messages.at(-1)?.id||""}`;if(lastMessageKey.current!==key){lastMessageKey.current=key;if(scrollRef.current)scrollRef.current.scrollTop=scrollRef.current.scrollHeight;}},[selected,chat,messages]);
  async function sessionAction(id:string,action:"reconnect"|"disconnect"){
    if(action==="disconnect" && !confirm(`Disconnect ${nameOf(sessions.find(s=>s.id===id)||{id,status:"unknown"})}?`))return;
    try{const updated=await request<Session>(`${sessionPath(id)}/${action}`,{});setSessions(prev=>prev.map(s=>s.id===updated.id?updated:s));toast.success(action==="disconnect"?"Account disconnected":"Reconnection requested");refresh();}catch(e){toast.error((e as Error).message);}
  }
  async function send(e:FormEvent){e.preventDefault(); if(!selected||!chat||!connected(session)||!draft.trim()||sending)return;
    setSending(true);setMessageError("");const account=selected, target=chat, text=draft.trim();
    try{const sent=await request<Message>(`${sessionPath(account)}/messages`,{recipient:target,text});if(selection.current.selected===account&&selection.current.chat===target){setMessages(prev=>prev.some(m=>m.id===sent.id)?prev:[...prev,sent]);setDraft(prev=>prev.trim()===text?"":prev);if(sent.chat!==target)setChat(sent.chat);}refresh();}catch(e){setMessageError((e as Error).message);}finally{setSending(false);}
  }
  const displayChats=chats.filter(c=>`${humanJid(c.id)} ${c.last_message}`.toLowerCase().includes(query.toLowerCase()));
  return <div className="app"><header className="app-header"><div className="brand"><img src={logo} alt=""/><span>Rust<span className="brand-accent">WA</span></span></div><nav className="top-nav" aria-label="Primary navigation"><Button variant="ghost" className={view==="messages"?"active-nav":""} onClick={()=>setView("messages")}><MessageCircle/> Messages</Button><Button variant="ghost" className={view==="settings"?"active-nav":""} onClick={()=>{setSettingsSection("deployment");setView("settings");}}><Settings2/> Settings</Button></nav><div className="header-tail"><Status status={health?.status||"offline"}/><Button size="icon-sm" variant="ghost" aria-label="Refresh" onClick={refresh}><RefreshCw/></Button><Button variant="outline" size="sm" className="api-button" onClick={()=>setApiOpen(true)}><Code2/> <span>API &amp; MCP</span></Button></div></header>
  {view==="messages"?<main className="workspace" data-mobile-panel={mobile}>
    <aside className="account-pane"><div className="pane-heading"><div><h2>Accounts</h2><p>{sessions.length} linked {sessions.length===1?"account":"accounts"}</p></div><Button variant="outline" size="icon-sm" aria-label="Add account" onClick={()=>openPair(null)}><Plus/></Button></div><ErrorNote message={sessionError} onRetry={refresh}/><div className="account-list">{sessions.length?sessions.map(s=><button type="button" key={s.id} onClick={()=>selectAccount(s.id)} className={`account-row ${s.id===selected?"selected":""}`} aria-pressed={s.id===selected}><Smartphone size={16}/><span className="account-copy"><strong dir="auto">{nameOf(s)}</strong><Status status={s.status}/></span><ChevronRight size={15}/></button>):<Empty title="No linked accounts"><Button variant="outline" size="sm" onClick={()=>openPair(null)}>Add account</Button></Empty>}</div>{session&&<div className="account-actions"><Button variant="ghost" size="sm" onClick={()=>{setSettingsSection("accounts");setView("settings");}}><Settings2/> Account settings</Button>{connected(session)?<Button variant="ghost" size="sm" onClick={()=>void sessionAction(session.id,"disconnect")}>Disconnect</Button>:<Button variant="outline" size="sm" onClick={()=>openPair(session.id)}>Link device</Button>}</div>}</aside>
    <aside className="conversations-pane"><div className="pane-heading"><div className="flex items-center gap-2 min-w-0"><Button variant="ghost" size="icon-sm" className="mobile-back" aria-label="Back to accounts" onClick={()=>setMobile("accounts")}><ChevronLeft/></Button><div className="min-w-0"><h2>Conversations</h2><p className="truncate">{session?nameOf(session):"Select an account"}</p></div></div><Button variant="ghost" size="icon-sm" aria-label="New conversation" disabled={!connected(session)} onClick={()=>setNewChat(true)}><Plus/></Button></div><div className="search-box"><Search size={16}/><Input type="search" aria-label="Search conversations" placeholder="Search conversations" value={query} disabled={!session} onChange={e=>setQuery(e.target.value)}/></div><ErrorNote message={chatError} onRetry={refresh}/><div className="chat-list">{displayChats.length?displayChats.map(c=><button key={c.id} type="button" className={`chat-row ${c.id===chat?"selected":""}`} aria-pressed={c.id===chat} onClick={()=>selectChat(c.id)}><ChatAvatar session={selected!} chat={c.id}/><span className="chat-copy"><span className="chat-title"><strong dir="auto">{humanJid(c.id)}</strong><time>{timestamp(c.last_timestamp)}</time></span><span className="chat-snippet" dir="auto">{c.from_me?"You: ":""}{c.last_message}</span></span></button>):<Empty title={session?(query?"No matching conversations":"No conversations yet"):"Select an account"} detail={connected(session)&&!query?"Start a new conversation to send a message.":undefined}/>}</div></aside>
    <section className="thread-pane" aria-label="Messages">{chat?<><header className="thread-header"><Button className="mobile-back" variant="ghost" size="icon-sm" aria-label="Back to conversations" onClick={()=>setMobile("chats")}><ArrowLeft/></Button><ChatAvatar session={selected!} chat={chat} immediate/><div className="min-w-0 flex-1"><h2 dir="auto">{humanJid(chat)}</h2><p className="mono truncate">{chat}</p></div><Button variant="ghost" size="icon-sm" aria-label="Copy chat JID" onClick={()=>void navigator.clipboard.writeText(chat).then(()=>toast.success("Chat JID copied"),()=>toast.error("Clipboard unavailable"))}><Copy/></Button><Button variant="ghost" size="icon-sm" aria-label="Chat actions" disabled={!connected(session)} onClick={()=>setActionOpen(true)}><MoreHorizontal/></Button></header><div className="message-scroll" role="log" aria-live="polite" ref={scrollRef}>{messages.length?messages.map((m,i)=>{const day=new Date(m.timestamp*1000).toDateString();const previous=messages[i-1]?new Date(messages[i-1].timestamp*1000).toDateString():"";return <div key={`${m.id}-${m.from_me}`}><>{day!==previous&&<div className="date-divider"><span>{day}</span></div>}</><div className={`message-row ${m.from_me?"outgoing":"incoming"}`}><div className="message-bubble">{!m.from_me&&chat.endsWith("@g.us")&&m.sender!==chat&&<span className="message-author">{humanJid(m.sender)}</span>}<p dir="auto">{m.text}</p><div className="message-meta"><time>{timestamp(m.timestamp)}</time>{m.from_me&&<span title={m.status} aria-label={m.status}>{/read|delivered/i.test(m.status)?<CheckCheck size={14}/>:<Check size={14}/>}</span>}</div></div></div></div>;}):<Empty title="No recorded messages"/>}</div><div className="composer"><ErrorNote message={messageError}/><form onSubmit={send} className="composer-form"><Textarea aria-label="Message" placeholder={connected(session)?"Write a message…":"Account disconnected"} rows={1} disabled={!connected(session)} value={draft} onChange={e=>setDraft(e.target.value)} onKeyDown={e=>{if(e.key==="Enter"&&!e.shiftKey&&!e.nativeEvent.isComposing){e.preventDefault();e.currentTarget.form?.requestSubmit();}}}/><Button aria-label="Send message" size="icon" disabled={!connected(session)||sending||!draft.trim()} type="submit"><Send/></Button></form></div></>:<Empty title="Select a conversation" detail="Messages from your selected account will appear here."/>}</section>
  </main>:<SettingsView initialSection={settingsSection} sessions={sessions} selectedId={selected} select={selectAccount} refresh={refresh} newAccount={()=>openPair(null)} pair={id=>openPair(id)} sessionAction={sessionAction} openChat={openChat}/>}
  <PairDialog open={pairOpen} onOpenChange={setPairOpen} sessionId={pairId} onCreated={onCreated}/><NewChatDialog open={newChat} onOpenChange={setNewChat} onSelect={selectChat}/><ApiDialog open={apiOpen} onOpenChange={setApiOpen}/>{selected&&chat&&<ChatActions open={actionOpen} onOpenChange={setActionOpen} session={selected} chat={chat} refresh={refresh}/>}<Toaster position="bottom-right" closeButton richColors/></div>;
}

createRoot(document.getElementById("root")!).render(<App/>);
