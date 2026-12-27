use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ApiError, AppState, SessionView, account, groups, operations, settings};
use crate::transport::{ErrorKind, TransportError};

const MAX_IMAGE_JSON_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Serialize, JsonSchema)]
pub struct SettingsView {
    pub instance_name: String,
    pub public_url: Option<String>,
    pub bind_address: String,
    pub preferred_bind_address: Option<String>,
    pub default_country: Option<String>,
    pub bind_overridden: bool,
    pub restart_required: bool,
    pub mcp_url: String,
    pub version: &'static str,
}

impl AppState {
    pub async fn settings_view(&self) -> SettingsView {
        let settings = self.settings.snapshot().await;
        let endpoint = self.bind_address.parse::<std::net::SocketAddr>().ok();
        let port = endpoint.map_or(18093, |address| address.port());
        let host = if endpoint.is_some_and(|address| address.is_ipv6()) {
            "[::1]"
        } else {
            "127.0.0.1"
        };
        let preferred = settings
            .preferred_bind_address
            .as_deref()
            .unwrap_or(super::HTTP_ADDRESS);
        let restart_required = !self.bind_overridden && preferred != self.bind_address;
        SettingsView {
            instance_name: settings.instance_name,
            public_url: settings.public_url,
            bind_address: self.bind_address.clone(),
            preferred_bind_address: settings.preferred_bind_address,
            default_country: settings.default_country,
            bind_overridden: self.bind_overridden,
            restart_required,
            mcp_url: format!("http://{host}:{port}/mcp"),
            version: env!("CARGO_PKG_VERSION"),
        }
    }

    pub async fn update_settings(
        &self,
        input: settings::UpdateSettings,
    ) -> Result<SettingsView, ApiError> {
        self.settings.update(input).await?;
        Ok(self.settings_view().await)
    }

    pub async fn rename(&self, id: &str, name: &str) -> Result<SessionView, ApiError> {
        let info = self.transport.get_status(id).await?;
        self.settings.rename_session(id, name).await?;
        Ok(self.session_view(info).await)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct NameInput {
    pub name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AboutInput {
    pub about: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PictureInput {
    pub jpeg_base64: String,
}

impl PictureInput {
    pub fn decode(self) -> Result<Vec<u8>, TransportError> {
        if self.jpeg_base64.len() > 7 * 1024 * 1024 {
            return Err(TransportError::new(
                ErrorKind::InvalidInput,
                "Profile picture exceeds the 5 MiB limit",
            ));
        }
        STANDARD.decode(self.jpeg_base64).map_err(|_| {
            TransportError::new(
                ErrorKind::InvalidInput,
                "Profile picture must be base64-encoded JPEG",
            )
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PageQuery {
    pub after: Option<String>,
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RecipientQuery {
    pub recipient: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct BusinessCategoryQuery {
    pub query: String,
    pub locale: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LabelAssignment {
    pub chat: String,
    pub assigned: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GroupSubjectInput {
    pub subject: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GroupDescriptionInput {
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GroupParticipantsInput {
    pub action: groups::GroupParticipantAction,
    pub participants: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GroupJoinInput {
    pub invite: String,
}

async fn get_settings(State(state): State<AppState>) -> Json<SettingsView> {
    Json(state.settings_view().await)
}

async fn update_settings(
    State(state): State<AppState>,
    Json(input): Json<settings::UpdateSettings>,
) -> Result<Json<SettingsView>, ApiError> {
    Ok(Json(state.update_settings(input).await?))
}

async fn rename(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<NameInput>,
) -> Result<Json<SessionView>, ApiError> {
    Ok(Json(state.rename(&id, &input.name).await?))
}

async fn get_profile(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<account::AccountProfile>, ApiError> {
    Ok(Json(account::get_profile(&state.transport, &id).await?))
}

async fn set_name(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<NameInput>,
) -> Result<Json<account::OperationResult>, ApiError> {
    Ok(Json(
        account::set_profile_name(&state.transport, &id, &input.name).await?,
    ))
}

async fn set_about(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<AboutInput>,
) -> Result<Json<account::OperationResult>, ApiError> {
    Ok(Json(
        account::set_profile_about(&state.transport, &id, input.about.as_deref()).await?,
    ))
}

async fn set_picture(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<PictureInput>,
) -> Result<Json<account::OperationResult>, ApiError> {
    Ok(Json(
        account::set_profile_picture(&state.transport, &id, input.decode()?).await?,
    ))
}

async fn remove_picture(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<account::OperationResult>, ApiError> {
    Ok(Json(
        account::remove_profile_picture(&state.transport, &id).await?,
    ))
}

async fn list_groups(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<account::GroupList>, ApiError> {
    Ok(Json(account::list_groups(&state.transport, &id).await?))
}

async fn create_group(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<groups::GroupCreateInput>,
) -> Result<Json<groups::GroupDetails>, ApiError> {
    Ok(Json(
        groups::create_group(&state.transport, &id, input).await?,
    ))
}

async fn get_group(
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
) -> Result<Json<groups::GroupDetails>, ApiError> {
    Ok(Json(
        groups::get_group(&state.transport, &id, &group).await?,
    ))
}

async fn set_group_subject(
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
    Json(input): Json<GroupSubjectInput>,
) -> Result<Json<groups::GroupOperation>, ApiError> {
    Ok(Json(
        groups::set_group_subject(&state.transport, &id, &group, &input.subject).await?,
    ))
}

async fn set_group_description(
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
    Json(input): Json<GroupDescriptionInput>,
) -> Result<Json<groups::GroupOperation>, ApiError> {
    Ok(Json(
        groups::set_group_description(&state.transport, &id, &group, input.description.as_deref())
            .await?,
    ))
}

async fn change_group_participants(
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
    Json(input): Json<GroupParticipantsInput>,
) -> Result<Json<groups::GroupParticipantChanges>, ApiError> {
    Ok(Json(
        groups::change_group_participants(
            &state.transport,
            &id,
            &group,
            input.action,
            input.participants,
        )
        .await?,
    ))
}

async fn leave_group(
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
) -> Result<Json<groups::GroupOperation>, ApiError> {
    Ok(Json(
        groups::leave_group(&state.transport, &id, &group).await?,
    ))
}

async fn get_group_invite(
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
) -> Result<Json<groups::GroupInvite>, ApiError> {
    Ok(Json(
        groups::get_group_invite(&state.transport, &id, &group, false).await?,
    ))
}

async fn reset_group_invite(
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
) -> Result<Json<groups::GroupInvite>, ApiError> {
    Ok(Json(
        groups::get_group_invite(&state.transport, &id, &group, true).await?,
    ))
}

async fn set_group_setting(
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
    Json(input): Json<groups::GroupSettingInput>,
) -> Result<Json<groups::GroupOperation>, ApiError> {
    Ok(Json(
        groups::set_group_setting(&state.transport, &id, &group, input).await?,
    ))
}

async fn list_membership_requests(
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
) -> Result<Json<groups::GroupMembershipRequests>, ApiError> {
    Ok(Json(
        groups::list_membership_requests(&state.transport, &id, &group).await?,
    ))
}

async fn resolve_membership_requests(
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
    Json(input): Json<groups::GroupMembershipInput>,
) -> Result<Json<groups::GroupParticipantChanges>, ApiError> {
    Ok(Json(
        groups::resolve_membership_requests(&state.transport, &id, &group, input).await?,
    ))
}

async fn join_group(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<GroupJoinInput>,
) -> Result<Json<groups::GroupJoinResult>, ApiError> {
    Ok(Json(
        groups::join_group(&state.transport, &id, &input.invite).await?,
    ))
}

async fn set_group_picture(
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
    Json(input): Json<PictureInput>,
) -> Result<Json<groups::GroupOperation>, ApiError> {
    Ok(Json(
        groups::set_group_picture(&state.transport, &id, &group, input.decode()?).await?,
    ))
}

async fn remove_group_picture(
    State(state): State<AppState>,
    Path((id, group)): Path<(String, String)>,
) -> Result<Json<groups::GroupOperation>, ApiError> {
    Ok(Json(
        groups::remove_group_picture(&state.transport, &id, &group).await?,
    ))
}

async fn list_catalog(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Json<account::CatalogPage>, ApiError> {
    Ok(Json(
        account::list_catalog(&state.transport, &id, query.after.as_deref(), query.limit).await?,
    ))
}

async fn create_catalog_product(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<account::CatalogProductInput>,
) -> Result<Json<account::CatalogProduct>, ApiError> {
    Ok(Json(
        account::create_catalog_product(&state.transport, &id, input).await?,
    ))
}

async fn verify_catalog_authorization(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<account::CatalogAuthorization>, ApiError> {
    Ok(Json(
        account::verify_catalog_authorization(&state.transport, &id).await?,
    ))
}

async fn update_catalog_product(
    State(state): State<AppState>,
    Path((id, product)): Path<(String, String)>,
    Json(input): Json<account::CatalogProductInput>,
) -> Result<Json<account::CatalogProduct>, ApiError> {
    Ok(Json(
        account::update_catalog_product(&state.transport, &id, &product, input).await?,
    ))
}

async fn delete_catalog_product(
    State(state): State<AppState>,
    Path((id, product)): Path<(String, String)>,
) -> Result<Json<account::CatalogDeleteResult>, ApiError> {
    Ok(Json(
        account::delete_catalog_product(&state.transport, &id, &product).await?,
    ))
}

async fn list_collections(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Json<account::CollectionsPage>, ApiError> {
    Ok(Json(
        account::list_collections(&state.transport, &id, query.after.as_deref(), query.limit)
            .await?,
    ))
}

async fn get_business_profile(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<account::BusinessProfileView>, ApiError> {
    Ok(Json(
        account::get_business_profile(&state.transport, &id).await?,
    ))
}

async fn search_business_categories(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<BusinessCategoryQuery>,
) -> Result<Json<account::BusinessCategorySearch>, ApiError> {
    Ok(Json(
        account::search_business_categories(
            &state.transport,
            &id,
            &query.query,
            query.locale.as_deref(),
        )
        .await?,
    ))
}

async fn update_business_profile(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<account::BusinessProfileInput>,
) -> Result<Json<account::OperationResult>, ApiError> {
    Ok(Json(
        account::update_business_profile(&state.transport, &id, input).await?,
    ))
}

async fn list_contacts(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<account::KnownContacts>, ApiError> {
    Ok(Json(
        account::list_known_contacts(&state.transport, &id).await?,
    ))
}

async fn get_chat_avatar(
    State(state): State<AppState>,
    Path((id, chat)): Path<(String, String)>,
) -> Result<Json<account::ChatAvatar>, ApiError> {
    Ok(Json(
        account::get_chat_avatar(&state.transport, &id, &chat).await?,
    ))
}

async fn lookup_contact(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<RecipientQuery>,
) -> Result<Json<account::ContactView>, ApiError> {
    Ok(Json(
        account::lookup_contact(&state.transport, &id, &query.recipient).await?,
    ))
}

async fn save_contact(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<account::ContactSaveInput>,
) -> Result<Json<account::OperationResult>, ApiError> {
    Ok(Json(
        account::save_contact(&state.transport, &id, input).await?,
    ))
}

async fn remove_contact(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<RecipientQuery>,
) -> Result<Json<account::OperationResult>, ApiError> {
    Ok(Json(
        account::remove_contact(&state.transport, &id, &input.recipient).await?,
    ))
}

async fn get_blocklist(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<account::BlocklistView>, ApiError> {
    Ok(Json(account::get_blocklist(&state.transport, &id).await?))
}

async fn sync_contacts(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<account::OperationResult>, ApiError> {
    Ok(Json(account::sync_contacts(&state.transport, &id).await?))
}

async fn block_contact(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<RecipientQuery>,
) -> Result<Json<account::OperationResult>, ApiError> {
    Ok(Json(
        account::set_contact_blocked(&state.transport, &id, &input.recipient, true).await?,
    ))
}

async fn unblock_contact(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<RecipientQuery>,
) -> Result<Json<account::OperationResult>, ApiError> {
    Ok(Json(
        account::set_contact_blocked(&state.transport, &id, &input.recipient, false).await?,
    ))
}

async fn list_labels(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<account::LabelsView>, ApiError> {
    Ok(Json(account::list_labels(&state.transport, &id).await?))
}

async fn create_label(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<operations::LabelCreate>,
) -> Result<Json<operations::LabelMutation>, ApiError> {
    Ok(Json(
        operations::create_label(&state.transport, &id, input).await?,
    ))
}

async fn update_label(
    State(state): State<AppState>,
    Path((id, label_id)): Path<(String, String)>,
    Json(input): Json<operations::LabelUpdate>,
) -> Result<Json<operations::LabelMutation>, ApiError> {
    Ok(Json(
        operations::update_label(&state.transport, &id, &label_id, input).await?,
    ))
}

async fn delete_label(
    State(state): State<AppState>,
    Path((id, label_id)): Path<(String, String)>,
) -> Result<Json<operations::LabelMutation>, ApiError> {
    Ok(Json(
        operations::delete_label(&state.transport, &id, &label_id).await?,
    ))
}

async fn assign_label(
    State(state): State<AppState>,
    Path((id, label_id)): Path<(String, String)>,
    Json(input): Json<LabelAssignment>,
) -> Result<Json<operations::LabelMutation>, ApiError> {
    Ok(Json(
        operations::assign_label(
            &state.transport,
            &id,
            &label_id,
            &input.chat,
            input.assigned,
        )
        .await?,
    ))
}

async fn get_privacy(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<operations::PrivacyView>, ApiError> {
    Ok(Json(operations::get_privacy(&state.transport, &id).await?))
}

async fn set_privacy(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<operations::PrivacyInput>,
) -> Result<Json<operations::OperationResult>, ApiError> {
    Ok(Json(
        operations::set_privacy(&state.transport, &id, input).await?,
    ))
}

async fn set_default_disappearing(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<operations::DisappearingInput>,
) -> Result<Json<operations::OperationResult>, ApiError> {
    Ok(Json(
        operations::set_default_disappearing(&state.transport, &id, input).await?,
    ))
}

async fn chat_action(
    State(state): State<AppState>,
    Path((id, chat)): Path<(String, String)>,
    Json(input): Json<operations::ChatActionInput>,
) -> Result<Json<operations::OperationResult>, ApiError> {
    Ok(Json(
        operations::chat_action(&state.transport, &id, &chat, input).await?,
    ))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/settings", get(get_settings).post(update_settings))
        .route("/api/v1/sessions/{id}/rename", post(rename))
        .route("/api/v1/sessions/{id}/profile", get(get_profile))
        .route("/api/v1/sessions/{id}/profile/name", post(set_name))
        .route("/api/v1/sessions/{id}/profile/about", post(set_about))
        .route(
            "/api/v1/sessions/{id}/profile/picture",
            post(set_picture).layer(DefaultBodyLimit::max(MAX_IMAGE_JSON_BYTES)),
        )
        .route(
            "/api/v1/sessions/{id}/profile/picture/remove",
            post(remove_picture),
        )
        .route(
            "/api/v1/sessions/{id}/groups",
            get(list_groups).post(create_group),
        )
        .route("/api/v1/sessions/{id}/groups/{group}", get(get_group))
        .route("/api/v1/sessions/{id}/groups/join", post(join_group))
        .route(
            "/api/v1/sessions/{id}/groups/{group}/settings",
            post(set_group_setting),
        )
        .route(
            "/api/v1/sessions/{id}/groups/{group}/membership-requests",
            get(list_membership_requests).post(resolve_membership_requests),
        )
        .route(
            "/api/v1/sessions/{id}/groups/{group}/picture",
            post(set_group_picture).layer(DefaultBodyLimit::max(MAX_IMAGE_JSON_BYTES)),
        )
        .route(
            "/api/v1/sessions/{id}/groups/{group}/picture/remove",
            post(remove_group_picture),
        )
        .route(
            "/api/v1/sessions/{id}/groups/{group}/subject",
            post(set_group_subject),
        )
        .route(
            "/api/v1/sessions/{id}/groups/{group}/description",
            post(set_group_description),
        )
        .route(
            "/api/v1/sessions/{id}/groups/{group}/participants",
            post(change_group_participants),
        )
        .route(
            "/api/v1/sessions/{id}/groups/{group}/leave",
            post(leave_group),
        )
        .route(
            "/api/v1/sessions/{id}/groups/{group}/invite",
            get(get_group_invite),
        )
        .route(
            "/api/v1/sessions/{id}/groups/{group}/invite/reset",
            post(reset_group_invite),
        )
        .route("/api/v1/sessions/{id}/business/catalog", get(list_catalog))
        .route(
            "/api/v1/sessions/{id}/business/catalog/authorization",
            get(verify_catalog_authorization),
        )
        .route(
            "/api/v1/sessions/{id}/business/catalog/products",
            post(create_catalog_product).layer(DefaultBodyLimit::max(MAX_IMAGE_JSON_BYTES)),
        )
        .route(
            "/api/v1/sessions/{id}/business/catalog/products/{product}/update",
            post(update_catalog_product).layer(DefaultBodyLimit::max(MAX_IMAGE_JSON_BYTES)),
        )
        .route(
            "/api/v1/sessions/{id}/business/catalog/products/{product}/delete",
            post(delete_catalog_product),
        )
        .route(
            "/api/v1/sessions/{id}/business/collections",
            get(list_collections),
        )
        .route(
            "/api/v1/sessions/{id}/business/profile",
            get(get_business_profile).post(update_business_profile),
        )
        .route(
            "/api/v1/sessions/{id}/business/categories",
            get(search_business_categories),
        )
        .route("/api/v1/sessions/{id}/contacts", get(list_contacts))
        .route(
            "/api/v1/sessions/{id}/chats/{chat}/avatar",
            get(get_chat_avatar),
        )
        .route("/api/v1/sessions/{id}/contacts/lookup", get(lookup_contact))
        .route("/api/v1/sessions/{id}/contacts/save", post(save_contact))
        .route("/api/v1/sessions/{id}/contacts/sync", post(sync_contacts))
        .route(
            "/api/v1/sessions/{id}/contacts/remove",
            post(remove_contact),
        )
        .route(
            "/api/v1/sessions/{id}/contacts/blocklist",
            get(get_blocklist),
        )
        .route("/api/v1/sessions/{id}/contacts/block", post(block_contact))
        .route(
            "/api/v1/sessions/{id}/contacts/unblock",
            post(unblock_contact),
        )
        .route("/api/v1/sessions/{id}/labels", get(list_labels))
        .route("/api/v1/sessions/{id}/labels/create", post(create_label))
        .route(
            "/api/v1/sessions/{id}/labels/{label_id}/update",
            post(update_label),
        )
        .route(
            "/api/v1/sessions/{id}/labels/{label_id}/delete",
            post(delete_label),
        )
        .route(
            "/api/v1/sessions/{id}/labels/{label_id}/assign",
            post(assign_label),
        )
        .route(
            "/api/v1/sessions/{id}/privacy",
            get(get_privacy).post(set_privacy),
        )
        .route(
            "/api/v1/sessions/{id}/privacy/disappearing",
            post(set_default_disappearing),
        )
        .route(
            "/api/v1/sessions/{id}/chats/{chat}/actions",
            post(chat_action),
        )
}
