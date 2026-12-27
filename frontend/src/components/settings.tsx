import { useEffect, useRef, useState, type FormEvent } from "react";
import { Plus, RefreshCw, Pencil, Trash2, Copy, ArrowRight, Smartphone, UserRound, Shield, Tag, ShoppingBag, Users, Contact, Globe, Server, Save, Ban, UserPlus, ArrowUp, ArrowDown } from "lucide-react";
import { toast } from "sonner";
import { isPossiblePhoneNumber } from "react-phone-number-input";
import { AgentKeys } from "@/components/agent-keys";
import { BusinessName } from "@/components/business-name";
import { GroupsSettings } from "@/components/groups";
import { DefaultRegionField, PhoneNumberField, normalizedPhone } from "@/components/phone-number-field";
import { jpegBase64 } from "@/components/profile-image";
import { ProfilePhotoEditor } from "@/components/profile-photo";
import { ChatAvatar } from "@/components/chat-avatar";
import { Button } from "@/components/ui/button";
import { Field, FieldGroup, FieldLabel, FieldDescription } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Dialog, DialogContent, DialogHeader, DialogTitle, DialogDescription, DialogFooter } from "@/components/ui/dialog";
import { ErrorNote, Empty, Loading, Panel, PersonAvatar, Status, useResource } from "@/components/common";
import { connected, humanJid, imageUrl, mcpUrl, nameOf, request, sessionPath, timestamp, type BusinessProfile, type Blocklist, type ContactEntry, type Contacts, type Catalog, type Collections, type Deployment, type Group, type Labels, type LabelItem, type Lookup, type Privacy, type Product, type Profile, type Session } from "@/api";

type SettingsProps = { initialSection?: "deployment"|"accounts"; sessions: Session[]; selectedId: string | null; select: (id:string)=>void; refresh:()=>void; newAccount:()=>void; pair:(id:string)=>void; sessionAction:(id:string,action:"reconnect"|"disconnect")=>void; openChat:(sessionId:string,chat:string)=>void };

function useMutation(reload?: ()=>void) {
  const [busy,setBusy]=useState(false), [error,setError]=useState("");
  const inFlight=useRef(false);
  const reset=()=>setError("");
  async function run(path:string,body:object,success="Saved") {
    if(inFlight.current)return false;inFlight.current=true;setBusy(true);setError("");
    try { const result=await request<{status?:string;sync_status?:string}>(path,body);
      if(result.status==="sync_pending"||result.sync_status==="sync_pending")toast.info("WhatsApp sync pending. Refresh to verify the latest state.");
      else if(result.status==="synced_index_unavailable")toast.info("WhatsApp accepted the change. The local contact index is unavailable until synchronization.");
      else toast.success(success);
      reload?.();return true; }
    catch(e){setError((e as Error).message);return false;} finally{inFlight.current=false;setBusy(false);}
  }
  return {busy,error,run,reset};
}

function GlobalForm({data,reload}: {data:Deployment;reload:()=>void}) {
  const [name,setName]=useState(data.instance_name), [url,setUrl]=useState(data.public_url || ""), [bind,setBind]=useState(data.preferred_bind_address || "");
  const [region,setRegion]=useState(data.default_country || "");
  const mutation=useMutation(reload);
  function save(e:FormEvent) {
    e.preventDefault();
    void mutation.run("/api/v1/settings", {
      instance_name: name,
      public_url: url.trim() || null,
      default_country: region || null,
      ...(data.bind_overridden===false ? {preferred_bind_address:bind.trim()||null} : {}),
    });
  }
  return <><Panel title="Deployment" detail="Manage how this RustWA instance is identified and reached.">
    <form className="flex flex-col gap-4" onSubmit={save}><FieldGroup className="gap-4"><Field><FieldLabel htmlFor="instance-name">Instance name</FieldLabel><Input id="instance-name" value={name} onChange={e=>setName(e.target.value)} maxLength={80} required/></Field><Field><FieldLabel htmlFor="public-url">Dashboard URL</FieldLabel><Input id="public-url" type="url" value={url} onChange={e=>setUrl(e.target.value)} placeholder="https://example.com/rustwa/"/><FieldDescription>Advertised address for the web interface. Network and DNS are configured by your deployment.</FieldDescription></Field>{data.bind_overridden!==undefined&&<Field><FieldLabel htmlFor="preferred-bind">Preferred local bind</FieldLabel><Input id="preferred-bind" value={bind} onChange={e=>setBind(e.target.value)} placeholder="127.0.0.1:18093" disabled={data.bind_overridden}/><FieldDescription>{data.bind_overridden?"The deployment environment manages the listener.":"Loopback IP and port. A saved change takes effect at restart."}</FieldDescription></Field>}
      <Field>
        <FieldLabel htmlFor="default-country">Default region</FieldLabel>
        <DefaultRegionField id="default-country" value={region} onChange={setRegion} disabled={mutation.busy}/>
        <FieldDescription>Automatic uses each device’s time zone and browser language. Choose a country to set the starting phone prefix for all accounts.</FieldDescription>
      </Field>
    </FieldGroup>{data.restart_required&&<p className="field-note">Restart required for the preferred bind address to take effect.</p>}<ErrorNote message={mutation.error}/><Button className="self-start" type="submit" disabled={mutation.busy || (name===data.instance_name && url===(data.public_url || "") && bind===(data.preferred_bind_address||"") && region===(data.default_country||""))}>Save changes</Button></form>
  </Panel><Panel title="Runtime" detail="Effective settings for the running service."><dl className="key-values"><div><dt>Bind address</dt><dd className="mono">{data.bind_address}</dd></div><div><dt>Version</dt><dd className="mono">{data.version}</dd></div>{data.data_directory&&<div><dt>State directory</dt><dd className="mono break-all">{data.data_directory}</dd></div>}<div><dt>MCP endpoint</dt><dd className="mono break-all">{mcpUrl || data.mcp_url}</dd></div></dl><p className="field-note">Binding and storage are controlled by the service configuration. Changes require restarting the service.</p><Button size="sm" variant="outline" onClick={()=>{void navigator.clipboard.writeText(mcpUrl || data.mcp_url).then(()=>toast.success("MCP URL copied"),()=>toast.error("Clipboard unavailable"));}}><Copy/> Copy endpoint</Button></Panel></>;
}
function DeploymentSettings({sessions, selectedId}: Pick<SettingsProps, "sessions" | "selectedId">) {
  const resource = useResource<Deployment>("/api/v1/settings");
  if (resource.loading) return <Loading/>;
  if (resource.error) return <ErrorNote message={resource.error} onRetry={resource.reload}/>;
  if (!resource.data) return null;
  return <>
    <GlobalForm key={JSON.stringify(resource.data)} data={resource.data} reload={resource.reload}/>
    <AgentKeys sessions={sessions} selectedId={selectedId} deployment={resource.data}/>
  </>;
}

function AccountGeneral({session,props}: {session:Session;props:SettingsProps}) {
  const [name,setName]=useState(nameOf(session));const mutation=useMutation(props.refresh);
  return <Panel title="Linked account" detail="Rename this account locally or control its connection."><div className="account-summary"><PersonAvatar name={nameOf(session)}/><div><strong>{nameOf(session)}</strong><p className="mono muted">{session.account?humanJid(session.account):session.id}</p></div><Status status={session.status}/></div>
  <form onSubmit={e=>{e.preventDefault();void mutation.run(`${sessionPath(session.id)}/rename`,{name},"Account renamed");}} className="flex flex-col gap-3"><Field><FieldLabel htmlFor="account-name">RustWA account label</FieldLabel><div className="flex gap-2"><Input id="account-name" value={name} maxLength={80} required onChange={e=>setName(e.target.value)}/><Button variant="outline" type="submit" disabled={mutation.busy||name.trim()===nameOf(session)||!name.trim()}><Save/> Save</Button></div><FieldDescription>Session ID: <span className="mono">{session.id}</span></FieldDescription></Field><ErrorNote message={mutation.error || session.error}/></form>
  <div className="flex gap-2 flex-wrap"><Button variant="outline" onClick={()=>props.sessionAction(session.id,"reconnect")}><RefreshCw/> Reconnect</Button>{connected(session)?<Button variant="outline" onClick={()=>props.sessionAction(session.id,"disconnect")}>Disconnect</Button>:<Button onClick={()=>props.pair(session.id)}><Smartphone/> Link device</Button>}</div></Panel>;
}

function ProfileForm({data,path,reload,lastUpload,setLastUpload}: {
  data:Profile; path:string; reload:()=>void; lastUpload:string|null; setLastUpload:(image:string|null)=>void
}){
  const [name,setName]=useState(data.name || "");
  const [businessName,setBusinessName]=useState(data.business_name);
  const [file,setFile]=useState<File|null>(null);
  const [imageError,setImageError]=useState("");
  const [preview,setPreview]=useState(false);
  const mutation=useMutation(reload);
  const uploading=!!file;
  const picture=imageUrl(data.picture_url);
  const previewImage=picture || lastUpload;
  const profileName=businessName || data.name || humanJid(data.jid);
  function choosePhoto(selected:File) {
    mutation.reset();
    setImageError("");
    if(selected.size>30*1024*1024) {
      setImageError("Choose an image smaller than 30 MB");
      return;
    }
    setFile(selected);
  }
  function closeEditor(){
    setFile(null);
    mutation.reset();
  }
  return <Panel title="WhatsApp profile" detail="Changes are synchronized to this WhatsApp account.">
    <div className="account-summary">
      {previewImage ? <button type="button" aria-label={picture ? "Preview current profile photo" : "Preview last upload"} onClick={()=>setPreview(true)}>
        <img className="size-10 rounded-full object-cover" src={previewImage} alt="" referrerPolicy="no-referrer"/>
      </button> : <PersonAvatar name={profileName}/>}
      <div className="min-w-0">
        <strong className="break-words">{profileName}</strong>
        <div className="mono muted break-all">{humanJid(data.jid)}</div>
        <div className="text-xs muted">{picture ? "Select the photo to preview it" : lastUpload ? "Last upload · WhatsApp preview unavailable" : "Photo: "+data.picture_status.replaceAll("_"," ")}</div>
      </div>
    </div>
    {previewImage && <Dialog open={preview} onOpenChange={setPreview}>
      <DialogContent>
        <DialogHeader><DialogTitle>{picture ? "Current profile photo" : "Last uploaded photo"}</DialogTitle><DialogDescription>{profileName}</DialogDescription></DialogHeader>
        <img className="max-h-[70dvh] w-full object-contain" src={previewImage} alt="WhatsApp profile photo" referrerPolicy="no-referrer"
          onError={()=>{setPreview(false);setImageError("This photo could not be loaded. Refresh the profile to request a new link.");}}/>
      </DialogContent>
    </Dialog>}
    <Field>
      <FieldLabel htmlFor="profile-photo">Profile photo</FieldLabel>
      <Input id="profile-photo" type="file" accept="image/*" disabled={mutation.busy} onChange={e=>{
        const selected=e.target.files?.[0];
        e.target.value="";
        if(selected)choosePhoto(selected);
      }}/>
      <div className="flex gap-2">
        <Button size="sm" type="button" variant="outline" disabled={mutation.busy||data.picture_status==="not_found"} onClick={()=>{
          if(confirm("Remove this WhatsApp profile photo?"))void mutation.run(`${path}/profile/picture/remove`,{},"Profile photo removed").then(ok=>{if(ok)setLastUpload(null);});
        }}>Remove photo</Button>
      </div>
    </Field>
    {file && <ProfilePhotoEditor file={file} onCancel={closeEditor} error={mutation.error}
      onUpload={async jpeg_base64=>{
        const ok=await mutation.run(`${path}/profile/picture`,{jpeg_base64},"Profile photo updated");
        if(ok)setLastUpload("data:image/jpeg;base64,"+jpeg_base64);
        return ok;
      }}/>}
    {data.is_business && <BusinessName path={path} name={businessName}
      onChange={setBusinessName} disabled={mutation.busy||uploading}/>}
    <form className="flex flex-col gap-2" onSubmit={e=>{
      e.preventDefault();
      void mutation.run(`${path}/profile/name`,{name},"Push name updated");
    }}>
      <Field>
        <FieldLabel htmlFor="profile-name">WhatsApp push name</FieldLabel>
        <div className="flex gap-2">
          <Input id="profile-name" required value={name} maxLength={256} onChange={e=>setName(e.target.value)}/>
          <Button variant="outline" type="submit" disabled={mutation.busy||uploading||!name.trim()||name.trim()===data.name}><Save/> Save</Button>
        </div>
        <FieldDescription>{data.is_business ? "This name is used for messaging. Saving it leaves the business name unchanged." : "This name is used for messaging."}</FieldDescription>
      </Field>
    </form>
    <AboutField path={path} data={data} disabled={mutation.busy||uploading}/>
    <ErrorNote message={file ? "" : mutation.error||imageError}/></Panel>;
}
function AboutField({path,data,disabled}: {path:string;data:Profile;disabled:boolean}){
  const [saved,setSaved]=useState(data.about_status==="available" ? data.about||"" : null);
  const [about,setAbout]=useState(saved||"");
  const [pending,setPending]=useState<string|null>(data.about_source==="last_saved" ? saved : null);
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState("");
  const changed=about.trim()!==(saved||"");

  async function save(value:string){
    if(busy||disabled)return;
    setBusy(true);
    setError("");
    try {
      const result=await request<{status:string}>(`${path}/profile/about`,{about:value||null});
      setAbout(value);
      if(result.status==="ok"){
        setSaved(value);
        setPending(null);
        toast.success(value ? "About updated" : "About cleared");
      }else{
        setPending(value);
      }
    }catch(e){setError((e as Error).message);}
    finally{setBusy(false);}
  }

  async function refresh(){
    setBusy(true);
    setError("");
    try{
      const current=await request<Profile>(`${path}/profile`);
      if(current.about_status!=="available")throw new Error("WhatsApp did not provide the current About text.");
      const value=current.about||"";
      setSaved(value);
      if(pending===value&&current.about_source==="text_status")setPending(null);
      if(current.about_source==="last_saved" && !changed) setPending(value);
      if(!changed&&pending===null)setAbout(value);
    }catch(e){setError((e as Error).message);}
    finally{setBusy(false);}
  }

  return <form className="flex flex-col gap-2" onSubmit={event=>{event.preventDefault();void save(about.trim());}}>
    <Field>
      <FieldLabel htmlFor="about">About</FieldLabel>
      <Textarea id="about" rows={2} value={about} disabled={busy||disabled}
        onChange={event=>setAbout(event.target.value)} placeholder={saved===null?"Current value unavailable":""}/>
      {pending!==null ? <FieldDescription role="status">WhatsApp accepted the change. Waiting for confirmation. Refresh About to check again.</FieldDescription>
        : data.about_source==="legacy_status" && saved!==null ? <FieldDescription>WhatsApp returned an older profile field. Refresh About to check for the current text.</FieldDescription>
        : saved===null && <FieldDescription>WhatsApp did not provide the current About text.</FieldDescription>}
    </Field>
    <div className="flex flex-wrap gap-2">
      <Button variant="outline" type="submit" disabled={busy||disabled||!changed||about.trim()===pending}><Save/> Save About</Button>
      <Button variant="outline" type="button" disabled={busy||disabled} onClick={()=>void refresh()}><RefreshCw/> Refresh About</Button>
      {saved===null&&pending===null&&<Button type="button" variant="outline" disabled={busy||disabled} onClick={()=>{
        if(confirm("Clear the WhatsApp About text?"))void save("");
      }}>Clear About</Button>}
    </div>
    <ErrorNote message={error}/>
  </form>;
}

function ProfileSettings({path}: {path:string}){
  const r=useResource<Profile>(`${path}/profile`);
  const [lastUpload,setLastUpload]=useState<string|null>(null);
  if(r.loading)return <Loading/>;
  if(r.error)return <ErrorNote message={r.error} onRetry={r.reload}/>;
  return r.data?<ProfileForm key={JSON.stringify(r.data)} path={path} data={r.data} reload={r.reload}
    lastUpload={lastUpload} setLastUpload={setLastUpload}/>:null;
}

const weekdays = [ ["sun","Sunday"], ["mon","Monday"], ["tue","Tuesday"], ["wed","Wednesday"], ["thu","Thursday"], ["fri","Friday"], ["sat","Saturday"] ];
const hourModes = [ ["specific_hours","Specific hours"], ["open_24h","Open 24 hours"], ["appointment_only","Appointment only"] ];
type HourDraft = { day_of_week:string; mode:string; open_time:string; close_time:string };
function formatMinutes(value:string|number|null|undefined) {
  if(value == null) return "";
  const minutes=Number(value);
  return Number.isInteger(minutes) && minutes>=0 && minutes<1440 ? `${Math.floor(minutes/60).toString().padStart(2,"0")}:${(minutes%60).toString().padStart(2,"0")}` : "";
}
function minutesOf(time:string) { const [hours,minutes]=time.split(":").map(Number);return hours*60+minutes; }
function hourDrafts(data:BusinessProfile) {return (data.business_hours?.config||[]).map(h=>({...h,open_time:formatMinutes(h.open_time),close_time:formatMinutes(h.close_time)}));}
function BusinessForm({data,path,reload}: {data:BusinessProfile;path:string;reload:()=>void}) {
  const [description,setDescription]=useState(data.description||""),[email,setEmail]=useState(data.email||""),[address,setAddress]=useState(data.address||""),[sites,setSites]=useState((data.websites||[]).join("\n"));
  const [categories,setCategories]=useState((data.categories||[]).map(c=>c.id).join("\n"));
  const [categoryNames,setCategoryNames]=useState<Record<string,string>>(()=>Object.fromEntries((data.categories||[]).map(c=>[c.id,c.name])));
  const [categoryQuery,setCategoryQuery]=useState(""),[categoryResults,setCategoryResults]=useState<{id:string;name:string}[]>([]),[categoryError,setCategoryError]=useState(""),[categoryBusy,setCategoryBusy]=useState(false);
  const [hoursNote,setHoursNote]=useState("");
  const [latitude,setLatitude]=useState(""),[longitude,setLongitude]=useState("");
  const [timezone,setTimezone]=useState(data.business_hours?.timezone||""),[hours,setHours]=useState<HourDraft[]>(()=>hourDrafts(data));
  const [formError,setFormError]=useState(""); const mutation=useMutation(reload);
  const delta:Record<string,unknown>={};
  if(description!==(data.description||""))delta.description=description;
  if(email!==(data.email||""))delta.email=email;
  if(address!==(data.address||""))delta.address=address;
  if(sites!==(data.websites||[]).join("\n"))delta.websites=lines(sites);
  const categoryIds=lines(categories);
  if(JSON.stringify(categoryIds)!==JSON.stringify((data.categories||[]).map(c=>c.id)))delta.categories=categoryIds;
  if(latitude.trim())delta.latitude=Number(latitude);
  if(longitude.trim())delta.longitude=Number(longitude);
  const hoursChanged=timezone!==(data.business_hours?.timezone||"")||JSON.stringify(hours)!==JSON.stringify(hourDrafts(data))||!!hoursNote.trim();
  async function searchCategories(){
    if(!categoryQuery.trim()||categoryBusy)return;setCategoryBusy(true);setCategoryError("");setCategoryResults([]);
    try{const response=await request<{categories:{id:string;name:string}[]}>(`${path}/business/categories?query=${encodeURIComponent(categoryQuery.trim())}&locale=${encodeURIComponent(navigator.language)}`);setCategoryResults(response.categories);setCategoryNames(previous=>({...previous,...Object.fromEntries(response.categories.map(c=>[c.id,c.name]))}));if(!response.categories.length)setCategoryError("No matching categories found.");}
    catch(e){setCategoryError((e as Error).message);}finally{setCategoryBusy(false);}
  }
  function changeHour(index:number,update:Partial<HourDraft>) {setHours(previous=>previous.map((h,i)=>i===index?{...h,...update}:h));}
  function save(e:FormEvent) {
    e.preventDefault();setFormError("");
    if(Boolean(latitude.trim())!==Boolean(longitude.trim())){setFormError("Enter both latitude and longitude to update the location.");return;}
    if(lines(sites).length>2){setFormError("WhatsApp allows up to two websites.");return;}
    if(hoursChanged){
      if(hours.some(h=>!weekdays.some(([day])=>day===h.day_of_week)||!hourModes.some(([mode])=>mode===h.mode)||h.mode==="specific_hours"&&(!h.open_time||!h.close_time))){setFormError("Choose a supported day and mode, and enter both times for each opening range.");return;}
      delta.business_hours={timezone:timezone.trim()||null,...(hoursNote.trim()?{note:hoursNote.trim()}:{}),config:hours.map(h=>({day_of_week:h.day_of_week,mode:h.mode,...(h.mode==="specific_hours"?{open_time:minutesOf(h.open_time),close_time:minutesOf(h.close_time)}:{})}))};
    }
    void mutation.run(`${path}/business/profile`,delta,"Business profile updated");
  }
  return <Panel title="Business information" detail="Update this account’s public WhatsApp business profile.">
    <form onSubmit={save} className="flex flex-col gap-4"><FieldGroup className="gap-4">
      <Field><FieldLabel htmlFor="business-description">Description</FieldLabel><Textarea id="business-description" value={description} onChange={e=>setDescription(e.target.value)} rows={3}/></Field>
      <Field><FieldLabel htmlFor="business-email">Email</FieldLabel><Input id="business-email" type="email" value={email} onChange={e=>setEmail(e.target.value)}/></Field>
      <Field><FieldLabel htmlFor="business-address">Address</FieldLabel><Input id="business-address" value={address} onChange={e=>setAddress(e.target.value)}/></Field>
      <Field><FieldLabel htmlFor="business-websites">Websites</FieldLabel><Textarea id="business-websites" value={sites} onChange={e=>setSites(e.target.value)} rows={2}/><FieldDescription>Up to two websites, one per line.</FieldDescription></Field>
      <Field><FieldLabel htmlFor="business-category-search">Business categories</FieldLabel><div className="flex flex-wrap gap-2">{categoryIds.map(id=><Button key={id} type="button" variant="outline" size="sm" aria-label={`Remove category ${categoryNames[id]||id}`} onClick={()=>setCategories(lines(categories).filter(x=>x!==id).join("\n"))}>{categoryNames[id]||id}<Trash2/></Button>)}</div><div className="flex gap-2"><Input id="business-category-search" placeholder="Search business categories" value={categoryQuery} onChange={e=>setCategoryQuery(e.target.value)} onKeyDown={e=>{if(e.key==="Enter"){e.preventDefault();void searchCategories();}}}/><Button type="button" variant="outline" disabled={categoryBusy||!categoryQuery.trim()} onClick={()=>void searchCategories()}>Search</Button></div><ErrorNote message={categoryError}/>{categoryResults.length>0&&<div className="max-h-[180px] overflow-y-auto rounded-md border p-2">{categoryResults.map(c=><div key={c.id} className="record"><span className="flex-1">{c.name||c.id}</span><Button type="button" variant="outline" size="sm" disabled={categoryIds.includes(c.id)} onClick={()=>setCategories([...categoryIds,c.id].join("\n"))}><Plus/> {categoryIds.includes(c.id)?"Selected":"Add"}</Button></div>)}</div>}<details><summary className="cursor-pointer text-sm muted">Enter verified category IDs</summary><Textarea className="mt-2" id="business-categories" aria-label="Category IDs" rows={2} value={categories} onChange={e=>setCategories(e.target.value)}/><FieldDescription>One WhatsApp category ID per line.</FieldDescription></details></Field>
      <div className="grid gap-3 sm:grid-cols-2"><Field><FieldLabel htmlFor="business-latitude">Latitude</FieldLabel><Input id="business-latitude" type="number" min={-90} max={90} step="any" value={latitude} onChange={e=>setLatitude(e.target.value)}/></Field><Field><FieldLabel htmlFor="business-longitude">Longitude</FieldLabel><Input id="business-longitude" type="number" min={-180} max={180} step="any" value={longitude} onChange={e=>setLongitude(e.target.value)}/></Field></div><FieldDescription>WhatsApp does not return the current coordinates. Enter both coordinates to update the location. Leave both blank to keep it unchanged.</FieldDescription>
    </FieldGroup>
    <div className="flex flex-col gap-3 border-t pt-4"><h3 className="section-label">Business hours</h3><Field><FieldLabel htmlFor="business-timezone">Time zone</FieldLabel><Input id="business-timezone" value={timezone} onChange={e=>setTimezone(e.target.value)} placeholder={Intl.DateTimeFormat().resolvedOptions().timeZone}/><FieldDescription>Use an IANA time zone, such as Asia/Jerusalem.</FieldDescription></Field>
      {hours.length===0&&<p className="field-note">No opening ranges configured.</p>}
      {hours.map((h,i)=><div key={i} className="rounded-md border p-3 flex flex-col gap-3"><div className="grid grid-cols-1 gap-3 sm:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] sm:items-end"><Field><FieldLabel htmlFor={`business-day-${i}`}>Day</FieldLabel><select id={`business-day-${i}`} className="select-control" value={h.day_of_week} onChange={e=>changeHour(i,{day_of_week:e.target.value})}>{!weekdays.some(([day])=>day===h.day_of_week)&&<option value={h.day_of_week}>{h.day_of_week}</option>}{weekdays.map(([day,label])=><option key={day} value={day}>{label}</option>)}</select></Field><Field><FieldLabel htmlFor={`business-mode-${i}`}>Hours</FieldLabel><select id={`business-mode-${i}`} className="select-control" value={h.mode} onChange={e=>changeHour(i,{mode:e.target.value})}>{!hourModes.some(([mode])=>mode===h.mode)&&<option value={h.mode}>{h.mode}</option>}{hourModes.map(([mode,label])=><option key={mode} value={mode}>{label}</option>)}</select></Field><Button type="button" variant="ghost" size="icon-sm" aria-label={`Remove opening range ${i+1}`} onClick={()=>setHours(previous=>previous.filter((_,index)=>index!==i))}><Trash2/></Button></div>{h.mode==="specific_hours"&&<div className="grid grid-cols-2 gap-3"><Field><FieldLabel htmlFor={`business-opens-${i}`}>Opens</FieldLabel><Input id={`business-opens-${i}`} type="time" value={h.open_time} onChange={e=>changeHour(i,{open_time:e.target.value})} required/></Field><Field><FieldLabel htmlFor={`business-closes-${i}`}>Closes</FieldLabel><Input id={`business-closes-${i}`} type="time" value={h.close_time} onChange={e=>changeHour(i,{close_time:e.target.value})} required/></Field></div>}</div>)}
      <Button type="button" variant="outline" size="sm" className="self-start" disabled={hours.length>=70} onClick={()=>setHours(previous=>[...previous,{day_of_week:"mon",mode:"specific_hours",open_time:"09:00",close_time:"17:00"}])}><Plus/> Add opening range</Button><FieldDescription>Days without an opening range are closed. Add another range for split hours.</FieldDescription><Field><FieldLabel htmlFor="business-hours-note">Opening hours note (optional)</FieldLabel><Input id="business-hours-note" value={hoursNote} onChange={e=>setHoursNote(e.target.value)}/><FieldDescription>The current note is unavailable. An empty field omits the note from this update.</FieldDescription></Field>
    </div><ErrorNote message={formError||mutation.error}/><Button type="submit" className="self-start" disabled={mutation.busy||!Object.keys(delta).length&&!hoursChanged}><Save/> Save changes</Button></form>
  </Panel>;
}
function lines(value:string){return value.split(/\r?\n/).map(s=>s.trim()).filter(Boolean);}
function BusinessSettings({path}: {path:string}){const r=useResource<BusinessProfile>(`${path}/business/profile`);return r.loading?<Loading/>:r.error?<ErrorNote message={r.error} onRetry={r.reload}/>:r.data?<BusinessForm key={JSON.stringify(r.data)} path={path} data={r.data} reload={r.reload}/>:null;}

function priceText(amount:Product["price_amount_1000"]) {
  const integer=String(amount??"");
  if(!/^\d+$/.test(integer))return "";
  const padded=integer.padStart(4,"0");
  const fraction=padded.slice(-3).replace(/0+$/,"");
  return padded.slice(0,-3)+(fraction?`.${fraction}`:"");
}
function priceUnits(value:string){
  const [whole,fraction=""]=value.trim().split(".");
  if(!/^\d+$/.test(whole)||!/^\d{0,3}$/.test(fraction)||value.trim().split(".").length>2)return null;
  const result=BigInt(whole)*1000n+BigInt(fraction.padEnd(3,"0"));
  return result<=BigInt(Number.MAX_SAFE_INTEGER)?Number(result):null;
}
function productEditable(product:Product){return product.has_video!==true&&product.unsupported_details!==true&&product.images_complete!==false&&Array.isArray(product.image_urls);}
function ProductRow({product,onEdit,onDelete,busy}: {product:Product;onEdit?:(product:Product)=>void;onDelete?:(product:Product)=>void;busy?:boolean}) {
  const image=imageUrl(product.image_url);const price=priceText(product.price_amount_1000);
  return <div className="flex flex-col gap-2 border-b last:border-b-0 py-3"><div className="record product-row !p-0 !border-0">{image?<img src={image} loading="lazy" alt=""/>:<div className="product-placeholder"><ShoppingBag size={18}/></div>}<div className="min-w-0 flex-1"><strong className="break-words">{product.name||product.id}</strong><p className="muted truncate">{product.description||product.retailer_id||product.id}</p><p className="muted text-xs">{[product.availability,product.review_status,product.is_hidden===true?"Hidden":product.is_hidden===false?"Visible":""].filter(Boolean).join(" · ")}</p></div><div className="mono text-right break-all">{price!==""?`${price} ${product.currency||""}`:""}</div></div>
    {(onEdit||onDelete)&&<div className="flex gap-2 flex-wrap items-center sm:pl-14">{onEdit&&productEditable(product)&&<Button type="button" size="sm" variant="outline" disabled={busy} aria-label={`Edit ${product.name||product.id}`} onClick={()=>onEdit(product)}><Pencil/> Edit</Button>}{onDelete&&<Button type="button" size="sm" variant="outline" disabled={busy} aria-label={`Delete ${product.name||product.id}`} onClick={()=>onDelete(product)}><Trash2/> Delete</Button>}{onEdit&&!productEditable(product)&&<span className="field-note">{product.has_video?"Edit the product in WhatsApp Business to preserve its video.":product.unsupported_details?"Edit in WhatsApp Business to preserve additional product details such as sale pricing, options or compliance information.":"Original images are unavailable for safe editing."}</span>}</div>}
  </div>;
}

type CatalogImage = {url:string;jpeg_base64?:never}|{jpeg_base64:string;url?:never};
const catalogMaxImages=10;
const catalogMaxBytes=5*1024*1024;
function jpegBytes(base64:string){return Math.floor(base64.length*3/4)-(base64.endsWith("==")?2:base64.endsWith("=")?1:0);}
function imageDraft(product?:Product){return (product?.image_urls||[]).map(url=>({url} as CatalogImage));}
function CatalogProductDialog({product,open,onOpenChange,save,busy,mutationError}: {product?:Product;open:boolean;onOpenChange:(open:boolean)=>void;save:(body:object)=>Promise<boolean>;busy:boolean;mutationError:string}) {
  const [name,setName]=useState(product?.name||""),[description,setDescription]=useState(product?.description||""),[retailerId,setRetailerId]=useState(product?.retailer_id||""),[url,setUrl]=useState(product?.url||"");
  const [price,setPrice]=useState(priceText(product?.price_amount_1000)),[currency,setCurrency]=useState(product?.currency||""),[origin,setOrigin]=useState(product?.origin_exempt?"":product?.country_code_origin||"");
  const [originExempt,setOriginExempt]=useState(product?.origin_exempt===true);
  const [visibility,setVisibility]=useState(product?product.is_hidden===true?"hidden":product.is_hidden===false?"visible":"unchanged":"visible");
  const [images,setImages]=useState<CatalogImage[]>(()=>imageDraft(product));const [processing,setProcessing]=useState(false),[error,setError]=useState("");
  function reorder(index:number,offset:number){setImages(previous=>{const next=[...previous];[next[index],next[index+offset]]=[next[index+offset],next[index]];return next;});}
  async function addImages(files:FileList|null){
    if(!files?.length||processing||busy)return;setError("");
    if(images.length+files.length>catalogMaxImages){setError("Choose up to ten product images in total.");return;}
    setProcessing(true);
    try{
      const additions:CatalogImage[]=[];
      let bytes=images.reduce((total,image)=>total+(image.jpeg_base64?jpegBytes(image.jpeg_base64):0),0);
      for(const file of Array.from(files)){
        const jpeg_base64=await jpegBase64(file);bytes+=jpegBytes(jpeg_base64);
        if(bytes>catalogMaxBytes)throw new Error("Converted product images must total no more than 5 MB.");
        additions.push({jpeg_base64});
      }
      setImages(previous=>[...previous,...additions]);
    }catch(e){setError((e as Error).message);}finally{setProcessing(false);}
  }
  async function submit(e:FormEvent){
    e.preventDefault();setError("");if(processing||busy)return;
    const amount=price.trim()?priceUnits(price):null,code=currency.trim().toUpperCase();
    if(!name.trim()||!images.length||images.length>catalogMaxImages){setError("Enter a product name and choose one to ten images.");return;}
    if(price.trim()&&amount===null){setError("Enter a non-negative price with at most three decimal places.");return;}
    if(Boolean(price.trim())!==Boolean(code)||code&&!/^[A-Z]{3}$/.test(code)){setError("Provide both a price and a three-letter currency code, such as ILS.");return;}
    if(!originExempt&&!/^[A-Z]{2}$/.test(origin.trim().toUpperCase())){setError("Choose a two-letter country of origin code, such as IL, or explicitly select an exemption.");return;}
    const body={name:name.trim(),...(description.trim()?{description:description.trim()}:{}),...(retailerId.trim()?{retailer_id:retailerId.trim()}:{}),...(url.trim()?{url:url.trim()}:{}),...(amount!==null?{price_amount_1000:amount,currency:code}:{}),...(visibility!=="unchanged"?{is_hidden:visibility==="hidden"}:{}),...(originExempt?{origin_exempt:true}:{country_code_origin:origin.trim().toUpperCase()}),images};
    if(await save(body))onOpenChange(false);
  }
  return <Dialog open={open} onOpenChange={next=>{if(!next&&!busy&&!processing)onOpenChange(false);}}><DialogContent className="max-h-[90dvh] overflow-y-auto sm:max-w-[560px]"><DialogHeader><DialogTitle>{product?"Edit product":"Add product"}</DialogTitle><DialogDescription>Changes are sent to the selected WhatsApp Business account.</DialogDescription></DialogHeader><form className="flex flex-col gap-4" onSubmit={submit}>
    <Field><FieldLabel htmlFor="product-name">Product name</FieldLabel><Input id="product-name" value={name} required onChange={e=>setName(e.target.value)}/></Field>
    <Field><FieldLabel htmlFor="product-description">Description</FieldLabel><Textarea id="product-description" rows={3} value={description} onChange={e=>setDescription(e.target.value)}/></Field>
    <div className="grid grid-cols-1 sm:grid-cols-2 gap-3"><Field><FieldLabel htmlFor="product-price">Price</FieldLabel><Input id="product-price" inputMode="decimal" placeholder="49.90" maxLength={19} value={price} onChange={e=>setPrice(e.target.value)}/></Field><Field><FieldLabel htmlFor="product-currency">Currency</FieldLabel><Input id="product-currency" maxLength={3} placeholder="ILS" value={currency} onChange={e=>setCurrency(e.target.value.toUpperCase())}/></Field></div>
    <Field><FieldLabel htmlFor="product-code">Product code</FieldLabel><Input id="product-code" value={retailerId} onChange={e=>setRetailerId(e.target.value)}/></Field>
    <Field><FieldLabel htmlFor="product-url">Product website</FieldLabel><Input id="product-url" type="url" value={url} onChange={e=>setUrl(e.target.value)} placeholder="https://example.com/product"/></Field>
    <div className="grid grid-cols-1 sm:grid-cols-2 gap-3"><Field><FieldLabel htmlFor="product-origin">Country of origin</FieldLabel><Input id="product-origin" placeholder="IL" maxLength={2} required={!originExempt} disabled={originExempt} value={origin} onChange={e=>setOrigin(e.target.value.toUpperCase())}/><label className="flex items-center gap-2 text-sm"><input type="checkbox" checked={originExempt} onChange={e=>{setOriginExempt(e.target.checked);if(e.target.checked)setOrigin("");}}/> Country of origin exemption</label></Field><Field><FieldLabel htmlFor="product-visibility">Visibility</FieldLabel><select className="select-control" id="product-visibility" value={visibility} onChange={e=>setVisibility(e.target.value)}>{product&&<option value="unchanged">Keep current</option>}<option value="visible">Visible</option><option value="hidden">Hidden</option></select></Field></div>
    {product?.availability&&<FieldDescription>Availability: {product.availability} (managed by WhatsApp Business).</FieldDescription>}
    <FieldDescription>{product?"Optional fields left blank during editing preserve their existing values.":"Optional fields can be omitted when creating a product."}</FieldDescription>
    <Field><FieldLabel htmlFor="product-images">Product images ({images.length}/{catalogMaxImages})</FieldLabel><Input id="product-images" type="file" accept="image/*" multiple disabled={processing||busy||images.length>=catalogMaxImages} onChange={e=>{void addImages(e.target.files);e.currentTarget.value="";}}/><FieldDescription>Provide one to ten images. Existing originals are retained unless removed. New JPEG uploads must total no more than 5 MB.</FieldDescription>{processing&&<Loading/>}
      <div className="record-list">{images.map((image,index)=><div key={index} className="record flex-wrap"><img src={image.url?imageUrl(image.url)||undefined:`data:image/jpeg;base64,${image.jpeg_base64}`} alt={`Product image ${index+1}`} className="size-16 rounded-md object-cover border"/><span className="flex-1 min-w-[100px] text-sm">Image {index+1}{image.url?" (existing)":" (upload)"}</span><div className="flex gap-1"><Button type="button" variant="outline" size="icon-sm" disabled={processing||busy||index===0} aria-label={`Move image ${index+1} up`} onClick={()=>reorder(index,-1)}><ArrowUp/></Button><Button type="button" variant="outline" size="icon-sm" disabled={processing||busy||index===images.length-1} aria-label={`Move image ${index+1} down`} onClick={()=>reorder(index,1)}><ArrowDown/></Button><Button type="button" variant="outline" size="icon-sm" disabled={processing||busy} aria-label={`Remove image ${index+1}`} onClick={()=>setImages(previous=>previous.filter((_,i)=>i!==index))}><Trash2/></Button></div></div>)}</div>
    </Field><ErrorNote message={error||mutationError}/><DialogFooter><Button type="button" variant="outline" disabled={busy||processing} onClick={()=>onOpenChange(false)}>Cancel</Button><Button type="submit" disabled={busy||processing||!name.trim()||(!originExempt&&!origin.trim())||!images.length||images.length>catalogMaxImages}><Save/> {product?"Save changes":"Add product"}</Button></DialogFooter></form></DialogContent></Dialog>;
}
function CatalogSettings({path}: {path:string}) {
  const [cursor,setCursor]=useState("");const r=useResource<Catalog>(`${path}/business/catalog?limit=25${cursor?`&after=${encodeURIComponent(cursor)}`:""}`);const c=useResource<Collections>(`${path}/business/collections`);
  const mutation=useMutation(()=>{r.reload();c.reload();});const canWrite=r.data?.product_writes_supported!==false;const [dialog,setDialog]=useState<{product?:Product}|null>(null);
  const [access,setAccess]=useState(""),[accessError,setAccessError]=useState(""),[accessBusy,setAccessBusy]=useState(false);
  async function checkAccess(){
    if(accessBusy)return;setAccessBusy(true);setAccess("");setAccessError("");
    try{const result=await request<{authorized:boolean}>(`${path}/business/catalog/authorization`);if(result.authorized===true)setAccess("Owner authorization confirmed. WhatsApp still has to approve individual catalog changes.");else setAccessError("WhatsApp did not confirm catalog owner authorization.");}
    catch(e){setAccessError((e as Error).message);}finally{setAccessBusy(false);}
  }
  function edit(product?:Product){mutation.reset();setDialog({product});}
  async function save(body:object){const target=dialog?.product?`${path}/business/catalog/products/${encodeURIComponent(dialog.product.id)}/update`:`${path}/business/catalog/products`;const saved=await mutation.run(target,body,dialog?.product?"Product updated":"Product created");if(saved&&!dialog?.product)setCursor("");return saved;}
  function remove(product:Product){if(confirm(`Delete ${product.name||product.id} from this WhatsApp Business catalog?`))void mutation.run(`${path}/business/catalog/products/${encodeURIComponent(product.id)}/delete`,{},"Product deleted");}
  return <><Panel title="Catalog" detail="Manage products in this WhatsApp Business account." actions={<div className="flex gap-2"><Button variant="ghost" size="icon-sm" aria-label="Reload catalog" disabled={r.loading||mutation.busy} onClick={r.reload}><RefreshCw/></Button>{canWrite&&<Button size="sm" disabled={mutation.busy} onClick={()=>edit()}><Plus/> Add product</Button>}</div>}><ErrorNote message={r.error} onRetry={r.reload}/><ErrorNote message={!dialog?mutation.error:null}/><div className="flex flex-col gap-2"><Button type="button" size="sm" variant="outline" className="self-start" disabled={accessBusy||mutation.busy} onClick={()=>void checkAccess()}><Shield/> {accessBusy?"Checking…":"Check management access"}</Button>{access&&<p className="field-note" role="status">{access}</p>}<ErrorNote message={accessError}/></div>{!canWrite&&<p className="field-note">Product editing is unavailable through this account connection.</p>}{r.error&&<p className="field-note">WhatsApp did not return the catalog. You can try creating a product; existing products require a successful read before editing.</p>}{r.loading?<Loading/>:r.data?.products.length?<div className="record-list">{r.data.products.map(p=><ProductRow key={p.id} product={p} busy={mutation.busy} onEdit={canWrite?edit:undefined} onDelete={canWrite?remove:undefined}/>)}</div>:r.data?<Empty title="No catalog products"/>:null}<div className="flex gap-2">{cursor&&<Button variant="outline" size="sm" onClick={()=>setCursor("")}>First page</Button>}{r.data?.after_cursor&&<Button variant="outline" size="sm" onClick={()=>setCursor(r.data!.after_cursor!)}>Next page <ArrowRight/></Button>}</div></Panel>
    <Panel title="Collections" detail="View collection contents; edit collection membership in WhatsApp Business." actions={<Button variant="ghost" size="icon-sm" aria-label="Reload collections" disabled={c.loading} onClick={c.reload}><RefreshCw/></Button>}><ErrorNote message={c.error} onRetry={c.reload}/>{c.loading?<Loading/>:c.data?.collections.length?c.data.collections.map(item=><details key={item.id} className="record-details"><summary>{item.name||item.id} <span className="muted">{item.products?.length||0}{item.items_may_be_truncated?"+":""} products</span></summary><div className="record-list">{item.products?.map(p=><ProductRow key={p.id} product={p}/>)}</div>{item.review_status&&<p className="muted">{item.review_status}</p>}</details>):c.data?<Empty title="No collections"/>:null}</Panel>
    {dialog&&<CatalogProductDialog key={dialog.product?.id||"new"} product={dialog.product} open onOpenChange={open=>{if(!open)setDialog(null);}} save={save} busy={mutation.busy} mutationError={mutation.error}/>}
  </>;
}

function editableLabel(label:LabelItem){return label.editable ?? (!!label.custom&&!label.immutable);}
function assignableLabel(label:LabelItem){return label.assignable ?? editableLabel(label);}
function labelColorOptions(customList:boolean){return Array.from({length:customList?22:20},(_,index)=>index).filter(index=>!customList||index!==0&&index!==10);}
function LabelsSettings({path}: {path:string}) {
  const r=useResource<Labels>(`${path}/labels`);const mutation=useMutation(r.reload);
  const [dialog,setDialog]=useState<{type:"create"|"edit"|"assign";label?:LabelItem}|null>(null),[name,setName]=useState(""),[color,setColor]=useState(""),[list,setList]=useState(false),[chat,setChat]=useState(""),[assigned,setAssigned]=useState(true);
  const canWrite=!!r.data;
  function open(type:"create"|"edit"|"assign",label?:LabelItem) {
    mutation.reset();setName(label?.name||"");setColor(label?.color!=null?String(label.color):"");setList(label?.list_type==="5"||label?.list_type===5||label?.list_type==="custom_list");setChat("");setAssigned(true);setDialog({type,label});
  }
  async function save(e:FormEvent){
    e.preventDefault();if(!dialog||!canWrite)return;
    const {type,label}=dialog;const option=color!==""?{color:Number(color)}:{};
    const endpoint=type==="create"?`${path}/labels/create`:`${path}/labels/${encodeURIComponent(label!.id)}/${type==="edit"?"update":"assign"}`;
    const body=type==="create"?{name:name.trim(),custom_list:list,...option}:type==="edit"?{name:name.trim(),...option}:{chat:chat.trim(),assigned};
    if(await mutation.run(endpoint,body,type==="assign"?"Assignment saved":"Label saved"))setDialog(null);
  }
  const colors=labelColorOptions(list);
  return <><Panel title="Labels and chat lists" detail={r.data?`Sync status: ${r.data.sync_state.replaceAll("_"," ")}`:undefined} actions={<Button size="sm" disabled={!canWrite||mutation.busy} onClick={()=>open("create")}><Plus/> Create</Button>}>
    <ErrorNote message={r.error} onRetry={r.reload}/><ErrorNote message={!dialog?mutation.error:null}/>{r.data&&r.data.sync_state!=="synced"&&<p className="field-note">Label synchronization is incomplete. RustWA will attempt to rebuild before changes and may ask you to refresh if WhatsApp is still syncing.</p>}
    {r.loading?<Loading/>:r.data?.labels.length?<div className="record-list">{r.data.labels.map(label=>{
      const members=r.data!.memberships.filter(m=>m.label_id===label.id);
      const canEdit=editableLabel(label),canAssign=assignableLabel(label);
      return <div key={label.id} className="border-b last:border-b-0 py-3"><div className="flex items-center gap-2 flex-wrap"><Tag size={16}/><div className="min-w-0 flex-1"><strong className="break-words">{label.name}</strong><p className="muted text-xs">{String(label.list_type)==="5" ? "Chat list" : String(label.list_type)==="4" || canEdit || canAssign ? "Label" : "System list"} · {members.length} chats</p></div><div className="flex items-center gap-1">{canAssign&&<Button variant="ghost" size="icon-sm" title="Assign chat" aria-label={`Assign chat to ${label.name}`} disabled={!canWrite||mutation.busy} onClick={()=>open("assign",label)}><Plus/></Button>}{canEdit&&<><Button variant="ghost" size="icon-sm" aria-label={`Edit ${label.name}`} disabled={!canWrite||mutation.busy} onClick={()=>open("edit",label)}><Pencil/></Button><Button variant="ghost" size="icon-sm" aria-label={`Delete ${label.name}`} disabled={!canWrite||mutation.busy} onClick={()=>{if(confirm(`Delete ${label.name}?`))void mutation.run(`${path}/labels/${encodeURIComponent(label.id)}/delete`,{},"Label deleted");}}><Trash2/></Button></>}{!canAssign&&!canEdit&&<span className="muted text-xs">System managed</span>}</div></div>
      {members.length>0&&<details className="mt-2 pl-5"><summary className="cursor-pointer text-sm">View chats ({members.length})</summary><div className="record-list">{members.map(member=><div className="record" key={member.chat}><span className="min-w-0 flex-1 break-all">{humanJid(member.chat)}</span>{canAssign&&<Button size="sm" variant="outline" disabled={!canWrite||mutation.busy} onClick={()=>{if(confirm(`Remove ${humanJid(member.chat)} from ${label.name}?`))void mutation.run(`${path}/labels/${encodeURIComponent(label.id)}/assign`,{chat:member.chat,assigned:false},"Assignment removed");}}>Remove</Button>}</div>)}</div></details>}</div>;
    })}</div>:r.data?<Empty title={r.data.sync_state==="uninitialized"?"Labels are waiting for sync":"No labels or lists"}/>:null}
    <Button variant="outline" size="sm" className="self-start" onClick={r.reload} disabled={r.loading||mutation.busy}><RefreshCw/> Refresh</Button></Panel>
    <Dialog open={!!dialog} onOpenChange={open=>{if(!open&&!mutation.busy)setDialog(null);}}><DialogContent><DialogHeader><DialogTitle>{dialog?.type==="assign"?"Assign chat":dialog?.type==="edit"?"Edit label or list":"Create label or list"}</DialogTitle><DialogDescription>{dialog?.label?.name||"Organize WhatsApp chats with labels or custom lists."}</DialogDescription></DialogHeader><form className="flex flex-col gap-4" onSubmit={save}>
      {dialog?.type==="assign"?<><Field><FieldLabel htmlFor="label-chat">Chat JID or phone number</FieldLabel><Input required value={chat} id="label-chat" onChange={e=>setChat(e.target.value)}/></Field><Field><FieldLabel htmlFor="assignment">Assignment</FieldLabel><select id="assignment" className="select-control" value={assigned?"add":"remove"} onChange={e=>setAssigned(e.target.value==="add")}><option value="add">Add to label</option><option value="remove">Remove from label</option></select></Field></>:<><Field><FieldLabel htmlFor="label-name">Name</FieldLabel><Input required maxLength={100} id="label-name" value={name} onChange={e=>setName(e.target.value)}/></Field>{dialog?.type==="create"&&<Field><FieldLabel htmlFor="label-type">Type</FieldLabel><select id="label-type" className="select-control" value={list?"list":"label"} onChange={e=>{setList(e.target.value==="list");setColor("");}}><option value="label">Label</option><option value="list">Custom chat list</option></select></Field>}<Field><FieldLabel htmlFor="label-color">Color</FieldLabel><select id="label-color" className="select-control" value={color} onChange={e=>setColor(e.target.value)}><option value="">{dialog?.type==="edit"?"Keep current color":"Default color"}</option>{colors.map(index=><option key={index} value={index}>Color {index}</option>)}</select></Field></>}
      <ErrorNote message={mutation.error}/><DialogFooter><Button type="button" variant="outline" disabled={mutation.busy} onClick={()=>setDialog(null)}>Cancel</Button><Button type="submit" disabled={mutation.busy||!canWrite||(dialog?.type==="assign"?!chat.trim():!name.trim())}><Save/> Save</Button></DialogFooter></form></DialogContent></Dialog></>;
}
const privacyNames:Record<string,string>={last:"Last seen",profile:"Profile photo",status:"About",groupadd:"Group invitations",online:"Online status",readreceipts:"Read receipts",calladd:"Calls",messages:"Messages",defense:"Account defense",defense_mode:"Account defense"};
const privacyValues:Record<string,string>={all:"Everyone",contacts:"My contacts",none:"Nobody",match_last_seen:"Same as last seen",known:"Known contacts",off:"Off",on_standard:"On",contact_blacklist:"My contacts except…"};
function privacyValue(category:string,value:string){if(category==="readreceipts")return value==="all"?"On":value==="none"?"Off":value;return privacyValues[value]||value.replaceAll("_"," ");}
function PrivacySettings({path}: {path:string}) {
  const r=useResource<Privacy>(`${path}/privacy`);const mutation=useMutation(r.reload);const [duration,setDuration]=useState("");
  return <><Panel title="Privacy" detail="WhatsApp privacy controls for this account."><ErrorNote message={r.error} onRetry={r.reload}/><ErrorNote message={mutation.error}/>{r.loading?<Loading/>:r.data?.settings.length?<div className="record-list">{r.data.settings.map((s,i)=>{const options=s.allowed_values||[];return <div className="record flex-wrap" key={`${s.category}-${i}`}><label htmlFor={`privacy-${i}`} className="flex-1 min-w-[100px]">{privacyNames[s.category]||s.category.replaceAll("_"," ")}</label>{options.length?<select id={`privacy-${i}`} className="select-control max-w-[200px]" value={s.value} disabled={mutation.busy} onChange={e=>void mutation.run(`${path}/privacy`,{category:s.category,value:e.target.value})}>{!options.includes(s.value)&&<option value={s.value} disabled>{privacyValue(s.category,s.value)} (current)</option>}{options.map(o=><option key={o} value={o}>{privacyValue(s.category,o)}</option>)}</select>:<span className="muted text-right">{privacyValue(s.category,s.value)} · managed by WhatsApp</span>}</div>;})}</div>:r.data?<Empty title="No privacy settings available"/>:null}</Panel>
    <Panel title="Default disappearing messages" detail="Apply a default timer to new conversations. The current timer is unavailable through this linked-device connection."><form className="flex gap-2 flex-wrap items-end" onSubmit={e=>{e.preventDefault();if(duration!=="")void mutation.run(`${path}/privacy/disappearing`,{duration:Number(duration)},"Default message timer updated");}}><Field className="flex-1"><FieldLabel htmlFor="disappearing-timer">Set a new default timer</FieldLabel><select id="disappearing-timer" className="select-control" value={duration} onChange={e=>setDuration(e.target.value)} required><option value="" disabled>Choose a timer</option><option value="0">Off</option><option value="86400">24 hours</option><option value="604800">7 days</option><option value="7776000">90 days</option></select></Field><Button type="submit" variant="outline" disabled={mutation.busy||duration===""}><Save/> Save</Button></form><ErrorNote message={mutation.error}/></Panel></>;
}

function ContactsSettings({path,openChat}: {path:string;openChat:(jid:string)=>void}) {
  const r=useResource<Contacts>(`${path}/contacts`);const blocklist=useResource<Blocklist>(`${path}/contacts/blocklist`);
  const reload=()=>{r.reload();blocklist.reload();}; const mutation=useMutation(reload);
  const [number,setNumber]=useState(""),[result,setResult]=useState<Lookup|null>(null),[lookupError,setLookupError]=useState(""),[busy,setBusy]=useState(false);
  const [dialog,setDialog]=useState<{contact?:ContactEntry;recipient?:string}|null>(null),[recipient,setRecipient]=useState(""),[name,setName]=useState(""),[firstName,setFirstName]=useState(""),[primary,setPrimary]=useState(false);
  const blocked=new Set(blocklist.data?.contacts.map(c=>c.jid)||[]);
  function edit(contact?:ContactEntry,existing?:string){mutation.reset();setRecipient(contact?.jid||existing||"");setName(contact?.name||"");setFirstName(contact?.first_name||"");setPrimary(contact?.save_on_primary_addressbook??false);setDialog({contact,recipient:contact?.jid||existing});}
  async function lookup(e:FormEvent){e.preventDefault();setLookupError("");setResult(null);setBusy(true);try{setResult(await request<Lookup>(`${path}/contacts/lookup?recipient=${encodeURIComponent(number.trim())}`));}catch(e){setLookupError((e as Error).message);}finally{setBusy(false);}}
  async function save(e:FormEvent){e.preventDefault();const body={recipient:dialog?.recipient||normalizedPhone(recipient),name:name.trim(),...(firstName.trim()?{first_name:firstName.trim()}:{}),save_on_primary_addressbook:primary};if(await mutation.run(`${path}/contacts/save`,body,"Contact saved"))setDialog(null);}
  function remove(contact:ContactEntry){if(confirm(`Remove saved contact ${contact.name||humanJid(contact.jid)} from WhatsApp?`))void mutation.run(`${path}/contacts/remove`,{recipient:contact.jid},"Contact removed");}
  function block(jid:string){if(confirm(`Block ${humanJid(jid)} on this WhatsApp account?`))void mutation.run(`${path}/contacts/block`,{recipient:jid},"Contact blocked");}
  function unblock(jid:string){if(confirm(`Unblock ${humanJid(jid)} on this WhatsApp account?`))void mutation.run(`${path}/contacts/unblock`,{recipient:jid},"Contact unblocked");}
  function blockButton(jid:string){if(blocklist.error)return <><Button size="sm" variant="outline" disabled={mutation.busy} onClick={()=>block(jid)}><Ban/> Block</Button><Button size="sm" variant="outline" disabled={mutation.busy} onClick={()=>unblock(jid)}>Unblock</Button></>;return blocked.has(jid)?<Button size="sm" variant="outline" disabled={mutation.busy||blocklist.loading} onClick={()=>unblock(jid)}>Unblock</Button>:<Button size="sm" variant="outline" disabled={mutation.busy||!blocklist.data} onClick={()=>block(jid)}><Ban/> Block</Button>;}
  return <><Panel title="Look up contact"><form onSubmit={lookup} className="flex gap-2"><Input aria-label="Phone number or JID" value={number} onChange={e=>setNumber(e.target.value)} required placeholder="Phone number or JID"/><Button type="submit" disabled={busy}>Look up</Button></form><ErrorNote message={lookupError}/>{result&&<div className="record flex-wrap"><div className="min-w-0 flex-1"><strong>{humanJid(result.jid)}</strong><p className="muted">{result.username} {result.is_business?"Business account":""} {result.status}</p></div>{result.registered!==false&&<div className="flex gap-2 flex-wrap"><Button variant="outline" size="sm" onClick={()=>openChat(result.jid)}>Open chat</Button><Button variant="outline" size="sm" disabled={mutation.busy} onClick={()=>edit(r.data?.contacts.find(c=>c.jid===result.jid),result.jid)}><UserPlus/> Save contact</Button>{blockButton(result.jid)}</div>}</div>}</Panel>
    <Panel title="Contacts" detail="Saved WhatsApp contacts and addresses from this account’s chat history." actions={<Button size="sm" disabled={mutation.busy} onClick={()=>edit()}><Plus/> Add contact</Button>}><ErrorNote message={r.error} onRetry={r.reload}/><ErrorNote message={!dialog?mutation.error:null}/>{r.loading?<Loading/>:r.data?.contacts.length?<div className="record-list">{r.data.contacts.map(c=><div className="border-b last:border-b-0 py-3 flex flex-col gap-2" key={c.jid}><div className="flex gap-2 items-center"><ChatAvatar session={decodeURIComponent(path.split("/").at(-1)!)} chat={c.jid}/><div className="min-w-0 flex-1"><strong className="break-words">{c.name||humanJid(c.jid)}</strong>{c.name&&<p className="muted text-xs break-all">{humanJid(c.jid)}</p>}<p className="muted text-xs">{[c.saved===true?"Saved contact":c.saved===false?"Chat address":"Contact sync unknown",blocked.has(c.jid)?"Blocked":"",c.last_message_at?timestamp(c.last_message_at):""].filter(Boolean).join(" · ")}</p></div></div><div className="flex flex-wrap gap-2 sm:pl-12"><Button size="sm" variant="outline" onClick={()=>openChat(c.jid)}>Open chat</Button><Button size="sm" variant="outline" disabled={mutation.busy} onClick={()=>edit(c)}>{c.saved===true?<Pencil/>:<UserPlus/>}{c.saved===true?"Edit":"Save contact"}</Button>{c.saved===true&&<Button size="sm" variant="outline" disabled={mutation.busy} onClick={()=>remove(c)}><Trash2/> Remove</Button>}{blockButton(c.jid)}</div></div>)}</div>:r.data?<Empty title="No contacts or recorded addresses"/>:null}<div className="flex gap-2 flex-wrap"><Button variant="outline" size="sm" disabled={r.loading||mutation.busy} onClick={reload}><RefreshCw/> Refresh</Button><Button variant="outline" size="sm" disabled={mutation.busy} onClick={()=>void mutation.run(`${path}/contacts/sync`,{},"Contact sync requested")}><RefreshCw/> Sync saved contacts</Button></div><FieldDescription>Requests a saved-contact sync from WhatsApp. Contacts appear as synchronization events arrive; refresh to view the latest index.</FieldDescription></Panel>
    <Panel title="Blocked contacts" detail="Manage which accounts can message or call this WhatsApp account." actions={<Button variant="ghost" size="icon-sm" aria-label="Reload blocked contacts" disabled={blocklist.loading||mutation.busy} onClick={blocklist.reload}><RefreshCw/></Button>}><ErrorNote message={blocklist.error} onRetry={blocklist.reload}/>{blocklist.loading?<Loading/>:blocklist.data?.contacts.length?<div className="record-list">{blocklist.data.contacts.map(c=><div className="record" key={c.jid}><span className="flex-1 break-all">{humanJid(c.jid)}</span><Button size="sm" variant="outline" disabled={mutation.busy} onClick={()=>unblock(c.jid)}>Unblock</Button></div>)}</div>:blocklist.data?<Empty title="No blocked contacts"/>:null}</Panel>
    <Dialog open={!!dialog} onOpenChange={open=>{if(!open&&!mutation.busy)setDialog(null);}}><DialogContent><DialogHeader><DialogTitle>{dialog?.contact?.saved===true?"Edit contact":"Save contact"}</DialogTitle><DialogDescription>Save this contact in the selected WhatsApp account. WhatsApp requires a known phone number for saved contacts.</DialogDescription></DialogHeader><form className="flex flex-col gap-4" onSubmit={save}><Field><FieldLabel htmlFor="contact-recipient">Phone number</FieldLabel>{dialog?.recipient?<Input id="contact-recipient" value={humanJid(dialog.recipient)} readOnly/>:dialog?<PhoneNumberField id="contact-recipient" value={recipient} onChange={setRecipient} required/>:null}</Field><Field><FieldLabel htmlFor="contact-name">Full name</FieldLabel><Input id="contact-name" value={name} maxLength={256} required onChange={e=>setName(e.target.value)}/></Field><Field><FieldLabel htmlFor="contact-first-name">First name (optional)</FieldLabel><Input id="contact-first-name" value={firstName} maxLength={256} onChange={e=>setFirstName(e.target.value)}/></Field><Field><label className="flex gap-2 items-center"><input type="checkbox" checked={primary} onChange={e=>setPrimary(e.target.checked)}/> Also save in the phone’s address book</label><FieldDescription>Leave unchecked to save within WhatsApp only.</FieldDescription></Field><ErrorNote message={mutation.error}/><DialogFooter><Button type="button" variant="outline" disabled={mutation.busy} onClick={()=>setDialog(null)}>Cancel</Button><Button type="submit" disabled={mutation.busy||(!dialog?.recipient&&!isPossiblePhoneNumber(normalizedPhone(recipient)))||!name.trim()}><Save/> Save</Button></DialogFooter></form></DialogContent></Dialog>
  </>;
}

export function SettingsView(props:SettingsProps){
  const [section,setSection]=useState<string>(props.initialSection||"deployment"),[accountSection,setAccountSection]=useState("general");const session=props.sessions.find(s=>s.id===props.selectedId);const path=session?sessionPath(session.id):"";
  useEffect(()=>{if(!connected(session))setAccountSection("general");},[session?.id,session?.status,accountSection]);
  const tabs=[{id:"general",label:"General",icon:Smartphone},{id:"profile",label:"Profile",icon:UserRound},{id:"business",label:"Business",icon:Globe},{id:"catalog",label:"Catalog",icon:ShoppingBag},{id:"labels",label:"Labels & lists",icon:Tag},{id:"privacy",label:"Privacy",icon:Shield},{id:"groups",label:"Groups",icon:Users},{id:"contacts",label:"Contacts",icon:Contact}];
  return <section className="settings-workspace"><div className="settings-header"><h1>Settings</h1><p>Manage your RustWA deployment and linked WhatsApp accounts.</p></div><Tabs orientation="horizontal" value={section} onValueChange={setSection}><TabsList className="section-tabs"><TabsTrigger value="deployment"><Server/> Deployment</TabsTrigger><TabsTrigger value="accounts"><Smartphone/> Accounts</TabsTrigger></TabsList><TabsContent value="deployment" className="settings-content"><DeploymentSettings sessions={props.sessions} selectedId={props.selectedId}/></TabsContent><TabsContent value="accounts" className="settings-content"><div className="account-picker"><Field className="flex-1"><FieldLabel htmlFor="account-select">Account</FieldLabel><select id="account-select" className="select-control" disabled={!props.sessions.length} value={session?.id||""} onChange={e=>{props.select(e.target.value);setAccountSection("general");}}><option value="" disabled>Select an account</option>{props.sessions.map(s=><option key={s.id} value={s.id}>{nameOf(s)} ({s.status})</option>)}</select></Field><Button onClick={props.newAccount}><Plus/> Add account</Button></div>{session?<Tabs value={accountSection} onValueChange={setAccountSection}><TabsList className="account-tabs">{tabs.map(t=><TabsTrigger key={t.id} value={t.id} disabled={t.id!=="general"&&!connected(session)}><t.icon/>{t.label}</TabsTrigger>)}</TabsList><div className="account-content" key={session.id}><TabsContent value="general"><AccountGeneral key={`${session.id}:${nameOf(session)}`} session={session} props={props}/></TabsContent>{connected(session)?<><TabsContent value="profile"><ProfileSettings key={path} path={path}/></TabsContent><TabsContent value="business"><BusinessSettings path={path}/></TabsContent><TabsContent value="catalog"><CatalogSettings path={path}/></TabsContent><TabsContent value="labels"><LabelsSettings path={path}/></TabsContent><TabsContent value="privacy"><PrivacySettings path={path}/></TabsContent><TabsContent value="groups"><GroupsSettings path={path} openChat={jid=>props.openChat(session.id,jid)}/></TabsContent><TabsContent value="contacts"><ContactsSettings path={path} openChat={jid=>props.openChat(session.id,jid)}/></TabsContent></>:null}</div></Tabs>:<Empty title="No linked accounts" detail="Add an account to manage your WhatsApp settings."/>}</TabsContent></Tabs></section>;
}
