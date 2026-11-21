import { useState, type FormEvent } from "react";
import { Icon } from "../components/Icon";
import { Marble } from "../components/Marble";
import lockup from "../assets/urdr-lockup-dark.svg";
import {
  defaultAddress,
  forgetServer,
  loadServers,
  rememberServer,
  serverPage,
  type SavedServer,
} from "../lib/servers";
import { describeError, openSession, type Session } from "../lib/session";

type Notice = { kind: "error" | "ok"; text: string; cert?: string } | undefined;

export function Connect({ onConnected }: { onConnected: (s: Session) => void }) {
  const [servers, setServers] = useState<SavedServer[]>(loadServers);
  const first = servers[0];
  const [address, setAddress] = useState(first?.address ?? defaultAddress());
  const [user, setUser] = useState(first?.user ?? "admin");
  const [name, setName] = useState(first?.name ?? "");
  const [password, setPassword] = useState(first?.password ?? "");
  const [remember, setRemember] = useState(!!first?.password);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<Notice>();

  const pick = (s: SavedServer) => {
    setAddress(s.address);
    setUser(s.user);
    setName(s.name);
    setPassword(s.password ?? "");
    setRemember(!!s.password);
    setNotice(undefined);
  };

  const attempt = async (test: boolean) => {
    setBusy(true);
    setNotice(undefined);
    const label = name.trim() || address.trim();
    try {
      const s = await openSession(label, address, user, password);
      if (test) {
        const version = s.client.welcome?.serverVersion;
        s.client.close();
        setNotice({ kind: "ok", text: `Connected to urdr${version ? " " + version : ""} as ${user}.` });
      } else {
        setServers(rememberServer({ name: label, address: address.trim(), user, password: remember ? password : undefined }));
        onConnected(s);
      }
    } catch (e) {
      const text = describeError(e);
      // A browser refuses a certificate it does not trust without saying so;
      // the WebSocket just fails to open.
      const cert = /cannot open WebSocket/.test(text) ? serverPage(address) : undefined;
      setNotice({ kind: "error", text, cert });
    } finally {
      setBusy(false);
    }
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    void attempt(false);
  };

  return (
    <div className="connect">
      <section className="hero" aria-label="Urðr">
        <Marble />
        <div className="brand">Urðr Studio</div>
        <div className="words">
          <img src={lockup} alt="Urðr" width={250} height={96} />
          <span className="tagline">Ask your documents anything.</span>
          <span className="ribbon">XQuery 3.1 · XPath 3.1 · Full text</span>
        </div>
      </section>
      <main>
        <form onSubmit={submit} aria-label="Connect to a server">
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <h1>Connect to a server</h1>
            <span className="sub">Over TLS, with the Ratatoskr protocol.</span>
          </div>
          <label className="field">
            <span>
              Address <span className="hint">host or host:port</span>
            </span>
            <input className="input mono" value={address} onChange={(e) => setAddress(e.target.value)} required spellCheck={false} autoCapitalize="off" />
          </label>
          <div className="pair">
            <label className="field">
              <span>User</span>
              <input className="input" value={user} onChange={(e) => setUser(e.target.value)} required autoComplete="username" autoCapitalize="off" />
            </label>
            <label className="field">
              <span>Name</span>
              <input className="input" value={name} onChange={(e) => setName(e.target.value)} placeholder="Optional" />
            </label>
          </div>
          <label className="field">
            <span>Password</span>
            <input className="input" type="password" value={password} onChange={(e) => setPassword(e.target.value)} required autoComplete="current-password" />
          </label>
          <label className="check">
            <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
            Remember password in this browser
          </label>
          {notice && (
            <div className={`notice ${notice.kind}`} role={notice.kind === "error" ? "alert" : "status"}>
              {notice.text}
              {notice.cert && (
                <>
                  {" "}
                  If the server uses a self-signed certificate, open{" "}
                  <a href={notice.cert} target="_blank" rel="noreferrer">
                    {notice.cert}
                  </a>{" "}
                  once and accept it, then try again.
                </>
              )}
            </div>
          )}
          <div className="actions">
            <button type="button" className="btn form" disabled={busy} onClick={() => void attempt(true)}>
              Test
            </button>
            <button type="submit" className="btn form primary" disabled={busy}>
              {busy ? "Connecting…" : "Connect"}
            </button>
          </div>
          {servers.length > 0 && (
            <>
              <div className="rule" />
              <div className="label">Saved servers</div>
              <div className="saved">
                {servers.map((s, i) => (
                  <div key={`${s.user}@${s.address}`} style={{ display: "flex", alignItems: "center" }}>
                    <button type="button" className="saved-row" onClick={() => pick(s)}>
                      <Icon name="server" />
                      <span className="who">
                        <span>{s.name}</span>
                        <span>
                          {s.user} · {s.address}
                        </span>
                      </span>
                      {i === 0 && <span className="last">Last used</span>}
                    </button>
                    <button
                      type="button"
                      className="btn ghost icon"
                      aria-label={`Forget ${s.name}`}
                      title="Forget"
                      onClick={() => setServers(forgetServer(s))}
                    >
                      <Icon name="x" size={14} />
                    </button>
                  </div>
                ))}
              </div>
            </>
          )}
        </form>
      </main>
    </div>
  );
}
