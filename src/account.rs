//! Account-level WhatsApp operations using the linked-device SDK.

use std::collections::{BTreeMap, HashSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use whatsapp_rust::prelude::Client;
use whatsapp_rust::wacore::iq::business::BusinessProfileUpdateSpec;
use whatsapp_rust::wacore::iq::contacts::ProfilePictureError;
use whatsapp_rust::wacore::iq::mex_operations::biz_get_categories;
use whatsapp_rust::wacore::iq::usync::{
    UsyncContext, UsyncMode, UsyncOutcome, UsyncProtocol, UsyncProtocolKind, UsyncProtocolResult,
    UsyncQuery, UsyncQuerySpec, UsyncResponse, UsyncUser,
};
use whatsapp_rust::{
    BlockingError, BusinessError, BusinessHourMode, BusinessHoursConfig, BusinessHoursUpdate,
    BusinessProfileUpdate, CatalogOptions, ChatLabelsSyncState, CollectionOptions, ContactError,
    DayOfWeek, IqError, Jid, Product, ProfileError, ProfilePictureLookup, ProfilePictureRequest,
    ProfilePictureTarget, ProfilePictureType, PushNameOutcome, TextStatusExpiry, WAPatchName,
};

pub use crate::catalog::{
    CatalogAuthorization, CatalogDeleteResult, CatalogProductInput, create_catalog_product,
    delete_catalog_product, update_catalog_product, verify_catalog_authorization,
};
use crate::transport::{
    ContactObservation, ErrorKind, TransportError, TransportManager, parse_recipient,
};

type Result<T> = std::result::Result<T, TransportError>;

const MAX_PROFILE_JPEG_BYTES: usize = 5 * 1024 * 1024;
const MAX_CATALOG_LIMIT: u32 = 50;
const COLLECTION_ITEM_LIMIT: u32 = 20;

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct OperationResult {
    pub status: String,
}

fn success() -> OperationResult {
    OperationResult {
        status: "ok".into(),
    }
}

fn unavailable(message: &'static str) -> TransportError {
    TransportError::new(ErrorKind::Unavailable, message)
}

fn invalid(message: &'static str) -> TransportError {
    TransportError::new(ErrorKind::InvalidInput, message)
}

fn own_jid(client: &Client) -> Result<Jid> {
    client
        .pn()
        .or_else(|| client.lid())
        .ok_or_else(|| unavailable("WhatsApp account identity is unavailable"))
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct AccountProfile {
    pub jid: String,
    /// WhatsApp push name, independent of the business profile and local label.
    pub name: String,
    /// Business name returned by WhatsApp, when available for this account.
    pub business_name: Option<String>,
    pub about: Option<String>,
    pub about_status: String,
    pub about_source: &'static str,
    pub picture_url: Option<String>,
    pub picture_status: String,
    pub is_business: Option<bool>,
}

#[derive(Clone, Serialize, JsonSchema)]
pub struct ChatAvatar {
    pub url: Option<String>,
    pub status: String,
}

impl std::fmt::Debug for ChatAvatar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatAvatar")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// Resolve a contact or group avatar from the protocol rather than guessing a
/// picture from an address. The canonical display identity shares the same
/// stored SDK alias table used by the conversation list.
pub async fn get_chat_avatar(
    manager: &TransportManager,
    id: &str,
    chat: &str,
) -> Result<ChatAvatar> {
    let canonical = manager.canonical_chat(id, chat).await?;
    let client = manager.client_for(id).await?;
    let pictures = client.pictures();
    let target = if canonical.to_string().ends_with("@g.us") {
        ProfilePictureTarget::Group(&canonical)
    } else {
        ProfilePictureTarget::Contact(&canonical)
    };
    let mut picture = pictures
        .lookup(ProfilePictureRequest::new(
            target,
            ProfilePictureType::Preview,
        ))
        .await;
    // A known LID alias may have an image when its PN query has no result. Do
    // not retry a denied query through another address.
    if matches!(picture, Ok(ProfilePictureLookup::NotFound))
        && let Some(lid) = manager.alternate_lid(id, chat).await?
        && lid != canonical
    {
        picture = pictures
            .lookup(ProfilePictureRequest::new(
                ProfilePictureTarget::Contact(&lid),
                ProfilePictureType::Preview,
            ))
            .await;
    }
    Ok(picture_result(picture))
}

fn picture_result(picture: std::result::Result<ProfilePictureLookup, ContactError>) -> ChatAvatar {
    let (url, status) = match picture {
        Ok(ProfilePictureLookup::Found(picture))
            if picture.url.starts_with("https://")
                && !picture.url.chars().any(char::is_control) =>
        {
            (Some(picture.url), "available")
        }
        Ok(ProfilePictureLookup::NotFound) => (None, "not_found"),
        Ok(ProfilePictureLookup::NotAuthorized) => (None, "not_authorized"),
        Ok(ProfilePictureLookup::Unchanged) => (None, "unchanged"),
        _ => (None, "unavailable"),
    };
    ChatAvatar {
        url,
        status: status.into(),
    }
}

fn can_try_preview(full: &std::result::Result<ProfilePictureLookup, ContactError>) -> bool {
    match full {
        Ok(ProfilePictureLookup::NotFound) => true,
        Err(ContactError::Iq(IqError::ServerError { code, .. })) => {
            matches!(code, 400 | 405 | 406 | 415 | 501)
        }
        Err(ContactError::Iq(IqError::ParseError(error))) => {
            match error.downcast_ref::<ProfilePictureError>() {
                Some(ProfilePictureError::NotAllowed) => true,
                Some(ProfilePictureError::Remote { code, .. }) => {
                    matches!(code.as_str(), "400" | "405" | "406" | "415" | "501")
                }
                _ => false,
            }
        }
        _ => false,
    }
}

async fn own_picture(client: &Client, jid: &Jid) -> ChatAvatar {
    let pictures = client.pictures();
    // The linked device has its own JID suffix. Photos belong to the account.
    let account = jid.to_non_ad();
    let target = ProfilePictureTarget::Contact(&account);
    let full = pictures
        .lookup(ProfilePictureRequest::new(target, ProfilePictureType::Full))
        .await;
    // A full-size image may be unavailable while its thumbnail is supported.
    // Never retry a privacy denial, rate limit or network failure.
    if !can_try_preview(&full) {
        return picture_result(full);
    }
    let preview = pictures
        .lookup(ProfilePictureRequest::new(
            target,
            ProfilePictureType::Preview,
        ))
        .await;
    if matches!(full, Ok(ProfilePictureLookup::NotFound))
        && matches!(preview, Ok(ProfilePictureLookup::NotFound))
        && let Some(lid) = client.lid().map(|id| id.to_non_ad())
        && lid != account
    {
        return picture_result(
            pictures
                .lookup(ProfilePictureRequest::new(
                    ProfilePictureTarget::Contact(&lid),
                    ProfilePictureType::Preview,
                ))
                .await,
        );
    }
    picture_result(preview)
}

/// The SDK's get_user_info only reads the legacy status field. WhatsApp Web
/// writes text_status, which can differ from that field after an update.
fn text_status(response: &UsyncResponse, account: &Jid) -> Option<Option<String>> {
    let user = response
        .users
        .iter()
        .find(|user| user.id.as_ref() == Some(account) || user.pn_jid.as_ref() == Some(account))?;
    match user.protocol(UsyncProtocolKind::TextStatus) {
        Some(UsyncProtocolResult::TextStatus(UsyncOutcome::Value(value))) => {
            Some(value.text.as_deref().map(str::to_owned))
        }
        _ => None,
    }
}

async fn own_text_status(client: &Client, account: &Jid) -> Option<Option<String>> {
    let identity = client
        .lid()
        .map(|id| id.to_non_ad())
        .unwrap_or_else(|| account.clone());
    let mut user = UsyncUser::from_jid(identity.clone());
    if identity != *account && account.is_pn() {
        user = user.with_pn_jid(account.clone());
    }
    let query = UsyncQuery::new(
        UsyncMode::Full,
        UsyncContext::Interactive,
        vec![UsyncProtocol::TextStatus],
        vec![user],
    )
    .ok()?;
    let spec = UsyncQuerySpec::new(query, client.generate_message_id().to_string()).ok()?;
    let response = tokio::time::timeout(std::time::Duration::from_secs(5), client.execute(spec))
        .await
        .ok()?
        .ok()?;
    text_status(&response, &identity).or_else(|| text_status(&response, account))
}

/// Locally stored push name plus online profile information. Network or
/// privacy limitations are reported independently so a missing value isn't
/// confused with an empty profile field.
pub async fn get_profile(manager: &TransportManager, id: &str) -> Result<AccountProfile> {
    let store = manager.about_store(id).await?;
    let client = manager.client_for(id).await?;
    let jid = own_jid(&client)?;
    let contacts = client.contacts();
    let account = jid.to_non_ad();
    let requested = [account.clone()];
    let (info, picture, current_about) = tokio::join!(
        contacts.get_user_info(&requested),
        own_picture(&client, &jid),
        own_text_status(&client, &account),
    );
    let info = info.ok().and_then(|mut values| {
        values.remove(&account).or_else(|| {
            (values.len() == 1)
                .then(|| values.into_values().next())
                .flatten()
        })
    });
    let is_business = info
        .as_ref()
        .and_then(|info| info.business_error.is_none().then_some(info.is_business));
    let business_name = info
        .as_ref()
        .filter(|_| is_business == Some(true))
        .and_then(|info| info.verified_name.as_ref())
        .and_then(|verified| verified.name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let (about, about_source) = match (current_about, store.last(&account)) {
        (Some(value), _) => (value, "text_status"),
        (None, Some(saved)) => (saved, "last_saved"),
        (None, None) => match info.filter(|info| info.status_error.is_none()) {
            Some(info)
                if info
                    .status
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty()) =>
            {
                (info.status, "legacy_status")
            }
            _ => (None, "unavailable"),
        },
    };
    let about_status = if about_source == "unavailable" {
        "unavailable"
    } else {
        "available"
    };
    Ok(AccountProfile {
        jid: jid.to_string(),
        name: client.push_name(),
        business_name,
        about,
        about_status: about_status.into(),
        about_source,
        picture_url: picture.url,
        picture_status: picture.status,
        is_business,
    })
}

pub async fn set_profile_name(
    manager: &TransportManager,
    id: &str,
    name: &str,
) -> Result<OperationResult> {
    let name = name.trim();
    if name.is_empty() || name.len() > 256 {
        return Err(invalid("WhatsApp push name must contain 1–256 bytes"));
    }
    let client = manager.client_for(id).await?;
    let outcome = client
        .profile()
        .set_push_name(name)
        .await
        .map_err(|_| unavailable("WhatsApp could not update the push name"))?;
    let status = match outcome {
        PushNameOutcome::Synced => "ok",
        PushNameOutcome::SyncPending { .. } => "sync_pending",
        _ => "sync_pending",
    };
    Ok(OperationResult {
        status: status.into(),
    })
}

pub async fn set_profile_about(
    manager: &TransportManager,
    id: &str,
    about: Option<&str>,
) -> Result<OperationResult> {
    let text = about.map(str::trim).filter(|text| !text.is_empty());
    if text.is_some_and(|text| text.len() > 1024) {
        return Err(invalid("Profile About must contain at most 1024 bytes"));
    }
    let mut store = manager.about_store(id).await?;
    let client = manager.client_for(id).await?;
    let account = own_jid(&client)?.to_non_ad();
    let profile = client.profile();
    let result = match text {
        Some(text) => {
            profile
                .set_text_status(text, None, TextStatusExpiry::Never)
                .await
        }
        None => profile.clear_text_status().await,
    };
    result.map_err(|_| unavailable("WhatsApp could not update the profile About"))?;
    // The server acknowledged the mutation. A local write failure must not
    // turn that acknowledgment into a failed request that invites a retry.
    let _ = store.record(&account, text).await;
    let current = own_text_status(&client, &account).await;
    Ok(about_write_result(
        text,
        current.as_ref().map(|value| value.as_deref()),
    ))
}

fn about_write_result(requested: Option<&str>, current: Option<Option<&str>>) -> OperationResult {
    if current == Some(requested) {
        success()
    } else {
        OperationResult {
            status: "sync_pending".into(),
        }
    }
}

pub async fn set_profile_picture(
    manager: &TransportManager,
    id: &str,
    data: Vec<u8>,
) -> Result<OperationResult> {
    validate_profile_jpeg(&data)?;
    let client = manager.client_for(id).await?;
    match client.profile().set_profile_picture(data).await {
        Ok(_) => Ok(success()),
        // An IQ result without a picture ID is not a confirmed update.
        Err(ProfileError::Iq(IqError::ParseError(error)))
            if matches!(
                error.downcast_ref::<ProfilePictureError>(),
                Some(ProfilePictureError::MissingId | ProfilePictureError::MissingPicture)
            ) =>
        {
            Ok(OperationResult {
                status: "sync_pending".into(),
            })
        }
        Err(error) => Err(profile_picture_error(error)),
    }
}

fn profile_picture_error(error: ProfileError) -> TransportError {
    match error {
        ProfileError::Iq(IqError::ServerError {
            code: 400 | 413 | 415 | 422,
            ..
        }) => invalid("WhatsApp rejected the photo. Use a square 640 × 640 JPEG under 5 MiB."),
        ProfileError::Iq(IqError::ServerError {
            code: 401 | 403 | 405,
            ..
        }) => {
            unavailable("WhatsApp denied this photo change. Try changing it on the linked phone.")
        }
        ProfileError::Iq(IqError::ServerError { code: 429, .. }) => {
            unavailable("WhatsApp limited photo changes. Wait before trying again.")
        }
        ProfileError::Iq(IqError::Timeout) => unavailable(
            "WhatsApp did not confirm the photo change. Refresh the profile before retrying.",
        ),
        ProfileError::Iq(IqError::NotConnected | IqError::Disconnected(_)) => {
            unavailable("WhatsApp disconnected. Reconnect the account before changing its photo.")
        }
        _ => unavailable(
            "WhatsApp could not change the profile photo. Refresh the profile and try again.",
        ),
    }
}

pub(crate) fn validate_profile_jpeg(data: &[u8]) -> Result<()> {
    // The SDK takes JPEG bytes directly and does not validate or resize them.
    // Reject oversized or non-JPEG payloads before accessing the account.
    if data.len() < 4
        || data.len() > MAX_PROFILE_JPEG_BYTES
        || !data.starts_with(&[0xff, 0xd8])
        || !data.ends_with(&[0xff, 0xd9])
    {
        return Err(invalid("Provide a JPEG profile picture up to 5 MiB"));
    }
    Ok(())
}

pub async fn remove_profile_picture(
    manager: &TransportManager,
    id: &str,
) -> Result<OperationResult> {
    let client = manager.client_for(id).await?;
    client
        .profile()
        .remove_profile_picture()
        .await
        .map_err(profile_picture_error)?;
    Ok(success())
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct GroupEntry {
    pub id: String,
    pub subject: Option<String>,
    pub participant_count: Option<u32>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct GroupList {
    pub groups: Vec<GroupEntry>,
}

pub async fn list_groups(manager: &TransportManager, id: &str) -> Result<GroupList> {
    let client = manager.client_for(id).await?;
    let groups = client
        .groups()
        .list_participating()
        .await
        .map_err(|_| unavailable("WhatsApp participating groups are unavailable"))?;
    Ok(GroupList {
        groups: groups
            .into_iter()
            .map(|group| GroupEntry {
                id: group.id.to_string(),
                subject: group.subject,
                participant_count: group.participant_count,
            })
            .collect(),
    })
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct BusinessCategoryEntry {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct BusinessCategorySearch {
    pub categories: Vec<BusinessCategoryEntry>,
}

fn category_query(query: &str, locale: Option<&str>) -> Result<biz_get_categories::Variables> {
    let query = query.trim();
    if query.is_empty() || query.len() > 128 || query.chars().any(char::is_control) {
        return Err(invalid("Business category search must contain 1–128 bytes"));
    }
    let locale = locale.unwrap_or("en_US").replace('-', "_");
    if locale.len() > 35
        || !locale.split('_').all(|segment| {
            (2..=8).contains(&segment.len())
                && segment.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
    {
        return Err(invalid("Enter a valid business category search locale"));
    }
    let mut params = biz_get_categories::QueryParams::default();
    params.query = Some(query.to_owned());
    params.locale = Some(locale);
    let mut variables = biz_get_categories::Variables::default();
    variables.query_params = Some(params);
    Ok(variables)
}

fn decode_business_categories(data: serde_json::Value) -> Result<BusinessCategorySearch> {
    let response: biz_get_categories::Response = serde_json::from_value(data)
        .map_err(|_| unavailable("WhatsApp returned an unrecognized business category result"))?;
    let raw = response
        .whatsapp_catkit_typeahead_proxy
        .and_then(|result| result.categories)
        .ok_or_else(|| unavailable("WhatsApp business category search result is unavailable"))?;
    let mut seen = HashSet::new();
    let mut categories = Vec::new();
    for entry in raw {
        if let (Some(id), Some(name)) = (entry.id, entry.display_name)
            && !id.is_empty()
            && !name.is_empty()
            && seen.insert(id.clone())
        {
            categories.push(BusinessCategoryEntry { id, name });
        }
    }
    Ok(BusinessCategorySearch { categories })
}

pub async fn search_business_categories(
    manager: &TransportManager,
    id: &str,
    query: &str,
    locale: Option<&str>,
) -> Result<BusinessCategorySearch> {
    let variables = category_query(query, locale)?;
    let client = manager.client_for(id).await?;
    let request = whatsapp_rust::mex_operation!(biz_get_categories).request(variables);
    let result = client
        .mex()
        .execute(request)
        .await
        .map_err(|_| unavailable("WhatsApp business category search is unavailable"))?;
    decode_business_categories(
        result.data.ok_or_else(|| {
            unavailable("WhatsApp business category search result is unavailable")
        })?,
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BusinessHourEntry {
    pub day_of_week: String,
    pub mode: String,
    pub open_time: Option<u32>,
    pub close_time: Option<u32>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct BusinessHoursView {
    pub timezone: Option<String>,
    pub config: Vec<BusinessHourEntry>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct BusinessProfileView {
    pub description: String,
    pub email: Option<String>,
    pub websites: Vec<String>,
    pub categories: Vec<BusinessCategoryEntry>,
    pub address: Option<String>,
    pub business_hours: BusinessHoursView,
}

pub async fn get_business_profile(
    manager: &TransportManager,
    id: &str,
) -> Result<BusinessProfileView> {
    let client = manager.client_for(id).await?;
    let jid = own_jid(&client)?;
    let profile = client
        .get_business_profile(&jid)
        .await
        .map_err(|_| unavailable("WhatsApp business profile is unavailable"))?
        .ok_or_else(|| {
            TransportError::new(
                ErrorKind::NotFound,
                "Account has no WhatsApp business profile",
            )
        })?;
    Ok(BusinessProfileView {
        description: profile.description,
        email: profile.email,
        websites: profile.website,
        categories: profile
            .categories
            .into_iter()
            .map(|category| BusinessCategoryEntry {
                id: category.id,
                name: category.name,
            })
            .collect(),
        address: profile.address,
        business_hours: BusinessHoursView {
            timezone: profile.business_hours.timezone,
            config: profile
                .business_hours
                .business_config
                .unwrap_or_default()
                .into_iter()
                .map(|config| BusinessHourEntry {
                    day_of_week: config.day_of_week.as_str().to_owned(),
                    mode: config.mode.as_str().to_owned(),
                    open_time: config.open_time,
                    close_time: config.close_time,
                })
                .collect(),
        },
    })
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct BusinessHoursInput {
    pub timezone: Option<String>,
    pub note: Option<String>,
    pub config: Vec<BusinessHourEntry>,
}

/// A delta: absent fields remain unchanged, while an explicitly empty string
/// or supported list clears that field according to the SDK's mutation contract.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BusinessProfileInput {
    pub description: Option<String>,
    pub address: Option<String>,
    pub email: Option<String>,
    pub websites: Option<Vec<String>>,
    pub categories: Option<Vec<String>>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub business_hours: Option<BusinessHoursInput>,
}

fn validate_hours(input: BusinessHoursInput) -> Result<BusinessHoursUpdate> {
    if input.config.len() > 70 {
        return Err(invalid("Too many business-hour ranges"));
    }
    let config = input
        .config
        .into_iter()
        .map(|entry| {
            let day = match entry.day_of_week.as_str() {
                "sun" => DayOfWeek::Sunday,
                "mon" => DayOfWeek::Monday,
                "tue" => DayOfWeek::Tuesday,
                "wed" => DayOfWeek::Wednesday,
                "thu" => DayOfWeek::Thursday,
                "fri" => DayOfWeek::Friday,
                "sat" => DayOfWeek::Saturday,
                _ => return Err(invalid("Business hour day must be sun through sat")),
            };
            let mode = match entry.mode.as_str() {
                "open_24h" => BusinessHourMode::Open24H,
                "specific_hours" => BusinessHourMode::SpecificHours,
                "appointment_only" => BusinessHourMode::AppointmentOnly,
                _ => return Err(invalid("Invalid business hour mode")),
            };
            match (entry.open_time, entry.close_time) {
                (Some(open), Some(close)) if mode == BusinessHourMode::SpecificHours => {
                    Ok(BusinessHoursConfig::with_hours(day, mode, open, close))
                }
                (None, None) if mode != BusinessHourMode::SpecificHours => {
                    Ok(BusinessHoursConfig::new(day, mode))
                }
                _ => Err(invalid("Business hour ranges apply only to specific_hours")),
            }
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(BusinessHoursUpdate {
        timezone: input.timezone,
        note: input.note,
        config,
    })
}

fn profile_update(input: BusinessProfileInput) -> Result<BusinessProfileUpdate> {
    // Validate SDK-supported fields before acquiring a connected account.
    let update = BusinessProfileUpdate {
        description: input.description,
        address: input.address,
        email: input.email,
        websites: input.websites,
        categories: input.categories,
        latitude: input.latitude,
        longitude: input.longitude,
        business_hours: input.business_hours.map(validate_hours).transpose()?,
    };
    BusinessProfileUpdateSpec::new(&update).map_err(|_| {
        invalid("Invalid business profile delta (check websites, coordinates or opening hours)")
    })?;
    Ok(update)
}

pub async fn update_business_profile(
    manager: &TransportManager,
    id: &str,
    input: BusinessProfileInput,
) -> Result<OperationResult> {
    let update = profile_update(input)?;
    let client = manager.client_for(id).await?;
    client
        .business()
        .update_profile(&update)
        .await
        .map_err(|_| unavailable("WhatsApp could not update the business profile"))?;
    Ok(success())
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ContactView {
    pub jid: String,
    pub status: Option<String>,
    pub is_business: Option<bool>,
    pub username: Option<String>,
    pub registered: Option<bool>,
}

/// Lookup one explicit direct address. The SDK does not expose an enumerated
/// address book; callers must specify the contact they intend to inspect.
pub async fn lookup_contact(
    manager: &TransportManager,
    id: &str,
    recipient: &str,
) -> Result<ContactView> {
    let jid = manager.canonical_chat(id, recipient).await?;
    if !jid.is_pn() && !jid.is_lid() {
        return Err(invalid("Contact lookup requires a direct WhatsApp address"));
    }
    let client = manager.client_for(id).await?;
    let contacts = client.contacts();
    let requested = [jid.clone()];
    let (info, registered) = tokio::join!(
        contacts.get_user_info(&requested),
        contacts.is_on_whatsapp(&requested)
    );
    if info.is_err() && registered.is_err() {
        return Err(unavailable("WhatsApp contact lookup is unavailable"));
    }
    let info = info.ok().and_then(|mut values| {
        values.remove(&jid).or_else(|| {
            if values.len() == 1 {
                values.into_values().next()
            } else {
                None
            }
        })
    });
    let registered = registered
        .ok()
        .and_then(|values| values.into_iter().find(|value| value.jid == jid));
    let is_business = info
        .as_ref()
        .filter(|info| info.business_error.is_none())
        .map(|info| info.is_business)
        .or_else(|| {
            registered
                .as_ref()
                .filter(|entry| entry.business_error.is_none())
                .map(|entry| entry.is_business)
        });
    let username = info
        .as_ref()
        .and_then(|info| info.username.as_ref())
        .map(ToString::to_string)
        .or_else(|| {
            registered
                .as_ref()
                .and_then(|entry| entry.username.as_ref())
                .map(ToString::to_string)
        });
    Ok(ContactView {
        jid: jid.to_string(),
        status: info.and_then(|info| info.status),
        is_business,
        username,
        registered: registered
            .filter(|entry| entry.contact_error.is_none())
            .map(|entry| entry.is_registered),
    })
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct KnownContactEntry {
    pub jid: String,
    pub last_message_at: u64,
    pub name: Option<String>,
    pub first_name: Option<String>,
    /// Unknown until a real contact write or app-state event has been observed.
    pub saved: Option<bool>,
    pub save_on_primary_addressbook: Option<bool>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct KnownContacts {
    pub source: &'static str,
    pub contacts: Vec<KnownContactEntry>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct ContactSaveInput {
    pub recipient: String,
    pub name: String,
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub save_on_primary_addressbook: bool,
}

fn contact_name(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err(invalid(
            "Contact names must contain 1–256 bytes and no control characters",
        ));
    }
    Ok(value.to_owned())
}

fn valid_direct_contact(jid: &Jid, pn_only: bool) -> bool {
    (jid.is_pn() || (!pn_only && jid.is_lid()))
        && jid.device == 0
        && jid.integrator == 0
        && !jid.user.is_empty()
        && jid.user != "0"
        && jid.user.bytes().all(|byte| byte.is_ascii_digit())
        && (!jid.is_pn() || ((6..=15).contains(&jid.user.len()) && !jid.user.starts_with('0')))
}

async fn contact_target(
    manager: &TransportManager,
    id: &str,
    recipient: &str,
    pn_only: bool,
) -> Result<Jid> {
    let jid = manager.canonical_chat(id, recipient).await?;
    if !valid_direct_contact(&jid, pn_only) {
        return Err(invalid(if pn_only {
            "Saving or removing a contact requires a known international phone number"
        } else {
            "Contact blocking requires a direct WhatsApp address"
        }));
    }
    Ok(jid)
}

pub async fn save_contact(
    manager: &TransportManager,
    id: &str,
    input: ContactSaveInput,
) -> Result<OperationResult> {
    let name = contact_name(&input.name)?;
    let first_name = input.first_name.as_deref().map(contact_name).transpose()?;
    let jid = contact_target(manager, id, &input.recipient, true).await?;
    let client = manager.client_for(id).await?;
    let owner = own_jid(&client)?;
    let changed_at = mutation_timestamp();
    client
        .chat_actions()
        .save_contact(
            &jid,
            Some(name.clone()),
            first_name.clone(),
            input.save_on_primary_addressbook,
        )
        .await
        .map_err(|_| unavailable("WhatsApp could not save the contact"))?;
    let projected = manager
        .observe_contact(
            id,
            &owner,
            &jid,
            ContactObservation {
                name: Some(name),
                first_name,
                saved: true,
                save_on_primary_addressbook: Some(input.save_on_primary_addressbook),
                changed_at,
            },
        )
        .await;
    Ok(contact_mutation_result(projected))
}

pub async fn remove_contact(
    manager: &TransportManager,
    id: &str,
    recipient: &str,
) -> Result<OperationResult> {
    let jid = contact_target(manager, id, recipient, true).await?;
    let client = manager.client_for(id).await?;
    let owner = own_jid(&client)?;
    let changed_at = mutation_timestamp();
    client
        .chat_actions()
        .remove_contact(&jid)
        .await
        .map_err(|_| unavailable("WhatsApp could not remove the contact"))?;
    let projected = manager
        .observe_contact(
            id,
            &owner,
            &jid,
            ContactObservation {
                name: None,
                first_name: None,
                saved: false,
                save_on_primary_addressbook: None,
                changed_at,
            },
        )
        .await;
    Ok(contact_mutation_result(projected))
}

fn mutation_timestamp() -> Option<i64> {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis(),
    )
    .ok()
}

fn contact_mutation_result(projected: Result<()>) -> OperationResult {
    if projected.is_ok() {
        success()
    } else {
        OperationResult {
            status: "synced_index_unavailable".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct BlockedContact {
    pub jid: String,
    pub timestamp: Option<u64>,
    pub username: Option<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct BlocklistView {
    pub contacts: Vec<BlockedContact>,
}

pub async fn get_blocklist(manager: &TransportManager, id: &str) -> Result<BlocklistView> {
    let client = manager.client_for(id).await?;
    let entries = client
        .blocking()
        .get_blocklist()
        .await
        .map_err(|_| unavailable("WhatsApp could not read the blocked contacts"))?;
    let keys: Vec<_> = entries
        .iter()
        .map(|entry| entry.jid.to_non_ad_string())
        .collect();
    let canonical = manager.canonical_chat_values(id, &keys).await?;
    let mut dedup = BTreeMap::new();
    for (entry, jid) in entries.into_iter().zip(canonical) {
        dedup.entry(jid.clone()).or_insert_with(|| BlockedContact {
            jid,
            timestamp: entry.timestamp,
            username: entry.username.map(|value| value.to_string()),
        });
    }
    Ok(BlocklistView {
        contacts: dedup.into_values().collect(),
    })
}

pub async fn set_contact_blocked(
    manager: &TransportManager,
    id: &str,
    recipient: &str,
    blocked: bool,
) -> Result<OperationResult> {
    let jid = contact_target(manager, id, recipient, false).await?;
    let client = manager.client_for(id).await?;
    let blocking = client.blocking();
    let result = if blocked {
        blocking.block(&jid).await
    } else {
        blocking.unblock(&jid).await
    };
    result.map_err(|error| match error {
        BlockingError::InvalidJid(_) => {
            invalid("WhatsApp could not resolve the contact's phone and linked identities")
        }
        _ => unavailable("WhatsApp could not change the contact's blocking status"),
    })?;
    Ok(success())
}

pub async fn list_known_contacts(manager: &TransportManager, id: &str) -> Result<KnownContacts> {
    let mut contacts: BTreeMap<_, _> = manager
        .list_chat_heads(id)
        .await?
        .into_iter()
        .filter_map(|head| {
            let jid = parse_recipient(&head.chat).ok()?;
            if !jid.is_pn() && !jid.is_lid() {
                return None;
            }
            let entry = KnownContactEntry {
                jid: jid.to_string(),
                last_message_at: head.timestamp,
                name: None,
                first_name: None,
                saved: None,
                save_on_primary_addressbook: None,
            };
            Some((entry.jid.clone(), entry))
        })
        .collect();
    let observations = manager.contact_observations(id).await?;
    let keys: Vec<_> = observations.keys().cloned().collect();
    let canonical = manager.canonical_chat_values(id, &keys).await?;
    let mut latest: BTreeMap<String, ContactObservation> = BTreeMap::new();
    for ((_, observation), jid) in observations.into_iter().zip(canonical) {
        let replace = latest.get(&jid).is_none_or(|previous| {
            observation.changed_at > previous.changed_at
                || (observation.changed_at == previous.changed_at && !observation.saved)
        });
        if replace {
            latest.insert(jid, observation);
        }
    }
    for (jid, observation) in latest {
        if !observation.saved && !contacts.contains_key(&jid) {
            continue;
        }
        let entry = contacts
            .entry(jid.clone())
            .or_insert_with(|| KnownContactEntry {
                jid,
                last_message_at: 0,
                name: None,
                first_name: None,
                saved: None,
                save_on_primary_addressbook: None,
            });
        entry.name = observation.name;
        entry.first_name = observation.first_name;
        entry.saved = Some(observation.saved);
        entry.save_on_primary_addressbook = observation.save_on_primary_addressbook;
    }
    let mut contacts: Vec<_> = contacts.into_values().collect();
    contacts.sort_by(|left, right| {
        right
            .last_message_at
            .cmp(&left.last_message_at)
            .then_with(|| left.jid.cmp(&right.jid))
    });
    Ok(KnownContacts {
        source: "synced_contacts_and_recorded_chats",
        contacts,
    })
}

/// Explicitly replay the SDK's contact app-state collection. The SDK report
/// confirms dispatch to the event bus, not completion of every local handler.
/// Existing observations are kept: absent snapshot entries do not prove a
/// contact was deleted, and a partial replay should not discard known state.
pub async fn sync_contacts(manager: &TransportManager, id: &str) -> Result<OperationResult> {
    let guard = manager.begin_contact_sync(id).await?;
    let client = manager.client_for(id).await?;
    // A caller's timeout must not cancel an SDK snapshot while the SDK is
    // committing collection state. Dropping the join handle detaches safely.
    tokio::spawn(async move {
        let _guard = guard;
        let collection = WAPatchName::CriticalUnblockLow;
        let report = client
            .resync_app_state_collection(collection)
            .await
            .map_err(|_| unavailable("WhatsApp could not replay the saved contacts collection"))?;
        if !report.synced.contains(&collection) {
            return Err(unavailable(
                "WhatsApp contact replay did not complete; try again later",
            ));
        }
        Ok(OperationResult {
            status: "sync_pending".into(),
        })
    })
    .await
    .map_err(|_| unavailable("WhatsApp contact replay could not finish"))?
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct CatalogProduct {
    pub id: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub retailer_id: Option<String>,
    pub price_amount_1000: Option<i64>,
    pub currency: Option<String>,
    pub image_url: Option<String>,
    pub image_urls: Vec<String>,
    pub images_complete: bool,
    pub has_video: bool,
    pub unsupported_details: bool,
    pub url: Option<String>,
    pub country_code_origin: Option<String>,
    pub origin_exempt: bool,
    pub is_hidden: Option<bool>,
    pub availability: Option<String>,
    pub review_status: Option<String>,
}

impl From<Product> for CatalogProduct {
    fn from(product: Product) -> Self {
        let image_url = product.images.iter().find_map(|image| {
            image
                .request_image_url
                .as_ref()
                .or(image.original_image_url.as_ref())
                .filter(|url| crate::catalog::trusted_image_url(url))
                .cloned()
        });
        let image_urls: Vec<_> = product
            .images
            .iter()
            .filter_map(|image| {
                image
                    .original_image_url
                    .as_ref()
                    .filter(|url| crate::catalog::trusted_image_url(url))
                    .cloned()
            })
            .collect();
        let images_complete = !image_urls.is_empty() && image_urls.len() == product.images.len();
        Self {
            id: product.id,
            name: product.name,
            description: product.description,
            retailer_id: product.retailer_id,
            price_amount_1000: product.price.as_ref().map(|price| price.amount_1000),
            currency: product.price.and_then(|price| price.currency),
            image_url,
            image_urls,
            images_complete,
            has_video: !product.videos.is_empty(),
            unsupported_details: product.sale_price.is_some()
                || product.importer_name.is_some()
                || product.importer_address.is_some(),
            url: product.url,
            country_code_origin: product.country_code_origin,
            origin_exempt: product.compliance_category.as_deref() == Some("COUNTRY_ORIGIN_EXEMPT"),
            is_hidden: product.is_hidden,
            availability: product
                .availability
                .map(|availability| availability.as_str().to_owned()),
            review_status: product.review_status,
        }
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct CatalogPage {
    pub products: Vec<CatalogProduct>,
    pub after_cursor: Option<String>,
    pub before_cursor: Option<String>,
    pub source: &'static str,
    pub product_writes_supported: bool,
    pub collection_writes_supported: bool,
}

fn catalog_limit(limit: Option<u32>, after: Option<&str>) -> Result<u32> {
    let limit = limit.unwrap_or(20);
    if limit == 0 || limit > MAX_CATALOG_LIMIT {
        return Err(invalid("Catalog page size must be between 1 and 50"));
    }
    if after.is_some_and(|cursor| cursor.is_empty() || cursor.len() > 2048) {
        return Err(invalid("Invalid catalog cursor"));
    }
    Ok(limit)
}

fn catalog_error(error: BusinessError) -> TransportError {
    match error {
        BusinessError::CatalogOwnerRecoveryRequired => {
            unavailable("WhatsApp requires catalog account recovery in its Business app")
        }
        BusinessError::OwnCatalogUnsupported => {
            unavailable("WhatsApp business catalog requires an authenticated account connection")
        }
        BusinessError::CatalogOwnerAuthentication { .. } => {
            unavailable("WhatsApp could not authenticate this account for catalog management")
        }
        BusinessError::CatalogGraphQl { .. } | BusinessError::CatalogHttp(_) => {
            unavailable("WhatsApp rejected the account's catalog request")
        }
        BusinessError::CatalogTransport => {
            unavailable("WhatsApp catalog service could not be reached")
        }
        BusinessError::MalformedResponse { .. } => {
            unavailable("WhatsApp catalog response was not recognized")
        }
        _ => unavailable("WhatsApp business catalog is unavailable for this account"),
    }
}

pub async fn list_catalog(
    manager: &TransportManager,
    id: &str,
    after: Option<&str>,
    limit: Option<u32>,
) -> Result<CatalogPage> {
    let limit = catalog_limit(limit, after)?;
    let scope = manager.begin_catalog(id).await?;
    // MEX is the current linked-device catalog query, with owner LID preferred.
    // The SDK-authenticated owner query is the fallback when MEX isn't served.
    if let Ok(page) = crate::catalog::read_catalog_mex(&scope, after, limit).await {
        return Ok(page);
    }
    scope.verify()?;
    let mut options = CatalogOptions::default().with_limit(limit);
    if let Some(after) = after {
        options = options.with_after(after);
    }
    let page = scope
        .client
        .business()
        .get_catalog(&scope.owner, &options)
        .await
        .map_err(catalog_error)?;
    scope.verify()?;
    Ok(CatalogPage {
        products: page.products.into_iter().map(Into::into).collect(),
        after_cursor: page.after_cursor,
        before_cursor: page.before_cursor,
        source: "owner_catalog",
        product_writes_supported: true,
        collection_writes_supported: false,
    })
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct CollectionEntry {
    pub id: Option<String>,
    pub name: Option<String>,
    pub products: Vec<CatalogProduct>,
    pub items_may_be_truncated: bool,
    pub review_status: Option<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct CollectionsPage {
    pub collections: Vec<CollectionEntry>,
    pub after_cursor: Option<String>,
}

pub async fn list_collections(
    manager: &TransportManager,
    id: &str,
    after: Option<&str>,
    limit: Option<u32>,
) -> Result<CollectionsPage> {
    let limit = catalog_limit(limit, after)?;
    let scope = manager.begin_catalog(id).await?;
    let mut options = CollectionOptions::default()
        .with_collection_limit(limit)
        .with_item_limit(COLLECTION_ITEM_LIMIT);
    if let Some(after) = after {
        options = options.with_after(after);
    }
    let page = scope
        .client
        .business()
        .get_collections(&scope.owner, &options)
        .await
        .map_err(catalog_error)?;
    scope.verify()?;
    Ok(CollectionsPage {
        collections: page
            .collections
            .into_iter()
            .map(|collection| CollectionEntry {
                id: collection.id,
                name: collection.name,
                items_may_be_truncated: collection.products.len() >= COLLECTION_ITEM_LIMIT as usize,
                products: collection.products.into_iter().map(Into::into).collect(),
                review_status: collection.review_status,
            })
            .collect(),
        after_cursor: page.after_cursor,
    })
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct LabelEntry {
    pub id: String,
    pub name: String,
    pub color: Option<i32>,
    pub custom: bool,
    pub list_type: Option<i32>,
    pub immutable: Option<bool>,
    pub assignable: bool,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct LabelMembership {
    pub label_id: String,
    pub chat: String,
    /// Exact SDK membership key, retained for app-state writes.
    pub source_chat: String,
    /// All persisted keys for this same canonical conversation and label.
    pub source_chats: Vec<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct LabelsView {
    pub sync_state: String,
    pub labels: Vec<LabelEntry>,
    pub memberships: Vec<LabelMembership>,
}

pub async fn list_labels(manager: &TransportManager, id: &str) -> Result<LabelsView> {
    let client = manager.client_for(id).await?;
    // This is a view of the SDK's persisted projection, which includes custom
    // lists, favorites and predefined lists. An uninitialized/partial view
    // cannot be presented as the account's complete list of labels.
    let view = client
        .labels()
        .view_all()
        .await
        .map_err(|_| unavailable("WhatsApp label and list information is unavailable"))?;
    let sync_state = match view.sync_state {
        ChatLabelsSyncState::Uninitialized => "uninitialized",
        ChatLabelsSyncState::Partial { .. } => "partial",
        ChatLabelsSyncState::Synced { .. } => "synced",
        _ => "unknown",
    };
    let raw: Vec<_> = view
        .memberships
        .iter()
        .map(|membership| membership.chat_jid.to_string())
        .collect();
    let canonical = manager.canonical_chat_values(id, &raw).await?;
    let mut memberships = BTreeMap::new();
    for ((membership, source_chat), chat) in view.memberships.into_iter().zip(raw).zip(canonical) {
        let key = (membership.label_id.clone(), chat.clone());
        let entry = memberships.entry(key).or_insert_with(|| LabelMembership {
            label_id: membership.label_id,
            chat,
            source_chat: source_chat.clone(),
            source_chats: Vec::new(),
        });
        if !entry.source_chats.contains(&source_chat) {
            entry.source_chats.push(source_chat);
        }
    }
    Ok(LabelsView {
        sync_state: sync_state.into(),
        labels: view
            .labels
            .into_iter()
            .map(|label| LabelEntry {
                custom: label.is_custom(),
                assignable: crate::operations::label_can_assign(&label),
                id: label.id,
                name: label.name,
                color: label.color,
                list_type: label.list_type,
                immutable: label.is_immutable,
            })
            .collect(),
        memberships: memberships.into_values().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modern_about_distinguishes_cleared_missing_and_unrelated_status() {
        let account = Jid::pn("12025550101");
        let response = |protocols: serde_json::Value| {
            serde_json::from_value::<UsyncResponse>(serde_json::json!({
                "protocol_states": [],
                "users": [{"id": account, "protocols": protocols}]
            }))
            .unwrap()
        };
        let profile = response(serde_json::json!([
            {"type":"text_status","data":{"type":"value","data":{"text":"Hello"}}}
        ]));
        assert_eq!(text_status(&profile, &account), Some(Some("Hello".into())));
        assert_eq!(text_status(&profile, &Jid::pn("12025550102")), None);
        let cleared = response(serde_json::json!([
            {"type":"text_status","data":{"type":"value","data":{}}}
        ]));
        assert_eq!(text_status(&cleared, &account), Some(None));
        assert_eq!(
            text_status(&response(serde_json::json!([])), &account),
            None
        );
    }

    #[test]
    fn about_write_requires_matching_readback() {
        assert_eq!(
            about_write_result(Some("new"), Some(Some("new"))).status,
            "ok"
        );
        assert_eq!(about_write_result(None, Some(None)).status, "ok");
        assert_eq!(
            about_write_result(Some("new"), Some(Some("old"))).status,
            "sync_pending"
        );
        assert_eq!(about_write_result(None, None).status, "sync_pending");
    }

    #[test]
    fn own_photo_preview_fallback_is_limited_to_missing_or_unsupported_images() {
        assert!(can_try_preview(&Ok(ProfilePictureLookup::NotFound)));
        assert!(!can_try_preview(&Ok(ProfilePictureLookup::NotAuthorized)));
        assert!(!can_try_preview(&Err(ContactError::Iq(IqError::Timeout))));
        let picture_error = |error| Err(ContactError::Iq(IqError::ParseError(Box::new(error))));
        assert!(can_try_preview(&picture_error(
            ProfilePictureError::NotAllowed
        )));
        assert!(!can_try_preview(&picture_error(
            ProfilePictureError::ServerError
        )));
        for code in ["401", "403", "429"] {
            assert!(!can_try_preview(&picture_error(
                ProfilePictureError::Remote {
                    code: code.into(),
                    text: String::new(),
                }
            )));
        }
    }

    #[test]
    fn profile_picture_errors_are_actionable_without_exposing_protocol_details() {
        let disconnected = profile_picture_error(ProfileError::Iq(IqError::NotConnected));
        assert!(disconnected.to_string().contains("Reconnect"));
        let timeout = profile_picture_error(ProfileError::Iq(IqError::Timeout));
        assert!(timeout.to_string().contains("Refresh"));
        let unexpected = profile_picture_error(ProfileError::InvalidArgument("private".into()));
        assert!(!unexpected.to_string().contains("private"));
    }

    #[test]
    fn profile_picture_urls_must_be_https_and_free_of_control_characters() {
        for url in ["http://example.test/photo", "https://example.test/\nphoto"] {
            let picture = whatsapp_rust::ProfilePicture {
                id: "1".into(),
                url: url.into(),
                direct_path: None,
                hash: None,
            };
            let avatar = picture_result(Ok(ProfilePictureLookup::Found(picture)));
            assert_eq!(avatar.status, "unavailable");
            assert!(avatar.url.is_none());
        }
        assert_eq!(
            picture_result(Ok(ProfilePictureLookup::NotAuthorized)).status,
            "not_authorized"
        );
    }

    #[test]
    fn valid_contact_mutations_are_bounded_and_direct() {
        assert_eq!(contact_name("  Example  ").unwrap(), "Example");
        assert!(contact_name("").is_err());
        assert!(contact_name("example\nname").is_err());
        assert!(contact_name(&"x".repeat(257)).is_err());
        let pn = parse_recipient("+12025550123").unwrap();
        let lid = parse_recipient("12345@lid").unwrap();
        let group = parse_recipient("12345@g.us").unwrap();
        assert!(valid_direct_contact(&pn, true));
        assert!(!valid_direct_contact(&lid, true));
        assert!(valid_direct_contact(&lid, false));
        assert!(!valid_direct_contact(&group, false));
    }

    #[test]
    fn category_typeahead_uses_bounded_query_and_preserves_result_order() {
        assert!(category_query("", None).is_err());
        assert!(category_query("valid", Some("en/US")).is_err());
        let variables = category_query("  Shop  ", Some("he-IL")).unwrap();
        let encoded = serde_json::to_value(variables).unwrap();
        assert_eq!(encoded["query_params"]["query"], "Shop");
        assert_eq!(encoded["query_params"]["locale"], "he_IL");
        assert!(encoded["query_params"].get("operation").is_none());
        let result = decode_business_categories(serde_json::json!({
            "whatsapp_catkit_typeahead_proxy": {"categories": [
                {"id":"2", "display_name":"Shop"},
                {"id":"1", "display_name":"Retail"},
                {"id":"2", "display_name":"Shop"},
                {"id":"3"}
            ]}
        }))
        .unwrap();
        assert_eq!(result.categories.len(), 2);
        assert_eq!(result.categories[0].id, "2");
        assert_eq!(result.categories[1].name, "Retail");
        assert!(decode_business_categories(serde_json::json!({})).is_err());
    }

    #[test]
    fn catalog_paging_limits_are_bounded() {
        assert_eq!(catalog_limit(None, None).unwrap(), 20);
        assert_eq!(catalog_limit(Some(50), Some("next")).unwrap(), 50);
        assert!(catalog_limit(Some(0), None).is_err());
        assert!(catalog_limit(Some(51), None).is_err());
        assert!(catalog_limit(None, Some("")).is_err());
    }

    #[test]
    fn business_profile_rejects_unsupported_name_changes_before_any_write() {
        for field in ["name", "business_name", "display_name"] {
            let mut input = serde_json::json!({"description": "Updated"});
            input[field] = serde_json::json!("Marty");
            assert!(serde_json::from_value::<BusinessProfileInput>(input).is_err());
        }
    }

    #[test]
    fn business_profile_delta_validates_before_network_access() {
        assert!(profile_update(BusinessProfileInput::default()).is_err());
        assert!(
            profile_update(BusinessProfileInput {
                websites: Some(vec![
                    "https://one.example".into(),
                    "https://two.example".into(),
                    "https://three.example".into()
                ]),
                ..Default::default()
            })
            .is_err()
        );
        let update = profile_update(BusinessProfileInput {
            description: Some(String::new()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(update.description.as_deref(), Some(""));
        assert!(update.address.is_none());
        let invalid_hours = BusinessHoursInput {
            timezone: None,
            note: None,
            config: vec![BusinessHourEntry {
                day_of_week: "mon".into(),
                mode: "open_24h".into(),
                open_time: Some(540),
                close_time: Some(1020),
            }],
        };
        assert!(validate_hours(invalid_hours).is_err());
    }
}
