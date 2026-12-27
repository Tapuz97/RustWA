use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};
use tokio::fs;
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex, RwLock};
use tokio::task::JoinHandle;
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::*;
use whatsapp_rust::types::events::{Event, EventKind};
use whatsapp_rust::wacore::types::presence::ReceiptType;

#[derive(Clone, Serialize, JsonSchema)]
pub struct SessionInfo {
    pub id: String,
    pub status: String,
    pub qr: Option<String>,
    pub qr_expires_at: Option<u64>,
    pub pairing_code: Option<String>,
    pub pairing_code_expires_at: Option<u64>,
    pub account: Option<String>,
    pub error: Option<String>,
}

impl SessionInfo {
    fn clear_qr(&mut self) {
        self.qr = None;
        self.qr_expires_at = None;
        self.pairing_code = None;
        self.pairing_code_expires_at = None;
    }
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
pub struct Message {
    pub id: String,
    pub session_id: String,
    pub chat: String,
    pub sender: String,
    pub text: String,
    pub from_me: bool,
    pub timestamp: u64,
    pub status: String,
}

impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Message")
            .field("from_me", &self.from_me)
            .field("timestamp", &self.timestamp)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    NotFound,
    Conflict,
    InvalidInput,
    Unavailable,
    Internal,
}

#[derive(Debug)]
pub struct TransportError {
    pub kind: ErrorKind,
    message: &'static str,
}

impl TransportError {
    pub(crate) fn new(kind: ErrorKind, message: &'static str) -> Self {
        Self { kind, message }
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for TransportError {}

type Result<T> = std::result::Result<T, TransportError>;

fn storage_error() -> TransportError {
    TransportError::new(ErrorKind::Internal, "Account storage is unavailable")
}

fn timestamp() -> u64 {
    whatsapp_rust::time::now_secs_u64()
}

pub(crate) fn validate_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || !id.as_bytes()[0].is_ascii_alphanumeric()
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err(TransportError::new(
            ErrorKind::InvalidInput,
            "Use a session ID of 1–64 ASCII letters, numbers, hyphens or underscores, starting with a letter or number",
        ));
    }
    Ok(())
}

pub(crate) fn parse_recipient(input: &str) -> Result<Jid> {
    let recipient = input.trim();
    let phone = recipient.strip_prefix('+').unwrap_or(recipient);
    let jid = if !phone.is_empty() && phone.len() <= 15 && phone.bytes().all(|c| c.is_ascii_digit())
    {
        format!("{phone}@s.whatsapp.net")
    } else {
        recipient.to_owned()
    };
    // Only direct user, LID and group conversations are exposed here.
    if !matches!(
        jid.rsplit_once('@'),
        Some((_, "s.whatsapp.net" | "lid" | "g.us"))
    ) {
        return Err(TransportError::new(
            ErrorKind::InvalidInput,
            "Provide an international phone number or a direct/group chat JID",
        ));
    }
    jid.parse::<Jid>()
        .map(|jid| jid.to_non_ad())
        .map_err(|_| TransportError::new(ErrorKind::InvalidInput, "Invalid WhatsApp recipient"))
}

fn normalize_message(mut message: Message) -> Option<Message> {
    message.chat = parse_recipient(&message.chat).ok()?.to_non_ad_string();
    if let Ok(sender) = parse_recipient(&message.sender) {
        message.sender = sender.to_non_ad_string();
    }
    Some(message)
}

/// A presentation identity for one unambiguous PN/LID pair learned by the
/// linked-device SDK. The message journal retains its original addresses. This
/// lets the view reconcile older history without a destructive journal rewrite
/// and avoids guessing that equal user strings in different namespaces match.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ConversationAliases {
    lid_to_pn: HashMap<String, String>,
}

impl ConversationAliases {
    /// A single SDK backend snapshot includes historical mapping rows. An
    /// address that has more than one counterpart must remain separate, even
    /// when the newest row happens to identify one counterpart.
    fn from_pairs(pairs: impl IntoIterator<Item = (String, String)>) -> Self {
        let mut lid_sets = HashMap::<String, HashSet<String>>::new();
        let mut pn_sets = HashMap::<String, HashSet<String>>::new();
        for (lid, pn) in pairs {
            let valid_user = |user: &str| {
                !user.is_empty() && user.len() <= 32 && user.bytes().all(|b| b.is_ascii_digit())
            };
            if !valid_user(&lid) || !valid_user(&pn) {
                continue;
            }
            lid_sets.entry(lid.clone()).or_default().insert(pn.clone());
            pn_sets.entry(pn).or_default().insert(lid);
        }
        let mut lid_to_pn = HashMap::new();
        for (lid, numbers) in lid_sets {
            if numbers.len() != 1 {
                continue;
            }
            let Some(pn) = numbers.into_iter().next() else {
                continue;
            };
            if pn_sets.get(&pn).is_some_and(|lids| lids.len() == 1) {
                lid_to_pn.insert(format!("{lid}@lid"), format!("{pn}@s.whatsapp.net"));
            }
        }
        Self { lid_to_pn }
    }

    fn canonical<'a>(&'a self, jid: &'a str) -> &'a str {
        self.lid_to_pn.get(jid).map(String::as_str).unwrap_or(jid)
    }

    fn project(&self, mut message: Message) -> Message {
        message.chat = self.canonical(&message.chat).to_owned();
        message.sender = self.canonical(&message.sender).to_owned();
        message
    }

    /// Merge duplicate SDK echoes only when canonical chat, sender, ID,
    /// direction and payload match. Conflicting payloads retain both records.
    fn messages<'a>(
        &self,
        messages: impl IntoIterator<Item = &'a Message>,
        chat: Option<&str>,
    ) -> Vec<Message> {
        let canonical_chat = chat.map(|chat| self.canonical(chat));
        let mut projected = HashMap::new();
        for raw in messages {
            if canonical_chat.is_some_and(|chat| chat != self.canonical(&raw.chat)) {
                continue;
            }
            let message = self.project(raw.clone());
            let key = (
                message.chat.clone(),
                message.id.clone(),
                message.sender.clone(),
                message.from_me,
                message.text.clone(),
            );
            projected
                .entry(key)
                .and_modify(|existing: &mut Message| {
                    // Receipt updates may arrive under either alias. Keep the
                    // most advanced receipt and the earliest observed timestamp.
                    if status_rank(&message.status) > status_rank(&existing.status) {
                        existing.status.clone_from(&message.status);
                    }
                    existing.timestamp = existing.timestamp.min(message.timestamp);
                })
                .or_insert(message);
        }
        projected.into_values().collect()
    }

    fn chat_heads<'a>(&self, messages: impl IntoIterator<Item = &'a Message>) -> Vec<Message> {
        let mut latest = HashMap::<&str, &Message>::new();
        for message in messages {
            latest
                .entry(self.canonical(&message.chat))
                .and_modify(|head| {
                    let message_key =
                        (message.timestamp, &message.id, status_rank(&message.status));
                    let head_key = (head.timestamp, &head.id, status_rank(&head.status));
                    if message_key > head_key {
                        *head = message;
                    }
                })
                .or_insert(message);
        }
        latest
            .into_values()
            .map(|message| self.project(message.clone()))
            .collect()
    }

    async fn load(path: &Path) -> Self {
        let Ok(bytes) = fs::read(path).await else {
            return Self::default();
        };
        let Ok(pairs) = serde_json::from_slice::<Vec<(String, String)>>(&bytes) else {
            return Self::default();
        };
        Self::from_pairs(pairs)
    }

    async fn persist(&self, path: &Path) -> Result<()> {
        let pairs: Vec<_> = self
            .lid_to_pn
            .iter()
            .filter_map(|(lid, pn)| {
                Some((
                    lid.strip_suffix("@lid")?,
                    pn.strip_suffix("@s.whatsapp.net")?,
                ))
            })
            .collect();
        let bytes = serde_json::to_vec(&pairs).map_err(|_| storage_error())?;
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, bytes)
            .await
            .map_err(|_| storage_error())?;
        fs::rename(&temporary, path)
            .await
            .map_err(|_| storage_error())
    }
}

struct AliasCache {
    aliases: ConversationAliases,
    refreshed: Option<Instant>,
}

// Per-account append-only records hold synchronized message metadata independent
// of the protocol store. Duplicate message IDs use the latest committed record.
struct Journal {
    file: fs::File,
    messages: HashMap<(String, String), Message>,
    pending_receipts: HashMap<String, String>,
    writable: bool,
}

impl Journal {
    async fn open(path: &Path) -> Result<Self> {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(path)
            .await
            .map_err(|_| storage_error())?;
        let data = fs::read(path).await.map_err(|_| storage_error())?;
        let complete_bytes = data
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |pos| pos + 1);
        // A process interruption may have left a partial final record.
        if complete_bytes != data.len() {
            file.set_len(complete_bytes as u64)
                .await
                .map_err(|_| storage_error())?;
        }
        let mut messages = HashMap::new();
        for line in data[..complete_bytes]
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
        {
            let message: Message = serde_json::from_slice(line).map_err(|_| storage_error())?;
            if let Some(message) = normalize_message(message) {
                messages.insert((message.chat.clone(), message.id.clone()), message);
            }
        }
        file.flush().await.map_err(|_| storage_error())?;
        Ok(Self {
            file,
            messages,
            pending_receipts: HashMap::new(),
            writable: true,
        })
    }

    async fn write(&mut self, message: Message) -> Result<()> {
        self.write_batch(vec![message]).await
    }

    async fn write_batch(&mut self, messages: Vec<Message>) -> Result<()> {
        if !self.writable {
            return Err(storage_error());
        }
        let mut pending = Vec::new();
        let mut encoded = Vec::new();
        for mut message in messages.into_iter().filter_map(normalize_message) {
            let key = (message.chat.clone(), message.id.clone());
            if message.from_me
                && let Some(receipt) = self.pending_receipts.get(&message.id)
                && status_rank(receipt) > status_rank(&message.status)
            {
                message.status.clone_from(receipt);
            }
            if let Some(existing) = self.messages.get(&key) {
                if status_rank(&existing.status) > status_rank(&message.status) {
                    message.status.clone_from(&existing.status);
                }
                if existing.timestamp == message.timestamp
                    && existing.text == message.text
                    && existing.status == message.status
                {
                    continue;
                }
            }
            serde_json::to_writer(&mut encoded, &message).map_err(|_| storage_error())?;
            encoded.push(b'\n');
            pending.push((key, message));
        }
        if encoded.is_empty() {
            return Ok(());
        }
        let previous_len = self
            .file
            .metadata()
            .await
            .map_err(|_| storage_error())?
            .len();
        // If this future is cancelled mid-append, reject subsequent writes until
        // reopening can trim the incomplete record.
        self.writable = false;
        let write_result = async {
            self.file.write_all(&encoded).await?;
            self.file.flush().await?;
            self.file.sync_data().await
        }
        .await;
        if write_result.is_err() {
            // Drop a failed batch rather than appending data after a partial record.
            self.writable = self.file.set_len(previous_len).await.is_ok();
            return Err(storage_error());
        }
        self.writable = true;
        for (_, message) in &pending {
            self.pending_receipts.remove(&message.id);
        }
        self.messages.extend(pending);
        Ok(())
    }

    async fn update_receipts(&mut self, ids: &[String], status: &str) -> Result<()> {
        // A fast receipt may arrive while its send result is still being persisted.
        for id in ids {
            if self
                .messages
                .values()
                .any(|message| message.id == *id && message.from_me)
            {
                continue;
            }
            if self.pending_receipts.len() >= 4096 {
                self.pending_receipts.clear();
            }
            let pending = self.pending_receipts.entry(id.clone()).or_default();
            if status_rank(status) > status_rank(pending) {
                *pending = status.to_owned();
            }
        }
        let updates = self
            .messages
            .values()
            .filter(|message| {
                message.from_me
                    && ids.contains(&message.id)
                    && status_rank(status) > status_rank(&message.status)
            })
            .cloned()
            .map(|mut message| {
                message.status = status.to_owned();
                message
            })
            .collect();
        self.write_batch(updates).await
    }
}

fn status_rank(status: &str) -> u8 {
    match status {
        "sent" => 1,
        "delivered" => 2,
        "read" => 3,
        "played" => 4,
        _ => 0,
    }
}

struct Running {
    client: Arc<Client>,
    task: JoinHandle<()>,
}

/// A contact state observed through the WhatsApp app-state event stream or an
/// acknowledged SDK mutation. A tombstone prevents stale replayed contact names
/// from reappearing after an observed removal.
#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct ContactObservation {
    pub(crate) name: Option<String>,
    pub(crate) first_name: Option<String>,
    pub(crate) saved: bool,
    pub(crate) save_on_primary_addressbook: Option<bool>,
    pub(crate) changed_at: Option<i64>,
}

#[derive(Default, Deserialize, Serialize)]
struct ContactProjection {
    owner: Option<String>,
    records: BTreeMap<String, ContactObservation>,
}

impl ContactProjection {
    async fn load(path: &Path) -> Self {
        match fs::read(path).await {
            Ok(data) => serde_json::from_slice(&data).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    async fn persist(&self, path: &Path) -> Result<()> {
        let bytes = serde_json::to_vec(self).map_err(|_| storage_error())?;
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, bytes)
            .await
            .map_err(|_| storage_error())?;
        fs::rename(&temporary, path)
            .await
            .map_err(|_| storage_error())
    }

    fn activate(&mut self, owner: &str) -> bool {
        if self.owner.as_deref() == Some(owner) {
            return false;
        }
        self.records.clear();
        self.owner = Some(owner.to_owned());
        true
    }

    fn observe(&mut self, owner: &str, jid: &str, observation: ContactObservation) -> bool {
        if self.owner.is_none() {
            self.activate(owner);
        }
        if self.owner.as_deref() != Some(owner)
            || self.records.get(jid).is_some_and(|previous| {
                (previous.changed_at.is_some() && observation.changed_at < previous.changed_at)
                    || (observation.changed_at == previous.changed_at
                        && !previous.saved
                        && observation.saved)
            })
        {
            return false;
        }
        self.records.insert(jid.to_owned(), observation);
        true
    }
}

#[derive(Serialize, Deserialize)]
struct SavedAbout {
    owner: String,
    text: Option<String>,
}

pub(crate) struct AboutStore {
    path: PathBuf,
    last: Option<SavedAbout>,
}

impl AboutStore {
    async fn open(path: PathBuf) -> Self {
        let last = fs::read(&path)
            .await
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok());
        Self { path, last }
    }

    pub(crate) fn last(&self, owner: &Jid) -> Option<Option<String>> {
        self.last
            .as_ref()
            .filter(|saved| saved.owner == owner.to_non_ad_string())
            .map(|saved| saved.text.clone())
    }

    pub(crate) async fn record(&mut self, owner: &Jid, text: Option<&str>) -> Result<()> {
        let saved = SavedAbout {
            owner: owner.to_non_ad_string(),
            text: text.map(str::to_owned),
        };
        let data = serde_json::to_vec(&saved).map_err(|_| storage_error())?;
        self.last = Some(saved);
        let temporary = self.path.with_extension("json.tmp");
        fs::write(&temporary, data)
            .await
            .map_err(|_| storage_error())?;
        fs::rename(temporary, &self.path)
            .await
            .map_err(|_| storage_error())
    }
}

struct Session {
    directory: PathBuf,
    info: RwLock<SessionInfo>,
    journal: Mutex<Journal>,
    aliases: Mutex<AliasCache>,
    contacts: Mutex<ContactProjection>,
    about: Arc<Mutex<AboutStore>>,
    contact_sync: Arc<Mutex<()>>,
    catalog_gate: Arc<Mutex<()>>,
    catalog_epoch: Arc<AtomicU64>,
    running: Mutex<Option<Running>>,
    management: Mutex<()>,
}

impl Session {
    async fn open(id: String, directory: PathBuf) -> Result<Arc<Self>> {
        let journal = Journal::open(&directory.join("messages.jsonl")).await?;
        let aliases = ConversationAliases::load(&directory.join("conversation-aliases.json")).await;
        let contacts = ContactProjection::load(&directory.join("synced-contacts.json")).await;
        let about = AboutStore::open(directory.join("last-saved-about.json")).await;
        Ok(Arc::new(Self {
            directory,
            info: RwLock::new(SessionInfo {
                id,
                status: "disconnected".into(),
                qr: None,
                qr_expires_at: None,
                pairing_code: None,
                pairing_code_expires_at: None,
                account: None,
                error: None,
            }),
            journal: Mutex::new(journal),
            aliases: Mutex::new(AliasCache {
                aliases,
                refreshed: None,
            }),
            contacts: Mutex::new(contacts),
            about: Arc::new(Mutex::new(about)),
            contact_sync: Arc::new(Mutex::new(())),
            catalog_gate: Arc::new(Mutex::new(())),
            catalog_epoch: Arc::new(AtomicU64::new(0)),
            running: Mutex::new(None),
            management: Mutex::new(()),
        }))
    }

    async fn activate_contacts(&self, owner: &str) -> Result<()> {
        let mut contacts = self.contacts.lock().await;
        if contacts.activate(owner) {
            contacts
                .persist(&self.directory.join("synced-contacts.json"))
                .await?;
        }
        Ok(())
    }

    async fn observe_contact(
        &self,
        owner: &str,
        jid: &Jid,
        observation: ContactObservation,
    ) -> Result<()> {
        if !jid.is_pn() && !jid.is_lid() {
            return Ok(());
        }
        let mut contacts = self.contacts.lock().await;
        if contacts
            .owner
            .as_deref()
            .is_some_and(|previous| previous != owner)
        {
            return Err(storage_error());
        }
        if contacts.observe(owner, &jid.to_non_ad_string(), observation) {
            contacts
                .persist(&self.directory.join("synced-contacts.json"))
                .await?;
        }
        Ok(())
    }

    async fn status(&self) -> SessionInfo {
        let mut info = self.info.read().await.clone();
        if info.qr_expires_at.is_some_and(|end| end <= timestamp()) {
            info.qr = None;
            info.qr_expires_at = None;
        }
        if info
            .pairing_code_expires_at
            .is_some_and(|end| end <= timestamp())
        {
            info.pairing_code = None;
            info.pairing_code_expires_at = None;
        }
        info
    }

    async fn storage_failure(&self) {
        self.info.write().await.error = Some("Message history could not be saved".into());
    }

    async fn save(&self, message: Message) -> Result<()> {
        let result = self.journal.lock().await.write(message).await;
        self.aliases.lock().await.refreshed = None;
        if result.is_err() {
            self.storage_failure().await;
        }
        result
    }

    /// Read SDK-persisted mapping rows in a single consistent store snapshot.
    /// No contact-discovery network request is made and the journal is not
    /// rewritten. The sidecar is useful for a paused session after restart.
    async fn refresh_aliases(&self, client: &Client, force: bool) {
        let mut cache = self.aliases.lock().await;
        if !force
            && cache
                .refreshed
                .is_some_and(|last| last.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        let backend = client.persistence_manager().backend();
        let Ok(rows) = backend.get_all_lid_mappings().await else {
            return;
        };
        let aliases = ConversationAliases::from_pairs(
            rows.into_iter().map(|row| (row.lid, row.phone_number)),
        );
        if aliases != cache.aliases {
            // Keep the current in-memory projection even if the auxiliary
            // file cannot be stored; the SDK mapping table remains authoritative.
            let _result = aliases
                .persist(&self.directory.join("conversation-aliases.json"))
                .await;
            cache.aliases = aliases;
        }
        cache.refreshed = Some(Instant::now());
    }

    async fn conversation_aliases(&self) -> ConversationAliases {
        if let Ok(client) = self.connected_client().await {
            self.refresh_aliases(&client, false).await;
        }
        self.aliases.lock().await.aliases.clone()
    }

    async fn start(self: &Arc<Self>) -> Result<()> {
        self.start_with_phone(None).await
    }

    async fn start_with_phone(self: &Arc<Self>, phone: Option<&str>) -> Result<()> {
        self.catalog_epoch.fetch_add(1, Ordering::SeqCst);
        let mut running = self.running.lock().await;
        if running
            .as_ref()
            .is_some_and(|previous| !previous.task.is_finished())
        {
            return Ok(());
        }
        if let Some(previous) = running.take() {
            let release = previous.client.store_release();
            let _joined = previous.task.await;
            drop(previous.client);
            tokio::time::timeout(std::time::Duration::from_secs(15), release.wait())
                .await
                .map_err(|_| {
                    TransportError::new(
                        ErrorKind::Unavailable,
                        "Previous WhatsApp session is still releasing storage",
                    )
                })?;
        }
        {
            let mut info = self.info.write().await;
            info.status = "connecting".into();
            info.clear_qr();
            info.error = None;
        }

        let path = self.directory.join("session.sqlite");
        let store = SqliteStore::open(path.to_string_lossy().as_ref())
            .await
            .map_err(|_| storage_error())?;
        let qr_session = Arc::downgrade(self);
        let pair_session = Arc::downgrade(self);
        let pair_error_session = Arc::downgrade(self);
        let connected_session = Arc::downgrade(self);
        let logged_out_session = Arc::downgrade(self);
        let message_session = Arc::downgrade(self);
        let other_session = Arc::downgrade(self);
        let mut builder = Bot::builder()
            .with_backend(store)
            .on_qr_code(move |code, timeout| {
                let session = qr_session.clone();
                async move {
                    if let Some(session) = session.upgrade() {
                        let mut info = session.info.write().await;
                        info.status = "pairing".into();
                        info.qr = Some(code);
                        info.qr_expires_at = Some(timestamp().saturating_add(timeout.as_secs()));
                    }
                }
            })
            .on_pair_code(move |code, timeout| {
                let session = pair_session.clone();
                async move {
                    if let Some(session) = session.upgrade() {
                        let mut info = session.info.write().await;
                        info.status = "pairing".into();
                        info.pairing_code = Some(code);
                        info.pairing_code_expires_at =
                            Some(timestamp().saturating_add(timeout.as_secs()));
                    }
                }
            })
            .on_pair_code_error(move |_, _| {
                let session = pair_error_session.clone();
                async move {
                    if let Some(session) = session.upgrade() {
                        let mut info = session.info.write().await;
                        info.error = Some(
                            "Phone-code pairing failed; use QR pairing or try again later".into(),
                        );
                        info.pairing_code = None;
                        info.pairing_code_expires_at = None;
                    }
                }
            })
            .on_connected(move |client| {
                let session = connected_session.clone();
                async move {
                    if let Some(session) = session.upgrade() {
                        session.catalog_epoch.fetch_add(1, Ordering::SeqCst);
                        session.refresh_aliases(&client, true).await;
                        if let Some(owner) = client.pn().or_else(|| client.lid()) {
                            let _result =
                                session.activate_contacts(&owner.to_non_ad_string()).await;
                        }
                        let mut info = session.info.write().await;
                        info.status = "connected".into();
                        info.account = client
                            .pn()
                            .or_else(|| client.lid())
                            .map(|jid| jid.to_non_ad_string());
                        info.clear_qr();
                    }
                }
            })
            .on_logged_out(move |_| {
                let session = logged_out_session.clone();
                async move {
                    if let Some(session) = session.upgrade() {
                        session.catalog_epoch.fetch_add(1, Ordering::SeqCst);
                        let mut info = session.info.write().await;
                        info.status = "logged_out".into();
                        info.clear_qr();
                        info.account = None;
                    }
                }
            })
            .on_message(move |ctx| {
                let session = message_session.clone();
                async move {
                    let Some(session) = session.upgrade() else {
                        return;
                    };
                    // Do not capture expiring chat content into the permanent journal.
                    if ctx.ephemeral_expiration.is_some_and(|seconds| seconds > 0) {
                        return;
                    }
                    let Some(text) = ctx.message.text_content() else {
                        return;
                    };
                    let id = session.info.read().await.id.clone();
                    let message = Message {
                        id: ctx.info.id.to_string(),
                        session_id: id,
                        chat: ctx.info.source.chat.to_non_ad_string(),
                        sender: ctx.info.source.sender.to_non_ad_string(),
                        text: text.to_owned(),
                        from_me: ctx.info.source.is_from_me,
                        timestamp: ctx.info.timestamp.as_secs().max(0) as u64,
                        status: if ctx.info.source.is_from_me {
                            "sent"
                        } else {
                            "received"
                        }
                        .into(),
                    };
                    let _result = session.save(message).await;
                }
            })
            .on_event_for(
                &[
                    EventKind::Disconnected,
                    EventKind::Receipt,
                    EventKind::HistorySync,
                    EventKind::ContactUpdate,
                    EventKind::ContactRemoved,
                ],
                move |event, client| {
                    let session = other_session.clone();
                    async move {
                        let Some(session) = session.upgrade() else {
                            return;
                        };
                        match &*event {
                            Event::ContactUpdate(update) => {
                                if let Some(owner) = client.pn().or_else(|| client.lid()) {
                                    let _result = session
                                        .observe_contact(
                                            &owner.to_non_ad_string(),
                                            &update.jid,
                                            ContactObservation {
                                                name: update.action.full_name.clone(),
                                                first_name: update.action.first_name.clone(),
                                                saved: true,
                                                save_on_primary_addressbook: update
                                                    .action
                                                    .save_on_primary_addressbook,
                                                changed_at: update
                                                    .action_timestamp
                                                    .map(|value| value.as_millis()),
                                            },
                                        )
                                        .await;
                                }
                            }
                            Event::ContactRemoved(update) => {
                                if let Some(owner) = client.pn().or_else(|| client.lid()) {
                                    let _result = session
                                        .observe_contact(
                                            &owner.to_non_ad_string(),
                                            &update.jid,
                                            ContactObservation {
                                                name: None,
                                                first_name: None,
                                                saved: false,
                                                save_on_primary_addressbook: None,
                                                changed_at: update
                                                    .action_timestamp
                                                    .map(|value| value.as_millis()),
                                            },
                                        )
                                        .await;
                                }
                            }
                            Event::Disconnected(_) => {
                                session.catalog_epoch.fetch_add(1, Ordering::SeqCst);
                                let mut info = session.info.write().await;
                                if info.status != "logged_out" {
                                    info.status = "disconnected".into();
                                }
                                info.clear_qr();
                            }
                            Event::Receipt(receipt) => {
                                let status = match receipt.r#type {
                                    ReceiptType::Delivered => "delivered",
                                    ReceiptType::Read => "read",
                                    ReceiptType::Played => "played",
                                    _ => return,
                                };
                                let ids: Vec<_> = receipt
                                    .message_ids
                                    .iter()
                                    .map(ToString::to_string)
                                    .collect();
                                if session
                                    .journal
                                    .lock()
                                    .await
                                    .update_receipts(&ids, status)
                                    .await
                                    .is_err()
                                {
                                    session.storage_failure().await;
                                }
                            }
                            Event::HistorySync(history) => {
                                let Some(history) = history.get() else { return };
                                let id = session.info.read().await.id.clone();
                                let own_jid = client
                                    .pn()
                                    .or_else(|| client.lid())
                                    .map(|jid| jid.to_non_ad_string())
                                    .unwrap_or_default();
                                let mut messages = Vec::new();
                                for conversation in &history.conversations {
                                    if conversation.ephemeral_expiration.unwrap_or(0) > 0 {
                                        continue;
                                    }
                                    for entry in &conversation.messages {
                                        let Some(message) = entry.message.as_option() else {
                                            continue;
                                        };
                                        let Some(text) = message
                                            .message
                                            .as_option()
                                            .and_then(|msg| msg.text_content())
                                        else {
                                            continue;
                                        };
                                        let key = &message.key;
                                        let Some(message_id) = key.id.as_ref() else {
                                            continue;
                                        };
                                        let chat = key
                                            .remote_jid
                                            .as_ref()
                                            .unwrap_or(&conversation.id)
                                            .to_string();
                                        let from_me = key.from_me.unwrap_or(false);
                                        let sender = if from_me {
                                            own_jid.clone()
                                        } else {
                                            key.participant.as_ref().unwrap_or(&chat).to_string()
                                        };
                                        messages.push(Message {
                                            id: message_id.to_string(),
                                            session_id: id.clone(),
                                            chat,
                                            sender,
                                            text: text.to_owned(),
                                            from_me,
                                            timestamp: message.message_timestamp.unwrap_or(0),
                                            status: if from_me { "sent" } else { "received" }
                                                .into(),
                                        });
                                    }
                                }
                                if session
                                    .journal
                                    .lock()
                                    .await
                                    .write_batch(messages)
                                    .await
                                    .is_err()
                                {
                                    session.storage_failure().await;
                                }
                                session.aliases.lock().await.refreshed = None;
                            }
                            _ => {}
                        }
                    }
                },
            );
        if let Some(phone_number) = phone {
            builder = builder.with_pair_code(PairCodeOptions {
                phone_number: phone_number.to_owned(),
                ..Default::default()
            });
        }
        let bot = builder.build().await.map_err(|_| {
            TransportError::new(
                ErrorKind::Internal,
                "Unable to initialize the WhatsApp client",
            )
        })?;
        let client = bot.client();
        let session = Arc::downgrade(self);
        let task = tokio::spawn(async move {
            let _reason = bot.run().await;
            if let Some(session) = session.upgrade() {
                let mut info = session.info.write().await;
                if info.status != "logged_out" {
                    info.status = "disconnected".into();
                }
                info.clear_qr();
            }
        });
        *running = Some(Running { client, task });
        Ok(())
    }

    async fn connected_client(&self) -> Result<Arc<Client>> {
        let running = self.running.lock().await;
        running
            .as_ref()
            .filter(|run| !run.task.is_finished() && run.client.is_logged_in())
            .map(|run| run.client.clone())
            .ok_or_else(|| {
                TransportError::new(ErrorKind::Unavailable, "WhatsApp account is not connected")
            })
    }
}

#[derive(Clone)]
pub struct TransportManager {
    root: Arc<PathBuf>,
    sessions: Arc<RwLock<HashMap<String, Arc<Session>>>>,
}

pub(crate) struct CatalogScope {
    pub(crate) client: Arc<Client>,
    pub(crate) owner: Jid,
    epoch: Arc<AtomicU64>,
    generation: u64,
    _guard: tokio::sync::OwnedMutexGuard<()>,
}

impl CatalogScope {
    pub(crate) fn verify(&self) -> Result<()> {
        let owner = self
            .client
            .lid()
            .or_else(|| self.client.pn())
            .map(|jid| jid.to_non_ad());
        if self.epoch.load(Ordering::SeqCst) != self.generation
            || owner.as_ref() != Some(&self.owner)
            || !self.client.is_logged_in()
            || !self.client.is_socket_connected()
        {
            return Err(TransportError::new(
                ErrorKind::Unavailable,
                "WhatsApp catalog connection changed; retry the operation",
            ));
        }
        Ok(())
    }
}

impl TransportManager {
    pub(crate) async fn begin_catalog(&self, id: &str) -> Result<CatalogScope> {
        let session = self.session(id).await?;
        let guard = tokio::time::timeout(
            Duration::from_secs(40),
            session.catalog_gate.clone().lock_owned(),
        )
        .await
        .map_err(|_| {
            TransportError::new(
                ErrorKind::Conflict,
                "Another catalog operation is running for this account",
            )
        })?;
        let generation = session.catalog_epoch.load(Ordering::SeqCst);
        let client = session.connected_client().await?;
        let owner = client
            .lid()
            .or_else(|| client.pn())
            .map(|jid| jid.to_non_ad())
            .ok_or_else(|| {
                TransportError::new(
                    ErrorKind::Unavailable,
                    "WhatsApp account identity is unavailable",
                )
            })?;
        let scope = CatalogScope {
            client,
            owner,
            epoch: session.catalog_epoch.clone(),
            generation,
            _guard: guard,
        };
        scope.verify()?;
        Ok(scope)
    }
    pub(crate) async fn begin_contact_sync(
        &self,
        id: &str,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        self.session(id)
            .await?
            .contact_sync
            .clone()
            .try_lock_owned()
            .map_err(|_| {
                TransportError::new(
                    ErrorKind::Conflict,
                    "A contact collection replay is already running for this account",
                )
            })
    }

    pub(crate) async fn contact_observations(
        &self,
        id: &str,
    ) -> Result<BTreeMap<String, ContactObservation>> {
        let session = self.session(id).await?;
        let entries = session.contacts.lock().await.records.clone();
        Ok(entries)
    }

    pub(crate) async fn observe_contact(
        &self,
        id: &str,
        owner: &Jid,
        jid: &Jid,
        observation: ContactObservation,
    ) -> Result<()> {
        self.session(id)
            .await?
            .observe_contact(&owner.to_non_ad_string(), jid, observation)
            .await
    }
    pub async fn list_chat_heads(&self, id: &str) -> Result<Vec<Message>> {
        let session = self.session(id).await?;
        let aliases = session.conversation_aliases().await;
        let journal = session.journal.lock().await;
        let mut messages = aliases.chat_heads(journal.messages.values());
        messages.sort_by(|left, right| {
            right
                .timestamp
                .cmp(&left.timestamp)
                .then_with(|| right.id.cmp(&left.id))
        });
        Ok(messages)
    }

    pub(crate) async fn canonical_chat(&self, id: &str, chat: &str) -> Result<Jid> {
        let jid = parse_recipient(chat)?;
        let session = self.session(id).await?;
        let aliases = session.conversation_aliases().await;
        parse_recipient(aliases.canonical(&jid.to_non_ad_string()))
    }

    pub(crate) async fn alternate_lid(&self, id: &str, chat: &str) -> Result<Option<Jid>> {
        let jid = parse_recipient(chat)?;
        let session = self.session(id).await?;
        let aliases = session.conversation_aliases().await;
        let text = jid.to_non_ad_string();
        let canonical = aliases.canonical(&text);
        aliases
            .lid_to_pn
            .iter()
            .find_map(|(lid, pn)| (pn == canonical).then_some(lid))
            .map(|lid| parse_recipient(lid))
            .transpose()
    }

    /// Canonical display identifiers for a batch of SDK chat keys. Unsupported
    /// namespaces such as system labels pass through unchanged.
    pub(crate) async fn canonical_chat_values(
        &self,
        id: &str,
        chats: &[String],
    ) -> Result<Vec<String>> {
        let session = self.session(id).await?;
        let aliases = session.conversation_aliases().await;
        Ok(chats
            .iter()
            .map(|chat| {
                let normalized = parse_recipient(chat)
                    .map(|jid| jid.to_non_ad_string())
                    .unwrap_or_else(|_| chat.clone());
                aliases.canonical(&normalized).to_owned()
            })
            .collect())
    }

    /// Keep exact wire-level chat indexes for app-state mutations. When a
    /// conversation has already appeared under either alias, prefer its most
    /// recently observed raw address; otherwise keep the supplied address.
    pub(crate) async fn raw_chat_jid(&self, id: &str, chat: &str) -> Result<Jid> {
        let requested = parse_recipient(chat)?;
        let session = self.session(id).await?;
        let aliases = session.conversation_aliases().await;
        let requested_text = requested.to_non_ad_string();
        let canonical = aliases.canonical(&requested_text);
        let journal = session.journal.lock().await;
        let latest = journal
            .messages
            .values()
            .filter(|message| aliases.canonical(&message.chat) == canonical)
            .max_by_key(|message| (message.timestamp, &message.id));
        match latest {
            Some(message) => parse_recipient(&message.chat),
            None => Ok(requested),
        }
    }

    pub async fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(&root)
            .await
            .map_err(|_| storage_error())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))
                .await
                .map_err(|_| storage_error())?;
        }
        let mut entries = fs::read_dir(&root).await.map_err(|_| storage_error())?;
        let mut sessions = HashMap::new();
        while let Some(entry) = entries.next_entry().await.map_err(|_| storage_error())? {
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if validate_id(&id).is_err()
                || !entry
                    .file_type()
                    .await
                    .map_err(|_| storage_error())?
                    .is_dir()
            {
                continue;
            }
            if !fs::try_exists(entry.path().join("session.sqlite"))
                .await
                .map_err(|_| storage_error())?
            {
                continue;
            }
            let session = Session::open(id.clone(), entry.path()).await?;
            if !fs::try_exists(session.directory.join("paused"))
                .await
                .map_err(|_| storage_error())?
                && session.start().await.is_err()
            {
                let mut info = session.info.write().await;
                info.status = "error".into();
                info.error = Some("Persisted session could not be started".into());
            }
            sessions.insert(id, session);
        }
        Ok(Self {
            root: Arc::new(root),
            sessions: Arc::new(RwLock::new(sessions)),
        })
    }

    async fn session(&self, id: &str) -> Result<Arc<Session>> {
        validate_id(id)?;
        self.sessions
            .read()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| TransportError::new(ErrorKind::NotFound, "WhatsApp session not found"))
    }

    pub(crate) async fn client_for(&self, id: &str) -> Result<Arc<Client>> {
        self.session(id).await?.connected_client().await
    }

    pub(crate) async fn about_store(
        &self,
        id: &str,
    ) -> Result<tokio::sync::OwnedMutexGuard<AboutStore>> {
        Ok(self.session(id).await?.about.clone().lock_owned().await)
    }

    pub async fn create_session(&self, id: &str) -> Result<SessionInfo> {
        self.create(id, None).await
    }

    pub async fn create_session_with_phone(&self, id: &str, phone: &str) -> Result<SessionInfo> {
        let phone = phone.trim();
        let digits = phone.strip_prefix('+').unwrap_or(phone);
        if !(6..=15).contains(&digits.len())
            || digits.starts_with('0')
            || !digits.bytes().all(|c| c.is_ascii_digit())
        {
            return Err(TransportError::new(
                ErrorKind::InvalidInput,
                "Provide an international phone number including its country code",
            ));
        }
        self.create(id, Some(digits)).await
    }

    async fn create(&self, id: &str, phone: Option<&str>) -> Result<SessionInfo> {
        validate_id(id)?;
        let mut sessions = self.sessions.write().await;
        if sessions.contains_key(id) {
            return Err(TransportError::new(
                ErrorKind::Conflict,
                "Session ID already exists",
            ));
        }
        let directory = self.root.join(id);
        fs::create_dir(&directory).await.map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                TransportError::new(ErrorKind::Conflict, "Session directory already exists")
            } else {
                storage_error()
            }
        })?;
        let session = Session::open(id.to_owned(), directory).await?;
        sessions.insert(id.to_owned(), session.clone());
        if let Err(error) = session.start_with_phone(phone).await {
            let mut info = session.info.write().await;
            info.status = "error".into();
            info.error = Some(error.to_string());
            return Err(error);
        }
        Ok(session.status().await)
    }

    pub async fn list_sessions(&self) -> Vec<SessionInfo> {
        let sessions: Vec<_> = self.sessions.read().await.values().cloned().collect();
        let mut infos = Vec::new();
        for session in sessions {
            infos.push(session.status().await);
        }
        infos.sort_by(|left, right| left.id.cmp(&right.id));
        infos
    }

    pub async fn get_status(&self, id: &str) -> Result<SessionInfo> {
        Ok(self.session(id).await?.status().await)
    }

    pub async fn reconnect(&self, id: &str) -> Result<SessionInfo> {
        let session = self.session(id).await?;
        let _management = session.management.lock().await;
        match fs::remove_file(session.directory.join("paused")).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(storage_error()),
        }
        let client = {
            let running = session.running.lock().await;
            running
                .as_ref()
                .filter(|run| !run.task.is_finished())
                .map(|run| run.client.clone())
        };
        if let Some(client) = client {
            client.reconnect_immediately().await;
        } else {
            session.start().await?;
        }
        Ok(session.status().await)
    }

    pub async fn disconnect(&self, id: &str) -> Result<SessionInfo> {
        let session = self.session(id).await?;
        session.catalog_epoch.fetch_add(1, Ordering::SeqCst);
        let _management = session.management.lock().await;
        let mut running = session.running.lock().await;
        fs::write(session.directory.join("paused"), b"")
            .await
            .map_err(|_| storage_error())?;
        if let Some(run) = running.take() {
            let release = run.client.store_release();
            if !run.task.is_finished() {
                let _report = run.client.shutdown().await;
            }
            let _joined = run.task.await;
            drop(run.client);
            tokio::time::timeout(std::time::Duration::from_secs(15), release.wait())
                .await
                .map_err(|_| {
                    TransportError::new(
                        ErrorKind::Unavailable,
                        "WhatsApp disconnected, but storage is still releasing",
                    )
                })?;
        }
        let mut info = session.info.write().await;
        info.status = "disconnected".into();
        info.clear_qr();
        Ok(info.clone())
    }

    pub async fn send_text(&self, id: &str, recipient: &str, text: &str) -> Result<Message> {
        if text.trim().is_empty() || text.len() > 65_536 {
            return Err(TransportError::new(
                ErrorKind::InvalidInput,
                "Message text must contain 1–65536 bytes",
            ));
        }
        let recipient = parse_recipient(recipient)?;
        let session = self.session(id).await?;
        let client = session.connected_client().await?;
        let sent = client
            .send_message(recipient, wa::Message::text(text))
            .await
            .map_err(|_| {
                TransportError::new(
                    ErrorKind::Unavailable,
                    "WhatsApp send failed or its delivery is uncertain",
                )
            })?;
        let message = Message {
            id: sent.message_id.to_string(),
            session_id: id.to_owned(),
            chat: sent.to.to_non_ad_string(),
            sender: client
                .pn()
                .or_else(|| client.lid())
                .map(|jid| jid.to_non_ad_string())
                .unwrap_or_default(),
            text: text.to_owned(),
            from_me: true,
            timestamp: timestamp(),
            status: "sent".into(),
        };
        // Return the accepted WhatsApp ID even if local persistence fails. A
        // client retry would risk a second send. The session exposes the error.
        let _result = session.save(message.clone()).await;
        session.refresh_aliases(&client, true).await;
        let aliases = session.aliases.lock().await.aliases.clone();
        Ok(aliases.project(message))
    }

    pub async fn list_messages(
        &self,
        id: &str,
        chat: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Message>> {
        let chat = chat
            .map(parse_recipient)
            .transpose()?
            .map(|jid| jid.to_non_ad_string());
        let session = self.session(id).await?;
        let aliases = session.conversation_aliases().await;
        let journal = session.journal.lock().await;
        let mut messages = aliases.messages(journal.messages.values(), chat.as_deref());
        messages.sort_by(|left, right| {
            right
                .timestamp
                .cmp(&left.timestamp)
                .then_with(|| right.id.cmp(&left.id))
        });
        messages.truncate(limit.clamp(1, 1000));
        Ok(messages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn saved_about_is_specific_to_the_account_and_survives_reopening() {
        let path = std::env::temp_dir().join(format!("rustwa-about-{}.json", std::process::id()));
        let owner = Jid::pn("12025550101");
        let other = Jid::pn("12025550102");
        let mut store = AboutStore::open(path.clone()).await;
        store.record(&owner, Some("Hello")).await.unwrap();
        let mut store = AboutStore::open(path.clone()).await;
        assert_eq!(store.last(&owner), Some(Some("Hello".into())));
        assert_eq!(store.last(&other), None);
        store.record(&owner, None).await.unwrap();
        assert_eq!(
            AboutStore::open(path.clone()).await.last(&owner),
            Some(None)
        );
        fs::remove_file(path).await.unwrap();
    }

    #[tokio::test]
    async fn contact_projection_persists_removals_and_keeps_owners_separate() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "rustwa-contact-projection-{}-{unique}.json",
            std::process::id()
        ));
        let owner = "12025550101@s.whatsapp.net";
        let other_owner = "12025550102@s.whatsapp.net";
        let contact = "12025550103@s.whatsapp.net";
        let saved = ContactObservation {
            name: Some("Test contact".into()),
            first_name: Some("Test".into()),
            saved: true,
            save_on_primary_addressbook: Some(false),
            changed_at: Some(10),
        };
        let removed = ContactObservation {
            name: None,
            first_name: None,
            saved: false,
            save_on_primary_addressbook: None,
            changed_at: Some(20),
        };
        let mut projection = ContactProjection::default();
        assert!(projection.observe(owner, contact, saved.clone()));
        assert!(!projection.observe(other_owner, contact, removed.clone()));
        assert!(projection.records[contact].saved);
        assert!(projection.observe(owner, contact, removed));
        assert!(!projection.observe(owner, contact, saved.clone()));
        let mut same_timestamp_save = saved.clone();
        same_timestamp_save.changed_at = Some(20);
        assert!(!projection.observe(owner, contact, same_timestamp_save));
        projection.persist(&path).await.unwrap();
        let mut loaded = ContactProjection::load(&path).await;
        assert!(!loaded.records[contact].saved);
        assert!(!loaded.activate(owner));
        assert!(loaded.activate(other_owner));
        assert!(loaded.records.is_empty());
        assert!(!loaded.observe(owner, contact, saved));
        fs::remove_file(path).await.unwrap();
    }

    #[tokio::test]
    async fn contact_replay_guard_is_scoped_to_one_session() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rustwa-contact-guard-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("account-a")).await.unwrap();
        fs::create_dir_all(root.join("account-b")).await.unwrap();
        let a = Session::open("account-a".into(), root.join("account-a"))
            .await
            .unwrap();
        let b = Session::open("account-b".into(), root.join("account-b"))
            .await
            .unwrap();
        let manager = TransportManager {
            root: Arc::new(root.clone()),
            sessions: Arc::new(RwLock::new(HashMap::from([
                ("account-a".into(), a),
                ("account-b".into(), b),
            ]))),
        };
        let a_guard = manager.begin_contact_sync("account-a").await.unwrap();
        assert!(manager.begin_contact_sync("account-a").await.is_err());
        let b_guard = manager.begin_contact_sync("account-b").await.unwrap();
        drop(a_guard);
        assert!(manager.begin_contact_sync("account-a").await.is_ok());
        drop(b_guard);
        drop(manager);
        fs::remove_dir_all(root).await.unwrap();
    }

    #[test]
    fn session_ids_and_recipients_are_validated() {
        for id in ["../other", ".", "a/b", "a\\b", "a b", ""] {
            assert!(validate_id(id).is_err());
        }
        assert!(validate_id("redmi-note-8").is_ok());
        assert_eq!(
            parse_recipient("+972501234567").unwrap().to_string(),
            "972501234567@s.whatsapp.net"
        );
        assert!(parse_recipient("123@newsletter").is_err());
        assert!(parse_recipient("status@broadcast").is_err());
        let message = Message {
            id: "test".into(),
            session_id: "test".into(),
            chat: "123:2@s.whatsapp.net".into(),
            sender: "456:1@s.whatsapp.net".into(),
            text: "hello".into(),
            from_me: false,
            timestamp: 1,
            status: "received".into(),
        };
        let normalized = normalize_message(message).unwrap();
        assert_eq!(normalized.chat, "123@s.whatsapp.net");
        assert_eq!(normalized.sender, "456@s.whatsapp.net");
        assert!(
            normalize_message(Message {
                chat: "status@broadcast".into(),
                ..normalized
            })
            .is_none()
        );
    }

    #[tokio::test]
    async fn message_history_survives_reopen_and_receipts_advance() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "rustwa-journal-{}-{unique}.jsonl",
            std::process::id()
        ));
        let message = Message {
            id: "message-1".into(),
            session_id: "test".into(),
            chat: "123@s.whatsapp.net".into(),
            sender: "456@s.whatsapp.net".into(),
            text: "test 👋".into(),
            from_me: true,
            timestamp: 10,
            status: "sent".into(),
        };
        let mut journal = Journal::open(&path).await.unwrap();
        journal
            .update_receipts(std::slice::from_ref(&message.id), "delivered")
            .await
            .unwrap();
        journal.write(message.clone()).await.unwrap();
        assert_eq!(
            journal
                .messages
                .get(&(message.chat.clone(), message.id.clone()))
                .unwrap()
                .status,
            "delivered"
        );
        journal
            .update_receipts(std::slice::from_ref(&message.id), "read")
            .await
            .unwrap();
        journal.write(message.clone()).await.unwrap();
        drop(journal);
        let reopened = Journal::open(&path).await.unwrap();
        assert_eq!(reopened.messages.len(), 1);
        let restored = reopened.messages.get(&(message.chat, message.id)).unwrap();
        assert_eq!(restored.status, "read");
        assert_eq!(restored.text, "test 👋");
        drop(reopened);
        fs::remove_file(path).await.unwrap();
    }

    fn alias_example(
        id: &str,
        chat: &str,
        sender: &str,
        from_me: bool,
        text: &str,
        timestamp: u64,
        status: &str,
    ) -> Message {
        Message {
            id: id.into(),
            session_id: "test".into(),
            chat: chat.into(),
            sender: sender.into(),
            text: text.into(),
            from_me,
            timestamp,
            status: status.into(),
        }
    }

    #[test]
    fn known_aliases_merge_conversations_and_deduplicate_echoes() {
        let aliases = ConversationAliases::from_pairs([
            ("9001".into(), "1001".into()),
            ("9002".into(), "1002".into()),
        ]);
        let outgoing = alias_example(
            "send",
            "1001@s.whatsapp.net",
            "1002@s.whatsapp.net",
            true,
            "sent",
            10,
            "sent",
        );
        let echo = alias_example("send", "9001@lid", "9002@lid", true, "sent", 10, "read");
        let incoming = alias_example(
            "receive", "9001@lid", "9001@lid", false, "reply", 12, "received",
        );
        let other = alias_example(
            "receive",
            "1002@s.whatsapp.net",
            "1002@s.whatsapp.net",
            false,
            "other user",
            13,
            "received",
        );
        let group = alias_example(
            "receive",
            "1001@g.us",
            "9001@lid",
            false,
            "group",
            14,
            "received",
        );
        let journal = [outgoing, echo, incoming, other, group];
        let heads = aliases.chat_heads(journal.iter());
        assert_eq!(heads.len(), 3);
        let pn = aliases.messages(journal.iter(), Some("1001@s.whatsapp.net"));
        let lid = aliases.messages(journal.iter(), Some("9001@lid"));
        assert_eq!(pn.len(), 2);
        assert_eq!(lid.len(), 2);
        assert!(
            pn.iter()
                .all(|message| message.chat == "1001@s.whatsapp.net")
        );
        assert!(
            lid.iter()
                .all(|message| message.chat == "1001@s.whatsapp.net")
        );
        assert!(
            pn.iter()
                .any(|message| message.id == "send" && message.status == "read")
        );
        assert!(
            lid.iter()
                .any(|message| message.id == "receive" && message.text == "reply")
        );
        assert_eq!(aliases.messages(journal.iter(), Some("1001@g.us")).len(), 1);
    }

    #[test]
    fn ambiguous_or_unrecognized_addresses_are_never_merged() {
        let aliases = ConversationAliases::from_pairs([
            ("9001".into(), "1001".into()),
            ("9002".into(), "1001".into()),
            ("9003".into(), "1003".into()),
            ("9003".into(), "1004".into()),
        ]);
        assert_eq!(aliases.canonical("9001@lid"), "9001@lid");
        assert_eq!(aliases.canonical("9002@lid"), "9002@lid");
        assert_eq!(aliases.canonical("9003@lid"), "9003@lid");
        assert_eq!(aliases.canonical("1001@g.us"), "1001@g.us");
        assert_eq!(aliases.canonical("1001@lid"), "1001@lid");
    }

    #[tokio::test]
    async fn raw_history_and_verified_aliases_survive_restart() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("rustwa-alias-test-{}-{unique}", std::process::id()));
        fs::create_dir_all(&directory).await.unwrap();
        let journal_path = directory.join("messages.jsonl");
        let alias_path = directory.join("conversation-aliases.json");
        let mut journal = Journal::open(&journal_path).await.unwrap();
        journal
            .write(alias_example(
                "send",
                "1001@s.whatsapp.net",
                "1002@s.whatsapp.net",
                true,
                "original",
                10,
                "sent",
            ))
            .await
            .unwrap();
        journal
            .write(alias_example(
                "receive", "9001@lid", "9001@lid", false, "reply", 12, "received",
            ))
            .await
            .unwrap();
        let aliases = ConversationAliases::from_pairs([("9001".into(), "1001".into())]);
        aliases.persist(&alias_path).await.unwrap();
        // The cache can be refreshed atomically without altering original records.
        aliases.persist(&alias_path).await.unwrap();
        drop(journal);
        let aliases = ConversationAliases::load(&alias_path).await;
        let restored = Journal::open(&journal_path).await.unwrap();
        assert_eq!(restored.messages.len(), 2);
        assert!(
            restored
                .messages
                .contains_key(&("9001@lid".into(), "receive".into()))
        );
        let messages = aliases.messages(restored.messages.values(), Some("1001@s.whatsapp.net"));
        assert_eq!(messages.len(), 2);
        assert_eq!(aliases.chat_heads(restored.messages.values()).len(), 1);
        assert!(
            messages
                .iter()
                .any(|message| message.id == "receive" && message.text == "reply")
        );
        drop(restored);
        fs::remove_file(journal_path).await.unwrap();
        fs::remove_file(alias_path).await.unwrap();
        fs::remove_dir(directory).await.unwrap();
    }
}
