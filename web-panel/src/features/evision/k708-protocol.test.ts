import assert from "node:assert/strict";
import test from "node:test";
import {
  buildFrame,
  encodeDirectColorReport,
  encodeFrame,
  evisionChecksum,
  isLightingOnlyReport,
  K708_FRAME_BYTES,
  K708_GRID_COLUMNS,
  K708_KEY_COUNT,
  K708_KEYS,
  parseHexColor,
  scaleColor,
  toHexColor,
  type Rgb,
} from "./k708-protocol.ts";

const black = (): Rgb[] => Array.from({ length: K708_KEY_COUNT }, () => [0, 0, 0] as Rgb);
const slotOf = (label: string, row: number): number => K708_KEYS.find((key) => key.label === label && key.row === row)!.slot;

test("LED map: 81 keys, unique slots inside the 96-slot frame, rows of 13/15/15/14/14/10", () => {
  assert.equal(K708_KEYS.length, 81);
  assert.deepEqual(K708_KEYS.map((key) => key.index), [...Array(81).keys()]);
  const slots = K708_KEYS.map((key) => key.slot);
  assert.equal(new Set(slots).size, 81);
  assert.ok(slots.every((slot) => slot >= 0 && slot < 95));
  assert.deepEqual([0, 1, 2, 3, 4, 5].map((row) => K708_KEYS.filter((key) => key.row === row).length), [13, 15, 15, 14, 14, 10]);
  // Slots with no LED on this board are never addressed.
  for (const empty of [13, 14, 15, 31, 47, 60, 63, 65, 76, 79, 83, 84, 86, 88]) assert.ok(!slots.includes(empty), `slot ${empty}`);
});

test("LED map: hardware-checked slots of the irregular keys", () => {
  assert.equal(slotOf("Esc", 0), 0);
  assert.equal(slotOf("F12", 0), 12);
  assert.equal(slotOf("Backspace", 1), 29);
  assert.equal(slotOf("Enter", 3), 61);
  assert.equal(slotOf("PgUp", 3), 62);
  assert.equal(K708_KEYS.find((key) => key.row === 4 && key.label === "Shift" && key.col === 12)!.slot, 77);
  assert.equal(slotOf("Up", 4), 78);
  assert.equal(slotOf("PgDn", 4), 94);
  assert.equal(slotOf("Space", 5), 85);
  assert.equal(slotOf("Fn", 5), 89);
  assert.equal(slotOf("Right", 5), 93);
});

test("LED map: keycaps never overlap and stay on the 15-column grid", () => {
  for (let row = 0; row < 6; row += 1) {
    const used = new Set<number>();
    for (const key of K708_KEYS.filter((entry) => entry.row === row)) {
      for (let col = key.col; col < key.col + key.span; col += 1) {
        assert.ok(col < K708_GRID_COLUMNS, `${key.label} off grid`);
        assert.ok(!used.has(col), `${key.label} overlaps on row ${row}`);
        used.add(col);
      }
    }
  }
});

test("frame places each key's colour at its slot and leaves the rest dark", () => {
  const colors = black();
  const pgDn = K708_KEYS.find((key) => key.label === "PgDn")!;
  colors[0] = [1, 2, 3];
  colors[pgDn.index] = [250, 128, 7];
  const frame = buildFrame(colors);
  assert.equal(frame.length, K708_FRAME_BYTES);
  assert.deepEqual([...frame.subarray(0, 3)], [1, 2, 3]);
  assert.deepEqual([...frame.subarray(94 * 3, 95 * 3)], [250, 128, 7]);
  const lit = [...frame].reduce((sum, value) => sum + value, 0);
  assert.equal(lit, 1 + 2 + 3 + 250 + 128 + 7);
  assert.throws(() => buildFrame(colors.slice(1)), RangeError);
});

test("brightness scales on the host", () => {
  assert.deepEqual(scaleColor([200, 100, 51], 50), [100, 50, 26]);
  assert.deepEqual(scaleColor([200, 100, 51], 0), [0, 0, 0]);
  assert.deepEqual(scaleColor([200, 100, 51], 150), [200, 100, 51]);
  const frame = buildFrame(Array.from({ length: K708_KEY_COUNT }, () => [255, 255, 255] as Rgb), 20);
  assert.equal(frame[0], 51);
});

test("report layout: id 0x04, checksum, command 0x12, length, offset LE, data from byte 8", () => {
  const data = Uint8Array.from({ length: 24 }, (_, index) => index + 1);
  const report = encodeDirectColorReport(data, 0x0120);
  assert.equal(report.length, 64);
  assert.equal(report[0], 0x04);
  assert.equal(report[3], 0x12);
  assert.equal(report[4], 24);
  assert.equal(report[5], 0x20);
  assert.equal(report[6], 0x01);
  assert.equal(report[7], 0x00);
  assert.deepEqual([...report.subarray(8, 32)], [...data]);
  assert.ok(report.subarray(32).every((value) => value === 0));
  // 0x12 + 24 + 0x20 + 0x01 + (1 + ... + 24) = 18 + 24 + 32 + 1 + 300
  const expected = 18 + 24 + 32 + 1 + 300;
  assert.equal(report[1] | (report[2] << 8), expected);
  assert.equal(evisionChecksum(report), expected);
});

test("checksum carries into the high byte", () => {
  const report = encodeDirectColorReport(new Uint8Array(56).fill(255), 0);
  const expected = 0x12 + 56 + 56 * 255;
  assert.equal(report[1], expected & 0xff);
  assert.equal(report[2], expected >> 8);
});

test("a frame is twelve 24-byte reports at offsets 0, 24 … 264", () => {
  const reports = encodeFrame(buildFrame(black()));
  assert.equal(reports.length, 12);
  reports.forEach((report, index) => {
    assert.equal(report[4], 24);
    assert.equal(report[5] | (report[6] << 8), index * 24);
    assert.ok(isLightingOnlyReport(report));
  });
  assert.equal(encodeFrame(buildFrame(black()), 56).length, 6);
  assert.equal(encodeFrame(buildFrame(black()), 56)[5]![4], 8);
  assert.throws(() => encodeFrame(new Uint8Array(10)), RangeError);
});

test("encoder rejects oversize or empty data and bad offsets", () => {
  assert.throws(() => encodeDirectColorReport(new Uint8Array(57), 0), RangeError);
  assert.throws(() => encodeDirectColorReport(new Uint8Array(0), 0), RangeError);
  assert.throws(() => encodeDirectColorReport(new Uint8Array(1), -1), RangeError);
  assert.throws(() => encodeDirectColorReport(new Uint8Array(1), 0x10000), RangeError);
});

test("only live-colour reports count as lighting-only", () => {
  const report = encodeDirectColorReport(new Uint8Array(3), 0);
  assert.ok(isLightingOnlyReport(report));
  for (const command of [0x01, 0x02, 0x06, 0x10, 0x11]) {
    const other = report.slice();
    other[3] = command;
    assert.ok(!isLightingOnlyReport(other), `command ${command}`);
  }
});

test("hex colours round-trip", () => {
  assert.deepEqual(parseHexColor("#00a0FF"), [0, 160, 255]);
  assert.equal(toHexColor([0, 160, 255]), "#00a0ff");
  assert.throws(() => parseHexColor("blue"), RangeError);
});
