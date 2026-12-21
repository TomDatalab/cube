// What uPlot does not draw by itself: bubbles, candles, boxes and heat map cells, drawn on its
// canvas once it has laid out the axes (its `draw` hook), in canvas pixels.

import type uPlot from 'uplot';

type Plot = Pick<uPlot, 'ctx' | 'data' | 'bbox' | 'valToPos'>;

const X = (u: Plot, v: number) => u.valToPos(v, 'x', true);
const Y = (u: Plot, v: number, scale = 'y') => u.valToPos(v, scale, true);

/** Within the plot area only. */
function clipped(u: Plot, draw: () => void) {
  const { ctx, bbox } = u;
  ctx.save();
  ctx.beginPath();
  ctx.rect(bbox.left, bbox.top, bbox.width, bbox.height);
  ctx.clip();
  draw();
  ctx.restore();
}

/** The width of a mark: most of the room between two X values, at least a pixel. */
function markWidth(u: Plot, share = 0.7) {
  const xs = u.data[0] as number[];
  if (xs.length < 2) return Math.max(2, u.bbox.width * 0.1);
  const room = Math.abs(X(u, xs[xs.length - 1]) - X(u, xs[0])) / (xs.length - 1);
  return Math.max(1, room * share);
}

/** A circle per point with a value; its area follows `sizes`. */
export function drawBubbles(u: Plot, sizes: (number | null)[], color: string) {
  const xs = u.data[0] as number[];
  const ys = u.data[1] as (number | null)[];
  const known = sizes.filter((s): s is number => s !== null && Number.isFinite(s));
  const top = known.length ? Math.max(...known.map(Math.abs)) || 1 : 1;
  const maxR = Math.max(4, Math.min(u.bbox.width, u.bbox.height) / 20);
  clipped(u, () => {
    const { ctx } = u;
    ctx.fillStyle = /^#[0-9a-f]{6}$/i.test(color) ? `${color}99` : color;
    ctx.strokeStyle = color;
    ctx.lineWidth = 1;
    for (let i = 0; i < xs.length; i += 1) {
      const y = ys[i];
      if (y === null || y === undefined) continue;
      const size = sizes[i] ?? 0;
      const r = Math.max(1.5, Math.sqrt(Math.abs(size) / top) * maxR);
      ctx.beginPath();
      ctx.arc(X(u, xs[i]), Y(u, y), r, 0, 2 * Math.PI);
      ctx.fill();
      ctx.stroke();
    }
  });
}

/** Open, high, low, close in data[1..4]: a wick from low to high, a body from open to close. */
export function drawCandles(u: Plot, up: string, down: string) {
  const [xs, open, high, low, close] = u.data as unknown as (number | null)[][];
  const w = markWidth(u);
  clipped(u, () => {
    const { ctx } = u;
    ctx.lineWidth = 1;
    for (let i = 0; i < xs.length; i += 1) {
      const o = open[i]; const h = high[i]; const l = low[i]; const c = close[i];
      if ([o, h, l, c].some((v) => v === null || v === undefined)) continue;
      const color = (c as number) >= (o as number) ? up : down;
      const x = X(u, xs[i] as number);
      ctx.strokeStyle = color;
      ctx.fillStyle = color;
      ctx.beginPath();
      ctx.moveTo(x, Y(u, h as number));
      ctx.lineTo(x, Y(u, l as number));
      ctx.stroke();
      const top = Math.min(Y(u, o as number), Y(u, c as number));
      const height = Math.max(1, Math.abs(Y(u, o as number) - Y(u, c as number)));
      ctx.fillRect(x - w / 2, top, w, height);
    }
  });
}

/** Minimum, lower quartile, median, upper quartile, maximum in data[1..5]. */
export function drawBoxes(u: Plot, color: string) {
  const [xs, min, q1, median, q3, max] = u.data as unknown as (number | null)[][];
  const w = markWidth(u, 0.6);
  clipped(u, () => {
    const { ctx } = u;
    ctx.lineWidth = 1;
    ctx.strokeStyle = color;
    for (let i = 0; i < xs.length; i += 1) {
      const v = [min[i], q1[i], median[i], q3[i], max[i]];
      if (v.some((n) => n === null || n === undefined)) continue;
      const [lo, a, m, b, hi] = (v as number[]).map((n) => Y(u, n));
      const x = X(u, xs[i] as number);
      ctx.beginPath();
      ctx.moveTo(x, lo); ctx.lineTo(x, a);
      ctx.moveTo(x, b); ctx.lineTo(x, hi);
      ctx.moveTo(x - w / 4, lo); ctx.lineTo(x + w / 4, lo);
      ctx.moveTo(x - w / 4, hi); ctx.lineTo(x + w / 4, hi);
      ctx.stroke();
      const top = Math.min(a, b);
      ctx.fillStyle = /^#[0-9a-f]{6}$/i.test(color) ? `${color}55` : color;
      ctx.fillRect(x - w / 2, top, w, Math.max(1, Math.abs(b - a)));
      ctx.strokeRect(x - w / 2, top, w, Math.max(1, Math.abs(b - a)));
      ctx.beginPath();
      ctx.lineWidth = 2;
      ctx.moveTo(x - w / 2, m); ctx.lineTo(x + w / 2, m);
      ctx.stroke();
      ctx.lineWidth = 1;
    }
  });
}

const hex2 = (n: number) => Math.round(Math.min(255, Math.max(0, n))).toString(16).padStart(2, '0');

/** A cell per value: X by the room between X values, Y a category's row; the higher the value,
 * the stronger the palette's color. */
export function drawHeat(u: Plot, values: (number | null)[], range: [number, number], color: string) {
  const [xs, ys] = u.data as unknown as number[][];
  const distinct = [...new Set(xs)];
  const room = distinct.length > 1
    ? Math.abs(X(u, distinct[distinct.length - 1]) - X(u, distinct[0])) / (distinct.length - 1)
    : u.bbox.width * 0.5;
  const w = Math.max(1, room);
  const h = Math.max(1, Math.abs(Y(u, 0.5) - Y(u, -0.5)));
  const [lo, hi] = range;
  const hex = /^#[0-9a-f]{6}$/i.test(color);
  clipped(u, () => {
    const { ctx } = u;
    for (let i = 0; i < xs.length; i += 1) {
      const v = values[i];
      if (v === null || v === undefined) continue;
      const t = hi > lo ? (v - lo) / (hi - lo) : 1;
      // #rrggbbaa; another color form is made see-through by the canvas.
      if (hex) ctx.fillStyle = `${color}${hex2(40 + t * 215)}`;
      else {
        ctx.fillStyle = color;
        ctx.globalAlpha = (40 + t * 215) / 255;
      }
      ctx.fillRect(X(u, xs[i]) - w / 2, Y(u, ys[i]) - h / 2, w, h);
    }
    ctx.globalAlpha = 1;
  });
}
