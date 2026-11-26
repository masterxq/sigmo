# Schnittstelle Kern <-> Oberfläche

Der Rust-Kern (`core/sigmo-ffi`) und die C++-Seite (`src/bridge/CoreBridge`) tauschen JSON aus. Das hält die
cxx-Brücke klein und erlaubt eine Attrappe (`MockCore`) für die Oberflächenentwicklung ohne Signal-Konto.

## Brücke (cxx)

```rust
// Rust stellt bereit
fn sigmo_core_start(data_dir: &str, db_key: &str, sink: UniquePtr<EventSink>) -> Result<Box<CoreHandle>>;
impl CoreHandle {
    fn command(&self, json: &str) -> u64;   // asynchron, liefert die Befehls-ID; Ergebnis als Ereignis "result"
    fn query(&self, json: &str) -> String;  // synchron, nur lesend, aus dem Qt-Hauptthread; antwortet sofort aus der DB
    fn shutdown(&self);                     // sauber beenden (blockiert höchstens 2 s)
}
// C++ stellt bereit
class EventSink { void deliver(rust::Str json) const; };  // wird aus dem Kern-Thread gerufen
```

`EventSink::deliver` darf nur kopieren und per `QMetaObject::invokeMethod(..., Qt::QueuedConnection)` in den
Hauptthread weiterreichen.

## Bezeichner

- Thread: `"c:<aci-uuid>"` (Einzelchat), `"g:<group-id-hex>"` (Gruppe v2, Gruppen-ID = 32 Byte hex), `"n:self"` (Notiz an mich).
- Nachricht: Signal kennt eine Nachricht über (Autor-ACI, Sendezeitstempel ms). Lokal zusätzlich `id` (int64, Zeilen-ID).
- Zeiten: Millisekunden seit Epoche (int64).
- Dateien: absolute Pfade.

## Befehle (`command`)

Jeder Befehl ist ein Objekt mit `"cmd"`. Der Kern antwortet mit `{"ev":"result","id":<id>,"ok":true|false,"error":"...","data":{...}}`.

| cmd | Felder | Wirkung / Folgeereignisse |
|---|---|---|
| `link_secondary` | `device_name` | `provisioning_url {url}` (als QR anzeigen), dann `account_state` |
| `register_primary` | `phone` (E.164), `captcha` (optional), `transport` `sms`/`voice` | `registration {step, ...}`; Sitzung bleibt erhalten, `voice` danach in derselben Sitzung |
| `confirm_code` | `code`, `pin` (optional) | `account_state` |
| `set_pin` | `pin` | Signal-PIN (SVR) setzen |
| `logout` | | Konto lokal entfernen |
| `devices` | | `result.data.devices [{id, name, created, last_seen}]` |
| `unlink_device` | `device_id` | |
| `connect` | `mode` `persistent`/`drain` | `connection`; bei `drain` nach `queue_empty` selbst trennen |
| `disconnect` | | `connection {state:"offline"}` |
| `send` | `thread`, `body`, `quote` `{author, ts}` (optional), `attachments` `[path]`, `local_id` | `message_new` sofort (Status `pending`), später `message_updated` |
| `react` | `thread`, `target_author`, `target_ts`, `emoji`, `remove` | `message_updated` |
| `edit` | `thread`, `target_ts`, `body` | `message_updated` (nur eigene, Signal-Grenze 24 h) |
| `delete` | `thread`, `target_author`, `target_ts`, `scope` `me`/`everyone` | `message_updated` bzw. `message_removed` |
| `mark_read` | `thread`, `up_to_ts` | Lesebestätigungen senden, `thread_updated`, `unread_total` |
| `typing` | `thread`, `started` | |
| `set_draft` | `thread`, `text` | |
| `thread_delete` | `thread` | Verlauf lokal löschen, `thread_removed` |
| `thread_archive` | `thread`, `archived` | |
| `thread_mute` | `thread`, `until` (0 = aus, -1 = immer) | |
| `group_create` | `title`, `members` `[aci]`, `avatar` (Pfad, optional) | `thread_updated`, `result.data.thread` |
| `group_update` | `group`, `title`/`description`/`avatar` (je optional; `avatar:""` entfernt) | `group_updated` |
| `group_add_members` | `group`, `members` `[aci]` | |
| `group_remove_member` | `group`, `member` | |
| `group_leave` | `group` | |
| `profile_set` | `given_name`, `family_name`, `about`, `avatar` (Pfad, `""` entfernt, fehlt = unverändert) | `profile_updated` |
| `contact_lookup` | `phone` oder `username` | `result.data {aci, name}` oder Fehler `not_found` |
| `attachment_download` | `message_id`, `index` | `message_updated` |
| `block` | `aci` oder `group`, `blocked` | |
| `verify_identity` | `aci`, `verified` | |

## Ereignisse (`EventSink::deliver`)

| ev | Felder |
|---|---|
| `account_state` | `state` `unregistered`/`linking`/`registering`/`registered`, `number`, `aci`, `device_id`, `primary` |
| `provisioning_url` | `url` |
| `registration` | `step` `captcha_required`/`code_sent`/`voice_available` `{in_seconds}`/`pin_required`/`failed`, `message` |
| `connection` | `state` `offline`/`connecting`/`online`/`draining`, `error` |
| `queue_empty` | |
| `message_new` | `message` (siehe unten) |
| `message_updated` | `message` |
| `message_removed` | `thread`, `id` |
| `thread_updated` | `thread` (siehe unten) |
| `thread_removed` | `thread` |
| `typing` | `thread`, `author`, `started` |
| `unread_total` | `count` |
| `notify` | `thread`, `message_id`, `title`, `body`, `sender_name`, `avatar` - nur für neue, nicht stumme, ungelesene Nachrichten von anderen |
| `notify_clear` | `thread` - auf anderem Gerät gelesen |
| `profile_updated` | `profile` |
| `group_updated` | `thread` |
| `identity_changed` | `aci` |
| `call_incoming` | `thread`, `video` - Platzhalter, Anrufe noch nicht umgesetzt |
| `error` | `scope`, `message` |

## Abfragen (`query`)

Objekt mit `"q"`; Antwort ist JSON.

| q | Felder | Antwort |
|---|---|---|
| `account` | | wie `account_state` |
| `threads` | `archived` (bool) | `[thread]`, sortiert nach letzter Aktivität |
| `thread` | `thread` | `thread` |
| `messages` | `thread`, `before_id` (optional), `limit` | `[message]`, neueste zuletzt |
| `message` | `id` | `message` |
| `contacts` | `filter` (optional) | `[{aci, name, number, username, avatar, blocked}]` |
| `profile` | | `{given_name, family_name, about, avatar, number, username}` |
| `group` | `group` | `{thread, title, description, avatar, members [{aci, name, role}], pending [...], invite_link, i_am_admin}` |
| `identity` | `aci` | `{safety_number, verified}` |

## Objekte

```json
thread = {
  "id": "c:…", "kind": "contact|group|self", "title": "…", "avatar": "/pfad|''",
  "last_ts": 0, "last_snippet": "…", "last_author": "…", "unread": 0,
  "muted_until": 0, "archived": false, "draft": "", "typing": [], "blocked": false,
  "left": false, "member_count": 0
}
message = {
  "id": 1, "thread": "c:…", "author": "<aci>", "author_name": "…", "outgoing": true,
  "ts": 0, "ts_server": 0, "status": "pending|sent|delivered|read|failed|received",
  "body": "…", "edited": false, "deleted": false, "kind": "text|system|call",
  "quote": {"author": "<aci>", "author_name": "…", "ts": 0, "body": "…"} | null,
  "reactions": [{"emoji": "👍", "count": 2, "mine": true, "authors": ["…"]}],
  "attachments": [{"index": 0, "mime": "image/jpeg", "file": "/pfad|''", "thumb": "/pfad|''",
                   "width": 0, "height": 0, "size": 0, "name": "…", "state": "remote|loading|ready|failed"}],
  "expires_in": 0
}
```
