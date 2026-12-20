//! Account-level WhatsApp operations using the linked-device SDK.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use whatsapp_rust::prelude::Client;
use whatsapp_rust::wacore::iq::business::BusinessProfileUpdateSpec;
use whatsapp_rust::{
    BusinessHourMode, BusinessHoursConfig, BusinessHoursUpdate, BusinessProfileUpdate,
    CatalogOptions, ChatLabelsSyncState, CollectionOptions, DayOfWeek, Jid, Product,
    ProfilePictureLookup, ProfilePictureRequest, ProfilePictureTarget, ProfilePictureType,
    PushNameOutcome, TextStatusExpiry,
};

use crate::transport::{ErrorKind, TransportError, TransportManager, parse_recipient};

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
    pub name: String,
    pub about: Option<String>,
    pub about_status: String,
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
    Ok(ChatAvatar {
        url,
        status: status.into(),
    })
}

/// Locally stored display name plus online profile information. Network or
/// privacy limitations are reported independently so a missing value isn't
/// confused with an empty profile field.
pub async fn get_profile(manager: &TransportManager, id: &str) -> Result<AccountProfile> {
    let client = manager.client_for(id).await?;
    let jid = own_jid(&client)?;
    let contacts = client.contacts();
    let pictures = client.pictures();
    let requested = [jid.clone()];
    let (info, picture) = tokio::join!(
        contacts.get_user_info(&requested),
        pictures.lookup(ProfilePictureRequest::new(
            ProfilePictureTarget::Contact(&jid),
            ProfilePictureType::Full,
        )),
    );
    let info = info.ok().and_then(|mut values| {
        values.remove(&jid).or_else(|| {
            (values.len() == 1)
                .then(|| values.into_values().next())
                .flatten()
        })
    });
    let (about, about_status, is_business) = match info {
        Some(info) => (
            info.status,
            if info.status_error.is_some() {
                "unavailable"
            } else {
                "available"
            },
            if info.business_error.is_none() {
                Some(info.is_business)
            } else {
                None
            },
        ),
        None => (None, "unavailable", None),
    };
    let (picture_url, picture_status) = match picture {
        Ok(ProfilePictureLookup::Found(picture)) if picture.url.starts_with("https://") => {
            (Some(picture.url), "available")
        }
        Ok(ProfilePictureLookup::NotFound) => (None, "not_found"),
        Ok(ProfilePictureLookup::NotAuthorized) => (None, "not_authorized"),
        Ok(ProfilePictureLookup::Unchanged) => (None, "unchanged"),
        _ => (None, "unavailable"),
    };
    Ok(AccountProfile {
        jid: jid.to_string(),
        name: client.push_name(),
        about,
        about_status: about_status.into(),
        picture_url,
        picture_status: picture_status.into(),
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
        return Err(invalid("Profile name must contain 1–256 bytes"));
    }
    let client = manager.client_for(id).await?;
    let outcome = client
        .profile()
        .set_push_name(name)
        .await
        .map_err(|_| unavailable("WhatsApp could not update the profile name"))?;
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
    let client = manager.client_for(id).await?;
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
    Ok(success())
}

pub async fn set_profile_picture(
    manager: &TransportManager,
    id: &str,
    data: Vec<u8>,
) -> Result<OperationResult> {
    // The SDK takes JPEG bytes directly and does not validate or resize them.
    // Reject oversized or non-JPEG payloads before accessing the account.
    if data.len() < 4
        || data.len() > MAX_PROFILE_JPEG_BYTES
        || !data.starts_with(&[0xff, 0xd8])
        || !data.ends_with(&[0xff, 0xd9])
    {
        return Err(invalid("Provide a JPEG profile picture up to 5 MiB"));
    }
    let client = manager.client_for(id).await?;
    client
        .profile()
        .set_profile_picture(data)
        .await
        .map_err(|_| unavailable("WhatsApp could not update the profile picture"))?;
    Ok(success())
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
        .map_err(|_| unavailable("WhatsApp could not remove the profile picture"))?;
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
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct KnownContacts {
    pub source: &'static str,
    pub contacts: Vec<KnownContactEntry>,
}

pub async fn list_known_contacts(manager: &TransportManager, id: &str) -> Result<KnownContacts> {
    let contacts = manager
        .list_chat_heads(id)
        .await?
        .into_iter()
        .filter_map(|head| {
            let jid = parse_recipient(&head.chat).ok()?;
            if !jid.is_pn() && !jid.is_lid() {
                return None;
            }
            Some(KnownContactEntry {
                jid: jid.to_string(),
                last_message_at: head.timestamp,
            })
        })
        .collect();
    Ok(KnownContacts {
        source: "recorded_chats",
        contacts,
    })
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
                .filter(|url| url.starts_with("https://"))
                .cloned()
        });
        Self {
            id: product.id,
            name: product.name,
            description: product.description,
            retailer_id: product.retailer_id,
            price_amount_1000: product.price.as_ref().map(|price| price.amount_1000),
            currency: product.price.and_then(|price| price.currency),
            image_url,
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

pub async fn list_catalog(
    manager: &TransportManager,
    id: &str,
    after: Option<&str>,
    limit: Option<u32>,
) -> Result<CatalogPage> {
    let limit = catalog_limit(limit, after)?;
    let client = manager.client_for(id).await?;
    let jid = own_jid(&client)?;
    let mut options = CatalogOptions::default().with_limit(limit);
    if let Some(after) = after {
        options = options.with_after(after);
    }
    let page = client
        .business()
        .get_catalog(&jid, &options)
        .await
        .map_err(|_| unavailable("WhatsApp business catalog is unavailable for this account"))?;
    Ok(CatalogPage {
        products: page.products.into_iter().map(Into::into).collect(),
        after_cursor: page.after_cursor,
        before_cursor: page.before_cursor,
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
    let client = manager.client_for(id).await?;
    let jid = own_jid(&client)?;
    let mut options = CollectionOptions::default()
        .with_collection_limit(limit)
        .with_item_limit(COLLECTION_ITEM_LIMIT);
    if let Some(after) = after {
        options = options.with_after(after);
    }
    let page = client
        .business()
        .get_collections(&jid, &options)
        .await
        .map_err(|_| {
            unavailable("WhatsApp business collections are unavailable for this account")
        })?;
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
    fn catalog_paging_limits_are_bounded() {
        assert_eq!(catalog_limit(None, None).unwrap(), 20);
        assert_eq!(catalog_limit(Some(50), Some("next")).unwrap(), 50);
        assert!(catalog_limit(Some(0), None).is_err());
        assert!(catalog_limit(Some(51), None).is_err());
        assert!(catalog_limit(None, Some("")).is_err());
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
