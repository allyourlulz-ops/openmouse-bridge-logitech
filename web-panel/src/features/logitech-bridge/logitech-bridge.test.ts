import assert from "node:assert/strict";
import { afterEach, beforeEach, test } from "node:test";

import {
  augmentBridgeDevices,
  configureLogitechBridge,
  dpiOptionsFor,
  isCovered,
  isLogitechBridgeDevice,
  listLogitechDevices,
  logitechDiagnosticsUrl,
  LogitechBridgeClient,
  LogitechBridgeDevice,
  logitechBridgeImageFor,
  type LogitechBridgeDeviceInfo,
  resetLogitechBridgeDevices,
  statusFromInfo,
} from "./logitech-bridge.ts";

const BASE = "http://bridge.test";

function mx(overrides: Partial<LogitechBridgeDeviceInfo> = {}): LogitechBridgeDeviceInfo {
  return {
    id: "Logitech:12345678",
    name: "Logitech MX Master 3",
    kind: "mouse",
    pointer: true,
    vendorId: 0x046d,
    productId: 0x4082,
    modelId: "0b023",
    productIds: ["b023", "4082"],
    connection: "receiver",
    receiver: { name: "Unifying Receiver", productId: "c52b", slot: 1 },
    protocol: "hidpp20",
    online: true,
    battery: { percent: 85, charging: false },
    dpi: { current: 1000, ranges: [{ min: 200, max: 8000, step: 50 }], values: [], min: 200, max: 8000, writable: true },
    reportRate: { current: 1000, options: [125, 250, 500, 1000], writable: true },
    switchMode: null,
    imageUrl: "/v1/logitech/devices/Logitech%3A12345678/image",
    checkedAt: 1,
    ...overrides,
  };
}

const keyboard: LogitechBridgeDeviceInfo = mx({
  id: "Logitech:K520",
  name: "Logitech K520",
  kind: "keyboard",
  pointer: false,
  productId: 0x2011,
  dpi: null,
  reportRate: null,
  imageUrl: "/v1/logitech/devices/Logitech%3AK520/image",
});

interface Call {
  method: string;
  url: string;
  body: unknown;
}

/** A Bridge that serves the given devices and applies DPI and rate writes. */
function mockBridge(
  devices: LogitechBridgeDeviceInfo[],
  options: { failList?: number; list?: () => Record<string, unknown> } = {},
) {
  const calls: Call[] = [];
  const state = new Map(devices.map((device) => [device.id, structuredClone(device)]));
  const reply = (status: number, body: unknown) =>
    new Response(typeof body === "string" ? body : JSON.stringify(body), {
      status,
      headers: { "Content-Type": "application/json" },
    });
  const fetch = async (input: string, init: RequestInit = {}): Promise<Response> => {
    const method = init.method ?? "GET";
    const body = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
    calls.push({ method, url: input, body });
    const url = new URL(input);
    assert.equal(url.origin, BASE);
    if (url.pathname === "/v1/logitech/devices") {
      if (options.failList) return reply(options.failList, "no");
      if (options.list) return reply(200, options.list());
      return reply(200, {
        enabled: true,
        devices: [...state.values()],
        coveredProducts: [{ vendorId: 0x046d, productId: 0xc52b }],
      });
    }
    const match = url.pathname.match(/^\/v1\/logitech\/devices\/([^/]+)(?:\/(dpi|report-rate))?$/);
    if (!match) return reply(404, "not found");
    const id = decodeURIComponent(match[1]!);
    const device = state.get(id);
    if (!device) return reply(404, `no Logitech device ${id} is listed`);
    if (match[2] === "dpi") {
      assert.equal(method, "PUT");
      const dpi = (body as { dpi: number }).dpi;
      if (dpi % 50 !== 0) return reply(422, `${dpi} DPI is not one this sensor supports`);
      device.dpi!.current = dpi;
    } else if (match[2] === "report-rate") {
      assert.equal(method, "PUT");
      device.reportRate!.current = (body as { hz: number }).hz;
    }
    return reply(200, device);
  };
  return { calls, fetch, state };
}

beforeEach(() => resetLogitechBridgeDevices());
afterEach(() => resetLogitechBridgeDevices());

function hidDevice(vendorId: number, productId: number, productName: string): HIDDevice {
  return { vendorId, productId, productName, collections: [] } as unknown as HIDDevice;
}

test("Bridge's Logitech devices join the HID list, and the nodes they use leave it", async () => {
  const bridge = mockBridge([mx(), keyboard]);
  configureLogitechBridge({ baseUrl: BASE, fetch: bridge.fetch });
  const receiver = hidDevice(0x046d, 0xc52b, "USB Receiver");
  const razer = hidDevice(0x1532, 0x00b6, "Razer DeathAdder V3");
  const first = await augmentBridgeDevices([receiver, razer]);
  assert.equal(first.devices.length, 2, "the receiver is Bridge's, the keyboard has no mouse page");
  assert.equal(first.devices[0], razer);
  const native = first.devices[1]!;
  assert.ok(isLogitechBridgeDevice(native));
  assert.equal(native.vendorId, 0x046d);
  assert.equal(native.productId, 0x4082);
  assert.equal(native.productName, "Logitech MX Master 3");
  assert.equal((native as unknown as { openMouseTransport: string }).openMouseTransport, "bridge");
  assert.equal((native as unknown as { key: string }).key, "logitech-native:Logitech:12345678");
  assert.deepEqual(first.added, [native]);
  assert.equal(
    logitechBridgeImageFor("Logitech MX Master 3"),
    `${BASE}/v1/logitech/devices/Logitech%3A12345678/image`,
  );

  // The same object on the next listing, and it leaves when Bridge drops it.
  const second = await augmentBridgeDevices([razer]);
  assert.equal(second.devices[1], native);
  assert.deepEqual(second.added, []);
  bridge.state.delete("Logitech:12345678");
  await new Promise((resolve) => setTimeout(resolve, 1_600));
  const third = await augmentBridgeDevices([razer]);
  assert.deepEqual(third.devices, [razer]);
  assert.deepEqual(third.removed, [native]);
});

test("an older Bridge without the endpoint leaves the HID list alone", async () => {
  const bridge = mockBridge([], { failList: 404 });
  configureLogitechBridge({ baseUrl: BASE, fetch: bridge.fetch });
  const receiver = hidDevice(0x046d, 0xc52b, "USB Receiver");
  const result = await augmentBridgeDevices([receiver]);
  assert.deepEqual(result, { devices: [receiver], added: [], removed: [] });
});

test("a Logitech receiver stays Bridge's even when Bridge has found nothing behind it", async () => {
  // The M220 case: Bridge's list is empty, and its receiver must still never
  // reach the panel's own Logitech (or any generic) driver.
  const bridge = mockBridge([], {
    list: () => ({
      enabled: true,
      devices: [],
      coveredProducts: [{ vendorId: 0x046d, productId: 0xc534 }, { vendorId: 0x046d, productId: 0xc52f }],
      coveredRanges: [{ vendorId: 0x046d, productIdMin: 0xc500, productIdMax: 0xc5ff }],
    }),
  });
  configureLogitechBridge({ baseUrl: BASE, fetch: bridge.fetch });
  const nano = hidDevice(0x046d, 0xc534, "USB Receiver");
  const unlisted = hidDevice(0x046d, 0xc5aa, "USB Receiver");
  const wired = hidDevice(0x046d, 0xc08b, "G502 HERO");
  const razer = hidDevice(0x1532, 0x00b6, "Razer DeathAdder V3");
  const result = await augmentBridgeDevices([nano, unlisted, wired, razer]);
  assert.deepEqual(result.devices, [wired, razer]);
  assert.ok(isCovered(nano) && isCovered(unlisted));
  assert.ok(!isCovered(wired) && !isCovered(razer));
});

test("while Bridge's list cannot be read, receivers stay out and a handed-out one is withdrawn", async () => {
  let fail = false;
  const bridge = mockBridge([], {
    list: () => ({ enabled: false, devices: [], coveredProducts: [] }),
  });
  const failing = async (input: string, init?: RequestInit): Promise<Response> => {
    if (fail) return new Response("busy", { status: 503 });
    return bridge.fetch(input, init);
  };
  configureLogitechBridge({ baseUrl: BASE, fetch: failing });
  const nano = hidDevice(0x046d, 0xc534, "USB Receiver");
  // The native driver is off: the panel's own Logitech driver keeps the receiver.
  const off = await augmentBridgeDevices([nano]);
  assert.deepEqual(off.devices, [nano]);

  // A fresh panel whose first list fails falls back to Bridge's receiver range.
  resetLogitechBridgeDevices();
  configureLogitechBridge({ baseUrl: BASE, fetch: failing });
  fail = true;
  const busy = await augmentBridgeDevices([nano]);
  assert.deepEqual(busy.devices, []);

  // A receiver handed out earlier is reported removed once Bridge covers it.
  resetLogitechBridgeDevices();
  fail = false;
  configureLogitechBridge({ baseUrl: BASE, fetch: failing });
  assert.deepEqual((await augmentBridgeDevices([nano])).devices, [nano]);
  const covering = mockBridge([], {
    list: () => ({ enabled: true, devices: [], coveredProducts: [{ vendorId: 0x046d, productId: 0xc534 }] }),
  });
  configureLogitechBridge({ baseUrl: BASE, fetch: covering.fetch });
  const withdrawn = await augmentBridgeDevices([nano]);
  assert.deepEqual(withdrawn.devices, []);
  assert.deepEqual(withdrawn.removed, [nano]);
});

test("the diagnostics link points at Bridge's read-only endpoint", () => {
  configureLogitechBridge({ baseUrl: `${BASE}/` });
  assert.equal(logitechDiagnosticsUrl(), `${BASE}/v1/logitech/diagnostics`);
});

test("the client reads status and writes DPI and report rate through Bridge", async () => {
  const bridge = mockBridge([mx()]);
  configureLogitechBridge({ baseUrl: BASE, fetch: bridge.fetch });
  const device = new LogitechBridgeDevice(mx());
  const client = new LogitechBridgeClient(device);
  assert.ok(LogitechBridgeClient.isSupported(device));
  assert.equal(client.deviceBrand(), "Logitech");

  await client.open();
  const status = await client.readStatus();
  assert.equal(status.brand, "Logitech");
  assert.equal(status.name, "Logitech MX Master 3");
  assert.equal(status.dpi, 1000);
  assert.equal(status.pollingRateHz, 1000);
  assert.deepEqual(status.supportedPollingRates, [125, 250, 500, 1000]);
  assert.equal(status.batteryPercent, 85);
  assert.equal(status.batteryState, "Discharging");
  assert.equal(status.connectionType, "Wireless");
  assert.equal(status.connectionDetail, "Unifying Receiver");
  assert.equal(status.modelId, "0b023");
  assert.equal(status.ui?.settingsReady, true);
  assert.equal(status.ui?.pollingReadOnly, false);
  assert.deepEqual(bridge.calls.at(-1), {
    method: "GET",
    url: `${BASE}/v1/logitech/devices/Logitech%3A12345678`,
    body: undefined,
  });

  const options = client.getDpiOptions();
  assert.equal(options[0], 200);
  assert.equal(options.at(-1), 8000);
  assert.equal(options.length, (8000 - 200) / 50 + 1);

  assert.equal(await client.setDpi(1600), 1600);
  assert.deepEqual(bridge.calls.at(-1), {
    method: "PUT",
    url: `${BASE}/v1/logitech/devices/Logitech%3A12345678/dpi`,
    body: { dpi: 1600 },
  });
  assert.equal(device.info.dpi?.current, 1600);

  assert.equal(await client.setPollingRate(500), 500);
  assert.deepEqual(bridge.calls.at(-1)?.body, { hz: 500 });
  assert.equal((await client.readStatus()).pollingRateHz, 500);

  // Values the device does not list never reach Bridge.
  const before = bridge.calls.length;
  await assert.rejects(client.setDpi(1625), /not a value/);
  await assert.rejects(client.setPollingRate(2000), /not a report rate/);
  assert.equal(bridge.calls.length, before);
  await client.close();
  assert.equal(device.opened, false);
});

test("Bridge's refusals surface as errors", async () => {
  const bridge = mockBridge([mx({ dpi: { current: 1000, ranges: [{ min: 200, max: 8000, step: 25 }], values: [], min: 200, max: 8000, writable: true } })]);
  configureLogitechBridge({ baseUrl: BASE, fetch: bridge.fetch });
  const client = new LogitechBridgeClient(new LogitechBridgeDevice(bridge.state.get("Logitech:12345678")!));
  await assert.rejects(client.setDpi(1025), (error: Error & { status?: number }) => {
    assert.equal(error.status, 422);
    assert.match(error.message, /not one this sensor supports/);
    return true;
  });
  const gone = new LogitechBridgeClient(new LogitechBridgeDevice(mx({ id: "Logitech:gone" })));
  await assert.rejects(gone.readStatus(), /no Logitech device/);
});

test("a read-only or silent device is shown without writable controls", async () => {
  const readOnly = mx({
    dpi: { current: 800, ranges: [], values: [], min: null, max: null, writable: false },
    reportRate: null,
    connection: "usb",
    receiver: null,
    battery: null,
  });
  const status = statusFromInfo(readOnly);
  assert.equal(status.connectionType, "Wired");
  assert.equal(status.connectionDetail, "Wired USB");
  assert.equal(status.batteryState, "Unknown");
  assert.equal(status.ui?.pollingReadOnly, true);
  assert.equal(status.ui?.hidePollingCard, true);
  assert.deepEqual(dpiOptionsFor(readOnly), [800]);
  const client = new LogitechBridgeClient(new LogitechBridgeDevice(readOnly));
  await assert.rejects(client.setDpi(800), /cannot change the DPI/);
  await assert.rejects(client.setPollingRate(1000), /cannot change the report rate/);

  const asleep = statusFromInfo(mx({ dpi: null, reportRate: null, online: false, battery: null }));
  assert.equal(asleep.ui?.settingsReady, false);
  assert.match(asleep.ui?.statusNote ?? "", /asleep/);
});

test("discrete DPI lists and wide ranges become slider options", () => {
  assert.deepEqual(
    dpiOptionsFor(mx({ dpi: { current: 800, ranges: [], values: [3200, 400, 800, 1600], min: 400, max: 3200, writable: true } })),
    [400, 800, 1600, 3200],
  );
  const wide = dpiOptionsFor(mx({ dpi: { current: 800, ranges: [{ min: 100, max: 44000, step: 1 }], values: [], min: 100, max: 44000, writable: true } }));
  assert.ok(wide.length <= 1_001, `thinned to a slider's worth (${wide.length})`);
  assert.equal(wide[0], 100);
  assert.equal(wide.at(-1), 44000);
});

test("listings within a moment share one request", async () => {
  const bridge = mockBridge([mx()]);
  configureLogitechBridge({ baseUrl: BASE, fetch: bridge.fetch });
  await Promise.all([listLogitechDevices(), listLogitechDevices(), listLogitechDevices()]);
  assert.equal(bridge.calls.length, 1);
  await listLogitechDevices({ refresh: true });
  assert.equal(bridge.calls.at(-1)?.url, `${BASE}/v1/logitech/devices?refresh=1`);
});

test("the Bridge HID shim lists native Logitech devices next to its own", async () => {
  const { bridgeHid, setBridgeDeviceExtension } = await import("../bridge/bridge-hid.ts");
  const bridge = mockBridge([mx()]);
  configureLogitechBridge({ baseUrl: BASE, fetch: bridge.fetch });
  const sent: Record<string, unknown>[] = [];
  const transport = {
    send: (frame: string) => void sent.push(JSON.parse(frame) as Record<string, unknown>),
    close: () => undefined,
    onMessage: null as ((frame: string) => void) | null,
    onClose: null as (() => void) | null,
  };
  const pulsar = {
    key: "3554:f58c:1",
    vendorId: 0x3554,
    productId: 0xf58c,
    productName: "Pulsar X2",
    collections: [{ usagePage: 0xff00, usage: 1, inputReports: [], outputReports: [], featureReports: [], children: [] }],
  };
  const receiver = { ...pulsar, key: "046d:c52b:1", vendorId: 0x046d, productId: 0xc52b, productName: "USB Receiver" };
  setBridgeDeviceExtension(augmentBridgeDevices);
  try {
    const hid = bridgeHid(transport);
    const listing = hid.getDevices();
    transport.onMessage?.(JSON.stringify({ id: sent[0]!.id, ok: true, devices: [pulsar, receiver] }));
    const devices = await listing;
    assert.deepEqual(devices.map((device) => device.productName), ["Pulsar X2", "Logitech MX Master 3"]);
    assert.ok(isLogitechBridgeDevice(devices[1]));
  } finally {
    // Closing the socket stops the shim's polling.
    transport.onClose?.();
    setBridgeDeviceExtension(null);
  }
});
