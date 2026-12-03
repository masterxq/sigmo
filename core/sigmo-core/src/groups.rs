// SPDX-License-Identifier: AGPL-3.0-or-later
//! Groups v2: mirror of presage's group cache into the timeline, and group management through the group
//! server (`net::Groups`; presage has no API for it).
//!
//! Every change is a signed `GroupChange` from the group server; it goes to the members inside a
//! `GroupContextV2`, then the new group state is fetched into presage's store (presage itself only refetches
//! for a higher revision on receive) and mirrored into the timeline.

use std::rc::Rc;

use anyhow::{anyhow, bail, Context, Result};
use presage::libsignal_service::groups_v2::{
    AccessControl, AccessRequired, GroupMemberCandidate, GroupOperations, Role,
};
use presage::libsignal_service::prelude::{GroupMasterKey, GroupSecretParams, ProtobufMessage};
use presage::libsignal_service::proto::group_change::Actions;
use presage::libsignal_service::proto::{DataMessage, GroupContextV2};
use presage::libsignal_service::protocol::{Aci, Pni, ServiceId};
use presage::libsignal_service::push_service::ServiceError;
use presage::libsignal_service::zkgroup::ServerPublicParams;
use presage::model::groups::Group;
use presage::model::ServiceIdType;
use presage::store::ContentsStore;
use rand::rngs::ThreadRng;
use rand::Rng;
use serde_json::{json, Value};
use tracing::{debug, warn};
use uuid::Uuid;

use crate::core::Core;
use crate::net::{Groups, Net};
use crate::ids;
use crate::timeline::{now_ms, ThreadField};

/// Signal's limits for group attributes (characters).
pub const TITLE_MAX: usize = 32;
pub const DESCRIPTION_MAX: usize = 480;

/// `group_create {title, members, avatar}` -> `{thread}`.
pub async fn create(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    // Boxed: the command futures are large and would otherwise inflate the dispatcher's future.
    Box::pin(create_impl(core, cmd)).await
}

async fn create_impl(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let title = validate_title(cmd["title"].as_str().unwrap_or_default())?;
    let net = core.net()?;
    let self_aci = net.aci();
    let members = parse_acis(&cmd["members"], self_aci)?;
    let avatar = avatar_arg(cmd).await?;

    let mut rng = rand::rng();
    let master_key: [u8; 32] = rng.random();
    let mut gs = net.groups().await?;
    let params = gs.params();
    let self_credential =
        gs.profile_key_credential(self_aci, net.profile_key()).await.context("own profile key credential")?;
    let mut candidates = Vec::with_capacity(members.len());
    for aci in &members {
        candidates.push(candidate(core, &gs, *aci).await);
    }
    let invited: Vec<Aci> =
        candidates.iter().filter(|c| c.credential.is_none()).filter_map(|c| Aci::try_from(c.service_id).ok()).collect();

    let avatar_key = match avatar {
        Some(Some(bytes)) => gs.upload_avatar(&master_key, &bytes).await.map_err(group_error)?,
        _ => String::new(),
    };
    let group = operations(&master_key)
        .encrypt_group_with_credentials(
            &title,
            None,
            None,
            Some(&default_access()),
            &self_credential,
            &candidates,
            &params,
            avatar_key,
            &mut rng,
        )
        .map_err(|e| anyhow!("cannot build group: {e}"))?;
    match gs.create(&master_key, group).await? {
        Some(g) => core.store.save_group(master_key, g).await?,
        None => fetch_into_store(core, &mut gs, &master_key).await?,
    }
    // Revision 0 without a change: members fetch the new group themselves.
    send_update(&net, &master_key, 0, None, &invited).await;
    let id = refresh_from_store(core, &master_key).await.unwrap_or_else(|| ids::group_thread(&master_key));
    system_message(core, &id, "group_update");
    Ok(json!({"thread": id}))
}

/// `group_update {group, title?, description?, avatar?}`.
pub async fn update(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    // Boxed: the command futures are large and would otherwise inflate the dispatcher's future.
    Box::pin(update_impl(core, cmd)).await
}

async fn update_impl(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let (_, mk) = group_ref(core, cmd)?;
    let title = match cmd["title"].as_str() {
        Some(t) => Some(validate_title(t)?),
        None => None,
    };
    let description = match cmd["description"].as_str() {
        Some(d) => Some(validate_description(d)?),
        None => None,
    };
    let avatar = avatar_arg(cmd).await?;
    if title.is_none() && description.is_none() && avatar.is_none() {
        bail!("nothing to change");
    }
    let net = core.net()?;
    let mut gs = net.groups().await?;
    let avatar_key = match avatar {
        Some(Some(bytes)) => Some(gs.upload_avatar(&mk, &bytes).await.map_err(group_error)?),
        Some(None) => Some(String::new()),
        None => None,
    };
    let id = change_group(core, &net, &mut gs, &mk, Leave::No, &[], "group_update", |ops, _group, actions, rng| {
        if let Some(t) = &title {
            actions.modify_title = Some(ops.build_modify_title_action(t, rng));
        }
        if let Some(d) = &description {
            actions.modify_description = Some(ops.build_modify_description_action(d, rng));
        }
        if let Some(k) = &avatar_key {
            actions.modify_avatar = Some(ops.build_modify_avatar_action(k.clone()));
        }
        Ok(())
    })
    .await?;
    Ok(json!({"thread": id}))
}

/// `thread_set_expiry` for a group: the timer is part of the group state, changed like the title.
pub async fn set_expiry(core: &Rc<Core>, thread: &str, seconds: u32) -> Result<Value> {
    // Boxed: the command futures are large and would otherwise inflate the dispatcher's future.
    Box::pin(set_expiry_impl(core, thread, seconds)).await
}

async fn set_expiry_impl(core: &Rc<Core>, thread: &str, seconds: u32) -> Result<Value> {
    let (_, mk) = group_ref(core, &json!({"group": thread}))?;
    let net = core.net()?;
    let mut gs = net.groups().await?;
    let entry = format!("expire_timer:{seconds}");
    let id = change_group(core, &net, &mut gs, &mk, Leave::No, &[], &entry, |ops, _group, actions, rng| {
        actions.modify_disappearing_message_timer =
            Some(ops.build_modify_disappearing_messages_timer_action(seconds, rng));
        Ok(())
    })
    .await?;
    // The group state carries the timer; set it also when the refetch failed.
    if core.db.borrow().expire_timer(&id)?.0 != i64::from(seconds) {
        core.db.borrow().set_expire_timer(&id, i64::from(seconds))?;
        core.emit_thread(&id);
    }
    Ok(json!({"thread": id, "seconds": seconds}))
}

/// `group_add_members {group, members}`: members with a known profile key join directly, the others are
/// invited (pending until they accept).
pub async fn add_members(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    // Boxed: the command futures are large and would otherwise inflate the dispatcher's future.
    Box::pin(add_members_impl(core, cmd)).await
}

async fn add_members_impl(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let (_, mk) = group_ref(core, cmd)?;
    let net = core.net()?;
    let self_aci = net.aci();
    let group = core.store.group(mk).await?.ok_or_else(|| anyhow!("not_member"))?;
    let members: Vec<Aci> = parse_acis(&cmd["members"], self_aci)?
        .into_iter()
        .filter(|a| !group.is_member(a) && !group.pending_members.iter().any(|p| p.uuid == Uuid::from(*a)))
        .collect();
    if members.is_empty() {
        return Ok(json!({"added": 0, "invited": 0}));
    }
    let mut gs = net.groups().await?;
    let params = gs.params();
    let mut candidates = Vec::with_capacity(members.len());
    for aci in &members {
        candidates.push(candidate(core, &gs, *aci).await);
    }
    let invited: Vec<Aci> =
        candidates.iter().filter(|c| c.credential.is_none()).filter_map(|c| Aci::try_from(c.service_id).ok()).collect();
    let added = candidates.len() - invited.len();
    let id = change_group(core, &net, &mut gs, &mk, Leave::No, &invited, "group_update", |ops, _group, actions, _rng| {
        add_member_actions(ops, &params, self_aci, &candidates, actions)
    })
    .await?;
    Ok(json!({"thread": id, "added": added, "invited": invited.len()}))
}

/// `group_remove_member {group, member}`: removes a member or withdraws an invitation.
pub async fn remove_member(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    // Boxed: the command futures are large and would otherwise inflate the dispatcher's future.
    Box::pin(remove_member_impl(core, cmd)).await
}

async fn remove_member_impl(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let (_, mk) = group_ref(core, cmd)?;
    let member = parse_aci(cmd["member"].as_str().unwrap_or_default())?;
    let net = core.net()?;
    if member == net.aci() {
        bail!("use group_leave to leave a group");
    }
    let group = core.store.group(mk).await?.ok_or_else(|| anyhow!("not_member"))?;
    let full = group.is_member(&member);
    if !full && pending_service_id(&group, member).is_none() {
        bail!("not_member");
    }
    // A removed member is no longer in the group; tell them directly.
    let extra: Vec<Aci> = if full { vec![member] } else { vec![] };
    let mut gs = net.groups().await?;
    let id = change_group(core, &net, &mut gs, &mk, Leave::No, &extra, "group_update", |ops, group, actions, _rng| {
        remove_member_actions(ops, group, member, actions)
    })
    .await?;
    Ok(json!({"thread": id}))
}

/// `group_leave {group, new_admin?}`. The last admin of a group with other members has to name a new admin
/// (`new_admin`), otherwise the command fails with `last_admin`.
pub async fn leave(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    // Boxed: the command futures are large and would otherwise inflate the dispatcher's future.
    Box::pin(leave_impl(core, cmd)).await
}

async fn leave_impl(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let (_, mk) = group_ref(core, cmd)?;
    let net = core.net()?;
    let self_aci = net.aci();
    let new_admin = match cmd["new_admin"].as_str().filter(|s| !s.is_empty()) {
        Some(s) => Some(parse_aci(s)?),
        None => None,
    };
    let group = core.store.group(mk).await?.ok_or_else(|| anyhow!("not_member"))?;
    if core.store.is_group_left(mk).await.unwrap_or(false) {
        bail!("not_member");
    }
    // Checked before talking to the server, so the error is clean.
    leave_actions(&operations(&mk), &group, self_aci, new_admin, &mut Actions::default())?;
    let mut gs = net.groups().await?;
    let id = change_group(core, &net, &mut gs, &mk, Leave::Yes, &[], "group_update", |ops, group, actions, _rng| {
        leave_actions(ops, group, self_aci, new_admin, actions)
    })
    .await?;
    Ok(json!({"thread": id}))
}

/// `group_answer_request {group, member, approve}`: an admin lets someone in who asked to join through the
/// invite link, or turns them down (they are told so directly, as they are no member).
pub async fn answer_request(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    // Boxed: the command futures are large and would otherwise inflate the dispatcher's future.
    Box::pin(answer_request_impl(core, cmd)).await
}

async fn answer_request_impl(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let (_, mk) = group_ref(core, cmd)?;
    let member = parse_aci(cmd["member"].as_str().unwrap_or_default())?;
    let approve = cmd["approve"].as_bool().ok_or_else(|| anyhow!("missing approve"))?;
    let net = core.net()?;
    let group = core.store.group(mk).await?.ok_or_else(|| anyhow!("not_member"))?;
    if !group.requesting_members.iter().any(|r| r.aci == member) {
        bail!("not_found");
    }
    let extra: Vec<Aci> = if approve { vec![] } else { vec![member] };
    let mut gs = net.groups().await?;
    let id = change_group(core, &net, &mut gs, &mk, Leave::No, &extra, "group_update", |ops, group, actions, _rng| {
        request_answer_actions(ops, group, member, approve, actions)
    })
    .await?;
    Ok(json!({"thread": id}))
}

fn request_answer_actions(
    ops: &GroupOperations,
    group: &Group,
    member: Aci,
    approve: bool,
    actions: &mut Actions,
) -> Result<()> {
    if !group.requesting_members.iter().any(|r| r.aci == member) {
        bail!("not_found");
    }
    if approve {
        actions.promote_members_pending_admin_approval.push(
            ops.build_promote_requesting_member_action(member, Role::Default).map_err(|e| anyhow!("approve: {e}"))?,
        );
    } else {
        actions.delete_members_pending_admin_approval.push(
            ops.build_remove_requesting_member_action(member).map_err(|e| anyhow!("decline: {e}"))?,
        );
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------ building

pub(crate) fn operations(mk: &[u8; 32]) -> GroupOperations {
    GroupOperations::new(GroupSecretParams::derive_from_master_key(GroupMasterKey::new(*mk)))
}

/// Access rights of a new group, as Signal-Android sets them: members may edit attributes and add members,
/// the invite link is off.
fn default_access() -> AccessControl {
    AccessControl {
        attributes: AccessRequired::Member,
        members: AccessRequired::Member,
        add_from_invite_link: AccessRequired::Unsatisfiable,
        member_label: AccessRequired::Member,
    }
}

fn validate_title(t: &str) -> Result<String> {
    let t = t.trim();
    if t.is_empty() {
        bail!("title is empty");
    }
    if t.chars().count() > TITLE_MAX {
        bail!("title is longer than {TITLE_MAX} characters");
    }
    Ok(t.to_owned())
}

fn validate_description(d: &str) -> Result<String> {
    let d = d.trim();
    if d.chars().count() > DESCRIPTION_MAX {
        bail!("description is longer than {DESCRIPTION_MAX} characters");
    }
    Ok(d.to_owned())
}

pub(crate) fn parse_aci(s: &str) -> Result<Aci> {
    Ok(Aci::from(ids::parse_aci(s)?))
}

/// A list of ACIs without duplicates and without ourselves.
fn parse_acis(v: &Value, self_aci: Aci) -> Result<Vec<Aci>> {
    let mut out: Vec<Aci> = Vec::new();
    for s in v.as_array().map(Vec::as_slice).unwrap_or_default() {
        let aci = parse_aci(s.as_str().unwrap_or_default())?;
        if aci != self_aci && !out.contains(&aci) {
            out.push(aci);
        }
    }
    Ok(out)
}

/// `avatar` argument: absent -> None, "" -> Some(None) (remove), path -> Some(Some(jpeg)).
async fn avatar_arg(cmd: &Value) -> Result<Option<Option<Vec<u8>>>> {
    match cmd["avatar"].as_str() {
        None => Ok(None),
        Some("") => Ok(Some(None)),
        Some(path) => {
            let path = path.to_owned();
            let bytes = tokio::task::spawn_blocking(move || crate::media::avatar_from_file(&path))
                .await
                .map_err(|e| anyhow!("avatar task: {e}"))??;
            Ok(Some(Some(bytes)))
        }
    }
}

fn group_ref(core: &Core, cmd: &Value) -> Result<(String, [u8; 32])> {
    let id = cmd["group"].as_str().unwrap_or_default();
    if !matches!(ids::parse_thread(id), Ok(ids::ThreadRef::Group(_))) {
        bail!("invalid group: {id}");
    }
    let mk = core.db.borrow().thread_master_key(id)?.ok_or_else(|| anyhow!("unknown group: {id}"))?;
    let mk: [u8; 32] = mk.try_into().map_err(|_| anyhow!("invalid master key"))?;
    Ok((id.to_owned(), mk))
}

/// A member candidate with an expiring profile key credential if the profile key is known and the server
/// hands one out; otherwise the member gets invited.
async fn candidate(core: &Core, gs: &Groups, aci: Aci) -> GroupMemberCandidate {
    let key = core.store.profile_key(&ServiceId::Aci(aci)).await.ok().flatten();
    let credential = match key {
        Some(key) => match gs.profile_key_credential(aci, key).await {
            Ok(c) => Some(c),
            Err(e) => {
                debug!(aci = %aci.service_id_string(), error = %e, "no profile key credential, inviting");
                None
            }
        },
        None => None,
    };
    GroupMemberCandidate { service_id: aci.into(), credential }
}

fn add_member_actions(
    ops: &GroupOperations,
    params: &ServerPublicParams,
    self_aci: Aci,
    candidates: &[GroupMemberCandidate],
    actions: &mut Actions,
) -> Result<()> {
    for c in candidates {
        match &c.credential {
            Some(cred) => {
                actions.add_members.push(ops.build_add_member_action_with_credential(cred, Role::Default, params))
            }
            None => actions.add_members_pending_profile_key.push(
                ops.build_add_pending_member_action(c.service_id, self_aci, Role::Default)
                    .map_err(|e| anyhow!("invite: {e}"))?,
            ),
        }
    }
    Ok(())
}

fn pending_service_id(group: &Group, aci: Aci) -> Option<ServiceId> {
    let uuid = Uuid::from(aci);
    group.pending_members.iter().find(|p| p.uuid == uuid).map(|p| match p.service_id_type {
        ServiceIdType::AccountIdentity => ServiceId::Aci(Aci::from(p.uuid)),
        ServiceIdType::PhoneNumberIdentity => ServiceId::Pni(Pni::from(p.uuid)),
    })
}

fn remove_member_actions(ops: &GroupOperations, group: &Group, member: Aci, actions: &mut Actions) -> Result<()> {
    if group.is_member(&member) {
        actions.delete_members.push(ops.build_remove_member_action(member).map_err(|e| anyhow!("remove: {e}"))?);
    } else if let Some(sid) = pending_service_id(group, member) {
        actions
            .delete_members_pending_profile_key
            .push(ops.build_remove_pending_member_action(sid).map_err(|e| anyhow!("remove: {e}"))?);
    } else {
        bail!("not_member");
    }
    Ok(())
}

/// Leaving: removes our membership (or declines our invitation). The last admin of a group with other
/// members promotes `new_admin` in the same change.
fn leave_actions(
    ops: &GroupOperations,
    group: &Group,
    self_aci: Aci,
    new_admin: Option<Aci>,
    actions: &mut Actions,
) -> Result<()> {
    if !group.is_member(&self_aci) {
        if pending_service_id(group, self_aci).is_some() {
            return remove_member_actions(ops, group, self_aci, actions);
        }
        bail!("not_member");
    }
    let me_admin = group.members.iter().any(|m| m.aci == self_aci && m.role == Role::Administrator);
    let other_admins = group.members.iter().any(|m| m.aci != self_aci && m.role == Role::Administrator);
    let others = group.members.iter().any(|m| m.aci != self_aci);
    if me_admin && !other_admins && others {
        let Some(admin) = new_admin else { bail!("last_admin") };
        if admin == self_aci || !group.is_member(&admin) {
            bail!("new_admin is not a member");
        }
        actions.modify_member_roles.push(
            ops.build_modify_member_role_action(admin, Role::Administrator).map_err(|e| anyhow!("promote: {e}"))?,
        );
    }
    actions.delete_members.push(ops.build_remove_member_action(self_aci).map_err(|e| anyhow!("leave: {e}"))?);
    Ok(())
}

// ----------------------------------------------------------------------------------------------- applying

#[derive(Clone, Copy, PartialEq, Eq)]
enum Leave {
    No,
    Yes,
}

pub(crate) fn group_error(e: ServiceError) -> anyhow::Error {
    match e {
        ServiceError::Unauthorized => anyhow!("forbidden"),
        ServiceError::RateLimitExceeded { .. } => anyhow!("rate_limited"),
        ServiceError::UnhandledResponseCode { status, .. } if status.as_u16() == 409 => anyhow!("conflict"),
        ServiceError::UnhandledResponseCode { status, .. } if status.as_u16() == 400 => anyhow!("rejected"),
        e => anyhow!("group server: {e}"),
    }
}

/// Fetches the current group state from the server into presage's store.
pub(crate) async fn fetch_into_store(core: &Core, gs: &mut Groups, mk: &[u8; 32]) -> Result<()> {
    let group = gs.fetch(mk).await?;
    core.store.save_group(*mk, group).await?;
    Ok(())
}

/// Applies a change built by `build` (retried once on a revision conflict), sends it to the members and to
/// `extra` recipients, refreshes the store and the timeline and adds our system entry `entry`. Returns the
/// thread id.
async fn change_group(
    core: &Rc<Core>,
    net: &Net,
    gs: &mut Groups,
    mk: &[u8; 32],
    leave: Leave,
    extra: &[Aci],
    entry: &str,
    build: impl Fn(&GroupOperations, &Group, &mut Actions, &mut ThreadRng) -> Result<()>,
) -> Result<String> {
    let ops = operations(mk);
    let mut rng = rand::rng();
    let mut retried = false;
    let (change, revision) = loop {
        let group = core.store.group(*mk).await?.ok_or_else(|| anyhow!("not_member"))?;
        let revision = group.revision + 1;
        let mut actions = Actions { version: revision, ..Default::default() };
        build(&ops, &group, &mut actions, &mut rng)?;
        match gs.modify(mk, actions).await {
            Ok(change) => break (change, revision),
            Err(ServiceError::UnhandledResponseCode { status, .. }) if status.as_u16() == 409 && !retried => {
                debug!("group revision conflict, refetching");
                retried = true;
                fetch_into_store(core, gs, mk).await?;
            }
            Err(e) => return Err(group_error(e)),
        }
    };
    if leave == Leave::No {
        if let Err(e) = fetch_into_store(core, gs, mk).await {
            warn!(error = %e, "cannot fetch the changed group");
        }
    }
    // With the old state still in the store, a leave message reaches all remaining members.
    send_update(net, mk, revision, Some(change.encode_to_vec()), extra).await;
    if leave == Leave::Yes {
        core.store.mark_group_left(*mk).await?;
    }
    let id = refresh_from_store(core, mk).await.unwrap_or_else(|| ids::group_thread(mk));
    system_message(core, &id, entry);
    Ok(id)
}

/// Sends the group context (and the signed change) to the members and to `extra` recipients.
pub(crate) async fn send_update(
    net: &Net,
    mk: &[u8; 32],
    revision: u32,
    change: Option<Vec<u8>>,
    extra: &[Aci],
) {
    let ts = now_ms() as u64;
    let message = DataMessage {
        group_v2: Some(GroupContextV2 {
            master_key: Some(mk.to_vec()),
            revision: Some(revision),
            group_change: change,
        }),
        timestamp: Some(ts),
        ..Default::default()
    };
    let mut net = net.clone();
    if let Err(e) = net.send_to_group(mk, message.clone(), ts).await {
        warn!(error = %e, "cannot send group update to the members");
    }
    for aci in extra {
        if let Err(e) = net.send(ServiceId::Aci(*aci), message.clone(), ts, false).await {
            warn!(aci = %aci.service_id_string(), error = %e, "cannot send group update");
        }
    }
}

/// Our own change as system entry in the timeline (incoming changes get one from the receive loop): authored by
/// us, `outgoing`.
pub(crate) fn system_message(core: &Core, thread: &str, body: &str) {
    let me = core.db.borrow().self_aci().to_owned();
    let ts = crate::send::own_timestamp(core);
    crate::receive::system_entry(core, thread, &me, true, ts, 0, body);
}

/// Mirrors all groups of the presage store (start, storage service read) and announces each one: groups fetched
/// from the storage service after the chat list was loaded would otherwise only show after a restart.
pub async fn sync_all_from_store(core: &Rc<Core>) {
    let groups = match core.store.groups().await {
        Ok(it) => it.filter_map(|g| g.ok()).collect::<Vec<_>>(),
        Err(e) => {
            warn!(error = %e, "cannot list groups");
            return;
        }
    };
    for (mk, group) in groups {
        apply_group(core, &mk, &group).await;
    }
}

/// Set once the groups stored before "only admins may send" was kept (`announcements_only`) were fetched again.
const ANNOUNCEMENTS_KNOWN: &str = "groups_announcements_known";

/// Fetches every group we are in once from the server (in the background after the account loaded): groups
/// stored before `announcements_only` was kept have it unset, and a member who is no admin could ring their calls.
pub async fn fetch_all_once_for_announcements(core: &Rc<Core>) {
    if core.db.borrow().kv_get(ANNOUNCEMENTS_KNOWN).ok().flatten().is_some() {
        return;
    }
    let self_aci = core.db.borrow().self_aci().to_owned();
    // Groups we are in (as `apply_group` counts it); the others answer with an error, and nothing of them rings.
    let keys: Vec<[u8; 32]> = match core.store.groups().await {
        Ok(it) => it
            .filter_map(|g| g.ok())
            .filter(|(_, g)| g.members.iter().any(|m| m.aci.service_id_string() == self_aci))
            .map(|(mk, _)| mk)
            .collect(),
        Err(e) => {
            warn!(error = %e, "cannot list groups");
            return;
        }
    };
    let mut gs = match core.net() {
        Ok(net) => match net.groups().await {
            Ok(gs) => gs,
            Err(e) => {
                debug!(error = %e, "groups not fetched again");
                return;
            }
        },
        Err(_) => return,
    };
    let mut failed = 0;
    for mk in keys {
        if core.store.is_group_left(mk).await.unwrap_or(false) {
            continue;
        }
        match fetch_into_store(core, &mut gs, &mk).await {
            Ok(()) => {
                refresh_from_store(core, &mk).await;
            }
            Err(e) => {
                debug!(error = %e, "group not fetched again");
                failed += 1;
            }
        }
    }
    // Offline: again at the next start.
    if failed > 0 {
        return;
    }
    if let Err(e) = core.db.borrow().kv_set(ANNOUNCEMENTS_KNOWN, "1") {
        warn!(error = %e, "cannot remember that the groups were fetched");
    }
}

/// Mirrors one group from the presage store; returns its thread id.
pub async fn refresh_from_store(core: &Rc<Core>, master_key: &[u8; 32]) -> Option<String> {
    let group = core.store.group(*master_key).await.ok().flatten()?;
    Some(apply_group(core, master_key, &group).await)
}

async fn apply_group(core: &Rc<Core>, mk: &[u8; 32], group: &Group) -> String {
    let id = ids::group_thread(mk);
    let self_aci = core.db.borrow().self_aci().to_owned();
    let left = core.store.is_group_left(*mk).await.unwrap_or(false)
        || !group.members.iter().any(|m| m.aci.service_id_string() == self_aci);
    let members: Vec<Value> = group
        .members
        .iter()
        .map(|m| {
            json!({
                "aci": m.aci.service_id_string(),
                "role": if m.role == Role::Administrator { "admin" } else { "member" },
            })
        })
        .collect();
    let pending: Vec<Value> = group.pending_members.iter().map(|m| json!({"aci": m.uuid.to_string()})).collect();
    let requesting: Vec<Value> =
        group.requesting_members.iter().map(|m| json!({"aci": m.aci.service_id_string()})).collect();
    let i_am_admin =
        group.members.iter().any(|m| m.aci.service_id_string() == self_aci && m.role == Role::Administrator);
    let invite_link = if group.invite_link_password.is_empty() {
        String::new()
    } else {
        presage::libsignal_service::groups_v2::GroupInviteLink {
            master_key: *mk,
            password: group.invite_link_password.clone(),
        }
        .to_url()
    };
    {
        let db = core.db.borrow();
        if db.ensure_thread(&id, "group", &group.title).unwrap_or(false) && !left {
            // A group new to this device: as the primary device, its record goes to the storage service.
            crate::storage::schedule_write(core);
        }
        let set = |f, v: rusqlite::types::Value| {
            let _ = db.set_thread_field(&id, f, v);
        };
        set(ThreadField::Title, group.title.clone().into());
        set(ThreadField::MasterKey, mk.to_vec().into());
        set(ThreadField::Revision, i64::from(group.revision).into());
        set(ThreadField::Description, group.description.clone().unwrap_or_default().into());
        set(ThreadField::Members, Value::Array(members).to_string().into());
        set(ThreadField::Pending, Value::Array(pending).to_string().into());
        set(ThreadField::MemberCount, (group.members.len() as i64).into());
        set(ThreadField::IAmAdmin, i64::from(i_am_admin).into());
        let admins_only = group.access_control.as_ref().is_some_and(|a| a.announcements_only);
        set(ThreadField::AnnouncementsOnly, i64::from(admins_only).into());
        set(ThreadField::Left, i64::from(left).into());
        set(ThreadField::Requesting, Value::Array(requesting).to_string().into());
        if !left {
            set(ThreadField::InviteLink, invite_link.into());
            // A request to join through the invite link was approved.
            set(ThreadField::JoinRequested, 0i64.into());
        }
        // Otherwise the field keeps the link of an open request to join (a group left earlier is still stored).
        // No timer in the group state means none is set.
        let timer = group.disappearing_messages_timer.as_ref().map_or(0, |t| t.duration);
        let _ = db.set_expire_timer(&id, i64::from(timer));
    }
    learn_member_profiles(core, group, &self_aci).await;
    if core.db.borrow().kv_get(&format!("group_avatar_key:{id}")).ok().flatten().unwrap_or_default() != group.avatar {
        let (core, mk, id, key, revision) = (core.clone(), *mk, id.clone(), group.avatar.clone(), group.revision);
        tokio::task::spawn_local(async move { update_avatar(&core, &mk, &id, &key, revision).await });
    }
    core.emit_thread(&id);
    core.emit.emit("group_updated", json!({"thread": id}));
    id
}

/// The group state carries the profile key of every member and of everyone asking to join: store new ones and
/// fetch the profiles, so that people who never wrote to us get names.
async fn learn_member_profiles(core: &Rc<Core>, group: &Group, self_aci: &str) {
    let mut store = core.store.clone();
    let people = group.members.iter().map(|m| (m.aci, m.profile_key));
    let people = people.chain(group.requesting_members.iter().map(|r| (r.aci, r.profile_key)));
    for (member, profile_key) in people {
        let aci = member.service_id_string();
        if aci == self_aci || profile_key.get_bytes() == [0u8; 32] {
            continue;
        }
        let sid = ServiceId::Aci(member);
        let known = store.profile_key(&sid).await.ok().flatten();
        if known.is_none_or(|k| k.get_bytes() != profile_key.get_bytes()) {
            if let Err(e) = store.upsert_profile_key(&Uuid::from(member), profile_key).await {
                warn!(error = %e, "cannot store a member's profile key");
                continue;
            }
        }
        crate::profile::schedule_profile_fetch(core, &aci);
    }
}

/// Downloads the group avatar when its CDN key changed.
async fn update_avatar(core: &Rc<Core>, mk: &[u8; 32], id: &str, key: &str, revision: u32) {
    let kv_key = format!("group_avatar_key:{id}");
    let epoch = core.epoch.get();
    let path = core.avatars_dir().join(format!("{}.img", id.replace(':', "_")));
    if key.is_empty() {
        let _ = std::fs::remove_file(&path);
        let db = core.db.borrow();
        let _ = db.set_thread_field(id, ThreadField::Avatar, String::new().into());
        let _ = db.kv_set(&kv_key, key);
        return;
    }
    let Ok(net) = core.net() else { return };
    let result = net.group_avatar(mk, revision).await;
    if core.epoch.get() != epoch {
        return;
    }
    match result {
        Ok(Some(bytes)) => {
            let _ = std::fs::create_dir_all(core.avatars_dir());
            if std::fs::write(&path, bytes).is_ok() {
                let db = core.db.borrow();
                let _ = db.set_thread_field(id, ThreadField::Avatar, path.display().to_string().into());
                let _ = db.kv_set(&kv_key, key);
            }
        }
        Ok(None) => {}
        Err(e) => warn!(error = %e, "group avatar download failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use presage::libsignal_service::groups_v2::Timer;
    use presage::libsignal_service::prelude::ProfileKey;
    use presage::libsignal_service::zkgroup::profiles::ExpiringProfileKeyCredential;
    use presage::libsignal_service::zkgroup::{ServerSecretParams, Timestamp};
    use presage::model::groups::{Member, PendingMember};

    const MK: [u8; 32] = [4u8; 32];

    fn aci(n: u8) -> Aci {
        Aci::from_uuid_bytes([n; 16])
    }

    fn member(n: u8, role: Role) -> Member {
        Member {
            aci: aci(n),
            role,
            profile_key: ProfileKey::create([n; 32]),
            joined_at_revision: 0,
            label: None,
            label_emoji: None,
        }
    }

    fn group(members: Vec<Member>, pending: Vec<u8>) -> Group {
        Group {
            title: "t".into(),
            avatar: String::new(),
            disappearing_messages_timer: None::<Timer>,
            access_control: None,
            revision: 7,
            members,
            pending_members: pending
                .into_iter()
                .map(|n| PendingMember {
                    uuid: Uuid::from_bytes([n; 16]),
                    service_id_type: ServiceIdType::AccountIdentity,
                    role: Role::Default,
                    added_by_aci: aci(1),
                    timestamp: 0,
                })
                .collect(),
            requesting_members: vec![],
            invite_link_password: vec![],
            description: None,
        }
    }

    /// A server key pair and a credential it issued for `aci`, as the profile endpoint would.
    fn credential(server: &ServerSecretParams, aci: Aci) -> ExpiringProfileKeyCredential {
        let mut rng = rand::rng();
        let public = server.get_public_params();
        let key = ProfileKey::create([9; 32]);
        let context = public.create_profile_key_credential_request_context(rng.random(), aci, key);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let day = 24 * 60 * 60;
        let expiration = Timestamp::from_epoch_seconds((now / day + 2) * day);
        let response = server
            .issue_expiring_profile_key_credential(
                rng.random(),
                &context.get_request(),
                aci,
                key.get_commitment(aci),
                expiration,
            )
            .unwrap();
        public.receive_expiring_profile_key_credential(&context, &response, Timestamp::from_epoch_seconds(now)).unwrap()
    }

    #[test]
    fn add_members_with_and_without_credential() {
        let server = ServerSecretParams::generate(rand::rng().random());
        let public = server.get_public_params();
        let ops = operations(&MK);
        let candidates = vec![
            GroupMemberCandidate { service_id: aci(2).into(), credential: Some(credential(&server, aci(2))) },
            GroupMemberCandidate { service_id: aci(3).into(), credential: None },
        ];
        let mut actions = Actions::default();
        add_member_actions(&ops, &public, aci(1), &candidates, &mut actions).unwrap();
        assert_eq!(actions.add_members.len(), 1);
        assert_eq!(actions.add_members_pending_profile_key.len(), 1);
        // The server accepts the presentation for this group.
        let added = actions.add_members[0].added.as_ref().unwrap();
        let presentation = presage::libsignal_service::zkgroup::deserialize(&added.presentation).unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        server
            .verify_expiring_profile_key_credential_presentation(
                ops.group_secret_params.get_public_params(),
                &presentation,
                Timestamp::from_epoch_seconds(now),
            )
            .unwrap();
        let pending = actions.add_members_pending_profile_key[0].added.as_ref().unwrap();
        let expected = ops.build_add_pending_member_action(aci(3).into(), aci(1), Role::Default).unwrap();
        assert_eq!(pending.member, expected.added.unwrap().member);
    }

    #[test]
    fn remove_member_or_invitation() {
        let ops = operations(&MK);
        let g = group(vec![member(1, Role::Administrator), member(2, Role::Default)], vec![3]);
        let mut actions = Actions::default();
        remove_member_actions(&ops, &g, aci(2), &mut actions).unwrap();
        assert_eq!(actions.delete_members, vec![ops.build_remove_member_action(aci(2)).unwrap()]);
        remove_member_actions(&ops, &g, aci(3), &mut actions).unwrap();
        assert_eq!(actions.delete_members_pending_profile_key.len(), 1);
        assert_eq!(
            remove_member_actions(&ops, &g, aci(4), &mut Actions::default()).unwrap_err().to_string(),
            "not_member"
        );
    }

    #[test]
    fn leaving_as_last_admin_needs_a_successor() {
        let ops = operations(&MK);
        let g = group(vec![member(1, Role::Administrator), member(2, Role::Default)], vec![]);
        let err = leave_actions(&ops, &g, aci(1), None, &mut Actions::default()).unwrap_err();
        assert_eq!(err.to_string(), "last_admin");
        assert!(leave_actions(&ops, &g, aci(1), Some(aci(5)), &mut Actions::default()).is_err());

        let mut actions = Actions::default();
        leave_actions(&ops, &g, aci(1), Some(aci(2)), &mut actions).unwrap();
        assert_eq!(
            actions.modify_member_roles,
            vec![ops.build_modify_member_role_action(aci(2), Role::Administrator).unwrap()]
        );
        assert_eq!(actions.delete_members, vec![ops.build_remove_member_action(aci(1)).unwrap()]);

        // A plain member, or the only member, just leaves.
        let mut actions = Actions::default();
        leave_actions(&ops, &g, aci(2), None, &mut actions).unwrap();
        assert!(actions.modify_member_roles.is_empty());
        assert_eq!(actions.delete_members.len(), 1);
        let alone = group(vec![member(1, Role::Administrator)], vec![]);
        leave_actions(&ops, &alone, aci(1), None, &mut Actions::default()).unwrap();

        // An invited user declines.
        let invited = group(vec![member(1, Role::Administrator)], vec![6]);
        let mut actions = Actions::default();
        leave_actions(&ops, &invited, aci(6), None, &mut actions).unwrap();
        assert_eq!(actions.delete_members_pending_profile_key.len(), 1);
        assert!(leave_actions(&ops, &invited, aci(7), None, &mut Actions::default()).is_err());
    }

    #[test]
    fn new_group_proto() {
        let server = ServerSecretParams::generate(rand::rng().random());
        let public = server.get_public_params();
        let ops = operations(&MK);
        let me = credential(&server, aci(1));
        let others = [GroupMemberCandidate { service_id: aci(2).into(), credential: None }];
        let g = ops
            .encrypt_group_with_credentials(
                "Team",
                None,
                None,
                Some(&default_access()),
                &me,
                &others,
                &public,
                String::new(),
                &mut rand::rng(),
            )
            .unwrap();
        assert_eq!(g.members.len(), 1);
        assert_eq!(g.members_pending_profile_key.len(), 1);
        assert_eq!(g.version, 0);
        assert!(!g.title.is_empty());
        let ac = g.access_control.unwrap();
        assert_eq!(
            ac.add_from_invite_link,
            presage::libsignal_service::proto::access_control::AccessRequired::Unsatisfiable as i32
        );
    }

    #[test]
    fn arguments() {
        assert_eq!(validate_title("  Team  ").unwrap(), "Team");
        assert!(validate_title(" ").is_err());
        assert!(validate_title(&"x".repeat(TITLE_MAX + 1)).is_err());
        assert!(validate_description(&"x".repeat(DESCRIPTION_MAX)).is_ok());
        let me = aci(1);
        let list =
            json!([aci(2).service_id_string(), format!("c:{}", aci(2).service_id_string()), me.service_id_string()]);
        assert_eq!(parse_acis(&list, me).unwrap(), vec![aci(2)]);
        assert!(parse_acis(&json!(["nope"]), me).is_err());
        let ops = operations(&MK);
        let mut actions = Actions { version: 8, ..Default::default() };
        actions.modify_title = Some(ops.build_modify_title_action("x", &mut rand::rng()));
        assert!(!actions.encode_to_vec().is_empty());
    }
}
#[cfg(test)]
mod future_size {
    use super::*;

    fn size<F>(_f: &dyn Fn(&'static Rc<Core>, &'static Value) -> F) -> usize {
        std::mem::size_of::<F>()
    }

    /// The dispatcher's future is as large as its largest command; ours stay boxed (debug builds overflowed
    /// the core thread's stack with ~100 KiB command futures).
    #[test]
    fn command_futures_are_small() {
        let sizes = [
            size(&|c, v| create(c, v)),
            size(&|c, v| update(c, v)),
            size(&|c, v| add_members(c, v)),
            size(&|c, v| remove_member(c, v)),
            size(&|c, v| leave(c, v)),
            size(&|c, v| answer_request(c, v)),
            size(&|c, v| crate::group_link::link_info(c, v)),
            size(&|c, v| crate::group_link::join(c, v)),
            size(&|c, v| crate::group_link::cancel(c, v)),
            size(&|c, v| crate::send::thread_set_expiry(c, v)),
            size(&|c, v| crate::profile::profile_set(c, v)),
            size(&|c, v| crate::profile::contact_lookup(c, v)),
            size(&|c, v| crate::attachments::attachment_download(c, v)),
            size(&|c, v| crate::profile::block(c, v)),
            size(&|c, v| crate::profile::verify_identity(c, v)),
        ];
        assert!(sizes.iter().all(|s| *s <= 256), "{sizes:?}");
    }
}
