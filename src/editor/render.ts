// Canvas drawing: the screenshot, the redactions cut from its original pixels, and the shapes.
// The preview and the saved PNG go through the same `drawScene`.

import {
  arrowPoints,
  drawOrder,
  isHiding,
  pixelRect,
  stepNumber,
  strokeWidth,
  type Doc,
  type HideShape,
  type Measure,
  type Rect,
  type Shape,
} from "./geometry";
import { cellSize, gridFor, mosaic } from "./redact";

export const FONT_FAMILY = `"Segoe UI", system-ui, -apple-system, sans-serif`;
export const LINE_HEIGHT = 1.25;
/** Grey, so a covered secret is easy to see on light and on dark pages. */
const SOLID = "#7c7c80";

const textFont = (size: number) => `600 ${size}px ${FONT_FAMILY}`;

function canvas(width: number, height: number) {
  const el = document.createElement("canvas");
  el.width = width;
  el.height = height;
  return { el, ctx: el.getContext("2d")! };
}

const ruler = canvas(1, 1).ctx;

export const measureText: Measure = (text, size) => {
  ruler.font = textFont(size);
  const lines = text.split("\n");
  return {
    w: Math.ceil(Math.max(...lines.map((line) => ruler.measureText(line).width))),
    h: Math.ceil(lines.length * size * LINE_HEIGHT),
  };
};

/** One opened screenshot, with a cache of its redacted regions. */
export class Picture {
  readonly width: number;
  readonly height: number;
  private source: CanvasRenderingContext2D;
  private cache = new Map<number, { key: string; image: HTMLCanvasElement }>();

  /** `unit` is image pixels per screen point: it scales redactions, strokes and shadows. */
  constructor(
    readonly bitmap: ImageBitmap,
    readonly unit: number,
  ) {
    this.width = bitmap.width;
    this.height = bitmap.height;
    const copy = document.createElement("canvas");
    copy.width = this.width;
    copy.height = this.height;
    this.source = copy.getContext("2d", { willReadFrequently: true })!;
    this.source.drawImage(bitmap, 0, 0);
  }

  redaction(shape: HideShape): { image: HTMLCanvasElement; box: Rect } | null {
    const box = pixelRect(shape.box, this.width, this.height);
    if (box.w < 1 || box.h < 1) return null;
    const key = shape.solid ? `solid:${box.w},${box.h}` : `${shape.kind}:${shape.seed}:${box.x},${box.y},${box.w},${box.h}`;
    let entry = this.cache.get(shape.id);
    if (entry?.key !== key) {
      entry = { key, image: this.redact(shape, box) };
      this.cache.set(shape.id, entry);
    }
    return { image: entry.image, box };
  }

  private redact(shape: HideShape, box: Rect): HTMLCanvasElement {
    if (shape.solid) {
      const flat = canvas(box.w, box.h);
      flat.ctx.fillStyle = SOLID;
      flat.ctx.fillRect(0, 0, box.w, box.h);
      return flat.el;
    }
    const pixels = this.source.getImageData(box.x, box.y, box.w, box.h).data;
    const { cols, rows } = gridFor(box, cellSize(box, this.unit));
    const cells = mosaic(pixels, box.w, box.h, cols, rows, shape.seed);
    const colour = (col: number, row: number) => {
      const i = (row * cols + col) * 4;
      return `rgb(${cells[i]},${cells[i + 1]},${cells[i + 2]})`;
    };
    const out = canvas(box.w, box.h);
    if (shape.kind === "pixelate") {
      for (let row = 0; row < rows; row++) {
        for (let col = 0; col < cols; col++) {
          const x = Math.floor((col * box.w) / cols);
          const y = Math.floor((row * box.h) / rows);
          out.ctx.fillStyle = colour(col, row);
          out.ctx.fillRect(x, y, Math.floor(((col + 1) * box.w) / cols) - x, Math.floor(((row + 1) * box.h) / rows) - y);
        }
      }
      return out.el;
    }
    // Blur: the same cells, stretched smoothly. A ring of repeated edge cells keeps the border
    // solid, and the flat fill underneath means nothing of the original can show through.
    const grid = canvas(cols + 2, rows + 2);
    for (let row = -1; row <= rows; row++) {
      for (let col = -1; col <= cols; col++) {
        grid.ctx.fillStyle = colour(Math.min(cols - 1, Math.max(0, col)), Math.min(rows - 1, Math.max(0, row)));
        grid.ctx.fillRect(col + 1, row + 1, 1, 1);
      }
    }
    out.ctx.fillStyle = colour(Math.floor(cols / 2), Math.floor(rows / 2));
    out.ctx.fillRect(0, 0, box.w, box.h);
    out.ctx.imageSmoothingEnabled = true;
    out.ctx.imageSmoothingQuality = "high";
    out.ctx.drawImage(grid.el, 1, 1, cols, rows, 0, 0, box.w, box.h);
    return out.el;
  }

  dispose() {
    this.cache.clear();
    this.source.canvas.width = this.source.canvas.height = 0;
    this.bitmap.close();
  }
}

function isLight(color: string): boolean {
  const n = parseInt(color.slice(1), 16);
  return 0.2126 * ((n >> 16) & 255) + 0.7152 * ((n >> 8) & 255) + 0.0722 * (n & 255) > 150;
}

/** Shadow values ignore the canvas transform, so they are scaled by hand. */
function shadow(ctx: CanvasRenderingContext2D, scale: number) {
  ctx.shadowColor = "rgba(0,0,0,0.35)";
  ctx.shadowBlur = 5 * scale;
  ctx.shadowOffsetY = 1.5 * scale;
}

function drawShape(ctx: CanvasRenderingContext2D, s: Exclude<Shape, HideShape>, shapes: Shape[], scale: number) {
  ctx.save();
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  ctx.strokeStyle = ctx.fillStyle = s.color;
  switch (s.kind) {
    case "arrow": {
      const points = arrowPoints(s.a, s.b, s.width);
      shadow(ctx, scale);
      ctx.beginPath();
      points.forEach((p, i) => (i ? ctx.lineTo(p.x, p.y) : ctx.moveTo(p.x, p.y)));
      ctx.closePath();
      ctx.fill();
      break;
    }
    case "line":
    case "rect":
    case "ellipse": {
      shadow(ctx, scale);
      ctx.lineWidth = s.width;
      ctx.beginPath();
      if ("a" in s) {
        ctx.moveTo(s.a.x, s.a.y);
        ctx.lineTo(s.b.x, s.b.y);
      } else if (s.kind === "rect") {
        ctx.roundRect(s.box.x, s.box.y, s.box.w, s.box.h, Math.min(s.width, s.box.w / 2, s.box.h / 2));
      } else {
        const rx = s.box.w / 2;
        const ry = s.box.h / 2;
        ctx.ellipse(s.box.x + rx, s.box.y + ry, rx, ry, 0, 0, Math.PI * 2);
      }
      ctx.stroke();
      break;
    }
    case "pen":
    case "highlighter": {
      // One path, so a translucent stroke does not darken where it crosses itself.
      if (s.kind === "highlighter") ctx.globalAlpha = 0.4;
      ctx.lineWidth = strokeWidth(s);
      ctx.beginPath();
      ctx.moveTo(s.points[0].x, s.points[0].y);
      for (const p of s.points.length > 1 ? s.points.slice(1) : s.points) ctx.lineTo(p.x, p.y);
      ctx.stroke();
      break;
    }
    case "text": {
      ctx.font = textFont(s.size);
      ctx.textBaseline = "middle";
      ctx.lineWidth = s.size / 6;
      ctx.strokeStyle = isLight(s.color) ? "rgba(0,0,0,0.8)" : "#ffffff";
      s.text.split("\n").forEach((line, i) => {
        const y = s.at.y + (i + 0.5) * s.size * LINE_HEIGHT;
        shadow(ctx, scale);
        ctx.strokeText(line, s.at.x, y);
        ctx.shadowColor = "transparent";
        ctx.fillText(line, s.at.x, y);
      });
      break;
    }
    case "step": {
      const number = String(stepNumber(shapes, s.id));
      shadow(ctx, scale);
      ctx.beginPath();
      ctx.arc(s.at.x, s.at.y, s.radius, 0, Math.PI * 2);
      ctx.fill();
      ctx.shadowColor = "transparent";
      ctx.lineWidth = Math.max(1.5, s.radius / 8);
      ctx.strokeStyle = isLight(s.color) ? "#111114" : "#ffffff";
      ctx.stroke();
      ctx.fillStyle = ctx.strokeStyle;
      ctx.font = `700 ${s.radius * (number.length > 1 ? 1 : 1.2)}px ${FONT_FAMILY}`;
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(number, s.at.x, s.at.y + s.radius * 0.06);
      break;
    }
  }
  ctx.restore();
}

/** Draw in image coordinates. `zoom` is the scale of the current transform. */
export function drawScene(ctx: CanvasRenderingContext2D, picture: Picture, shapes: Shape[], zoom: number) {
  ctx.drawImage(picture.bitmap, 0, 0);
  for (const s of drawOrder(shapes)) {
    if (isHiding(s)) {
      const hidden = picture.redaction(s);
      if (hidden) ctx.drawImage(hidden.image, hidden.box.x, hidden.box.y);
    } else {
      drawShape(ctx, s, shapes, zoom * picture.unit);
    }
  }
}

/** The finished image as PNG bytes, at the screenshot's own pixel size (or the crop's). */
export function flatten(picture: Picture, doc: Doc): Uint8Array {
  const area = doc.crop ?? { x: 0, y: 0, w: picture.width, h: picture.height };
  const out = canvas(area.w, area.h);
  out.ctx.translate(-area.x, -area.y);
  drawScene(out.ctx, picture, doc.shapes, 1);
  // toDataURL on purpose: toBlob waits for the webview to be idle, which took about a second.
  const base64 = out.el.toDataURL("image/png").split(",")[1];
  if (!base64) throw new Error("the image could not be encoded");
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes;
}
