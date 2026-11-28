// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sticker packs: the installed packs, their pictures as files for the interface, and stickers to send.
//!
//! The packs live in the protocol store: the primary device announces every installed pack (also in answer to
//! the configuration request after linking) and presage downloads it whole. Installing a pack here goes the same
//! way and tells the other devices.

use std::path::PathBuf;
use std::rc::Rc;

use anyhow::{anyhow, Context, Result};
use presage::store::{ContentsStore, Sticker};
use serde_json::{json, Value};

use crate::core::Core;

/// A sticker picked to send.
pub(crate) struct Outgoing {
    /// Pack id and key (hex).
    pub pack_id: String,
    pub pack_key: String,
    pub id: u32,
    pub emoji: String,
    /// The picture, written for sending and for the own message.
    pub file: String,
}

fn dir(core: &Core) -> PathBuf {
    core.config.data_dir.join("stickers")
}

/// The picture of a sticker of an installed pack as a file (written once). None when the pack has no bytes for it.
fn export(core: &Core, pack: &str, sticker: &Sticker) -> Option<String> {
    let bytes = sticker.bytes.as_ref()?;
    let mime = sticker.content_type.as_deref().filter(|m| !m.is_empty()).unwrap_or("image/webp");
    let path = dir(core).join(format!("{pack}_{}.{}", sticker.id, crate::attachments::extension("", mime)));
    if !path.exists() {
        let written = std::fs::create_dir_all(dir(core)).map_err(anyhow::Error::from)
            .and_then(|()| crate::attachments::write_private(&path, bytes));
        if let Err(e) = written {
            tracing::warn!(error = %e, "cannot write sticker");
            return None;
        }
    }
    Some(path.display().to_string())
}

fn hex_arg(v: &Value, key: &str) -> Result<Vec<u8>> {
    hex::decode(v[key].as_str().unwrap_or_default()).map_err(|_| anyhow!("invalid {key}"))
}

/// Command `sticker_packs`: the installed packs with their stickers
/// (`{packs: [{id, title, author, cover, stickers: [{id, emoji, file}]}]}`).
pub async fn packs(core: &Rc<Core>) -> Result<Value> {
    let mut out = Vec::new();
    for pack in core.store.sticker_packs().await.context("sticker packs")? {
        let pack = pack.context("sticker pack")?;
        let id = hex::encode(&pack.id);
        let stickers: Vec<Value> = pack
            .manifest
            .stickers
            .iter()
            .filter_map(|s| Some(json!({"id": s.id, "emoji": s.emoji.clone().unwrap_or_default(), "file": export(core, &id, s)?})))
            .collect();
        if stickers.is_empty() {
            continue;
        }
        let cover = pack
            .manifest
            .cover
            .as_ref()
            .and_then(|c| stickers.iter().find(|s| s["id"] == c.id))
            .unwrap_or(&stickers[0])["file"]
            .clone();
        out.push(json!({
            "id": id,
            "title": pack.manifest.title,
            "author": pack.manifest.author,
            "cover": cover,
            "stickers": stickers,
        }));
    }
    tracing::debug!(packs = out.len(), "sticker packs listed");
    Ok(json!({"packs": out}))
}

/// The sticker `{pack_id, sticker_id}` of an installed pack, ready to send.
pub(crate) async fn outgoing(core: &Rc<Core>, v: &Value) -> Result<Outgoing> {
    let pack_id = hex_arg(v, "pack_id")?;
    let sticker_id = v["sticker_id"].as_u64().ok_or_else(|| anyhow!("missing sticker_id"))?;
    let pack = core.store.sticker_pack(&pack_id).await.context("sticker pack")?.ok_or_else(|| anyhow!("not_found"))?;
    let hex_id = hex::encode(&pack.id);
    let sticker = pack.manifest.stickers.iter().find(|s| u64::from(s.id) == sticker_id).ok_or_else(|| anyhow!("not_found"))?;
    let file = export(core, &hex_id, sticker).ok_or_else(|| anyhow!("not_found"))?;
    Ok(Outgoing {
        pack_id: hex_id,
        pack_key: hex::encode(&pack.key),
        id: sticker.id,
        emoji: sticker.emoji.clone().unwrap_or_default(),
        file,
    })
}

/// Command `sticker_pack_install {message_id, index}` (the pack of a received sticker) or `{pack_id, pack_key}`
/// (hex, from a sticker pack link): downloads the pack and tells our other devices.
pub async fn install(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    core.require_registered()?;
    let (id, key) = match cmd["message_id"].as_i64() {
        Some(message_id) => {
            let index = cmd["index"].as_u64().unwrap_or(0);
            let list = core.db.borrow().attachments_raw(message_id)?;
            let a = list.iter().find(|a| a["index"].as_u64() == Some(index)).ok_or_else(|| anyhow!("not_found"))?;
            (hex_arg(a, "pack_id")?, hex_arg(a, "_pack_key")?)
        }
        None => (hex_arg(cmd, "pack_id")?, hex_arg(cmd, "pack_key")?),
    };
    if id.is_empty() || key.is_empty() {
        anyhow::bail!("not_found");
    }
    if core.store.sticker_pack(&id).await.context("sticker pack")?.is_some() {
        return Ok(json!({"pack_id": hex::encode(&id), "already": true}));
    }
    tracing::info!("installing a sticker pack");
    let mut net = core.net()?;
    net.install_sticker_pack(&id, &key).await?;
    Ok(json!({"pack_id": hex::encode(&id)}))
}
