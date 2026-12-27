const meta = (name: string) => document.querySelector<HTMLMetaElement>(`meta[name="${name}"]`)?.content.trim() || "";
export const apiBase = meta("rustwa-api-base").replace(/\/$/, "");
const csrfEndpoint = meta("rustwa-csrf-endpoint");
export const mcpUrl = meta("rustwa-mcp-url") || `${location.origin}/mcp`;

export function localPath(path: string) {
  if (!path.startsWith("/api/v1/")) throw new Error("Unexpected API path");
  return `${apiBase}${path}`;
}

export const sessionPath = (id: string) => `/api/v1/sessions/${encodeURIComponent(id)}`;

export async function request<T>(path: string, body?: object): Promise<T> {
  const headers: Record<string, string> = { Accept: "application/json" };
  if (body !== undefined) {
    headers["Content-Type"] = "application/json";
    if (csrfEndpoint) {
      const response = await fetch(csrfEndpoint, { cache: "no-store", signal: AbortSignal.timeout(5000) });
      const session = await response.json().catch(() => null);
      if (response.status === 401) { location.assign("/login"); throw new Error("Sign in to continue"); }
      if (!response.ok || !session?.authorized || !session.csrf_token) throw new Error("Refresh your dashboard session");
      headers["X-CSRF-Token"] = session.csrf_token;
    }
  }
  const catalogWrite = body !== undefined && path.includes("/business/catalog/products");
  const contactSync = body !== undefined && path.endsWith("/contacts/sync");
  const catalogRead = body === undefined && (path.includes("/business/catalog") || path.includes("/business/collections"));
  const timeout = catalogWrite || contactSync ? 95000 : catalogRead ? 65000 : 25000;
  const interruptedCatalog = "The catalog request was interrupted. Refresh the catalog before retrying because WhatsApp may have accepted the change.";
  let response: Response;
  try {
    response = await fetch(localPath(path), {
      method: body === undefined ? "GET" : "POST", headers,
      body: body === undefined ? undefined : JSON.stringify(body),
      cache: "no-store", signal: AbortSignal.timeout(timeout), credentials: "same-origin",
    });
  } catch (error) {
    if (catalogWrite) throw new Error(interruptedCatalog);
    if (contactSync) throw new Error("Contact synchronization may still be running. Refresh contacts before requesting another sync.");
    throw error;
  }
  const data = await response.json().catch(() => null);
  if (response.status === 401 && csrfEndpoint) { location.assign("/login"); throw new Error("Sign in to continue"); }
  if (!response.ok) {
    if (catalogWrite && response.status === 503 && (!data?.error || data.error === "RustWA is temporarily unavailable")) throw new Error(interruptedCatalog);
    throw new Error(data?.error || `Request failed (${response.status})`);
  }
  if (data === null) throw new Error(catalogWrite ? interruptedCatalog : "The server returned an invalid response");
  return data as T;
}

export interface Session {
  id: string; display_name?: string; status: string; account?: string | null; error?: string | null;
  qr_url?: string | null; qr_expires_at?: number | null;
  pair_code_url?: string | null; pairing_code_expires_at?: number | null;
}
export interface Chat { id: string; last_message: string; last_timestamp: number; from_me: boolean }
export interface Message { id: string; session_id: string; chat: string; sender: string; text: string; from_me: boolean; timestamp: number; status: string }
export interface Health { status: string; name: string; version: string; runtime: string; transport: string; sessions_count: number }
export interface Deployment { default_country?: string | null; instance_name: string; public_url: string | null; bind_address: string; preferred_bind_address?: string | null; bind_overridden?: boolean; restart_required?: boolean; version: string; mcp_url: string; data_directory?: string }
export interface Profile { jid: string; name: string; business_name?: string | null; about: string | null; about_status: string; about_source?: "text_status" | "last_saved" | "legacy_status" | "unavailable"; picture_url: string | null; picture_status: string; is_business: boolean | null }
export interface BusinessProfile {
  description?: string | null; email?: string | null; websites?: string[]; address?: string | null;
  categories?: {id: string; name: string}[];
  business_hours?: {timezone?: string; config?: {day_of_week: string; mode: string; open_time?: number | string | null; close_time?: number | string | null}[]};
}
export interface Product {id: string; name: string; description?: string; retailer_id?: string; price_amount_1000?: number | string | null; currency?: string | null; image_url?: string | null; image_urls?: string[]; images_complete?: boolean; has_video?: boolean; unsupported_details?: boolean; url?: string | null; country_code_origin?: string | null; origin_exempt?: boolean; is_hidden?: boolean; availability?: string; review_status?: string}
export interface Collection {id: string; name: string; products?: Product[]; review_status?: string; items_may_be_truncated?: boolean}
export interface Catalog {products: Product[]; source?: "linked_catalog" | "owner_catalog"; product_writes_supported?: boolean; after_cursor?: string | null; before_cursor?: string | null}
export interface Collections {collections: Collection[]; after_cursor?: string | null}
export interface LabelItem {id: string; name: string; color?: number | null; custom?: boolean; list_type?: number | string | null; immutable?: boolean; editable?: boolean; assignable?: boolean}
export interface Membership {label_id: string; chat: string}
export interface Labels {sync_state: string; labels: LabelItem[]; memberships: Membership[]}
export interface Privacy {settings: {category:string; value:string; allowed_values?: string[]}[]}
export interface Group {id: string; subject: string; participant_count: number}
export interface ContactEntry { jid:string; last_message_at:number; name?:string | null; first_name?:string | null; saved?:boolean | null; save_on_primary_addressbook?:boolean | null }
export interface Contacts { source:string; contacts:ContactEntry[] }
export interface Blocklist { contacts:{jid:string}[] }
export interface Lookup {jid: string; status?: string; is_business?: boolean; username?: string; registered?: boolean}

export const nameOf = (session: Session) => session.display_name || session.id;
export function connected(session?: Session | null) { return session?.status === "connected"; }
export function humanJid(jid: string) {
  const local = jid.split("@")[0].split(":")[0];
  if (jid.endsWith("@g.us")) return `Group ${local}`;
  if (jid.endsWith("@s.whatsapp.net") && /^\d+$/.test(local)) return `+${local}`;
  return local || jid;
}
export function recipient(value: string) {
  const normalized = value.trim();
  if (!normalized.includes("@")) return normalized.replace(/[\s()-]/g, "");
  return normalized;
}
export function timestamp(value: number | null | undefined) {
  if (!value) return "";
  const time = new Date(value * 1000);
  return time.toDateString() === new Date().toDateString()
    ? time.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
    : time.toLocaleDateString([], { month: "short", day: "numeric" });
}
export function imageUrl(value?: string | null) {
  if (!value) return null;
  try { const url = new URL(value); return ["https:","http:"].includes(url.protocol) ? url.href : null; }
  catch { return null; }
}
