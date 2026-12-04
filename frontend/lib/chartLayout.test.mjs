// Run with `npm test` (Node 22.18+ / 24 loads the .ts module natively).
import { test } from "node:test";
import assert from "node:assert/strict";
import { peakCalloutY } from "./chartLayout.ts";

// A 390px phone gives the chart about 316px; the peak is the last bucket, so
// the callout ("peak 4.9K", right-anchored at the spike) and the end label
// ("TOKENS / DAY", right-anchored at W - 4) share a row (#268).
const phone = {
  peakX: 248,
  anchorEnd: true,
  peakLabel: "peak 4.9K",
  baseY: 17,
  endLabels: [{ text: "tokens / day", y: 17 }],
  compact: true,
  W: 316,
  lastX: 252,
  gap: 13,
  maxY: 200,
};

test("phone: the callout moves below the end label it would cover", () => {
  assert.equal(peakCalloutY(phone), 30);
});

test("phone: a callout away from the end label stays put", () => {
  assert.equal(peakCalloutY({ ...phone, peakX: 120 }), 17);
});

test("desktop: end labels start right of the last point, the callout stays", () => {
  assert.equal(peakCalloutY({ ...phone, compact: false, W: 900, peakX: 776, lastX: 780 }), 17);
});

test("moves past a stack of labels, not onto the next one", () => {
  const endLabels = [
    { text: "total", y: 30 },
    { text: "input", y: 43 },
    { text: "output", y: 56 },
  ];
  assert.equal(peakCalloutY({ ...phone, peakX: 300, baseY: 33, endLabels }), 69);
});

test("never drops below maxY", () => {
  assert.equal(peakCalloutY({ ...phone, maxY: 25 }), 25);
});
