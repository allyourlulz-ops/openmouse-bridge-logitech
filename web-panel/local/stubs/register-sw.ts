// The local panel is served by OpenMouse Bridge and updates with it, so it
// installs no service worker (a cached copy could outlive a Bridge update).
// It also removes one a previous build might have left on this origin.
export function registerServiceWorker(): void {
  if (!("serviceWorker" in navigator)) return;
  void navigator.serviceWorker.getRegistrations?.().then((registrations) => {
    for (const registration of registrations) void registration.unregister();
  }).catch(() => undefined);
}
