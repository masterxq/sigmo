# Schnittstelle Kern <-> Oberfläche

Der Rust-Kern (`core/sigmo-ffi`) und die C++-Seite (`src/bridge/CoreBridge`) tauschen JSON aus. Das hält die
cxx-Brücke klein. Für Oberflächenentwicklung, Bildschirmfotos und UI-Tests ohne Signal-Konto gibt es den
Demo-Modus des Kerns (siehe unten).

## Brücke (cxx)

```rust
// Rust stellt bereit
fn sigmo_core_start(data_dir: &str, db_key: &str, sink: UniquePtr<EventSink>) -> Result<Box<CoreHandle>>;
fn sigmo_core_start_demo(data_dir: &str, options: &str, sink: UniquePtr<EventSink>) -> Result<Box<CoreHandle>>;
impl CoreHandle {
    fn command(&self, json: &str) -> u64;   // asynchron, liefert die Befehls-ID; Ergebnis als Ereignis "result"
    fn query(&self, json: &str) -> String;  // synchron, nur lesend, aus dem Qt-Hauptthread; antwortet sofort aus der DB
    fn shutdown(&self) -> bool;             // sauber beenden (blockiert höchstens 2 s), true = Kern-Thread beendet
}
fn sigmo_log_init(sink: UniquePtr<LogSink>, filter: &str); // einmal, vor sigmo_core_start
fn sigmo_log_set_filter(filter: &str) -> bool;              // zur Laufzeit
// C++ stellt bereit
class EventSink { void deliver(rust::Str json) const; };  // wird aus dem Kern-Thread gerufen
class LogSink { void write(std::uint8_t level, rust::Str target, rust::Str message) const; };  // beliebige Threads
```

`EventSink::deliver` darf nur kopieren und per `QMetaObject::invokeMethod(..., Qt::QueuedConnection)` in den
Hauptthread weiterreichen.

`shutdown`: ab dem Aufruf liefert der Kern keine Ereignisse mehr an den Sink (auch keine `result` für danach
gesendete Befehle). Rückgabe `false` heißt: der Kern-Thread lief nach 2 s noch (er beendet sich weiter und hält
bis dahin die Datenbanken offen); ein erneuter Aufruf wartet noch einmal bis zu 2 s und meldet dann `true`, sobald
er beendet ist. Pro Prozess und Datenordner läuft höchstens ein Kern: `sigmo_core_start` schlägt mit
`core_running: …` fehl, solange ein früherer Kern-Thread desselben Ordners (gleicher Pfad) noch läuft.

Fehler von `sigmo_core_start` beginnen mit einer Klasse: `wrong_key:` (eine Datenbank öffnet mit dem Schlüssel
nicht; SQLCipher unterscheidet das nicht von einer zerstörten Datei), `db_corrupt:`, `storage_full:`, `io:` (andere
Dateisystemfehler), `core_running:`.

### Logging

Ein Log-Strom: `sigmo_log_init` leitet alle `tracing`-Ausgaben des Kerns an `LogSink::write` (Stufe 1 = error,
2 = warn, 3 = info, 4 = debug, 5 = trace; `target` = Rust-Modulpfad; `message` = Text mit Feldern als
` key=value`, ohne Zeitstempel). Die C++-Seite ergänzt Zeit, führt das Log mit dem eigenen zusammen, ersetzt
Kennungen durch Pseudonyme und speichert. Ohne `sigmo_log_init` schreibt der Kern nach stderr (Tests, `sigmo-cli`).

- `filter`: `EnvFilter`-Direktiven, z. B. `warn,sqlx=error,sigmo_core=info` (Vorgabe, auch bei leerem oder
  ungültigem Filter). Ist `SIGMO_LOG` gesetzt, gilt dessen Wert und `sigmo_log_set_filter` liefert `false`.
- presage und libsignal loggen nie unterhalb von `info`, unabhängig vom Filter (sie geben auf `debug` Inhalte
  von Sync-Nachrichten und Schlüssel aus).
- Der Kern loggt keine Nachrichteninhalte, Namen, Telefonnummern, Schlüssel oder Dateipfade. Kennungen (ACI,
  Thread-IDs `c:…`/`g:…`) stehen im Klartext im Text; das Pseudonymisieren übernimmt die C++-Seite.
- `info` = Meilensteine mit Zahlen (Start, Verbindung, Warteschlange, Syncs, Senden), `debug` = einzelne
  Vorgänge, `trace` = Einzelheiten je Nachricht.

## Bezeichner

- Thread: `"c:<aci-uuid>"` (Einzelchat), `"c:PNI:<pni-uuid>"` (Einzelchat mit jemandem, den nur die Nummer gefunden hat,
  siehe Neuer Chat per Nummer), `"g:<group-id-hex>"` (Gruppe v2, Gruppen-ID = 32 Byte hex), `"n:self"` (Notiz an mich).
- Nachricht: Signal kennt eine Nachricht über (Autor-ACI, Sendezeitstempel ms). Lokal zusätzlich `id` (int64, Zeilen-ID).
- Zeiten: Millisekunden seit Epoche (int64).
- Dateien: absolute Pfade.
- Gruppen-ID: die 32 Byte `GroupIdentifier` (aus dem Master-Key abgeleitet), wie in `TypingMessage.group_id`.

## Befehle (`command`)

Jeder Befehl ist ein Objekt mit `"cmd"`. Läuft der Kern nicht (Start fehlgeschlagen, gestoppt), antwortet die
C++-Seite selbst mit `{"ev":"result","id":<id>,"ok":false,"error":"core_stopped"}`. Der Kern antwortet mit `{"ev":"result","id":<id>,"ok":true|false,"cmd":"<cmd>","error":"...","data":{...}}`.
`data` gibt es nur bei `ok:true` (immer ein Objekt, oft `{}`), `error` nur bei `ok:false`. Ein Befehl ohne `cmd` oder
kein JSON liefert sofort `result {ok:false, error:"invalid_command"}` (ohne `cmd`). Befehle laufen nebenläufig; die
Reihenfolge der `result`-Ereignisse entspricht nicht unbedingt der Reihenfolge der Befehle.

| cmd | Felder | Wirkung / Folgeereignisse |
|---|---|---|
| `link_secondary` | `device_name` | `provisioning_url {url}` (als QR anzeigen), dann `account_state`; `result` erst nach dem Koppeln oder mit Fehler `provisioning_expired` (Code serverseitig abgelaufen; erneut `link_secondary` für einen neuen Code), `linking_failed: …`, `cancelled`. Ein neuer `link_secondary` beendet einen laufenden (der antwortet `cancelled`, ohne den Zustand zu ändern). Danach fordert der Kern Kontakte, Blockliste und Einstellungen beim Hauptgerät an und liest den Storage Service (siehe Sync) |
| `cancel_linking` | | beendet ein laufendes Koppeln (`account_state` `unregistered`); `data {cancelled}` (false: lief keins) |
| `register_primary` | `phone` (E.164), `captcha` (optional), `transport` `sms`/`voice` | `registration {step, ...}`; Sitzung bleibt erhalten, `voice` danach in derselben Sitzung. Der Server ruft erst an, nachdem in der Sitzung eine SMS versucht wurde: `voice` als erste Anforderung schickt dann stattdessen die SMS (`code_sent` mit `voice_refused`) |
| `confirm_code` | `code` | `account_state`; bei Registrierungssperre `registration {step:"failed", message:"registration_lock"}` und Fehler `registration_lock` (Wiederherstellen per Signal-PIN gibt es nicht, siehe Architektur) |
| `logout` | | Konto lokal entfernen (auch im Zustand `unlinked`: löscht die verbliebenen Chats) |
| `devices` | | `result.data.devices [{id, name, created, last_seen, this_device}]` |
| `link_device` | `url` (`sgnl://linkdevice?uuid=…&pub_key=…` aus dem QR-Code des neuen Geräts) | nur auf dem Hauptgerät: koppelt das neue Gerät; `data {}`; Fehler `invalid_link` |
| `unlink_device` | `device_id` | |
| `connect` | `mode` `persistent`/`drain` | `connection`; bei `drain` nach `queue_empty` selbst trennen (siehe Verbindung) |
| `disconnect` | | schließt die Verbindung, dann genau ein `connection {state:"offline"}` (auch ohne bestehende Verbindung) |
| `keepalive` | `ping` (Vorgabe true), `timeout_ms` (Vorgabe 5000) | `rtt_ms`; Fehler `not_connected`, `timeout`. Mit `ping` fragt der Kern den Server auf den offenen Websockets nach einem Keepalive und wartet auf die Antwort. Danach wartet er, bis alles verarbeitet ist, was vor der Antwort ankam, und bis Ausstehendes gesendet ist (höchstens 2 s). Für Läufe im Hintergrund und vor dem Schlaf: nach der Antwort darf der Prozess eingefroren werden, ohne dass Arbeit liegen bleibt. Ein Fehler heißt: Verbindung neu aufbauen (siehe Verbindung) |
| `send` | `thread`, `body`, `mentions` `[{start, length, aci}]` (optional, siehe Erwähnungen), `quote` `{author, ts}` (optional), `attachments` `[path` oder `{path, voice_note}]` (`voice_note:true` = Sprachnachricht), `sticker` `{pack_id, sticker_id}` (optional, statt Text und Dateien; siehe Sticker), `local_id` | `message_new` sofort (Status `pending`), später `message_updated`; `result.data {message_id, ts}`; leert den Entwurf des Threads. In einer Gruppe, deren Mitglied wir nicht (mehr) sind, Fehler `not_member`; Nachrichten von Nichtmitgliedern einer Gruppe verwirft der Kern beim Empfang |
| `schedule` | `thread`, `at` (ms, in der Zukunft), sonst wie `send` (`body`, `mentions`, `quote`, `attachments`; keine Sticker) | geplante Nachricht (siehe Geplante Nachrichten): `data {id}`, Ereignis `scheduled`; Fehler `invalid_time` (Zeit vorbei), `empty message`, `unknown group` |
| `schedule_update` | `id`, `at` (optional), `body` + `mentions` (optional; ein neuer Text ersetzt die Erwähnungen) | `data {id}`, `scheduled`; Fehler `not_found`, `invalid_time` |
| `schedule_delete` | `id` | löscht sie samt Dateikopien: `data {id}`, `scheduled`; Fehler `not_found` |
| `schedule_send_now` | `id` | sendet sofort wie `send` (ohne den Entwurf zu leeren): `data {message_id, ts}`, `scheduled` |
| `react` | `thread`, `target_author`, `target_ts`, `emoji`, `remove` | `message_updated`; `data {message_id}` |
| `edit` | `thread`, `target_ts`, `body`, `mentions` (optional, wie bei `send`) | `message_updated` (nur eigene, Signal-Grenze 24 h, sonst `edit_window_expired`); `data {message_id}` |
| `poll_create` | `thread`, `question`, `options` `[text]` (mindestens 2), `multiple` (bool) | Umfrage als eigene Nachricht: `message_new` (`pending`), `data {message_id, ts}` |
| `poll_vote` | `thread`, `target_author`, `target_ts`, `options` `[index]` (`[]` zieht die Stimme zurück) | ersetzt unsere Stimme, `message_updated`; Fehler `poll_ended` (beendet oder keine Umfrage); `data {message_id}` |
| `poll_end` | `thread`, `target_ts` | beendet eine eigene Umfrage: `message_updated`, Systemnachricht `poll_ended:<frage>`; `data {message_id}` |
| `view_once_open` | `message_id` | Einmal-Ansicht wurde angesehen: Dateien weg, `view_once.viewed:true`; an die eigenen Geräte (Sync) und mit Lesebestätigungen an den Absender (`viewed`); `data {message_id}` |
| `sticker_packs` | | installierte Stickerpakete: `data {packs: [{id, title, author, cover, stickers: [{id, emoji, file}]}]}` (`id` hex, `cover`/`file` Pfade) |
| `sticker_pack_install` | `message_id`, `index` (Sticker einer empfangenen Nachricht) oder `pack_id`, `pack_key` (hex) | lädt das Paket und meldet es den eigenen Geräten; `data {pack_id}` bzw. `{pack_id, already:true}` |
| `delete` | `thread`, `target_author`, `target_ts`, `scope` `me`/`everyone` | `message_updated` bzw. `message_removed`; `data {message_id}`; `me` geht als „für mich gelöscht“ auch an die eigenen Geräte (siehe Geteilter Zustand) |
| `mark_read` | `thread`, `up_to_ts` | Lesebestätigungen senden, `thread_updated`, `unread_total`; `data {count}` |
| `typing` | `thread`, `started` | nur wenn online; `data {sent}` |
| `set_draft` | `thread`, `text` | |
| `thread_delete` | `thread` | Verlauf lokal löschen, `thread_removed`; der Chat bleibt verborgen (Abfragen `threads`/`thread` liefern ihn nicht, Stumm/Timer bleiben erhalten), bis wieder eine Nachricht darin ankommt oder gesendet wird; auch an die eigenen Geräte |
| `thread_archive` | `thread`, `archived` | `thread_updated`; Fehler `not_found` ohne diesen Chat; geht an die eigenen Geräte (Storage Service) |
| `thread_mute` | `thread`, `until` (0 = aus, -1 = immer) | `thread_updated`, `unread_total`; sonst wie `thread_archive` |
| `thread_set_expiry` | `thread`, `seconds` (0 = aus) | Verschwindende Nachrichten (siehe unten): Systemnachricht `expire_timer:<s>` (`outgoing:true`), `thread_updated` mit `expire_timer`; `data {thread, seconds}`. Einzelchat/Notiz sofort lokal, Versand über die Warteschlange; Gruppe direkt am Gruppenserver (online nötig, Fehler wie `group_update`) |
| `group_create` | `title`, `members` `[aci]`, `avatar` (Pfad, optional) | `thread_updated`, `result.data.thread` |
| `group_update` | `group`, `title`/`description`/`avatar` (je optional; `avatar:""` entfernt) | `group_updated`; `data {thread}` |
| `group_add_members` | `group`, `members` `[aci]` | `data {thread, added, invited}` |
| `group_remove_member` | `group`, `member` (Mitglied oder Einladung) | `data {thread}` |
| `group_leave` | `group`, `new_admin` (ACI, optional) | `data {thread}`; als letzter Admin einer Gruppe mit weiteren Mitgliedern ohne `new_admin` Fehler `last_admin` |
| `group_answer_request` | `group`, `member` (ACI), `approve` (bool) | Admin: Beitrittsanfrage (Einladungslink mit Freigabe) annehmen oder ablehnen; Abgelehnte bekommen die Änderung direkt; `data {thread}`; Fehler `not_found` (keine Anfrage) |
| `group_link_info` | `link` (`https://signal.group/#…` oder `sgnl://signal.group/#…`) | was die Gruppe Link-Inhabern zeigt: `data {group, title, description, avatar, member_count, approval, state}`; `approval`: ein Admin muss zustimmen; `state` `none`/`requested` (unsere Anfrage wartet)/`member`; `avatar` ist der Pfad des Gruppenbilds (dieselbe Datei wie später im Chat). Fehler `invalid_link`, `link_inactive` (Link aus oder neu erzeugt, Gruppe weg oder wir wurden entfernt; der Server unterscheidet das nicht) |
| `group_join` | `link` | beitreten (`data {thread, state:"member"}`, Systemnachricht `member_joined`, die Mitglieder bekommen die Änderung) oder bei Freigabe anfragen (`state:"requested"`: Platzhalter-Chat mit `requested:true`, `left:true` und Systemnachricht `join_requested`, siehe Beitrittsanfrage); schon Mitglied: sofort `member`. Fehler wie `group_link_info` |
| `group_join_cancel` | `group` | eigene Anfrage zurückziehen: `data {thread, state:"cancelled"}` und `thread_removed`; hat ein Admin inzwischen zugestimmt, bleibt die Gruppe (`state:"member"`). Fehler `not_found` (keine offene Anfrage), `link_inactive` |
| `profile_set` | `given_name`, `family_name`, `about`, `avatar` (Pfad, `""` entfernt, fehlt = unverändert) | `profile_updated`; `data` wie Abfrage `profile` |
| `contact_lookup` | `phone` oder `username` | `result.data {aci, name}` oder Fehler `not_found`; `aci` ist bei einer Nummer, deren Konto Sigmo nicht kennt, `PNI:<uuid>` (Chat `c:PNI:<uuid>`, siehe Neuer Chat per Nummer) |
| `attachment_download` | `message_id`, `index` | `message_updated`; `data {file}` oder `{already:true}` |
| `block` | `aci` oder `group`, `blocked` | `thread_updated`, `contacts_changed`; `data {blocked, synced}` (`synced`: Blocklisten-Sync an die eigenen Geräte liegt in der Warteschlange); außerdem in den Storage Service |
| `verify_identity` | `aci`, `verified` | `data {safety_number, verified}` |
| `submit_captcha` | `captcha` (Token aus `signalcaptcha://…`, Präfix wird entfernt), `token` (aus `captcha_required`, optional = der offene) | löst die Server-Prüfung, danach sendet die Warteschlange weiter; Fehler `no_challenge`, `captcha rejected: …` |
| `set_options` | `read_receipts`, `typing_indicators`, `link_previews`, `calls_relay`, `calls_when_muted` (je bool), `auto_download_max_bytes` (Zahl, 0 = aus), je optional, fehlt = unverändert | `data` wie Abfrage `options`; bei Änderung Ereignis `options`; auf dem Hauptgerät Sync der ersten drei Schalter an gekoppelte Geräte, `calls_when_muted` über den Storage Service |
| `request_sync` | `what` `contacts`/`blocked`/`config`/`groups` | fordert beim Hauptgerät erneut an (`contacts` liest zusätzlich den Storage Service) bzw. gleicht den Storage Service ab (`groups`); Ereignisse `sync`; nur auf gekoppelten Geräten (sonst `not_supported`). Ist Sigmo selbst das Hauptgerät, beantwortet es solche Anfragen seiner gekoppelten Geräte: Kontakte (Nummer, Adressbuchname, Timer), Blockliste, Einstellungen; die Schlüssel beantwortet presage |
| `call_start` | `thread` (Einzel- oder Gruppenchat), `video` (bool), `ring` (bool, nur Gruppen, optional) | Anruf beginnen bzw. einem Gruppenanruf beitreten (siehe Anrufe, Gruppenanrufe): `data {call_id}`, danach `call_state`; Fehler `busy` (es läuft schon ein Anruf), `blocked`, `not_member` (Gruppe verlassen), `full` (Gruppenanruf voll), `not_supported` (`n:self`, Chat per Nummer), `calls_unavailable` |
| `call_accept` | `call_id`, `video` (bool, eigene Kamera an) | eingehenden Anruf annehmen (Gruppe: beitreten); `data {call_id}`; Fehler `not_found` (Anruf schon vorbei) |
| `call_decline` | `call_id` | eingehenden Anruf ablehnen (`call_state` `ended`, `reason:"declined_local"`) |
| `call_hangup` | `call_id` | auflegen bzw. ausgehenden Anruf abbrechen (Gruppe: verlassen) |
| `call_video_request` | `call_id`, `requests` `[{demux_id, width, height}]` | nur Gruppen: in welcher Größe (Pixel der Kachel, 0 = nicht sichtbar) die Oberfläche das Bild jedes Teilnehmers zeigt; der SFU schickt danach passende Auflösungen (siehe Gruppenanrufe) |
| `group_call_peek` | `thread` (Gruppe) | fragt den SFU, ob in der Gruppe ein Anruf läuft und wer drin ist; Ergebnis in `thread.group_call` (`thread_updated`); `data {group_call}` (Objekt oder null); Fehler `not_member`, `calls_unavailable` |
| `call_set` | `call_id`, `mic` (bool), `video` (bool), je optional | Mikrofon stumm bzw. eigene Kamera an/aus; die Gegenseite erfährt es; `call_state` |
| `call_log_delete` | `call_ids` `[call_id]` | Einträge aus der Anrufliste löschen (`message_removed`), geht an die eigenen Geräte; `data {removed}` |
| `call_log_clear` | | ganze Anrufliste löschen, geht an die eigenen Geräte; `data {removed}` |
| `demo` | `action`, `thread`, ... | nur im Demo-Modus (sonst `unknown_command`), siehe Demo-Modus |
| `network` | `metered` (bool) | Laufzeitzustand, nicht gespeichert: bei Volumentarif lädt der Kern nur noch Sprachnachrichten automatisch; `data {metered}` |

Fehlertexte (`result.error`, maschinenlesbar am Anfang, ggf. mit Erläuterung nach `:`): `not_registered`,
`already_registered`, `unknown_command`, `not_found`, `not_member`, `forbidden`, `last_admin`, `conflict`,
`rate_limited`, `rejected`, `invalid_phone`, `no_identity`, `not_supported`, `edit_window_expired`,
`no_registration_session`, `wrong_code`, `registration_lock`, `session_expired`, `poll_ended`, `unknown group: …`,
`invalid group: …`, `invalid thread id: …`, `message not found`, `empty message`, `missing seconds`,
`invalid seconds: …`, `provisioning_expired`, `linking_failed: …`, `cancelled`, `invalid_link`, `link_inactive`,
`invalid_time`, `busy`, `blocked`, `full`, `calls_unavailable`. Andere Fehler sind freier Text.
Fehler von `sigmo_core_start` siehe Brücke.

## Demo-Modus

`sigmo_core_start_demo` startet denselben Kern mit einer lokalen Attrappe des Signal-Dienstes statt des Netzes:
Senden, Empfangen, Anhänge, Profile, Gruppenserver, Geräte und Storage Service antworten aus Beispieldaten. Alles
andere (Datenbank, Warteschlange, Empfangsverarbeitung, Gruppen- und Profillogik, Ereignisse, Abfragen) ist der
Code eines echten Kontos; der Kern baut im Demo-Modus nie eine Verbindung auf und kennt kein echtes Konto.

- `data_dir` muss leer sein oder von einem früheren Demo-Kern stammen (Marke `.sigmo-demo`, legt der Kern an);
  sonst Startfehler `io: not a demo directory …`. Ohne Datenbankschlüssel (unverschlüsselt).
- `options` (JSON, alles optional): `state` `registered` (Vorgabe: Beispielkonto, gekoppeltes Gerät) oder
  `unregistered` (Einrichtung: Koppeln oder Registrieren legt dann das Beispielkonto an), `link_delay_ms` (Vorgabe
  8000: Zeit von `provisioning_url` bis zum Abschluss des Koppelns), `simulate` (bool, Vorgabe false: solange
  verbunden alle 9 s Tippen und eine Nachricht in einem von vier Chats), `auth_recheck_ms` (Vorgabe 300: Abstand
  der Prüfungen, die eine Ablehnung des Geräts bestätigen, beim echten Dienst 5 min; siehe Abgemeldetes Gerät).
- Mit `state:"registered"` ist das Konto vollständig, wenn `sigmo_core_start_demo` zurückkehrt (Debug-Bau etwa
  1,5 s, Bilder werden erzeugt): Abfragen sehen sofort alle Daten. Einzelereignisse des Befüllens gibt es nicht;
  danach (beim Start also schon während `sigmo_core_start_demo`, nach Koppeln/Registrieren später) kommen
  `account_state`, `profile_updated`, `contacts_changed`, `thread_updated` je Chat und `unread_total`.
- Wie echt: gesendet wird erst nach `connect` (dann `sent`, nach 0,6 s `delivered`, nach 2 s `read`); ohne
  Verbindung bleiben Nachrichten `pending`. Die Nachricht „Bist du noch dabei?“ an Robert Kühn (Kontakt ohne Signal-Konto)
  wird nach dem ersten `connect` `failed` (mit `error {scope:"send"}`). Ein gekoppeltes Demo-Gerät fordert wie
  echt Kontakte, Blockliste und Einstellungen an und bekommt sie.
- Registrieren: `register_primary` ohne `captcha` -> `captcha_required`, mit beliebigem `captcha` -> `code_sent`
  (und `voice_available`), für deutsche Festnetznummern (`+49`, nicht `+491`) statt SMS gleich
  `voice_available {in_seconds:0, sms_unavailable:true}`; ein Anruf vor dem ersten SMS-Versuch wird wie beim Server abgelehnt; `confirm_code`: 6 Ziffern gelten, beginnt der Code mit `9`, kommt die
  Registrierungssperre (`failed`, Fehler `registration_lock`), sonst `wrong_code`.
- `contact_lookup`: bekannte Nummern und Benutzernamen (`finn.42`) finden ihre Person, eine Nummer mit `404`
  niemanden (`not_found`), jede andere Nummer die Beispielperson „Paula Richter“ als Fremde, nur über ihre PNI (Chat
  `c:PNI:…`); ihre Zustellquittung trägt die PNI-Signatur und verschiebt den Chat auf ihre ACI.
- Beispieldaten (feste ACIs, Nummern `+49151000001xx`, eigene Nummer `+4915100000000`, Name Alex Berger):
  Einzelchats mit Bildern, Sprachnachrichten (WAV, mit `duration_ms`), Sticker, Zitat, Reaktionen, bearbeiteter
  und gelöschter Nachricht, PDF (`remote`), verschwindenden Nachrichten, `identity_changed`; Gruppen mit Admins,
  offener Einladung, Einladungslink, Beschreibung, Bild; ungelesene, stumme, archivierte Chats (Zustand aus dem
  Storage Service der Attrappe, wie bei einem gekoppelten Gerät), Entwurf, Notiz an
  mich; Kontakt nur mit Nummer, nur mit Benutzername, nur mit ACI, blockiert, verifiziert; Gruppenmitglied ohne
  Einzelchat mit Bild und Nummer (Clara Wagner); drei Geräte. Dazu: Erwähnungen, fette und verdeckte Textstellen
  und eine Umfrage (mit Stimmen) in der Wandergruppe, eine eigene offene Umfrage im Balkon-Chat, eine Story, eine
  Antwort auf eine Story und ein Foto zur einmaligen Ansicht von Mia, eine Kontaktkarte von Jonas, ein Gruppenanruf
  in „Familie“, eine beendete Umfrage mit Stimmen in „Balkonkraftwerk Sammelbestellung“; ein installiertes
  Stickerpaket (Mias Sticker) und ein nicht installiertes (Bens Sticker in der Wandergruppe, `sticker_pack_install`
  holt es); eine geplante Nachricht an Lena (morgen 08:00 UTC).
- Einladungslinks zu Gruppen, in denen das Demo-Konto nicht ist: Emma schickt den Link zu „Lauftreff Nord“
  (offen, Beitritt sofort), Finn den zu „Repair-Café Helfer“ (mit Freigabe; der Admin stimmt einer Anfrage etwa
  4 s später zu, die Antwort kommt bei Verbindung).
- Befehl `demo` (Gegenseite spielen; braucht ein Konto, Wirkung wie eingehende Nachrichten erst bei Verbindung):

| action | Felder | Wirkung |
|---|---|---|
| `receive` | `thread`, `body` (optional), `from` (optional, Schlüssel einer Demo-Person, auch Nichtmitglied) | Nachricht der Person bzw. eines Gruppenmitglieds |
| `typing` | `thread`, `started` (Vorgabe true) | Tippanzeige |
| `call` | `thread`, `video` | die Demo-Person ruft an (echter Anruf mit der Demo-Gegenstelle, siehe Anrufe) |
| `call_end` | | die Demo-Gegenstelle legt auf |
| `group_call` | `thread` (Gruppe), `from` (optional, Schlüssel eines Mitglieds), `ring` (bool), `video` (bool) | das Mitglied startet einen Gruppenanruf bzw. tritt dem laufenden bei (siehe Gruppenanrufe); mit `ring` klingelt es hier |
| `group_call_end` | `thread` | alle Demo-Personen verlassen den Gruppenanruf (ein Klingeln endet als verpasst) |
| `send_captcha` | | der Dienst verlangt vor dem nächsten Senden eine Prüfung (`captcha_required`); `submit_captcha` mit beliebigem `captcha` löst sie |
| `phone_state` | `thread`, `muted_until`, `archived` (je optional) | das Telefon schaltet den Chat stumm bzw. archiviert ihn: neuer Eintrag im Storage Service der Attrappe, `FetchLatest` an dieses Gerät; Fehler, wenn das Telefon keinen Eintrag für den Chat hat |
| `unlink` | | das Telefon entkoppelt dieses Gerät: die Verbindung endet, der Dienst lehnt das Gerät ab (Zustand `unlinked` nach der dritten Ablehnung, etwa 2 x `auth_recheck_ms`); `link_secondary` koppelt wieder |
| `drop_connection` | | die Verbindung bricht ab (Netzwechsel, Serverneustart), das Gerät bleibt angenommen |
| `auth_answers` | `answers` (Liste, optional) | Antworten auf die nächsten Prüfungen der Zugangsdaten: HTTP-Status (`401`, `403`, `503` ...) oder `"network"` (Dienst nicht erreicht); danach wieder der echte Zustand. `data {pending}`: noch nicht verbrauchte Antworten |

- Ein Neustart mit demselben Ordner behält die Datenbank; Gruppenänderungen und Storage-Service-Einträge der
  vorigen Sitzung kennt die Attrappe dann nicht mehr (sie beginnt wieder mit den Beispieldaten).

## Ereignisse (`EventSink::deliver`)

| ev | Felder |
|---|---|
| `account_state` | `state` `unregistered`/`linking`/`registering`/`registered`/`unlinked`, `number`, `aci`, `device_id`, `primary` (siehe Abgemeldetes Gerät) |
| `provisioning_url` | `url` |
| `registration` | `step` `captcha_required`/`code_sent`/`voice_available` `{in_seconds}`/`failed`, `message` (Felder je Schritt siehe unten) |
| `connection` | `state` `offline`/`connecting`/`online`/`draining`, `error` (nur bei `offline` nach Abbruch) |
| `queue_empty` | (je Verbindung, siehe Verbindung) |
| `sync` | `what`, `state`, `count` (optional), `error` (optional), `at` - siehe Sync |
| `contacts_changed` | (keine Felder) - Kontakte oder Profile haben sich geändert (Kontakt-Sync, Storage Service, Profilabruf, `contact_lookup`, Blockieren): Abfrage `contacts` neu laden |
| `message_new` | `message` (siehe unten) |
| `message_updated` | `message` |
| `message_removed` | `thread`, `id` |
| `thread_updated` | `thread` (siehe unten) |
| `thread_removed` | `thread`, `merged_into` (nur wenn ein Chat per Nummer zum Chat des Kontos wurde: dessen ID; die Oberfläche zeigt dann ihn) |
| `typing` | `thread`, `author`, `started` |
| `unread_total` | `count` - Summe `unread` aller nicht stummgeschalteten Threads (archivierte zählen mit); kommt auch einmal beim Start |
| `notify` | `thread`, `message_id`, `title` (Chatname), `body` (Text, sonst wie `thread.last_snippet`), `mentions` und `kind` (wie `thread.last_mentions`/`last_kind`), `author` (ACI des Autors), `sender_name` (sein Name), `avatar` - nur für neue, ungelesene Nachrichten (`kind:"text"`) von anderen, nicht für eigene oder Systemnachrichten (Ausnahme: ein Gruppenanruf, den jemand anderes begonnen hat, `kind:"group_call"`, siehe Gruppenanrufe); in stummen Chats nur, wenn die Nachricht uns erwähnt und der Chat das erlaubt (Storage-Service-Feld `dontNotifyForMentionsIfMuted` der Gruppe nicht gesetzt; ohne Eintrag erlaubt, wie bei Signal); auf einem neu gekoppelten Gerät erst nach dem ersten Lesen des Storage Service |
| `notify_clear` | `thread` - offene Benachrichtigungen des Chats zurückziehen: auf einem anderen Gerät gelesen, stumm geschaltet oder blockiert (hier oder anderswo), Chat gelöscht, oder gelöschte Nachrichten lassen nichts Ungelesenes übrig |
| `profile_updated` | `profile` |
| `group_updated` | `thread` (Thread-ID als Zeichenkette, kein Objekt; Objekt per Abfrage `thread`) |
| `identity_changed` | `aci` - der Sicherheitsschlüssel hat sich geändert; im Chat `c:<aci>` steht zusätzlich die Systemnachricht `identity_changed` |
| `call_state` | siehe Anrufe |
| `error` | `scope` (`account`, `send`), `message` - `send` nur für endgültig gescheiterte Aktionen des Nutzers (Nachricht, Reaktion, Bearbeiten, Löschen, Timer), nicht für Quittungen und Sync-Nachrichten |
| `options` | `read_receipts`, `typing_indicators`, `link_previews`, `auto_download_max_bytes`, `calls_relay`, `calls_when_muted` - nach `set_options`, Sync vom Hauptgerät oder einem gelesenen Kontoeintrag des Storage Service |
| `captcha_required` | `scope` (`send`), `token`, `options` (z. B. `["captcha","pushChallenge"]`) - der Server nimmt erst nach einer Prüfung wieder Nachrichten an (siehe unten) |
| `scheduled` | `thread` (dessen geplante Nachrichten sich änderten; leer beim Start), `next` (Zeit der frühesten geplanten Nachricht aller Chats, 0 = keine) - kommt beim Start, nach jeder Änderung und wenn eine fällig wurde (siehe Geplante Nachrichten) |

### Felder von `registration`

| step | Felder |
|---|---|
| `code_sent` | `transport` (`sms`/`voice`), `next_sms`, `next_call`, `next_verification_attempt` (Sekunden oder null); `voice_refused: true`, wenn ein Anruf verlangt war und der Server zuerst die SMS geschickt hat |
| `voice_available` | `in_seconds`; kommt direkt nach `code_sent`, sobald der Server `nextCall` liefert. Mit `sms_unavailable: true` statt `code_sent`, wenn der Server für die Nummer keine SMS zulässt (Festnetz); dann nur `transport: "voice"` |
| `captcha_required` | - (Captcha von `https://signalcaptchas.org/registration/generate.html`, dann `register_primary` mit `captcha`) |
| `failed` | `message` (`rate_limited`, `wrong code`, `verification session expired`, `registration_lock` (mit `time_remaining`; Wiederherstellen per PIN ist nicht umgesetzt) oder Servertext), ggf. `retry_after` (Sekunden), `next_sms`, `next_call` |

### Neuer Chat per Nummer

Die Kontaktsuche (CDSI) nennt zu einer Nummer die ACI nur, wenn die Anfrage den passenden Zugriffsschlüssel (aus dem
Profilschlüssel) mitbringt; sonst nur die PNI (Telefonnummer-Identität). `contact_lookup {phone}` schickt die
ACIs und Zugriffsschlüssel der bekannten Kontakte mit, deren Nummer passt oder unbekannt ist. Kennt Sigmo das Konto
nicht, beginnt der Chat auf der PNI:

- Kontakt `PNI:<uuid>` mit der Nummer, Chat `c:PNI:<uuid>` (Titel: Nummer). Gesendet wird an die PNI, ohne Sealed
  Sender (der Server verlangt dabei bei neuen Konten eher ein Captcha, siehe unten).
- Das Gegenüber beweist in seinen Antworten (auch in der Zustellquittung) mit einer PNI-Signatur, dass die PNI zu
  seiner ACI gehört. Dann wird der Chat zum Chat der ACI (`thread_removed {thread, merged_into}`, `thread_updated`,
  `contacts_changed`): Nachrichten, Entwurf und Warteschlange ziehen um, ein schon vorhandener Chat der ACI nimmt sie
  auf; die Nummer bleibt am Kontakt. Eine spätere Suche nach der Nummer findet die ACI.
- Umgekehrt: Schreibt jemand an unsere PNI, trägt alles, was Sigmo ihm schickt, die PNI-Signatur, bis eine
  Zustellquittung für eine solche Nachricht kommt.

### Abgemeldetes Gerät

Signal schließt die Verbindung eines Geräts, das vom Hauptgerät entkoppelt wurde (oder dessen Nummer anderswo neu
registriert wurde, das Konto gelöscht oder das Gerät monatelang nicht verbunden war), mit Code 4401 und lehnt seine
Zugangsdaten danach ab (HTTP 401). Endet eine Verbindung mit Fehler oder lehnt der Storage Service die Anmeldung ab,
fragt der Kern den Dienst (`GET /v1/accounts/whoami`). Abgemeldet ist ein Zustand, in dem nichts mehr gesendet wird;
er braucht deshalb einen Beweis:

- Nur 401 zählt als Ablehnung. 403 (so antworten Vorstufen des Dienstes auch für gesperrte Adressen), 429, 5xx, jede
  andere Antwort und kein Ergebnis (kein Netz, Netzwechsel, Proxy, Portal, falsche Uhr: TLS scheitert) zählen weder
  dafür noch dagegen.
- Abgemeldet erst nach drei Ablehnungen, die je mindestens 5 min auseinander liegen (also über mindestens 10 min),
  ohne eine Annahme dazwischen; nach der ersten fragt der Kern selbst weiter, bis es entschieden ist. Ablehnungen
  dichter hintereinander zählen einmal, eine Annahme setzt zurück.
- Kann der Kern beim Start die gespeicherte Registrierung nicht laden, ist das kein Beweis: der Zustand bleibt, es kommt
  `error {scope:"account"}`, der nächste Start versucht es wieder.

Ist es bewiesen:

- `account_state {state:"unlinked"}` mit Nummer, ACI und `primary` des alten Kontos; der Zustand bleibt über
  Neustarts erhalten. Der Kern verbindet nicht mehr (`connect` und andere Befehle mit Netz: `not_registered`), die
  Plattform versucht es auch nicht (nur `registered` verbindet).
- Lesen bleibt: alle Abfragen antworten wie vorher (Chats, Nachrichten, Kontakte, Profil). Rein lokale Befehle
  wirken weiter, ohne etwas an Server oder Geräte zu schicken: `mark_read`, `delete` mit `scope:"me"`,
  `thread_delete`, `thread_archive`, `thread_mute`, `set_draft`, `view_once_open`. Während `link_secondary` oder
  `register_primary` läuft (`linking`/`registering`), behält `account` Nummer und ACI des alten Kontos.
- Die Daten bleiben: `link_secondary` oder `register_primary` richten das Gerät neu ein; ist es dasselbe Konto (ACI),
  bleiben die Chats, sonst werden sie gelöscht. Ein abgebrochener Kopplungsversuch kehrt zu `unlinked` zurück.
  `logout` entfernt die Daten.
- Was in der Warteschlange stand, geht nicht mehr hinaus, auch nicht nach dem Neukoppeln: eigene Nachrichten werden
  `failed`, jeder betroffene Chat bekommt eine Systemnachricht `send_failed:not_linked`; Quittungen, Reaktionen
  und Ähnliches verfallen. Geplante Nachrichten, die in diesem Zustand (auch `linking`/`registering`) fällig
  werden, ebenso (je eine `failed`-Nachricht mit `send_failed:not_linked`).

### Verbindung

1. Jede neue Verbindung meldet `connecting`, dann `online` bzw. bei `drain` `draining`, und genau einmal
   `queue_empty`, sobald die Server-Warteschlange abgeholt ist. Erst ab `queue_empty` gilt sie als online; dann sendet
   der Kern seine Warteschlange (und danach bei jedem neuen Eintrag sowie alle 60 s erneut, solange Einträge offen sind).
2. `connect` auf eine bestehende Verbindung wechselt nur den Modus. `drain` auf eine bereits geleerte Verbindung sendet
   Ausstehendes (höchstens 20 s), meldet sofort `queue_empty` und trennt mit `connection{state:"offline"}` (ohne
   `error`). Eine `drain`-Verbindung trennt ebenso nach ihrem `queue_empty`.
3. `disconnect` sendet Ausstehendes höchstens 2 s lang, schließt die Websockets und meldet dann genau einmal
   `connection{state:"offline"}` (ohne `error`). `connect` und `disconnect` wirken nacheinander in der Reihenfolge der
   Befehle, ihre Ereignisse kommen in derselben Reihenfolge; es gibt nie mehr als eine Verbindung. Eine Verbindung,
   die ein späteres `disconnect` schon beim Aufbau beendet, meldet nichts mehr außer ihrem `connecting`.
4. Bei Verbindungsabbruch kommt `connection{state:"offline", error}`. Der Kern verbindet nicht selbst neu; das
   entscheidet die Plattform (SyncScheduler).
5. Ohne Konto schlägt `connect` mit `not_registered` fehl.
6. Der Kern quittiert eine Nachricht dem Server erst, wenn er sie verarbeitet hat. Trennen (`disconnect`, Ende einer
   `drain`-Verbindung, `logout`, `shutdown`) wartet das laufende Element ab; nicht verarbeitete Nachrichten liefert der
   Server bei der nächsten Verbindung erneut. `offline` kann deshalb nach dem Trennen kurz verzögert kommen.

### Captcha beim Senden

Verlangt der Server beim Senden eine Prüfung (HTTP 428, ProofRequired) und bietet `captcha` an (ältere Server:
`recaptcha`), bleibt die Nachricht `pending`, die Warteschlange hält an und es kommt einmal
`captcha_required {scope:"send", token, options}`. Das betrifft vor allem neue Konten, die Fremden schreiben.
Die Oberfläche zeigt `https://signalcaptchas.org/challenge/generate.html` (nicht die Registrierungsseite), nimmt den
`signalcaptcha://`-Link entgegen und schickt `submit_captcha {token, captcha}`. Danach geht die Warteschlange weiter.
Ohne `captcha` in `options` (nur Push-Prüfung, die Sigmo nicht kann) wird die Nachricht `failed` und es kommt
`error {scope:"send"}`. Nach einem Neustart fragt der Server beim nächsten Versuch erneut.

### Sync

Was die eigenen Geräte und der Storage Service übergeben haben, je Bereich (`what`) mit Zustand (`state`
`none`/`requested`/`running`/`done`/`failed`), gespeichert und als Ereignis `sync` gemeldet:

| what | Bedeutung |
|---|---|
| `contacts` | Kontakt-Sync des Hauptgeräts (Namen aus dessen Adressbuch, Nummern). `done` mit `count`; `failed` mit `error` (`download_failed`) |
| `groups` | Storage Service: Gruppen, Kontaktdatensätze (Namen, Nummern, Profilschlüssel) und Chat-Zustand (siehe Geteilter Zustand). `running` während des ersten Lesens und nach `request_sync`, `done` mit `count` (Gruppen); spätere Abgleiche im Hintergrund melden nur einen Fehler, solange noch nie gelesen wurde |
| `blocked` | Blocklisten-Sync des Hauptgeräts |
| `config` | Einstellungs-Sync des Hauptgeräts (siehe Optionen) |
| `queue` | Abholen der Server-Warteschlange der aktuellen Verbindung: `running` mit `count` (bisher verarbeitet, höchstens einmal je Sekunde), `done` mit `count` bei `queue_empty` |

- Nach dem Koppeln fordert der Kern `contacts`, `blocked` und `config` über die Warteschlange an (gesendet nach dem
  ersten `queue_empty`) und liest den Storage Service. Unbeantwortete Anforderungen wiederholt er bei einem späteren
  `queue_empty` nach einer Stunde, fehlgeschlagene sofort; ein fehlgeschlagener Storage-Service-Lauf wird nach
  10 min wiederholt. Ein Hauptgerät fordert nichts an.
- Der Gesprächsverlauf des Hauptgeräts wird nie übertragen (keine Unterstützung für die Verlaufsübertragung beim
  Koppeln); die Abfrage `sync_state` meldet das als `history:"unsupported"`. Sichtbar sind nur Nachrichten ab dem
  Koppeln.
- Kontakte entstehen aus dem Kontakt-Sync, dem Storage Service, Profilabrufen (Absender, Gruppenmitglieder) und
  `contact_lookup`. Profile werden in einer gedrosselten Warteschlange geholt; Änderungen melden `contacts_changed`.

### Geteilter Zustand

Was ein Gerät des Kontos an Chats ändert, übernehmen die anderen; gleich ob die Änderung hier (Befehl) oder auf
einem anderen Gerät entstand, sie kommt mit denselben Ereignissen in der Oberfläche an.

| Zustand | Weg | Ereignisse |
|---|---|---|
| stumm, archiviert (Notiz an mich: nur archiviert), blockiert | Storage Service (Kontakt-, Gruppen-, Kontodatensatz); blockiert zusätzlich Blocklisten-Sync | `thread_updated`, `unread_total` (stumm), `contacts_changed` (blockierte Person) |
| für mich gelöschte Nachrichten, gelöschte Chats | Sync-Nachricht `DeleteForMe` | `message_removed`, `thread_updated`, `thread_removed`, `unread_total` |
| Antwort auf eine Nachrichtenanfrage (blockieren, löschen) | Sync-Nachricht `MessageRequestResponse` (nur empfangen) | wie oben |

- Storage Service: Der Kern spiegelt die Datensätze, die er liest, und gleicht beim Koppeln,
  nach `FetchLatest` eines anderen Geräts, bei `request_sync groups`, nach eigenen Änderungen (1,5 s gesammelt) und
  sonst höchstens alle 6 h bei `queue_empty` ab. Gelesen wird nur, was sich seit der gespiegelten Version geändert
  hat. Eigene Änderungen schreibt er in die vorhandenen Datensätze der Chats; Felder und Datensätze, die Sigmo nicht
  kennt, bleiben unverändert. Hat ein anderes Gerät inzwischen geschrieben, liest er dessen Änderungen und schreibt
  erneut; danach bekommen die anderen Geräte `FetchLatest`. Eine eigene, noch nicht geschriebene Änderung wird von
  Änderungen anderer Geräte nicht überschrieben (je Chat und Feld). Auf einem gekoppelten Gerät bleibt die Änderung
  eines Chats ohne Datensatz (legt nur das Hauptgerät an) lokal und wird geschrieben, sobald es einen gibt.
- Als Hauptgerät pflegt Sigmo den Storage Service selbst: Hat das Konto keinen (oder lässt er sich mit den Schlüsseln
  des Kontos nicht entschlüsseln, etwa nach einer Neuregistrierung), legt Sigmo ihn neu an. Fehlende Datensätze
  entstehen für Kontakte (ACI, Nummer, PNI, Profilschlüssel, Benutzername, Chat-Zustand; nur wer mehr als die ACI
  hat), Gruppen, deren Mitglied das Konto ist (Master-Key, Chat-Zustand), und das Konto (Profilschlüssel, Name,
  Optionen, Notiz an mich). In vorhandenen Kontaktdatensätzen ergänzt Sigmo fehlende Nummern und PNIs und setzt den
  aktuellen Profilschlüssel, im Kontodatensatz Profilschlüssel, Name und Optionen. Anlass: `queue_empty`, neue
  Gruppen, abgeholte Profile, verknüpfte PNIs (1,5 s gesammelt, nur wenn sich lokal etwas geändert hat). So bekommen
  gekoppelte Geräte Gruppen, Profilschlüssel und Chat-Zustand. Die Phase `groups` von `sync` gibt es nur auf
  gekoppelten Geräten.
- Ein neues Koppeln oder Registrieren beginnt Sync-Phasen und Spiegel von vorn (auch wenn die Chats desselben
  Kontos bleiben).
- Ein Chat, der erst später entsteht (erste Nachricht), beginnt mit dem Zustand seines Datensatzes.
- Ein neu gekoppeltes Gerät meldet `notify` erst, wenn der Storage Service einmal gelesen ist (oder das Lesen
  fehlschlug); vorher eingehende Nachrichten werden gespeichert und gezählt, aber nicht gemeldet. So melden sich
  stumme Chats auch direkt nach dem Koppeln nicht.
- Eine Nachricht eines anderen holt einen Chat aus dem Archiv, außer er ist stumm und das Konto hält stumme Chats
  archiviert (Einstellung des Hauptgeräts im Storage Service).
- Gelöschte Chats bleiben verborgen, auch beim Gruppenabgleich (Start, Storage Service); erst eine neue Nachricht
  zeigt sie wieder. An die anderen Geräte gehen die neuesten Nachrichten des Chats; ein anderes Gerät löscht bis zur
  neuesten davon, die es kennt. Kommt eine solche Löschung hier an und kennt Sigmo keine der Nachrichten, bleibt der
  Chat, außer er hat nur lokale Einträge (Systemnachrichten).

### Optionen

Gespeichert in `sigmo.db` (bleiben nach `logout`), Vorgaben `read_receipts:true`, `typing_indicators:true`,
`link_previews:false`, `auto_download_max_bytes:2097152` (Bilder, Sticker und Sprachnachrichten bis zu dieser Größe
werden beim Empfang geladen; 0 = nie; bei `network {metered:true}` nur Sprachnachrichten), `calls_relay:false`,
`calls_when_muted:false`. Anrufe (wie Signal):
- `calls_relay` ("Anrufe über Signal-Server"): 1:1-Anrufe laufen nur über die TURN-Server von Signal (RingRTCs
  `hide_ip`, WebRTC sammelt nur Relay-Kandidaten), die Gegenseite sieht die IP-Adresse dieses Geräts nicht. Nur auf
  diesem Gerät, wie bei Signal Android und Desktop. Gruppenanrufe laufen ohnehin über den SFU. Im Demo-Modus
  wirkungslos (dort gibt es keine Relays).
- `calls_when_muted`: Anrufe klingeln auch in stummgeschalteten Chats (`notifyForCallsIfMuted` des Kontoeintrags im
  Storage Service, siehe "Anrufe"). Änderungen hier werden in den Kontoeintrag geschrieben, Änderungen anderer
  Geräte von dort übernommen (Ereignis `options`); bis zum Schreiben gilt der Wert von hier.

Wie bei Signal gegenseitig:
- `read_receipts:false`: `mark_read` schickt keine Lesebestätigungen an Absender (der Gelesen-Sync an eigene Geräte
  geht weiter); eingehende Lese-/Angesehen-Bestätigungen werden ignoriert (Status bleibt höchstens `delivered`).
  Zustellbestätigungen gehen immer.
- `typing_indicators:false`: `typing` sendet nichts (`data {sent:false}`), eingehende Tippanzeigen werden verworfen.
- `link_previews:false`: beim Senden wird keine Linkvorschau abgerufen (sonst ruft der Kern die erste https-URL der
  Nachricht ab, was dem Zielserver die IP-Adresse zeigt).
- Ein gekoppeltes Gerät übernimmt die Werte aus dem Konfigurations-Sync des Hauptgeräts.

### Systemnachrichten

Nachrichten mit `kind:"system"` haben einen maschinenlesbaren `body` der Form `code` oder `code:argument`; die
Oberfläche übersetzt ihn. `author` ist, wer die Änderung ausgelöst hat (`outgoing:true`, wenn wir selbst auf einem
anderen Gerät). Der Kern erzeugt derzeit:

| body | Bedeutung |
|---|---|
| `group_update` | Gruppe geändert (Titel, Mitglieder, Rechte, Bild ...) |
| `expire_timer:<sekunden>` | Zeit für verschwindende Nachrichten gesetzt, `0` = aus |
| `identity_changed` | Sicherheitsschlüssel des Kontakts hat sich geändert (`author` = Kontakt; Sicherheitsnummer neu prüfen) |
| `member_joined` | wir sind über den Einladungslink beigetreten (`outgoing:true`) |
| `join_requested` | wir haben über den Einladungslink um Aufnahme gebeten (`outgoing:true`) |
| `join_request_approved` | ein Admin (`author`) hat unsere Anfrage angenommen |
| `join_request_declined` | ein Admin (`author`) hat unsere Anfrage abgelehnt; mit `outgoing:true` haben wir sie auf einem anderen Gerät zurückgezogen |
| `poll_ended:<frage>` | `author` hat seine Umfrage beendet |
| `message_pinned`, `message_unpinned` | `author` hat eine Nachricht angeheftet bzw. gelöst (Sigmo zeigt angeheftete Nachrichten nicht) |
| `group_call` | `author` hat einen Gruppenanruf gestartet (nur in älteren Datenbanken; neue Gruppenanrufe sind Nachrichten der Art `call`, siehe Gruppenanrufe) |
| `payment`, `gift_badge` | Zahlung bzw. verschenktes Abzeichen; Sigmo kann sie nicht zeigen |
| `unsupported` | eine Nachricht, die eine neuere Protokollversion verlangt (`requiredProtocolVersion` > 8) |
| `send_failed:<grund>` | eigene Nachricht(en) davor gehen nicht mehr hinaus und sind `failed` (`author` = wir, `outgoing:true`): `not_linked` (Gerät nicht gekoppelt, siehe Abgemeldetes Gerät), `too_late` (geplante Nachricht zu spät, siehe Geplante Nachrichten) |

Systemnachrichten zählen nicht als ungelesen, lösen kein `notify` aus und werden nicht zu `thread.last_snippet`.
Eigene Änderungen (Gruppenänderungen, Timer, auch von einem anderen eigenen Gerät) haben `author` = eigene ACI und
`outgoing:true`. Eine Gruppenänderung, die nur den Timer betrifft, erscheint als `expire_timer:<s>`, sonst als
`group_update`. Der Eintrag von `thread_set_expiry` im Einzelchat hat einen Sendestatus (`pending` -> `sent`/`failed`).

### Einladungslinks

Ein Einladungslink (`https://signal.group/#…`; die Seite signal.group leitet im Browser auf `sgnl://signal.group/#…`
weiter) trägt Master-Key und Link-Passwort der Gruppe. `group_link_info` zeigt die Gruppe, `group_join` tritt bei
oder fragt an. Eine Anfrage wartet als Platzhalter-Chat (`requested:true`, `left:true`, Titel, Bild und
Mitgliederzahl aus dem Link, kein Schreiben). Die Antwort des Admins kommt als Gruppennachricht: Zustimmung macht
den Gruppenzustand lesbar (Chat wird normale Gruppe, `requested:false`, Systemnachricht `join_request_approved`),
Ablehnung entfernt die Anfrage (`requested:false`, bleibt `left:true`, Systemnachricht `join_request_declined`).
Admins sehen Anfragen in der Abfrage `group` (`requesting`), sobald der Kern den Gruppenzustand neu geladen hat
(mit der nächsten Gruppennachricht; Anfragende senden selbst nichts an die Gruppe), und beantworten sie mit
`group_answer_request`. Links verwalten (an/aus, neu erzeugen, Freigabe ein/aus) kann Sigmo noch nicht.

### Verschwindende Nachrichten

`thread.expire_timer` ist die aktuelle Zeit des Chats in Sekunden (0 = aus); neue eigene Nachrichten erhalten sie
als `expires_in`. Einzelchats: jede gesendete Nachricht trägt Timer und Timer-Version (wie aktuelle Signal-Clients);
eine eingehende Nachricht mit neuerer oder gleicher Version übernimmt ihren Timer, ältere werden ignoriert. Ändert
eine gewöhnliche Nachricht den Timer, steht davor eine Systemnachricht `expire_timer:<s>` des Absenders. Gruppen:
der Timer ist Teil des Gruppenzustands (Gruppenänderung am Server); Timer in Gruppennachrichten zählen nicht. Ein
Kontakt-Sync vom Hauptgerät übernimmt Timer neuerer Version ohne Systemnachricht.

### Anrufe

1:1-Sprach- und Videoanrufe über RingRTC (Plan und Architektur in `docs/architektur.md`). Es gibt höchstens einen
Anruf zur Zeit. `call_id` ist RingRTCs 64-Bit-Kennung als Dezimal-Zeichenkette.

Ereignis `call_state` (nach jeder Änderung, vollständig):
`{call_id, thread, direction:"incoming|outgoing", video, state, reason, mic, local_video, remote_video, remote_audio,
connected_at, relayed}`
- `state`: `incoming` (es klingelt hier), `outgoing` (Verbindungsaufbau), `ringing` (es klingelt bei der Gegenseite),
  `connecting` (angenommen, Medien starten), `connected`, `reconnecting` (Netzwechsel o. ä.), `ended`.
- `reason` nur bei `ended`: `hangup_local`, `hangup_remote`, `declined_local`, `declined_remote`, `busy`
  (Gegenseite telefoniert), `accepted_elsewhere`, `declined_elsewhere`, `busy_elsewhere` (eigenes anderes Gerät),
  `missed` (niemand nahm an), `need_permission` (Gegenseite hat uns nicht angenommen bzw. Nachrichtenanfrage),
  `failed` (Verbindung kam nicht zustande oder brach ab), `too_old` (Anruf war beim Empfang schon vorbei).
- `video`: der Anruf wurde als Videoanruf begonnen. `mic`/`local_video`: eigener Zustand nach `call_set`.
  `remote_video`/`remote_audio`: die Gegenseite sendet Bild bzw. ist nicht stumm. `connected_at`: Zeit (ms) des
  Zustands `connected`, sonst 0. `relayed`: die Medien laufen über einen TURN-Server.

Regeln:
- Anrufnachrichten blockierter Kontakte verwirft der Kern wie Signal ganz (kein Klingeln, auch kein Gruppenklingeln,
  kein Eintrag, keine Antwort). Ein Anruf in einem Chat mit offener Nachrichtenanfrage klingelt nicht; er erscheint
  als verpasst (`need_permission` an die Gegenseite, wie Android). Ein weiterer Anruf während eines laufenden (auch
  während ein Gruppenanruf hier klingelt) bekommt `busy` und erscheint als verpasst. Endet der Kern während eines
  Anrufs, legt er auf; ein Anruf, der hier nur klingelt, klingelt auf den anderen Geräten weiter.
- In einem stummgeschalteten Chat klingelt ein Anruf nur, wenn Anrufe die Stummschaltung durchbrechen dürfen (wie
  Signal: `notifyForCallsIfMuted` des Chat-Eintrags im Storage Service, sonst der des Kontoeintrags, also die Option
  `calls_when_muted`, sonst nein).
  Sonst wird er nicht angekündigt, erscheint als verpasst, und die Gegenseite erfährt nichts.
- Ist Sigmo ein Zweitgerät, klingelt es zusammen mit den anderen Geräten. Wird anderswo angenommen oder abgelehnt,
  endet es hier mit `accepted_elsewhere` bzw. `declined_elsewhere`, sobald die erste von zwei Nachrichten ankommt:
  das Auflegen, das der Anrufer allen Geräten schickt (wie bei Signal), oder das Ergebnis (`SyncMessage.CallEvent`),
  das das annehmende eigene Gerät synchronisiert (damit das Klingeln auch endet, wenn die Nachricht des Anrufers
  spät oder gar nicht kommt). Legt der Anrufer auf, endet es mit `missed`; ohne jede Nachricht nach 60 s (RingRTC).
- Jeder Anruf hinterlässt genau eine Nachricht der Art `call` im Chat (`message.call`), die auch die Anrufliste
  bildet (Abfrage `calls`). Sie kommt mit `message_new`, Änderungen (z. B. Ergebnis, Dauer) mit `message_updated`.
  Ergebnisse anderer eigener Geräte (`SyncMessage.CallEvent`) und Löschungen (`CallLogEvent`) werden übernommen,
  eigene gehen an die anderen Geräte.
- Ton: Echounterdrückung, Rauschunterdrückung und Pegel macht WebRTC. Die Tonströme tragen `media.role` =
  `phone` (PulseAudio-Name, PipeWire führt die Rolle als `Communication`); Hörmuschel/Lautsprecher, Annäherungssensor und Klingeln über dem Sperrbildschirm regelt die
  Plattform. Videobilder laufen nicht über diese Schnittstelle, sondern direkt zwischen der C++-Seite und
  `libsigmo_calls.so` (`core/sigmo-calls/include/sigmo_calls.h`).
- Mit der Option `calls_relay` gehen die Medien eines 1:1-Anrufs nur über TURN (`relayed` ist dann auf diesem
  Gerät `true`); ohne erreichbaren TURN-Server kommt der Anruf nicht zustande.
- Ohne Anrufunterstützung im Bau oder ohne ladbare Bibliothek liefern alle `call_*`-Befehle `calls_unavailable`; die
  Abfrage `calls_available` sagt es vorab.
- Tests ohne Audiogeräte: Umgebung `SIGMO_CALLS_AUDIO=tone` ersetzt Mikrofon und Lautsprecher durch einen Ton bzw.
  verwirft den empfangenen Ton; im Demo-Modus ist das die Vorgabe, `SIGMO_CALLS_AUDIO=devices` nimmt dort die
  Audiogeräte.
- Demo-Modus: Die Demo-Gegenstelle ist eine zweite RingRTC-Instanz im selben Prozess, ihr Mikrofon ist ein Sinuston,
  ihre Kamera in Videoanrufen ein bewegtes Testbild (`remote_video`).
  Ausgehende Anrufe an Demo-Personen klingeln 2 s und werden angenommen; `demo {action:"call"}` lässt eine
  Demo-Person anrufen, `demo {action:"call_end"}` legt dort auf.

### Gruppenanrufe

Gruppenanrufe laufen über Signals SFU (Server, der die Medien aller Teilnehmer verteilt, Ende-zu-Ende verschlüsselt),
wie bei Signal Desktop und Android; ein Gruppenanruf zählt wie ein 1:1-Anruf: höchstens einer zur Zeit. Befehle und
Ereignis sind dieselben wie bei 1:1 (`call_start`, `call_accept`, `call_decline`, `call_hangup`, `call_set`,
`call_state`, Abfrage `call_active`), `thread` ist dann eine Gruppe. Ein Gruppenanruf heißt wie bei Signal nach
seiner Ära (`era`, vom SFU vergeben, neu bei jedem Anruf der Gruppe): `call_id` ist die daraus abgeleitete
64-Bit-Kennung (dezimal), dieselbe wie in Anrufliste, Sync und auf den anderen Geräten. Bis der SFU die Ära
nennt (kurz nach dem Beitreten), ist `call_id` beim Starten eines neuen Anrufs `"0"`; ein `call_state` mit der
endgültigen `call_id` folgt.

Läuft gerade ein Anruf in der Gruppe? Feld `thread.group_call` (siehe Objekte): `null` oder
`{call_id, count, acis, creator, full, joined}`
- `count`: Geräte im Anruf (alle Teilnehmer, auch dieses Gerät, wenn es drin ist), `acis`: die Personen darin
  (jede einmal, in der Reihenfolge des SFU), `creator`: wer den Anruf begonnen hat (ACI, leer wenn unbekannt),
  `full`: der Anruf hat die Höchstzahl an Geräten erreicht (Beitreten scheitert mit `full`), `joined`: dieses
  Gerät ist drin.
- Quelle ist der letzte Peek (Abfrage beim SFU). Der Kern peekt bei `group_call_peek`, wenn ein Mitglied einen
  Anruf meldet (`GroupCallUpdate` in einer Nachricht, kommt beim Beitreten und Verlassen; eine Sekunde später, wie
  Desktop), wenn es klingelt, und laufend, solange dieses Gerät im Anruf ist. Je Gruppe läuft ein Peek zur Zeit;
  wird währenddessen erneut gepeekt, folgt einer, und `group_call_peek` antwortet bis dahin mit dem bisherigen
  Wert. Die Oberfläche schickt `group_call_peek` beim Öffnen eines Gruppenchats (wie Desktop). Der Wert ist nicht
  dauerhaft: nach dem Start des Kerns ist er `null` bis zum nächsten Peek. Ändert er sich, kommt `thread_updated`.
- Abweichung von Desktop: eine Meldung, die älter als eine Stunde ist (etwa nach langer Zeit ohne Netz), löst
  keinen Peek aus. Ein Peek startet die Anruf-Engine (WebRTC), die Desktop immer geladen hat; auf dem Telefon soll
  sie nicht für längst vergangene Anrufe anlaufen. Das Öffnen des Chats peekt trotzdem.

Zusätzliche Felder von `call_state` bei Gruppen (bei 1:1 fehlen sie):
`{group:true, ringer, local_demux_id, speaking, count, full, participants:[{demux_id, aci, audio, video, speaking, presenting, speaker_at, added_at}]}`
- `state`: `incoming` (es klingelt hier, `ringer` = wer klingeln lässt), `connecting` (Beitritt läuft),
  `connected` (beigetreten), `reconnecting`, `ended`. `outgoing` und `ringing` gibt es bei Gruppen nicht.
- `direction`: `incoming`, wenn es hier geklingelt hat, sonst `outgoing`. `video`: mit eigener Kamera
  beigetreten. `remote_video`, `remote_audio` und `relayed` sind bei Gruppen immer `false` (siehe
  `participants`); `connected_at`: Zeit des Beitritts.
- `reason` bei `ended`: `hangup_local` (verlassen), `declined_local` (Klingeln hier abgelehnt), `accepted_elsewhere`
  (ein anderes eigenes Gerät ist beigetreten), `declined_elsewhere`, `busy_elsewhere`, `missed` (der Anrufer hat
  das Klingeln beendet oder es lief ab), `full`, `removed` (vom SFU entfernt), `failed` (Verbindung zum SFU kam
  nicht zustande oder brach ab).
- `participants`: die anderen Geräte im Anruf (ohne dieses), sortiert nach Beitritt; dieselbe Person kann mit
  mehreren Geräten drin sein. `demux_id`: Kennung des Geräts im Anruf, unter der auch sein Bild kommt (siehe
  unten). `audio`: Mikrofon an (unbekannt = an), `video`: Kamera an (unbekannt = aus), `speaking`: spricht gerade
  (Pegel über einer Schwelle, hält 0,5 s nach), `presenting`: teilt den Bildschirm, `speaker_at`: Zeit (ms), zu der
  das Gerät zuletzt Hauptsprecher wurde (0 = nie; der größte Wert ist der aktuelle Hauptsprecher), `added_at`: Zeit
  des Beitritts (ms). `local_demux_id`: Kennung dieses Geräts (0 bis zum Beitritt), `speaking`: man selbst spricht.
- `count`/`full` wie in `thread.group_call`.
- Ein `call_state` kommt bei jeder Änderung (auch wenn nur `speaking` wechselt), vollständig.

Bilder der Teilnehmer: wie bei 1:1 direkt zwischen der C++-Seite und `libsigmo_calls.so` (Senke mit `demux_id`,
`core/sigmo-calls/include/sigmo_calls.h`). Der SFU schickt Bilder nur in angefragter Größe: `call_video_request`
mit den Kachelgrößen nach jeder Änderung der Anordnung (Desktop schickt sie bei jeder Größenänderung); bis zur
ersten Anfrage verlangt der Kern für jeden Teilnehmer 640 x 480 (bei mehr als vier Teilnehmern 320 x 240).

Beitreten und Klingeln:
- `call_start {thread:"g:…", video, ring}` tritt dem laufenden Anruf der Gruppe bei oder beginnt einen. `ring`
  (Vorgabe: `true`, wenn noch niemand im Anruf ist und die Gruppe höchstens 16 Mitglieder hat, wie Android) lässt
  bei den anderen Mitgliedern klingeln; das geht nur, wenn dieses Gerät den Anruf beginnt (RingRTC lässt sonst nichts
  klingeln).
- Mikrofon und Kamera (`call_set`) gelten auch schon vor dem Beitritt.
- Klingelt es hier, kommt `call_state` mit `state:"incoming"`; `call_accept` tritt bei, `call_decline` lehnt ab
  (die anderen eigenen Geräte erfahren es, der Anrufer nicht).
- Regeln vor dem Klingeln (wie Desktop): es klingelt nicht in blockierten Gruppen, in Gruppen, die wir verlassen
  haben oder in die wir nur eingeladen sind, wenn der Anrufer nicht (mehr) Mitglied ist, in Gruppen, in denen nur
  Admins senden dürfen, wenn er kein Admin ist (diese drei ohne Eintrag in der Anrufliste), während eines anderen
  Anrufs (dem Anrufer wird `busy` gemeldet) und in stummgeschalteten Gruppen (still, als `started` in der
  Anrufliste). Ein Klingeln, das schon beendet wurde (vom Anrufer, abgelaufen oder von einem anderen eigenen Gerät
  beantwortet), klingelt nicht mehr, auch nach einem Neustart (der Kern merkt sich das 30 Minuten, wie Desktop).

Anrufliste und Chat: Jeder Gruppenanruf, von dem der Kern erfährt (Nachricht mit `GroupCallUpdate`, Peek, Klingeln,
eigener Beitritt, Sync), hinterlässt genau eine Nachricht der Art `call` mit `call.group:true` (wie Desktop). Eine
`GroupCallUpdate` legt keinen neuen Eintrag an, wenn sie von einem eigenen Gerät stammt oder in einer Gruppe, in der
nur Admins senden dürfen, von jemandem, der kein Admin ist (Desktop). Sie
ersetzt die frühere Systemnachricht `group_call`. `author` ist, wer den Anruf als erstes gemeldet hat, `call.creator`
wer ihn begonnen hat (sobald bekannt). Ist `thread.group_call.call_id` gleich `message.call.call_id`, läuft dieser
Anruf noch: die Zeile bekommt "Beitreten". `call.outcome` bei Gruppen:
- `started`: der Anruf lief, dieses Konto war nicht drin und es hat nicht geklingelt (Desktop `GenericGroupCall`),
- `accepted`: wir waren drin (beigetreten, angenommen oder klingeln lassen; auch an einem anderen Gerät). Das bleibt
  nach dem Verlassen so (wie Android). Desktop macht aus einem Anruf, dem es ohne Klingeln beigetreten ist oder den
  es selbst begonnen hat, beim Verlassen wieder einen bloß stattgefundenen; seine anderen Geräte behalten aber
  „beigetreten“, und die Liste soll zeigen, dass man drin war.
- `declined`: das Klingeln wurde abgelehnt (hier oder anderswo), `missed`: es klingelte und niemand nahm an.
`direction` ist `outgoing`, wenn wir den Anruf begonnen haben, sonst `incoming`; `duration_ms`: wie lange dieses
Gerät drin war; `video` ist bei Gruppen immer `false`. Ergebnisse gehen wie bei 1:1 als `CallEvent` (Art
`GROUP_CALL`, Gesprächs-ID = Gruppen-ID) an die eigenen Geräte und kommen von dort (Übergänge nach Desktop
`transitionGroupCallStatus`).

Benachrichtigung: Beginnt jemand anderes einen Gruppenanruf, der hier nicht klingelt, kommt `notify` mit
`kind:"group_call"` (`message_id` = die Anrufnachricht, `body` leer); nicht in stummgeschalteten Gruppen (wie
Desktop).

Demo-Modus: Ohne echten SFU spielt die Demo-Gegenstelle den SFU des Kerns (Peek, Beitreten, Teilnehmer mit
wechselndem Sprecher, Mikrofon/Kamera, Klingeln); der Weg durch den Kern (Regeln, Anrufliste, Ereignisse) ist
derselbe wie echt, nur Ton fehlt. Teilnehmer mit eingeschalteter Kamera liefern das bewegte Testbild der Bibliothek
an die Senke (mit ihrer `demux_id`, je Teilnehmer andere Farben), in der mit `call_video_request` verlangten Größe
(höchstens 640 x 480, 4:3 eingepasst). `demo {action:"group_call"}`
lässt ein Mitglied einen Anruf beginnen (mit `ring` klingelt es hier) bzw. dem laufenden beitreten,
`demo {action:"group_call_end"}` beendet ihn. In der Gruppe „Familie“ läuft beim Start ein Anruf (Thomas und Sabine mit Kamera), den Thomas begonnen hat.

Tests ohne Kamera: Umgebung `SIGMO_CALLS_CAMERA=pattern` sendet statt der Bilder der C++-Seite das bewegte Testbild
der Bibliothek (für `sigmo-cli`; `sigmo-cli --video-log` meldet die empfangenen Bilder je `demux_id`).

## Abfragen (`query`)

Objekt mit `"q"`; Antwort ist JSON (auch `null` oder eine Zahl). Unbekannte IDs liefern `null` (`thread`, `message`,
`group`) bzw. `[]` (`messages`). Bei einem Fehler (unbekannte Abfrage, Datenbankfehler) kommt ein Objekt
`{"error": "..."}`.

| q | Felder | Antwort |
|---|---|---|
| `account` | | wie `account_state` |
| `threads` | `archived` (bool) | `[thread]`, sortiert nach letzter Aktivität (`last_ts` absteigend) |
| `thread` | `thread` | `thread` oder `null` |
| `messages` | `thread`, `before_id` (optional), `limit` (Vorgabe 50, höchstens 500) | `[message]`, neueste zuletzt; mit `before_id` die `limit` Nachrichten direkt davor |
| `message` | `id` | `message` oder `null` |
| `search` | `text`, `thread` (optional, ohne = alle Chats), `limit` (Vorgabe 50, höchstens 500) | `[message]`, neueste zuerst (siehe unten) |
| `unread_total` | | Zahl, wie Ereignis `unread_total` |
| `options` | | `{read_receipts, typing_indicators, link_previews, auto_download_max_bytes}` |
| `sync_state` | | `{contacts, groups, blocked, config, queue}` je `{state, count?, error?, at}` (`state:"none"` = nie gelaufen), dazu `history:"unsupported"` |
| `storage` | | `{db_bytes, attachments_bytes, avatars_bytes}` - Platzbedarf im Datenordner (beide Datenbanken samt WAL, Anhänge, Profilbilder) |
| `paths` | | `{data, attachments}` - Datenordner und Anhangsordner; Dateien unter `attachments` löscht der Kern mit ihrer Nachricht (die Oberfläche legt Sprachaufnahmen unter `attachments/voice/` ab) |
| `contacts` | `filter` (optional) | `[{aci, name, number, username, avatar, blocked, about, about_emoji}]`, nach `name` sortiert (`name` wie `thread.title`; Kontakte ohne Namen, Nummer und Benutzernamen fehlen; `about`/`about_emoji`: Info aus dem Profil, leer wenn unbekannt) |
| `profile` | | `{given_name, family_name, about, avatar, number, username}` |
| `group` | `group` | `{thread, title, description, avatar, members [{aci, name, role}], pending [{aci, name}], requesting [{aci, name}], invite_link, i_am_admin}` oder `null`; `requesting`: Beitrittsanfragen über den Einladungslink, die auf einen Admin warten |
| `identity` | `aci` | `{safety_number, verified}` |
| `calls` | `before_ts` (optional), `limit` (Vorgabe 50, höchstens 500) | Anrufliste: `[message]` der Art `call`, neueste zuerst |
| `calls_available` | | `true`, wenn der Bau Anrufe kann und die Bibliothek geladen ist (sonst liefern `call_*` `calls_unavailable`) |
| `call_active` | | der laufende Anruf (1:1 oder Gruppe) als `call_state`-Objekt oder `null` (nach einem Neuaufbau der Oberfläche) |
| `scheduled` | `thread` (optional, ohne = alle) | `[{id, thread, at, body, mentions, quote, attachments: [{path, name, mime, voice_note}]}]`, früheste zuerst; `body`/`mentions` in der Form von `send` (sichtbarer Text mit "@Name"), `quote` `{author, ts}` oder `null` |

`search`: findet `text` (vorn/hinten getrimmt) als Teilzeichenkette, ohne Rücksicht auf Groß-/Kleinschreibung
(Unicode, also auch `Ä`/`ä`). Durchsucht werden der aktuelle Text (nach Bearbeitungen) sowie Bildunterschriften und
Dateinamen der Anhänge; gelöschte Nachrichten und Systemnachrichten nie. Ab 3 Zeichen über einen Volltextindex
(FTS5, Trigramme), kürzere Suchtexte durchlaufen die Nachrichten (im Chat über den Index, ohne `thread` alle). Leerer
`text` liefert `[]`. Erwähnungen (im Text U+FFFC) treffen über den Namen der erwähnten Person: enthält der Name oder
Profilname eines Kontakts (auch des Nutzers) `text` (ein führendes `@` zählt nicht), sind die Nachrichten, die ihn
erwähnen, Treffer. Namen nur aus dem Telefonbuch dieses Geräts kennt der Kern nicht.

## Objekte

```json
thread = {
  "id": "c:…", "kind": "contact|group|self", "title": "…", "avatar": "/pfad|''",
  "last_ts": 0, "last_snippet": "…", "last_author": "…", "last_author_aci": "<aci>|''", "unread": 0,
  "muted_until": 0, "archived": false, "draft": "", "typing": [], "blocked": false,
  "left": false, "member_count": 0, "expire_timer": 0, "requested": false,
  "last_mentions": [{"start": 0, "length": 1, "aci": "<aci>"}], "last_kind": "|sticker|view_once|poll|story|story_reply|contact|call",
  "last_status": "|pending|sent|delivered|read|failed",
  "group_call": {"call_id": "…", "count": 0, "acis": ["<aci>"], "creator": "<aci>|''", "full": false, "joined": false} | null,
  "last_call": {wie message.call} | null
}
message = {
  "id": 1, "thread": "c:…", "author": "<aci>", "author_name": "…", "outgoing": true,
  "ts": 0, "ts_server": 0, "status": "pending|sent|delivered|read|failed|received",
  "body": "…", "edited": false, "deleted": false, "kind": "text|system|call|story",
  "mentions": [{"start": 0, "length": 1, "aci": "<aci>"}],
  "styles": [{"start": 0, "length": 4, "style": "bold|italic|strikethrough|monospace|spoiler"}],
  "quote": {"author": "<aci>", "author_name": "…", "ts": 0, "body": "…", "mentions": []} | null,
  "reactions": [{"emoji": "👍", "count": 2, "mine": true, "authors": ["…"]}],
  "attachments": [{"index": 0, "mime": "image/jpeg", "file": "/pfad|''", "thumb": "/pfad|''",
                   "width": 0, "height": 0, "size": 0, "name": "…", "caption": "…", "sticker": false,
                   "voice_note": false, "duration_ms": 0, "state": "remote|loading|ready|failed",
                   "emoji": "…", "pack_id": "<hex>", "sticker_id": 1}],
  "expires_in": 0,
  "view_once": {"viewed": false, "mime": "image/jpeg"} | null,
  "poll": {"question": "…", "multiple": false, "ended": false, "voters": 0,
           "options": [{"text": "…", "votes": 0, "voters": ["<aci>"], "mine": false}]} | null,
  "story": {"replies": true, "background": "#rrggbb", "foreground": "#rrggbb", "url": "…"} | null,
  "story_reply": {"author": "<aci>", "author_name": "…", "ts": 0, "reaction": "🔥"} | null,
  "contacts": [{"name": "…", "organization": "…", "numbers": ["+49…"], "emails": ["…"]}],
  "call": {"call_id": "…", "direction": "incoming|outgoing", "video": false,
           "outcome": "accepted|declined|missed|busy|unanswered|failed|started", "duration_ms": 0, "group": false,
           "creator": "<aci>|''"} | null
}
```

- `thread.last_ts`: Zeit der neuesten nicht gelöschten Nachricht, von der auch `last_snippet` stammt;
  Systemnachrichten (Sicherheitsnummer, Gruppenänderung) zählen nur, wenn der Chat sonst nichts hat; Anrufe zählen.
  0 ohne Nachrichten.
- `thread.last_snippet`: Text der neuesten nicht gelöschten Nachricht, die weder Systemnachricht noch Story ist
  (höchstens 200 Zeichen; gibt es nur Storys, die neueste Story). Ist sie ein Anruf, sind `last_snippet` und
  `last_author` leer, `last_kind` ist `call` und `last_call` das Anrufobjekt (ändert sich sein Ausgang, kommt
  `thread_updated`); sonst ist `last_call` null. Ohne Text der Name einer Kontaktkarte, bei
  Einmal-Ansicht der MIME-Typ, sonst der Dateiname des ersten Anhangs oder sein MIME-Typ. Erwähnungen stehen wie im
  Text als U+FFFC, `last_mentions` sind ihre Bereiche im Ausschnitt; `last_kind` sagt, was die Nachricht außer Text
  ist (leer für Text und Dateien). Die Oberfläche setzt Namen ein und beschreibt Sticker, Umfragen usw.
- `thread.last_status`: Zustellstatus dieser Nachricht, wenn sie eine eigene ist und kein Anruf (sonst leer); ändert er sich
  (gesendet, zugestellt, gelesen, fehlgeschlagen), kommt `thread_updated`.
- `thread.last_author`: Anzeigename des Autors dieser Nachricht, leer bei eigenen Nachrichten; `last_author_aci` ist
  die ACI (bei eigenen Nachrichten die eigene).
- `thread.title`: Chatname; für Kontakte Name aus dem Adressbuch des Hauptgeräts, sonst Profilname, Nummer,
  Benutzername oder notfalls die ACI. Für `n:self` leer. `typing` ist in Abfragen immer `[]` (nur im Ereignis gefüllt).
- `message.author_name`: Anzeigename wie oben, leer bei eigenen Nachrichten. `status` ist bei eingehenden immer
  `received`.
- `thread.expire_timer`: Sekunden für verschwindende Nachrichten, 0 = aus (siehe oben).
- `thread.requested`: wir haben über den Einladungslink um Aufnahme gebeten, ein Admin hat noch nicht geantwortet
  (siehe Einladungslinks).
- Anhänge: `caption` ist die Bildunterschrift, `sticker:true` markiert einen Sticker (immer der letzte Eintrag).
  `voice_note:true` markiert eine Sprachnachricht (Signal-Flag `VOICE_MESSAGE`). `duration_ms` (Spieldauer) gibt es
  nur für Audio, dessen Datei vorliegt und dessen Format der Kern lesen kann (AAC/ADTS, MP4/M4A, Ogg Opus/Vorbis);
  sonst fehlt das Feld.
  `file`/`thumb` sind leer, solange `state` nicht `ready` ist; `width`/`height` können 0 sein. Sticker tragen
  `emoji` und, wenn bekannt, `pack_id`/`sticker_id` (Paket installieren: `sticker_pack_install`).

### Erwähnungen und Textstile

Signal überträgt eine Erwähnung als U+FFFC im Text mit einem Bereich `{start, length, aci}` (UTF-16-Einheiten, wie
QString- und JS-Indizes); Textstile als `{start, length, style}`. `message.body` enthält den Text so (mit U+FFFC),
`mentions`/`styles` die Bereiche; ebenso `quote.body`/`quote.mentions`, `thread.last_snippet`/`last_mentions` und
`notify.body`/`mentions`. Die Namen setzt die Oberfläche ein ("@Name", Quelle `ContactDirectory`, für uns selbst
der Profilname) und verschiebt die Stilbereiche entsprechend (`MessageText::displayText`). Beim Senden und
Bearbeiten nimmt der Kern den sichtbaren Text: `mentions` sind die Bereiche der "@Name"-Texte in `body`; der Kern
ersetzt jeden durch U+FFFC. Ein Zitat übernimmt Text und Bereiche der zitierten Nachricht. Die Suche findet Namen
in Erwähnungen nicht (der Index enthält U+FFFC).

### Umfragen, Einmal-Ansicht, Storys, Kontaktkarten

- Umfrage: eine Nachricht mit `poll` (die Frage ist auch `body`). Stimmen kommen als eigene Nachrichten; je Person
  zählt die Stimme mit dem höchsten Zähler (`voteCount`), bei Einfachauswahl höchstens eine Antwort. Nach dem
  Ende (nur durch den Autor, Systemnachricht `poll_ended:<frage>`) zählen keine Stimmen mehr; die bis dahin
  gezählten bleiben das Ergebnis (`poll.ended:true` mit Stimmen).
- Einmal-Ansicht: `view_once {viewed, mime}`; die Datei wird wie sonst geladen, die Oberfläche zeigt sie nicht im
  Chat, sondern einmal auf Wunsch und meldet `view_once_open`; danach (oder nach dem Öffnen auf einem anderen
  eigenen Gerät) sind die Dateien gelöscht (`attachments:[]`, `viewed:true`). Eigene Einmal-Ansicht-Nachrichten
  (von einem anderen Gerät gesendet) haben keine Anhänge.
- Story: `kind:"story"` im Chat des Autors (Gruppenstory: in der Gruppe), Text oder ein Anhang, `story` mit Farben;
  verschwindet 24 h nach dem Posten (`expires_in:86400` ab `ts_server`), zählt nicht als ungelesen, kein `notify`,
  bewegt den Chat nicht. Ältere Storys werden nicht angelegt; eigene Storys an Kontakte („Meine Story“) zeigt
  kein Chat. Ist ein Einzelchat danach leer und ohne eigenen Zustand (Entwurf, stumm, archiviert, Timer, blockiert,
  gelöscht), verschwindet er mit `thread_removed` (auch beim Start für solche, die frühere Storys hinterließen). Antworten und Reaktionen auf Storys sind Nachrichten mit `story_reply`.
- Kontaktkarte: `contacts` (Name, Organisation, Nummern, E-Mail).

### Geplante Nachrichten

Wie bei Signal ("Nachricht planen") nur auf diesem Gerät: Signal überträgt geplante Nachrichten nicht an die anderen
Geräte des Kontos. `schedule` speichert die Felder von `send` mit der Zeit `at` in `sigmo.db` und kopiert die Anhänge
(0600) nach `attachments/scheduled/<id>/` (die Originale dürfen danach verschwinden, z. B. eine temporäre Aufnahme).
Bis zur Zeit ist sie keine Nachricht: kein `message_new`, nicht in `messages`, Chatliste und Suche, nur in der
Abfrage `scheduled`. Zur Zeit wird sie zu einer gewöhnlichen eigenen Nachricht (`message_new`, `pending`,
Zeitstempel = Sendezeit, Timer des Chats von dann) und geht über die Warteschlange: ohne Verbindung bleibt sie
`pending` und geht mit der nächsten Verbindung. Der Kern gibt fällige Nachrichten frei, solange er läuft, und bei
jedem `connect` (seine Zeitgeber stehen im Schlaf still); eine verpasste Zeit (Gerät aus) holt der Start nach. Damit
das Telefon zur Zeit aufwacht, plant die Plattform mit `scheduled.next` ein Wecken (SyncScheduler, siehe
Architektur). Kann eine fällige Nachricht nicht mehr gesendet werden (Gruppe weg, Datei fehlt), kommt
`error {scope:"send"}`. Gelöschte Chats, `logout` und `schedule_delete` entfernen sie samt Kopien.

Eine geplante Nachricht geht höchstens 15 min nach ihrer Zeit hinaus (`scheduled::LATE_LIMIT_MS`), egal warum sie
später dran ist (Gerät im Schlaf oder aus, kein Netz, Dienst nicht erreichbar): wer für 6 Uhr "ich fange jetzt an"
plant, darf es nicht um 14 Uhr senden. Ist sie bei der Freigabe schon später, wird sie gleich `failed`; sonst trägt
sie die Frist in die Warteschlange, die sie nach Ablauf aufgibt (auch ohne Verbindung, zur Frist). Beides mit einer
Systemnachricht `send_failed:too_late` im Chat. Wird sie fällig, während das Gerät nicht gekoppelt ist, gilt
`send_failed:not_linked` (siehe Abgemeldetes Gerät). `schedule_send_now` und gewöhnliches `send` haben keine Frist.

### Sticker

Installierte Pakete liegen im Protokollspeicher (presage): das Hauptgerät meldet jedes installierte Paket (auch als
Antwort auf die Konfigurationsanfrage nach dem Koppeln), presage lädt es vollständig. `sticker_packs` schreibt die
Bilder beim ersten Abruf nach `stickers/` im Datenordner. `send` mit `sticker` lädt das Bild als Anhang hoch und
schickt Paket-ID, -Schlüssel, Sticker-ID und Emoji mit.
