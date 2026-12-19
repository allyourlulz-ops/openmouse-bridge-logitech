/**
 * Logitech devices driven natively by OpenMouse Bridge (Logitech build).
 *
 * Bridge's own HID++ driver (built on OpenLogi's crates) lists every Logitech
 * device it reaches, including those paired behind Bolt, Unifying,
 * LIGHTSPEED, Nano and 27 MHz receivers, and reads and writes their DPI and
 * report rate. The panel reaches it over Bridge's loopback REST API
 * (`/v1/logitech/...`) instead of HID reports: each device appears as a
 * `LogitechBridgeDevice` next to the Bridge WebSocket's HID devices, and
 * `LogitechBridgeClient` gives the controller the same small mouse surface
 * every simple driver offers (readStatus, getDpiOptions, setDpi,
 * setPollingRate), so the device list, device page and setting cards treat
 * these devices like any other mouse.
 *
 * Nothing here talks HID: every write goes through Bridge's checked write
 * path (feature confirmed, value one the device lists, read back).
 */
import type { MouseStatus } from "@openmouse/protocol/drivers/mouse-types";

export const LOGITECH_VENDOR_ID = 0x046d;
const DEFAULT_BRIDGE_URL = "http://127.0.0.1:17846";
const REQUEST_TIMEOUT_MS = 4_000;
/** A live read walks several HID++ requests; a sleeping device times out. */
const DEVICE_TIMEOUT_MS = 15_000;
/** How long a listing is reused before Bridge is asked again. */
const LIST_TTL_MS = 1_500;
/** Most DPI steps a slider is given; finer ranges are thinned evenly. */
const MAX_DPI_OPTIONS = 1_000;

export interface LogitechDpiRange {
  min: number;
  max: number;
  /** 0 for a single value. */
  step: number;
}

export interface LogitechBridgeDeviceInfo {
  id: string;
  name: string;
  kind: string;
  pointer: boolean;
  vendorId: number;
  productId: number;
  modelId: string;
  productIds: string[];
  connection: "usb" | "bluetooth" | "receiver";
  receiver: { name: string; productId: string; slot: number } | null;
  protocol: "hidpp20" | "hidpp10" | null;
  online: boolean | null;
  battery: { percent: number; charging: boolean } | null;
  dpi: {
    current: number | null;
    ranges: LogitechDpiRange[];
    values: number[];
    min: number | null;
    max: number | null;
    writable: boolean;
  } | null;
  reportRate: { current: number | null; options: number[]; writable: boolean } | null;
  switchMode: string | null;
  imageUrl: string;
  checkedAt: number | null;
}

export interface LogitechCoveredRange {
  vendorId: number;
  productIdMin: number;
  productIdMax: number;
}

export interface LogitechBridgeDeviceList {
  enabled: boolean;
  devices: LogitechBridgeDeviceInfo[];
  /**
   * Nodes Bridge drives itself: those its devices are reached through, and
   * every receiver its tables name whether or not it found a device behind
   * it. The panel never opens them.
   */
  coveredProducts: Array<{ vendorId: number; productId: number }>;
  /** Product id ranges Bridge treats as receivers (inclusive). */
  coveredRanges: LogitechCoveredRange[];
}

/**
 * Bridge's receiver range, used while Bridge's list cannot be read (a probe
 * still running, a busy Bridge) and no earlier list is known: a Logitech
 * receiver must not fall through to the panel's own drivers in that gap, or
 * Bridge finds it held by the panel and stays off it.
 */
export const FALLBACK_COVERED_RANGES: readonly LogitechCoveredRange[] = [
  { vendorId: LOGITECH_VENDOR_ID, productIdMin: 0xc500, productIdMax: 0xc5ff },
];

export class LogitechBridgeError extends Error {
  readonly status: number;
  constructor(status: number, message: string) {
    super(message || `Bridge returned HTTP ${status}.`);
    this.name = "LogitechBridgeError";
    this.status = status;
  }
}

type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

let bridgeUrl = DEFAULT_BRIDGE_URL;
let fetchImpl: FetchLike = (input, init) => fetch(input, init);

/** Points the client at another Bridge or fetch (tests). */
export function configureLogitechBridge(options: { baseUrl?: string; fetch?: FetchLike }): void {
  if (options.baseUrl !== undefined) bridgeUrl = options.baseUrl.replace(/\/$/, "");
  if (options.fetch !== undefined) fetchImpl = options.fetch;
  cachedList = null;
}

async function request<T>(path: string, init: RequestInit = {}, timeoutMs = REQUEST_TIMEOUT_MS): Promise<T> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const response = await fetchImpl(`${bridgeUrl}${path}`, { ...init, signal: controller.signal });
    if (!response.ok) {
      const message = await response.text().catch(() => "");
      throw new LogitechBridgeError(response.status, message.trim());
    }
    return await response.json() as T;
  } finally {
    clearTimeout(timer);
  }
}

function devicePath(id: string): string {
  return `/v1/logitech/devices/${encodeURIComponent(id)}`;
}

let cachedList: { at: number; list: Promise<LogitechBridgeDeviceList> } | null = null;

/** Every native Logitech device Bridge lists. Shares one request per moment. */
export function listLogitechDevices(options: { refresh?: boolean } = {}): Promise<LogitechBridgeDeviceList> {
  const now = Date.now();
  if (!options.refresh && cachedList && now - cachedList.at < LIST_TTL_MS) return cachedList.list;
  const list = request<LogitechBridgeDeviceList>(`/v1/logitech/devices${options.refresh ? "?refresh=1" : ""}`)
    .then((reply) => ({
      enabled: reply.enabled !== false,
      devices: Array.isArray(reply.devices) ? reply.devices : [],
      coveredProducts: Array.isArray(reply.coveredProducts) ? reply.coveredProducts : [],
      coveredRanges: Array.isArray(reply.coveredRanges) ? reply.coveredRanges : [],
    }));
  cachedList = { at: now, list };
  list.catch(() => {
    if (cachedList?.list === list) cachedList = null;
  });
  return list;
}

/** Bridge's read-only Logitech diagnostics page (HID interfaces, last detection). */
export function logitechDiagnosticsUrl(): string {
  return `${bridgeUrl}/v1/logitech/diagnostics`;
}

/** Reads one device live (battery, DPI, report rate and their options). */
export function readLogitechDevice(id: string): Promise<LogitechBridgeDeviceInfo> {
  return request<LogitechBridgeDeviceInfo>(devicePath(id), {}, DEVICE_TIMEOUT_MS);
}

export function setLogitechDpi(id: string, dpi: number): Promise<LogitechBridgeDeviceInfo> {
  return request<LogitechBridgeDeviceInfo>(`${devicePath(id)}/dpi`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ dpi }),
  }, DEVICE_TIMEOUT_MS);
}

export function setLogitechReportRate(id: string, hz: number): Promise<LogitechBridgeDeviceInfo> {
  return request<LogitechBridgeDeviceInfo>(`${devicePath(id)}/report-rate`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ hz }),
  }, DEVICE_TIMEOUT_MS);
}

/** The absolute URL of a device's picture (Bridge's render cache or a generic icon). */
export function logitechImageUrl(info: Pick<LogitechBridgeDeviceInfo, "imageUrl">): string {
  return /^https?:\/\//.test(info.imageUrl) ? info.imageUrl : `${bridgeUrl}${info.imageUrl}`;
}

// --- pictures -----------------------------------------------------------------

const imagesByName = new Map<string, string>();

/** The Bridge picture for a device of this display name, if one is listed. */
export function logitechBridgeImageFor(displayName: string | null | undefined): string | null {
  if (!displayName) return null;
  return imagesByName.get(displayName.trim().toLowerCase()) ?? null;
}

function rememberImage(info: LogitechBridgeDeviceInfo): void {
  imagesByName.set(info.name.trim().toLowerCase(), logitechImageUrl(info));
}

// --- the HID-shaped device ------------------------------------------------------

/**
 * A native Logitech device in the panel's device list. It is shaped like the
 * Bridge WebSocket's HID devices (`openMouseTransport` "bridge", a stable
 * `key`) so listing, grouping and storage treat it the same, but it carries
 * no HID collections: no protocol driver claims it, only
 * `LogitechBridgeClient`.
 */
export class LogitechBridgeDevice {
  readonly openMouseTransport = "bridge" as const;
  readonly logitechBridge = true as const;
  readonly key: string;
  readonly id: string;
  readonly vendorId: number;
  readonly productId: number;
  productName: string;
  readonly collections: readonly HIDCollectionInfo[] = [];
  opened = false;
  oninputreport: ((this: HIDDevice, event: HIDInputReportEvent) => unknown) | null = null;
  info: LogitechBridgeDeviceInfo;

  constructor(info: LogitechBridgeDeviceInfo) {
    this.id = info.id;
    this.key = `logitech-native:${info.id}`;
    this.vendorId = info.vendorId || LOGITECH_VENDOR_ID;
    this.productId = info.productId;
    this.productName = info.name;
    this.info = info;
    rememberImage(info);
  }

  update(info: LogitechBridgeDeviceInfo): void {
    this.info = info;
    this.productName = info.name;
    rememberImage(info);
  }

  async open(): Promise<void> {
    this.opened = true;
  }

  async close(): Promise<void> {
    this.opened = false;
  }

  async forget(): Promise<void> {
    this.opened = false;
  }

  async sendReport(): Promise<void> {
    throw new Error("Bridge drives this Logitech device natively; it takes no HID reports.");
  }

  async sendFeatureReport(): Promise<void> {
    throw new Error("Bridge drives this Logitech device natively; it takes no HID reports.");
  }

  async receiveFeatureReport(): Promise<DataView> {
    throw new Error("Bridge drives this Logitech device natively; it takes no HID reports.");
  }

  addEventListener(): void {}

  removeEventListener(): void {}

  dispatchEvent(): boolean {
    return false;
  }
}

export function isLogitechBridgeDevice(device: unknown): device is LogitechBridgeDevice {
  return typeof device === "object" && device !== null
    && (device as { logitechBridge?: unknown }).logitechBridge === true;
}

/** Only pointing devices get a mouse page: DPI and report rate are theirs. */
function listable(info: LogitechBridgeDeviceInfo): boolean {
  return info.pointer;
}

// --- the client the controller drives -------------------------------------------

/** Every DPI a device's ranges and values allow, thinned to a slider's worth. */
export function dpiOptionsFor(info: LogitechBridgeDeviceInfo): number[] {
  const dpi = info.dpi;
  if (!dpi) return [];
  const values = new Set<number>(dpi.values.filter((value) => value > 0));
  for (const range of dpi.ranges) {
    if (range.max < range.min) continue;
    if (range.step <= 0 || range.min === range.max) {
      values.add(range.min);
      values.add(range.max);
      continue;
    }
    const count = Math.floor((range.max - range.min) / range.step) + 1;
    const stride = Math.max(1, Math.ceil(count / MAX_DPI_OPTIONS));
    for (let index = 0; index < count; index += stride) values.add(range.min + index * range.step);
    values.add(range.max);
  }
  if (dpi.current && values.size === 0) values.add(dpi.current);
  return [...values].filter((value) => value > 0).sort((left, right) => left - right);
}

function connectionDetail(info: LogitechBridgeDeviceInfo): string {
  if (info.connection === "receiver") return info.receiver?.name ?? "Logitech receiver";
  if (info.connection === "bluetooth") return "Bluetooth";
  return "Wired USB";
}

/** The controller's view of a device, from what Bridge read. */
export function statusFromInfo(info: LogitechBridgeDeviceInfo): MouseStatus {
  const dpi = info.dpi?.current ?? null;
  const rate = info.reportRate?.current ?? null;
  const battery = info.battery;
  const transportIds: Record<string, string> = {};
  if (info.receiver) transportIds.receiver = info.receiver.productId;
  info.productIds.forEach((id, index) => {
    transportIds[index === 0 ? "device" : `device ${index + 1}`] = id;
  });
  const status: MouseStatus = {
    brand: "Logitech",
    name: info.name,
    batteryPercent: battery?.percent ?? null,
    batteryState: battery ? (battery.charging ? "Charging" : battery.percent >= 100 ? "Full" : "Discharging") : "Unknown",
    dpi: dpi ?? 0,
    pollingRateHz: rate ?? 0,
    supportedPollingRates: info.reportRate?.options.length ? [...info.reportRate.options] : undefined,
    activeProfile: null,
    liftOffDistance: null,
    firmware: [],
    connectionType: info.connection === "usb" ? "Wired" : "Wireless",
    connectionDetail: connectionDetail(info),
    modelId: info.modelId,
    transportIds,
    ui: {
      family: "logitech-bridge",
      // Nothing to show until Bridge has read a setting.
      settingsReady: dpi !== null || rate !== null,
      valuesVerified: dpi !== null || rate !== null,
      forceShowBattery: battery !== null,
      hideUnsupportedPollingRates: true,
      pollingReadOnly: !info.reportRate?.writable,
      hidePollingCard: rate === null && !info.reportRate?.options.length,
      hideProcessingCard: true,
      hideSignalCard: true,
      hideSleepCard: true,
      defaultDisplayName: info.name,
      ...(info.online === false ? { statusNote: "Bridge could not reach this device. It may be asleep or out of range." } : {}),
    },
  };
  return status;
}

/**
 * The mouse client for a native Logitech device. Its surface is the one the
 * controller expects of a simple driver; every call is a Bridge request.
 */
export class LogitechBridgeClient {
  readonly canDisableSleep = false;
  readonly device: LogitechBridgeDevice;

  constructor(device: LogitechBridgeDevice) {
    this.device = device;
  }

  static isSupported(device: unknown): boolean {
    return isLogitechBridgeDevice(device);
  }

  deviceBrand(): string {
    return "Logitech";
  }

  displayName(): string {
    return this.device.info.name;
  }

  async open(): Promise<void> {
    await this.device.open();
  }

  async close(): Promise<void> {
    await this.device.close();
  }

  async readStatus(): Promise<MouseStatus> {
    const info = await readLogitechDevice(this.device.id);
    this.device.update(info);
    return statusFromInfo(info);
  }

  getDpiOptions(): number[] {
    return dpiOptionsFor(this.device.info);
  }

  async readDpi(): Promise<number> {
    return (await this.readStatus()).dpi;
  }

  async readPollingRate(): Promise<number> {
    return (await this.readStatus()).pollingRateHz;
  }

  async setDpi(dpi: number): Promise<number> {
    const value = Math.round(dpi);
    if (!this.device.info.dpi?.writable) {
      throw new Error(`Bridge cannot change the DPI of ${this.device.info.name}.`);
    }
    const options = this.getDpiOptions();
    if (options.length > 0 && !options.includes(value) && !withinRanges(this.device.info, value)) {
      throw new Error(`${value} DPI is not a value ${this.device.info.name} supports.`);
    }
    const info = await setLogitechDpi(this.device.id, value);
    this.device.update(info);
    return info.dpi?.current ?? value;
  }

  async setPollingRate(rate: number): Promise<number> {
    const hz = Math.round(rate);
    const report = this.device.info.reportRate;
    if (!report?.writable) {
      throw new Error(`Bridge cannot change the report rate of ${this.device.info.name}.`);
    }
    if (report.options.length > 0 && !report.options.includes(hz)) {
      throw new Error(`${hz} Hz is not a report rate ${this.device.info.name} supports.`);
    }
    const info = await setLogitechReportRate(this.device.id, hz);
    this.device.update(info);
    return info.reportRate?.current ?? hz;
  }
}

function withinRanges(info: LogitechBridgeDeviceInfo, value: number): boolean {
  return (info.dpi?.ranges ?? []).some((range) => value >= range.min && value <= range.max
    && (range.step <= 0 ? value === range.min || value === range.max : (value - range.min) % range.step === 0 || value === range.max));
}

// --- listing next to the Bridge HID devices -------------------------------------

const devicesById = new Map<string, LogitechBridgeDevice>();

/**
 * The Bridge HID list with Bridge's native Logitech devices added, and the
 * Logitech receivers and devices those are reached through taken out (Bridge
 * drives them; the panel opening the same node would collide with it).
 * Keeps one `LogitechBridgeDevice` per id across calls, and reports which
 * appeared and disappeared so the HID shim can fire connect/disconnect.
 */
export async function augmentBridgeDevices(devices: HIDDevice[]): Promise<{
  devices: HIDDevice[];
  added: HIDDevice[];
  removed: HIDDevice[];
}> {
  let list: LogitechBridgeDeviceList;
  try {
    list = await listLogitechDevices();
  } catch (error) {
    // An older Bridge with no endpoint: leave the list alone. Anything else
    // (a slow probe, a busy Bridge): keep Bridge's receivers out of the panel
    // with the last coverage Bridge gave, or its receiver range.
    if (error instanceof LogitechBridgeError && error.status === 404) {
      return { devices, added: [], removed: [] };
    }
    const kept = devices.filter((device) => !isCovered(device, lastCoverage));
    return { devices: kept, added: [], removed: hiddenNow(devices, kept) };
  }
  if (!list.enabled) lastCoverage = { products: new Set(), ranges: [] };
  else lastCoverage = coverageOf(list);
  const kept = devices.filter((device) => !isCovered(device, lastCoverage));
  const seen = new Set<string>();
  const added: HIDDevice[] = [];
  const native: HIDDevice[] = [];
  for (const info of list.devices) {
    if (!listable(info)) continue;
    seen.add(info.id);
    let device = devicesById.get(info.id);
    if (device) device.update(info);
    else {
      device = new LogitechBridgeDevice(info);
      devicesById.set(info.id, device);
      added.push(device as unknown as HIDDevice);
    }
    native.push(device as unknown as HIDDevice);
  }
  const removed: HIDDevice[] = [];
  for (const [id, device] of devicesById) {
    if (seen.has(id)) continue;
    devicesById.delete(id);
    removed.push(device as unknown as HIDDevice);
  }
  removed.push(...hiddenNow(devices, kept));
  return { devices: [...kept, ...native], added, removed };
}

interface Coverage {
  products: Set<string>;
  ranges: readonly LogitechCoveredRange[];
}

const fallbackCoverage = (): Coverage => ({ products: new Set(), ranges: FALLBACK_COVERED_RANGES });

let lastCoverage: Coverage = fallbackCoverage();

function coverageOf(list: LogitechBridgeDeviceList): Coverage {
  return {
    products: new Set(list.coveredProducts.map((product) => `${product.vendorId}:${product.productId}`)),
    ranges: list.coveredRanges,
  };
}

/** Whether Bridge drives this HID node itself (the panel must not open it). */
export function isCovered(device: Pick<HIDDevice, "vendorId" | "productId">, coverage: Coverage = lastCoverage): boolean {
  if (coverage.products.has(`${device.vendorId}:${device.productId}`)) return true;
  return coverage.ranges.some((range) => device.vendorId === range.vendorId
    && device.productId >= range.productIdMin && device.productId <= range.productIdMax);
}

/** HID nodes handed out on the last call that are now left to Bridge. */
let lastHandedOut = new Set<HIDDevice>();

function hiddenNow(devices: HIDDevice[], kept: HIDDevice[]): HIDDevice[] {
  const keptSet = new Set(kept);
  const hidden = devices.filter((device) => !keptSet.has(device) && lastHandedOut.has(device));
  lastHandedOut = keptSet;
  return hidden;
}

/** Forgets every listed device (tests). */
export function resetLogitechBridgeDevices(): void {
  devicesById.clear();
  lastCoverage = fallbackCoverage();
  lastHandedOut = new Set();
  imagesByName.clear();
  cachedList = null;
}
