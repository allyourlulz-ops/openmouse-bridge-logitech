import assert from "node:assert/strict";
import test from "node:test";
import { EvisionK708KeyboardClient, isEvisionFamily, K708_DISPLAY_NAME } from "./k708-client.ts";
import { K708_KEYS, K708_KEY_COUNT, type Rgb } from "./k708-protocol.ts";
import { K708_HID_FILTERS, registerEvisionK708 } from "./register.ts";

interface SentReport { reportId: number; data: Uint8Array; at: number }

/** A mocked WebHID/Bridge device that records every report and every call. */
function mockDevice(productId = 0x511b, usagePage = 0xff1c) {
  let time = 0;
  const sent: SentReport[] = [];
  const calls: string[] = [];
  const device = {
    vendorId: 0x320f,
    productId,
    productName: "K708",
    opened: false,
    collections: [{ usagePage, usage: 0x92, type: 0, children: [], inputReports: [], outputReports: [], featureReports: [] }],
    async open() { calls.push("open"); this.opened = true; },
    async close() { calls.push("close"); this.opened = false; },
    async sendReport(reportId: number, data: BufferSource) {
      const bytes = data instanceof Uint8Array ? data.slice() : new Uint8Array(data as ArrayBuffer);
      sent.push({ reportId, data: bytes, at: time });
    },
    async sendFeatureReport() { calls.push("feature"); throw new Error("no feature reports expected"); },
    async receiveFeatureReport() { calls.push("receiveFeature"); throw new Error("no feature reads expected"); },
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() { return true; },
    oninputreport: null,
    forget: async () => undefined,
  };
  const timers: { callback: () => void; ms: number }[] = [];
  const options = {
    now: () => time,
    sleep: async (ms: number) => { time += ms; },
    setInterval: (callback: () => void, ms: number) => { const timer = { callback, ms }; timers.push(timer); return timer; },
    clearInterval: (handle: unknown) => { const index = timers.indexOf(handle as never); if (index >= 0) timers.splice(index, 1); },
  };
  return {
    device: device as unknown as HIDDevice,
    sent, calls, timers, options,
    advance: (ms: number) => { time += ms; },
    frames: () => sent.length / 12,
  };
}

function frameFrom(reports: SentReport[]): Uint8Array {
  const frame = new Uint8Array(288);
  for (const { data } of reports) {
    // data excludes the report id: [sumLo, sumHi, cmd, len, offLo, offHi, 0, ...colour]
    const length = data[3]!;
    const offset = data[4]! | (data[5]! << 8);
    frame.set(data.subarray(7, 7 + length), offset);
  }
  return frame;
}

test("claims only the K708 lighting collection, cable and dongle", () => {
  assert.ok(EvisionK708KeyboardClient.isSupported(mockDevice(0x511b).device));
  assert.ok(EvisionK708KeyboardClient.isSupported(mockDevice(0x511c).device));
  assert.ok(!EvisionK708KeyboardClient.isSupported(mockDevice(0x511b, 0x0001).device));
  assert.ok(!EvisionK708KeyboardClient.isSupported(mockDevice(0x5000).device));
});

test("identity, family and nothing sent on open", async () => {
  const mock = mockDevice(0x511c);
  const client = new EvisionK708KeyboardClient(mock.device, mock.options);
  await client.open();
  const identity = await client.readIdentity();
  assert.equal(identity.name, K708_DISPLAY_NAME);
  assert.equal(identity.name, "Redragon K708 RGB Pro");
  assert.equal(identity.pcbVersion, "2.4G dongle");
  assert.ok(isEvisionFamily(client.family));
  assert.deepEqual(await client.command({ kind: "refresh" }), {});
  await assert.rejects(client.command({ kind: "sleep", value: 1 }), /not supported/);
  assert.equal(mock.sent.length, 0);
  assert.equal(client.state.live, false);
  await client.close();
  assert.deepEqual(mock.calls, ["open", "close"]);
});

test("solid colour sends one 12-report live frame with every key lit", async () => {
  const mock = mockDevice();
  const client = new EvisionK708KeyboardClient(mock.device, mock.options);
  await client.open();
  await client.setAll([10, 20, 30]);
  assert.equal(mock.sent.length, 12);
  assert.ok(mock.sent.every(({ reportId, data }) => reportId === 0x04 && data.length === 63 && data[2] === 0x12));
  const frame = frameFrom(mock.sent);
  for (const key of K708_KEYS) assert.deepEqual([...frame.subarray(key.slot * 3, key.slot * 3 + 3)], [10, 20, 30]);
  assert.deepEqual([...frame.subarray(13 * 3, 16 * 3)], new Array(9).fill(0));
  assert.equal(client.state.live, true);
  assert.equal(client.state.framesSent, 1);
  assert.ok(!mock.calls.includes("feature"));
});

test("per-key paint changes only that key; brightness scales the whole frame", async () => {
  const mock = mockDevice();
  const client = new EvisionK708KeyboardClient(mock.device, mock.options);
  await client.setAll([100, 100, 100]);
  const w = K708_KEYS.find((key) => key.label === "W")!;
  await client.setKeys([w.index], [255, 0, 0]);
  let frame = frameFrom(mock.sent.slice(-12));
  assert.deepEqual([...frame.subarray(w.slot * 3, w.slot * 3 + 3)], [255, 0, 0]);
  assert.deepEqual([...frame.subarray(0, 3)], [100, 100, 100]);
  await client.setBrightness(50);
  frame = frameFrom(mock.sent.slice(-12));
  assert.deepEqual([...frame.subarray(w.slot * 3, w.slot * 3 + 3)], [128, 0, 0]);
  assert.deepEqual([...frame.subarray(0, 3)], [50, 50, 50]);
  assert.equal(client.state.colors[w.index]![0], 255);
  assert.throws(() => client.setKeys([81], [0, 0, 0]), RangeError);
  assert.throws(() => client.setAll([256, 0, 0] as unknown as Rgb), RangeError);
  assert.throws(() => client.setBrightness(101), RangeError);
  assert.throws(() => client.setColors([]), RangeError);
});

test("dongle: a burst of edits is coalesced and paced to 10 frames a second", async () => {
  const mock = mockDevice(0x511c);
  const client = new EvisionK708KeyboardClient(mock.device, mock.options);
  assert.equal(client.frameIntervalMs, 100);
  const edits: Promise<void>[] = [];
  for (let step = 0; step < 50; step += 1) edits.push(client.setAll([step, 0, 0]));
  await Promise.all(edits);
  // The first frame goes at once; the 49 that queued behind it collapse into one.
  assert.equal(mock.frames(), 2);
  assert.equal(frameFrom(mock.sent.slice(-12))[0], 49);

  // Sustained edits, each awaited: frame starts are at least 100 ms apart.
  for (let step = 0; step < 30; step += 1) await client.setAll([0, step, 0]);
  const starts = mock.sent.filter((_, index) => index % 12 === 0).map(({ at }) => at);
  for (let index = 1; index < starts.length; index += 1) assert.ok(starts[index]! - starts[index - 1]! >= 100);
  for (const start of starts) assert.ok(starts.filter((other) => other >= start && other < start + 1000).length <= 10);
});

test("cable is paced at about 30 frames a second, reports 3 ms apart", async () => {
  const mock = mockDevice(0x511b);
  const client = new EvisionK708KeyboardClient(mock.device, mock.options);
  assert.equal(client.frameIntervalMs, 34);
  await client.setAll([1, 1, 1]);
  await client.setAll([2, 2, 2]);
  const ats = mock.sent.map(({ at }) => at);
  assert.equal(ats[1]! - ats[0]!, 3);
  assert.ok(ats[12]! - ats[0]! >= 34);
});

test("keep-alive resends while live and stops with Stop live control", async () => {
  const mock = mockDevice();
  const client = new EvisionK708KeyboardClient(mock.device, mock.options);
  await client.setAll([9, 9, 9]);
  assert.equal(mock.timers.length, 1);
  mock.advance(1000);
  mock.timers[0]!.callback();
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(mock.frames(), 2);
  const before = mock.sent.length;
  client.stopLive();
  assert.equal(client.state.live, false);
  assert.equal(mock.timers.length, 0);
  assert.equal(mock.sent.length, before, "stopping sends nothing");
});

test("a send failure is reported in state and the next edit retries", async () => {
  const mock = mockDevice();
  let fail = true;
  const original = mock.device.sendReport.bind(mock.device);
  (mock.device as { sendReport: HIDDevice["sendReport"] }).sendReport = async (reportId, data) => {
    if (fail) throw new Error("HID write failed");
    return original(reportId, data);
  };
  const client = new EvisionK708KeyboardClient(mock.device, mock.options);
  const seen: string[] = [];
  const stop = client.subscribe(() => { if (client.state.error) seen.push(client.state.error); });
  await assert.rejects(client.setAll([1, 2, 3]), /HID write failed/);
  assert.equal(client.state.error, "HID write failed");
  fail = false;
  await client.setAll([1, 2, 3]);
  assert.equal(client.state.error, null);
  stop();
  assert.ok(seen.includes("HID write failed"));
});

test("closing stops pending frames and the keep-alive", async () => {
  const mock = mockDevice();
  const client = new EvisionK708KeyboardClient(mock.device, mock.options);
  await client.open();
  await client.setAll([3, 3, 3]);
  await client.close();
  assert.equal(mock.timers.length, 0);
  await assert.rejects(client.setAll([4, 4, 4]), /closed/);
});

test("colour array has one entry per key", () => {
  const mock = mockDevice();
  const client = new EvisionK708KeyboardClient(mock.device, mock.options);
  assert.equal(client.state.colors.length, K708_KEY_COUNT);
});

test("registration adds the cable and dongle filters once", () => {
  const filters: HIDDeviceFilter[] = [{ vendorId: 0x046d }];
  registerEvisionK708(filters);
  registerEvisionK708(filters);
  assert.equal(filters.length, 3);
  assert.deepEqual(K708_HID_FILTERS.map((filter) => filter.productId), [0x511b, 0x511c]);
  assert.ok(K708_HID_FILTERS.every((filter) => filter.vendorId === 0x320f && filter.usagePage === 0xff1c));
});
