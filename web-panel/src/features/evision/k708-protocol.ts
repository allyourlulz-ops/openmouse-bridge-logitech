/**
 * Redragon K708 RGB Pro (EVision controller): live per-key lighting frames.
 *
 * Logitech build of OpenMouse Bridge, not part of upstream OpenMouse.
 * Protocol facts, with sources, are in docs/evision-k708.md. This file is
 * written for this project; no code was taken from the reference projects.
 *
 * Only the live "direct colour" command (0x12) is ever encoded. The EVision
 * commands that change what the keyboard keeps (0x06 set parameter: mode,
 * brightness, polling rate; 0x11 write custom-colour table; 0x01/0x02
 * begin/end of a config write) are deliberately not representable here.
 */

export const EVISION_VENDOR_ID = 0x320f;
/** USB cable. */
export const K708_USB_PRODUCT_ID = 0x511b;
/** 2.4 GHz dongle. */
export const K708_DONGLE_PRODUCT_ID = 0x511c;
export const K708_PRODUCT_IDS: readonly number[] = [K708_USB_PRODUCT_ID, K708_DONGLE_PRODUCT_ID];
/** Vendor collection that takes the lighting reports (interface 1). */
export const EVISION_USAGE_PAGE = 0xff1c;
export const EVISION_USAGE = 0x92;
/** Output report id of every EVision command. */
export const EVISION_REPORT_ID = 0x04;
/** Report length after the report id (64-byte reports on the wire). */
export const EVISION_REPORT_LENGTH = 63;
/** Live colour data: shown at once, not stored by the keyboard. */
export const EVISION_CMD_DIRECT_COLOR = 0x12;
/** Bytes of colour data per report. 24 is what the reference plugin was hardware-tested with; 56 is the most a report holds. */
export const K708_CHUNK_BYTES = 24;
/** LED slots in one frame: 16 per row, 6 rows (slots 0..94 are addressed; one pad slot keeps the frame a whole number of chunks). */
export const K708_FRAME_SLOTS = 96;
export const K708_FRAME_BYTES = K708_FRAME_SLOTS * 3;

export type Rgb = readonly [number, number, number];

export interface K708Key {
  /** Index into the 81-key colour array. */
  readonly index: number;
  readonly label: string;
  /** Row 0..5 on the layout grid. */
  readonly row: number;
  /** First grid column, 0..14 (15 columns). */
  readonly col: number;
  /** Grid columns the keycap spans. */
  readonly span: number;
  /** LED slot in the frame (row * 16 + column on the controller). */
  readonly slot: number;
}

type Row = readonly (readonly [label: string, col: number, slot: number, span?: number])[];

// The slot numbers are the hardware-checked LED indices published for this
// board (see docs/evision-k708.md); slots 13..15 of each row, 60, 63, 65, 76,
// 79, 83, 84, 86, 88 have no LED on the K708. The screen and the knob sit to
// the right of F12 and have no LEDs.
const ROWS: readonly Row[] = [
  [["Esc", 0, 0], ["F1", 1, 1], ["F2", 2, 2], ["F3", 3, 3], ["F4", 4, 4], ["F5", 5, 5], ["F6", 6, 6],
    ["F7", 7, 7], ["F8", 8, 8], ["F9", 9, 9], ["F10", 10, 10], ["F11", 11, 11], ["F12", 12, 12]],
  [["`", 0, 16], ["1", 1, 17], ["2", 2, 18], ["3", 3, 19], ["4", 4, 20], ["5", 5, 21], ["6", 6, 22],
    ["7", 7, 23], ["8", 8, 24], ["9", 9, 25], ["0", 10, 26], ["-", 11, 27], ["=", 12, 28],
    ["Backspace", 13, 29], ["Ins", 14, 30]],
  [["Tab", 0, 32], ["Q", 1, 33], ["W", 2, 34], ["E", 3, 35], ["R", 4, 36], ["T", 5, 37], ["Y", 6, 38],
    ["U", 7, 39], ["I", 8, 40], ["O", 9, 41], ["P", 10, 42], ["[", 11, 43], ["]", 12, 44],
    ["\\", 13, 45], ["Del", 14, 46]],
  [["Caps", 0, 48], ["A", 1, 49], ["S", 2, 50], ["D", 3, 51], ["F", 4, 52], ["G", 5, 53], ["H", 6, 54],
    ["J", 7, 55], ["K", 8, 56], ["L", 9, 57], [";", 10, 58], ["'", 11, 59], ["Enter", 12, 61, 2],
    ["PgUp", 14, 62]],
  [["Shift", 0, 64, 2], ["Z", 2, 66], ["X", 3, 67], ["C", 4, 68], ["V", 5, 69], ["B", 6, 70], ["N", 7, 71],
    ["M", 8, 72], [",", 9, 73], [".", 10, 74], ["/", 11, 75], ["Shift", 12, 77], ["Up", 13, 78],
    ["PgDn", 14, 94]],
  [["Ctrl", 0, 80], ["Win", 1, 81], ["Alt", 2, 82], ["Space", 3, 85, 6], ["Alt", 9, 87], ["Fn", 10, 89],
    ["Ctrl", 11, 90], ["Left", 12, 91], ["Down", 13, 92], ["Right", 14, 93]],
];

export const K708_KEYS: readonly K708Key[] = ROWS.flatMap((row, rowIndex) => row.map(([label, col, slot, span]) => ({
  label, row: rowIndex, col, span: span ?? 1, slot,
}))).map((key, index) => ({ index, ...key }));

export const K708_KEY_COUNT = 81;
export const K708_GRID_COLUMNS = 15;
export const K708_GRID_ROWS = 6;

function byte(value: number): number {
  if (!Number.isFinite(value)) throw new RangeError("Colour channels must be numbers from 0 to 255.");
  return Math.min(255, Math.max(0, Math.round(value)));
}

/** Scales a colour by a brightness percentage (0..100), done on the host: the keyboard's own brightness setting is a stored parameter. */
export function scaleColor([r, g, b]: Rgb, brightness: number): Rgb {
  const factor = Math.min(100, Math.max(0, brightness)) / 100;
  return [byte(r * factor), byte(g * factor), byte(b * factor)];
}

/** One frame: 81 key colours placed at their LED slots, everything else dark. */
export function buildFrame(colors: readonly Rgb[], brightness = 100): Uint8Array {
  if (colors.length !== K708_KEY_COUNT) throw new RangeError(`A K708 frame needs ${K708_KEY_COUNT} key colours.`);
  const frame = new Uint8Array(K708_FRAME_BYTES);
  for (const key of K708_KEYS) {
    const [r, g, b] = scaleColor(colors[key.index]!, brightness);
    frame[key.slot * 3] = r;
    frame[key.slot * 3 + 1] = g;
    frame[key.slot * 3 + 2] = b;
  }
  return frame;
}

/**
 * EVision checksum: the 16-bit sum of every byte from the command byte to the
 * end of the 64-byte report (report id at byte 0), stored little-endian in
 * bytes 1..2.
 */
export function evisionChecksum(report: Uint8Array): number {
  let sum = 0;
  for (let index = 3; index < report.length; index += 1) sum += report[index]!;
  return sum & 0xffff;
}

/**
 * One live-colour report, report id included (64 bytes):
 * [0x04, sumLo, sumHi, 0x12, length, offsetLo, offsetHi, 0x00, data...].
 */
export function encodeDirectColorReport(data: Uint8Array, offset: number): Uint8Array {
  if (data.length === 0 || data.length > 56) throw new RangeError("A colour report carries 1 to 56 bytes.");
  if (!Number.isInteger(offset) || offset < 0 || offset > 0xffff) throw new RangeError("Colour offset out of range.");
  const report = new Uint8Array(EVISION_REPORT_LENGTH + 1);
  report[0] = EVISION_REPORT_ID;
  report[3] = EVISION_CMD_DIRECT_COLOR;
  report[4] = data.length;
  report[5] = offset & 0xff;
  report[6] = offset >> 8;
  report.set(data, 8);
  const sum = evisionChecksum(report);
  report[1] = sum & 0xff;
  report[2] = sum >> 8;
  return report;
}

/** A frame as the reports that carry it, in order. */
export function encodeFrame(frame: Uint8Array, chunkBytes = K708_CHUNK_BYTES): Uint8Array[] {
  if (frame.length !== K708_FRAME_BYTES) throw new RangeError(`A K708 frame is ${K708_FRAME_BYTES} bytes.`);
  const reports: Uint8Array[] = [];
  for (let offset = 0; offset < frame.length; offset += chunkBytes) {
    reports.push(encodeDirectColorReport(frame.subarray(offset, Math.min(frame.length, offset + chunkBytes)), offset));
  }
  return reports;
}

/** Whether a report is one this client may send: lighting only, never a stored setting. */
export function isLightingOnlyReport(report: Uint8Array): boolean {
  return report.length === EVISION_REPORT_LENGTH + 1 && report[0] === EVISION_REPORT_ID && report[3] === EVISION_CMD_DIRECT_COLOR;
}

export function parseHexColor(hex: string): Rgb {
  const match = /^#?([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(hex.trim());
  if (!match) throw new RangeError(`Not a colour: ${hex}`);
  return [parseInt(match[1]!, 16), parseInt(match[2]!, 16), parseInt(match[3]!, 16)];
}

export function toHexColor([r, g, b]: Rgb): string {
  return `#${[r, g, b].map((value) => byte(value).toString(16).padStart(2, "0")).join("")}`;
}
