// The installable offline app (work package ST-13 part 4, decisions
// `studio-projects`, ST-D22 and ST-D24): the same Studio, built with
// `vite build --mode app`. It opens projects and the editors without a
// login, keeps a copy of itself in the browser through a service worker,
// and can be installed as an app. A Studio served by a server is not
// this build and always asks for a login first.

/** Whether this is the offline app build. */
export const OFFLINE_APP = import.meta.env.MODE === "app";

/** Keeps a copy of the app in the browser, so it opens with no network.
 * A new version takes over the next time the app starts. */
export function keepOffline(): void {
  if (!OFFLINE_APP || !("serviceWorker" in navigator)) return;
  window.addEventListener("load", () => {
    navigator.serviceWorker.register("./sw.js").catch(() => {
      // Without it the app still works; it just needs the network to open.
    });
  });
}
