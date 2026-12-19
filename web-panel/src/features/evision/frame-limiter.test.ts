import assert from "node:assert/strict";
import test from "node:test";
import { FrameLimiter } from "./frame-limiter.ts";

/** A manual clock: sleeping advances time instantly. */
function fakeClock() {
  let time = 1_000;
  return {
    now: () => time,
    sleep: async (ms: number) => { time += ms; },
    advance: (ms: number) => { time += ms; },
  };
}

test("frames never start closer together than the interval", async () => {
  const clock = fakeClock();
  const starts: number[] = [];
  const limiter = new FrameLimiter<number>(async () => { starts.push(clock.now()); clock.advance(5); }, {
    minIntervalMs: 100, now: clock.now, sleep: clock.sleep,
  });
  for (let frame = 0; frame < 20; frame += 1) {
    await limiter.submit(frame);
  }
  assert.equal(starts.length, 20);
  for (let index = 1; index < starts.length; index += 1) assert.ok(starts[index]! - starts[index - 1]! >= 100);
  // At most 10 frames start in any one-second window.
  for (const start of starts) assert.ok(starts.filter((other) => other >= start && other < start + 1000).length <= 10);
});

test("the newest waiting frame wins and earlier callers settle with it", async () => {
  const clock = fakeClock();
  const sent: number[] = [];
  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const limiter = new FrameLimiter<number>(async (value) => {
    sent.push(value);
    if (value === 0) await gate;
  }, { minIntervalMs: 100, now: clock.now, sleep: clock.sleep });
  const first = limiter.submit(0);
  const waiting = [1, 2, 3, 4].map((value) => limiter.submit(value));
  release();
  await Promise.all([first, ...waiting]);
  assert.deepEqual(sent, [0, 4]);
});

test("a failed frame rejects its callers and the next frame still goes", async () => {
  const clock = fakeClock();
  const sent: number[] = [];
  const limiter = new FrameLimiter<number>(async (value) => {
    if (value === 1) throw new Error("unplugged");
    sent.push(value);
  }, { minIntervalMs: 50, now: clock.now, sleep: clock.sleep });
  await assert.rejects(limiter.submit(1), /unplugged/);
  await limiter.submit(2);
  assert.deepEqual(sent, [2]);
});

test("close drops the waiting frame and refuses new ones", async () => {
  const clock = fakeClock();
  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const sent: number[] = [];
  const limiter = new FrameLimiter<number>(async (value) => { sent.push(value); await gate; }, {
    minIntervalMs: 10, now: clock.now, sleep: clock.sleep,
  });
  const first = limiter.submit(1);
  const second = limiter.submit(2);
  limiter.close();
  await assert.rejects(second, /closed/);
  release();
  await first;
  await assert.rejects(limiter.submit(3), /closed/);
  assert.deepEqual(sent, [1]);
  assert.throws(() => new FrameLimiter(async () => undefined, { minIntervalMs: -1 }), RangeError);
});

test("an idle limiter sends at once", async () => {
  const clock = fakeClock();
  const starts: number[] = [];
  const limiter = new FrameLimiter<number>(async () => { starts.push(clock.now()); }, {
    minIntervalMs: 100, now: clock.now, sleep: clock.sleep,
  });
  await limiter.submit(1);
  clock.advance(500);
  await limiter.submit(2);
  assert.equal(starts[1]! - starts[0]!, 500);
});
