// Metrics: what the server has counted since it started (decision
// `server-metrics`), for administrators, on the Logs page beside the
// logs. Polled while shown; lib/metrics.ts reads them.
import type { Client, RequestMetrics } from "@urdr/client";
import { percentile, useMetrics } from "../lib/metrics";
import { requestAction } from "../lib/serverlog";

/** `12 ms`, `1.4 s`; `> 30 s` above every bucket. */
export function duration(ms: number | undefined): string {
  if (ms === undefined) return "";
  if (ms === Infinity) return "more";
  return ms < 1000 ? `${Math.round(ms * 10) / 10} ms` : `${(ms / 1000).toFixed(ms < 10_000 ? 2 : 1)} s`;
}

/** An uptime as `3 d 4 h`, `2 h 5 min` or `40 s`. */
export function uptime(ms: number): string {
  const s = Math.floor(ms / 1000);
  const [d, h, m] = [Math.floor(s / 86_400), Math.floor(s / 3600) % 24, Math.floor(s / 60) % 60];
  if (d > 0) return `${d} d ${h} h`;
  if (h > 0) return `${h} h ${m} min`;
  if (m > 0) return `${m} min ${s % 60} s`;
  return `${s} s`;
}

/** `2.1 MB`, in decimal units as disks are sold. */
export function bytes(n: number): string {
  const units = ["bytes", "kB", "MB", "GB", "TB"];
  let i = 0;
  let v = n;
  while (v >= 1000 && i < units.length - 1) {
    v /= 1000;
    i++;
  }
  return i === 0 ? `${n} bytes` : `${v.toFixed(v < 10 ? 1 : 0)} ${units[i]}`;
}

const count = (n: number) => n.toLocaleString();

/** What the request was, in Studio's words, as the server log shows it. */
const action = (r: RequestMetrics) => requestAction({ request: r.request, explain: false } as Parameters<typeof requestAction>[0]);

export function Metrics({ client }: { client: Client }) {
  const { metrics: m, rate, error } = useMetrics(client, true);
  if (!m) {
    return error ? (
      <div className="placeholder" role="alert">
        {error}
      </div>
    ) : (
      <div className="placeholder">Reading the server's metrics…</div>
    );
  }
  const requests = [...m.requests].sort((a, b) => b.count - a.count);
  const all = requests.reduce((n, r) => n + r.count, 0);
  const failed = requests.reduce((n, r) => n + r.error, 0);
  const open = m.connections.reduce((n, c) => n + c.open, 0);
  const disk = m.databases.reduce((n, d) => n + d.bytes, 0);
  const summary: [string, string][] = [
    ["Server", `Urdr ${m.serverVersion}, up ${uptime(m.uptimeMs)}`],
    ["Connections", `${count(open)} open now, ${count(m.connections.reduce((n, c) => n + c.total, 0))} since the start`],
    ["Requests", `${count(all + m.http.count)} since the start${rate !== undefined ? `, ${rate < 10 ? rate.toFixed(1) : Math.round(rate)} a second now` : ""}`],
    ["Failed", all ? `${count(failed)} (${((100 * failed) / all).toFixed(1)} %)` : "none"],
    ["Disk", `${bytes(disk)} in ${m.databases.length} ${m.databases.length === 1 ? "database" : "databases"}`],
  ];
  return (
    <div className="metrics">
      {error && (
        <div className="placeholder" role="alert">
          {error}
        </div>
      )}
      <dl className="metrics-summary" aria-label="Summary">
        {summary.map(([k, v]) => (
          <div key={k}>
            <dt>{k}</dt>
            <dd>{v}</dd>
          </div>
        ))}
      </dl>
      <h2 className="metrics-title">Requests by kind</h2>
      <table className="table metrics-table" aria-label="Requests by kind">
        <thead>
          <tr>
            <th>Request</th>
            <th className="num">Count</th>
            <th className="num">Failed</th>
            <th className="num">Cancelled</th>
            <th className="num">Average</th>
            <th className="num" title="Half of the requests took at most this long">
              Median
            </th>
            <th className="num" title="95 in 100 requests took at most this long">
              95th percentile
            </th>
          </tr>
        </thead>
        <tbody>
          {requests.map((r) => (
            <tr key={r.request}>
              <td>{action(r)}</td>
              <td className="num">{count(r.count)}</td>
              <td className={r.error ? "num failed" : "num"}>{count(r.error)}</td>
              <td className="num">{count(r.cancelled + r.disconnected)}</td>
              <td className="num">{r.count ? duration(r.totalMs / r.count) : ""}</td>
              <td className="num">≤ {duration(percentile(r, m.bucketBoundsMs, 0.5))}</td>
              <td className="num">≤ {duration(percentile(r, m.bucketBoundsMs, 0.95))}</td>
            </tr>
          ))}
          {m.http.count > 0 && (
            <tr>
              <td>HTTP API</td>
              <td className="num">{count(m.http.count)}</td>
              <td className="num">{count(m.httpStatuses.filter((s) => s.status >= 400).reduce((n, s) => n + s.count, 0))}</td>
              <td className="num">0</td>
              <td className="num">{duration(m.http.totalMs / m.http.count)}</td>
              <td className="num">≤ {duration(percentile(m.http, m.bucketBoundsMs, 0.5))}</td>
              <td className="num">≤ {duration(percentile(m.http, m.bucketBoundsMs, 0.95))}</td>
            </tr>
          )}
        </tbody>
      </table>
      {requests.length === 0 && m.http.count === 0 && <div className="placeholder">No request has ended yet.</div>}
      <h2 className="metrics-title">Databases on disk</h2>
      <table className="table metrics-table" aria-label="Databases on disk">
        <thead>
          <tr>
            <th>Database</th>
            <th className="num">Size</th>
          </tr>
        </thead>
        <tbody>
          {[...m.databases]
            .sort((a, b) => b.bytes - a.bytes)
            .map((d) => (
              <tr key={d.database}>
                <td>{d.database}</td>
                <td className="num">{bytes(d.bytes)}</td>
              </tr>
            ))}
        </tbody>
      </table>
      {m.databases.length === 0 && <div className="placeholder">No database yet.</div>}
      <p className="meta">
        Counted since the server started, read every few seconds. Prometheus can read the same figures when the server runs with <code>--metrics-listen</code>.
      </p>
    </div>
  );
}
