// Run by websocket.test.ts in a child process whose NODE_EXTRA_CA_CERTS
// trusts the test server's self-signed certificate: Node's built-in
// WebSocket has no option for that. Prints the results as JSON.
import { connectWebSocket, UrdrError } from "../src/index.js";

const url = process.env.URDR_WS_URL!;
const password = process.env.URDR_PASSWORD!;

const db = await connectWebSocket({ url, username: "admin", password });
const result = {
  user: db.user,
  mechanisms: db.welcome?.authMechanisms,
  values: await db.queryJson("(1, 2, 3)"),
  error: await db.query("1 +").then(
    () => null,
    (e: unknown) => (e instanceof UrdrError ? e.code : String(e)),
  ),
  wrongPassword: await connectWebSocket({ url, username: "admin", password: "not the password" }).then(
    () => null,
    (e: unknown) => (e instanceof UrdrError ? e.code : String(e)),
  ),
};
db.close();
console.log(JSON.stringify(result));
