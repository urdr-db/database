import { useState } from "react";
import { Icon } from "./components/Icon";
import { Mark } from "./components/Mark";
import { nextTheme, useTheme } from "./lib/theme";
import type { Session } from "./lib/session";
import { Connect } from "./screens/Connect";
import { Workbench } from "./screens/Workbench";

const THEME_ICON = { system: "monitor", light: "sun", dark: "moon" } as const;
const THEME_NAME = { system: "System", light: "Light", dark: "Dark" } as const;

export function App() {
  const [theme, setTheme] = useTheme();
  const [session, setSession] = useState<Session>();
  const [connected, setConnected] = useState(true);
  const [status, setStatus] = useState("Ready");
  const [cursor, setCursor] = useState("Ln 1, Col 1");

  const themeButton = (
    <button
      type="button"
      className="item"
      aria-label={`Theme: ${THEME_NAME[theme]}`}
      title={`Theme: ${THEME_NAME[theme]}`}
      onClick={() => setTheme(nextTheme(theme))}
    >
      <Icon name={THEME_ICON[theme]} size={18} />
    </button>
  );

  if (!session) {
    return (
      <Connect
        onConnected={(s) => {
          setSession(s);
          setConnected(true);
          setStatus("Ready");
        }}
      />
    );
  }

  const leave = () => {
    session.client.close();
    setSession(undefined);
  };

  return (
    <div className="window">
      <header className="titlebar">
        <span className="side">
          <span className="server">{session.name}</span>
          {session.name !== session.address && <span>{session.address}</span>}
        </span>
        <span className="side">
          <span className="avatar" title={session.user} aria-label={`Signed in as ${session.user}`}>
            {session.user.slice(0, 2)}
          </span>
          <button type="button" className="btn ghost icon" aria-label="Disconnect" title="Disconnect" onClick={leave}>
            <Icon name="logout" />
          </button>
        </span>
      </header>
      <div className="body">
        <nav className="rail" aria-label="Main">
          <button type="button" className="mark" aria-label="Switch server" title="Switch server" onClick={leave}>
            <Mark size={20} />
          </button>
          <button type="button" className="item" aria-label="Query" title="Query" aria-current="page">
            <Icon name="query" size={18} />
          </button>
          <span className="bottom">{themeButton}</span>
        </nav>
        <Workbench
          client={session.client}
          onStatus={setStatus}
          onCursor={setCursor}
          onDisconnected={() => setConnected(false)}
        />
      </div>
      <footer className="statusline">
        <span className={connected ? "dot" : "dot off"} aria-hidden="true" />
        <span className="first">{connected ? "Connected" : "Disconnected"}</span>
        <span>
          {session.name} · {session.user}
        </span>
        <span role="status">{status}</span>
        <span className="right">XQuery 3.1</span>
        <span>{cursor}</span>
      </footer>
    </div>
  );
}
