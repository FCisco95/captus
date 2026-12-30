// Hiding text. A region is reduced to a few coarse colour cells, rounded and jittered, and only
// those cells are ever drawn. Fine detail is thrown away, not smeared, so it cannot be undone.
// No DOM here.

import type { Rect } from "./geometry";

/**
 * Side of one cell in image pixels. At least 16 screen points (about two characters wide) and up
 * to 32 for large areas, so body text and headings both disappear.
 */
export function cellSize(box: Rect, unit: number): number {
  const u = Math.max(1, unit);
  return Math.round(Math.min(32 * u, Math.max(16 * u, Math.min(box.w, box.h) / 2)));
}

export const gridFor = (box: Rect, cell: number) => ({
  cols: Math.max(1, Math.floor(box.w / cell)),
  rows: Math.max(1, Math.floor(box.h / cell)),
});

/** Small seeded generator, so a region keeps the same jitter while it is redrawn. */
function random(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Average an RGBA block into cols x rows opaque RGBA cells. */
export function mosaic(
  data: Uint8ClampedArray,
  width: number,
  height: number,
  cols: number,
  rows: number,
  seed: number,
): Uint8ClampedArray {
  const out = new Uint8ClampedArray(cols * rows * 4);
  const next = random(seed);
  // Sampling every few pixels keeps dragging smooth on large regions.
  const stride = Math.max(1, Math.floor(Math.min(width / cols, height / rows) / 8));
  for (let row = 0; row < rows; row++) {
    const top = Math.floor((row * height) / rows);
    const bottom = Math.floor(((row + 1) * height) / rows);
    for (let col = 0; col < cols; col++) {
      const left = Math.floor((col * width) / cols);
      const right = Math.floor(((col + 1) * width) / cols);
      let r = 0;
      let g = 0;
      let b = 0;
      let n = 0;
      for (let y = top; y < bottom; y += stride) {
        for (let x = left; x < right; x += stride) {
          const i = (y * width + x) * 4;
          r += data[i];
          g += data[i + 1];
          b += data[i + 2];
          n += 1;
        }
      }
      const jitter = Math.round((next() - 0.5) * 20);
      const o = (row * cols + col) * 4;
      // Uint8ClampedArray keeps the results inside 0..255.
      out[o] = Math.round(r / n / 16) * 16 + jitter;
      out[o + 1] = Math.round(g / n / 16) * 16 + jitter;
      out[o + 2] = Math.round(b / n / 16) * 16 + jitter;
      out[o + 3] = 255;
    }
  }
  return out;
}
