// Text placement for the chart in components/ChartCanvas.tsx, kept pure so it
// is unit-tested (lib/chartLayout.test.mjs): the browser can hide a collision
// behind the 720px server-render fallback width.

/** About 6px per character for the chart's 9-10px text; overestimates the callout, the safe side. */
export const CHAR_W = 6;

export type EndLabel = { text: string; y: number };

/**
 * Baseline y for the peak callout. When the peak is the last bucket, the
 * callout sits on the same row as the end-of-line labels ("peak 4.9K" over
 * "TOKENS / DAY" on a phone, #268). It moves down past every end label whose
 * box it overlaps, rechecking after each move, and stops above the x axis.
 */
export function peakCalloutY(o: {
  /** callout x and anchor as rendered */
  peakX: number;
  anchorEnd: boolean;
  peakLabel: string;
  /** y(peakValue) - 7, where it sits without a collision */
  baseY: number;
  endLabels: EndLabel[];
  /** compact: end labels are right-anchored at W - 4; else they start at lastX + 6 */
  compact: boolean;
  W: number;
  lastX: number;
  gap: number;
  /** lowest baseline allowed (keeps clear of the x-axis labels) */
  maxY: number;
}): number {
  const w = o.peakLabel.length * CHAR_W;
  const [pl, pr] = o.anchorEnd ? [o.peakX - w, o.peakX] : [o.peakX, o.peakX + w];
  const boxes = o.endLabels
    .map((l) => {
      const lw = l.text.length * CHAR_W;
      const left = o.compact ? o.W - 4 - lw : o.lastX + 6;
      return { left, right: left + lw, y: l.y };
    })
    .filter((b) => b.left < pr && b.right > pl);
  let y = o.baseY;
  for (let i = 0; i <= boxes.length; i++) {
    const hit = boxes.find((b) => Math.abs(b.y - y) < o.gap);
    if (!hit) break;
    y = hit.y + o.gap;
  }
  return Math.min(y, o.maxY);
}
