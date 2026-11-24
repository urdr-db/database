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
  const since = new Date(m.read.getTime() - m.uptimeMs).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const total = all + m.http.count;
  const share = all ? (100 * failed) / all : 0;
  const largest = Math.max(1, ...requests.map((r) => r.count), m.http.count);
  const httpFailed = m.httpStatuses.filter((s) => s.status >= 400).reduce((n, s) => n + s.count, 0);
  const databases = [...m.databases].sort((a, b) => b.bytes - a.bytes);
  const biggest = Math.max(1, ...databases.map((d) => d.bytes));
  return (
    <div className="metrics">
      {error && (
        <div className="placeholder" role="alert">
          {error}
        </div>
      )}
      {/* Bento: the headline figures as tiles, the breakdowns as wider cards. */}
      <section className="bento" aria-label="Summary">
        <div className="tile wide">
          <span className="label">Requests</span>
          <span className="big">{count(total)}</span>
          <span className="sub">
            since the start{rate !== undefined && `, ${rate < 10 ? rate.toFixed(1) : Math.round(rate)} a second now`}
          </span>
        </div>
        <div className="tile">
          <span className="label">Failed</span>
          <span className="big">{all ? count(failed) : "none"}</span>
          {all > 0 && (
            <>
              <span className="meter" aria-hidden="true">
                <span style={{ width: `${Math.max(share, failed ? 1 : 0)}%` }} />
              </span>
              <span className="sub">{share.toFixed(1)} % of requests</span>
            </>
          )}
        </div>
        <div className="tile">
          <span className="label">Connections</span>
          <span className="sub">
            <span className="big">{count(open)}</span> open now
          </span>
          <span className="sub">{count(m.connections.reduce((n, c) => n + c.total, 0))} since the start</span>
        </div>
        <div className="tile">
          <span className="label">Server</span>
          <span className="big">{uptime(m.uptimeMs)}</span>
          <span className="sub">
            Urdr {m.serverVersion}, up since {since}
          </span>
        </div>
        <div className="tile">
          <span className="label">Disk</span>
          <span className="big">{bytes(disk)}</span>
          <span className="sub">
            in {m.databases.length} {m.databases.length === 1 ? "database" : "databases"}
          </span>
        </div>
        <div className="tile wide">
          <span className="label">Databases on disk</span>
          {databases.length === 0 ? (
            <span className="sub">No database yet.</span>
          ) : (
            <table className="bars" aria-label="Databases on disk">
              <tbody>
                {databases.map((d) => (
                  <tr key={d.database}>
                    <td className="name">{d.database}</td>
                    <td className="bar" aria-hidden="true">
                      <span style={{ width: `${(100 * d.bytes) / biggest}%` }} />
                    </td>
                    <td className="num">{bytes(d.bytes)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      </section>
      <section className="tile full">
        <h2 className="label">Requests by kind</h2>
      <table className="table metrics-table" aria-label="Requests by kind">
        <thead>
          <tr>
            <th>Request</th>
            <th className="bar">
              <span className="sr-only">Share</span>
            </th>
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
              <Bar total={r.count} failed={r.error} largest={largest} />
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
              <Bar total={m.http.count} failed={httpFailed} largest={largest} />
              <td className="num">{count(m.http.count)}</td>
              <td className={httpFailed ? "num failed" : "num"}>{count(httpFailed)}</td>
              <td className="num">0</td>
              <td className="num">{duration(m.http.totalMs / m.http.count)}</td>
              <td className="num">≤ {duration(percentile(m.http, m.bucketBoundsMs, 0.5))}</td>
              <td className="num">≤ {duration(percentile(m.http, m.bucketBoundsMs, 0.95))}</td>
            </tr>
          )}
        </tbody>
      </table>
      {requests.length === 0 && m.http.count === 0 && <div className="placeholder">No request has ended yet.</div>}
      </section>
      <p className="meta">
        Counted since the server started, read every few seconds. Prometheus can read the same figures when the server runs with <code>--metrics-listen</code>.
      </p>
    </div>
  );
}

/** A request kind's bar, as long as its share of the busiest kind: the
 * requests that succeeded, then those that failed, in the failure colour.
 * The Count and Failed columns beside it give the numbers. */
function Bar({ total, failed, largest }: { total: number; failed: number; largest: number }) {
  const ok = total - failed;
  return (
    <td className="bar" aria-hidden="true">
      <span className="stack" style={{ width: `${(100 * total) / largest}%` }}>
        {ok > 0 && <span className="ok" style={{ flexGrow: ok }} />}
        {failed > 0 && <span className="failed" style={{ flexGrow: failed }} />}
      </span>
    </td>
  );
}
