//! Account and conversation operations backed by the linked-device SDK.
use crate::transport::{ErrorKind, TransportError, TransportManager};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use tokio::sync::Mutex;
use whatsapp_rust::wacore::iq::privacy::{PrivacyCategory, PrivacyValue};
use whatsapp_rust::wacore::types::labels::{ChatLabel, ChatLabelsView};
use whatsapp_rust::{AppStateError, GuardedLabels, LabelWriteOutcome};

type Result<T> = std::result::Result<T, TransportError>;

// Pending IDs are reserved in this process, even if a write timed out after
// being sent. The SDK's guarded projection handles connection retirement.
static LABEL_WRITES: LazyLock<Mutex<HashMap<String, HashSet<u64>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LabelCreate {
    pub name: String,
    pub color: Option<i32>,
    #[serde(default)]
    pub custom_list: bool,
    pub label_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LabelUpdate {
    pub name: Option<String>,
    pub color: Option<i32>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LabelSyncStatus {
    Synced,
    SyncPending,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct LabelMutation {
    pub label_id: String,
    pub sync_status: LabelSyncStatus,
}

impl LabelMutation {
    fn from_outcome(label_id: String, outcome: LabelWriteOutcome) -> Self {
        let sync_status = match outcome {
            LabelWriteOutcome::Synced => LabelSyncStatus::Synced,
            _ => LabelSyncStatus::SyncPending,
        };
        Self {
            label_id,
            sync_status,
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct OperationResult {
    pub applied: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct PrivacySettingView {
    pub category: String,
    pub value: String,
    /// Values this SDK can set safely for this specific privacy category.
    pub allowed_values: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct PrivacyView {
    pub settings: Vec<PrivacySettingView>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyCategoryInput {
    Last,
    Online,
    Profile,
    Status,
    #[serde(rename = "groupadd")]
    GroupAdd,
    #[serde(rename = "readreceipts")]
    ReadReceipts,
    #[serde(rename = "calladd")]
    CallAdd,
    Messages,
    #[serde(rename = "defense")]
    DefenseMode,
}

impl From<PrivacyCategoryInput> for PrivacyCategory {
    fn from(value: PrivacyCategoryInput) -> Self {
        match value {
            PrivacyCategoryInput::Last => Self::Last,
            PrivacyCategoryInput::Online => Self::Online,
            PrivacyCategoryInput::Profile => Self::Profile,
            PrivacyCategoryInput::Status => Self::Status,
            PrivacyCategoryInput::GroupAdd => Self::GroupAdd,
            PrivacyCategoryInput::ReadReceipts => Self::ReadReceipts,
            PrivacyCategoryInput::CallAdd => Self::CallAdd,
            PrivacyCategoryInput::Messages => Self::Messages,
            PrivacyCategoryInput::DefenseMode => Self::DefenseMode,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyValueInput {
    All,
    Contacts,
    None,
    MatchLastSeen,
    Known,
    Off,
    OnStandard,
}

impl From<PrivacyValueInput> for PrivacyValue {
    fn from(value: PrivacyValueInput) -> Self {
        match value {
            PrivacyValueInput::All => Self::All,
            PrivacyValueInput::Contacts => Self::Contacts,
            PrivacyValueInput::None => Self::None,
            PrivacyValueInput::MatchLastSeen => Self::MatchLastSeen,
            PrivacyValueInput::Known => Self::Known,
            PrivacyValueInput::Off => Self::Off,
            PrivacyValueInput::OnStandard => Self::OnStandard,
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrivacyInput {
    pub category: PrivacyCategoryInput,
    pub value: PrivacyValueInput,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DisappearingInput {
    pub duration: u32,
}

pub(crate) fn validate_disappearing_duration(duration: u32) -> Result<()> {
    if !matches!(duration, 0 | 86400 | 604800 | 7776000) {
        return Err(invalid("Choose Off, 24 hours, 7 days or 90 days"));
    }
    Ok(())
}

pub async fn set_default_disappearing(
    manager: &TransportManager,
    id: &str,
    input: DisappearingInput,
) -> Result<OperationResult> {
    validate_disappearing_duration(input.duration)?;
    let client = manager.client_for(id).await?;
    client
        .set_default_disappearing_mode(input.duration)
        .await
        .map_err(|_| {
            TransportError::new(
                ErrorKind::Unavailable,
                "WhatsApp did not confirm the default disappearing-message timer",
            )
        })?;
    Ok(OperationResult { applied: true })
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChatAction {
    Archive,
    Unarchive,
    Pin,
    Unpin,
    Mute,
    Unmute,
    Read,
    Unread,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatActionInput {
    pub action: ChatAction,
    /// Optional future Unix timestamp in milliseconds for a timed mute.
    pub mute_until_ms: Option<i64>,
}

fn invalid(message: &'static str) -> TransportError {
    TransportError::new(ErrorKind::InvalidInput, message)
}

fn app_state_error(error: AppStateError) -> TransportError {
    match error {
        AppStateError::InvalidRequest(_) => invalid("WhatsApp rejected the action parameters"),
        AppStateError::NotConnected | AppStateError::StaleConnection => TransportError::new(
            ErrorKind::Unavailable,
            "WhatsApp connection retired; refresh the account state before retrying",
        ),
        _ => TransportError::new(
            ErrorKind::Unavailable,
            "WhatsApp did not confirm the action; refresh the account state before retrying",
        ),
    }
}

fn label_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err(invalid(
            "Label name must contain 1–100 printable characters",
        ));
    }
    Ok(name.to_owned())
}

fn validate_color(color: i32, custom_list: bool) -> Result<()> {
    let allowed = if custom_list {
        (0..=21).contains(&color) && !matches!(color, 0 | 10)
    } else {
        (0..=19).contains(&color)
    };
    if !allowed {
        return Err(invalid("Unsupported label palette index"));
    }
    Ok(())
}

fn decimal_label_id(id: &str) -> Result<u64> {
    let parsed = id
        .parse::<u64>()
        .map_err(|_| invalid("Label ID must be a positive decimal integer"))?;
    if parsed == 0 || parsed.to_string() != id {
        return Err(invalid("Label ID must be a positive decimal integer"));
    }
    Ok(parsed)
}

async fn synced_view(guard: &GuardedLabels<'_>) -> Result<ChatLabelsView> {
    let mut view = guard.view_all().await.map_err(app_state_error)?;
    if !view.is_synced() {
        guard
            .rebuild_if_uninitialized()
            .await
            .map_err(app_state_error)?;
        view = guard.view_all().await.map_err(app_state_error)?;
    }
    if !view.is_synced() {
        return Err(TransportError::new(
            ErrorKind::Unavailable,
            "WhatsApp label synchronization is incomplete; wait and refresh before editing",
        ));
    }
    Ok(view)
}

fn mutable_label<'a>(view: &'a ChatLabelsView, id: &str) -> Result<&'a ChatLabel> {
    let label = view
        .label(id)
        .ok_or_else(|| TransportError::new(ErrorKind::NotFound, "WhatsApp label was not found"))?;
    if !label.is_custom() || label.is_immutable.unwrap_or(false) {
        return Err(invalid(
            "Only editable custom labels or lists can be modified",
        ));
    }
    Ok(label)
}

/// A predefined Business label's definition is fixed, but its explicit chat
/// associations are mutable. Automatic filters and the special Favorites and
/// Meta AI lists need their own semantics and must not be treated as labels.
pub(crate) fn label_can_assign(label: &ChatLabel) -> bool {
    label.id != "__meta_ai_list__"
        && ((label.is_custom() && !label.is_immutable.unwrap_or(false))
            || label.list_type == Some(4)
            || (matches!(label.list_type, None | Some(0)) && label.predefined_id.is_some()))
}

pub async fn create_label(
    manager: &TransportManager,
    id: &str,
    input: LabelCreate,
) -> Result<LabelMutation> {
    let name = label_name(&input.name)?;
    let color = input.color.unwrap_or(1);
    validate_color(color, input.custom_list)?;
    let explicit_id = input
        .label_id
        .as_deref()
        .map(decimal_label_id)
        .transpose()?;
    let client = manager.client_for(id).await?;
    let mut writes = LABEL_WRITES.lock().await;
    let labels = client.labels();
    let guard = labels.guard().map_err(app_state_error)?;
    let view = synced_view(&guard).await?;
    let reserved = writes.entry(id.to_owned()).or_default();
    let used = view
        .labels
        .iter()
        .filter_map(|label| decimal_label_id(&label.id).ok())
        .collect::<HashSet<_>>();
    reserved.retain(|candidate| !used.contains(candidate));
    let next = match explicit_id {
        Some(candidate) => candidate,
        None => used
            .iter()
            .chain(reserved.iter())
            .copied()
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| {
                TransportError::new(ErrorKind::Conflict, "No new numeric label ID is available")
            })?,
    };
    if used.contains(&next) || !reserved.insert(next) {
        return Err(TransportError::new(
            ErrorKind::Conflict,
            "Label ID is already used or its synchronization is pending",
        ));
    }
    let label_id = next.to_string();
    let mut label = if input.custom_list {
        ChatLabel::custom(label_id.clone(), name)
    } else {
        ChatLabel::new(label_id.clone(), name)
    };
    label.color = Some(color);
    let outcome = guard.write_label(&label).await.map_err(app_state_error)?;
    if outcome == LabelWriteOutcome::Synced {
        reserved.remove(&next);
    }
    Ok(LabelMutation::from_outcome(label_id, outcome))
}

pub async fn update_label(
    manager: &TransportManager,
    id: &str,
    label_id: &str,
    input: LabelUpdate,
) -> Result<LabelMutation> {
    if input.name.is_none() && input.color.is_none() {
        return Err(invalid("Provide a name or color to update"));
    }
    let name = input.name.as_deref().map(label_name).transpose()?;
    let client = manager.client_for(id).await?;
    let _writes = LABEL_WRITES.lock().await;
    let labels = client.labels();
    let guard = labels.guard().map_err(app_state_error)?;
    let view = synced_view(&guard).await?;
    let mut label = mutable_label(&view, label_id)?.clone();
    if let Some(name) = name {
        label.name = name;
    }
    if let Some(color) = input.color {
        validate_color(color, label.list_type == Some(5))?;
        label.color = Some(color);
    }
    let outcome = guard.write_label(&label).await.map_err(app_state_error)?;
    Ok(LabelMutation::from_outcome(label_id.to_owned(), outcome))
}

pub async fn delete_label(
    manager: &TransportManager,
    id: &str,
    label_id: &str,
) -> Result<LabelMutation> {
    let client = manager.client_for(id).await?;
    let _writes = LABEL_WRITES.lock().await;
    let labels = client.labels();
    let guard = labels.guard().map_err(app_state_error)?;
    let view = synced_view(&guard).await?;
    mutable_label(&view, label_id)?;
    let outcome = guard
        .delete_label(label_id)
        .await
        .map_err(app_state_error)?;
    Ok(LabelMutation::from_outcome(label_id.to_owned(), outcome))
}

pub async fn assign_label(
    manager: &TransportManager,
    id: &str,
    label_id: &str,
    chat: &str,
    assigned: bool,
) -> Result<LabelMutation> {
    let canonical = manager.canonical_chat(id, chat).await?.to_non_ad_string();
    let client = manager.client_for(id).await?;
    let _writes = LABEL_WRITES.lock().await;
    let labels = client.labels();
    let guard = labels.guard().map_err(app_state_error)?;
    let view = synced_view(&guard).await?;
    let label = view
        .label(label_id)
        .ok_or_else(|| TransportError::new(ErrorKind::NotFound, "WhatsApp label was not found"))?;
    if !label_can_assign(label) {
        return Err(invalid(
            "This label or automatic list does not support manual chat assignment",
        ));
    }
    // WhatsApp app-state label associations are indexed by the precise raw
    // JID. Match canonical identities for the UI but mutate the original
    // membership keys so a PN/LID pair cannot create duplicate labels.
    let existing: Vec<_> = view
        .memberships
        .iter()
        .filter(|membership| membership.label_id == label_id)
        .map(|membership| membership.chat_jid.clone())
        .collect();
    let raw = existing.iter().map(ToString::to_string).collect::<Vec<_>>();
    let resolved = manager.canonical_chat_values(id, &raw).await?;
    let matching: Vec<_> = existing
        .into_iter()
        .zip(resolved)
        .filter_map(|(jid, resolved)| (resolved == canonical).then_some(jid))
        .collect();
    if assigned {
        if !matching.is_empty() {
            return Ok(LabelMutation {
                label_id: label_id.to_owned(),
                sync_status: LabelSyncStatus::Synced,
            });
        }
        let jid = manager.raw_chat_jid(id, chat).await?;
        let outcome = guard
            .add_chat_label(label_id, &jid)
            .await
            .map_err(app_state_error)?;
        return Ok(LabelMutation::from_outcome(label_id.to_owned(), outcome));
    }
    let mut sync_status = LabelSyncStatus::Synced;
    for jid in matching {
        let outcome = guard
            .remove_chat_label(label_id, &jid)
            .await
            .map_err(app_state_error)?;
        if outcome != LabelWriteOutcome::Synced {
            sync_status = LabelSyncStatus::SyncPending;
        }
    }
    Ok(LabelMutation {
        label_id: label_id.to_owned(),
        sync_status,
    })
}

pub async fn get_privacy(manager: &TransportManager, id: &str) -> Result<PrivacyView> {
    let client = manager.client_for(id).await?;
    let response = client.fetch_privacy_settings().await.map_err(|_| {
        TransportError::new(
            ErrorKind::Unavailable,
            "WhatsApp privacy settings are unavailable",
        )
    })?;
    let settings = response
        .settings
        .into_iter()
        .map(|setting| PrivacySettingView {
            category: setting.category.as_str().to_owned(),
            value: setting.value.as_str().to_owned(),
            allowed_values: allowed_privacy_values(&setting.category),
        })
        .collect();
    Ok(PrivacyView { settings })
}

fn allowed_privacy_values(category: &PrivacyCategory) -> Vec<String> {
    if matches!(category, PrivacyCategory::Other(_)) {
        return Vec::new();
    }
    // A ContactBlacklist update requires the current disallowed-list hash and
    // addresses. The SDK's privacy fetch discards that data, so expose only
    // the plain categories that can be updated without overwriting exclusions.
    [
        PrivacyValue::All,
        PrivacyValue::Contacts,
        PrivacyValue::None,
        PrivacyValue::MatchLastSeen,
        PrivacyValue::Known,
        PrivacyValue::Off,
        PrivacyValue::OnStandard,
    ]
    .iter()
    .filter(|value| category.is_valid_value(value))
    .map(|value| value.as_str().to_owned())
    .collect()
}

pub async fn set_privacy(
    manager: &TransportManager,
    id: &str,
    input: PrivacyInput,
) -> Result<OperationResult> {
    let category: PrivacyCategory = input.category.into();
    let value: PrivacyValue = input.value.into();
    if !category.is_valid_value(&value) {
        return Err(invalid(
            "Privacy value is unsupported for the selected category",
        ));
    }
    let client = manager.client_for(id).await?;
    client
        .set_privacy_setting(category, value)
        .await
        .map_err(|_| {
            TransportError::new(
                ErrorKind::Unavailable,
                "WhatsApp did not confirm the privacy update",
            )
        })?;
    Ok(OperationResult { applied: true })
}

pub async fn chat_action(
    manager: &TransportManager,
    id: &str,
    chat: &str,
    input: ChatActionInput,
) -> Result<OperationResult> {
    let jid = manager.raw_chat_jid(id, chat).await?;
    if input.mute_until_ms.is_some() && !matches!(input.action, ChatAction::Mute) {
        return Err(invalid("mute_until_ms applies only to mute"));
    }
    let client = manager.client_for(id).await?;
    let actions = client.chat_actions();
    match input.action {
        ChatAction::Archive => actions.archive_chat(&jid, None).await,
        ChatAction::Unarchive => actions.unarchive_chat(&jid, None).await,
        ChatAction::Pin => actions.pin_chat(&jid).await,
        ChatAction::Unpin => actions.unpin_chat(&jid).await,
        ChatAction::Mute => match input.mute_until_ms {
            Some(until) => actions.mute_chat_until(&jid, until).await,
            None => actions.mute_chat(&jid).await,
        },
        ChatAction::Unmute => actions.unmute_chat(&jid).await,
        ChatAction::Read => actions.mark_chat_as_read(&jid, true, None).await,
        ChatAction::Unread => actions.mark_chat_as_read(&jid, false, None).await,
    }
    .map_err(app_state_error)?;
    Ok(OperationResult { applied: true })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::parse_recipient as chat_jid;

    #[test]
    fn labels_use_bounded_names_and_valid_palette_indices() {
        assert!(label_name("  Customer  ").is_ok());
        assert!(label_name(" ").is_err());
        assert!(decimal_label_id("01").is_err());
        assert_eq!(decimal_label_id("7").unwrap(), 7);
        assert!(validate_color(19, false).is_ok());
        assert!(validate_color(20, false).is_err());
        assert!(validate_color(10, true).is_err());
        assert!(validate_color(21, true).is_ok());
    }

    #[test]
    fn privacy_and_chat_inputs_have_explicit_wire_values() {
        let input =
            serde_json::from_str::<PrivacyInput>(r#"{"category":"readreceipts","value":"none"}"#)
                .unwrap();
        let category: PrivacyCategory = input.category.into();
        let value: PrivacyValue = input.value.into();
        assert!(category.is_valid_value(&value));
        assert!(!category.is_valid_value(&PrivacyValue::Contacts));
        assert!(chat_jid("+15551234567").is_ok());
        assert!(chat_jid("status@broadcast").is_err());
        assert!(
            serde_json::from_str::<PrivacyInput>(
                r#"{"category":"profile","value":"contact_blacklist"}"#
            )
            .is_err()
        );
    }

    #[test]
    fn editable_privacy_values_are_category_specific_and_timers_bounded() {
        assert_eq!(
            allowed_privacy_values(&PrivacyCategory::ReadReceipts),
            vec!["all", "none"]
        );
        assert_eq!(
            allowed_privacy_values(&PrivacyCategory::Online),
            vec!["all", "match_last_seen"]
        );
        assert_eq!(
            allowed_privacy_values(&PrivacyCategory::Profile),
            vec!["all", "contacts", "none"]
        );
        assert!(
            allowed_privacy_values(&PrivacyCategory::Other("future_setting".to_owned())).is_empty()
        );
        for duration in [0, 86400, 604800, 7776000] {
            assert!(validate_disappearing_duration(duration).is_ok());
        }
        assert!(validate_disappearing_duration(1).is_err());
    }

    #[test]
    fn predefined_business_labels_allow_assignment_but_automatic_lists_do_not() {
        let mut label = ChatLabel::new("7", "New Customer");
        assert!(label_can_assign(&label));
        label.is_immutable = Some(true);
        assert!(!label_can_assign(&label));
        label.predefined_id = Some(1);
        label.list_type = Some(4);
        assert!(label_can_assign(&label));
        let view = ChatLabelsView::new(
            whatsapp_rust::wacore::types::labels::ChatLabelsSyncState::Synced { version: 1 },
            vec![label.clone()],
            vec![],
        );
        assert!(mutable_label(&view, "7").is_err());
        label.list_type = Some(3);
        assert!(!label_can_assign(&label));
        label.list_type = Some(2);
        assert!(!label_can_assign(&label));
        label.list_type = None;
        assert!(label_can_assign(&label));
        label.id = "__meta_ai_list__".to_owned();
        assert!(!label_can_assign(&label));
    }
}
