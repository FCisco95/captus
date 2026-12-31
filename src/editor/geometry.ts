// Shapes and the geometry behind them. No DOM in this file, so it can be checked on its own.
// All coordinates are pixels of the screenshot as it was opened.

export interface Point {
  x: number;
  y: number;
}

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

interface Base {
  id: number;
}
export type LineShape = Base & { kind: "arrow" | "line"; a: Point; b: Point; color: string; width: number };
export type BoxShape = Base & { kind: "rect" | "ellipse"; box: Rect; color: string; width: number };
export type PathShape = Base & { kind: "pen" | "highlighter"; points: Point[]; color: string; width: number };
export type TextShape = Base & { kind: "text"; at: Point; text: string; color: string; size: number };
export type StepShape = Base & { kind: "step"; at: Point; color: string; radius: number };
/** `solid` covers the box with one flat colour, for secrets: not even its colours remain. */
export type HideShape = Base & { kind: "blur" | "pixelate"; box: Rect; seed: number; solid?: boolean };
export type Shape = LineShape | BoxShape | PathShape | TextShape | StepShape | HideShape;

export interface Doc {
  shapes: Shape[];
  crop: Rect | null;
}

/** Size of a block of text, supplied by the canvas. */
export type Measure = (text: string, size: number) => { w: number; h: number };

export type Handle = "a" | "b" | "nw" | "n" | "ne" | "e" | "se" | "s" | "sw" | "w";
export interface HandlePoint extends Point {
  handle: Handle;
}

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

export const isHiding = (s: Shape): s is HideShape => s.kind === "blur" || s.kind === "pixelate";

/** The highlighter is a much wider stroke than the pen at the same size setting. */
export const strokeWidth = (s: LineShape | BoxShape | PathShape) => (s.kind === "highlighter" ? s.width * 4 : s.width);

export const rectBetween = (a: Point, b: Point): Rect => ({
  x: Math.min(a.x, b.x),
  y: Math.min(a.y, b.y),
  w: Math.abs(b.x - a.x),
  h: Math.abs(b.y - a.y),
});

export const contains = (r: Rect, p: Point) => p.x >= r.x && p.x <= r.x + r.w && p.y >= r.y && p.y <= r.y + r.h;

const inflate = (r: Rect, by: number): Rect => ({ x: r.x - by, y: r.y - by, w: r.w + 2 * by, h: r.h + 2 * by });

/** The whole pixels a rectangle touches, kept inside a width x height image. */
export function pixelRect(r: Rect, width: number, height: number): Rect {
  const x = clamp(Math.floor(r.x), 0, width);
  const y = clamp(Math.floor(r.y), 0, height);
  const right = clamp(Math.ceil(r.x + r.w), 0, width);
  const bottom = clamp(Math.ceil(r.y + r.h), 0, height);
  return { x, y, w: right - x, h: bottom - y };
}

/** `b` moved so that a to b spans a square (or a circle). */
export function squareFrom(a: Point, b: Point): Point {
  const side = Math.max(Math.abs(b.x - a.x), Math.abs(b.y - a.y));
  return { x: a.x + (b.x < a.x ? -side : side), y: a.y + (b.y < a.y ? -side : side) };
}

/** `b` turned to the nearest multiple of 45 degrees around `a`, same distance. */
export function snap45(a: Point, b: Point): Point {
  const step = Math.PI / 4;
  const angle = Math.round(Math.atan2(b.y - a.y, b.x - a.x) / step) * step;
  const length = Math.hypot(b.x - a.x, b.y - a.y);
  return { x: a.x + Math.cos(angle) * length, y: a.y + Math.sin(angle) * length };
}

export function distToSegment(p: Point, a: Point, b: Point): number {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const len2 = dx * dx + dy * dy;
  const t = len2 === 0 ? 0 : clamp(((p.x - a.x) * dx + (p.y - a.y) * dy) / len2, 0, 1);
  return Math.hypot(p.x - a.x - t * dx, p.y - a.y - t * dy);
}

/** Outline of a tapered arrow from `a` to the tip at `b`. The tip is the fourth point. */
export function arrowPoints(a: Point, b: Point, width: number): Point[] {
  const length = Math.hypot(b.x - a.x, b.y - a.y);
  if (length === 0) return [];
  const ux = (b.x - a.x) / length;
  const uy = (b.y - a.y) / length;
  const head = Math.min(width * 4.5, length * 0.6);
  const barb = head * 0.55;
  const neck = Math.min(width * 0.9, barb * 0.5);
  const tail = Math.min(width * 0.3, neck);
  const base = { x: b.x - ux * head, y: b.y - uy * head };
  const side = (o: Point, d: number): Point => ({ x: o.x - uy * d, y: o.y + ux * d });
  return [side(a, tail), side(base, neck), side(base, barb), b, side(base, -barb), side(base, -neck), side(a, -tail)];
}

/** Steps count up in the order they were added. Deleting one renumbers the rest. */
export function stepNumber(shapes: Shape[], id: number): number {
  let n = 0;
  for (const s of shapes) {
    if (s.kind !== "step") continue;
    n += 1;
    if (s.id === id) return n;
  }
  return 0;
}

/** Redactions lie under everything else, so arrows and labels stay sharp. */
export const drawOrder = (shapes: Shape[]): Shape[] => {
  // Blur is made from the original pixels, so it must never land on top of a covered secret.
  const layer = (s: Shape) => (!isHiding(s) ? 2 : s.solid ? 1 : 0);
  return [0, 1, 2].flatMap((n) => shapes.filter((s) => layer(s) === n));
};

export function bounds(s: Shape, measure: Measure): Rect {
  switch (s.kind) {
    case "arrow":
    case "line":
      return rectBetween(s.a, s.b);
    case "rect":
    case "ellipse":
    case "blur":
    case "pixelate":
      return s.box;
    case "pen":
    case "highlighter": {
      let left = Infinity;
      let top = Infinity;
      let right = -Infinity;
      let bottom = -Infinity;
      for (const p of s.points) {
        left = Math.min(left, p.x);
        top = Math.min(top, p.y);
        right = Math.max(right, p.x);
        bottom = Math.max(bottom, p.y);
      }
      return { x: left, y: top, w: right - left, h: bottom - top };
    }
    case "text": {
      const size = measure(s.text, s.size);
      return { x: s.at.x, y: s.at.y, w: size.w, h: size.h };
    }
    case "step":
      return { x: s.at.x - s.radius, y: s.at.y - s.radius, w: 2 * s.radius, h: 2 * s.radius };
  }
}

/** "edge" is a hit on something drawn, "inside" a hit in the empty middle of an outline. */
export function hit(s: Shape, p: Point, tol: number, measure: Measure): "edge" | "inside" | null {
  switch (s.kind) {
    case "arrow":
      return distToSegment(p, s.a, s.b) <= tol + s.width * 1.5 ? "edge" : null;
    case "line":
      return distToSegment(p, s.a, s.b) <= tol + s.width / 2 ? "edge" : null;
    case "pen":
    case "highlighter": {
      const reach = tol + strokeWidth(s) / 2;
      const near = s.points.some((q, i) => distToSegment(p, q, s.points[i + 1] ?? q) <= reach);
      return near ? "edge" : null;
    }
    case "rect": {
      const reach = tol + s.width / 2;
      if (!contains(inflate(s.box, reach), p)) return null;
      const inner = inflate(s.box, -reach);
      return inner.w > 0 && inner.h > 0 && contains(inner, p) ? "inside" : "edge";
    }
    case "ellipse": {
      const rx = s.box.w / 2;
      const ry = s.box.h / 2;
      if (rx <= 0 || ry <= 0) return null;
      const r = Math.hypot((p.x - s.box.x - rx) / rx, (p.y - s.box.y - ry) / ry);
      if (Math.abs(r - 1) * Math.min(rx, ry) <= tol + s.width / 2) return "edge";
      return r < 1 ? "inside" : null;
    }
    case "step":
      return Math.hypot(p.x - s.at.x, p.y - s.at.y) <= s.radius + tol ? "edge" : null;
    case "text":
    case "blur":
    case "pixelate":
      return contains(inflate(bounds(s, measure), tol), p) ? "edge" : null;
  }
}

/** The shape a click picks: the topmost drawn thing, else the topmost outline around the point. */
export function topHit(shapes: Shape[], p: Point, tol: number, measure: Measure): Shape | undefined {
  const fromTop = drawOrder(shapes).reverse();
  return (
    fromTop.find((s) => hit(s, p, tol, measure) === "edge") ?? fromTop.find((s) => hit(s, p, tol, measure) === "inside")
  );
}

export function rectHandles(r: Rect): HandlePoint[] {
  const cx = r.x + r.w / 2;
  const cy = r.y + r.h / 2;
  const right = r.x + r.w;
  const bottom = r.y + r.h;
  return [
    { handle: "nw", x: r.x, y: r.y },
    { handle: "n", x: cx, y: r.y },
    { handle: "ne", x: right, y: r.y },
    { handle: "e", x: right, y: cy },
    { handle: "se", x: right, y: bottom },
    { handle: "s", x: cx, y: bottom },
    { handle: "sw", x: r.x, y: bottom },
    { handle: "w", x: r.x, y: cy },
  ];
}

/** Text and steps have no handles: they move, and the size buttons resize them. */
export function handlePoints(s: Shape, measure: Measure): HandlePoint[] {
  if (s.kind === "text" || s.kind === "step") return [];
  if (s.kind === "arrow" || s.kind === "line") {
    return [
      { handle: "a", ...s.a },
      { handle: "b", ...s.b },
    ];
  }
  return rectHandles(bounds(s, measure));
}

export const handleAt = (handles: HandlePoint[], p: Point, tol: number): Handle | null =>
  handles.find((h) => Math.abs(h.x - p.x) <= tol && Math.abs(h.y - p.y) <= tol)?.handle ?? null;

export function resizeRect(r: Rect, handle: Handle, p: Point): Rect {
  let left = r.x;
  let top = r.y;
  let right = r.x + r.w;
  let bottom = r.y + r.h;
  if (handle === "nw" || handle === "w" || handle === "sw") left = p.x;
  if (handle === "ne" || handle === "e" || handle === "se") right = p.x;
  if (handle === "nw" || handle === "n" || handle === "ne") top = p.y;
  if (handle === "sw" || handle === "s" || handle === "se") bottom = p.y;
  return rectBetween({ x: left, y: top }, { x: right, y: bottom });
}

/** Resize from the shape as it was when the drag began. */
export function resizeShape(s: Shape, handle: Handle, p: Point, measure: Measure): Shape {
  switch (s.kind) {
    case "arrow":
    case "line":
      return handle === "a" ? { ...s, a: p } : { ...s, b: p };
    case "rect":
    case "ellipse":
    case "blur":
    case "pixelate":
      return { ...s, box: resizeRect(s.box, handle, p) };
    case "pen":
    case "highlighter": {
      const from = bounds(s, measure);
      const to = resizeRect(from, handle, p);
      const map = (q: Point) => ({
        x: to.x + (from.w ? ((q.x - from.x) / from.w) * to.w : to.w / 2),
        y: to.y + (from.h ? ((q.y - from.y) / from.h) * to.h : to.h / 2),
      });
      return { ...s, points: s.points.map(map) };
    }
    case "text":
    case "step":
      return s;
  }
}

export function moveShape(s: Shape, dx: number, dy: number): Shape {
  const move = (p: Point) => ({ x: p.x + dx, y: p.y + dy });
  switch (s.kind) {
    case "arrow":
    case "line":
      return { ...s, a: move(s.a), b: move(s.b) };
    case "rect":
    case "ellipse":
    case "blur":
    case "pixelate":
      return { ...s, box: { ...s.box, x: s.box.x + dx, y: s.box.y + dy } };
    case "pen":
    case "highlighter":
      return { ...s, points: s.points.map(move) };
    case "text":
    case "step":
      return { ...s, at: move(s.at) };
  }
}

/** Replace the shape with the same id, or add it on top. */
export function putShape(doc: Doc, shape: Shape): Doc {
  const known = doc.shapes.some((s) => s.id === shape.id);
  return { ...doc, shapes: known ? doc.shapes.map((s) => (s.id === shape.id ? shape : s)) : [...doc.shapes, shape] };
}

export const dropShape = (doc: Doc, id: number): Doc => ({ ...doc, shapes: doc.shapes.filter((s) => s.id !== id) });
