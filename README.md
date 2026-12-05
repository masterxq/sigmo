# Sigmo

Native messenger for Signal on Linux phones (Plasma Mobile), built with Qt 6 / Kirigami and a Rust core on
[presage](https://github.com/whisperfish/presage), [libsignal-service-rs](https://github.com/whisperfish/libsignal-service-rs)
and [libsignal](https://github.com/signalapp/libsignal).

Sigmo is an unofficial client and is not affiliated with Signal Messenger LLC. "Signal" is a trademark of
Signal Messenger LLC.

Status: in development. Tested with a real account as a linked device on a Motorola Moto G60s with Mobian
(Plasma Mobile); not every Signal feature is there yet (for example calls and recording voice messages).

Sigmo was built with the help of AI; review and approval are done by a human.

- Architecture (German): [docs/architektur.md](docs/architektur.md)
- Core interface (German): [docs/schnittstelle.md](docs/schnittstelle.md)

## Packages

Every push to `main` builds a Debian package for arm64 (`.github/workflows/deb.yml`, `debian/build.sh`) against
Debian testing (`forky`), [Mobian](https://mobian.org) and the APT registry
[tuxling on Codeberg](https://codeberg.org/tuxling/-/packages), whose packages take precedence in the build as on the
phone. The package is published to that registry (suite `testing`, component `main`); each run of the workflow
also keeps it as the artifact `sigmo_<version>_arm64` (`.deb`, source package, build log, `SHA256SUMS`).

Set up the source as described in [pocket-debs](https://github.com/masterxq/pocket-debs):

    sudo curl -o /etc/apt/keyrings/forgejo-tuxling.asc https://codeberg.org/api/packages/tuxling/debian/repository.key
    echo "deb [signed-by=/etc/apt/keyrings/forgejo-tuxling.asc] https://codeberg.org/api/packages/tuxling/debian testing main" \
        | sudo tee /etc/apt/sources.list.d/tuxling.list
    sudo apt update && sudo apt install sigmo

The package is built with the tuxling versions of Qt and KDE packages; where they differ from Debian's, give the
source precedence (`Pin: origin codeberg.org`, `Pin-Priority: 1001` in `/etc/apt/preferences.d/`). The packages
are test builds of the current state of `main`, not releases. `debian/build.sh` also builds the
package of the committed `HEAD` locally in a Docker container for the machine's own architecture.

## License

AGPL-3.0-or-later, see [LICENSE](LICENSE).
