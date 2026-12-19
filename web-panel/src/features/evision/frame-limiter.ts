/**
 * Paces lighting frames to a maximum rate, keeping only the newest one.
 *
 * Logitech build of OpenMouse Bridge. The K708's 2.4 GHz dongle scrambles
 * colours above about 10 frames a second, so frames are never started closer
 * together than `minIntervalMs`. A frame submitted while another waits
 * replaces it (latest wins); every caller waiting on a replaced frame settles
 * with the frame that replaced it.
 */

export interface FrameLimiterOptions {
  minIntervalMs: number;
  now?: () => number;
  sleep?: (ms: number) => Promise<void>;
}

interface Pending<T> {
  value: T;
  waiters: { resolve: () => void; reject: (error: unknown) => void }[];
}

export class FrameLimiter<T> {
  readonly minIntervalMs: number;
  readonly #send: (value: T) => Promise<void>;
  readonly #now: () => number;
  readonly #sleep: (ms: number) => Promise<void>;
  #pending: Pending<T> | null = null;
  #running = false;
  #lastStart = Number.NEGATIVE_INFINITY;
  #closed = false;

  constructor(send: (value: T) => Promise<void>, options: FrameLimiterOptions) {
    if (!(options.minIntervalMs >= 0)) throw new RangeError("The frame interval must be zero or more.");
    this.#send = send;
    this.minIntervalMs = options.minIntervalMs;
    this.#now = options.now ?? (() => Date.now());
    this.#sleep = options.sleep ?? ((ms) => new Promise((resolve) => setTimeout(resolve, ms)));
  }

  get closed(): boolean { return this.#closed; }
  /** Whether a frame is waiting or being sent. */
  get busy(): boolean { return this.#running || this.#pending !== null; }

  submit(value: T): Promise<void> {
    if (this.#closed) return Promise.reject(new Error("The keyboard is closed."));
    return new Promise<void>((resolve, reject) => {
      if (this.#pending) {
        this.#pending.value = value;
        this.#pending.waiters.push({ resolve, reject });
      } else {
        this.#pending = { value, waiters: [{ resolve, reject }] };
      }
      if (!this.#running) void this.#pump();
    });
  }

  /** Drops any waiting frame and refuses new ones. A frame already being sent finishes. */
  close(): void {
    this.#closed = true;
    const pending = this.#pending;
    this.#pending = null;
    pending?.waiters.forEach(({ reject }) => reject(new Error("The keyboard is closed.")));
  }

  async #pump(): Promise<void> {
    this.#running = true;
    try {
      while (this.#pending && !this.#closed) {
        const wait = this.#lastStart + this.minIntervalMs - this.#now();
        if (wait > 0) await this.#sleep(wait);
        const job = this.#pending;
        if (!job || this.#closed) break;
        this.#pending = null;
        this.#lastStart = this.#now();
        try {
          await this.#send(job.value);
          job.waiters.forEach(({ resolve }) => resolve());
        } catch (error) {
          job.waiters.forEach(({ reject }) => reject(error));
        }
      }
    } finally {
      this.#running = false;
    }
  }
}
