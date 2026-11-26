// SPDX-License-Identifier: AGPL-3.0-or-later
//! Groups v2: mirror of presage's group cache into the timeline, and group management through
//! libsignal-service's GroupsManager (presage has no API for it).

use std::rc::Rc;

use anyhow::{bail, Result};
use presage::libsignal_service::groups_v2::Role;
use presage::libsignal_service::proto::GroupContextV2;
use presage::model::groups::Group;
use presage::store::ContentsStore;
use serde_json::{json, Value};
use tracing::warn;

use crate::core::Core;
use crate::ids;
use crate::timeline::ThreadField;

pub async fn create(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn update(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn add_members(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn remove_member(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }
pub async fn leave(_core: &Rc<Core>, _cmd: &Value) -> Result<Value> { bail!("not_implemented") }

/// Mirrors all groups of the presage store (after linking or start).
pub async fn sync_all_from_store(core: &Rc<Core>) {
    let groups = match core.store.groups().await {
        Ok(it) => it.filter_map(|g| g.ok()).collect::<Vec<_>>(),
        Err(e) => {
            warn!(error = %e, "cannot list groups");
            return;
        }
    };
    for (mk, group) in groups {
        apply_group(core, &mk, &group, false).await;
    }
}

/// Mirrors one group from the presage store; returns its thread id.
pub async fn refresh_from_store(core: &Rc<Core>, master_key: &[u8; 32]) -> Option<String> {
    let group = core.store.group(*master_key).await.ok().flatten()?;
    Some(apply_group(core, master_key, &group, true).await)
}

async fn apply_group(core: &Rc<Core>, mk: &[u8; 32], group: &Group, emit: bool) -> String {
    let id = ids::group_thread(mk);
    let self_aci = core.db.borrow().self_aci().to_owned();
    let left = core.store.is_group_left(*mk).await.unwrap_or(false) || !group.members.iter().any(|m| m.aci.service_id_string() == self_aci);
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
    let i_am_admin = group
        .members
        .iter()
        .any(|m| m.aci.service_id_string() == self_aci && m.role == Role::Administrator);
    let invite_link = if group.invite_link_password.is_empty() {
        String::new()
    } else {
        presage::libsignal_service::groups_v2::GroupInviteLink { master_key: *mk, password: group.invite_link_password.clone() }
            .to_url()
    };
    {
        let db = core.db.borrow();
        let _ = db.ensure_thread(&id, "group", &group.title);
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
        set(ThreadField::InviteLink, invite_link.into());
        set(ThreadField::Left, i64::from(left).into());
        if let Some(t) = &group.disappearing_messages_timer {
            let _ = db.set_expire_timer(&id, i64::from(t.duration));
        }
    }
    update_avatar(core, mk, &id, &group.avatar, group.revision).await;
    if emit {
        core.emit_thread(&id);
        core.emit.emit("group_updated", json!({"thread": id}));
    }
    id
}

/// Downloads the group avatar when its CDN key changed.
async fn update_avatar(core: &Rc<Core>, mk: &[u8; 32], id: &str, key: &str, revision: u32) {
    let kv_key = format!("group_avatar_key:{id}");
    let known = core.db.borrow().kv_get(&kv_key).ok().flatten().unwrap_or_default();
    if known == key {
        return;
    }
    let path = core.avatars_dir().join(format!("{}.img", id.replace(':', "_")));
    if key.is_empty() {
        let _ = std::fs::remove_file(&path);
        let db = core.db.borrow();
        let _ = db.set_thread_field(id, ThreadField::Avatar, String::new().into());
        let _ = db.kv_set(&kv_key, key);
        return;
    }
    let Ok(mut manager) = core.manager() else { return };
    let context = GroupContextV2 { master_key: Some(mk.to_vec()), revision: Some(revision), group_change: None };
    match manager.retrieve_group_avatar(context).await {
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
