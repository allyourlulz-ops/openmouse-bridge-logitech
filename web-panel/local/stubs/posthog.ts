// The local panel (served by OpenMouse Bridge, Logitech build) has no
// analytics. This module replaces posthog-js in that build so no analytics
// code or host ships at all; every call is a no-op.
const noop = (): undefined => undefined;
const client = new Proxy({} as Record<string, unknown>, {
  get: (_target, property) => (property === "has_opted_out_capturing" ? () => true : noop),
});
export default client;
