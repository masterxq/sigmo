# Sigmo: Architektur

Sigmo ist ein nativer Messenger für Signal auf Linux-Telefonen mit Plasma Mobile. Erstes Zielgerät ist das
Motorola Moto G60s mit Mobian (Debian testing, aarch64). Sigmo ist kein offizielles Produkt von Signal.

## Schichten

```
+------------------------------------------------------------------+
| QML / Kirigami (qml/)          Seiten, Delegates, Gesten          |
+------------------------------------------------------------------+
| C++ / Qt 6 / KF6 (src/)                                           |
|   app/        main, Application (Fenster), Services, CoreBoot,    |
|               UiSettings                                          |
|   models/     SigmoApi (QML-Singleton "Sigmo"), Listenmodelle     |
|   platform/   Settings, ContactDirectory, Telefonnummern, Netz,   |
|               Schlaf/Wecken, Benachrichtigungen, Tray/Badge       |
|   sync/       SyncScheduler: wann verbunden, wann abgerufen wird  |
|   bridge/     CoreBackend, RustCore (cxx), Datenbankschlüssel     |
|   log/        Kategorien, ein Log-Handler, Pseudonymisierung      |
|   demo/       Demo-Modus: Beispieldaten ohne Konto                |
+------------------------------- cxx ------------------------------+
| Rust (core/)                                                      |
|   sigmo-core  Kontozustand, Registrierung/Kopplung, Empfangs-     |
|               schleife, Senden mit Warteschlange, Gruppen,        |
|               Profile, Timeline-Datenbank, Anhänge                |
|   sigmo-ffi   cxx-Brücke (staticlib), keine Logik                 |
|   sigmo-cli   Kommandozeile zum Testen des Kerns ohne Oberfläche  |
|   sigmo-calls libsigmo_calls.so: RingRTC + WebRTC (Anrufe), per   |
|               dlopen vom Kern, Videofunktionen direkt aus C++     |
+------------------------------------------------------------------+
| presage, presage-store-sqlite (SQLCipher), libsignal-service-rs,  |
| libsignal (Protokoll, zkgroup, net)                               |
+------------------------------------------------------------------+
```

Der Rust-Kern kennt Qt nicht. Alles, was die Plattform betrifft (Netz, Schlaf, Benachrichtigung, Tray, Adressbuch),
liegt in C++ und steuert den Kern über wenige Befehle. Damit bleibt der Kern ohne Oberfläche testbar (`sigmo-cli`).

## Prozessmodell

- Ein Programm `sigmo`, eine Instanz je Sitzung (D-Bus-Name `org.sigmo.Sigmo`, KDBusService Unique; der Name
  entsteht aus Organisationsdomäne und Anwendungsname "Sigmo" und muss zu Desktop- und Service-Datei passen).
  Weitere Starts (Launcher, `sgnl://`- und `signalcaptcha://`-Links) kommen als Activate/Open über D-Bus und
  werden gepuffert, bis der Kernstart abgeschlossen ist.
- Start des Kerns (`src/app/CoreBoot`): Schlüssel holen, Kern starten. Schlüsselfehler (Passwortspeicher gesperrt,
  Abfrage abgebrochen) und andere Startfehler (Speicher voll, Ein-/Ausgabe) bieten "Erneut versuchen"; nur ein
  falscher Schlüssel oder eine zerstörte Datenbank (Fehlerklassen `wrong_key`, `db_corrupt`) bietet "Neu beginnen",
  das den alten Datenordner als Sicherung umbenennt (nie löscht). Ein Fehler im Hintergrundstart erscheint im Tray
  und als dauerhafte Benachrichtigung.
- Beenden über SIGTERM/SIGINT/SIGHUP stoppt den Kern sauber (`shutdown`, höchstens 2 s).
- Start bei der Anmeldung über XDG-Autostart mit `--background`: kein Fenster, Kern und Plattformdienste laufen.
- Einspaltig bleibt die Seite eines mit Zurück verlassenen Chats verborgen hinter der Liste und nimmt den nächsten
  Chat auf (kein Neuaufbau); für den ersten Chat entsteht sie nach dem Anzeigen der Liste im Hintergrund (asynchron,
  in Zeitscheiben zwischen den Frames); seltene Menüs und Dialoge einer Seite entstehen erst beim ersten Öffnen
  (`LazyPopup`), Mediaplayer von Sprachnachrichten erst beim Abspielen.
- Das Fenster entsteht erst beim Öffnen aus dem Launcher oder aus einer Benachrichtigung. Nach dem Schließen wird die
  QML-Engine nach einer Karenzzeit freigegeben (Speicher, GPU-Puffer); der Prozess bleibt im Hintergrund.
- Threads: Qt-Hauptthread (Oberfläche, D-Bus), ein Kern-Thread mit tokio current_thread + LocalSet (presage braucht
  `spawn_local`). Lesezugriffe der Modelle laufen über eine eigene Leseverbindung zur Timeline-Datenbank (WAL).
- Kern zu C++: Ereignisse werden in die Qt-Ereignisschleife gestellt (queued), nie direkt aus dem Kern-Thread in
  QObjects geschrieben.

## C++-Schicht

Jede Angabe hat genau eine Quelle; alles andere fragt dort nach.

| Datum | Quelle | Weg zur Oberfläche |
|---|---|---|
| Nachrichten, Threads, Gruppen, Konto, Kernoptionen | Kern (`CoreBackend::query`, Ereignisse) | `SigmoApi`, Modelle |
| Personen: Namen, Bilder, Telefonbuch, Standard-Vorwahl | `ContactDirectory` (Kontakte des Kerns + `AddressBook`, das in Stücken von 2 ms im Hauptthread liest; Vorwahl: Einstellung, sonst eigene Nummer, sonst Locale) | `SigmoApi`, Modelle, `Notifier` |
| Einstellungen | `Settings` (`sigmorc`); Optionen, die der Kern speichert (Lesebestätigungen, automatische Downloads), nur im Kern | `UiSettings` (`Sigmo.settings`) |
| Kernstart | `CoreBoot` | `Sigmo.coreState`/`coreError` (`starting`, `running`, `keyFailed`, `databaseFailed`, `startFailed`) |
| Verbindung und Abruf | `SyncScheduler` (Zustand, `syncing`, `lastSync`, `nextSync`, `retryAt`) | `Services` -> `Sigmo.syncState` usw. |
| Laufende Befehle | `CoreBackend` | `Sigmo.busyCommands`, `isBusy`, `commandFinished`/`commandFailed` |

- `CoreBackend` ist der einzige Weg zum Kern, gleich wer fragt (SigmoApi, Notifier, Tray, Scheduler). Jeder Befehl
  endet mit genau einem `result`: vom Kern, `timeout` nach der Zeitgrenze des Befehls oder `core_stopped` beim
  Stopp. Befehle und Abfragen werden mit Laufzeit geloggt, Abfragen ab 100 ms als Warnung (sie blockieren den
  Hauptthread).
- `Services` erzeugt die Plattformdienste (Netz, Schlaf, Wecken, Energie, Scheduler, Adressbuch, Kontakte,
  Benachrichtigungen, Tray) und verdrahtet sie mit Kern, Einstellungen, Fenster und QML-API. `main` baut nur
  Kern, `CoreBoot`, `Application` und `Services` zusammen.
- `SigmoApi` ist die QML-Fassade: Befehle liefern eine ID, Fehler ohne eigene Anzeige auf einer Seite kommen als
  `commandFailed` mit übersetztem Text (`errorText`); eine Seite, die das Ergebnis selbst zeigt, ruft `claim(id)`.
- Benachrichtigungen: eine je Chat; mit Vorschau "verborgen" eine gemeinsame ohne Namen und Text, deren Zähler den
  Chats folgt ("Gelesen" liest alle gezählten Chats).

## Logging

- Ein Strom: ein Qt-Message-Handler (`src/log`) für C++ und Rust. Der Kern gibt seine `tracing`-Zeilen über
  `LogSink` an C++ (Kategorie `rust`); Format `Zeit Stufe Kategorie: Text`.
- Kategorien `sigmo.*` (Vorgabe info), Einzelheiten je Nachricht in `sigmo.trace`. Stufen in den Einstellungen
  (Diagnose): `quiet`, `normal`, `debug`, `trace`; sie setzen die Qt-Regeln und den Rust-Filter zur Laufzeit.
  `QT_LOGGING_RULES` bzw. `SIGMO_LOG` haben Vorrang.
- Anonymisiert vor der Ausgabe, auch für Rust-Zeilen: ACI/UUID, Gruppen-IDs und Telefonnummern werden zu
  Pseudonymen (`<aci:…>`, `<grp:…>`, `<tel:…>`, gesalzener Hash, Salz je Installation in `sigmorc`), absolute Pfade
  zu `<path>`. Inhalte, Namen und Schlüssel werden gar nicht geloggt.
- `sigmo.perf` (nur Stufe debug): Zeit von einem Navigationsschritt bis zu seinem ersten Frame, mit Zwischenschritten
  und den Frames der folgenden 500 ms (Seitenanimation, längste Lücke), z. B. `open chat: first frame after 212 ms
  (created 180, shown 190), 15 frames in 500 ms after it, longest gap 48 ms`; dazu `window built in` und
  `window: first frame after` beim Aufbau des Fensters. Gemessen von `NavigationTiming` (QML-Typ) in `Main.qml`.
  Lücken über 50 ms im Nachlauf stehen mit ihrem Zeitpunkt dabei (`slow: 150 at +16`).
- Diagnose am Gerät per Umgebung (ohne sie ändert sich nichts, `src/models/PerfDiagnostics.h`): `SIGMO_QML_DEBUG=1`
  lässt den QML-Profiler andocken (`qmlprofiler -o trace.qtd sigmo`, braucht die qmltooling-Plugins von Qt);
  `SIGMO_PERF_OFF=a,b` schaltet Teile ab, um Ursachen einzugrenzen: `slide` (keine Seitenanimation), `fade`
  (Kirigamis Überblendung der Seiten aus, sie schieben nur), `avatars` (keine Bilder in Avataren), `prebuild` (keine
  im Hintergrund vorgebaute Chatseite).
- Ausgabe auf stderr (Journal der App-Unit); optional zusätzlich in `$XDG_STATE_HOME/sigmo/sigmo.log` (0600,
  zwei Dateien zu 512 KB), exportierbar aus den Einstellungen.

## Demo-Modus

`sigmo --demo` (Alias `--mock`), die Vorschau `sigmo-ui-preview` und die UI-Tests laufen ohne Signal-Konto über
`DemoSession` (`src/demo`): der Rust-Kern im Demo-Modus (`sigmo_core_start_demo`: Beispielkonto und -daten, nie
Netz, sonst derselbe Code wie im echten Betrieb), Einstellungen in einer eigenen Datei (Autostart-Eintrag
eingeschlossen), ein Beispiel-Telefonbuch hinter dem echten `AddressBook`; alles in einem temporären Ordner, die
Daten des Nutzers bleiben unberührt. Das Programm läuft dabei mit allen Diensten (`Services`, der Scheduler
verbindet), Vorschau und Tests nur mit den QML-Modellen (`setUpModels`, ohne Tray, Benachrichtigungen und D-Bus;
die Sitzung hält den Kern verbunden, sobald es ein Konto gibt). Abläufe, die sonst von außen kommen (Tippen,
eingehender Anruf, Captcha beim Senden), löst der Befehl `demo` aus. Es gibt keine zweite Kern-Implementierung in
C++; Tests der C++-Schicht nutzen kleine Attrappen von `CoreBackend`.

Im Kern trennt `net.rs` die Netzseite ab: `Net::Signal` (presage-Manager) oder `Net::Demo` (`core/sigmo-core/src/demo/`,
eine lokale Attrappe des Dienstes mit Empfangswarteschlange, CDN, Geräten, Challenge und einem Gruppenserver, der
Änderungen über zkgroup wirklich entschlüsselt). Jede Netzoperation (Senden, Anhänge, Empfang, Profile, Kontaktsuche,
Storage Service, Gruppen) läuft über diese Schicht; alles darüber ist derselbe Code für Konto und Demo. Die
Beispieldaten kommen wie bei einem gekoppelten Gerät über Kontakt-Sync, Storage Service und den normalen Empfangsweg in
die Datenbank. Ein Demo-Ordner muss leer sein oder die Marke `.sigmo-demo` tragen; im Demo-Modus entsteht nie ein
presage-Manager und keine Verbindung. Ohne Oberfläche: `sigmo-cli <leerer Ordner> --demo '{"simulate":true}'`.

## Daten

- Datenordner fest `~/.local/share/sigmo` (änderbar mit `--data-dir`), Einstellungen in `~/.config/sigmorc`,
  Fensterzustand der QML-Seiten in `~/.config/sigmo.org/sigmo.conf`.
- Protokollzustand (Identität, Sitzungen, Pre-Keys, Gruppen, Kontakte, Profilschlüssel) im presage-Store
  (SQLCipher, `presage.db`).
- Timeline (Threads, Nachrichten, Reaktionen, Bearbeitungsstände, Zitate, Löschmarken, Zustellstatus, Anhänge,
  Entwürfe, Ungelesen-Zähler) in einer eigenen SQLCipher-Datenbank `sigmo.db`, zugeschnitten auf seitenweises Laden.
- Schlüssel der Datenbanken: 32 Zufallsbytes, über libsecret im Secret Service (`org.freedesktop.secrets`: ksecretd,
  gnome-keyring, oo7, KeePassXC) abgelegt, Schema `org.sigmo.Sigmo`, Attribut `entry=database-key`, Standardsammlung.
  Nicht über die veraltete KWallet-D-Bus-Schnittstelle. Ist der Dienst beim Start (noch) nicht auf dem Bus, startet
  Sigmo einmal ksecretd über `org.kde.secretservicecompat` (ksecretd hat keine Aktivierungsdatei für
  `org.freedesktop.secrets`) und versucht es 5 s lang erneut. Gibt es danach keinen Secret Service (oder mit
  `--no-wallet`), liegt der Schlüssel in `database.key` (0600) im Datenordner; das schützt weniger als der
  Passwortspeicher. Für vorhandene Datenbanken wird nie ein neuer Schlüssel erzeugt.
- Anhänge liegen derzeit entschlüsselt (0600) unter `attachments/`, Vorschaubilder klein vorberechnet. Bilder
  installierter Stickerpakete (im presage-Store) schreibt der Kern beim ersten Abruf nach `stickers/` (0600). Offen:
  verschlüsselter Cache (Entscheidung steht aus).
- Volltextsuche über eine FTS5-Trigrammtabelle in `sigmo.db`.
- Spiegel des Storage Service in `sigmo.db` (`storage_records`: gelesene Datensätze als Klartext, unverändert, mit
  Chat und Chat-Zustand; `storage_pending`: hier geänderter, noch nicht geschriebener Zustand; Manifest im `kv`).

## Abgleich mit den eigenen Geräten

Sigmo ist meist gekoppeltes Gerät neben dem Telefon; was eines der Geräte an Chats ändert, sollen alle zeigen. Ein
Weg je Zustand im Kern: `chat_state::apply` (stumm, archiviert, blockiert) und `deletes` (für mich gelöscht,
gelöschte Chats) nehmen Änderungen von Befehlen und von anderen Geräten gleich entgegen, speichern sie und melden
sie mit denselben Ereignissen. Was hier entsteht, geht an die anderen Geräte: Chat-Zustand über den Storage Service
(`storage`), Löschungen und Blockliste als Sync-Nachricht.

- Storage Service: verschlüsselte Datensätze des Kontos unter einem versionierten Manifest, geteilt mit Telefon und
  anderen Clients. Der Kern liest nur Geänderte (neue Datensatz-IDs), schreibt Änderungen in die vorhandenen
  Datensätze auf Protobuf-Ebene (unbekannte Felder und Datensätze bleiben Byte für Byte erhalten; prost würde sie
  verwerfen, daher eigene Entschlüsselung in `storage/crypto.rs` nach dem Schema von libsignal-service) und
  behandelt gleichzeitiges Schreiben anderer Geräte über die Version (409: lesen, neu schreiben). Als gekoppeltes
  Gerät legt Sigmo keine Datensätze an (das Hauptgerät tut es; doppelte Einträge wären die Folge). Ist Sigmo das
  Hauptgerät, pflegt es den Storage Service selbst (`storage/local.rs`): es legt ihn an, wenn es keinen gibt oder er
  sich nicht entschlüsseln lässt, erzeugt fehlende Datensätze für Kontakte, Gruppen und das Konto und hält
  Profilschlüssel, Nummern und PNIs der Kontakte aktuell. So bekommen gekoppelte Geräte Gruppen, Profilschlüssel und
  Chat-Zustand.
- Als Hauptgerät beantwortet Sigmo die Sync-Anfragen gekoppelter Geräte selbst (Kontakte aus `contacts`,
  Blockliste, Einstellungen); die Schlüssel (Account Entropy Pool) beantwortet presage. Neue Geräte koppelt das
  Hauptgerät mit `link_device` (Adresse aus dem QR-Code).
- Ein neu gekoppeltes Gerät benachrichtigt erst, wenn der Storage Service gelesen ist, damit stumme Chats von
  Anfang an still sind.
- Entkoppelt das Telefon dieses Gerät (oder wird die Nummer anderswo neu registriert), schließt Signal die Verbindung
  und lehnt die Zugangsdaten ab. Der Kern prüft nach jedem Verbindungsabbruch mit Fehler, ob der Dienst das Gerät
  noch annimmt (`whoami`). Weil danach nichts mehr gesendet wird, braucht `unlinked` einen Beweis: drei Ablehnungen
  (nur HTTP 401) über mindestens 10 min ohne Annahme dazwischen; 403, Ratenbegrenzung, Serverfehler, Netzprobleme
  zählen nicht. Dann: keine Verbindungsversuche mehr, Tray und eine Benachrichtigung sagen es; was in der
  Warteschlange stand und geplante Nachrichten, die in dem Zustand fällig werden, gehen nie mehr hinaus (`failed`,
  Hinweiszeile im Chat). Wie bei Signal Desktop bleiben Chatliste und Verläufe lesbar (`Sigmo.hasAccount`, auch
  während des erneuten Einrichtens), Senden und andere Aktionen mit Netz sind gesperrt (`Sigmo.registered`); ein
  Hinweis über der Chatliste bietet neu koppeln (bzw. als Hauptgerät neu registrieren) und "Chats entfernen" an, im
  Chat steht er an der Stelle des Eingabefelds. Koppeln und Registrieren laufen als Ebene über den Chats und
  schließen sich, sobald das Gerät wieder registriert ist; dasselbe Konto behält seine Chats.
- Der Demo-Dienst hat einen eigenen Storage Service mit denselben Regeln (Version, Konsistenz von Manifest und
  Einträgen) und spielt das Telefon (`demo {action:"phone_state"}`).

## Funktionsumfang

| Bereich | Inhalt | Grundlage |
|---|---|---|
| Konto | Hauptgerät (SMS oder Anruf wählbar, Anruf erst nach einem SMS-Versuch der Sitzung, Festnetz: SMS abgelehnt, sofort Anruf; Captcha), Zweitgerät per QR-Code, als Hauptgerät Geräte koppeln (`link_device`, noch ohne Oberfläche), Geräteliste, Abmelden; keine Signal-PIN (siehe unten) | presage Registration/Linking, eigener Ablauf für Sitzungswiederverwendung |
| Profil | Name, Info, Bild setzen und ändern, Benutzername | presage `update_profile`, AccountManager |
| Chats | Text mit Erwähnungen und Textstilen, Antworten (Zitat), Reaktionen, Bearbeiten, Löschen für mich/alle (auch durch Gruppenadmins), Umfragen (anlegen, abstimmen, beenden), Einmal-Ansicht (einmal öffnen), Storys als Eintrag im Chat (24 h, nur lesen), Kontaktkarten, Hinweise für Zahlungen, Geschenke, angeheftete Nachrichten, Gruppenanrufe und neuere Protokollversionen, Lesebestätigungen, Tippanzeige, verschwindende Nachrichten, Entwürfe, geplante Nachrichten (nur auf diesem Gerät, Versand auch aus dem Schlaf, höchstens 15 min zu spät), Suche, Stummschalten, Archiv; Stummschalten, Archiv, Blockieren und Löschen für mich mit den eigenen Geräten abgeglichen | DataMessage, EditMessage, ReceiptMessage, TypingMessage, Storage Service, SyncMessage (DeleteForMe, MessageRequestResponse) |
| Anhänge | Bilder, Dateien, Sprachnachrichten (abspielen, aufnehmen), Sticker anzeigen und aus installierten Paketen senden, Pakete installieren | AttachmentPointer, CDN |
| Gruppen | Erstellen, Namen/Bild/Beschreibung ändern, Mitglieder einladen/entfernen, Rollen, Verlassen, aus dem Verlauf löschen; per Einladungslink beitreten oder anfragen (Links aus Nachrichten, Browser, `sgnl://`), Anfragen als Admin beantworten; Einladungslink anzeigen und kopieren (verwalten noch nicht) | libsignal-service GroupsManager (presage hat dafür keine API) |
| Kontakte | neue Chats per Nummer (CDSI, Fremde über ihre PNI bis zur ersten Antwort) oder Benutzername, optional Telefonbuch (KPeople) | presage `discover_contacts_by_phone_number`, `lookup_username` |
| Sicherheit | Sicherheitsnummer prüfen, Identitätswechsel anzeigen, Blockieren | libsignal IdentityKeyStore |
| Anrufe | 1:1-Sprach- und Videoanrufe (annehmen, ablehnen, besetzt, an anderem Gerät angenommen, stumm, Kamera an/aus/wechseln), Anrufliste mit Sync zu den eigenen Geräten, Blockierte und Nachrichtenanfragen klingeln nicht, stummgeschaltete Chats wie bei Signal; Gruppenanrufe über Signals SFU (Peek, Beitreten, Klingeln, Kacheln, Admin-Gruppen); ohne Anruflinks, Handheben, Reaktionen, Fernstummschalten (siehe "Anrufe") | RingRTC in `libsigmo_calls.so` mit selbst gebautem WebRTC (Signals Fork, Debian-Werkzeuge), CallMessage, CallEvent, CallLogEvent, TURN |

## Sprachnachrichten aufnehmen

Wie bei Signal steht im Eingabefeld ohne Text und Anhang ein Mikrofon an der Stelle des Sendeknopfs: halten nimmt
auf, loslassen sendet, nach links wischen verwirft, nach oben wischen nimmt ohne Halten weiter auf; antippen (oder
Leertaste) nimmt ebenfalls ohne Halten auf, die Leiste bietet dann Löschen und Senden. Unter 1 s wird nichts gesendet.
`VoiceRecorder` (`src/models`) nimmt über Qt Multimedia (FFmpeg-Backend, Mikrofon über PipeWire/PulseAudio) auf und
kodiert wie Signal-Android (`AudioCodec.java`): AAC-LC im ADTS-Strom, 44,1 kHz, mono, MIME `audio/aac`; 48 kbit/s
statt Signals 32 kbit/s, weil der AAC-Encoder von FFmpeg schwächer ist als der des Telefons. Signal-Desktop nimmt MP3
auf, spielt aber AAC wie alle Clients. Die Datei liegt unter `attachments/voice/` im Datenordner (0600, Ordner aus der
Abfrage `paths`), der Kern sendet sie mit `voice_note:true` und löscht sie mit der Nachricht. Ohne Mikrofon (Tests)
liefert `SIGMO_VOICE_SOURCE=tone` einen erzeugten Ton durch denselben Encoder, ohne Audiogeräte anzufassen.

## Anrufe

1:1- und Gruppenanrufe mit Ton und Video wie Signal: RingRTC macht den Anruf, der Kern die Signalisierung über den normalen
Sende- und Empfangsweg, C++ die Plattform. Schnittstelle in `docs/schnittstelle.md` ("Anrufe", "Gruppenanrufe").

```
QML  CallPage, CallBar, CallButton, CallLogPage            Sigmo.call (CallSession)
C++  CallSession ── CoreBackend (call_*, call_state, calls_available, call_active)
      ├ CallVideo ── CameraCapture (Kamera-Portal, GStreamer) ─┐ Bilder direkt, nicht über JSON
      │           └ Senke der Gegenseite <─────────────────────┤
      ├ Notifier (Klingeln, verpasst)   CallInhibitor (Schlaf, Bildschirm)
Rust sigmo-core::calls ── dlopen ── libsigmo_calls.so (RingRTC, WebRTC; sigmo_calls.h) ┘
```

- Bibliothek: `libsigmo_calls.so` (Crate `core/sigmo-calls`, privat unter `/usr/lib/<triplet>/sigmo/`) enthält
  RingRTC und Signals WebRTC, aus den Quellen mit Debian-Werkzeugen gebaut (`core/webrtc/`, CMake-Option
  `SIGMO_CALLS`), gegen OpenSSL, libvpx, libyuv, libsrtp2, abseil und libpulse des Systems (WebRTC ohne sein
  eigenes Audiogeräte-Modul für ALSA/PulseAudio: RingRTC bringt seins über cubeb mit); exportiert nur
  `sigmo_calls_*`. Getrennt, weil der Kern über libsignal BoringSSL mit denselben Symbolnamen enthält wie OpenSSL
  (`--exclude-libs` am Kern, die Bibliothek bindet an libssl.so.3). Der Kern lädt sie per dlopen
  (`sigmo-calls-sys`), C++ linkt sie für die Videofunktionen (mit `SIGMO_CALLS` gehört sie also zum Programm). Ein
  Bau ohne `SIGMO_CALLS` (oder ein Kern, der sie nicht laden kann) meldet bei der Abfrage `calls_available` false,
  und die Oberfläche blendet die Knöpfe aus.
- Kern (`core/sigmo-core/src/calls/`): eine Engine (RingRTC-CallManager) je Prozess, ihre Rückrufe gehen über einen
  Kanal in den Kern-Thread. Regeln vor dem Klingeln (blockiert, Nachrichtenanfrage, stummgeschalteter Chat, besetzt),
  TURN vor jedem Anruf, Anrufliste als Nachricht der Art `call` mit Sync zu den eigenen Geräten.
- `CallSession` (`src/models`, QML `Sigmo.call`): Zustand aus `call_state`/`call_active`, Befehle `call_*`;
  `keepAwake` und `keepScreenOn` steuern `CallInhibitor` (`src/platform`: logind-Block über `SleepControl`, für
  Video `org.freedesktop.ScreenSaver.Inhibit`), verdrahtet in `Services`.
- `CallVideo`: übergibt Bilder zwischen fremden Threads und den `VideoOutput`s der Anrufseite (neuestes Bild gewinnt),
  Kamerabilder an `sigmo_calls_video_send_frame`, empfangene über `sigmo_calls_video_set_remote_sink` (eine Senke je
  `demux_id`; bei 1:1 geht jedes Bild an die große Ausgabe).
- `CameraCapture`: Kamera nur über das Kamera-Portal (`org.freedesktop.portal.Camera`: vorhanden?, Zugriff,
  PipeWire-Verbindung), Strom per GStreamer (`pipewiresrc` mit dem Portal-fd, `decodebin`, I420 bis 720p30,
  `appsink`); Qt Multimedia erreicht Kameras in forky nur über V4L2, nicht hinter libcamera. Front/Rück aus
  `api.libcamera.location`. Drehung jedes Bildes wie bei Android: Einbaulage der Kamera (`api.libcamera.rotation`,
  libcamera zählt gegen den Uhrzeigersinn) und Lage des Geräts aus dem Beschleunigungssensor von iio-sensor-proxy
  (`DeviceOrientation`, `src/platform`, nur beansprucht, während die Kamera läuft), damit das Bild auch bei
  gesperrter Bildschirmdrehung aufrecht ankommt; gesendet ungespiegelt, die eigene Vorschau der Frontkamera
  gespiegelt. `SIGMO_CAMERA_SOURCE=test` (zwei erzeugte Kameras) bzw. `none` für Tests.
- Klingeln: `Notifier` zeigt für `state:"incoming"` eine KNotification `call` (eigenes Ereignis mit
  `phone-incoming-call` in Schleife, Kategorie `call.incoming`, kritisch, "Annehmen"/"Ablehnen", `resident`), auch
  bei ausgeschalteten Nachrichten-Benachrichtigungen, wie Signals eigene Anruf-Kategorie. Endet das Klingeln (auch
  angenommen oder abgelehnt an einem anderen Gerät), schließt `Notifier` die Benachrichtigung; KNotifications bricht
  dabei den Klingelton ab (canberra im Prozess, `ca_context_cancel`), der Benachrichtigungsserver spielt keinen Ton.
  Ein unbeantworteter Anruf
  wird zur Benachrichtigung `callMissed` mit "Zurückrufen", die wie eine Nachricht behandelt wird (nicht bei
  ausgeschalteten Benachrichtigungen oder offenem Chat). "Zurückrufen" (`CallSession::callBack`, auch in der
  Anrufliste und "Beitreten" der Benachrichtigung `groupCall`) ruft eine Person wieder an; in einer Gruppe tritt es
  nur einem laufenden Anruf bei (frischer Peek, `call_start` mit `ring:false`), läuft keiner (oder ist er voll),
  öffnet es den Gruppenchat: kein neuer Anruf, der bei allen klingelt (Nutzerentscheid 03.12.2026). Neue
  Gruppenanrufe beginnt man im Chat. Stummgeschaltete Chats: wie Signal Android und Desktop klingelt ein Anruf dort
  nur, wenn `notifyForCallsIfMuted` (Chat, sonst Konto, Storage Service) es erlaubt; der Kern kündigt ihn sonst gar
  nicht an und trägt ihn als verpasst ein. Den Kontowert stellt Sigmo unter Einstellungen > Benachrichtigungen
  ("Anrufe in stummgeschalteten Chats", Option `calls_when_muted`) und schreibt ihn wie den Chatzustand in den
  Kontoeintrag des Storage Service (`storage_pending`, Feld `calls_when_muted`).
- Datenschutz: "Anrufe über Signal-Server" (Einstellungen > Datenschutz, Option `calls_relay`, nur dieses Gerät wie
  bei Signal) gibt RingRTC `hide_ip`: WebRTC sammelt nur Relay-Kandidaten (`PeerConnection` mit `kRelay`), die
  Medien laufen über Signals TURN-Server, die Gegenseite sieht die IP-Adresse nicht. Gruppenanrufe gehen ohnehin
  über den SFU.
- Gruppenanrufe: Der Kern holt das Gruppen-Token (`/v1/groups/token`) und führt die HTTP-Anfragen der SFU über den
  HTTP-Stack von libsignal-service aus (Signals eigene CA für sfu.voip.signal.org ist dort hinterlegt; ein Stack für
  alle Signal-Server, die Bibliothek braucht kein eigenes TLS). Peek beim Öffnen eines Gruppenchats und auf
  `GroupCallUpdate` (höchstens eine Abfrage je Gruppe), Ergebnis in `thread.group_call`. Klingeln nach Desktops Regeln
  (in Admin-Gruppen nur von Admins, beendete Klingelanfragen 30 min gespeichert); Antworten gehen über
  `send_to_own_devices` (vendored presage) an die eigenen Geräte. Oberfläche: `CallParticipantModel` (Teilnehmer je
  Gerät, Zeilen bleiben stabil, damit Kacheln ihre Videoausgabe behalten), `CallTile` im Raster der Anrufseite,
  `GroupCallBar` mit "Beitreten" im Gruppenchat; sichtbare Kachelgrößen gehen als `call_video_request` an die SFU.
- Anrufseite (`qml/pages/CallPage.qml`) über dem ganzen Fenster, nach Zurück die Leiste `CallBar` über der
  Chatliste, Knöpfe in der Chat-Kopfleiste, `CallLogPage` aus dem Menü. Chatzeile und Anrufliste benennen einen
  Anruf mit demselben Text (`Style.callText`).
- Ton: WebRTC macht Echo-, Rauschunterdrückung und Pegel; die Ströme gehen über die PulseAudio-Schnittstelle
  (PipeWire) an die Standardgeräte und tragen `media.role` = `phone` (PipeWire: `Communication`). Nutzerentscheid
  (03.12.2026): Hörmuschel/Lautsprecher/Headset, Annäherungssensor, Klingeln über dem Sperrbildschirm und leisere
  Musik regelt die Plattform (WirePlumber, Plasma-Shell) für alle Anruf-Apps; Sigmo kennzeichnet seine Ströme und
  Benachrichtigungen nur über Standardschnittstellen und baut keine eigenen Wege.
- Demo: die Demo-Gegenstelle ist eine zweite Engine im selben Prozess (Sinuston als Mikrofon, bewegtes Testbild als
  Kamera); im Demo-Modus nimmt auch die Hauptengine einen Ton statt der Audiogeräte (`SIGMO_CALLS_AUDIO`).
  Ein Demo-SFU spielt RingRTCs Gruppen-Client nach (Teilnehmer, Sprecherwechsel, Klingeln, Testbilder je Teilnehmer;
  kein Ton). `SIGMO_CALLS_CAMERA=pattern` sendet das Testbild der Bibliothek statt der Kamera.
- Echte Ende-zu-Ende-Tests mit zwei Signal-Konten: `tests/e2e/` (zwei GUIs offscreen, eigener Testbus je App mit
  einem Benachrichtigungsserver des Tests, private PulseAudio mit Sinusquellen und Null-Senken, in die auch der
  Klingelton geht, Treiber-Plugin `sigmotest`; 1:1 Ton/Video, abgelehnt, verpasst, Relay, Gruppenanruf mit
  Teilnehmerbild, "Zurückrufen" in Gruppen). Mit einem dritten GUI als Zweitgerät des ersten Kontos: angenommen,
  abgelehnt an einem anderen Gerät, Anrufer legt auf, Video, Gruppenklingeln, Annahme am Zweitgerät; gemessen wird,
  wann Anruf, Benachrichtigung, Klingelton und Anrufseite enden. Nicht in CI und ctest, Konten und Datenordner gibt
  man beim Aufruf an (`tests/e2e/README.md`).
- Paket: Laufzeit braucht `gstreamer1.0-pipewire` und `gstreamer1.0-plugins-base` (Kamera), empfohlen
  `xdg-desktop-portal` (Kamera-Portal) und `gstreamer1.0-plugins-good` (MJPEG-Kameras); Build-Depends für WebRTC
  siehe `debian/control`, die WebRTC-Quellen liegen im Quellpaket.

## Signal-PIN und Registrierungssperre

Sigmo setzt keine Signal-PIN und keine Registrierungssperre und kann eine gesperrte Nummer nicht registrieren.
Die PIN schützt den Master-Key des Kontos (aus dem Account Entropy Pool) im SVR2-Enklave von Signal; die
Registrierungssperre ist ein daraus abgeleitetes Token am Server. Beides verwaltet das Hauptgerät.

- Gekoppeltes Gerät (der Normalfall): nicht sinnvoll. Kein offizieller Zweitgerät-Client bietet es an; das
  Telefon kennt seine PIN selbst (PIN-Erinnerungen, erneute Sicherung bei Enklave-Wechseln) und würde eine auf dem
  Zweitgerät gesetzte PIN nicht kennen bzw. später überschreiben. Ob die Sperre an ist, kann ein Gerät nicht
  abfragen. Sigmo zeigt in den Einstellungen nur, dass das Telefon PIN und Sperre verwaltet.
- Sigmo als Hauptgerät: technisch möglich, die Bausteine liefert libsignal (v0.106.2: `libsignal-account-keys` für
  AEP, PIN-Hash und Sperr-Token, `libsignal-net` mit SVR2-Client und Enklave-Attestierung); libsignal-service-rs und
  presage bieten keine SVR-Aufrufe. Fehlend: SVR2-Zugangsdaten (`/v2/svr/auth`), Sicherung und Wiederherstellung
  über libsignal-net, Sperre setzen/löschen, PIN-Schritt bei der Registrierung (Antwort 423 mit SVR2-Zugang),
  Demo-Attrappe, Oberfläche. Ohne Testkonto nicht prüfbar; Fehler kosten echte PIN-Versuche oder sperren die
  Nummer. Entwurf mit Aufwand: `docs/entwurf-signal-pin.md`.

## Verbindung und Strom

Signal bietet keinen offenen Push-Dienst; ohne FCM gibt es nur die eigene WebSocket-Verbindung. Der
`SyncScheduler` entscheidet aus Plattformsignalen, wann die Verbindung steht. Jedes Signal ist optional, ohne
Signale greift ein eigener, seltener Takt.

| Zustand | Verhalten |
|---|---|
| Fenster sichtbar, Netz da | dauerhafte Verbindung |
| Hintergrund, System wach, Netz da | dauerhafte Verbindung (Vorgabe) oder "sparsam": nur Abruf im Takt |
| kein Netz | Verbindung zu, keine Wiederholversuche; warten auf Netzänderung |
| vor dem Schlaf (logind `PrepareForSleep(true)`) | ausstehende Sendungen kurz abschließen (Delay-Inhibitor, höchstens 2 s), Verbindung schließen (beide Websockets; offen gebliebene würden das Telefon wecken und der Server schließt sie nach 90 s ohne Keepalive ohnehin) |
| nach dem Aufwachen (`PrepareForSleep(false)`) | sofort verbinden, Warteschlange bis `QueueEmpty` abholen, ausstehende Nachrichten senden |
| geplantes Wecken (PowerDevil `scheduleWakeup`) | Block-Inhibitor nehmen, abrufen bis `QueueEmpty` (höchstens 45 s), Benachrichtigungen zeigen, Inhibitor lösen, nächstes Wecken planen |
| geplante Nachricht fällig | Wecken zur Zeit der frühesten geplanten Nachricht (Ereignis `scheduled` des Kerns), auch wenn sie vor dem nächsten Takt liegt oder der Takt aus ist; der Kern sendet sie beim `connect` des Abrufs |
| Fehler beim Verbinden | Backoff mit Zufallsanteil 5 s bis 15 min; bei Netzänderung sofort neu |
| keine Plattformsignale | Netz: Prüfung alle 10 min (steigend bis 30 min); Schlaf: Sprung der Uhr erkennen (Monotonic gegen Boottime) |

Mit lull (Bauschalter `TUXLING`, Dienst `io.github.masterxq.Lull1` des tuxling-Systems) plant Sigmo kein Wecken
selbst. lull friert Sigmo im Schlaf ein und gibt ihm Läufe; Sigmo fragt nach 85 s (der Server schließt eine stille
Verbindung nach etwa 85 s) und richtet sich nach dem, was lull gewährt:

| Gewährt | Verhalten |
|---|---|
| Läufe höchstens 80 s auseinander (üblich 60 s) | Die dauerhafte Verbindung bleibt über den Schlaf offen. Vor dem Schlaf bringt der Befehl `keepalive` (ohne Ping) den Kern zur Ruhe. In jedem Lauf fragt `keepalive` den Server und beantwortet den Lauf, sobald die Antwort und alles davor verarbeitet ist; antwortet die Verbindung nicht, wird sie im selben Lauf neu aufgebaut (dafür einmal mehr Zeit angefragt). Eingehende Daten wecken das Telefon und geben einen Lauf (Grund `packet`), eine Nachricht kommt so sofort an. Das eigene 30-s-Keepalive der Websockets zählt nicht: sein Zeitgeber steht, solange Sigmo eingefroren ist oder das System schläft. |
| Läufe weiter auseinander (ohne Recht auf kurze Abstände: 15 min) | wie ohne lull: vor dem Schlaf trennen, in jedem Lauf abrufen bis `QueueEmpty`; der Lauf endet mit dem Abruf oder mit seiner Zeit |
| Lauf "Netzwechsel" (WLAN fällt für den Schlaf weg) | eine offen gehaltene Verbindung wird über das verbleibende Netz neu aufgebaut |
| geplante Nachricht | Lauf zur Zeit der Nachricht (lull `ScheduleExact`, sonst der nächste Lauf) |
| lull nicht da | alles wie in der Tabelle oben (eigenes Wecken über PowerDevil) |

Quellen der Signale:
- Netz: `QNetworkInformation` (Backend NetworkManager), Reachability und Transportmedium (WLAN/Mobilfunk, getaktet).
- Schlaf: logind `PrepareForSleep`, Inhibitoren über `org.freedesktop.login1.Manager.Inhibit`. Signale, die sich
  angestaut haben, während Sigmo eingefroren war (lull), zählen nach ihrem Ergebnis: ein Aufwachen bzw. ein
  bevorstehender Schlaf, nicht jeder Wechsel einzeln.
- Wecken: PowerDevil `org.kde.Solid.PowerManagement.scheduleWakeup` (timerfd `CLOCK_REALTIME_ALARM`), Rückruf
  `org.kde.PowerManagement.wakeupCallback` auf unserem D-Bus-Objekt. Takt einstellbar (Vorgabe 15 min, aus, 5 bis
  60 min), nachts und bei niedrigem Akku seltener.
- Modem: eingehende Anrufe und SMS wecken das Telefon ohnehin; das ist für uns ein normales Aufwachen.
- Später: UnifiedPush über KUnifiedPush mit einem MollySocket-Server, dann echtes Push ohne Takt.

## Plasma-Mobile-Anbindung

- Benachrichtigungen: KNotification je Chat (nicht gestapelt: eine neue Nachricht schließt die alte Benachrichtigung
  des Chats und zeigt eine neue mit Popup; Nachrichten innerhalb von 250 ms bilden eine), Aktionen "Antworten" (öffnet
  den Chat; Inline-Antwort nur per Einstellung, siehe unten), "Gelesen", Klick öffnet den Chat. Nach dem Lesen (hier
  oder auf einem anderen Gerät), Stummschalten oder Löschen wird die Benachrichtigung zurückgezogen. Hint `resident`:
  Plasma Mobile 6.7 lässt sonst die Benachrichtigung beim Schließen des Popups ablaufen (Aktionen weg, für Sigmo
  geschlossen), sie bliebe tot in der Schublade. Plasma ersetzt Benachrichtigungen nicht mit neuem Popup und lässt
  eine ersetzte nach etwa 3 min ablaufen; stille Änderungen (Zähler der verborgenen Vorschau) gehen daher ohne
  Zeitgrenze raus, mit `x-kde-silent-update`, damit die Shell sie nicht neu meldet. Beim Beenden bleiben Nachrichten,
  verpasste Anrufe und Probleme stehen (ein Tipp startet Sigmo), ein klingelnder Anruf und "Beitreten" gehen; nach
  dem Abmelden gehen alle. `x-kde-public-summary` sagt dem Sperrbildschirm nur, dass etwas da ist, ohne Namen. Schließen wird wiederholt, bis der Server es bestätigt (KNotification verwirft `close()`, solange
  der Server auf `Notify` noch nicht geantwortet hat). Probleme (Kernstart, Captcha beim Senden, nicht gesendete
  Nachricht) erscheinen als eigene Meldung, auch wenn Benachrichtigungen aus sind.
- Ungelesen-Anzeige: StatusNotifierItem (Status `NeedsAttention` bei Ungelesenem, sonst `Passive`) und Launcher-Badge
  (`com.canonical.Unity.LauncherEntry`, Zähler).
- Adressbuch: optional über KPeople (plasma-phonebook), nur lesend, nur nach Zustimmung in den Einstellungen.
- Touch-Bedienung: `TouchInput` (src/models, installiert von `SigmoModels::initialize`, Ereignisfilter für alle
  Fenster) gleicht zwei Eigenheiten von Qt Quick auf dem Telefon zentral aus. Hover: nach einem Tipp bliebe das
  Element unter dem Finger `hovered` (Tooltips, Hover-Tönungen, Kirigamis Hinweise, deren Ablauf dann steht); nach
  jedem Touch-Ende bekommt das Fenster ein `Leave` wie beim Verlassen mit der Maus. Fokus: Steuerelemente mit
  `Qt.ClickFocus` nehmen den Fokus beim Drücken; hatte ein Textfeld ihn, schließt die Bildschirmtastatur noch unter
  dem Finger, KWin vergrößert das Fenster, das Layout springt und das Loslassen verfehlt den Knopf (Dialog
  bestätigen, Senden: zwei Tipps). Wie im Touch-Modus von Android nimmt ein Tipp den Fokus deshalb nur in Textfelder
  mit; während eines Touch verlieren die Elemente unter dem Finger `ClickFocus` und bekommen ihn danach zurück. Maus
  und Tab-Fokus bleiben unverändert. Qts eigene Einstellung (`QStyleHints::setFocusOnTouchRelease`) gibt nur das
  Android-Plattformplugin vor, sie ist unter Wayland aus und nicht setzbar. Die Knöpfe des Nachrichtenfelds haben
  zusätzlich `Qt.TabFocus` (auch ein Mausklick lässt den Fokus im Feld); vor dem Senden übernimmt
  `Qt.inputMethod.commit()` das angefangene Wort der Tastatur.
  Kurze Bestätigungen ("Kopiert") zeigt `Main.showConfirmation` zwei Sekunden über dem Nachrichtenfeld, nicht als
  Kirigami-Hinweis am unteren Rand. Nachstellen am PC: Tests in `tests/ui/tst_touch.cpp` mit
  `QT_QUICK_CONTROLS_MOBILE=1` und Touch-Ereignissen.
- Systemweites Zurück (Zurück-Knopf der Navigationsleiste, Wayland-Protokoll `kde_back_navigation_v1` über
  `Kirigami.BackNavigation`, nur im gepatchten Kirigami aus tuxling): Popups, Dialoge, Ebenen und Spalten des
  Seitenstapels macht Kirigami selbst; Seiten mit eigenen Schritten nutzen `Page.backRequested` (Neue Gruppe: vom
  Benennen zurück zur Auswahl). Eigene Zustände außerhalb davon melden sich über `SystemBack` (qml/components): die
  Suche und das Archiv der Chatliste, im Chat die Suche, dann Antwort/Bearbeiten. `SystemBack` erzeugt den
  Kirigami-Typ zur Laufzeit und tut ohne ihn nichts, damit Sigmo auch mit ungepatchtem Kirigami (Debian, Bau-Sysroot)
  ohne Ladefehler läuft.

## Plattformlücken (Stand 26.11.2026, für das OS-Projekt)

Sigmo bindet sich nur über Standardschnittstellen an (StatusNotifierItem, `com.canonical.Unity.LauncherEntry`,
KNotification mit Inline-Antwort). Wie die Shell diese darstellt, ist ein eigenes Konzept des OS-Projekts; die
Vorschläge unten sind nur Ausgangspunkte.

| Lücke | Befund | Vorschlag |
|---|---|---|
| Tray in der Statusleiste | plasma-mobile `StatusBar.qml` importiert `org.kde.plasma.private.systemtray`, zeigt aber keine SNI-Einträge; `StatusNotifierModel` ist für plasma-mobile exportiert | Statusleiste zeigt SNI-Einträge mit Status `NeedsAttention` als kleines Symbol (allgemein, nicht nur Sigmo) |
| Launcher-Badge | Folio und Halcyon werten `com.canonical.Unity.LauncherEntry` nicht aus | Zähler am App-Symbol im Homescreen |
| Inline-Antwort | Plasma Mobile 6.7.4 zeigt das Antwortfeld, verwirft die Antwort aber (kein Handler für `replied`); Popups mit Antwort-Aktion verbergen die übrigen Aktionen | Sigmo bietet zusätzlich "Antworten" als normale Aktion (öffnet den Chat); Inline-Antwort per Einstellung |
| Benachrichtigung ohne Popup | libnotificationmanager lässt jede Benachrichtigung mit Zeitgrenze nach 3 min ablaufen, wenn kein Popup sie übernimmt (Nicht stören, Popups für die App aus); `resident` wertet nur das Popup-QML aus. Abgelaufene bleiben ohne Aktionen in der Schublade | Server-Timer soll `resident` achten (wie das Popup), oder Plasma Mobile behält wie der Desktop Benachrichtigungen mit Aktionen (`hasSomeActions && !transient`) |
| Sperrbildschirm | Benachrichtigungsinhalt wird immer vollständig gezeigt | Sigmo-Einstellung für die Vorschau; systemweite Datenschutzoption fehlt |
| Push | kein Push-Dienst für Signal | UnifiedPush-Distributor (KUnifiedPush) + MollySocket als optionaler Dienst |
| Geplantes Wecken | PowerDevil kann es, braucht `CAP_WAKE_ALARM` für `CLOCK_REALTIME_ALARM`, sonst fällt es still auf `CLOCK_REALTIME` zurück (weckt nicht). Debian 4:6.7.4-2 setzt die Capability im postinst | am Gerät prüfen, ob sie nach dem Image-Bau erhalten ist (`getcap /usr/lib/aarch64-linux-gnu/libexec/org_kde_powerdevil`) |
| Wieder einschlafen nach RTC-Wecken | unklar, ob Plasma Mobile nach einem Wecken ohne Bildschirm erneut schläft und wie schnell | am Gerät messen; Sigmo hält während des Abrufs einen Block-Inhibitor |
| Badge im Launcher | Unterstützung in den Homescreens (Folio/Halcyon) ungeprüft | prüfen, sonst nachrüsten |

## Bau

- CMake (C++/QML) mit Corrosion für den Rust-Teil, auch für Vorschau und UI-Tests (Demo-Modus im Kern); `cargo`
  lädt Abhängigkeiten, für das Debian-Paket werden sie vendort.
- Abhängigkeiten: Qt 6 (Quick, DBus, Network, Svg, Multimedia), KF6 (Kirigami, KirigamiAddons, Notifications,
  StatusNotifierItem, I18n, CoreAddons, DBusAddons, Config, People optional), GStreamer, protobuf-compiler,
  Rust >= 1.94; für Anrufe (`SIGMO_CALLS`, Vorgabe an) clang, gn, ninja und die Bibliotheken von WebRTC (siehe
  "Anrufe").
- Tests (`ctest`) laufen mit den QML-, Plugin- und Bibliothekspfaden der Umgebung, in der CMake konfiguriert wurde
  (`QML_IMPORT_PATH`, `QT_PLUGIN_PATH`, `LD_LIBRARY_PATH`, `tests/CMakeLists.txt`), egal aus welcher Shell: liegen
  die Frameworks außerhalb des Systempräfixes (lokaler Sysroot), lädt ein Test sonst die QML-Module des Systems in
  anderer Version als die gelinkten Bibliotheken.

## Lizenz

AGPL-3.0-or-later, weil libsignal, libsignal-service-rs und presage unter AGPL-3.0 stehen. "Signal" ist eine Marke
von Signal Messenger LLC; Sigmo verwendet den Namen nur beschreibend ("für Signal").

## Auto (linauto)

Mit dem Bauschalter `LINAUTO` (Vorgabe an, braucht `liblinauto-car-dev`, LGPL-2.1-or-later, statisch gelinkt)
zeigt Sigmo seine Chats auf dem Autodisplay: `src/platform/CarDisplay` beantwortet `org.linauto.CarApp1` unter dem
Busnamen `org.sigmo.Sigmo.Car`, die Auto-Oberfläche von linauto zeichnet die Seiten und wendet die
Sichtbarkeitseinstellungen des Telefons an (Sigmo erfährt sie nicht). Aus: nichts davon ist im Code, der
Desktop-Eintrag nennt das Auto nicht.

- Seiten: `/` Chatliste (nicht archivierte, nicht blockierte Chats mit Ausschnitt, Zeit, Zahl ungelesener
  Nachrichten, Bild), `/chat/<thread>` die neuesten 30 Nachrichten mit "Antworten" (Befehl `send`, danach
  `mark_read`) und "Als gelesen markieren". Systemnachrichten und Storys fehlen, Anhänge und Umfragen stehen als
  Hinweis an der Nachricht.
- Kernereignisse (`message_*`, `thread_*`, `contacts_changed`) melden dem Auto geänderte Seiten, nur solange eine
  Auto-Oberfläche verbunden ist.
- Der Desktop-Eintrag bekommt die Schlüssel `X-Linauto-*` beim Bau (`data/CMakeLists.txt`), Kategorie `messaging`:
  bei "Nicht stören" bietet das Auto Sigmo nicht an. `org.sigmo.Sigmo.Car.service` startet Sigmo ohne Fenster,
  falls es nicht läuft.
- Die Benachrichtigung eines Chats nennt ihn (`x-kde-conversation-id`), so führt sie im Auto in den Chat; bei
  verborgener Vorschau nicht.
