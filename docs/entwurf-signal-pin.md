# Entwurf: Signal-PIN und Registrierungssperre

Stand: nicht umgesetzt. Dieses Dokument hält fest, was dafür fehlt, was möglich wäre und was es kostet.

## Wie es bei Signal funktioniert

- Wurzel des Kontos ist der Account Entropy Pool (AEP, 64 Zeichen). Daraus entsteht der SVR-Schlüssel (früher
  "Master-Key"), daraus wiederum per HMAC das Token der Registrierungssperre, das Passwort für die Wiederherstellung
  ohne SMS und der Schlüssel des Storage Service.
- Die Signal-PIN schützt den SVR-Schlüssel in Secure Value Recovery 2 (SVR2, SGX-Enklave `svr2.signal.org`): Aus PIN
  und einem Salz (Benutzername der SVR2-Zugangsdaten + Gruppen-ID des Enklaves) entsteht per Argon2id ein
  Zugriffsschlüssel und ein Schlüssel, mit dem der SVR-Schlüssel verschlüsselt abgelegt wird. Das Enklave erlaubt nur
  eine begrenzte Zahl Fehlversuche (Signal-Clients: 10) und löscht die Daten danach.
- Die Registrierungssperre ist das Token (hex) am Konto. Wer die Nummer neu registriert, bekommt `423 Locked` mit
  SVR2-Zugangsdaten und muss mit der PIN den SVR-Schlüssel wiederherstellen und das Token mitschicken. Ohne
  Aktivität des Kontos verfällt die Sperre nach 7 Tagen.
- Gekoppelte Geräte bekommen den AEP beim Koppeln und per Keys-Sync; PIN und Sperre verwaltet das Hauptgerät.

## Was die Bibliotheken können (Stand der eingebundenen Versionen)

| Bibliothek | Vorhanden | Fehlt |
|---|---|---|
| libsignal v0.106.2, `libsignal-account-keys` | `AccountEntropyPool`, `SvrKey::derive_registration_lock` (und Wiederherstellungspasswort, Storage-Schlüssel), `PinHash::create`, `PinHash::make_salt`, `encode_master_key`/`decode_master_key`, `local_pin_hash` | PIN-Normalisierung (Aufrufer: trimmen, Ziffern nach ASCII, NFKD) |
| libsignal v0.106.2, `libsignal-net` | SVR2-Client: `svr2::BackupSession` (Backup + Expose), `svr2::ops::{do_restore, do_delete}`, `SvrConnection` mit Attestierung, Enklave-Parameter `env.svr2.current/previous` | Anbindung an unsere Verbindungsschicht (wie CDSI in libsignal-service-rs) |
| libsignal-service-rs (d85018f) | Datentypen: `RegistrationLockFailure` mit `svr2_credentials`, `AccountAttributes.registration_lock`, `ServiceError::Locked` | `/v2/svr/auth`, Sperre setzen/löschen, jede SVR2-Verbindung |
| presage (vendort) | AEP: Hauptgerät erzeugt ihn bei Bedarf, gekoppeltes Gerät speichert ihn aus Provisioning und Keys-Sync, beantwortet Keys-Anfragen | alles zu SVR; bei der Registrierung wird kein vorhandener Schlüssel wiederhergestellt |

## Was auf einem gekoppelten Gerät Sinn hat

Nichts außer einem Hinweis. Gründe:
- Kein offizieller Zweitgerät-Client (Desktop, iPad) setzt PIN oder Sperre.
- Das Hauptgerät kennt seine PIN (PIN-Erinnerungen, erneute Sicherung, wenn Signal das Enklave wechselt). Eine vom
  Zweitgerät gesetzte PIN kennt es nicht; nach dem nächsten Enklave-Wechsel sichert es vermutlich wieder mit seiner
  alten PIN, und die neue funktioniert still nicht mehr (Verhalten von Signal-Android nicht am Quelltext geprüft,
  der liegt nicht unter `other/`).
- Ob die Sperre an ist, kann ein Gerät nicht abfragen; eine Anzeige "an/aus" wäre geraten.

Umgesetzt: Einstellungen > Konto zeigt "Signal-PIN und Registrierungssperre: verwaltet Signal auf deinem Telefon".

## Was für Sigmo als Hauptgerät nötig wäre

1. **SVR2-Zugang**: `GET /v2/svr/auth` über den angemeldeten Websocket (Benutzername/Passwort), eigene Anfrage
   neben `service.rs`.
2. **Verbindung**: direkte Abhängigkeiten `libsignal-net`, `libsignal-account-keys`, `attest` am Tag v0.106.2 (in
   `Cargo.lock` schon enthalten); Verbindung wie `discover_contacts` in libsignal-service-rs
   (`ConnectionResources`, DNS mit statischem Rückfall, `SvrConnection::<SvrSgx>::connect`).
3. **PIN setzen/ändern** (`set_pin {pin}`): PIN normalisieren, Salz aus Benutzername und
   `attest::svr2::lookup_groupid(mrenclave)`, `PinHash::create`, `BackupSession::start` mit
   `encode_master_key(svr_key)` und 10 Versuchen, danach `finish`. Läuft gerade ein Enklave-Wechsel
   (`env.svr2.previous`), zuerst dort sichern (wie es neuere libsignal-Versionen in `Svr2_StartMasterKeyBackup`
   tun). Lokal nur `local_pin_hash` speichern (für eine spätere PIN-Abfrage), nie die PIN.
4. **Sperre an/aus** (`set_registration_lock {enabled}`): `PUT /v1/accounts/registration_lock`
   `{registrationLock: hex(token)}` bzw. `DELETE`; nur anbieten, wenn eine PIN gesichert ist.
5. **Registrierung mit Sperre**: bei `423` die PIN abfragen (neuer Schritt `registration {step:"pin_required",
   tries_remaining, time_remaining}`), `do_restore` mit den mitgelieferten SVR2-Zugangsdaten, SVR-Schlüssel
   entschlüsseln, Token ableiten, `register_account` mit `registration_lock`. Den wiederhergestellten Schlüssel
   behalten (presage erzeugt sonst einen neuen AEP; dann sind Storage-Service-Daten nicht mehr lesbar). Offen, am
   aktuellen Android-Client zu prüfen: wie ein aus SVR2 wiederhergestellter SVR-Schlüssel und der AEP
   zusammenpassen (SVR2 enthält nur den SVR-Schlüssel, aus dem sich der AEP nicht zurückrechnen lässt).
6. **Gekoppelte Geräte** eines Sigmo-Hauptgeräts: neuer Schlüssel per Keys-Sync (presage kann das auf Anfrage).
7. **Demo**: Attrappe für SVR2 (Backup, Restore mit Versuchszähler, Sperre) im Demo-Dienst; Tests im Kern.
8. **Oberfläche**: PIN setzen/ändern (zweimal eingeben, mindestens 4 Ziffern, Hinweis, dass Signal die PIN nicht
   zurücksetzen kann), Schalter Registrierungssperre, PIN-Schritt in der Registrierung mit verbleibenden Versuchen.

## Aufwand und Risiko

- Schätzung (nicht gemessen): Kern 2 bis 3 Tage, Oberfläche und Übersetzung 1 Tag, dazu ein Test mit einer eigenen
  Testnummer gegen den echten Dienst (Staging oder Produktion), den Agenten nicht machen können.
- Risiko: ein Fehler bei Normalisierung oder Salz verbraucht echte PIN-Versuche und kann nach 10 Fehlversuchen die
  Daten in SVR2 löschen; eine Sperre ohne gültige Sicherung sperrt die Nummer bis zu 7 Tage für Neuregistrierungen.
- Empfehlung: erst angehen, wenn Sigmo als Hauptgerät ernsthaft genutzt wird und eine Testnummer bereitsteht.
  Zuerst Punkt 5 (Registrierung mit Sperre), weil er heute Registrierungen gesperrter Nummern ganz verhindert;
  danach 3 und 4.
