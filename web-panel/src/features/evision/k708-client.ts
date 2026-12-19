/**
 * Keyboard client for the Redragon K708 RGB Pro (EVision 320F:511B cable,
 * 320F:511C 2.4 GHz dongle): live per-key lighting only.
 *
 * Logitech build of OpenMouse Bridge, not part of upstream OpenMouse. It plugs
 * into upstream's keyboard flow through a few hook lines (see
 * web-panel/LOCAL-CHANGES.md); everything else lives in this folder.
 *
 * The client never writes a keymap, a macro, firmware or a stored setting:
 * the only report it sends is the EVision live-colour command (0x12), checked
 * again right before every send. Nothing is sent on connect, so the keyboard
 * keeps its onboard effect until the user picks a colour.
 */
import type { KeyboardClient } from "../../device/keyboard-client.ts";
import type { KeyboardCommand, KeyboardWorkspace } from "../../device/keyboard-workspace.ts";
import type { KeyboardIdentityView } from "../../device/types.ts";
import { FrameLimiter } from "./frame-limiter.ts";
import {
  buildFrame,
  encodeFrame,
  EVISION_REPORT_ID,
  EVISION_USAGE_PAGE,
  EVISION_VENDOR_ID,
  isLightingOnlyReport,
  K708_DONGLE_PRODUCT_ID,
  K708_KEY_COUNT,
  K708_PRODUCT_IDS,
  type Rgb,
} from "./k708-protocol.ts";

/** Keyboard family tag. Kept outside upstream's family union so the merge never touches it; compare it with `isEvisionFamily`. */
export const EVISION_FAMILY = "evision" as unknown as KeyboardClient["family"];
export const K708_DISPLAY_NAME = "Redragon K708 RGB Pro";

export function isEvisionFamily(family: string | undefined | null): boolean {
  return family === "evision";
}

/** The dongle tolerates about 10 frames a second; the cable is held to 30. */
export const K708_DONGLE_FRAME_INTERVAL_MS = 100;
export const K708_CABLE_FRAME_INTERVAL_MS = 34;
/** Pause between the reports of one frame, as the reference plugin's hardware-tested default. */
export const K708_REPORT_GAP_MS = 3;
/**
 * While live control is on, the last frame is sent again this often. Whether
 * the firmware falls back to its onboard effect when frames stop is not
 * documented; resending keeps the chosen colours either way at a negligible
 * rate.
 */
export const K708_KEEPALIVE_MS = 1000;

export type K708Transport = "cable" | "dongle";

export interface K708LightingState {
  transport: K708Transport;
  colors: readonly Rgb[];
  /** Host-side brightness, 0..100. */
  brightness: number;
  /** Whether this app is driving the LEDs (frames are being sent). */
  live: boolean;
  framesSent: number;
  error: string | null;
}

export interface K708ClientOptions {
  now?: () => number;
  sleep?: (ms: number) => Promise<void>;
  setInterval?: (callback: () => void, ms: number) => unknown;
  clearInterval?: (handle: unknown) => void;
  keepAliveMs?: number;
}

const BLACK: Rgb = [0, 0, 0];

function validColor(color: Rgb): Rgb {
  if (color.length !== 3 || color.some((value) => !Number.isInteger(value) || value < 0 || value > 255)) {
    throw new RangeError("Colour channels must be whole numbers from 0 to 255.");
  }
  return [color[0], color[1], color[2]];
}

export class EvisionK708KeyboardClient implements KeyboardClient {
  readonly family = EVISION_FAMILY;
  readonly brand = "Redragon";
  readonly name = K708_DISPLAY_NAME;
  readonly device: HIDDevice;
  readonly transport: K708Transport;
  readonly #limiter: FrameLimiter<Uint8Array>;
  readonly #sleep: (ms: number) => Promise<void>;
  readonly #setInterval: (callback: () => void, ms: number) => unknown;
  readonly #clearInterval: (handle: unknown) => void;
  readonly #keepAliveMs: number;
  readonly #listeners = new Set<() => void>();
  #keepAlive: unknown = null;
  #state: K708LightingState;

  constructor(device: HIDDevice, options: K708ClientOptions = {}) {
    this.device = device;
    this.transport = device.productId === K708_DONGLE_PRODUCT_ID ? "dongle" : "cable";
    this.#sleep = options.sleep ?? ((ms) => new Promise((resolve) => setTimeout(resolve, ms)));
    this.#setInterval = options.setInterval ?? ((callback, ms) => setInterval(callback, ms));
    this.#clearInterval = options.clearInterval ?? ((handle) => clearInterval(handle as ReturnType<typeof setInterval>));
    this.#keepAliveMs = options.keepAliveMs ?? K708_KEEPALIVE_MS;
    this.#limiter = new FrameLimiter((frame) => this.#sendFrame(frame), {
      minIntervalMs: this.transport === "dongle" ? K708_DONGLE_FRAME_INTERVAL_MS : K708_CABLE_FRAME_INTERVAL_MS,
      now: options.now,
      sleep: this.#sleep,
    });
    this.#state = {
      transport: this.transport,
      colors: Array.from({ length: K708_KEY_COUNT }, () => BLACK),
      brightness: 100,
      live: false,
      framesSent: 0,
      error: null,
    };
  }

  static isSupported(device: HIDDevice): boolean {
    return device.vendorId === EVISION_VENDOR_ID
      && K708_PRODUCT_IDS.includes(device.productId)
      && device.collections.some((collection) => collection.usagePage === EVISION_USAGE_PAGE);
  }

  get frameIntervalMs(): number { return this.#limiter.minIntervalMs; }
  get state(): K708LightingState { return this.#state; }

  subscribe(listener: () => void): () => void {
    this.#listeners.add(listener);
    return () => { this.#listeners.delete(listener); };
  }

  async open(): Promise<void> {
    if (!this.device.opened) await this.device.open();
  }

  async close(): Promise<void> {
    this.#stopKeepAlive();
    this.#limiter.close();
    if (this.device.opened) await this.device.close();
  }

  async readIdentity(): Promise<KeyboardIdentityView> {
    return {
      brand: "Redragon", name: K708_DISPLAY_NAME, boardId: null, capabilities: null,
      firmwareVersion: null, appVersion: null, serial: null,
      pcbVersion: this.transport === "dongle" ? "2.4G dongle" : "USB cable",
    };
  }

  /** Upstream's command channel: only `refresh` applies; lighting goes through the methods below. */
  async command(command: KeyboardCommand): Promise<Partial<KeyboardWorkspace>> {
    if (command.kind === "refresh") return {};
    throw new Error("This command is not supported by the Redragon K708.");
  }

  /** Every key one colour. */
  setAll(color: Rgb): Promise<void> {
    const valid = validColor(color);
    return this.#apply({ colors: Array.from({ length: K708_KEY_COUNT }, () => valid) });
  }

  /** Some keys one colour, the others unchanged. */
  setKeys(indices: readonly number[], color: Rgb): Promise<void> {
    const valid = validColor(color);
    for (const index of indices) {
      if (!Number.isInteger(index) || index < 0 || index >= K708_KEY_COUNT) throw new RangeError("No such key on the K708.");
    }
    const selected = new Set(indices);
    return this.#apply({ colors: this.#state.colors.map((current, index) => selected.has(index) ? valid : current) });
  }

  /** Every key's colour, in K708_KEYS order. */
  setColors(colors: readonly Rgb[]): Promise<void> {
    if (colors.length !== K708_KEY_COUNT) throw new RangeError(`The K708 has ${K708_KEY_COUNT} keys.`);
    return this.#apply({ colors: colors.map(validColor) });
  }

  setBrightness(brightness: number): Promise<void> {
    if (!Number.isFinite(brightness) || brightness < 0 || brightness > 100) throw new RangeError("Brightness is 0 to 100.");
    return this.#apply({ brightness: Math.round(brightness) });
  }

  /**
   * Stops driving the LEDs: no more frames or keep-alives. The EVision
   * protocol has no documented "hand back" command, and selecting an onboard
   * effect again would write the keyboard's stored mode, so nothing is sent.
   */
  stopLive(): void {
    this.#stopKeepAlive();
    this.#update({ live: false });
  }

  #apply(patch: Partial<Pick<K708LightingState, "colors" | "brightness">>): Promise<void> {
    this.#update({ ...patch, live: true, error: null });
    this.#startKeepAlive();
    return this.#flush();
  }

  #flush(): Promise<void> {
    const frame = buildFrame(this.#state.colors, this.#state.brightness);
    return this.#limiter.submit(frame).catch((error: unknown) => {
      this.#update({ error: error instanceof Error ? error.message : String(error) });
      throw error;
    });
  }

  async #sendFrame(frame: Uint8Array): Promise<void> {
    const reports = encodeFrame(frame);
    for (let index = 0; index < reports.length; index += 1) {
      const report = reports[index]!;
      if (!isLightingOnlyReport(report)) throw new Error("Refused to send a non-lighting report.");
      await this.device.sendReport(EVISION_REPORT_ID, report.slice(1));
      if (index < reports.length - 1) await this.#sleep(K708_REPORT_GAP_MS);
    }
    this.#update({ framesSent: this.#state.framesSent + 1 });
  }

  #startKeepAlive(): void {
    if (this.#keepAlive !== null || this.#keepAliveMs <= 0) return;
    this.#keepAlive = this.#setInterval(() => {
      if (!this.#state.live || this.#limiter.busy || this.#limiter.closed) return;
      void this.#flush().catch(() => undefined);
    }, this.#keepAliveMs);
  }

  #stopKeepAlive(): void {
    if (this.#keepAlive === null) return;
    this.#clearInterval(this.#keepAlive);
    this.#keepAlive = null;
  }

  #update(patch: Partial<K708LightingState>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener();
  }
}
