use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt,
    fs::{self, OpenOptions},
    io::{self, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::Mutex;

const SETTINGS_FILE: &str = ".rustwa-settings.json";
static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub instance_name: String,
    pub public_url: Option<String>,
    /// Preferred native loopback listener, applied when no deployment override is set.
    pub preferred_bind_address: Option<String>,
    /// Country for new phone numbers. None uses automatic region detection.
    pub default_country: Option<String>,
    /// Friendly account names keyed by immutable session IDs.
    pub session_names: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            instance_name: "RustWA".into(),
            public_url: None,
            preferred_bind_address: None,
            default_country: None,
            session_names: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct UpdateSettings {
    pub instance_name: String,
    /// Optional browser-facing URL. This only advertises a deployment address.
    pub public_url: Option<String>,
    pub preferred_bind_address: Option<String>,
    /// Two-letter phone region. Omit to keep the current setting or send null for automatic detection.
    #[serde(
        default,
        deserialize_with = "deserialize_default_country",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<String>")]
    pub default_country: Option<Option<String>>,
}

fn deserialize_default_country<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsErrorKind {
    InvalidInput,
    Internal,
}

#[derive(Debug)]
pub struct SettingsError {
    pub kind: SettingsErrorKind,
    message: &'static str,
}

impl SettingsError {
    fn invalid(message: &'static str) -> Self {
        Self {
            kind: SettingsErrorKind::InvalidInput,
            message,
        }
    }

    fn internal(message: &'static str) -> Self {
        Self {
            kind: SettingsErrorKind::Internal,
            message,
        }
    }
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for SettingsError {}

type Result<T> = std::result::Result<T, SettingsError>;

#[derive(Clone)]
pub struct SettingsStore {
    inner: Arc<StoreInner>,
}

struct StoreInner {
    path: PathBuf,
    current: Mutex<Settings>,
}

impl SettingsStore {
    pub async fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        let (path, settings) = tokio::task::spawn_blocking(move || {
            fs::create_dir_all(&root)
                .map_err(|_| SettingsError::internal("Settings storage is unavailable"))?;
            let path = root.join(SETTINGS_FILE);
            let mut settings: Settings = match fs::read(&path) {
                Ok(bytes) => serde_json::from_slice(&bytes)
                    .map_err(|_| SettingsError::internal("Settings file contains invalid JSON"))?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => Settings::default(),
                Err(_) => return Err(SettingsError::internal("Settings storage is unavailable")),
            };
            normalize_settings(&mut settings)
                .map_err(|_| SettingsError::internal("Settings file contains invalid values"))?;
            Ok::<_, SettingsError>((path, settings))
        })
        .await
        .map_err(|_| SettingsError::internal("Settings storage task failed"))??;
        Ok(Self {
            inner: Arc::new(StoreInner {
                path,
                current: Mutex::new(settings),
            }),
        })
    }

    pub async fn snapshot(&self) -> Settings {
        self.inner.current.lock().await.clone()
    }

    pub async fn update(&self, input: UpdateSettings) -> Result<Settings> {
        let instance_name = normalize_name(&input.instance_name)?;
        let public_url = normalize_public_url(input.public_url.as_deref())?;
        let preferred_bind_address =
            normalize_bind_address(input.preferred_bind_address.as_deref())?;
        let default_country = input
            .default_country
            .map(|country| normalize_country(country.as_deref()))
            .transpose()?;
        self.modify(move |settings| {
            settings.instance_name = instance_name;
            settings.public_url = public_url;
            settings.preferred_bind_address = preferred_bind_address;
            if let Some(country) = default_country {
                settings.default_country = country;
            }
        })
        .await
    }

    pub async fn rename_session(&self, id: &str, name: &str) -> Result<Settings> {
        validate_session_id(id)?;
        let id = id.to_owned();
        let name = normalize_name(name)?;
        self.modify(move |settings| {
            if name == id {
                settings.session_names.remove(&id);
            } else {
                settings.session_names.insert(id, name);
            }
        })
        .await
    }

    async fn modify(
        &self,
        mutate: impl FnOnce(&mut Settings) + Send + 'static,
    ) -> Result<Settings> {
        let inner = self.inner.clone();
        // The write and in-memory commit happen together, even if an HTTP
        // client cancels its request while the blocking disk operation runs.
        tokio::task::spawn_blocking(move || {
            let mut current = inner.current.blocking_lock();
            let mut next = current.clone();
            mutate(&mut next);
            if next != *current {
                write_atomic(&inner.path, &next)?;
                *current = next;
            }
            Ok(current.clone())
        })
        .await
        .map_err(|_| SettingsError::internal("Settings storage task failed"))?
    }
}

fn normalize_settings(settings: &mut Settings) -> Result<()> {
    settings.instance_name = normalize_name(&settings.instance_name)?;
    settings.public_url = normalize_public_url(settings.public_url.as_deref())?;
    settings.preferred_bind_address =
        normalize_bind_address(settings.preferred_bind_address.as_deref())?;
    settings.default_country = normalize_country(settings.default_country.as_deref())?;
    for (id, name) in &mut settings.session_names {
        validate_session_id(id)?;
        *name = normalize_name(name)?;
    }
    Ok(())
}

fn normalize_country(input: Option<&str>) -> Result<Option<String>> {
    // Match the phone picker's libphonenumber regions, including AC, TA and XK.
    const PHONE_REGIONS: &str = "
        AC AD AE AF AG AI AL AM AO AR AS AT AU AW AX AZ BA BB BD BE BF BG BH BI BJ BL BM BN BO BQ BR BS BT BW BY BZ
        CA CC CD CF CG CH CI CK CL CM CN CO CR CU CV CW CX CY CZ DE DJ DK DM DO DZ EC EE EG EH ER ES ET
        FI FJ FK FM FO FR GA GB GD GE GF GG GH GI GL GM GN GP GQ GR GT GU GW GY HK HN HR HT HU
        ID IE IL IM IN IO IQ IR IS IT JE JM JO JP KE KG KH KI KM KN KP KR KW KY KZ LA LB LC LI LK LR LS LT LU LV LY
        MA MC MD ME MF MG MH MK ML MM MN MO MP MQ MR MS MT MU MV MW MX MY MZ NA NC NE NF NG NI NL NO NP NR NU NZ
        OM PA PE PF PG PH PK PL PM PR PS PT PW PY QA RE RO RS RU RW SA SB SC SD SE SG SH SI SJ SK SL SM SN SO SR SS ST SV SX SY SZ
        TA TC TD TG TH TJ TK TL TM TN TO TR TT TV TW TZ UA UG US UY UZ VA VC VE VG VI VN VU WF WS XK YE YT ZA ZM ZW";
    let Some(value) = input.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let code = value.to_ascii_uppercase();
    if !PHONE_REGIONS
        .split_ascii_whitespace()
        .any(|region| region == code)
    {
        return Err(SettingsError::invalid(
            "Use a supported two-letter phone region code",
        ));
    }
    Ok(Some(code))
}

fn normalize_name(input: &str) -> Result<String> {
    let name = input.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(SettingsError::invalid(
            "Use a name of 1 to 80 characters without control characters",
        ));
    }
    Ok(name.to_owned())
}

fn normalize_bind_address(input: Option<&str>) -> Result<Option<String>> {
    let Some(address) = input.map(str::trim).filter(|address| !address.is_empty()) else {
        return Ok(None);
    };
    let address: SocketAddr = address.parse().map_err(|_| {
        SettingsError::invalid("Provide a loopback IP and port, such as 127.0.0.1:18093")
    })?;
    if !address.ip().is_loopback() || address.port() == 0 {
        return Err(SettingsError::invalid(
            "Native listener must use a loopback IP and a nonzero port",
        ));
    }
    Ok(Some(address.to_string()))
}

fn validate_session_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || !id.as_bytes()[0].is_ascii_alphanumeric()
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err(SettingsError::invalid("Invalid session ID"));
    }
    Ok(())
}

fn normalize_public_url(input: Option<&str>) -> Result<Option<String>> {
    let Some(url) = input.map(str::trim).filter(|url| !url.is_empty()) else {
        return Ok(None);
    };
    let error = || {
        SettingsError::invalid(
            "Provide an HTTP or HTTPS base URL with a valid host and no credentials, query or fragment",
        )
    };
    if url.len() > 512
        || url.contains(['\\', '?', '#'])
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(error());
    }
    let uri: axum::http::Uri = url.parse().map_err(|_| error())?;
    let authority = uri.authority().ok_or_else(error)?;
    if !matches!(uri.scheme_str(), Some("http" | "https"))
        || authority.as_str().contains('@')
        || uri.query().is_some()
        || !valid_url_host(authority.host())
        || !valid_url_port(authority)
    {
        return Err(error());
    }
    Ok(Some(url.to_owned()))
}

fn valid_url_port(authority: &axum::http::uri::Authority) -> bool {
    match authority.as_str().strip_prefix(authority.host()) {
        Some("") => true,
        Some(suffix) => suffix.strip_prefix(':').is_some_and(|port| {
            !port.is_empty()
                && port.bytes().all(|byte| byte.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|number| number != 0)
        }),
        None => false,
    }
}

fn valid_url_host(host: &str) -> bool {
    if let Some(ip) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return ip.parse::<Ipv6Addr>().is_ok();
    }
    if host.parse::<Ipv4Addr>().is_ok() {
        return true;
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label.as_bytes()[0].is_ascii_alphanumeric()
                && label.as_bytes()[label.len() - 1].is_ascii_alphanumeric()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

pub(super) fn write_atomic(path: &Path, settings: &impl Serialize) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| SettingsError::internal("Settings storage is unavailable"))?;
    let temporary = parent.join(format!(
        ".rustwa-settings-{}-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
        NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let bytes = serde_json::to_vec_pretty(settings)
        .map_err(|_| SettingsError::internal("Settings serialization failed"))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .map_err(|_| SettingsError::internal("Settings storage is unavailable"))?;
    let write_result = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    if write_result.is_err() || fs::rename(&temporary, path).is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(SettingsError::internal("Settings could not be saved"));
    }
    // Rename commits the new state. Flush the containing directory where
    // available; memory still reflects the committed file if this is unsupported.
    #[cfg(unix)]
    let _ = fs::File::open(parent).and_then(|directory| directory.sync_all());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_directory() -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "rustwa-settings-test-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).unwrap();
        directory
    }

    #[tokio::test]
    async fn persists_settings_and_renames_across_open() {
        let directory = fresh_directory();
        let store = SettingsStore::open(&directory).await.unwrap();
        assert_eq!(store.snapshot().await, Settings::default());
        store
            .update(UpdateSettings {
                instance_name: " My RustWA ".into(),
                public_url: Some("https://example.com/rustwa/".into()),
                preferred_bind_address: Some("127.0.0.1:18094".into()),
                default_country: Some(Some(" il ".into())),
            })
            .await
            .unwrap();
        store.rename_session("business", " Office ").await.unwrap();
        let reopened = SettingsStore::open(&directory).await.unwrap();
        let settings = reopened.snapshot().await;
        assert_eq!(settings.instance_name, "My RustWA");
        assert_eq!(settings.default_country.as_deref(), Some("IL"));
        assert_eq!(
            settings.preferred_bind_address.as_deref(),
            Some("127.0.0.1:18094")
        );
        assert_eq!(
            settings.public_url.as_deref(),
            Some("https://example.com/rustwa/")
        );
        assert_eq!(
            settings.session_names.get("business").map(String::as_str),
            Some("Office")
        );
        reopened
            .rename_session("business", "business")
            .await
            .unwrap();
        assert!(
            SettingsStore::open(&directory)
                .await
                .unwrap()
                .snapshot()
                .await
                .session_names
                .is_empty()
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn default_country_preserves_legacy_updates_and_supports_reset() {
        let directory = fresh_directory();
        fs::write(
            directory.join(SETTINGS_FILE),
            r#"{"instance_name":"Legacy"}"#,
        )
        .unwrap();
        let store = SettingsStore::open(&directory).await.unwrap();
        assert_eq!(store.snapshot().await.default_country, None);
        let update = |json| serde_json::from_value::<UpdateSettings>(json).unwrap();
        store
            .update(update(
                serde_json::json!({"instance_name":"Legacy","default_country":"IL"}),
            ))
            .await
            .unwrap();
        store
            .update(update(serde_json::json!({"instance_name":"Renamed"})))
            .await
            .unwrap();
        let invalid = update(serde_json::json!({"instance_name":"Invalid","default_country":"ZZ"}));
        assert_eq!(
            store.update(invalid).await.unwrap_err().kind,
            SettingsErrorKind::InvalidInput
        );
        let current = store.snapshot().await;
        assert_eq!(current.instance_name, "Renamed");
        assert_eq!(current.default_country.as_deref(), Some("IL"));
        store
            .update(update(
                serde_json::json!({"instance_name":"Renamed","default_country":null}),
            ))
            .await
            .unwrap();
        let reopened = SettingsStore::open(&directory).await.unwrap();
        assert_eq!(reopened.snapshot().await.default_country, None);
        fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn rejected_write_retains_state() {
        let directory = fresh_directory();
        let store = SettingsStore::open(&directory).await.unwrap();
        let old = store.snapshot().await;
        fs::create_dir(directory.join(SETTINGS_FILE)).unwrap();
        let error = store
            .rename_session("business", "Changed")
            .await
            .unwrap_err();
        assert_eq!(error.kind, SettingsErrorKind::Internal);
        assert_eq!(store.snapshot().await, old);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn validates_url_and_names() {
        assert_eq!(
            normalize_bind_address(Some("[::1]:18094"))
                .unwrap()
                .as_deref(),
            Some("[::1]:18094")
        );
        assert!(normalize_bind_address(Some("0.0.0.0:18093")).is_err());
        assert!(normalize_bind_address(Some("127.0.0.1:0")).is_err());
        for url in [
            "https://example.com/rustwa/",
            "http://127.0.0.1:18093",
            "http://[::1]:18093/",
            "http://localhost:18093",
        ] {
            assert_eq!(
                normalize_public_url(Some(url)).unwrap().as_deref(),
                Some(url)
            );
        }
        for url in [
            "javascript:alert(1)",
            "//example.com",
            "https://user@example.com",
            "https://example.com/?x=1",
            "https://example.com/#fragment",
            "https://-invalid.example",
            "http://localhost:0",
            "http://localhost:65536",
            "http://localhost:invalid",
            "https://example.com\\bad",
        ] {
            assert!(normalize_public_url(Some(url)).is_err(), "accepted {url}");
        }
        assert!(normalize_name("  ").is_err());
        assert!(normalize_name("bad\nname").is_err());
        assert!(validate_session_id("../session").is_err());
    }
}
