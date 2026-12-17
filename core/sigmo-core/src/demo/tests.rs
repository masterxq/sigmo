// SPDX-License-Identifier: AGPL-3.0-or-later
//! The demo core through its public interface: start, commands, events and queries, as the application uses it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::core::{start_demo, CoreHandle, EventSink};

#[derive(Clone, Default)]
struct Events(Arc<Mutex<Vec<Value>>>);

impl EventSink for Events {
    fn deliver(&self, json: &str) {
        self.0.lock().unwrap().push(serde_json::from_str(json).unwrap());
    }
}

struct Demo {
    _dir: tempfile::TempDir,
    core: CoreHandle,
    events: Events,
}

impl Demo {
    fn start(options: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let events = Events::default();
        let core = start_demo(dir.path(), &options.to_string(), Box::new(events.clone())).unwrap();
        Self { _dir: dir, core, events }
    }

    /// Stops the core and starts it again on the same directory.
    fn restart(self, options: Value) -> Self {
        let Demo { _dir, core, .. } = self;
        assert!(core.shutdown());
        drop(core);
        let events = Events::default();
        let core = start_demo(_dir.path(), &options.to_string(), Box::new(events.clone())).unwrap();
        Self { _dir, core, events }
    }

    fn q(&self, q: Value) -> Value {
        serde_json::from_str(&self.core.query(&q.to_string())).unwrap()
    }

    /// Waits for the first event (from the start on) matching `f`.
    fn wait(&self, what: &str, f: impl Fn(&Value) -> bool) -> Value {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(e) = self.events.0.lock().unwrap().iter().find(|e| f(e)) {
                return e.clone();
            }
            assert!(Instant::now() < until, "no event: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Runs a command and waits for its result.
    fn cmd(&self, cmd: Value) -> Value {
        let id = self.core.command(&cmd.to_string());
        self.wait(&format!("result of {cmd}"), |e| e["ev"] == "result" && e["id"] == id)
    }

    fn thread_of(&self, title: &str) -> Value {
        let mut all = self.q(json!({"q": "threads"})).as_array().unwrap().clone();
        all.extend(self.q(json!({"q": "threads", "archived": true})).as_array().unwrap().clone());
        all.into_iter().find(|t| t["title"] == title).unwrap_or_else(|| panic!("no thread {title}"))
    }

    fn connect(&self) {
        assert_eq!(self.cmd(json!({"cmd": "connect", "mode": "persistent"}))["ok"], true);
        self.wait("queue_empty", |e| e["ev"] == "queue_empty");
    }
}

#[test]
fn sample_account_is_complete_at_start() {
    let d = Demo::start(json!({}));
    let account = d.q(json!({"q": "account"}));
    assert_eq!(account["state"], "registered");
    assert_eq!(account["primary"], false);
    let profile = d.q(json!({"q": "profile"}));
    assert_eq!((profile["given_name"].as_str(), profile["about"].as_str()), (Some("Alex"), Some("Unterwegs mit dem Rad")));
    assert!(!profile["avatar"].as_str().unwrap().is_empty());

    let mia = d.thread_of("Mia Hoffmann");
    assert_eq!(mia["unread"], 2);
    assert!(!mia["avatar"].as_str().unwrap().is_empty());
    let hike = d.thread_of("Wandergruppe Harz");
    assert_eq!((hike["unread"].as_i64(), hike["member_count"].as_i64()), (Some(5), Some(5)));
    let group = d.q(json!({"q": "group", "group": hike["id"]}));
    assert_eq!(group["pending"].as_array().unwrap().len(), 1);
    assert!(group["i_am_admin"].as_bool().unwrap());
    assert!(!group["invite_link"].as_str().unwrap().is_empty());
    assert_eq!(d.thread_of("Familie")["muted_until"], -1);
    assert_eq!(d.thread_of("David Becker")["archived"], true);
    assert_eq!(d.thread_of("Finn Wolf")["draft"], "Kannst du mir die Adresse vom");
    assert_eq!(d.thread_of("Lena Fischer")["expire_timer"], 604800);
    assert_eq!(d.thread_of("+4915100000114")["kind"], "contact");
    assert_eq!(d.q(json!({"q": "unread_total"})), 7);

    // Attachments came through the download path; one file stays remote.
    let messages = d.q(json!({"q": "messages", "thread": mia["id"], "limit": 100}));
    let attachments: Vec<&Value> =
        messages.as_array().unwrap().iter().flat_map(|m| m["attachments"].as_array().unwrap()).collect();
    assert!(attachments.iter().all(|a| a["state"] == "ready"), "{attachments:?}");
    assert!(attachments.iter().any(|a| a["voice_note"] == true && a["duration_ms"] == 7400));
    assert!(attachments.iter().any(|a| a["sticker"] == true));
    let messages = messages.as_array().unwrap();
    assert!(messages.iter().any(|m| m["edited"] == true && m["body"] == "Und O-Saft, falls du keinen hast"));
    assert!(messages.iter().any(|m| m["quote"].is_object()));
    assert!(messages.iter().any(|m| m["outgoing"] == true && m["status"] == "read"));
    let jonas = d.q(json!({"q": "messages", "thread": d.thread_of("Jonas Weber")["id"]}));
    let jonas = jonas.as_array().unwrap();
    assert!(jonas.iter().any(|m| m["deleted"] == true));
    assert!(jonas.iter().any(|m| m["attachments"][0]["state"] == "remote"));
    assert_eq!(jonas.last().unwrap()["status"], "delivered");
    assert!(messages.iter().any(|m| m["kind"] == "system" && m["body"] == "identity_changed"));
    // Receipts and system entries of the past do not move older chats up.
    let emma = d.thread_of("Emma Klein");
    let threads = d.q(json!({"q": "threads"}));
    let position = |id: &Value| threads.as_array().unwrap().iter().position(|t| &t["id"] == id).unwrap();
    assert!(position(&emma["id"]) > position(&d.thread_of("Lena Fischer")["id"]));
    // The message that fails goes to a named contact.
    assert_eq!(d.thread_of("Robert Kühn")["last_snippet"], "Bist du noch dabei?");

    // Contacts: names from the address book and profiles, a blocked one, a number without name.
    let contacts = d.q(json!({"q": "contacts"}));
    let contacts = contacts.as_array().unwrap();
    let find = |name: &str| contacts.iter().find(|c| c["name"] == name).cloned();
    assert_eq!(find("Tobias Lang").unwrap()["blocked"], true);
    assert_eq!(find("Clara Wagner").unwrap()["number"], "+4915100000105");
    assert!(!find("Clara Wagner").unwrap()["avatar"].as_str().unwrap().is_empty());
    assert_eq!(find("Clara Wagner").unwrap()["about"], "Fotografie und Berge");
    let sync = d.q(json!({"q": "sync_state"}));
    for what in ["contacts", "groups", "blocked", "config"] {
        assert_eq!(sync[what]["state"], "done", "{what}");
    }
    assert_eq!(d.q(json!({"q": "search", "text": "brocken"})).as_array().unwrap().len(), 1);
    // No events while the account was filled.
    assert!(!d.events.0.lock().unwrap().iter().any(|e| e["ev"] == "notify"));
}

#[test]
fn keepalive_answers_on_a_live_connection_only() {
    let d = Demo::start(json!({}));
    // Without a connection there is nothing to keep alive: the caller has to connect.
    let r = d.cmd(json!({"cmd": "keepalive"}));
    assert_eq!(r["ok"], false);
    assert_eq!(r["error"], "not_connected");
    d.connect();
    let r = d.cmd(json!({"cmd": "keepalive"}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["data"]["rtt_ms"].is_number());
    // Without a ping the core only comes to rest.
    assert_eq!(d.cmd(json!({"cmd": "keepalive", "ping": false}))["ok"], true);
    assert_eq!(d.cmd(json!({"cmd": "disconnect"}))["ok"], true);
    assert_eq!(d.cmd(json!({"cmd": "keepalive"}))["error"], "not_connected");
}

#[test]
fn a_foreign_directory_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("sigmo.db"), b"real data").unwrap();
    let err = start_demo(dir.path(), "{}", Box::new(Events::default())).err().unwrap();
    assert!(err.to_string().starts_with("io: not a demo directory"), "{err}");
}

#[test]
fn sending_gets_receipts_and_failures() {
    let d = Demo::start(json!({}));
    let mia = d.thread_of("Mia Hoffmann")["id"].clone();
    let sent = d.cmd(json!({"cmd": "send", "thread": mia, "body": "Bis gleich!"}));
    let id = sent["data"]["message_id"].clone();
    // Offline the message waits in the queue.
    assert_eq!(d.q(json!({"q": "message", "id": id}))["status"], "pending");
    d.connect();
    for status in ["sent", "delivered", "read"] {
        d.wait(status, |e| e["ev"] == "message_updated" && e["message"]["id"] == id && e["message"]["status"] == status);
    }
    // The sample message to a person without account fails after connecting.
    d.wait("failed", |e| e["ev"] == "message_updated" && e["message"]["status"] == "failed");
    // Only the message reports an error, not the receipts for the same person's messages.
    std::thread::sleep(Duration::from_millis(300));
    let errors = d.events.0.lock().unwrap().iter().filter(|e| e["ev"] == "error").count();
    assert_eq!(errors, 1);

    // A server challenge holds the queue until the captcha is answered.
    d.cmd(json!({"cmd": "demo", "action": "send_captcha"}));
    let second = d.cmd(json!({"cmd": "send", "thread": mia, "body": "Noch was"}))["data"]["message_id"].clone();
    let challenge = d.wait("captcha_required", |e| e["ev"] == "captcha_required");
    assert_eq!(d.q(json!({"q": "message", "id": second}))["status"], "pending");
    let answer = d.cmd(json!({"cmd": "submit_captcha", "token": challenge["token"], "captcha": "signalcaptcha://demo"}));
    assert_eq!(answer["ok"], true);
    d.wait("sent after captcha", |e| e["ev"] == "message_updated" && e["message"]["id"] == second && e["message"]["status"] == "sent");

    // The other side writes and types.
    d.cmd(json!({"cmd": "demo", "action": "typing", "thread": mia}));
    d.wait("typing", |e| e["ev"] == "typing" && e["thread"] == mia && e["started"] == true);
    d.cmd(json!({"cmd": "demo", "action": "receive", "thread": mia, "body": "Bin unterwegs"}));
    d.wait("notify", |e| e["ev"] == "notify" && e["body"] == "Bin unterwegs");
}

#[test]
fn groups_change_on_the_demo_group_server() {
    let d = Demo::start(json!({}));
    let contacts = d.q(json!({"q": "contacts"}));
    let aci = |name: &str| {
        let c = contacts.as_array().unwrap().iter().find(|c| c["name"] == name || c["number"] == name);
        c.unwrap_or_else(|| panic!("no contact {name}"))["aci"].clone()
    };
    let created =
        d.cmd(json!({"cmd": "group_create", "title": "Grillen", "members": [aci("Mia Hoffmann"), aci("+4915100000114")]}));
    assert_eq!(created["ok"], true, "{created}");
    let thread = created["data"]["thread"].clone();
    let group = d.q(json!({"q": "group", "group": thread}));
    // Mia has a profile key and joins, the number without profile is invited.
    assert_eq!((group["members"].as_array().unwrap().len(), group["pending"].as_array().unwrap().len()), (2, 1));
    let renamed = d.cmd(json!({"cmd": "group_update", "group": thread, "title": "Grillen am See"}));
    assert_eq!(renamed["ok"], true, "{renamed}");
    assert_eq!(d.q(json!({"q": "thread", "thread": thread}))["title"], "Grillen am See");
    let added = d.cmd(json!({"cmd": "group_add_members", "group": thread, "members": [aci("Emma Klein")]}));
    assert_eq!(added["data"]["added"], 1, "{added}");
    let expiry = d.cmd(json!({"cmd": "thread_set_expiry", "thread": thread, "seconds": 3600}));
    assert_eq!(expiry["ok"], true, "{expiry}");
    assert_eq!(d.q(json!({"q": "thread", "thread": thread}))["expire_timer"], 3600);
    let left = d.cmd(json!({"cmd": "group_leave", "group": thread}));
    assert_eq!(left["error"], "last_admin");
    let left = d.cmd(json!({"cmd": "group_leave", "group": thread, "new_admin": aci("Mia Hoffmann")}));
    assert_eq!(left["ok"], true, "{left}");
    assert_eq!(d.q(json!({"q": "thread", "thread": thread}))["left"], true);
}

#[test]
fn registration_and_linking() {
    let d = Demo::start(json!({"state": "unregistered", "link_delay_ms": 50}));
    assert_eq!(d.q(json!({"q": "account"}))["state"], "unregistered");
    assert_eq!(d.q(json!({"q": "threads"})), json!([]));
    let step = d.cmd(json!({"cmd": "register_primary", "phone": "+4915112345678"}));
    assert_eq!(step["data"]["step"], "captcha_required");
    let step = d.cmd(json!({"cmd": "register_primary", "phone": "+4915112345678", "captcha": "signalcaptcha://x"}));
    assert_eq!(step["data"]["step"], "code_sent");
    assert_eq!(d.cmd(json!({"cmd": "confirm_code", "code": "12"}))["error"], "wrong_code");
    assert_eq!(d.cmd(json!({"cmd": "confirm_code", "code": "912345"}))["error"], "registration_lock");
    assert_eq!(d.cmd(json!({"cmd": "confirm_code", "code": "123456"}))["ok"], true);
    let account = d.q(json!({"q": "account"}));
    assert_eq!((account["state"].as_str(), account["primary"].as_bool()), (Some("registered"), Some(true)));
    assert_eq!(account["number"], "+4915112345678");
    assert!(d.q(json!({"q": "threads"})).as_array().unwrap().len() > 5);
    let devices = d.cmd(json!({"cmd": "devices"}));
    assert!(devices["data"]["devices"].as_array().unwrap().iter().any(|x| x["this_device"] == true));

    assert_eq!(d.cmd(json!({"cmd": "logout"}))["ok"], true);
    assert_eq!(d.q(json!({"q": "threads"})), json!([]));
    let linked = d.cmd(json!({"cmd": "link_secondary", "device_name": "Test"}));
    assert_eq!(linked["ok"], true, "{linked}");
    d.wait("provisioning_url", |e| e["ev"] == "provisioning_url");
    assert_eq!(d.q(json!({"q": "account"}))["primary"], false);
    assert_eq!(d.thread_of("Mia Hoffmann")["unread"], 2);
}

#[test]
fn registration_of_a_landline_offers_a_call() {
    let d = Demo::start(json!({"state": "unregistered"}));
    let landline = "+4946112345678";
    let step = d.cmd(json!({"cmd": "register_primary", "phone": landline, "captcha": "signalcaptcha://x"}));
    assert_eq!(step["data"], json!({"step": "voice_available", "in_seconds": 0, "sms_unavailable": true}));
    let step = d.cmd(json!({"cmd": "register_primary", "phone": landline, "transport": "voice"}));
    assert_eq!((step["data"]["step"].as_str(), step["data"]["transport"].as_str()), (Some("code_sent"), Some("voice")));
    assert_eq!(d.cmd(json!({"cmd": "confirm_code", "code": "123456"}))["ok"], true);
}

#[test]
fn a_call_asked_for_first_sends_an_sms_before() {
    let d = Demo::start(json!({"state": "unregistered"}));
    let mobile = "+4915112345678";
    let step = d.cmd(json!({"cmd": "register_primary", "phone": mobile, "transport": "voice", "captcha": "signalcaptcha://x"}));
    assert_eq!(step["data"]["step"], "code_sent", "{step}");
    assert_eq!((step["data"]["transport"].as_str(), step["data"]["voice_refused"].as_bool()), (Some("sms"), Some(true)));
    let step = d.cmd(json!({"cmd": "register_primary", "phone": mobile, "transport": "voice"}));
    assert_eq!((step["data"]["step"].as_str(), step["data"]["transport"].as_str()), (Some("code_sent"), Some("voice")));
    assert_eq!(step["data"].get("voice_refused"), None);
}

#[test]
fn a_landline_asked_for_a_call_first_is_offered_one() {
    let d = Demo::start(json!({"state": "unregistered"}));
    let landline = "+4946112345678";
    let step = d.cmd(json!({"cmd": "register_primary", "phone": landline, "transport": "voice", "captcha": "signalcaptcha://x"}));
    assert_eq!(step["data"], json!({"step": "voice_available", "in_seconds": 0, "sms_unavailable": true}));
    let step = d.cmd(json!({"cmd": "register_primary", "phone": landline, "transport": "voice"}));
    assert_eq!(step["data"]["transport"], "voice", "{step}");
}

#[test]
fn group_messages_need_membership() {
    let d = Demo::start(json!({}));
    d.connect();
    let hike = d.thread_of("Wandergruppe Harz")["id"].as_str().unwrap().to_owned();
    let before = d.q(json!({"q": "messages", "thread": hike, "limit": 500})).as_array().unwrap().len();
    assert_eq!(d.cmd(json!({"cmd": "demo", "action": "receive", "thread": hike, "body": "von außen", "from": "paula"}))["ok"], true);
    d.cmd(json!({"cmd": "demo", "action": "receive", "thread": hike, "body": "von innen"}));
    d.wait("member message", |e| e["ev"] == "message_new" && e["message"]["body"] == "von innen");
    let bodies: Vec<String> = d.q(json!({"q": "messages", "thread": hike, "limit": 500})).as_array().unwrap()[before..]
        .iter().map(|m| m["body"].as_str().unwrap_or_default().to_owned()).collect();
    assert_eq!(bodies, ["von innen"]);
    assert_eq!(d.cmd(json!({"cmd": "group_leave", "group": hike}))["ok"], true);
    assert_eq!(d.q(json!({"q": "thread", "thread": hike}))["left"], true);
    assert_eq!(d.cmd(json!({"cmd": "send", "thread": hike, "body": "noch da?"}))["error"], "not_member");
}

#[test]
fn linking_can_be_cancelled() {
    let d = Demo::start(json!({"state": "unregistered", "link_delay_ms": 60000}));
    let id = d.core.command(&json!({"cmd": "link_secondary"}).to_string());
    d.wait("provisioning_url", |e| e["ev"] == "provisioning_url");
    assert_eq!(d.cmd(json!({"cmd": "cancel_linking"}))["data"]["cancelled"], true);
    let result = d.wait("cancelled", |e| e["ev"] == "result" && e["id"] == id);
    assert_eq!(result["error"], "cancelled");
    assert_eq!(d.q(json!({"q": "account"}))["state"], "unregistered");
}

#[test]
fn contact_lookup_in_the_demo() {
    let d = Demo::start(json!({}));
    assert_eq!(d.cmd(json!({"cmd": "contact_lookup", "phone": "+49 151 404 0000"}))["error"], "not_found");
    let found = d.cmd(json!({"cmd": "contact_lookup", "username": "finn.42"}));
    assert_eq!(found["data"]["name"], "Finn Wolf");
    let found = d.cmd(json!({"cmd": "contact_lookup", "phone": "+4915100000101"}));
    assert_eq!(found["data"]["name"], "Mia Hoffmann");
}

#[test]
fn new_chat_by_number_starts_on_the_pni_and_moves_to_the_account() {
    let d = Demo::start(json!({}));
    d.connect();
    // A stranger: discovery tells only the PNI; the chat starts on it, titled with the number.
    let found = d.cmd(json!({"cmd": "contact_lookup", "phone": "+4915199999999"}));
    let key = found["data"]["aci"].as_str().unwrap().to_owned();
    assert!(key.starts_with("PNI:"), "{found}");
    let pni_thread = format!("c:{key}");
    let sent = d.cmd(json!({"cmd": "send", "thread": pni_thread, "body": "Hallo, hier ist Alex"}));
    assert_eq!(sent["ok"], true, "{sent}");
    let ts = sent["data"]["ts"].clone();
    assert_eq!(d.q(json!({"q": "thread", "thread": pni_thread}))["title"], "+4915199999999");

    // The delivery receipt proves the PNI to belong to an ACI: the chat moves there with its messages.
    let merged = d.wait("chat moved", |e| e["ev"] == "thread_removed" && e["thread"] == pni_thread);
    let aci_thread = merged["merged_into"].as_str().unwrap().to_owned();
    assert!(!aci_thread.contains("PNI"), "{merged}");
    assert_eq!(d.q(json!({"q": "thread", "thread": pni_thread})), Value::Null);
    let thread = d.q(json!({"q": "thread", "thread": aci_thread}));
    assert_eq!(thread["title"], "+4915199999999");
    let messages = d.q(json!({"q": "messages", "thread": aci_thread}));
    assert!(messages.as_array().unwrap().iter().any(|m| m["ts"] == ts), "{messages}");
    d.wait("read", |e| e["ev"] == "message_updated" && e["message"]["ts"] == ts && e["message"]["status"] == "read");
    let contacts = d.q(json!({"q": "contacts"}));
    assert!(!contacts.as_array().unwrap().iter().any(|c| c["aci"].as_str().unwrap().starts_with("PNI:")), "{contacts}");

    // Now the account is known: the same number finds the ACI chat at once.
    let again = d.cmd(json!({"cmd": "contact_lookup", "phone": "+4915199999999"}));
    assert_eq!(format!("c:{}", again["data"]["aci"].as_str().unwrap()), aci_thread);
}

#[test]
fn stickers_polls_and_mentions_in_the_demo() {
    let d = Demo::start(json!({}));
    let packs = d.cmd(json!({"cmd": "sticker_packs"}));
    let list = packs["data"]["packs"].as_array().unwrap().clone();
    assert_eq!(list.len(), 1, "{packs}");
    let stickers = list[0]["stickers"].as_array().unwrap();
    assert_eq!(stickers.len(), 4);
    assert!(stickers.iter().all(|s| std::path::Path::new(s["file"].as_str().unwrap()).exists()));

    let mia = d.thread_of("Mia Hoffmann");
    let sent = d.cmd(json!({"cmd": "send", "thread": mia["id"], "sticker": {"pack_id": list[0]["id"], "sticker_id": 2}}));
    assert_eq!(sent["ok"], true, "{sent}");
    let m = d.q(json!({"q": "message", "id": sent["data"]["message_id"]}));
    assert_eq!((m["attachments"][0]["sticker"].as_bool(), m["attachments"][0]["emoji"].as_str()), (Some(true), Some("😎")));
    d.connect();
    d.wait("sticker sent", |e| e["ev"] == "message_updated" && e["message"]["id"] == m["id"] && e["message"]["status"] == "sent");

    // The pack of Ben's sticker in the hiking group is not installed yet.
    let hike = d.thread_of("Wandergruppe Harz");
    let messages = d.q(json!({"q": "messages", "thread": hike["id"], "limit": 500}));
    let messages = messages.as_array().unwrap();
    let ben = messages.iter().find(|m| m["attachments"][0]["sticker"] == true).unwrap();
    assert!(list.iter().all(|p| p["id"] != ben["attachments"][0]["pack_id"]));
    let installed = d.cmd(json!({"cmd": "sticker_pack_install", "message_id": ben["id"], "index": 0}));
    assert_eq!(installed["ok"], true, "{installed}");
    assert_eq!(d.cmd(json!({"cmd": "sticker_packs"}))["data"]["packs"].as_array().unwrap().len(), 2);

    let poll = messages.iter().find(|m| m["poll"].is_object()).unwrap();
    assert_eq!(poll["poll"]["voters"], 3);
    assert_eq!(poll["poll"]["options"][1]["votes"], 2);
    assert!(messages.iter().any(|m| m["mentions"].as_array().unwrap().len() == 2));
    assert!(messages.iter().any(|m| m["styles"][0]["style"] == "spoiler"));
    assert_eq!(hike["unread"], 5);
    // An ended poll keeps its results.
    let solar = d.thread_of("Balkonkraftwerk Sammelbestellung");
    let ended = d.q(json!({"q": "messages", "thread": solar["id"], "limit": 500}));
    let ended = ended.as_array().unwrap().iter().find(|m| m["poll"]["ended"] == true).cloned().unwrap();
    assert_eq!((ended["poll"]["voters"].as_i64(), ended["poll"]["options"][0]["votes"].as_i64()), (Some(3), Some(2)), "{ended}");
    assert_eq!(ended["poll"]["options"][0]["mine"], true);
    let mia_messages = d.q(json!({"q": "messages", "thread": mia["id"], "limit": 500}));
    let mia_messages = mia_messages.as_array().unwrap();
    assert!(mia_messages.iter().any(|m| m["kind"] == "story"));
    assert!(mia_messages.iter().any(|m| m["view_once"]["viewed"] == false));
    assert!(mia_messages.iter().any(|m| m["story_reply"].is_object()));
}

/// The invite link in the newest message of a chat that carries one.
fn link_in(d: &Demo, title: &str) -> String {
    let messages = d.q(json!({"q": "messages", "thread": d.thread_of(title)["id"], "limit": 200}));
    let body = messages
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find_map(|m| m["body"].as_str().filter(|b| b.contains("https://signal.group/#")))
        .unwrap_or_else(|| panic!("no link in {title}"))
        .to_owned();
    body[body.find("https://").unwrap()..].split_whitespace().next().unwrap().to_owned()
}

fn system_bodies(d: &Demo, thread: &Value) -> Vec<String> {
    let messages = d.q(json!({"q": "messages", "thread": thread, "limit": 200}));
    messages
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["kind"] == "system")
        .map(|m| m["body"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn joining_through_invite_links() {
    let d = Demo::start(json!({}));

    // An open link: join at once.
    let run = link_in(&d, "Emma Klein");
    let info = d.cmd(json!({"cmd": "group_link_info", "link": run}));
    assert_eq!(info["ok"], true, "{info}");
    let info = &info["data"];
    assert_eq!((info["title"].as_str(), info["member_count"].as_i64()), (Some("Lauftreff Nord"), Some(3)));
    assert_eq!((info["approval"].as_bool(), info["state"].as_str()), (Some(false), Some("none")));
    assert!(!info["avatar"].as_str().unwrap().is_empty());
    let joined = d.cmd(json!({"cmd": "group_join", "link": run.replacen("https://", "sgnl://", 1)}));
    assert_eq!(joined["data"]["state"], "member", "{joined}");
    let thread = joined["data"]["thread"].clone();
    assert_eq!(thread, info["group"]);
    let t = d.q(json!({"q": "thread", "thread": thread}));
    assert_eq!((t["left"].as_bool(), t["requested"].as_bool(), t["member_count"].as_i64()), (Some(false), Some(false), Some(4)));
    assert_eq!(system_bodies(&d, &thread), ["member_joined"]);
    assert_eq!(d.cmd(json!({"cmd": "group_link_info", "link": run}))["data"]["state"], "member");

    // Broken and reset links.
    assert_eq!(d.cmd(json!({"cmd": "group_link_info", "link": "https://signal.group/#xyz"}))["error"], "invalid_link");
    let repair = link_in(&d, "Finn Wolf");
    let mut wrong = crate::group_link::parse(&repair).unwrap();
    wrong.password[0] ^= 1;
    assert_eq!(d.cmd(json!({"cmd": "group_join", "link": wrong.to_url()}))["error"], "link_inactive");
    // Our own group still shows when its link was reset.
    let mut reset = crate::group_link::parse(&run).unwrap();
    reset.password[0] ^= 1;
    assert_eq!(d.cmd(json!({"cmd": "group_link_info", "link": reset.to_url()}))["data"]["state"], "member");

    // With approval: the request waits as a placeholder chat; withdrawing removes it.
    let info = d.cmd(json!({"cmd": "group_link_info", "link": repair}))["data"].clone();
    assert_eq!((info["approval"].as_bool(), info["state"].as_str()), (Some(true), Some("none")));
    let asked = d.cmd(json!({"cmd": "group_join", "link": repair}));
    assert_eq!(asked["data"]["state"], "requested", "{asked}");
    let thread = asked["data"]["thread"].clone();
    let t = d.q(json!({"q": "thread", "thread": thread}));
    assert_eq!((t["title"].as_str(), t["left"].as_bool(), t["requested"].as_bool()), (Some("Repair-Café Helfer"), Some(true), Some(true)));
    assert_eq!(system_bodies(&d, &thread), ["join_requested"]);
    assert_eq!(d.cmd(json!({"cmd": "group_link_info", "link": repair}))["data"]["state"], "requested");
    let cancelled = d.cmd(json!({"cmd": "group_join_cancel", "group": thread}));
    assert_eq!(cancelled["data"]["state"], "cancelled", "{cancelled}");
    assert!(d.q(json!({"q": "thread", "thread": thread})).is_null());
    assert_eq!(d.cmd(json!({"cmd": "group_link_info", "link": repair}))["data"]["state"], "none");

    // An admin declines (before the demo admin would approve); the answer arrives with the connection.
    assert_eq!(d.cmd(json!({"cmd": "group_join", "link": repair}))["data"]["state"], "requested");
    assert_eq!(d.cmd(json!({"cmd": "demo", "action": "answer_join", "thread": thread, "approve": false}))["ok"], true);
    d.connect();
    d.wait("declined", |e| e["ev"] == "message_new" && e["message"]["body"] == "join_request_declined");
    let t = d.q(json!({"q": "thread", "thread": thread}));
    assert_eq!((t["left"].as_bool(), t["requested"].as_bool()), (Some(true), Some(false)));
    let declined = d.q(json!({"q": "messages", "thread": thread}));
    let last = declined.as_array().unwrap().last().unwrap();
    assert_eq!((last["author_name"].as_str(), last["outgoing"].as_bool()), (Some("Finn Wolf"), Some(false)));

    // Asked again: the demo admin approves a few seconds later, the chat becomes the group.
    assert_eq!(d.cmd(json!({"cmd": "group_join", "link": repair}))["data"]["state"], "requested");
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        let t = d.q(json!({"q": "thread", "thread": thread}));
        if t["requested"] == false && t["left"] == false {
            assert_eq!(t["member_count"], 3);
            break;
        }
        assert!(Instant::now() < until, "request not approved: {t}");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(system_bodies(&d, &thread).last().map(String::as_str), Some("join_request_approved"));
    let group = d.q(json!({"q": "group", "group": thread}));
    assert!(group["members"].as_array().unwrap().iter().any(|m| m["role"] == "admin" && m["name"] == "Finn Wolf"));
}

#[test]
fn admins_answer_requests_to_join() {
    let d = Demo::start(json!({}));
    let hike = d.thread_of("Wandergruppe Harz")["id"].clone();
    let requesting = |d: &Demo| d.q(json!({"q": "group", "group": hike}))["requesting"].as_array().unwrap().clone();
    assert!(requesting(&d).is_empty());
    assert_eq!(d.cmd(json!({"cmd": "demo", "action": "ask_to_join", "thread": hike, "who": "paula"}))["ok"], true);
    d.connect();
    let until = Instant::now() + Duration::from_secs(10);
    // The request shows with the name from the profile (its key comes with the group state).
    while requesting(&d).first().is_none_or(|r| r["name"] != "Paula Richter") {
        assert!(Instant::now() < until, "request not seen: {:?}", requesting(&d));
        std::thread::sleep(Duration::from_millis(20));
    }
    let r = requesting(&d);
    let paula = r[0]["aci"].clone();
    let answer = |approve: bool| d.cmd(json!({"cmd": "group_answer_request", "group": hike, "member": paula, "approve": approve}));
    assert_eq!(answer(true)["ok"], true);
    assert!(requesting(&d).is_empty());
    let members = d.q(json!({"q": "group", "group": hike}))["members"].clone();
    assert!(members.as_array().unwrap().iter().any(|m| m["aci"] == paula));
    // Nothing left to answer.
    assert_eq!(answer(false)["error"], "not_found");
}

#[test]
fn chat_state_changed_on_the_phone_arrives() {
    let d = Demo::start(json!({}));
    d.connect();
    let family = d.thread_of("Familie")["id"].clone();
    let r = d.cmd(json!({"cmd": "demo", "action": "phone_state", "thread": family, "muted_until": 0, "archived": true}));
    assert_eq!(r["ok"], true, "{r}");
    d.wait("unmuted and archived", |e| {
        e["ev"] == "thread_updated" && e["thread"]["id"] == family && e["thread"]["muted_until"] == 0 && e["thread"]["archived"] == true
    });
    // And back from here: the command answers at once, the storage service follows in the background.
    let r = d.cmd(json!({"cmd": "thread_mute", "thread": family, "until": -1}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(d.thread_of("Familie")["muted_until"], -1);
}

#[test]
fn scheduled_messages_go_out_at_their_time() {
    let d = Demo::start(json!({}));
    let mia = d.thread_of("Mia Hoffmann");
    // The sample account has one scheduled message (in another chat).
    let start = d.wait("scheduled at start", |e| e["ev"] == "scheduled");
    let sample = d.q(json!({"q": "scheduled"}));
    assert_eq!((sample.as_array().unwrap().len(), &start["next"]), (1, &sample[0]["at"]));
    assert_eq!(d.thread_of("Lena Fischer")["id"], sample[0]["thread"]);
    let sample_id = sample[0]["id"].clone();
    assert_eq!(d.cmd(json!({"cmd": "schedule_delete", "id": sample_id}))["ok"], true);
    let now = crate::timeline::now_ms();
    let past = d.cmd(json!({"cmd": "schedule", "thread": mia["id"], "at": now - 1, "body": "zu spät"}));
    assert_eq!(past["error"], "invalid_time");
    assert_eq!(d.cmd(json!({"cmd": "schedule", "thread": mia["id"], "at": now + 60_000, "body": " "}))["error"], "empty message");

    // A picture taken from a temporary file: the schedule keeps its own copy.
    let tmp = tempfile::tempdir().unwrap();
    let photo = tmp.path().join("foto.jpg");
    std::fs::write(&photo, b"jpeg").unwrap();
    let r = d.cmd(json!({"cmd": "schedule", "thread": mia["id"], "at": now + 60_000, "body": "Guten Morgen",
                         "attachments": [photo.to_string_lossy()]}));
    assert_eq!(r["ok"], true, "{r}");
    let id = r["data"]["id"].clone();
    std::fs::remove_file(&photo).unwrap();
    let ev = d.wait("scheduled", |e| e["ev"] == "scheduled" && e["thread"] == mia["id"]);
    assert_eq!(ev["next"], now + 60_000);
    let list = d.q(json!({"q": "scheduled", "thread": mia["id"]}));
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!((list[0]["body"].as_str(), list[0]["attachments"][0]["name"].as_str()), (Some("Guten Morgen"), Some("foto.jpg")));
    assert_eq!(list[0]["attachments"][0]["mime"], "image/jpeg");
    assert!(d.q(json!({"q": "scheduled", "thread": d.thread_of("Jonas Weber")["id"]})).as_array().unwrap().is_empty());
    // Not a message yet: the chat list and the history do not show it.
    assert_ne!(d.thread_of("Mia Hoffmann")["last_snippet"], "Guten Morgen");

    // Another text and an earlier time; it comes due while offline and waits in the queue.
    let r = d.cmd(json!({"cmd": "schedule_update", "id": id, "at": crate::timeline::now_ms() + 300, "body": "Guten Morgen, Mia!"}));
    assert_eq!(r["ok"], true, "{r}");
    let new = d.wait("released", |e| e["ev"] == "message_new" && e["message"]["body"] == "Guten Morgen, Mia!");
    assert_eq!(new["message"]["status"], "pending");
    assert_eq!(new["message"]["attachments"][0]["name"], "foto.jpg");
    assert!(std::path::Path::new(new["message"]["attachments"][0]["file"].as_str().unwrap()).exists());
    assert!(d.q(json!({"q": "scheduled"})).as_array().unwrap().is_empty());
    d.wait("list empty", |e| e["ev"] == "scheduled" && e["thread"] == mia["id"] && e["next"] == 0);
    assert_eq!(d.thread_of("Mia Hoffmann")["last_status"], "pending");
    d.connect();
    let message_id = new["message"]["id"].clone();
    d.wait("sent", |e| e["ev"] == "message_updated" && e["message"]["id"] == message_id && e["message"]["status"] == "sent");

    // Deleted ones never go out; "send now" does not wait.
    let later = d.cmd(json!({"cmd": "schedule", "thread": mia["id"], "at": crate::timeline::now_ms() + 3_600_000, "body": "Nie"}));
    assert_eq!(d.cmd(json!({"cmd": "schedule_delete", "id": later["data"]["id"]}))["ok"], true);
    assert_eq!(d.cmd(json!({"cmd": "schedule_delete", "id": later["data"]["id"]}))["error"], "not_found");
    let soon = d.cmd(json!({"cmd": "schedule", "thread": mia["id"], "at": crate::timeline::now_ms() + 3_600_000, "body": "Jetzt"}));
    let now_sent = d.cmd(json!({"cmd": "schedule_send_now", "id": soon["data"]["id"]}));
    assert_eq!(now_sent["ok"], true, "{now_sent}");
    let messages = d.q(json!({"q": "messages", "thread": mia["id"]}));
    assert!(!messages.as_array().unwrap().iter().any(|m| m["body"] == "Nie"));
    assert!(d.q(json!({"q": "scheduled"})).as_array().unwrap().is_empty());

    // The failing demo message shows in the chat list.
    d.wait("failed", |e| e["ev"] == "thread_updated" && e["thread"]["title"] == "Robert Kühn" && e["thread"]["last_status"] == "failed");
}

#[test]
fn scheduled_messages_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let at = crate::timeline::now_ms() + 3_600_000;
    {
        let events = Events::default();
        let core = start_demo(dir.path(), "{}", Box::new(events.clone())).unwrap();
        let d = Demo { _dir: tempfile::tempdir().unwrap(), core, events };
        let mia = d.thread_of("Mia Hoffmann");
        assert_eq!(d.cmd(json!({"cmd": "schedule", "thread": mia["id"], "at": at, "body": "Später"}))["ok"], true);
        let all = d.q(json!({"q": "scheduled"}));
        let sample = all.as_array().unwrap().iter().find(|s| s["body"] != "Später").unwrap()["id"].clone();
        assert_eq!(d.cmd(json!({"cmd": "schedule_delete", "id": sample}))["ok"], true);
        assert!(d.core.shutdown());
    }
    let events = Events::default();
    let core = start_demo(dir.path(), "{}", Box::new(events.clone())).unwrap();
    let d = Demo { _dir: tempfile::tempdir().unwrap(), core, events };
    assert_eq!(d.q(json!({"q": "scheduled"}))[0]["body"], "Später");
    // The platform learns the time at start, to plan a wakeup.
    assert_eq!(d.wait("scheduled at start", |e| e["ev"] == "scheduled" && e["next"] != 0)["next"], at);
}

#[test]
fn unlinked_device_stops_and_links_again_with_its_chats() {
    let options = json!({"link_delay_ms": 50});
    let d = Demo::start(options.clone());
    d.connect();
    let mia = d.thread_of("Mia Hoffmann")["id"].clone();
    let messages = d.q(json!({"q": "messages", "thread": mia})).as_array().unwrap().len();
    assert_eq!(d.cmd(json!({"cmd": "demo", "action": "unlink"}))["ok"], true);
    // The connection ends, the service refuses the device: no reconnecting, the state says why.
    let state = d.wait("unlinked", |e| e["ev"] == "account_state" && e["state"] == "unlinked");
    assert_eq!(state["primary"], false);
    assert_eq!(d.cmd(json!({"cmd": "connect", "mode": "persistent"}))["error"], "not_registered");
    assert_eq!(d.q(json!({"q": "account"}))["state"], "unlinked");

    // The state survives a restart; the chats are still there and can be read.
    let d = d.restart(options);
    let account = d.q(json!({"q": "account"}));
    assert_eq!(account["state"], "unlinked");
    assert!(!account["aci"].as_str().unwrap().is_empty());
    let shown = d.q(json!({"q": "messages", "thread": mia}));
    assert_eq!(shown.as_array().unwrap().len(), messages);
    assert!(!d.q(json!({"q": "contacts"})).as_array().unwrap().is_empty());
    // Nothing goes out; reading, archiving and deleting for this device still work.
    let send = d.cmd(json!({"cmd": "send", "thread": mia, "body": "nicht mehr"}));
    assert_eq!(send["error"], "not_registered");
    assert_eq!(d.cmd(json!({"cmd": "mark_read", "thread": mia}))["ok"], true);
    assert_eq!(d.q(json!({"q": "thread", "thread": mia}))["unread"], 0);
    let last = shown.as_array().unwrap().last().unwrap().clone();
    let delete = json!({"cmd": "delete", "thread": mia, "target_author": last["author"], "target_ts": last["ts"], "scope": "me"});
    assert_eq!(d.cmd(delete)["ok"], true);
    assert_eq!(d.cmd(json!({"cmd": "thread_archive", "thread": mia, "archived": true}))["ok"], true);
    assert_eq!(d.cmd(json!({"cmd": "thread_archive", "thread": mia, "archived": false}))["ok"], true);
    let messages = messages - 1;

    // Cancelling a new linking goes back to it; linking the same account again keeps the chats. While it runs, the
    // account still names the old one (the window keeps showing its chats).
    let id = d.core.command(&json!({"cmd": "link_secondary"}).to_string());
    d.wait("provisioning url", |e| e["ev"] == "provisioning_url");
    let linking = d.q(json!({"q": "account"}));
    assert_eq!((linking["state"].as_str(), linking["aci"].as_str()), (Some("linking"), account["aci"].as_str()));
    assert_eq!(d.cmd(json!({"cmd": "cancel_linking"}))["data"]["cancelled"], true);
    d.wait("cancelled", |e| e["ev"] == "result" && e["id"] == id);
    assert_eq!(d.q(json!({"q": "account"}))["state"], "unlinked");
    assert_eq!(d.cmd(json!({"cmd": "link_secondary"}))["ok"], true);
    assert_eq!(d.q(json!({"q": "account"}))["state"], "registered");
    d.connect();
    assert!(d.q(json!({"q": "messages", "thread": mia})).as_array().unwrap().len() >= messages);

    // Removing the account of an unlinked device clears it.
    assert_eq!(d.cmd(json!({"cmd": "demo", "action": "unlink"}))["ok"], true);
    d.wait("unlinked again", |e| e["ev"] == "account_state" && e["state"] == "unlinked");
    assert_eq!(d.cmd(json!({"cmd": "logout"}))["ok"], true);
    assert_eq!(d.q(json!({"q": "account"}))["state"], "unregistered");
    assert_eq!(d.q(json!({"q": "threads"})), json!([]));
}

impl Demo {
    /// Scripted answers to the next credential checks; returns how many are still waiting.
    fn auth_answers(&self, answers: Value) -> u64 {
        self.cmd(json!({"cmd": "demo", "action": "auth_answers", "answers": answers}))["data"]["pending"].as_u64().unwrap()
    }

    fn until_answers_used(&self) {
        let until = Instant::now() + Duration::from_secs(10);
        while self.auth_answers(json!([])) > 0 {
            assert!(Instant::now() < until, "answers not used");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn count(&self, f: impl Fn(&Value) -> bool) -> usize {
        self.events.0.lock().unwrap().iter().filter(|e| f(e)).count()
    }

    /// Breaks the connection (the loop ends with an error, which checks the credentials) and connects again.
    fn break_connection(&self) {
        let online = |e: &Value| e["ev"] == "connection" && e["state"] == "online";
        let before = self.count(online);
        assert_eq!(self.cmd(json!({"cmd": "demo", "action": "drop_connection"}))["ok"], true);
        assert_eq!(self.cmd(json!({"cmd": "connect", "mode": "persistent"}))["ok"], true);
        let until = Instant::now() + Duration::from_secs(10);
        while self.count(online) == before {
            assert!(Instant::now() < until, "not connected again");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn unlinked_events(&self) -> usize {
        self.count(|e| e["ev"] == "account_state" && e["state"] == "unlinked")
    }
}

/// Being unlinked ends sending for good, so only proof counts: refusals (401) of the credentials, three of them
/// spread over time without an acceptance in between. Blocked addresses (403), rate limits, server trouble, lost
/// connections and refusals in quick succession do not.
#[test]
fn only_repeated_refusals_over_time_unlink() {
    let d = Demo::start(json!({"auth_recheck_ms": 400}));
    d.connect();
    let mia = d.thread_of("Mia Hoffmann")["id"].clone();

    // One refusal, then everything but proof, then an acceptance: the count starts over.
    d.auth_answers(json!([401, 403, 503, 429, 500, "network", 403, 200]));
    d.break_connection();
    d.until_answers_used();
    // Two refusals, then an acceptance.
    d.auth_answers(json!([401, 401, 200]));
    d.break_connection();
    d.until_answers_used();
    assert_eq!(d.q(json!({"q": "account"}))["state"], "registered");
    let sent = d.cmd(json!({"cmd": "send", "thread": mia, "body": "noch da"}));
    let id = sent["data"]["message_id"].clone();
    d.wait("sent", |e| e["ev"] == "message_updated" && e["message"]["id"] == id && e["message"]["status"] == "sent");

    // Three refusals over time (403 and errors between them do not reset the count): unlinked.
    d.auth_answers(json!([401, 403, 401, "network", 401]));
    d.break_connection();
    d.wait("unlinked", |e| e["ev"] == "account_state" && e["state"] == "unlinked");
}

/// Refusals in quick succession (every reconnect asks) count once.
#[test]
fn quick_refusals_count_once() {
    let d = Demo::start(json!({"auth_recheck_ms": 60_000}));
    d.connect();
    d.auth_answers(json!([401, 401, 401, 401]));
    for _ in 0..4 {
        d.break_connection();
    }
    d.until_answers_used();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(d.unlinked_events(), 0);
    assert_eq!(d.q(json!({"q": "account"}))["state"], "registered");
}

/// Connect and disconnect asked in quick succession (sleep and wake signals that piled up while the app was
/// frozen) take turns: every disconnect answers with one `offline`, a connection that was superseded before it got
/// going reports nothing, and the last connect leaves exactly one connection.
#[test]
fn connect_and_disconnect_take_turns() {
    let d = Demo::start(json!({}));
    let mia = d.thread_of("Mia Hoffmann")["id"].clone();
    let link = |e: &Value| e["ev"] == "queue_empty" || e["ev"] == "connection";
    let before = d.count(link);
    for _ in 0..5 {
        d.core.command(&json!({"cmd": "connect", "mode": "persistent"}).to_string());
        d.core.command(&json!({"cmd": "disconnect"}).to_string());
    }
    d.connect();
    d.cmd(json!({"cmd": "demo", "action": "receive", "thread": mia, "body": "Nur einmal"}));
    d.wait("notify", |e| e["ev"] == "notify" && e["body"] == "Nur einmal");

    let seen: Vec<String> = d.events.0.lock().unwrap().iter().filter(|e| link(e)).skip(before)
        .map(|e| if e["ev"] == "queue_empty" { "queue_empty".to_owned() } else { e["state"].as_str().unwrap().to_owned() })
        .collect();
    assert_eq!(seen.iter().filter(|s| *s == "offline").count(), 5, "{seen:?}");
    assert_eq!(seen.iter().filter(|s| *s == "connecting").count(), 6, "{seen:?}");
    // Each connection runs connecting, online, queue_empty in that order and ends before the next one starts.
    let mut expect_next = vec!["connecting"];
    for s in &seen {
        assert!(expect_next.contains(&s.as_str()), "{s} out of order in {seen:?}");
        expect_next = match s.as_str() {
            "connecting" => vec!["online", "offline"],
            "online" => vec!["queue_empty", "offline"],
            "queue_empty" => vec!["offline"],
            _ => vec!["connecting"],
        };
    }
    assert_eq!(seen[seen.len() - 3..], ["connecting", "online", "queue_empty"], "{seen:?}");
    let delivered = d.count(|e| e["ev"] == "notify" && e["body"] == "Nur einmal");
    assert_eq!(delivered, 1);
}

/// What was queued when the device turned out to be unlinked, and scheduled messages that come due while it is,
/// never go out, also not after linking again: they fail, with a note in each chat.
#[test]
fn unlinking_gives_up_queued_and_scheduled_messages() {
    let d = Demo::start(json!({"link_delay_ms": 50}));
    d.connect();
    let mia = d.thread_of("Mia Hoffmann")["id"].clone();
    let group = d.thread_of("Wandergruppe Harz")["id"].clone();
    // Held in the queue by a server challenge.
    d.cmd(json!({"cmd": "demo", "action": "send_captcha"}));
    let send = |thread: &Value, body: &str| d.cmd(json!({"cmd": "send", "thread": thread, "body": body}))["data"]["message_id"].clone();
    let queued = [send(&mia, "eins"), send(&mia, "zwei"), send(&group, "drei")];
    d.wait("captcha_required", |e| e["ev"] == "captcha_required");
    let at = crate::timeline::now_ms() + 2500;
    assert_eq!(d.cmd(json!({"cmd": "schedule", "thread": mia, "at": at, "body": "geplant"}))["ok"], true);

    assert_eq!(d.cmd(json!({"cmd": "demo", "action": "unlink"}))["ok"], true);
    d.wait("unlinked", |e| e["ev"] == "account_state" && e["state"] == "unlinked");
    assert!(crate::timeline::now_ms() < at, "unlinked before the scheduled time");
    for id in &queued {
        assert_eq!(d.q(json!({"q": "message", "id": id}))["status"], "failed");
    }
    let notes = |thread: &Value| -> Vec<String> {
        d.q(json!({"q": "messages", "thread": thread}))
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["kind"] == "system" && m["body"].as_str().unwrap().starts_with("send_failed"))
            .map(|m| m["body"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(notes(&mia), ["send_failed:not_linked"]);
    assert_eq!(notes(&group), ["send_failed:not_linked"]);
    assert_eq!(d.q(json!({"q": "thread", "thread": mia}))["last_status"], "failed");

    // Due while unlinked: failed at once.
    let planned = d.wait("scheduled one", |e| e["ev"] == "message_new" && e["message"]["body"] == "geplant");
    assert_eq!(planned["message"]["status"], "failed");
    d.wait("its note", |e| e["ev"] == "message_new" && e["message"]["body"] == "send_failed:not_linked" && e["message"]["thread"] == mia);
    assert!(d.q(json!({"q": "scheduled"})).as_array().unwrap().iter().all(|s| s["thread"] != mia));
    assert_eq!(notes(&mia).len(), 2);

    // Linked again: nothing of it goes out. A new message meets the service's challenge (it belongs to the account)
    // afresh instead of waiting behind the old one.
    assert_eq!(d.cmd(json!({"cmd": "link_secondary"}))["ok"], true);
    d.connect();
    let new = d.cmd(json!({"cmd": "send", "thread": mia, "body": "wieder da"}))["data"]["message_id"].clone();
    let challenges = || d.count(|e| e["ev"] == "captcha_required");
    let until = Instant::now() + Duration::from_secs(10);
    while challenges() < 2 {
        assert!(Instant::now() < until, "no new challenge");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(d.cmd(json!({"cmd": "submit_captcha", "captcha": "signalcaptcha://demo"}))["ok"], true);
    d.wait("sent", |e| e["ev"] == "message_updated" && e["message"]["id"] == new && e["message"]["status"] == "sent");
    for id in queued.iter().chain([&planned["message"]["id"]]) {
        assert_eq!(d.q(json!({"q": "message", "id": id}))["status"], "failed");
    }
    let sent_in_mia = d.count(|e| e["ev"] == "message_updated" && e["message"]["status"] == "sent" && e["message"]["thread"] == mia);
    assert_eq!(sent_in_mia, 1);
}

/// A process has at most one main call engine: demo cores with calls take turns.
static ENGINE: Mutex<()> = Mutex::new(());

/// A call with the demo partner (a second call engine in this process): ours rings two seconds and is accepted,
/// the person's call is accepted here, a stranger's does not ring; each call leaves one entry in the history.
/// Needs `libsigmo_calls.so` (feature `calls`); without it the call commands answer `calls_unavailable`.
#[test]
fn calls_with_the_demo_partner() {
    let _engine = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    // No audio devices in tests: our side sends a tone as well.
    std::env::set_var("SIGMO_CALLS_AUDIO", "tone");
    let d = Demo::start(json!({}));
    d.connect();
    let mia = d.thread_of("Mia Hoffmann")["id"].as_str().unwrap().to_owned();
    let started = d.cmd(json!({"cmd": "call_start", "thread": mia, "video": false}));
    if !cfg!(feature = "calls") || started["error"].as_str().is_some_and(|e| e.starts_with("calls_unavailable")) {
        assert!(started["error"].as_str().unwrap().starts_with("calls_unavailable"), "{started}");
        assert!(d.cmd(json!({"cmd": "demo", "action": "call", "thread": mia}))["error"]
            .as_str()
            .unwrap()
            .starts_with("calls_unavailable"));
        eprintln!("calling library not available, demo call skipped");
        return;
    }
    assert_eq!(started["ok"], true, "{started}");
    let call_id = started["data"]["call_id"].as_str().unwrap().to_owned();
    let state = |s: &'static str| {
        let id = call_id.clone();
        move |e: &Value| e["ev"] == "call_state" && e["call_id"] == id.as_str() && e["state"] == s
    };
    d.wait("outgoing", state("outgoing"));
    d.wait("ringing at the partner", state("ringing"));
    let connected = d.wait("accepted after ringing", state("connected"));
    assert!(connected["connected_at"].as_i64().unwrap() > 0);
    assert_eq!(d.q(json!({"q": "call_active"}))["call_id"], call_id.as_str());
    assert_eq!(d.cmd(json!({"cmd": "call_set", "call_id": call_id, "mic": false}))["ok"], true);
    d.wait("muted", |e| e["ev"] == "call_state" && e["mic"] == false);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(d.cmd(json!({"cmd": "call_hangup", "call_id": call_id}))["ok"], true);
    let ended = d.wait("ended", state("ended"));
    assert_eq!(ended["reason"], "hangup_local");
    assert_eq!(d.q(json!({"q": "call_active"})), Value::Null);
    let calls = one_to_one(&d);
    assert_eq!(calls.as_array().unwrap().len(), 1, "{calls}");
    assert_eq!(calls[0]["thread"], mia.as_str());
    assert_eq!(calls[0]["call"]["outcome"], "accepted");
    assert_eq!(calls[0]["call"]["direction"], "outgoing");
    assert!(calls[0]["call"]["duration_ms"].as_i64().unwrap() >= 400);

    // Mia calls with video; accepted here, she hangs up.
    assert_eq!(d.cmd(json!({"cmd": "demo", "action": "call", "thread": mia, "video": true}))["ok"], true);
    let incoming = d.wait("incoming", |e| e["ev"] == "call_state" && e["state"] == "incoming");
    assert_eq!((incoming["direction"].as_str(), incoming["video"].as_bool()), (Some("incoming"), Some(true)));
    let id = incoming["call_id"].as_str().unwrap().to_owned();
    assert_eq!(d.cmd(json!({"cmd": "call_accept", "call_id": id, "video": false}))["ok"], true);
    d.wait("connected", |e| e["ev"] == "call_state" && e["call_id"] == id.as_str() && e["state"] == "connected");
    assert_eq!(d.cmd(json!({"cmd": "demo", "action": "call_end"}))["ok"], true);
    let ended = d.wait("ended", |e| e["ev"] == "call_state" && e["call_id"] == id.as_str() && e["state"] == "ended");
    assert_eq!(ended["reason"], "hangup_remote");
    let calls = one_to_one(&d);
    assert_eq!(calls.as_array().unwrap().len(), 2);
    assert_eq!((calls[0]["call"]["call_id"].as_str(), calls[0]["call"]["outcome"].as_str()), (Some(id.as_str()), Some("accepted")));

    // A stranger's call does not ring: a missed call, and the stranger learns that we have to accept first.
    let paula = super::fixtures::people().people.into_iter().find(|p| p.key == "paula").unwrap().aci;
    let paula_thread = crate::ids::contact_thread(&paula.service_id_string());
    assert_eq!(d.cmd(json!({"cmd": "demo", "action": "call", "thread": paula_thread}))["ok"], true);
    let missed = d.wait("missed call", |e| e["ev"] == "message_new" && e["message"]["kind"] == "call" && e["message"]["thread"] == paula_thread.as_str());
    assert_eq!(missed["message"]["call"]["outcome"], "missed");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!d.events.0.lock().unwrap().iter().any(|e| e["ev"] == "call_state" && e["thread"] == paula_thread.as_str()));
    assert_eq!(d.q(json!({"q": "call_active"})), Value::Null);
}

/// Video frames the calling library delivers to its sink (as to the C++ side): demux id, width, height.
struct Frames(Arc<Mutex<Vec<(u32, u32, u32)>>>);

#[cfg(feature = "calls")]
fn video_frames() -> Frames {
    let frames = Frames(Arc::default());
    let sink = frames.0.clone();
    sigmo_calls_sys::set_remote_video_sink(Some(Box::new(move |demux_id, w, h, _| sink.lock().unwrap().push((demux_id, w, h)))))
        .unwrap();
    frames
}

#[cfg(not(feature = "calls"))]
fn video_frames() -> Frames {
    unreachable!("group calls need the calling library")
}

impl Frames {
    /// Waits for a frame of `demux_id` in `size`.
    fn wait(&self, demux_id: u32, size: (u32, u32)) {
        let until = Instant::now() + Duration::from_secs(10);
        while !self.0.lock().unwrap().iter().any(|f| *f == (demux_id, size.0, size.1)) {
            assert!(Instant::now() < until, "no frame {size:?} of {demux_id}: {:?}", self.0.lock().unwrap().last());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// No more frames of `demux_id` come.
    fn stopped(&self, demux_id: u32) {
        std::thread::sleep(Duration::from_millis(200));
        self.0.lock().unwrap().clear();
        std::thread::sleep(Duration::from_millis(300));
        assert!(!self.0.lock().unwrap().iter().any(|f| f.0 == demux_id));
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        #[cfg(feature = "calls")]
        let _ = sigmo_calls_sys::set_remote_video_sink(None);
    }
}

/// The call list without the group calls (the sample account has one in the family group).
fn one_to_one(d: &Demo) -> Value {
    d.q(json!({"q": "calls"})).as_array().unwrap().iter().filter(|c| c["call"]["group"] == false).cloned().collect()
}

/// Group calls on the demo SFU through the whole core: peek, joining the running call, participants and speakers,
/// leaving; a member's ring declined, accepted, and ended by the ringer; a call we start rings and a member joins.
/// Each call leaves one entry in the call list. Needs `libsigmo_calls.so` like the 1:1 calls.
#[test]
fn group_calls_on_the_demo_sfu() {
    let _engine = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("SIGMO_CALLS_AUDIO", "tone");
    let d = Demo::start(json!({}));
    d.connect();
    let person = |key: &str| super::fixtures::people().people.into_iter().find(|p| p.key == key).unwrap().aci.service_id_string();
    let family = d.thread_of("Familie")["id"].as_str().unwrap().to_owned();
    let peek = d.cmd(json!({"cmd": "group_call_peek", "thread": family}));
    if !cfg!(feature = "calls") || peek["error"].as_str().is_some_and(|e| e.starts_with("calls_unavailable")) {
        assert!(peek["error"].as_str().unwrap().starts_with("calls_unavailable"), "{peek}");
        eprintln!("calling library not available, demo group calls skipped");
        return;
    }
    // The call running at start: Thomas and Sabine, started by Thomas; the family group is muted, no notification.
    assert_eq!(peek["ok"], true, "{peek}");
    let running = peek["data"]["group_call"].clone();
    let call_id = crate::calls::group::call_id_from_era("demo").to_string();
    assert_eq!(running["call_id"], call_id.as_str());
    assert_eq!((running["count"].as_u64(), running["joined"].as_bool()), (Some(2), Some(false)));
    assert_eq!(running["creator"], person("papa").as_str());
    assert_eq!(running["acis"], json!([person("papa"), person("mama")]));
    assert_eq!(d.thread_of("Familie")["group_call"], running);
    let entry = |id: &str| {
        let calls = d.q(json!({"q": "calls"}));
        calls.as_array().unwrap().iter().find(|c| c["call"]["call_id"] == id).cloned().unwrap_or(Value::Null)
    };
    assert_eq!((entry(&call_id)["call"]["outcome"].as_str(), entry(&call_id)["call"]["creator"].as_str()), (Some("started"), Some(person("papa").as_str())));
    assert!(!d.events.0.lock().unwrap().iter().any(|e| e["ev"] == "notify" && e["kind"] == "group_call"));

    // Joining: connected with the two, speakers change, then leaving.
    let state = |thread: &str, s: &'static str| {
        let thread = thread.to_owned();
        move |e: &Value| e["ev"] == "call_state" && e["thread"] == thread.as_str() && e["state"] == s
    };
    let started = d.cmd(json!({"cmd": "call_start", "thread": family, "video": false}));
    assert_eq!(started["data"]["call_id"], call_id.as_str(), "{started}");
    let connected = d.wait("joined", |e| state(&family, "connected")(e) && e["count"] == 3 && e["participants"].as_array().is_some_and(|p| p.len() == 2));
    assert_eq!((connected["group"].as_bool(), connected["count"].as_u64(), connected["direction"].as_str()), (Some(true), Some(3), Some("outgoing")));
    assert!(connected["local_demux_id"].as_u64().unwrap() > 0 && connected["connected_at"].as_i64().unwrap() > 0);
    assert_eq!(connected["participants"][0]["aci"], person("papa").as_str());
    assert_eq!(d.q(json!({"q": "call_active"}))["call_id"], call_id.as_str());
    d.wait("a speaker", |e| state(&family, "connected")(e) && e["participants"].as_array().unwrap().iter().any(|p| p["speaking"] == true));
    // Sabine's camera is on: her test picture arrives at the video sink, in the size asked for.
    let sabine = &connected["participants"][1];
    assert_eq!((sabine["aci"].as_str(), sabine["video"].as_bool()), (Some(person("mama").as_str()), Some(true)));
    let demux = sabine["demux_id"].as_u64().unwrap() as u32;
    let frames = video_frames();
    frames.wait(demux, (640, 480));
    let asked = d.cmd(json!({"cmd": "call_video_request", "call_id": call_id, "requests": [{"demux_id": demux, "width": 320, "height": 320}]}));
    assert_eq!(asked["ok"], true, "{asked}");
    frames.wait(demux, (320, 240));
    assert_eq!(d.cmd(json!({"cmd": "call_set", "call_id": call_id, "mic": false}))["ok"], true);
    d.wait("muted", |e| state(&family, "connected")(e) && e["mic"] == false);
    assert_eq!(d.cmd(json!({"cmd": "group_call_peek", "thread": family}))["data"]["group_call"]["joined"], true);
    assert_eq!(d.cmd(json!({"cmd": "call_hangup", "call_id": call_id}))["ok"], true);
    assert_eq!(d.wait("left", state(&family, "ended"))["reason"], "hangup_local");
    frames.stopped(demux);
    let states: Vec<Value> = d.events.0.lock().unwrap().iter().filter(|e| e["ev"] == "call_state" && e["thread"] == family.as_str()).cloned().collect();
    let last_two: Vec<&str> = states[states.len() - 2..].iter().map(|e| e["state"].as_str().unwrap()).collect();
    assert_eq!(last_two, ["connected", "ended"], "leaving shows no other state");
    assert_eq!(d.q(json!({"q": "call_active"})), Value::Null);
    let call = entry(&call_id)["call"].clone();
    assert_eq!((call["outcome"].as_str(), call["direction"].as_str()), (Some("accepted"), Some("incoming")), "{call}");
    assert!(call["duration_ms"].as_i64().unwrap() > 0);
    // The others are still in it.
    let until = Instant::now() + Duration::from_secs(10);
    while d.thread_of("Familie")["group_call"]["joined"] != false {
        assert!(Instant::now() < until, "no peek after leaving");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(d.thread_of("Familie")["group_call"]["count"], 2);

    // A call Lena starts in the hiking group without ringing: a notification.
    let hike = d.thread_of("Wandergruppe Harz")["id"].as_str().unwrap().to_owned();
    assert_eq!(d.cmd(json!({"cmd": "demo", "action": "group_call", "thread": hike, "from": "lena"}))["ok"], true);
    let notify = d.wait("notified", |e| e["ev"] == "notify" && e["kind"] == "group_call" && e["thread"] == hike.as_str());
    assert_eq!(notify["author"], person("lena").as_str());
    let first = d.thread_of("Wandergruppe Harz")["group_call"]["call_id"].as_str().unwrap().to_owned();
    assert_eq!(entry(&first)["call"]["outcome"], "started");
    assert_eq!(d.cmd(json!({"cmd": "demo", "action": "group_call_end", "thread": hike}))["ok"], true);

    // Lena's ring: declined here.
    let ring = |n: usize| {
        assert_eq!(d.cmd(json!({"cmd": "demo", "action": "group_call", "thread": hike, "from": "lena", "ring": true}))["ok"], true);
        let all = || d.events.0.lock().unwrap().iter().filter(|e| state(&hike, "incoming")(e)).cloned().collect::<Vec<_>>();
        let until = Instant::now() + Duration::from_secs(10);
        while all().len() < n {
            assert!(Instant::now() < until, "no ring {n}");
            std::thread::sleep(Duration::from_millis(10));
        }
        let incoming = all()[n - 1].clone();
        assert_eq!((incoming["ringer"].as_str(), incoming["direction"].as_str()), (Some(person("lena").as_str()), Some("incoming")));
        incoming["call_id"].as_str().unwrap().to_owned()
    };
    let ended = |id: &str| {
        let id = id.to_owned();
        d.wait("ended", move |e| e["ev"] == "call_state" && e["call_id"] == id.as_str() && e["state"] == "ended")
    };
    let declined = ring(1);
    assert_eq!(d.cmd(json!({"cmd": "call_decline", "call_id": declined}))["ok"], true);
    assert_eq!(ended(&declined)["reason"], "declined_local");
    assert_eq!(entry(&declined)["call"]["outcome"], "declined");
    assert_eq!(d.cmd(json!({"cmd": "demo", "action": "group_call_end", "thread": hike}))["ok"], true);

    // Accepted: in the call with Lena until we leave.
    let accepted = ring(2);
    assert_eq!(d.cmd(json!({"cmd": "call_accept", "call_id": accepted, "video": false}))["ok"], true);
    let joined = d.wait("accepted", |e| state(&hike, "connected")(e) && e["participants"].as_array().is_some_and(|p| p.len() == 1));
    assert_eq!((joined["call_id"].as_str(), joined["direction"].as_str()), (Some(accepted.as_str()), Some("incoming")));
    assert_eq!(d.cmd(json!({"cmd": "call_hangup", "call_id": accepted}))["ok"], true);
    assert_eq!(ended(&accepted)["reason"], "hangup_local");
    assert_eq!(entry(&accepted)["call"]["outcome"], "accepted");
    assert_eq!(d.cmd(json!({"cmd": "demo", "action": "group_call_end", "thread": hike}))["ok"], true);

    // Lena gives up ringing: missed.
    let missed = ring(3);
    assert_eq!(d.cmd(json!({"cmd": "demo", "action": "group_call_end", "thread": hike}))["ok"], true);
    assert_eq!(ended(&missed)["reason"], "missed");
    assert_eq!(entry(&missed)["call"]["outcome"], "missed");

    // A call we start in the moving group rings at the others, David joins.
    let moving = d.thread_of("Umzug Oktober")["id"].as_str().unwrap().to_owned();
    let ours = d.cmd(json!({"cmd": "call_start", "thread": moving, "video": true}));
    assert_eq!(ours["data"]["call_id"], "0", "{ours}");
    let with_david = d.wait("a member answered", |e| {
        state(&moving, "connected")(e) && e["participants"].as_array().is_some_and(|p| p.iter().any(|p| p["aci"] == person("david").as_str()))
    });
    assert_eq!((with_david["video"].as_bool(), with_david["local_video"].as_bool()), (Some(true), Some(true)));
    let id = with_david["call_id"].as_str().unwrap().to_owned();
    assert_ne!(id, "0");
    assert_eq!(d.thread_of("Umzug Oktober")["group_call"]["creator"], d.q(json!({"q": "account"}))["aci"]);
    assert_eq!(d.cmd(json!({"cmd": "call_hangup", "call_id": id}))["ok"], true);
    ended(&id);
    let call = entry(&id)["call"].clone();
    assert_eq!((call["outcome"].as_str(), call["direction"].as_str()), (Some("accepted"), Some("outgoing")), "{call}");
    let group_calls = d.q(json!({"q": "calls"})).as_array().unwrap().iter().filter(|c| c["call"]["group"] == true).count();
    assert_eq!(group_calls, 6);
}
