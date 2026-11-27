use libsignal_service::{prelude::Content, protocol::ServiceId};

use crate::model::contacts::Contact;

#[derive(Debug)]
pub enum Received {
    /// when the receive loop is empty, happens when opening the websocket for the first time
    /// once you're done synchronizing all pending messages for this registered client.
    QueueEmpty,

    /// Got contacts (only applies if linked to a primary device
    /// Contacts can be later queried in the store.
    Contacts {
        /// Whether the primary device sent all its contacts.
        complete: bool,
        /// Sigmo: the contacts of the sync (also saved in the store), or `None` when the list could not be
        /// downloaded or read. Entries without an ACI or that do not parse are skipped (and logged).
        contacts: Option<Vec<Contact>>,
    },

    // Failed to receive a message from the specified service ID.
    // A session reset with the contact may fix this.
    DecryptionError(ServiceId),

    /// Incoming decrypted message with metadata and content
    Content(Box<Content>),
}
