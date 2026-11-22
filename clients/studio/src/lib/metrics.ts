// The server's metrics (decision `server-metrics`), read with `readMetrics`
// and shown on the Logs page to administrators. Reading them is not
// logged, so the page can poll; rates come from the difference between
// two reads.
import { useEffect, useRef, useState } from "react";
import type { Client, Durations, ServerMetrics } from "@urdr/client";
import { POLL } from "./serverlog";

/** The bound below which at least `share` (0 to 1) of the durations fell,
 * in ms; `Infinity` when they fell above every bound; `undefined` when
 * there are none. */
export function percentile(d: Durations, boundsMs: number[], share: number): number | undefined {
  const total = d.buckets.reduce((n, b) => n + b, 0);
  if (total === 0) return undefined;
  let seen = 0;
  for (let i = 0; i < d.buckets.length; i++) {
    seen += d.buckets[i] ?? 0;
    if (seen >= share * total) return boundsMs[i] ?? Infinity;
  }
  return Infinity;
}

/** Requests that ended per second between two reads, over every kind;
 * `undefined` on the first read or after the server restarted. */
export function perSecond(before: ServerMetrics | undefined, now: ServerMetrics): number | undefined {
  if (!before || now.uptimeMs < before.uptimeMs) return undefined;
  const seconds = (now.read.getTime() - before.read.getTime()) / 1000;
  if (seconds <= 0) return undefined;
  const count = (m: ServerMetrics) => m.requests.reduce((n, r) => n + r.count, 0) + m.http.count;
  return Math.max(0, count(now) - count(before)) / seconds;
}

/** The metrics, polled while `active`, with the request rate since the
 * read before. */
export function useMetrics(client: Client, active: boolean) {
  const [metrics, setMetrics] = useState<ServerMetrics>();
  const [rate, setRate] = useState<number>();
  const [error, setError] = useState<string>();
  const last = useRef<ServerMetrics>(undefined);

  useEffect(() => {
    if (!active) return;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      try {
        const m = await client.readMetrics();
        if (stopped) return;
        setRate(perSecond(last.current, m));
        last.current = m;
        setMetrics(m);
        setError(undefined);
      } catch (e) {
        if (!stopped) setError(e instanceof Error ? e.message : String(e));
      }
      if (!stopped) timer = setTimeout(() => void poll(), POLL);
    };
    void poll();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [client, active]);

  return { metrics, rate, error };
}
