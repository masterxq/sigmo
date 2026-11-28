// SPDX-License-Identifier: AGPL-3.0-or-later
//! Joining a group through its invite link (`https://signal.group/#…`, `sgnl://signal.group/#…`).
//!
//! The link carries the group's master key and the link password. With them a non-member reads what the group
//! shows to link holders (title, picture, member count, whether an admin has to approve) and joins, or asks to
//! join. A request waits as a placeholder chat (`join_requested`, not a member) until an admin answers: an
//! approval makes the group readable, a decline arrives as a signed change that removes our request.

use std::rc::Rc;

use anyhow::{anyhow, bail, Result};
use presage::libsignal_service::groups_v2::{AccessRequired, GroupChange, GroupInviteLink, GroupJoinInfo};
use presage::libsignal_service::prelude::ProtobufMessage;
use presage::libsignal_service::proto::group_change::Actions;
use presage::libsignal_service::proto::{self, DataMessage};
use presage::libsignal_service::protocol::Aci;
use presage::libsignal_service::push_service::ServiceError;
use presage::store::ContentsStore;
use serde_json::{json, Value};
use tracing::{debug, info, warn};

use crate::core::Core;
use crate::groups;
use crate::ids;
use crate::net::Groups;
use crate::timeline::{now_ms, ThreadField};

/// Parses an invite link in either form; error `invalid_link`.
pub fn parse(link: &str) -> Result<GroupInviteLink> {
    GroupInviteLink::parse(link).ok_or_else(|| anyhow!("invalid_link"))
}

/// A link that the group server does not accept: turned off, reset by an admin, the group is gone, or we were
/// removed and banned from it (the server does not tell these apart for us).
fn link_error(e: ServiceError) -> anyhow::Error {
    match e {
        ServiceError::Unauthorized | ServiceError::NotFoundError => anyhow!("link_inactive"),
        e => groups::group_error(e),
    }
}

/// Whether we are a full member of the group in the store.
async fn is_member(core: &Core, mk: &[u8; 32], me: Aci) -> bool {
    let in_store = core.store.group(*mk).await.ok().flatten().is_some_and(|g| g.is_member(&me));
    in_store && !core.store.is_group_left(*mk).await.unwrap_or(false)
}

fn avatar_path(core: &Core, id: &str) -> std::path::PathBuf {
    core.avatars_dir().join(format!("{}.img", id.replace(':', "_")))
}

/// Downloads the group picture shown with the link; it is the picture of the chat once we are in.
async fn preview_avatar(core: &Core, gs: &mut Groups, mk: &[u8; 32], id: &str, key: &str) -> String {
    if key.is_empty() {
        return String::new();
    }
    match gs.avatar(mk, key).await {
        Ok(Some(bytes)) => {
            let path = avatar_path(core, id);
            let _ = std::fs::create_dir_all(core.avatars_dir());
            match std::fs::write(&path, bytes) {
                Ok(()) => path.display().to_string(),
                Err(e) => {
                    warn!(error = %e, "cannot store the group picture");
                    String::new()
                }
            }
        }
        Ok(None) => String::new(),
        Err(e) => {
            debug!(error = %e, "group picture of the link not loaded");
            String::new()
        }
    }
}

/// `group_link_info {link}` -> `{group, title, description, avatar, member_count, approval, state}`; `state` is
/// `member`, `requested` (our request waits for an admin) or `none`.
pub async fn link_info(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    Box::pin(link_info_impl(core, cmd)).await
}

async fn link_info_impl(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let link = parse(cmd["link"].as_str().unwrap_or_default())?;
    let mk = link.master_key;
    let id = ids::group_thread(&mk);
    let net = core.net()?;
    if is_member(core, &mk, net.aci()).await {
        // Our own group, whatever became of the link.
        let t = core.db.borrow().thread_json(&id)?.unwrap_or_default();
        let description = core.db.borrow().query(&json!({"q": "group", "group": id}))?["description"].clone();
        return Ok(json!({
            "group": id,
            "title": t["title"],
            "description": description,
            "avatar": t["avatar"],
            "member_count": t["member_count"],
            "approval": false,
            "state": "member",
        }));
    }
    let mut gs = net.groups().await?;
    let info = gs.join_info(&link).await.map_err(link_error)?;
    let approval = match info.add_from_invite_link {
        AccessRequired::Any => false,
        AccessRequired::Administrator => true,
        _ => bail!("link_inactive"),
    };
    let avatar = preview_avatar(core, &mut gs, &mk, &id, &info.avatar).await;
    let state = if info.pending_admin_approval { "requested" } else { "none" };
    debug!(group = %id, approval, state, "invite link read");
    Ok(json!({
        "group": id,
        "title": info.title,
        "description": info.description_text.unwrap_or_default(),
        "avatar": avatar,
        "member_count": info.member_count,
        "approval": approval,
        "state": state,
    }))
}

/// `group_join {link}` -> `{thread, state}`: joins at once (`state:"member"`) or, where an admin has to approve,
/// asks to join (`state:"requested"`, the chat waits as a placeholder).
pub async fn join(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    Box::pin(join_impl(core, cmd)).await
}

async fn join_impl(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let url = cmd["link"].as_str().unwrap_or_default();
    let link = parse(url)?;
    let mk = link.master_key;
    let id = ids::group_thread(&mk);
    let net = core.net()?;
    let me = net.aci();
    if is_member(core, &mk, me).await {
        return Ok(json!({"thread": id, "state": "member"}));
    }
    let mut gs = net.groups().await?;
    let params = gs.params();
    let credential = gs.profile_key_credential(me, net.profile_key()).await.map_err(|e| anyhow!("own profile key credential: {e}"))?;
    let ops = groups::operations(&mk);
    let mut retried = false;
    let (change, info, approval) = loop {
        let info = gs.join_info(&link).await.map_err(link_error)?;
        if info.pending_admin_approval {
            // Asked before (on another device, or the answer of the server got lost).
            placeholder(core, &mut gs, &id, &info, url).await?;
            return Ok(json!({"thread": id, "state": "requested"}));
        }
        let mut actions = Actions { version: info.version + 1, ..Default::default() };
        let approval = match info.add_from_invite_link {
            AccessRequired::Any => {
                actions.add_members.push(ops.build_join_from_invite_link_action(&credential, &params));
                false
            }
            AccessRequired::Administrator => {
                actions.add_members_pending_admin_approval.push(ops.build_request_to_join_action(&credential, &params));
                true
            }
            _ => bail!("link_inactive"),
        };
        match gs.modify_from_link(&link, actions).await {
            Ok(change) => break (change, info, approval),
            Err(ServiceError::UnhandledResponseCode { status, .. }) if status.as_u16() == 409 && !retried => {
                debug!("group revision conflict while joining, reading the link again");
                retried = true;
            }
            Err(e) => return Err(link_error(e)),
        }
    };
    if approval {
        placeholder(core, &mut gs, &id, &info, url).await?;
        groups::system_message(core, &id, "join_requested");
        info!(group = %id, "asked to join through the invite link");
        return Ok(json!({"thread": id, "state": "requested"}));
    }
    if let Err(e) = groups::fetch_into_store(core, &mut gs, &mk).await {
        warn!(error = %e, "cannot fetch the joined group");
    }
    // The other members learn about us from the signed change.
    groups::send_update(&net, &mk, info.version + 1, Some(change.encode_to_vec()), &[]).await;
    let id = groups::refresh_from_store(core, &mk).await.unwrap_or(id);
    core.db.borrow().set_thread_field(&id, ThreadField::JoinRequested, 0i64.into())?;
    groups::system_message(core, &id, "member_joined");
    info!(group = %id, "joined through the invite link");
    Ok(json!({"thread": id, "state": "member"}))
}

/// The chat of a group we asked to join: what the link shows, no membership, the link kept for withdrawing.
async fn placeholder(core: &Rc<Core>, gs: &mut Groups, id: &str, info: &GroupJoinInfo, url: &str) -> Result<()> {
    let mk = parse(url)?.master_key;
    let avatar = preview_avatar(core, gs, &mk, id, &info.avatar).await;
    {
        let db = core.db.borrow();
        db.ensure_thread(id, "group", &info.title)?;
        // Asking to join shows a chat deleted earlier again.
        db.set_thread_field(id, ThreadField::Removed, 0i64.into())?;
        db.set_thread_field(id, ThreadField::Title, info.title.clone().into())?;
        db.set_thread_field(id, ThreadField::MasterKey, mk.to_vec().into())?;
        db.set_thread_field(id, ThreadField::Revision, i64::from(info.version).into())?;
        db.set_thread_field(id, ThreadField::Description, info.description_text.clone().unwrap_or_default().into())?;
        db.set_thread_field(id, ThreadField::MemberCount, i64::from(info.member_count).into())?;
        db.set_thread_field(id, ThreadField::Avatar, avatar.into())?;
        db.set_thread_field(id, ThreadField::InviteLink, url.trim().to_owned().into())?;
        db.set_thread_field(id, ThreadField::Left, 1i64.into())?;
        db.set_thread_field(id, ThreadField::IAmAdmin, 0i64.into())?;
        db.set_thread_field(id, ThreadField::JoinRequested, 1i64.into())?;
    }
    core.emit_thread(id);
    Ok(())
}

/// `group_join_cancel {group}` -> `{thread, state}`: withdraws our request and removes the placeholder chat
/// (`state:"cancelled"`); if an admin approved meanwhile, the group stays (`state:"member"`).
pub async fn cancel(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    Box::pin(cancel_impl(core, cmd)).await
}

async fn cancel_impl(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let id = cmd["group"].as_str().unwrap_or_default().to_owned();
    let url = core.db.borrow().thread_join_request(&id)?.ok_or_else(|| anyhow!("not_found"))?;
    let link = parse(&url)?;
    let mk = link.master_key;
    let net = core.net()?;
    let me = net.aci();
    let mut gs = net.groups().await?;
    let mut retried = false;
    loop {
        let info = gs.join_info(&link).await.map_err(link_error)?;
        if !info.pending_admin_approval {
            break;
        }
        let ops = groups::operations(&mk);
        let mut actions = Actions { version: info.version + 1, ..Default::default() };
        actions
            .delete_members_pending_admin_approval
            .push(ops.build_remove_requesting_member_action(me).map_err(|e| anyhow!("withdraw: {e}"))?);
        match gs.modify_from_link(&link, actions).await {
            Ok(_) => break,
            Err(ServiceError::UnhandledResponseCode { status, .. }) if status.as_u16() == 409 && !retried => {
                retried = true;
            }
            Err(e) => return Err(link_error(e)),
        }
    }
    // No request left: either it is withdrawn now, or an admin answered before.
    if let Ok(group) = gs.fetch(&mk).await {
        if group.is_member(&me) {
            core.store.save_group(mk, group).await?;
            let id = groups::refresh_from_store(core, &mk).await.unwrap_or(id);
            return Ok(json!({"thread": id, "state": "member"}));
        }
    }
    let _ = std::fs::remove_file(avatar_path(core, &id));
    core.db.borrow().delete_thread(&id)?;
    core.emit.emit("thread_removed", json!({"thread": id}));
    core.emit_unread_total();
    info!(group = %id, "request to join withdrawn");
    Ok(json!({"thread": id, "state": "cancelled"}))
}

/// A group message for a chat whose request to join is open: the answer of an admin. A decline is a signed
/// change that removes our request; an approval makes the group state readable for us. The system entry
/// takes the place of the generic "group updated" entry of the same message (same author and time).
pub(crate) async fn answer(core: &Rc<Core>, thread: &str, mk: &[u8; 32], dm: &DataMessage) {
    let Ok(net) = core.net() else { return };
    let me = net.aci();
    let ts = dm.timestamp.map(|t| t as i64).unwrap_or_else(now_ms);
    let change = dm
        .group_v2
        .as_ref()
        .and_then(|c| c.group_change.as_deref())
        .and_then(|bytes| proto::GroupChange::decode(bytes).ok())
        .and_then(|c| groups::operations(mk).decrypt_group_change(c).ok());
    let editor = change.as_ref().map(|c| c.editor.service_id_string()).unwrap_or_default();
    let declined = change.as_ref().is_some_and(|c| {
        c.changes.iter().any(|x| matches!(x, GroupChange::DeleteRequestingMember(a) if *a == me))
    });
    let own = editor == me.service_id_string();
    if declined {
        if let Err(e) = core.db.borrow().set_thread_field(thread, ThreadField::JoinRequested, 0i64.into()) {
            warn!(error = %e, "cannot store the declined request");
        }
        crate::receive::system_entry(core, thread, &editor, own, ts, 0, "join_request_declined");
        info!(group = %thread, "request to join declined");
        return;
    }
    if !is_member(core, mk, me).await {
        // The receive path of the service fetches groups it learns about; fetched here when it did not.
        let fetched = match net.groups().await {
            Ok(mut gs) => gs.fetch(mk).await.ok().filter(|g| g.is_member(&me)),
            Err(_) => None,
        };
        let Some(group) = fetched else {
            debug!(group = %thread, "request to join still open");
            return;
        };
        if let Err(e) = core.store.save_group(*mk, group).await {
            warn!(error = %e, "cannot store the joined group");
            return;
        }
    }
    groups::refresh_from_store(core, mk).await;
    crate::receive::system_entry(core, thread, &editor, own, ts, 0, "join_request_approved");
    info!(group = %thread, "request to join approved");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_link_forms() {
        let link = GroupInviteLink { master_key: [3; 32], password: vec![1, 2, 3, 4] };
        let url = link.to_url();
        assert_eq!(parse(&url).unwrap(), link);
        assert_eq!(parse(&format!("  {}\n", url.replacen("https://", "sgnl://", 1))).unwrap(), link);
        assert_eq!(parse("https://signal.group/").unwrap_err().to_string(), "invalid_link");
        assert_eq!(parse("https://example.org/#abc").unwrap_err().to_string(), "invalid_link");
    }
}
