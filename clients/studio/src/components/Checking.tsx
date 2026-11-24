// The words the login screen shows while Studio checks a kept login on
// reload (decision `login-tokens`): over the marbled ink, a line in the
// spirit of the old Norse poems that changes every few seconds. The login
// form slides in beside them once the check ends without a session, and
// the ink, which fills the window behind both, does not move.
import { useEffect, useState } from "react";

/** Lines after the old poems: the well Urðr, the Norns who keep it, the
 * ash it waters, Odin's ravens. Studio's own words, not quotations. */
export const CHECKING_LINES: readonly string[] = [
  "The Norns lean over the well of Urðr, reading what was written.",
  "Huginn flies to the server; Muninn remembers the way home.",
  "Water is drawn from the deep well and poured on the ash's roots.",
  "Over the trembling bridge, word goes out and comes back.",
  "What was laid down is not lost. The well keeps it.",
  "The threads are spun at the roots of the world tree. One is yours.",
  "A rune is cut, and the wood answers.",
  "Far below the branches, the old spring still runs.",
];

/** How long each line shows (ms). */
const LINE_MS = 4200;

export function CheckingWords() {
  const [at, setAt] = useState(() => Math.floor(Math.random() * CHECKING_LINES.length));
  useEffect(() => {
    const timer = setInterval(() => setAt((i) => (i + 1) % CHECKING_LINES.length), LINE_MS);
    return () => clearInterval(timer);
  }, []);
  return (
    <div className="checking-words" role="status" aria-label="Checking the connection">
      <span className="checking-what">Checking the connection</span>
      {/* Keyed, so each new line fades in. */}
      <p key={at} className="checking-line" aria-hidden="true">
        {CHECKING_LINES[at]}
      </p>
    </div>
  );
}
