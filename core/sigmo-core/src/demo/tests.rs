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
    let found = d.cmd(json!({"cmd": "contact_lookup", "phone": "+4915199999999"}));
    assert_eq!(found["ok"], true);
}
