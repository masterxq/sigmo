// SPDX-License-Identifier: AGPL-3.0-or-later
//! Attachment download: CDN fetch and decryption (presage), file under `<data_dir>/attachments`,
//! thumbnail for pictures, state `remote` -> `loading` -> `ready`/`failed` in the message's attachment list.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use presage::libsignal_service::prelude::ProtobufMessage;
use presage::libsignal_service::proto::AttachmentPointer;
use serde_json::{json, Value};
use tracing::{debug, warn};

use crate::core::Core;

thread_local! {
    /// Downloads in flight (message id, index); everything runs on the core thread.
    static RUNNING: RefCell<HashSet<(i64, u64)>> = RefCell::new(HashSet::new());
}

struct Running((i64, u64));

impl Running {
    fn start(key: (i64, u64)) -> Option<Self> {
        RUNNING.with(|r| r.borrow_mut().insert(key)).then_some(Running(key))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.with(|r| r.borrow_mut().remove(&self.0));
    }
}

/// Number of downloads in flight.
pub fn downloads_running() -> usize {
    RUNNING.with(|r| r.borrow().len())
}

fn index_of(a: &Value) -> Option<u64> {
    a["index"].as_u64()
}

/// Whether an attachment is fetched without asking: pictures, stickers and voice notes up to `max_bytes`; on a
/// metered network only voice notes.
pub fn wants_auto_download(a: &Value, max_bytes: u64, metered: bool) -> bool {
    let mime = a["mime"].as_str().unwrap_or_default();
    let size = a["size"].as_u64().unwrap_or(u64::MAX);
    let voice = a["voice_note"].as_bool() == Some(true);
    let kind_ok = if metered {
        voice
    } else {
        mime.starts_with("image/") || mime.starts_with("audio/") || a["sticker"].as_bool() == Some(true)
    };
    kind_ok && size <= max_bytes && a["state"].as_str() == Some("remote")
}

/// File name extension: from the original name, else from the MIME type.
pub fn extension(name: &str, mime: &str) -> String {
    let from_name = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty() && e.len() <= 8 && e.chars().all(|c| c.is_ascii_alphanumeric()));
    if let Some(e) = from_name {
        return e.to_ascii_lowercase();
    }
    match mime {
        "image/jpeg" => "jpg".into(),
        "audio/aac" => "aac".into(),
        "audio/mpeg" => "mp3".into(),
        "text/x-signal-plain" => "txt".into(),
        _ => mime_guess::get_mime_extensions_str(mime)
            .and_then(|e| e.first())
            .map(|e| (*e).to_owned())
            .unwrap_or_else(|| "bin".into()),
    }
}

fn file_path(dir: &Path, message_id: i64, index: u64, ext: &str) -> PathBuf {
    dir.join(format!("{message_id}_{index}.{ext}"))
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(path).with_context(|| format!("cannot write {}", path.display()))?;
    f.write_all(bytes)?;
    Ok(())
}

/// Updates fields of one attachment entry and emits `message_updated`.
fn update(core: &Core, message_id: i64, index: u64, f: impl FnOnce(&mut Value)) {
    {
        let db = core.db.borrow();
        let Ok(mut list) = db.attachments_raw(message_id) else { return };
        let Some(a) = list.iter_mut().find(|a| index_of(a) == Some(index)) else { return };
        f(a);
        if let Err(e) = db.set_attachments(message_id, &list) {
            warn!(error = %e, "cannot store attachment state");
        }
    }
    core.emit_message(message_id, false);
}

/// Command `attachment_download {message_id, index}`.
pub async fn attachment_download(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    Box::pin(attachment_download_impl(core, cmd)).await
}

async fn attachment_download_impl(core: &Rc<Core>, cmd: &Value) -> Result<Value> {
    let message_id = cmd["message_id"].as_i64().ok_or_else(|| anyhow!("missing message_id"))?;
    let index = cmd["index"].as_u64().ok_or_else(|| anyhow!("missing index"))?;
    let entry = {
        let db = core.db.borrow();
        db.attachments_raw(message_id)?.into_iter().find(|a| index_of(a) == Some(index))
    };
    let Some(entry) = entry else { bail!("not_found") };
    if entry["state"].as_str() == Some("ready") && Path::new(entry["file"].as_str().unwrap_or_default()).exists() {
        return Ok(json!({"file": entry["file"]}));
    }
    let Some(_running) = Running::start((message_id, index)) else {
        return Ok(json!({"already": true}));
    };
    let file = download(core, message_id, index, &entry).await?;
    Ok(json!({"file": file}))
}

/// Downloads every small picture, sticker and voice note of a new message in the background.
pub fn auto_download(core: &Rc<Core>, message_id: i64) {
    let max = crate::options::current(core).auto_download_max_bytes;
    let metered = core.metered.get();
    let list = core.db.borrow().attachments_raw(message_id).unwrap_or_default();
    for a in list.into_iter().filter(|a| wants_auto_download(a, max, metered)) {
        let Some(index) = index_of(&a) else { continue };
        let Some(running) = Running::start((message_id, index)) else { continue };
        let core = core.clone();
        tokio::task::spawn_local(async move {
            let _running = running;
            if let Err(e) = download(&core, message_id, index, &a).await {
                debug!(message_id, index, error = %e, "automatic attachment download failed");
            }
        });
    }
}

async fn download(core: &Rc<Core>, message_id: i64, index: u64, entry: &Value) -> Result<String> {
    let pointer = entry["_pointer"].as_str().ok_or_else(|| anyhow!("attachment has no pointer"))?;
    let pointer = AttachmentPointer::decode(base64::engine::general_purpose::STANDARD.decode(pointer)?.as_slice())?;
    let net = core.net()?;
    let epoch = core.epoch.get();
    update(core, message_id, index, |a| a["state"] = json!("loading"));
    let result = async {
        let plain = net.get_attachment(&pointer).await?;
        if core.epoch.get() != epoch {
            bail!("account removed");
        }
        store(core, message_id, index, entry, plain).await
    }
    .await;
    if core.epoch.get() != epoch {
        return result.map(|s| s.file);
    }
    match result {
        Ok(Stored { file, thumb, width: w, height: h, size, duration_ms }) => {
            update(core, message_id, index, |a| {
                a["state"] = json!("ready");
                a["file"] = json!(file);
                a["thumb"] = json!(thumb);
                a["size"] = json!(size);
                if w > 0 && h > 0 {
                    a["width"] = json!(w);
                    a["height"] = json!(h);
                }
                if let Some(ms) = duration_ms {
                    a["duration_ms"] = json!(ms);
                }
            });
            Ok(file)
        }
        Err(e) => {
            update(core, message_id, index, |a| a["state"] = json!("failed"));
            Err(e)
        }
    }
}

/// A downloaded attachment on disk.
struct Stored {
    file: String,
    thumb: String,
    width: u32,
    height: u32,
    size: usize,
    duration_ms: Option<u64>,
}

/// Writes the plaintext and, for pictures, a thumbnail; audio gets its playing time.
async fn store(core: &Core, message_id: i64, index: u64, entry: &Value, plain: Vec<u8>) -> Result<Stored> {
    let dir = core.attachments_dir();
    std::fs::create_dir_all(&dir)?;
    let mime = entry["mime"].as_str().unwrap_or_default().to_owned();
    let ext = extension(entry["name"].as_str().unwrap_or_default(), &mime);
    let path = file_path(&dir, message_id, index, &ext);
    let thumb_path = dir.join(format!("{message_id}_{index}.thumb.jpg"));
    let size = plain.len();
    let is_image = mime.starts_with("image/");
    let is_audio = mime.starts_with("audio/");
    // Decoding and scaling pictures is CPU work; keep the core thread free.
    let (path2, thumb2) = (path.clone(), thumb_path.clone());
    let (thumb, w, h, duration_ms) =
        tokio::task::spawn_blocking(move || -> Result<(String, u32, u32, Option<u64>)> {
            write_private(&path2, &plain)?;
            if is_audio {
                return Ok((String::new(), 0, 0, crate::audio::duration_ms(&plain)));
            }
            if !is_image {
                return Ok((String::new(), 0, 0, None));
            }
            match crate::media::thumbnail(&plain) {
                Ok((jpeg, w, h)) => {
                    write_private(&thumb2, &jpeg)?;
                    Ok((thumb2.display().to_string(), w, h, None))
                }
                Err(e) => {
                    debug!(error = %e, "no thumbnail");
                    Ok((String::new(), 0, 0, None))
                }
            }
        })
        .await
        .map_err(|e| anyhow!("attachment task: {e}"))??;
    Ok(Stored { file: path.display().to_string(), thumb, width: w, height: h, size, duration_ms })
}

/// Removes the files of a message's attachments (for callers deleting messages). Only files inside `dir` are
/// touched: outgoing attachments point at the user's own files, which must stay.
pub fn remove_files(dir: &std::path::Path, attachments: &[Value]) {
    for a in attachments {
        for k in ["file", "thumb"] {
            if let Some(p) = a[k].as_str().filter(|p| !p.is_empty()) {
                let p = std::path::Path::new(p);
                if p.starts_with(dir) && !p.components().any(|c| c == std::path::Component::ParentDir) {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use presage::libsignal_service::attachment_cipher::{decrypt_in_place, encrypt_in_place};

    #[test]
    fn auto_download_rules() {
        let max = 2 * 1024 * 1024;
        let img = json!({"index": 0, "mime": "image/jpeg", "size": 1000, "state": "remote"});
        assert!(wants_auto_download(&img, max, false));
        assert!(!wants_auto_download(&img, 0, false), "0 switches it off");
        assert!(!wants_auto_download(&img, max, true), "metered: no pictures");
        let big = json!({"index": 0, "mime": "image/jpeg", "size": max + 1, "state": "remote"});
        assert!(!wants_auto_download(&big, max, false));
        let pdf = json!({"index": 0, "mime": "application/pdf", "size": 10, "state": "remote"});
        assert!(!wants_auto_download(&pdf, max, false));
        let voice = json!({"index": 0, "mime": "audio/aac", "size": 10, "state": "remote", "voice_note": true});
        assert!(wants_auto_download(&voice, max, false));
        assert!(wants_auto_download(&voice, max, true), "metered: voice notes");
        let done = json!({"index": 0, "mime": "image/png", "size": 10, "state": "ready"});
        assert!(!wants_auto_download(&done, max, false));
    }

    #[test]
    fn extensions() {
        assert_eq!(extension("Report.PDF", "application/pdf"), "pdf");
        assert_eq!(extension("", "image/jpeg"), "jpg");
        assert_eq!(extension("", "image/png"), "png");
        assert_eq!(extension("../../evil", "application/x-unknown-thing"), "bin");
        assert_eq!(extension("a.tar.gz", ""), "gz");
    }

    #[test]
    fn cipher_roundtrip() {
        // The attachment cipher presage uses for downloads: AES-256-CBC + HMAC-SHA256, 64 byte key.
        let key = [9u8; 64];
        let iv = [3u8; 16];
        let plain = b"hello attachment".to_vec();
        let mut buf = plain.clone();
        encrypt_in_place(iv, key, &mut buf);
        assert_ne!(buf, plain);
        decrypt_in_place(key, &mut buf).unwrap();
        assert_eq!(buf, plain);
        let mut bad = plain.clone();
        encrypt_in_place(iv, key, &mut bad);
        let n = bad.len();
        bad[n - 1] ^= 1;
        assert!(decrypt_in_place(key, &mut bad).is_err());
    }
}
