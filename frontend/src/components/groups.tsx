import { useId, useState, type FormEvent } from "react";
import { ArrowLeft, Copy, Plus, RefreshCw, Save, Users } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Field, FieldLabel, FieldDescription } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Empty, ErrorNote, Loading, Panel, PersonAvatar, useResource } from "@/components/common";
import { jpegBase64 } from "@/components/profile-image";
import { humanJid, request, timestamp, type Group } from "@/api";

interface GroupDetails {
  id:string;
  subject?:string|null;
  description?:string|null;
  participant_count?:number|null;
  locked:boolean;
  announcement:boolean;
  membership_approval:boolean;
  ephemeral_duration?:number|null;
  member_add_mode?:string|null;
  member_link_mode?:string|null;
  member_share_history_mode?:string|null;
  no_frequently_forwarded:boolean;
  allow_admin_reports:boolean;
  group_history:boolean;
  limit_sharing:boolean;
  participants:{jid:string;username?:string;role:string}[];
}

type Invite = {url:string;code:string};
type ParticipantResult = {jid:string;ok:boolean;status?:string;error_code?:string;invite_required?:boolean};
type RequestEntry = {jid:string;request_time?:number|null};
const participantsOf = (text:string) => text.split(/[,\n]+/).map(s=>s.trim()).filter(Boolean);

function ParticipantResults({outcomes}:{outcomes:ParticipantResult[]}) {
  if (!outcomes.length) return null;
  return <div className="record-list" aria-label="Participant action results">
    {outcomes.map((result,i)=><div className="record" key={i}>
      <strong className="flex-1">{humanJid(result.jid)}</strong>
      <span className={result.ok?"muted":"text-destructive"}>
        {result.ok?"Applied":result.invite_required?"Invite required":result.error_code?"Failed ("+result.error_code+")":"Failed"}
      </span>
    </div>)}
  </div>;
}

function reportParticipantResults(results:ParticipantResult[]) {
  const applied=results.filter(result=>result.ok).length;
  if (!results.length) toast.info("WhatsApp returned no individual outcomes. Refresh to verify.");
  else if (applied===results.length) toast.success("Participant changes applied");
  else toast.warning(applied+" of "+results.length+" participant changes applied");
}

const timerOptions=[["0","Off"],["86400","24 hours"],["604800","7 days"],["7776000","90 days"]];
const boolOptions=[["false","Off"],["true","On"]];

function GroupSetting({label,current,options,disabled,onSave}:{label:string;current?:string|null;options:string[][];disabled:boolean;onSave:(value:string)=>Promise<boolean>}) {
  const [selected,setSelected]=useState(current??"");
  const id=useId();
  const known=options.some(option=>option[0]===current);
  return <form className="record gap-2 flex-wrap" onSubmit={e=>{e.preventDefault();void onSave(selected);}}>
    <label htmlFor={id} className="flex-1 min-w-[130px]">{label}
      <span className="block muted text-xs">{known?"Current: "+options.find(option=>option[0]===current)?.[1]:"Current value not reported"}</span>
    </label>
    <select id={id} aria-label={label} className="select-control min-w-[120px] max-w-full" value={selected} onChange={e=>setSelected(e.target.value)} disabled={disabled}>
      {!known&&<option value={current??""} disabled>{current?"Current: "+current:"Choose a value"}</option>}
      {options.map(([value,text])=><option value={value} key={value}>{text}</option>)}
    </select>
    <Button type="submit" variant="outline" size="sm" disabled={disabled||!options.some(option=>option[0]===selected)||selected===current}><Save/> Save</Button>
  </form>;
}

function GroupPicture({path,data,busy,run}:{path:string;data:GroupDetails;busy:boolean;run:(suffix:string,body:object,message:string)=>Promise<boolean>}) {
  const [file,setFile]=useState<File|null>(null);
  const [converting,setConverting]=useState(false);
  const [error,setError]=useState("");
  const sessionPath=path.split("/groups/")[0];
  const avatar=useResource<{url:string|null;status:string}>(sessionPath+"/chats/"+encodeURIComponent(data.id)+"/avatar");
  async function upload() {
    if (!file||converting||busy) return;
    setConverting(true);setError("");
    try {
      if(await run("/picture",{jpeg_base64:await jpegBase64(file)},"Group photo updated"))setFile(null);
    } catch(e) {setError((e as Error).message);}
    finally {setConverting(false);}
  }
  return <Field>
    <FieldLabel htmlFor="group-photo">Group photo</FieldLabel>
    <div className="flex items-center gap-3"><PersonAvatar name={data.subject||humanJid(data.id)} picture={avatar.data?.url}/><Input id="group-photo" type="file" accept="image/*" disabled={busy||converting} onChange={e=>setFile(e.target.files?.[0]||null)}/></div>
    <div className="flex flex-wrap gap-2">
      <Button size="sm" disabled={!file||busy||converting} onClick={()=>void upload()}>Upload photo</Button>
      <Button size="sm" variant="outline" disabled={busy||converting} onClick={()=>{if(confirm("Remove the WhatsApp group photo?"))void run("/picture/remove",{},"Group photo removed");}}>Remove photo</Button>
    </div>
    <ErrorNote message={error}/>
  </Field>;
}

function MembershipRequests({path,busy,run,storeResults,shown,setShown}:{path:string;busy:boolean;run:(suffix:string,body:object,message:string,withResults?:boolean)=>Promise<boolean>;storeResults:(results:ParticipantResult[])=>void;shown:boolean;setShown:(value:boolean)=>void}) {
  const r=useResource<{requests:RequestEntry[]}>(shown?path+"/membership-requests":null);
  async function action(jid:string,approve:boolean) {
    if(!approve&&!confirm("Reject this request to join the WhatsApp group?"))return;
    storeResults([]);
    const ok=await run("/membership-requests",{action:approve?"approve":"reject",participants:[jid]},"Membership request updated",true);
    if(ok)r.reload();
  }
  return <Panel title="Membership requests" detail="Review requests submitted by prospective members." actions={<Button size="sm" variant="outline" onClick={()=>{setShown(true);r.reload();}} disabled={busy}><RefreshCw/> {shown?"Refresh":"Load requests"}</Button>}>
    {shown&&<><ErrorNote message={r.error} onRetry={r.reload}/>{r.loading?<Loading/>:r.data?.requests.length?<div className="record-list">
      {r.data.requests.map(entry=><div className="record flex-wrap" key={entry.jid}>
        <div className="flex-1 min-w-[130px]"><strong>{humanJid(entry.jid)}</strong><p className="muted text-xs">{timestamp(entry.request_time??null)}</p></div>
        <Button size="sm" disabled={busy} onClick={()=>void action(entry.jid,true)}>Approve</Button>
        <Button variant="outline" size="sm" disabled={busy} onClick={()=>void action(entry.jid,false)}>Reject</Button>
      </div>)}
    </div>:r.data?<Empty title="No pending requests"/>:null}</>}
  </Panel>;
}

function DetailsForm({data,path,back,openChat,reload,outcomes,storeResults,requestsShown,setRequestsShown}:{data:GroupDetails;path:string;back:()=>void;openChat:(id:string)=>void;reload:()=>void;outcomes:ParticipantResult[];storeResults:(results:ParticipantResult[])=>void;requestsShown:boolean;setRequestsShown:(value:boolean)=>void}) {
  const [name,setName]=useState(data.subject||"");
  const [description,setDescription]=useState(data.description||"");
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState("");
  const [invite,setInvite]=useState<Invite|null>(null);
  const [people,setPeople]=useState("");
  const [action,setAction]=useState("add");

  async function run(suffix:string,body:object,message:string,withResults=false) {
    if(busy)return false;
    setBusy(true);setError("");
    try {
      if(withResults) {
        const result=await request<{participants:ParticipantResult[]}>(path+suffix,body);
        storeResults(result.participants);
        reportParticipantResults(result.participants);
      } else {
        await request(path+suffix,body);
        toast.success(message);
      }
      reload();
      return true;
    } catch(e) {
      setError((e as Error).message);
      toast.error((e as Error).message);
      return false;
    } finally {setBusy(false);}
  }
  function setting(setting:string,property:string,value:unknown) {
    return run("/settings",{setting,[property]:value},"Group setting updated");
  }
  async function loadInvite(reset=false) {
    if(reset&&!confirm("Reset the invite link? The old link will stop working."))return;
    setBusy(true);setError("");
    try {setInvite(await request<Invite>(path+"/invite"+(reset?"/reset":""),reset?{}:undefined));}
    catch(e){setError((e as Error).message);toast.error((e as Error).message);}
    finally{setBusy(false);}
  }
  async function membership(e:FormEvent) {
    e.preventDefault();
    const list=participantsOf(people);
    if(!list.length)return;
    if(action==="remove"&&!confirm("Remove "+list.length+" participant(s) from this group?"))return;
    storeResults([]);
    if(await run("/participants",{action,participants:list},"Group participants updated",true))setPeople("");
  }
  async function leave() {
    if(!confirm("Leave this WhatsApp group?"))return;
    setBusy(true);setError("");
    try{await request(path+"/leave",{});toast.success("Group left");back();}
    catch(e){setError((e as Error).message);toast.error((e as Error).message);}
    finally{setBusy(false);}
  }
  const booleanSettings = [
    ["Edit group info: admins only","locked",data.locked],
    ["Send messages: admins only","announcement",data.announcement],
    ["Require approval to join","membership_approval",data.membership_approval],
    ["Restrict frequently forwarded messages","no_frequently_forwarded",data.no_frequently_forwarded],
    ["Allow admin reports","allow_admin_reports",data.allow_admin_reports],
    ["Enable group history","group_history",data.group_history],
    ["Limit sharing","limit_sharing",data.limit_sharing],
  ] as const;

  return <>
    <Panel title={data.subject||humanJid(data.id)} detail={(data.participant_count??data.participants.length)+" participants"} actions={<div className="flex gap-2"><Button variant="ghost" size="sm" onClick={back}><ArrowLeft/> Groups</Button><Button variant="outline" size="sm" onClick={()=>openChat(data.id)}>Open chat</Button></div>}>
      <GroupPicture path={path} data={data} busy={busy} run={run}/>
      <form onSubmit={e=>{e.preventDefault();void run("/subject",{subject:name},"Group name updated");}} className="flex flex-col gap-2">
        <Field><FieldLabel htmlFor="group-subject">Group name</FieldLabel><div className="flex gap-2"><Input id="group-subject" required value={name} onChange={e=>setName(e.target.value)}/><Button type="submit" variant="outline" disabled={busy||name===(data.subject||"")}><Save/> Save</Button></div></Field>
      </form>
      <form onSubmit={e=>{e.preventDefault();void run("/description",{description:description.trim()||null},"Group description updated");}} className="flex flex-col gap-2">
        <Field><FieldLabel htmlFor="group-description">Description</FieldLabel><Textarea id="group-description" rows={3} value={description} onChange={e=>setDescription(e.target.value)} maxLength={2048}/></Field><Button type="submit" variant="outline" className="self-start" disabled={busy||description===(data.description||"")}><Save/> Save description</Button>
      </form>
      <ErrorNote message={error}/>
    </Panel>
    <Panel title="Group permissions" detail="Choose and save each setting independently. WhatsApp applies permissions based on your role.">
      <div className="record-list">
        {booleanSettings.map(([label,key,value])=><GroupSetting key={key} label={label} current={typeof value==="boolean"?String(value):null} options={boolOptions} disabled={busy} onSave={selected=>setting(key,"enabled",selected==="true")}/>)}
        <GroupSetting label="Disappearing messages" current={data.ephemeral_duration==null?null:String(data.ephemeral_duration)} options={timerOptions} disabled={busy} onSave={selected=>setting("ephemeral","duration",Number(selected))}/>
        <GroupSetting label="Who can add members" current={data.member_add_mode} options={[["admin_add","Admins"],["all_member_add","All members"]]} disabled={busy} onSave={selected=>setting("member_add_mode","mode",selected)}/>
        <GroupSetting label="Who can share invite links" current={data.member_link_mode} options={[["admin_link","Admins"],["all_member_link","All members"]]} disabled={busy} onSave={selected=>setting("member_link_mode","mode",selected)}/>
        <GroupSetting label="Who can share group history" current={data.member_share_history_mode} options={[["admin_share","Admins"],["all_member_share","All members"]]} disabled={busy} onSave={selected=>setting("member_share_history_mode","mode",selected)}/>
      </div>
    </Panel>
    <Panel title="Participants" actions={<Button variant="ghost" size="icon-sm" aria-label="Refresh participants" onClick={reload}><RefreshCw/></Button>}>
      <div className="record-list">{data.participants.map(member=><div className="record" key={member.jid}><strong className="flex-1">{member.username||humanJid(member.jid)}</strong><span className="muted">{member.role}</span><Button size="sm" variant="outline" disabled={busy} onClick={()=>{setPeople(member.jid);setAction("remove");}}>Manage</Button></div>)}</div>
      <form onSubmit={membership} className="flex flex-col gap-3">
        <Field><FieldLabel htmlFor="participant-action">Action</FieldLabel><select id="participant-action" className="select-control" value={action} onChange={e=>setAction(e.target.value)}><option value="add">Add participants</option><option value="remove">Remove participants</option><option value="promote">Promote to admin</option><option value="demote">Demote admin</option></select></Field>
        <Field><FieldLabel htmlFor="group-people">Participants</FieldLabel><Textarea id="group-people" value={people} onChange={e=>setPeople(e.target.value)} rows={2} required/><FieldDescription>Phone numbers or direct JIDs separated by commas or new lines.</FieldDescription></Field>
        <Button className="self-start" type="submit" disabled={busy||!people.trim()}>Apply</Button>
      </form><ParticipantResults outcomes={outcomes}/>
    </Panel>
    <MembershipRequests path={path} busy={busy} run={run} storeResults={storeResults} shown={requestsShown} setShown={setRequestsShown}/>
    <Panel title="Invitation link">
      <div className="flex flex-wrap gap-2"><Button variant="outline" size="sm" disabled={busy} onClick={()=>void loadInvite()}>Get invite link</Button><Button variant="outline" size="sm" disabled={busy} onClick={()=>void loadInvite(true)}>Reset invite link</Button></div>
      {invite&&<div className="flex gap-2"><Input readOnly value={invite.url} aria-label="Group invitation link"/><Button size="icon" variant="outline" aria-label="Copy invite link" onClick={()=>void navigator.clipboard.writeText(invite.url).then(()=>toast.success("Copied"),()=>toast.error("Clipboard unavailable"))}><Copy/></Button></div>}
    </Panel>
    <Panel title="Leave group"><Button variant="destructive" disabled={busy} className="self-start" onClick={()=>void leave()}>Leave group</Button></Panel>
  </>;
}

function GroupDetailsView({path,group,back,openChat}:{path:string;group:string;back:()=>void;openChat:(jid:string)=>void}) {
  const endpoint=path+"/groups/"+encodeURIComponent(group);
  const r=useResource<GroupDetails>(endpoint);
  const [outcomes,storeResults]=useState<ParticipantResult[]>([]);
  const [requestsShown,setRequestsShown]=useState(false);
  return r.loading?<Loading/>:r.error?<><Button variant="ghost" className="self-start" onClick={back}><ArrowLeft/> Groups</Button><ErrorNote message={r.error} onRetry={r.reload}/></>:r.data?<DetailsForm key={JSON.stringify(r.data)} data={r.data} path={endpoint} back={back} openChat={openChat} reload={r.reload} outcomes={outcomes} storeResults={storeResults} requestsShown={requestsShown} setRequestsShown={setRequestsShown}/>:null;
}

export function GroupsSettings({path,openChat}: {path:string;openChat:(jid:string)=>void}) {
  const r=useResource<{groups:Group[]}>(path+"/groups");
  const [group,setGroup]=useState<string|null>(null);
  const [creating,setCreating]=useState(false);
  const [joining,setJoining]=useState(false);
  const [name,setName]=useState("");
  const [description,setDescription]=useState("");
  const [people,setPeople]=useState("");
  const [invite,setInvite]=useState("");
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState("");

  async function create(e:FormEvent) {
    e.preventDefault();setBusy(true);setError("");
    try {
      const data=await request<GroupDetails>(path+"/groups",{subject:name,description:description.trim()||null,participants:participantsOf(people)});
      toast.success("Group created");setCreating(false);r.reload();setGroup(data.id);
    } catch(e){setError((e as Error).message);}
    finally{setBusy(false);}
  }
  async function join(e:FormEvent) {
    e.preventDefault();setBusy(true);setError("");
    try {
      const result=await request<{id:string;status:string}>(path+"/groups/join",{invite:invite.trim()});
      setJoining(false);r.reload();
      if(result.status==="joined"){toast.success("Group joined");setGroup(result.id);}
      else toast.info("Join request submitted. An admin must approve it.");
    }catch(e){setError((e as Error).message);}
    finally{setBusy(false);}
  }

  if(group)return <GroupDetailsView key={group} path={path} group={group} back={()=>{setGroup(null);r.reload();}} openChat={openChat}/>;
  return <><Panel title="Groups" actions={<div className="flex flex-wrap gap-2">
    <Button variant="ghost" size="icon-sm" aria-label="Refresh groups" onClick={r.reload}><RefreshCw/></Button>
    <Button variant="outline" size="sm" onClick={()=>{setInvite("");setError("");setJoining(true);}}>Join via invite</Button>
    <Button size="sm" onClick={()=>{setName("");setDescription("");setPeople("");setError("");setCreating(true);}}><Plus/> Create group</Button>
  </div>}>
    <ErrorNote message={r.error} onRetry={r.reload}/>
    {r.loading?<Loading/>:r.data?.groups.length?<div className="record-list">{r.data.groups.map(g=><div className="record flex-wrap" key={g.id}><Users size={16}/><div className="flex-1 min-w-0"><strong>{g.subject||humanJid(g.id)}</strong><p className="muted text-xs">{g.participant_count??"Unknown"} participants</p></div><Button variant="outline" size="sm" onClick={()=>setGroup(g.id)}>Manage</Button><Button variant="ghost" size="sm" onClick={()=>openChat(g.id)}>Open chat</Button></div>)}</div>:r.data?<Empty title="No groups"/>:null}
  </Panel>
  <Dialog open={creating} onOpenChange={setCreating}><DialogContent><DialogHeader><DialogTitle>Create WhatsApp group</DialogTitle><DialogDescription>Add the group name and optional participants.</DialogDescription></DialogHeader><form className="flex flex-col gap-4" onSubmit={create}>
    <Field><FieldLabel htmlFor="new-group-name">Name</FieldLabel><Input id="new-group-name" required value={name} onChange={e=>setName(e.target.value)}/></Field>
    <Field><FieldLabel htmlFor="new-group-description">Description</FieldLabel><Textarea id="new-group-description" value={description} onChange={e=>setDescription(e.target.value)} maxLength={2048}/></Field>
    <Field><FieldLabel htmlFor="new-group-participants">Participants</FieldLabel><Textarea id="new-group-participants" value={people} onChange={e=>setPeople(e.target.value)}/><FieldDescription>Phone numbers or direct JIDs, separated by commas or new lines.</FieldDescription></Field><ErrorNote message={error}/>
    <DialogFooter><Button variant="outline" type="button" onClick={()=>setCreating(false)}>Cancel</Button><Button disabled={busy||!name.trim()} type="submit">Create group</Button></DialogFooter>
  </form></DialogContent></Dialog>
  <Dialog open={joining} onOpenChange={setJoining}><DialogContent><DialogHeader><DialogTitle>Join WhatsApp group</DialogTitle><DialogDescription>Use an invitation link or code to join the group. Some groups require admin approval.</DialogDescription></DialogHeader><form className="flex flex-col gap-4" onSubmit={join}>
    <Field><FieldLabel htmlFor="group-invite-join">Invite link or code</FieldLabel><Input id="group-invite-join" required value={invite} onChange={e=>setInvite(e.target.value)}/></Field><ErrorNote message={error}/>
    <DialogFooter><Button variant="outline" type="button" onClick={()=>setJoining(false)}>Cancel</Button><Button type="submit" disabled={busy||!invite.trim()}>Join group</Button></DialogFooter>
  </form></DialogContent></Dialog></>;
}
