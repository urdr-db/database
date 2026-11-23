// Runs the login screen's particle simulation (`sim.ts`) off the main
// thread, so typing on the login form never waits for it.
//
// The page asks for one step at a time and hands over a buffer to fill; the
// worker steps, fills it and hands it back with how long the step took.
// One request is in flight at a time, so a slow machine simply gets fewer
// steps rather than a growing queue.
import { Sim, type Params } from "./sim";

export type Request =
  | { type: "init"; count: number; seed: number; params?: Partial<Params>; capacity?: number }
  | { type: "step"; dt: number; buffer: Float32Array }
  | { type: "kick"; x: number; y: number }
  | { type: "stir"; x: number; y: number; mx: number; my: number }
  | { type: "target"; count: number }
  | { type: "params"; params: Partial<Params> };

export interface Frame {
  type: "frame";
  buffer: Float32Array;
  count: number;
  stepMs: number;
  stirred: number;
}

interface Scope {
  onmessage: ((e: MessageEvent<Request>) => void) | null;
  postMessage(message: Frame, transfer: Transferable[]): void;
}
const scope = self as unknown as Scope;

let sim: Sim | null = null;

scope.onmessage = ({ data }) => {
  switch (data.type) {
    case "init":
      sim = new Sim(data.count, undefined, data.seed, data.capacity);
      if (data.params) sim.setParams(data.params);
      return;
    case "step": {
      if (!sim) return;
      const t0 = performance.now();
      sim.step(Math.min(0.1, Math.max(0, data.dt)));
      const count = sim.write(data.buffer);
      const stepMs = performance.now() - t0;
      scope.postMessage({ type: "frame", buffer: data.buffer, count, stepMs, stirred: sim.stirred() }, [data.buffer.buffer]);
      return;
    }
    case "kick":
      sim?.kickAt(data.x, data.y);
      return;
    case "stir":
      sim?.stirAt(data.x, data.y, data.mx, data.my);
      return;
    case "target":
      sim?.setTarget(data.count);
      return;
    case "params":
      sim?.setParams(data.params);
      return;
  }
};
