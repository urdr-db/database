# Urðr Studio desktop app

The desktop app is Urðr Studio in a window of its own, with no server
needed to start it (work package ST-15, `clients/desktop`). It is the
offline app (see "The offline app" in `running.md`) wrapped in
[Tauri](https://tauri.app): a small Rust program that shows Studio in the
system's own web view (WebView2 on Windows, WebKit on macOS and Linux) and
does three things a web page cannot do well.

| | Studio in a browser | The desktop app |
| --- | --- | --- |
| Connecting to a server | The browser's WebSocket, which carries the page's origin; the server must list it with `--allow-origin` unless it serves Studio itself | Opened by the app's Rust code, which sends no origin, as `urdr shell` does; any server works unchanged |
| Self-signed certificates | Accepted once on the server's HTTPS page, with no explanation when it fails | Shown in a system dialog with their fingerprint, and remembered per server (below) |
| Projects in folders on disk | Chrome and Edge only (File System Access API) | Every system, in folders picked in the system's dialog |
| A server closed to the internet | Only through an SSH tunnel you keep open yourself | **Connect through SSH**, with your own `ssh` setup (below) |

Everything else is the same Studio: the app speaks the same protocol, and
the server cannot tell it from `urdr shell` or another client.

## Certificates

A certificate the system trusts (one from a public certificate authority,
or one you added to the system's store) is always accepted. Any other, such
as the one `urdr init --self-signed` makes, is trusted on first use, as SSH
does with host keys:

1. The first time, the app shows the certificate's SHA-256 fingerprint in a
   system dialog. Compare it with the server's before you click **Trust**:
   `openssl x509 -noout -fingerprint -sha256 -in tls/server.crt` in the
   server's data folder prints it.
2. The app remembers the fingerprint for that `host:port` and connects
   without asking from then on.
3. If the server ever presents another certificate, the app warns that it
   **changed**, which is what an attacker in the middle would cause, and
   connects only if you accept the new one.

The page cannot draw or answer the dialog: it is the system's, shown by the
app's Rust code. The accepted fingerprints are kept in
`trusted-certificates.json` in the app's settings folder (`~/Library/Application Support/org.urdr.studio`
on macOS, `%APPDATA%\org.urdr.studio` on Windows, `~/.config/org.urdr.studio`
on Linux); delete an entry there to forget it.

## Through SSH

An SSH tunnel is a private passage carried inside your SSH login: the app
logs in to the server with SSH and reaches Urdr from there, so Urdr can be
published on the server's own `localhost` and stay closed to the internet
([Reaching Studio and the shell](../guide/production.md#reaching-studio-and-the-shell)).
The app does this for you: switch on **Connect through SSH** in the
connect form and name the **SSH host**, such as `you@server` or a `Host`
from your `~/.ssh/config`. The address is then where Urdr is as that host
sees it, usually `localhost:7878`. The user and password are Urdr's, as
always. Saved servers keep their SSH host.

How it works, and what it never does:

- **Your own `ssh`.** The app runs the system's `ssh` program (OpenSSH
  8.4 or newer: built into macOS and Linux, and Windows 10 and 11 as the
  "OpenSSH Client" feature) as `ssh -W host:port`, once per connection
  (decisions ST-D32, ST-D34). Your `~/.ssh/config`, keys, jump hosts,
  security keys and `known_hosts` all apply, as in a terminal. No port is
  opened on your computer, and the SSH link ends with the connection.
- **Keys, never passwords.** The app neither asks for nor keeps any SSH
  secret (decision ST-D33). Use a key without a passphrase, or put yours in
  `ssh-agent` once: `ssh-add` (on macOS `ssh-add --apple-use-keychain`; on
  Windows, start the "OpenSSH Authentication Agent" service first). SSH
  password logins are switched off for these connections.
- **Host keys checked.** A host whose key is in `known_hosts` connects
  without asking. For an unknown one, a system dialog shows the key's
  fingerprint; compare it with the server's
  (`ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` there) before you
  click **Trust**, which adds it to `known_hosts` as `ssh` does. A host
  whose key **changed** is refused, with no way to accept it from the app:
  if you know the key was replaced, remove the old one with
  `ssh-keygen -R host` in a terminal.
- **Urdr's certificate still checked.** TLS runs inside the SSH link, and
  Urdr's certificate is trusted on first use as above, remembered as
  `localhost:7878 via you@server`, apart from any `localhost:7878` on your
  own computer.

`ssh` has no terminal in the app, so it asks its questions through an
"askpass" program: the app itself, which passes each question to the
running app over a loopback connection with a token only that `ssh`
knows. The app answers host-key questions with the dialog's answer and
refuses every request for a passphrase or password.

The start screen does not check whether servers behind SSH answer, since
each check would be an SSH login; they are listed as "through SSH".

## Folders

**Open folder…** on the Projects page opens the system's folder dialog. The
app then lets Studio read and write inside that folder, and nowhere else: a
path outside every picked folder, one that climbs out with `..`, or a link
that leads outside is refused. The picked folders are kept in
`folders.json` in the app's settings folder, so folder projects open again
after a restart. Studio never deletes a picked folder itself, and, as in the
browser, shows only XQuery, XPath, XML and XSLT files and refuses to move or
delete a folder that also holds other files. Files are written through a
temporary file and renamed into place, so a crash never leaves half a file.

Projects kept in the app, as in the browser, work as before.

## Schemas on the web

A document can name its schema by a web address, such as TEI's
`https://tei-c.org/Vault/P5/current/xml/tei/custom/schema/xsd/tei_all.xsd`.
Studio downloads it and checks the document in the app (decision
`offline-validation`). In a browser, Studio downloads it itself; the app's
window may contact nothing but the app, so there the app downloads it
(`src-tauri/src/download.rs`), and a site's CORS rules do not matter.

A download is kept small, since any page in the window could ask for
one: `https` only, also after a redirect (at most five); a `GET` with no
cookies or credentials; at most 64 MB, within 60 seconds; certificates
checked against the system's authorities, with no exceptions. It goes
through the proxy `HTTPS_PROXY` names, if any. Studio keeps what it
downloaded, so a schema is fetched once. A schema the app cannot reach,
such as one on a site that needs a login, is added to the project
instead.

## Previews

A stylesheet's HTML output is previewed with its styles, images and fonts
from the web, as in a browser, and none of its scripts run (decision
`preview-page`). The web view gives every page the app serves itself the
app's own policy, which blocks those, so the app serves Studio's preview
page on a scheme of its own, `urdr-preview`, under the page's own policy,
and the app's policy lets Studio frame that scheme and nothing else.

## Building

The app needs Rust, Node.js 22, and on Linux the web view's development
packages:

```sh
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libayatana-appindicator3-dev
```

Build the TypeScript client and Studio's schema validator first, as for
Studio (`clients/studio/README.md`), then:

```sh
cd clients/desktop
npm ci
npm run dev      # Studio's development server in the app's window
npm run build    # builds Studio (`npm run build:desktop`) and the installers
```

The installers are in `src-tauri/target/release/bundle`. The app's Rust code
is its own Cargo workspace, so `cargo build --workspace` at the top does not
build it; `cargo test` in `clients/desktop/src-tauri` runs its tests.

## Releases and signing

`.github/workflows/desktop.yml` checks the app on Linux for every pull
request that changes it, Studio or the TypeScript client (format, clippy,
tests and `cargo deny` with the repository's `deny.toml`). It builds the
installers for macOS (one universal app for Apple silicon and Intel),
Windows (`.msi` and `.exe`) and Linux (`.AppImage`, `.deb` and `.rpm`) when
a `v*` tag is pushed, or when started by hand from the Actions tab. They
are kept as the run's artifacts for 14 days. On a `v*` tag (a pushed tag,
or the run **Release** starts for the tag it makes), the workflow's last
job also attaches them to that tag's GitHub release, waiting up to an hour
for the release to exist, under plain names: `urdr-studio-VERSION-macos.dmg`,
`urdr-studio-VERSION-macos.app.tar.gz` (for signing),
`urdr-studio-VERSION-windows-x64-setup.exe`, `urdr-studio-VERSION-windows-x64.msi`,
`urdr-studio-VERSION-linux-x86_64.AppImage`, `urdr-studio-VERSION-linux-amd64.deb`
and `urdr-studio-VERSION-linux-x86_64.rpm`, and adds their lines to the
release's `SHA256SUMS`. A platform whose build failed is left out and the
run fails, so it is not missed.

To fix the desktop app of a release without a new version, start the
workflow by hand on the branch with the fix (usually `main`) and give it the
release's tag, for example `gh workflow run desktop.yml --ref main -f
tag=v0.5.0`. It builds the installers from that branch with the tag's
version inside the app, replaces them on the release (draft or published)
and updates their lines in `SHA256SUMS`. It makes no tag, bump or
changelog entry, and the release must exist already. The rebuilt app has the
same version number as the one it replaces, so nothing tells an installed
copy that it changed: install it again by hand. This run does not move the
tag; a rebuild of the database release does (`docs/releasing.md`, "Rebuilding
a release without a new version").

On Linux the app is called **Urdr Studio**, without the ð, and its
packages `urdr-studio` (`src-tauri/tauri.linux.conf.json`): RPM, and
Debian's rules, allow only plain letters, digits and a few signs in a
package name, and Tauri names the packages after the app. macOS and
Windows keep "Urðr Studio".

The builds are **not signed** for now (decision ST-D31):

- **macOS** builds are ad-hoc signed, which lets them run on Apple silicon,
  but macOS blocks a downloaded copy on first open. The user opens it once
  from **System Settings › Privacy & Security › Open Anyway**.
- **Windows** shows SmartScreen's "Windows protected your PC"; **More info ›
  Run anyway** opens it.
- **Linux** needs no signing.

### Signing on a Mac, until CI can

With a Developer ID Application certificate in your keychain, sign and
notarize the CI build of the macOS app (the `urdr-studio-VERSION-macos.app.tar.gz`
artifact) on your Mac:

```sh
# Once: keep the notarization login in the keychain.
xcrun notarytool store-credentials urdr-notary \
  --apple-id YOU@EXAMPLE.ORG --team-id TEAMID --password APP-SPECIFIC-PASSWORD

clients/desktop/scripts/sign-macos.sh urdr-studio-VERSION-macos.app.tar.gz
```

It signs the app with the hardened runtime, makes a `.dmg`, signs that,
sends it to Apple's notary service, staples the ticket and checks the
result with `spctl`. Notarization needs an Apple ID with an app-specific
password (appleid.apple.com › Sign-In and Security) or an App Store Connect
API key; the certificate alone is not enough. Upload the `.dmg` it writes to
the release in place of the unsigned one.

To sign the app and the `urdr` server binaries of a release in one go,
and upload them to it, use `scripts/sign-macos.sh TAG` instead
(`docs/releasing.md`, "Signing the macOS files").

### Signing in CI, later

Add these repository secrets and the macOS job signs and notarizes by
itself, with no change to the workflow:

| Secret | What |
| --- | --- |
| `APPLE_CERTIFICATE` | The Developer ID Application certificate and key, exported as `.p12`, in base64 (`base64 -i cert.p12`) |
| `APPLE_CERTIFICATE_PASSWORD` | The `.p12` file's password |
| `APPLE_SIGNING_IDENTITY` | Its name, such as `Developer ID Application: Name (TEAMID)` |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | For notarization: the Apple ID, an app-specific password and the team ID |
| or `APPLE_API_ISSUER`, `APPLE_API_KEY`, `APPLE_API_KEY_P8` | For notarization with an App Store Connect API key: the issuer ID, the key ID and the `.p8` file's text |

Windows signing (an Azure Trusted Signing account or a code signing
certificate) and auto-update are later steps of ST-15.

## Versions

`cargo xtask set-version` sets the app's version with the rest
(`clients/desktop/package.json`, `package-lock.json`, `src-tauri/Cargo.toml`
and `Cargo.lock`), so the app's version is the release's.
