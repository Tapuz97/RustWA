//! Group administration through the pinned linked-device SDK.

use std::collections::HashSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use whatsapp_rust::{
    GroupCreateOptions, GroupDescription, GroupError, GroupMetadata, GroupParticipantOptions,
    GroupSubject, Jid, JoinGroupResult, MemberAddMode, MemberLinkMode, MemberShareHistoryMode,
    MembershipApprovalMode, ParticipantChangeResponse, PreviousDescription,
};

use crate::transport::{ErrorKind, TransportError, TransportManager, parse_recipient};

type Result<T> = std::result::Result<T, TransportError>;

const MAX_PARTICIPANTS_PER_REQUEST: usize = 50;
const INVITE_PREFIX: &str = "https://chat.whatsapp.com/";

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct GroupOperation {
    pub status: &'static str,
}

fn success() -> GroupOperation {
    GroupOperation { status: "ok" }
}

fn invalid(message: &'static str) -> TransportError {
    TransportError::new(ErrorKind::InvalidInput, message)
}

fn group_error(error: GroupError, message: &'static str) -> TransportError {
    match error {
        GroupError::DescriptionConflict => TransportError::new(
            ErrorKind::Conflict,
            "The group description changed during this update; refresh and try again",
        ),
        GroupError::InvalidRequest(_) => invalid("Invalid group request"),
        _ => TransportError::new(ErrorKind::Unavailable, message),
    }
}

fn group_jid(group: &str) -> Result<Jid> {
    let jid = parse_recipient(group)?;
    if !jid.to_string().ends_with("@g.us") {
        return Err(invalid("Provide a group WhatsApp JID ending in @g.us"));
    }
    Ok(jid)
}

fn participant_jids(participants: Vec<String>, allow_empty: bool) -> Result<Vec<Jid>> {
    if (!allow_empty && participants.is_empty())
        || participants.len() > MAX_PARTICIPANTS_PER_REQUEST
    {
        return Err(invalid(
            "Provide up to 50 participants, with at least one for membership changes",
        ));
    }
    let mut seen = HashSet::new();
    participants
        .into_iter()
        .map(|participant| {
            let jid = parse_recipient(&participant)?;
            if !jid.is_pn() && !jid.is_lid() {
                return Err(invalid(
                    "Each participant must be a direct WhatsApp address",
                ));
            }
            if !seen.insert(jid.clone()) {
                return Err(invalid("Participant list contains a duplicate address"));
            }
            Ok(jid)
        })
        .collect()
}

fn validated_subject(subject: &str) -> Result<GroupSubject> {
    let subject = subject.trim();
    if subject.is_empty() {
        return Err(invalid("Group subject must not be empty"));
    }
    GroupSubject::new(subject)
        .map_err(|_| invalid("Group subject must contain at most 100 characters"))
}

fn validated_description(description: Option<&str>) -> Result<Option<GroupDescription>> {
    description
        .filter(|text| !text.trim().is_empty())
        .map(|text| {
            GroupDescription::new(text)
                .map_err(|_| invalid("Group description must contain at most 2048 characters"))
        })
        .transpose()
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct GroupMember {
    pub jid: String,
    pub phone_number: Option<String>,
    pub lid: Option<String>,
    pub username: Option<String>,
    pub role: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct GroupDetails {
    pub id: String,
    pub subject: Option<String>,
    pub description: Option<String>,
    /// Server-reported count, which may exceed the returned participant list.
    pub participant_count: Option<u32>,
    pub creation_time: Option<u64>,
    pub creator: Option<String>,
    pub locked: bool,
    pub announcement: bool,
    pub membership_approval: bool,
    pub ephemeral_duration: Option<u32>,
    pub member_add_mode: Option<String>,
    pub member_link_mode: Option<String>,
    pub member_share_history_mode: Option<String>,
    pub no_frequently_forwarded: bool,
    pub allow_admin_reports: bool,
    pub group_history: bool,
    pub limit_sharing: bool,
    pub participants: Vec<GroupMember>,
}

impl From<GroupMetadata> for GroupDetails {
    fn from(group: GroupMetadata) -> Self {
        Self {
            id: group.id.to_string(),
            subject: group.subject,
            description: group.description,
            participant_count: group.participant_count,
            creation_time: group.creation_time,
            creator: group.creator.map(|jid| jid.to_string()),
            locked: group.is_locked,
            announcement: group.is_announcement,
            membership_approval: group.membership_approval,
            ephemeral_duration: group.ephemeral.and_then(|settings| settings.expiration),
            member_add_mode: group.member_add_mode.map(|mode| mode.as_str().to_owned()),
            member_link_mode: group.member_link_mode.map(|mode| mode.as_str().to_owned()),
            member_share_history_mode: group
                .member_share_history_mode
                .map(|mode| mode.as_str().to_owned()),
            no_frequently_forwarded: group.no_frequently_forwarded,
            allow_admin_reports: group.allow_admin_reports,
            group_history: group.has_group_history,
            limit_sharing: group.is_limit_sharing_enabled,
            participants: group
                .participants
                .into_iter()
                .map(|member| GroupMember {
                    jid: member.jid.to_string(),
                    phone_number: member.phone_number.map(|jid| jid.to_string()),
                    lid: member.lid.map(|jid| jid.to_string()),
                    username: member.username.map(|username| username.to_string()),
                    role: member.participant_type.as_str().to_owned(),
                })
                .collect(),
        }
    }
}

pub async fn get_group(manager: &TransportManager, id: &str, group: &str) -> Result<GroupDetails> {
    let jid = group_jid(group)?;
    let client = manager.client_for(id).await?;
    client
        .groups()
        .fetch_metadata(&jid)
        .await
        .map(Into::into)
        .map_err(|error| group_error(error, "WhatsApp group metadata is unavailable"))
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct GroupCreateInput {
    pub subject: String,
    pub participants: Vec<String>,
    pub description: Option<String>,
}

pub async fn create_group(
    manager: &TransportManager,
    id: &str,
    input: GroupCreateInput,
) -> Result<GroupDetails> {
    let subject = validated_subject(&input.subject)?;
    let description = validated_description(input.description.as_deref())?;
    let participants = participant_jids(input.participants, true)?;
    let mut options = GroupCreateOptions::new(subject.into_string()).with_participants(
        participants
            .into_iter()
            .map(GroupParticipantOptions::new)
            .collect(),
    );
    options.description = description;
    let client = manager.client_for(id).await?;
    client
        .groups()
        .create_group(options)
        .await
        .map(|result| result.metadata.into())
        .map_err(|error| group_error(error, "WhatsApp could not create the group"))
}

pub async fn set_group_subject(
    manager: &TransportManager,
    id: &str,
    group: &str,
    subject: &str,
) -> Result<GroupOperation> {
    let jid = group_jid(group)?;
    let subject = validated_subject(subject)?;
    let client = manager.client_for(id).await?;
    client
        .groups()
        .set_subject(jid, subject)
        .await
        .map_err(|error| group_error(error, "WhatsApp could not update the group subject"))?;
    Ok(success())
}

pub async fn set_group_description(
    manager: &TransportManager,
    id: &str,
    group: &str,
    description: Option<&str>,
) -> Result<GroupOperation> {
    let jid = group_jid(group)?;
    let description = validated_description(description)?;
    let client = manager.client_for(id).await?;
    // Resolve the previous description token against the server before writing.
    client
        .groups()
        .set_description(jid, description, PreviousDescription::Resolve)
        .await
        .map_err(|error| group_error(error, "WhatsApp could not update the group description"))?;
    Ok(success())
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemberAddInput {
    AdminAdd,
    AllMemberAdd,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemberLinkInput {
    AdminLink,
    AllMemberLink,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemberShareHistoryInput {
    AdminShare,
    AllMemberShare,
}

/// Update one property per request, so a failed write cannot disguise partial success.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(tag = "setting", rename_all = "snake_case", deny_unknown_fields)]
pub enum GroupSettingInput {
    Locked { enabled: bool },
    Announcement { enabled: bool },
    MembershipApproval { enabled: bool },
    Ephemeral { duration: u32 },
    MemberAddMode { mode: MemberAddInput },
    MemberLinkMode { mode: MemberLinkInput },
    MemberShareHistoryMode { mode: MemberShareHistoryInput },
    NoFrequentlyForwarded { enabled: bool },
    AllowAdminReports { enabled: bool },
    GroupHistory { enabled: bool },
    LimitSharing { enabled: bool },
}

pub async fn set_group_setting(
    manager: &TransportManager,
    id: &str,
    group: &str,
    input: GroupSettingInput,
) -> Result<GroupOperation> {
    let jid = group_jid(group)?;
    if let GroupSettingInput::Ephemeral { duration } = input {
        crate::operations::validate_disappearing_duration(duration)?;
    }
    let client = manager.client_for(id).await?;
    let groups = client.groups();
    match input {
        GroupSettingInput::Locked { enabled } => groups.set_locked(jid, enabled).await,
        GroupSettingInput::Announcement { enabled } => groups.set_announce(jid, enabled).await,
        GroupSettingInput::MembershipApproval { enabled } => {
            groups
                .set_membership_approval(
                    jid,
                    if enabled {
                        MembershipApprovalMode::On
                    } else {
                        MembershipApprovalMode::Off
                    },
                )
                .await
        }
        GroupSettingInput::Ephemeral { duration } => groups.set_ephemeral(jid, duration).await,
        GroupSettingInput::MemberAddMode { mode } => {
            groups
                .set_member_add_mode(
                    jid,
                    match mode {
                        MemberAddInput::AdminAdd => MemberAddMode::AdminAdd,
                        MemberAddInput::AllMemberAdd => MemberAddMode::AllMemberAdd,
                    },
                )
                .await
        }
        GroupSettingInput::MemberLinkMode { mode } => {
            groups
                .set_member_link_mode(
                    &jid,
                    match mode {
                        MemberLinkInput::AdminLink => MemberLinkMode::AdminLink,
                        MemberLinkInput::AllMemberLink => MemberLinkMode::AllMemberLink,
                    },
                )
                .await
        }
        GroupSettingInput::MemberShareHistoryMode { mode } => {
            groups
                .set_member_share_history_mode(
                    &jid,
                    match mode {
                        MemberShareHistoryInput::AdminShare => MemberShareHistoryMode::AdminShare,
                        MemberShareHistoryInput::AllMemberShare => {
                            MemberShareHistoryMode::AllMemberShare
                        }
                    },
                )
                .await
        }
        GroupSettingInput::NoFrequentlyForwarded { enabled } => {
            groups.set_no_frequently_forwarded(jid, enabled).await
        }
        GroupSettingInput::AllowAdminReports { enabled } => {
            groups.set_allow_admin_reports(jid, enabled).await
        }
        GroupSettingInput::GroupHistory { enabled } => groups.set_group_history(jid, enabled).await,
        GroupSettingInput::LimitSharing { enabled } => {
            groups.set_limit_sharing(&jid, enabled).await
        }
    }
    .map_err(|error| group_error(error, "WhatsApp did not confirm the group setting update"))?;
    Ok(success())
}

pub async fn set_group_picture(
    manager: &TransportManager,
    id: &str,
    group: &str,
    data: Vec<u8>,
) -> Result<GroupOperation> {
    let jid = group_jid(group)?;
    crate::account::validate_profile_jpeg(&data)?;
    let client = manager.client_for(id).await?;
    client
        .groups()
        .set_profile_picture(jid, data)
        .await
        .map_err(|error| group_error(error, "WhatsApp could not update the group picture"))?;
    Ok(success())
}

pub async fn remove_group_picture(
    manager: &TransportManager,
    id: &str,
    group: &str,
) -> Result<GroupOperation> {
    let jid = group_jid(group)?;
    let client = manager.client_for(id).await?;
    client
        .groups()
        .remove_profile_picture(jid)
        .await
        .map_err(|error| group_error(error, "WhatsApp could not remove the group picture"))?;
    Ok(success())
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GroupParticipantAction {
    Add,
    Remove,
    Promote,
    Demote,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ParticipantResult {
    pub jid: String,
    pub ok: bool,
    pub status: Option<String>,
    /// Numeric server code only, never a raw SDK error or stanza.
    pub error_code: Option<String>,
    /// The server supplied a private invitation challenge. RustWA does not
    /// automatically invite that participant or disclose the invitation token.
    pub invite_required: bool,
}

impl From<ParticipantChangeResponse> for ParticipantResult {
    fn from(response: ParticipantChangeResponse) -> Self {
        Self {
            ok: response.is_ok(),
            jid: response.jid.to_string(),
            status: response.status.filter(|value| {
                value.len() <= 32
                    && !value.is_empty()
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            }),
            error_code: response.error.filter(|value| {
                !value.is_empty() && value.len() <= 6 && value.bytes().all(|b| b.is_ascii_digit())
            }),
            invite_required: response.add_request.is_some(),
        }
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct GroupParticipantChanges {
    pub participants: Vec<ParticipantResult>,
}

pub async fn change_group_participants(
    manager: &TransportManager,
    id: &str,
    group: &str,
    action: GroupParticipantAction,
    participants: Vec<String>,
) -> Result<GroupParticipantChanges> {
    let jid = group_jid(group)?;
    let participants = participant_jids(participants, false)?;
    let client = manager.client_for(id).await?;
    let groups = client.groups();
    let result = match action {
        GroupParticipantAction::Add => groups.add_participants(jid, &participants).await,
        GroupParticipantAction::Remove => groups.remove_participants(jid, &participants).await,
        GroupParticipantAction::Promote => groups.promote_participants(jid, &participants).await,
        GroupParticipantAction::Demote => groups.demote_participants(jid, &participants).await,
    }
    .map_err(|error| group_error(error, "WhatsApp could not change group participants"))?;
    Ok(GroupParticipantChanges {
        participants: result.into_iter().map(Into::into).collect(),
    })
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct GroupMembershipRequest {
    pub jid: String,
    pub request_time: Option<u64>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct GroupMembershipRequests {
    pub requests: Vec<GroupMembershipRequest>,
}

pub async fn list_membership_requests(
    manager: &TransportManager,
    id: &str,
    group: &str,
) -> Result<GroupMembershipRequests> {
    let jid = group_jid(group)?;
    let client = manager.client_for(id).await?;
    let requests = client
        .groups()
        .get_membership_requests(jid)
        .await
        .map_err(|error| {
            group_error(error, "WhatsApp group membership requests are unavailable")
        })?;
    Ok(GroupMembershipRequests {
        requests: requests
            .into_iter()
            .map(|request| GroupMembershipRequest {
                jid: request.jid.to_string(),
                request_time: request.request_time,
            })
            .collect(),
    })
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GroupMembershipAction {
    Approve,
    Reject,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupMembershipInput {
    pub action: GroupMembershipAction,
    pub participants: Vec<String>,
}

pub async fn resolve_membership_requests(
    manager: &TransportManager,
    id: &str,
    group: &str,
    input: GroupMembershipInput,
) -> Result<GroupParticipantChanges> {
    let jid = group_jid(group)?;
    let participants = participant_jids(input.participants, false)?;
    let client = manager.client_for(id).await?;
    let groups = client.groups();
    let result = match input.action {
        GroupMembershipAction::Approve => {
            groups.approve_membership_requests(jid, &participants).await
        }
        GroupMembershipAction::Reject => {
            groups.reject_membership_requests(jid, &participants).await
        }
    }
    .map_err(|error| group_error(error, "WhatsApp could not resolve membership requests"))?;
    Ok(GroupParticipantChanges {
        participants: result.into_iter().map(Into::into).collect(),
    })
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct GroupJoinResult {
    pub id: String,
    pub status: &'static str,
}

fn invite_code(invite: &str) -> Result<&str> {
    let invite = invite.trim();
    let code = match invite.strip_prefix(INVITE_PREFIX) {
        Some(path) => path
            .strip_prefix("invite/")
            .unwrap_or(path)
            .split('?')
            .next()
            .unwrap_or("")
            .trim_end_matches('/'),
        None => invite,
    };
    if code.is_empty()
        || code.len() > 128
        || !code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(invalid(
            "Provide a WhatsApp invite code or https://chat.whatsapp.com/ invitation link",
        ));
    }
    Ok(code)
}

pub async fn join_group(
    manager: &TransportManager,
    id: &str,
    invite: &str,
) -> Result<GroupJoinResult> {
    let code = invite_code(invite)?;
    let client = manager.client_for(id).await?;
    let result = client
        .groups()
        .join_with_invite_code(code)
        .await
        .map_err(|error| {
            group_error(error, "WhatsApp could not join the group using this invite")
        })?;
    let (jid, status) = match result {
        JoinGroupResult::Joined(jid) => (jid, "joined"),
        JoinGroupResult::PendingApproval(jid) => (jid, "pending_approval"),
    };
    Ok(GroupJoinResult {
        id: jid.to_string(),
        status,
    })
}

pub async fn leave_group(
    manager: &TransportManager,
    id: &str,
    group: &str,
) -> Result<GroupOperation> {
    let jid = group_jid(group)?;
    let client = manager.client_for(id).await?;
    client
        .groups()
        .leave(jid)
        .await
        .map_err(|error| group_error(error, "WhatsApp could not leave the group"))?;
    Ok(success())
}

#[derive(Clone, Serialize, JsonSchema)]
pub struct GroupInvite {
    pub code: String,
    pub url: String,
}

impl std::fmt::Debug for GroupInvite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GroupInvite").finish_non_exhaustive()
    }
}

/// Return an invitation link. `reset` explicitly invalidates the previous link.
pub async fn get_group_invite(
    manager: &TransportManager,
    id: &str,
    group: &str,
    reset: bool,
) -> Result<GroupInvite> {
    let jid = group_jid(group)?;
    let client = manager.client_for(id).await?;
    let url = client
        .groups()
        .get_invite_link(jid, reset)
        .await
        .map_err(|error| group_error(error, "WhatsApp group invitation is unavailable"))?;
    let code = url
        .strip_prefix(INVITE_PREFIX)
        .filter(|code| {
            !code.is_empty()
                && code.len() <= 128
                && code
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        })
        .ok_or_else(|| {
            TransportError::new(
                ErrorKind::Unavailable,
                "WhatsApp returned an invalid group invitation",
            )
        })?
        .to_owned();
    Ok(GroupInvite { code, url })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_routes_validate_group_and_direct_addresses() {
        assert!(group_jid("120363000000000001@g.us").is_ok());
        assert!(group_jid("12345@s.whatsapp.net").is_err());
        assert!(participant_jids(vec!["120363000000000001@g.us".into()], false).is_err());
        assert!(
            participant_jids(vec!["12345".into(), "12345@s.whatsapp.net".into()], false).is_err()
        );
        assert!(participant_jids(vec![], false).is_err());
        assert!(participant_jids(vec![], true).is_ok());
        assert!(participant_jids((0..51).map(|n| format!("10000{n}")).collect(), false).is_err());
    }

    #[test]
    fn group_subject_and_description_use_sdk_lengths() {
        assert!(validated_subject(" ").is_err());
        assert!(validated_subject(&"x".repeat(101)).is_err());
        assert!(validated_description(Some(&"x".repeat(2049))).is_err());
        assert!(validated_description(Some(" ")).unwrap().is_none());
    }

    #[test]
    fn group_settings_use_explicit_wire_values_and_validate_invites() {
        assert!(matches!(
            serde_json::from_str::<GroupSettingInput>(
                r#"{"setting":"announcement","enabled":true}"#
            )
            .unwrap(),
            GroupSettingInput::Announcement { enabled: true }
        ));
        assert!(matches!(
            serde_json::from_str::<GroupSettingInput>(
                r#"{"setting":"member_share_history_mode","mode":"admin_share"}"#
            )
            .unwrap(),
            GroupSettingInput::MemberShareHistoryMode {
                mode: MemberShareHistoryInput::AdminShare
            }
        ));
        assert!(
            serde_json::from_str::<GroupSettingInput>(
                r#"{"setting":"locked","enabled":false,"announcement":true}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<GroupSettingInput>(
                r#"{"setting":"member_add_mode","mode":"all"}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<GroupMembershipInput>(
                r#"{"action":"approve","participants":["+15551234567"]}"#
            )
            .is_ok()
        );
        assert!(
            serde_json::from_str::<GroupMembershipInput>(r#"{"action":"add","participants":[]}"#)
                .is_err()
        );
        assert_eq!(
            invite_code("https://chat.whatsapp.com/test_ab-12").unwrap(),
            "test_ab-12"
        );
        assert_eq!(invite_code("test_ab-12").unwrap(), "test_ab-12");
        assert!(invite_code("https://example.test/abc").is_err());
        assert!(invite_code("").is_err());
        assert_eq!(
            invite_code("https://chat.whatsapp.com/invite/abc/?mode=ac_t").unwrap(),
            "abc"
        );
        assert!(invite_code("https://chat.whatsapp.com/abc/another").is_err());
    }
}
