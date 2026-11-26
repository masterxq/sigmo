// SPDX-License-Identifier: AGPL-3.0-or-later
//! Safety numbers (ACI based, fingerprint version 2 as used by current Signal clients).

use anyhow::Result;
use presage::libsignal_service::protocol::{Fingerprint, IdentityKey};
use uuid::Uuid;

const FINGERPRINT_VERSION: u32 = 2;
const FINGERPRINT_ITERATIONS: u32 = 5200;

/// Formats the 60 digit safety number in blocks of five.
pub fn safety_number(own_aci: &str, own_key: &[u8], their_aci: &str, their_key: &[u8]) -> Result<String> {
    let own_id = Uuid::parse_str(own_aci)?;
    let their_id = Uuid::parse_str(their_aci)?;
    let fp = Fingerprint::new(
        FINGERPRINT_VERSION,
        FINGERPRINT_ITERATIONS,
        own_id.as_bytes(),
        &IdentityKey::decode(own_key)?,
        their_id.as_bytes(),
        &IdentityKey::decode(their_key)?,
    )
    .map_err(|e| anyhow::anyhow!("fingerprint: {e:?}"))?;
    let digits = fp.display_string().map_err(|e| anyhow::anyhow!("fingerprint: {e:?}"))?;
    Ok(digits
        .as_bytes()
        .chunks(5)
        .map(|c| std::str::from_utf8(c).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(" "))
}
