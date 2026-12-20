use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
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
    fn new(kind: ErrorKind, message: &'static str) -> Self {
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

fn validate_id(id: &str) -> Result<()> {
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

fn parse_recipient(input: &str) -> Result<Jid> {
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

struct Session {
    directory: PathBuf,
    info: RwLock<SessionInfo>,
    journal: Mutex<Journal>,
    running: Mutex<Option<Running>>,
    management: Mutex<()>,
}

impl Session {
    async fn open(id: String, directory: PathBuf) -> Result<Arc<Self>> {
        let journal = Journal::open(&directory.join("messages.jsonl")).await?;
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
            running: Mutex::new(None),
            management: Mutex::new(()),
        }))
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
        if result.is_err() {
            self.storage_failure().await;
        }
        result
    }

    async fn start(self: &Arc<Self>) -> Result<()> {
        self.start_with_phone(None).await
    }

    async fn start_with_phone(self: &Arc<Self>, phone: Option<&str>) -> Result<()> {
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
                ],
                move |event, _client| {
                    let session = other_session.clone();
                    async move {
                        let Some(session) = session.upgrade() else {
                            return;
                        };
                        match &*event {
                            Event::Disconnected(_) => {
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
                                let own_jid = _client
                                    .pn()
                                    .or_else(|| _client.lid())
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

impl TransportManager {
    pub async fn list_chat_heads(&self, id: &str) -> Result<Vec<Message>> {
        let session = self.session(id).await?;
        let journal = session.journal.lock().await;
        let mut latest = HashMap::<&str, &Message>::new();
        for message in journal.messages.values() {
            latest
                .entry(message.chat.as_str())
                .and_modify(|head| {
                    if (message.timestamp, &message.id) > (head.timestamp, &head.id) {
                        *head = message;
                    }
                })
                .or_insert(message);
        }
        let mut messages: Vec<Message> =
            latest.values().map(|message| (**message).clone()).collect();
        messages.sort_by(|left, right| {
            right
                .timestamp
                .cmp(&left.timestamp)
                .then_with(|| right.id.cmp(&left.id))
        });
        Ok(messages)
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
        Ok(message)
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
        let journal = session.journal.lock().await;
        let mut messages: Vec<_> = journal
            .messages
            .values()
            .filter(|message| chat.as_ref().is_none_or(|chat| *chat == message.chat))
            .cloned()
            .collect();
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
}
