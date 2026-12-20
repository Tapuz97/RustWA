"use strict";

const $ = (id) => document.getElementById(id);
const state = {
  sessions: [], selectedSession: null, chats: [], selectedChat: null,
  pairId: null, pairQrKey: null, pairMethod: "qr", pairCodeSeen: false,
  pairFallback: false, polling: false, sending: false,
  messageKey: null, sessionKey: null, chatKey: null,
};

const routes = {
  health: "/api/v1/health",
  sessions: "/api/v1/sessions",
  session: (id) => `/api/v1/sessions/${encodeURIComponent(id)}`,
  mcp: "/mcp",
};

async function request(path, options = {}) {
  const response = await fetch(path, {
    method: options.method || "GET",
    headers: options.body ? { "Content-Type": "application/json" } : {},
    body: options.body ? JSON.stringify(options.body) : undefined,
    cache: "no-store",
    signal: AbortSignal.timeout(12000),
  });
  const result = await response.json().catch(() => null);
  if (!response.ok) throw new Error(result?.error || `Request failed (${response.status})`);
  if (!result || typeof result !== "object") throw new Error("Unexpected gateway response.");
  return result;
}

function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function icon(name) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("class", "icon");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
  use.setAttribute("href", `#i-${name}`);
  svg.append(use);
  return svg;
}

function selectedSession() {
  return state.sessions.find((session) => session.id === state.selectedSession);
}

function isConnected(session) {
  return /^(connected|ready|online|authenticated|logged[_ -]?in)$/i.test(String(session?.status || ""));
}

function statusClass(status) {
  if (isConnected({ status })) return "online";
  if (/disconnect|offline|error|failed|logged[_ -]?out|closed/i.test(status || "")) return "offline";
  if (/connect|pair|qr|wait|pending|start/i.test(status || "")) return "pending";
  return "";
}

function displayStatus(status) { return String(status || "Unknown").replaceAll("_", " "); }

function listEmpty(container, message, symbol = "chat") {
  const wrapper = element("div", "list-empty");
  wrapper.append(icon(symbol), element("p", "", message));
  container.replaceChildren(wrapper);
}

let toastTimer;
let pairingExpiryTimer;
function notify(message) {
  $("toast").textContent = message;
  $("toast").hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { $("toast").hidden = true; }, 4200);
}

function setError(id, message) {
  $(id).textContent = message || "";
  $(id).hidden = !message;
}

function goToPanel(panel) {
  document.querySelector(".workspace").dataset.panel = panel;
  document.querySelectorAll("[data-panel].mobile-tabs button, .mobile-tabs button[data-panel]").forEach((button) => {
    button.setAttribute("aria-selected", String(button.dataset.panel === panel));
  });
}

function showHealth(health, error = null) {
  const dot = element("span", `status-dot ${error ? "offline" : "online"}`);
  const title = error ? "Gateway unavailable" : "Gateway online";
  $("health").replaceChildren(dot, element("span", "", title));
  $("health").title = title;
  $("api-health").textContent = error || JSON.stringify(health, null, 2);
}

function renderSessions(force = false) {
  const key = JSON.stringify([state.sessions, state.selectedSession]);
  if (!force && state.sessionKey === key) return;
  state.sessionKey = key;
  $("session-count").textContent = `${state.sessions.length} ${state.sessions.length === 1 ? "account" : "accounts"}`;
  const selected = selectedSession();
  $("device-actions").hidden = !selected;
  $("pair-session").hidden = isConnected(selected);
  $("reconnect-session").disabled = !selected;
  $("disconnect-session").hidden = !selected || /^(disconnect(ed|ing)?|offline|logged[_ -]?out|closed)$/i.test(selected.status || "");
  $("chat-context").textContent = selected?.account || selected?.id || "Select a device";
  $("chat-search").disabled = !selected;
  $("new-chat").disabled = !isConnected(selected);
  $("empty-add").hidden = !!selected;
  if (!state.sessions.length) {
    listEmpty($("devices"), "No linked devices yet. Add your first account.", "device");
    return;
  }
  const fragment = document.createDocumentFragment();
  for (const session of state.sessions) {
    const button = element("button", `device-item${session.id === state.selectedSession ? " active" : ""}`);
    button.type = "button";
    button.setAttribute("aria-pressed", String(session.id === state.selectedSession));
    const deviceIcon = element("span", "device-icon");
    deviceIcon.append(icon("device"));
    const details = element("span", "device-details");
    const title = element("span", "item-title", session.id);
    title.title = session.account || session.id;
    const status = element("span", "device-state");
    status.append(element("span", `status-dot ${statusClass(session.status)}`), element("span", "", displayStatus(session.status)));
    details.append(title, status);
    if (session.error) button.title = session.error;
    button.append(deviceIcon, details, icon("chevron"));
    button.addEventListener("click", () => selectSession(session.id));
    fragment.append(button);
  }
  $("devices").replaceChildren(fragment);
}

function chatName(id) {
  const name = String(id || "");
  if (name.endsWith("@g.us")) return `Group ${name.split("@")[0]}`;
  const local = name.split("@")[0].split(":")[0];
  return /^(\+)?[0-9]{6,}$/.test(local) && !name.endsWith("@lid") ? `+${local.replace(/^\+/, "")}` : local || "Unknown chat";
}

function avatarText(id) {
  const label = chatName(id);
  return label.startsWith("+") ? label.slice(-2) : label.slice(0, 2).toUpperCase();
}

function timestamp(value) {
  if (typeof value === "string" && !/^\d+$/.test(value)) return new Date(value);
  const n = Number(value);
  return new Date(n > 1e12 ? n : n * 1000);
}

function readableTime(value, dateAware = false) {
  if (!value) return "";
  const date = timestamp(value);
  if (Number.isNaN(date.getTime())) return "";
  if (dateAware && date.toDateString() !== new Date().toDateString()) return date.toLocaleDateString(undefined, { month: "short", day: "numeric" });
  return date.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
}

function renderChats(force = false) {
  const query = $("chat-search").value.trim().toLowerCase();
  const key = JSON.stringify([state.selectedSession, state.selectedChat, state.chats, query]);
  if (!force && key === state.chatKey) return;
  state.chatKey = key;
  if (!selectedSession()) return listEmpty($("chats"), "Select a device to see its conversations.");
  const chats = state.chats.filter((chat) => `${chatName(chat.id)} ${chat.id} ${chat.last_message || ""}`.toLowerCase().includes(query));
  if (!chats.length) return listEmpty($("chats"), query ? "No matching conversations." : "No conversations synchronized yet. New incoming and outgoing messages will appear here.");
  chats.sort((a, b) => timestamp(b.last_timestamp || 0) - timestamp(a.last_timestamp || 0));
  const fragment = document.createDocumentFragment();
  for (const chat of chats) {
    const button = element("button", `chat-button${chat.id === state.selectedChat ? " active" : ""}`);
    button.type = "button";
    button.setAttribute("aria-pressed", String(chat.id === state.selectedChat));
    const details = element("span", "chat-details");
    const row = element("span", "chat-line");
    const title = element("span", "item-title", chatName(chat.id));
    title.title = chat.id;
    row.append(title, element("time", "", readableTime(chat.last_timestamp, true)));
    details.append(row, element("span", "chat-preview", `${chat.from_me ? "You: " : ""}${chat.last_message || "Message"}`));
    button.append(element("span", "avatar", avatarText(chat.id)), details);
    button.addEventListener("click", () => selectChat(chat.id));
    fragment.append(button);
  }
  $("chats").replaceChildren(fragment);
}

function renderThread() {
  const chat = state.selectedChat;
  const active = Boolean(state.selectedSession && chat);
  $("thread-header").hidden = !active;
  $("messages").hidden = !active;
  $("composer").hidden = !active;
  $("conversation-empty").hidden = active;
  if (!active) return;
  $("thread-avatar").textContent = avatarText(chat);
  $("thread-title").textContent = chatName(chat);
  $("thread-id").textContent = chat;
  $("send-message").disabled = state.sending || !isConnected(selectedSession());
  if (!isConnected(selectedSession())) {
    $("compose-status").classList.add("error");
    $("compose-status").textContent = "Connect the selected device to send messages.";
  } else if ($("compose-status").textContent === "Connect the selected device to send messages.") {
    $("compose-status").classList.remove("error");
    $("compose-status").textContent = "";
  }
}

function renderMessages(messages) {
  const key = JSON.stringify([state.selectedSession, state.selectedChat, messages]);
  if (state.messageKey === key) return;
  const container = $("messages");
  const first = state.messageKey === null;
  const nearBottom = container.scrollHeight - container.scrollTop - container.clientHeight < 100;
  state.messageKey = key;
  if (!messages.length) {
    listEmpty(container, "Start the conversation by sending a message.");
    return;
  }
  const ordered = [...messages].sort((a, b) => timestamp(a.timestamp || 0) - timestamp(b.timestamp || 0));
  let previousDay = "";
  const fragment = document.createDocumentFragment();
  for (const message of ordered) {
    const date = timestamp(message.timestamp || 0);
    const day = Number.isNaN(date.getTime()) ? "" : date.toLocaleDateString(undefined, { dateStyle: "medium" });
    if (day && day !== previousDay) {
      const separator = element("div", "date-separator");
      separator.append(element("span", "", day));
      fragment.append(separator);
      previousDay = day;
    }
    const row = element("div", `message-row${message.from_me ? " outbound" : ""}`);
    const bubble = element("article", "message-bubble");
    if (!message.from_me && message.sender && message.chat !== message.sender) {
      bubble.append(element("div", "message-sender", chatName(message.sender)));
    }
    bubble.append(element("div", "message-body", message.text || "[Non-text message]"));
    const meta = element("div", "message-meta");
    meta.append(element("time", "", readableTime(message.timestamp)));
    if (message.from_me && message.status) {
      meta.append(element("span", "", displayStatus(message.status)));
      if (/sent|success|deliver|read/i.test(message.status)) meta.append(icon("check"));
    }
    bubble.append(meta);
    row.append(bubble);
    fragment.append(row);
  }
  container.replaceChildren(fragment);
  if (first || nearBottom) container.scrollTop = container.scrollHeight;
}

let selectionEpoch = 0;
function selectSession(id, navigate = true) {
  if (state.selectedSession !== id) {
    selectionEpoch++;
    state.selectedSession = id;
    state.selectedChat = null;
    state.chats = [];
    state.chatKey = null;
    state.messageKey = null;
    $("chat-search").value = "";
    $("message-text").value = "";
    $("compose-status").textContent = "";
  }
  renderSessions(true);
  renderChats(true);
  renderThread();
  if (navigate) goToPanel("chats");
  loadChats();
}

function selectChat(id) {
  if (!state.selectedSession) return;
  selectionEpoch++;
  state.selectedChat = id;
  state.messageKey = null;
  $("message-text").value = "";
  $("compose-status").textContent = "";
  renderChats(true);
  renderThread();
  listEmpty($("messages"), "Loading messages…");
  goToPanel("conversation");
  loadMessages();
}

async function loadSessions() {
  try {
    const result = await request(routes.sessions);
    state.sessions = Array.isArray(result.sessions) ? result.sessions : [];
    const previous = state.selectedSession;
    if (!selectedSession()) {
      state.selectedSession = state.sessions[0]?.id || null;
      if (previous !== state.selectedSession) {
        selectionEpoch++;
        state.selectedChat = null;
        state.chats = [];
        state.chatKey = null;
        state.messageKey = null;
      }
    }
    renderSessions();
    renderChats();
    renderThread();
    if ($("pair-dialog").open && state.pairId) await refreshPair();
  } catch (error) {
    state.sessionKey = null;
    listEmpty($("devices"), `Could not load devices: ${error.message}`, "device");
  }
}

async function loadChats() {
  if (!state.selectedSession) return;
  const session = state.selectedSession;
  try {
    const result = await request(`${routes.session(session)}/chats`);
    if (session !== state.selectedSession) return;
    state.chats = Array.isArray(result.chats) ? result.chats : [];
    renderChats();
  } catch (error) {
    if (session !== state.selectedSession) return;
    state.chatKey = null;
    listEmpty($("chats"), `Could not load conversations: ${error.message}`);
  }
}

async function loadMessages() {
  if (!state.selectedSession || !state.selectedChat) return;
  const session = state.selectedSession;
  const chat = state.selectedChat;
  const epoch = selectionEpoch;
  try {
    const query = new URLSearchParams({ chat, limit: 100 });
    const result = await request(`${routes.session(session)}/messages?${query}`);
    if (epoch !== selectionEpoch || session !== state.selectedSession || chat !== state.selectedChat) return;
    renderMessages(Array.isArray(result.messages) ? result.messages : []);
  } catch (error) {
    if (epoch !== selectionEpoch) return;
    state.messageKey = null;
    listEmpty($("messages"), `Could not load messages: ${error.message}`);
  }
}

async function refresh() {
  if (state.polling) return;
  state.polling = true;
  try {
    await Promise.all([
      request(routes.health).then(showHealth).catch((error) => showHealth(null, error.message)),
      loadSessions(),
    ]);
    await Promise.all([loadChats(), loadMessages()]);
  } finally { state.polling = false; }
}

function openPair(id = null) {
  state.pairId = id;
  state.pairQrKey = null;
  state.pairMethod = "qr";
  state.pairCodeSeen = false;
  state.pairFallback = false;
  $("pair-method-qr").checked = true;
  $("pair-phone").value = "";
  updatePairMethod();
  $("pair-qr").removeAttribute("src");
  $("qr-frame").hidden = true;
  clearPairCode();
  $("pair-done").hidden = true;
  $("session-form").hidden = !!id;
  $("pair-content").hidden = !id;
  $("session-name").value = "";
  $("pair-subheading").textContent = id ? `Session ${id}` : "Add your WhatsApp account to RustWA.";
  $("pair-status").textContent = "Preparing pairing session…";
  setError("pair-error", null);
  $("pair-dialog").showModal();
  if (id) refreshPair();
}

function updatePairMethod() {
  const usePhone = $("pair-method-phone").checked;
  $("pair-phone-field").hidden = !usePhone;
  $("pair-phone").required = usePhone;
}

function clearPairCode() {
  clearTimeout(pairingExpiryTimer);
  $("pair-code-frame").hidden = true;
  $("pair-code").textContent = "";
  $("pair-code-expiry").textContent = "";
}

function pairInstructions(method) {
  $("qr-instructions").hidden = method === "phone";
  $("phone-instructions").hidden = method !== "phone";
}

function showPairQr(id, session, fallback = false) {
  clearPairCode();
  state.pairMethod = "qr";
  if (fallback) state.pairFallback = true;
  pairInstructions("qr");
  if (session.qr_url) {
    const key = `${id}:${session.qr_expires_at || Math.floor(Date.now() / 10000)}`;
    if (key !== state.pairQrKey) {
      state.pairQrKey = key;
      // Construct the expected local image URL rather than loading external addresses.
      $("pair-qr").src = `${routes.session(id)}/qr?t=${encodeURIComponent(key)}`;
    }
    $("qr-frame").hidden = false;
    $("pair-status").textContent = fallback ? "Phone pairing is unavailable. Scan this QR code with WhatsApp instead." : "Scan the current code with WhatsApp.";
  } else {
    $("qr-frame").hidden = true;
    $("pair-qr").removeAttribute("src");
    state.pairQrKey = null;
    $("pair-status").textContent = `Status: ${displayStatus(session.status)}. Waiting for a pairing QR…`;
  }
}

async function showPairCode(id, session) {
  $("qr-frame").hidden = true;
  $("pair-qr").removeAttribute("src");
  state.pairQrKey = null;
  try {
    if (!session.pair_code_url) {
      clearPairCode();
      $("pair-status").textContent = `Status: ${displayStatus(session.status)}. Waiting for a phone pairing code…`;
      return;
    }
    const result = await request(`${routes.session(id)}/pair-code`);
    if (state.pairId !== id || !$("pair-dialog").open) return;
    const code = String(result.code || "").replace(/[\s-]/g, "");
    const expiration = result.expires_at ?? session.pairing_code_expires_at;
    const deadline = expiration ? timestamp(expiration).getTime() : null;
    clearPairCode();
    if (code) state.pairCodeSeen = true;
    if (!code || (deadline && deadline <= Date.now())) {
      if (session.qr_url) return showPairQr(id, session, true);
      $("pair-status").textContent = "Waiting for a fresh pairing code…";
      return;
    }
    $("pair-code").textContent = code.match(/.{1,4}/g).join(" ");
    $("pair-code-frame").hidden = false;
    $("pair-status").textContent = "Enter this code on your phone to approve linking.";
    if (deadline && Number.isFinite(deadline)) {
      $("pair-code-expiry").textContent = `Expires at ${readableTime(expiration)}`;
      pairingExpiryTimer = setTimeout(() => {
        clearPairCode();
        $("pair-status").textContent = "Pairing code expired. Waiting for a fresh code…";
      }, Math.min(2147483647, Math.max(0, deadline - Date.now())));
    }
  } catch (error) {
    if (state.pairId !== id || !$("pair-dialog").open) return;
    if (session.qr_url) return showPairQr(id, session, true);
    clearPairCode();
    $("pair-status").textContent = "Waiting for a fresh phone pairing code…";
    setError("pair-error", error.message);
  }
}

async function refreshPair() {
  const id = state.pairId;
  if (!id) return;
  try {
    const session = await request(routes.session(id));
    if (id !== state.pairId || !$("pair-dialog").open) return;
    setError("pair-error", session.error || null);
    if (isConnected(session)) {
      $("qr-frame").hidden = true;
      $("pair-qr").removeAttribute("src");
      clearPairCode();
      $("qr-instructions").hidden = true;
      $("phone-instructions").hidden = true;
      $("pair-status").textContent = `Device connected${session.account ? `: ${session.account}` : "."}`;
      $("pair-done").hidden = false;
      return;
    }
    $("pair-done").hidden = true;
    if (state.pairFallback) {
      showPairQr(id, session, true);
      return;
    }
    if (session.qr_url && (state.pairMethod === "phone" || session.pair_code_url) && (session.error || (state.pairCodeSeen && !session.pair_code_url))) {
      showPairQr(id, session, true);
      return;
    }
    if (session.pair_code_url || state.pairMethod === "phone") {
      state.pairMethod = "phone";
      pairInstructions("phone");
      await showPairCode(id, session);
      return;
    }
    showPairQr(id, session);
  } catch (error) {
    if (id === state.pairId) {
      clearPairCode();
      setError("pair-error", error.message);
    }
  }
}

$("pair-method-qr").addEventListener("change", updatePairMethod);
$("pair-method-phone").addEventListener("change", updatePairMethod);

$("session-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const id = $("session-name").value.trim();
  if (!/^[A-Za-z0-9_-]{1,64}$/.test(id)) return setError("pair-error", "Enter a valid session ID.");
  const usePhone = $("pair-method-phone").checked;
  const phone = $("pair-phone").value.replace(/[\s()+.-]/g, "");
  if (usePhone && !/^\d{5,15}$/.test(phone)) return setError("pair-error", "Enter an international phone number with its country code.");
  $("create-session").disabled = true;
  setError("pair-error", null);
  try {
    const body = usePhone ? { id, phone_number: phone } : { id };
    const session = await request(routes.sessions, { method: "POST", body });
    state.pairId = session.id;
    state.pairMethod = usePhone ? "phone" : "qr";
    pairInstructions(state.pairMethod);
    $("pair-phone").value = "";
    $("pair-subheading").textContent = `Session ${session.id}`;
    $("session-form").hidden = true;
    $("pair-content").hidden = false;
    state.sessions = [...state.sessions.filter((item) => item.id !== session.id), session];
    selectSession(session.id);
    await refreshPair();
  } catch (error) { setError("pair-error", error.message); }
  finally { $("create-session").disabled = false; }
});

$("reconnect-session").addEventListener("click", async () => {
  const id = state.selectedSession;
  if (!id) return;
  $("reconnect-session").disabled = true;
  try {
    const session = await request(`${routes.session(id)}/reconnect`, { method: "POST" });
    state.sessions = state.sessions.map((item) => item.id === id ? session : item);
    renderSessions(true);
    renderThread();
    await refresh();
    notify("Reconnect requested.");
  } catch (error) { notify(error.message); }
  finally { $("reconnect-session").disabled = false; }
});

$("disconnect-session").addEventListener("click", async () => {
  const id = state.selectedSession;
  if (!id || !window.confirm(`Disconnect session ${id}? Message synchronization pauses until you reconnect.`)) return;
  $("disconnect-session").disabled = true;
  try {
    const session = await request(`${routes.session(id)}/disconnect`, { method: "POST" });
    state.sessions = state.sessions.map((item) => item.id === id ? session : item);
    renderSessions(true);
    renderThread();
    notify("Device disconnected.");
    await refresh();
  } catch (error) { notify(error.message); }
  finally { $("disconnect-session").disabled = false; }
});

$("pair-qr").addEventListener("error", () => {
  $("qr-frame").hidden = true;
  $("pair-status").textContent = "Waiting for the next pairing code…";
  state.pairQrKey = null;
});

$("pair-dialog").addEventListener("close", () => {
  state.pairId = null;
  state.pairQrKey = null;
  $("pair-qr").removeAttribute("src");
  clearPairCode();
  $("pair-phone").value = "";
});

$("chat-form").addEventListener("submit", (event) => {
  event.preventDefault();
  let recipient = $("recipient").value.trim();
  if (!recipient.includes("@")) {
    recipient = recipient.replace(/[\s()+.-]/g, "");
    if (!/^\d{5,15}$/.test(recipient)) return setError("chat-error", "Enter an international number with country code, or a chat JID.");
    recipient = `${recipient}@s.whatsapp.net`;
  } else if (!/^[A-Za-z0-9_.:+-]+@[A-Za-z0-9_.-]+$/.test(recipient)) {
    return setError("chat-error", "Enter a valid WhatsApp chat JID.");
  }
  $("chat-dialog").close();
  selectChat(recipient);
});

$("composer").addEventListener("submit", async (event) => {
  event.preventDefault();
  if (state.sending || !isConnected(selectedSession()) || !state.selectedChat) return;
  const session = state.selectedSession;
  const chat = state.selectedChat;
  const text = $("message-text").value.trim();
  if (!text) return;
  state.sending = true;
  $("send-message").disabled = true;
  $("compose-status").textContent = "Sending…";
  $("compose-status").classList.remove("error");
  try {
    const sent = await request(`${routes.session(session)}/messages`, { method: "POST", body: { recipient: chat, text } });
    if (session === state.selectedSession && chat === state.selectedChat) {
      $("message-text").value = "";
      $("compose-status").textContent = "";
      // The server's stored message is authoritative. A canonical recipient may differ from the entered phone JID.
      if (sent.chat && sent.chat !== chat) selectChat(sent.chat);
      state.messageKey = null;
      await Promise.all([loadChats(), loadMessages()]);
      $("messages").scrollTop = $("messages").scrollHeight;
    }
    notify("Message submitted.");
  } catch (error) {
    if (session === state.selectedSession && chat === state.selectedChat) {
      $("compose-status").textContent = error.message;
      $("compose-status").classList.add("error");
    } else notify(error.message);
  } finally {
    state.sending = false;
    renderThread();
  }
});

$("message-text").addEventListener("keydown", (event) => {
  if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
    event.preventDefault();
    if (!$("send-message").disabled) $("composer").requestSubmit();
  }
});

async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    notify("Copied to clipboard.");
  } catch {
    notify("Clipboard access is unavailable in this browser.");
  }
}

const endpointList = [
  ["GET", routes.health], ["GET", routes.sessions], ["POST", routes.sessions],
  ["GET", `${routes.sessions}/{id}`], ["POST", `${routes.sessions}/{id}/reconnect`],
  ["POST", `${routes.sessions}/{id}/disconnect`],
  ["GET", `${routes.sessions}/{id}/qr`], ["GET", `${routes.sessions}/{id}/pair-code`], ["GET", `${routes.sessions}/{id}/chats`],
  ["GET", `${routes.sessions}/{id}/messages?chat={jid}`], ["POST", `${routes.sessions}/{id}/messages`],
];
for (const [method, path] of endpointList) {
  const row = element("button", "route-row");
  row.type = "button";
  row.title = "Copy URL";
  row.append(element("span", `method ${method.toLowerCase()}`, method), element("code", "", path), icon("copy"));
  row.addEventListener("click", () => copyText(`${location.origin}${path}`));
  $("api-endpoints").append(row);
}

$("mcp-url").textContent = `${location.origin}${routes.mcp}`;
$("copy-mcp-url").addEventListener("click", () => copyText($("mcp-url").textContent));
$("copy-recipient").addEventListener("click", () => { if (state.selectedChat) copyText(state.selectedChat); });
$("add-session").addEventListener("click", () => openPair());
$("empty-add").addEventListener("click", () => openPair());
$("pair-session").addEventListener("click", () => openPair(state.selectedSession));
$("pair-done").addEventListener("click", () => $("pair-dialog").close());
$("new-chat").addEventListener("click", () => {
  $("recipient").value = "";
  setError("chat-error", null);
  $("chat-dialog").showModal();
});
$("chat-search").addEventListener("input", () => renderChats(true));
$("refresh").addEventListener("click", () => refresh());
$("open-api").addEventListener("click", () => { $("api-dialog").showModal(); refresh(); });
for (const button of document.querySelectorAll(".close-dialog")) button.addEventListener("click", () => button.closest("dialog").close());
for (const button of document.querySelectorAll(".mobile-tabs button")) button.addEventListener("click", () => goToPanel(button.dataset.panel));

renderSessions();
renderChats();
renderThread();
refresh();
setInterval(() => { if (!document.hidden) refresh(); }, 2000);
document.addEventListener("visibilitychange", () => { if (!document.hidden) refresh(); });
