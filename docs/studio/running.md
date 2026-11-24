# Running Urðr Studio

Urðr Studio is the web app for trying XQuery and XPath and administering an Urdr server. The server serves it at `https://HOST:7878/studio/`, on the same port as everything else, when it is started with `--studio DIR` (work package ST-05, decision `studio-serving`). Studio talks to the server over WebSocket and logs in with a user's password, like any other client.

## On this machine, with Docker

The compose file in the repository runs the server with Studio, published on this machine's loopback address only:

```sh
URDR_ADMIN_PASSWORD='a long passphrase' docker compose up -d
```

Then open <https://localhost:7878/studio/> and log in as `admin` with that password.

- **The certificate.** The first start makes a self-signed certificate for `localhost`. The browser warns about it once; accept it for `localhost:7878`. To trust it instead, copy it out with `docker compose cp urdr:/data/tls/server.crt .` and add it to the system's or browser's trusted certificates.
- **The password.** Without `URDR_ADMIN_PASSWORD`, the first start makes a random password; `docker compose cp init:/data/security/initial-admin-password .` copies it out. Change it once logged in, and delete the copy. The variable matters only on the first start.
- **Only this machine.** The port is published as `127.0.0.1:7878`, so other machines cannot connect at all. TLS and login are always on; there is no setting to turn either off.
- **Data.** Everything lives in the `urdr-data` volume. `docker compose down` keeps it; `docker compose down --volumes` deletes it.
- **Another version.** `URDR_IMAGE=ghcr.io/silencesys/urdr:VERSION docker compose up -d` runs that release. To run your own build, build the image as in `docs/server.md` ("Docker") and set `URDR_IMAGE=urdr`.

## Studio on a built server image

To try a change to Studio inside the server's Docker image, there is no need to build the server. `Dockerfile.studio` builds Studio from the checkout and puts it on top of a server image that already exists, replacing the Studio inside (decision `studio-docker-layer`):

```sh
docker build -f Dockerfile.studio -t urdr-studio .
URDR_IMAGE=urdr-studio URDR_ADMIN_PASSWORD='a long passphrase' docker compose up -d
```

- **Fast.** It needs Node only, no Rust. The packages are installed in a layer of their own and npm's cache is kept between builds, so after the first build a change to Studio's code rebuilds in seconds.
- **The server is the base image's.** By default that is `ghcr.io/silencesys/urdr:latest`, not the server in your checkout, so a Studio change that needs a newer server does not work on it. Pick another base with two build arguments: `URDR_TAG` for any published version, also one never tagged `latest` such as a release candidate (`--build-arg URDR_TAG=0.3.2-rc.1`), and `URDR_BASE` for another image (`--build-arg URDR_BASE=urdr` for one built from the checkout with the main `Dockerfile`).
- **Logging in.** The GHCR package is private: first `docker login ghcr.io -u USER` with a personal access token that may read packages (`read:packages`).
- **In GitHub Actions.** The "Studio image" workflow does the same build without your machine: run it by hand from the Actions tab, give the tag (and, if you like, another image), and download the image it keeps for a day, then `gunzip -c urdr-studio-image.tar.gz | docker load`. It also runs on every pull request that changes Studio, onto `latest`.
- **The schema validator** goes in only if it was built beforehand (`cargo xtask build-wasm clients/studio/src/validator/pkg`); without it the build says so, and that Studio does not check project files against their schemas.
- **Not a release.** The build skips the type check and the offline app; CI checks those. Files of the base image's Studio that the new build no longer has stay in the image, unused.

To work on Studio's look with no Docker and no server at all, use design mode (`npm run design`, see `clients/studio/README.md`).

## Without Docker

Each release attaches `urdr-studio-VERSION.zip`. Unpack it and name the folder:

```sh
urdr serve --data-dir ./urdr-data --studio ./urdr-studio-VERSION
```

From a checkout, `npm run build` in `clients/studio` makes the same folder in `clients/studio/dist`. The server reads the files when it starts, so restart it after replacing them. In `urdr.toml` the setting is `dir` under `[studio]`.

## The offline app

The offline app is Studio without a server: it opens projects and the editors with no login, and logs in to any server when you want to run something (see "The offline app" in the user guide). Each release attaches it as `urdr-studio-app-VERSION.zip`; from a checkout, `npm run build` in `clients/studio` writes it to `clients/studio/dist-app`.

It is a set of static files, so any web server can publish it. Two things matter:

- **HTTPS.** Browsers install an app, and let it keep a copy of itself for use with no network, only from an `https://` address (or `http://localhost`). Unpacking the zip and opening `index.html` from disk does not work.
- **Its address on each server.** Every server it logs in to must list the address it is published at as an origin (below), such as `--allow-origin https://studio.example.org`.

To try it on your own machine, serve the folder on localhost, for example `npx serve urdr-studio-app-VERSION` or `python3 -m http.server -d urdr-studio-app-VERSION 8080`, and start the server with `--allow-origin http://localhost:8080`.

## Opening it to a network

If only a few administrators need Studio on a remote server, you may not need to open the port at all: an SSH tunnel reaches a server whose port is closed to the internet ([Reaching Studio and the shell](../guide/production.md#reaching-studio-and-the-shell)).

Studio is safe to open to other machines only as far as the server is. Before you do:

1. **Use a real certificate** for the name people will type, such as `urdr.example.org`, and pass it with `--cert` and `--key` (or `cert` and `key` in `urdr.toml`). A self-signed certificate teaches people to click through warnings, which is how a man in the middle gets in. For a self-signed certificate on a private network, make it for that name with `urdr init --self-signed --hostname urdr.example.org` and give people `server.crt` to trust. [Running a server in production](../guide/production.md#a-certificate-browsers-trust) shows how to get one from Let's Encrypt or your university.
2. **Use strong passwords**, and give each person their own user with only the grants they need (`docs/security/permissions.md`). Studio shows each user only the actions they may take, but the server checks every request whatever the page shows.
3. **Publish the port** on the network: in `docker-compose.yml`, change `"127.0.0.1:7878:7878"` to `"7878:7878"`, or run `urdr serve` with `--listen 0.0.0.0:7878`. Allow the port in the firewall only from the networks that need it.
4. **Keep it on HTTPS end to end.** The server speaks only TLS. A reverse proxy in front of it must pass WebSocket upgrades on `/ratatoskr` through and connect to the server over TLS too.

### Origins

A web page may open a WebSocket to the server only from the server's own origin, `https://` followed by the address in the browser's location bar (decision `websocket-origin`). Studio served by the server is on that origin, so it needs nothing more. A page from anywhere else gets `403 Forbidden`; this keeps other sites' pages from trying passwords from a visitor's browser, or from reaching a server that only that browser can reach.

List an origin only to serve Studio from somewhere else that you control:

```sh
# Studio's development server
urdr serve --data-dir ./urdr-data --allow-origin http://localhost:5173
```

```toml
[websocket]
origins = ["https://studio.example.org"]
```

The offline app ("The offline app" above) is such a page: list the address it is installed from, such as `https://studio.example.org`, on each server it logs in to. The desktop app (`docs/studio/desktop.md`) connects as `urdr shell` does, sends no origin and needs no entry here.

An origin is `scheme://host[:port]`, with no path. Behind a reverse proxy that rewrites the `Host` header, list the address people type, such as `https://urdr.example.org`, since the server's own origin is taken from `Host`. Programs that are not browser pages, such as the shell and the clients, send no origin and are not affected.
