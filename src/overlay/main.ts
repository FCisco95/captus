// The selection overlay of one screen. Owner: capture (see docs/ARCHITECTURE.md).
//
// Every rectangle here is in physical pixels of the virtual desktop, like in Rust. CSS pixels
// exist only in toPhysical() and place(). With several screens the page the pointer is on leads
// and the others copy its selection through "overlay-sync".
import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";

interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

interface Monitor extends Rect {
  scale: number;
}

/** One screen in points (x, y, width, height) and in physical pixels. */
interface Place {
  points: [number, number, number, number];
  pixels: Rect;
  scale: number;
}

interface Open {
  session: number;
  index: number;
  monitor: Monitor;
  monitors: number;
  /** Every screen, on a Mac with more than one. */
  places: Place[];
  desktop: Rect;
  picks: Rect[];
  cursor: [number, number];
  purpose: "shot" | "text" | "record" | "scroll" | "ask";
  /** What an AI tool asks the user to point at. */
  message: string;
  magnifier: boolean;
}

/** hover: a window is highlighted. drag: drawing a region. adjust: changing it by its handles. */
type Mode = "hover" | "drag" | "adjust";

interface Point {
  x: number;
  y: number;
}

/** What a pressed button is doing. dir is the handle: -1, 0 or 1 per axis; 0,0 moves the whole. */
type Press = { from: Point; kind: "draw" } | { from: Point; kind: "edit"; dir: Point; start: Rect };

interface Sync {
  session: number;
  index: number;
  mode: Mode;
  rect: Rect | null;
}

const DRAG_START = 4; // physical pixels before a click becomes a drag
const LENS_CELLS = 17; // odd, so one pixel is in the middle
const LENS_ZOOM = 8; // CSS pixels per screen pixel

const el = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const frame = el<HTMLCanvasElement>("frame");
const ink = frame.getContext("2d", { alpha: false })!;
const zoom = el<HTMLCanvasElement>("zoom");
const zoomInk = zoom.getContext("2d", { alpha: false })!;
const [box, size, lens, where, asked] = [el("box"), el("size"), el("lens"), el("where"), el("asked")];
const guides = { x: el("guide-x"), y: el("guide-y") };
const shades = { top: el("top"), left: el("left"), right: el("right"), bottom: el("bottom") };

let open: Open | null = null;
let painted = false;
let mode: Mode = "hover";
let rect: Rect | null = null;
let press: Press | null = null;
/** Null while the pointer is on another screen. */
let pointer: Point | null = null;
/** This page leads: the pointer was last used here. */
let leading = false;
let drawQueued = false;

for (const y of [-1, 0, 1]) {
  for (const x of [-1, 0, 1]) {
    if (x === 0 && y === 0) continue;
    const dot = document.createElement("i");
    dot.dataset.x = String(x);
    dot.dataset.y = String(y);
    dot.style.left = `${(x + 1) * 50}%`;
    dot.style.top = `${(y + 1) * 50}%`;
    dot.style.cursor = x === 0 ? "ns-resize" : y === 0 ? "ew-resize" : x === y ? "nwse-resize" : "nesw-resize";
    box.append(dot);
  }
}

// ---- Coordinates

/**
 * Physical pixels per CSS pixel on this screen. The page's own ratio is the screen's scale, plus
 * the Windows "text size" setting that the screen's scale does not include.
 */
const scale = () => window.devicePixelRatio || open?.monitor.scale || 1;

function toPhysical(e: MouseEvent): Point {
  const { monitor, desktop, places } = open!;
  // On a Mac a drag that has gone on to another screen still counts in points: use that screen's
  // scale. On Windows the numbers are right as they are.
  const home = places.find((p) => p.pixels.x === monitor.x && p.pixels.y === monitor.y);
  if (home) {
    const x = home.points[0] + e.clientX;
    const y = home.points[1] + e.clientY;
    const off = ({ points: [left, top, width, height] }: Place) =>
      Math.max(left - x, x - (left + width), 0) + Math.max(top - y, y - (top + height), 0);
    const there = places.reduce((best, p) => (off(p) < off(best) ? p : best), home);
    const { pixels, points } = there;
    return {
      x: clamp(Math.round((x - points[0]) * there.scale) + pixels.x, pixels.x, pixels.x + pixels.width - 1),
      y: clamp(Math.round((y - points[1]) * there.scale) + pixels.y, pixels.y, pixels.y + pixels.height - 1),
    };
  }
  const at = (css: number, origin: number, min: number, length: number) =>
    clamp(Math.round(css * scale()) + origin, min, min + length - 1);
  // During a drag the pointer may be on another screen; the coordinates go on past this one.
  return {
    x: at(e.clientX, monitor.x, desktop.x, desktop.width),
    y: at(e.clientY, monitor.y, desktop.y, desktop.height),
  };
}

/** Put an element over a rectangle that is relative to this screen, in physical pixels. */
function place(node: HTMLElement, x: number, y: number, width: number, height: number) {
  const s = scale();
  node.style.left = `${x / s}px`;
  node.style.top = `${y / s}px`;
  node.style.width = `${Math.max(0, width) / s}px`;
  node.style.height = `${Math.max(0, height) / s}px`;
}

const clamp = (v: number, min: number, max: number) => Math.min(Math.max(v, min), max);
const inside = (r: Rect, p: Point) => p.x >= r.x && p.y >= r.y && p.x < r.x + r.width && p.y < r.y + r.height;

/** Both corner pixels belong to the selection, so the last row and column can be reached. */
const span = (a: Point, b: Point): Rect => ({
  x: Math.min(a.x, b.x),
  y: Math.min(a.y, b.y),
  width: Math.abs(a.x - b.x) + 1,
  height: Math.abs(a.y - b.y) + 1,
});

/** Move or resize `start` by a distance, kept inside the desktop. Crossing an edge flips it. */
function edit(start: Rect, dir: Point, dx: number, dy: number): Rect {
  const d = open!.desktop;
  if (dir.x === 0 && dir.y === 0) {
    return {
      ...start,
      x: clamp(start.x + dx, d.x, d.x + d.width - start.width),
      y: clamp(start.y + dy, d.y, d.y + d.height - start.height),
    };
  }
  const axis = (pos: number, length: number, side: number, by: number, min: number, max: number) => {
    let a = pos;
    let b = pos + length;
    if (side < 0) a = clamp(a + by, min, max);
    if (side > 0) b = clamp(b + by, min, max);
    return [Math.min(a, b), Math.max(1, Math.abs(b - a))];
  };
  const [x, width] = axis(start.x, start.width, dir.x, dx, d.x, d.x + d.width);
  const [y, height] = axis(start.y, start.height, dir.y, dy, d.y, d.y + d.height);
  return { x, y, width, height };
}

// ---- Drawing

function redraw() {
  if (drawQueued) return;
  drawQueued = true;
  requestAnimationFrame(() => {
    drawQueued = false;
    if (!open || !painted) return;
    draw();
    if (leading && open.monitors > 1) {
      void emit("overlay-sync", { session: open.session, index: open.index, mode, rect } satisfies Sync);
    }
  });
}

function draw() {
  const m = open!.monitor;
  // The part of the selection on this screen, relative to it.
  const x0 = rect ? clamp(rect.x - m.x, 0, m.width) : 0;
  const y0 = rect ? clamp(rect.y - m.y, 0, m.height) : 0;
  const x1 = rect ? clamp(rect.x + rect.width - m.x, 0, m.width) : 0;
  const y1 = rect ? clamp(rect.y + rect.height - m.y, 0, m.height) : 0;
  const here = x1 > x0 && y1 > y0;

  if (here) {
    place(shades.top, 0, 0, m.width, y0);
    place(shades.bottom, 0, y1, m.width, m.height - y1);
    place(shades.left, 0, y0, x0, y1 - y0);
    place(shades.right, x1, y0, m.width - x1, y1 - y0);
    // Not clipped: an edge on another screen must not look like an edge here.
    place(box, rect!.x - m.x, rect!.y - m.y, rect!.width, rect!.height);
  } else {
    place(shades.top, 0, 0, m.width, m.height);
    for (const s of [shades.left, shades.right, shades.bottom]) place(s, 0, 0, 0, 0);
  }
  box.hidden = !here;
  box.classList.toggle("adjust", mode === "adjust");

  size.hidden = !here || !leading;
  if (!size.hidden) {
    const verb = { shot: "", text: "Copy text  ", record: "Record  ", scroll: "Scroll  ", ask: "Send to Claude  " }[open!.purpose];
    size.textContent = `${verb}${rect!.width} × ${rect!.height}`;
    // Above the selection, or inside it when there is no room.
    const gap = 8;
    const top = y0 / scale() - size.offsetHeight - gap;
    size.style.left = `${clamp(x0 / scale(), gap, Math.max(gap, innerWidth - size.offsetWidth - gap))}px`;
    size.style.top = `${top >= gap ? top : y0 / scale() + gap}px`;
  }
  // Lines through the pointer while picking, not while adjusting a finished selection.
  const guided = mode !== "adjust" && pointer !== null && inside(m, pointer);
  guides.x.hidden = guides.y.hidden = !guided;
  if (guided) {
    guides.x.style.left = `${(pointer!.x - m.x) / scale()}px`;
    guides.y.style.top = `${(pointer!.y - m.y) / scale()}px`;
  }
  drawLens();
}

function drawLens() {
  const m = open!.monitor;
  const busy = mode !== "adjust" || press !== null;
  lens.hidden = !(open!.magnifier && pointer && inside(m, pointer) && busy);
  if (lens.hidden) return;
  const p = pointer!;
  const cell = Math.round(LENS_ZOOM * scale());
  const side = LENS_CELLS * cell;
  if (zoom.width !== side) {
    zoom.width = zoom.height = side;
    zoom.style.width = zoom.style.height = `${side / scale()}px`;
  }
  const half = (LENS_CELLS - 1) / 2;
  zoomInk.imageSmoothingEnabled = false;
  zoomInk.fillStyle = "#000";
  zoomInk.fillRect(0, 0, side, side);
  zoomInk.drawImage(frame, p.x - m.x - half, p.y - m.y - half, LENS_CELLS, LENS_CELLS, 0, 0, side, side);
  // The crosshair: the row and column of the pixel in the middle, and that pixel itself.
  zoomInk.fillStyle = "rgb(76 157 255 / 35%)";
  zoomInk.fillRect(half * cell, 0, cell, half * cell);
  zoomInk.fillRect(half * cell, (half + 1) * cell, cell, half * cell);
  zoomInk.fillRect(0, half * cell, half * cell, cell);
  zoomInk.fillRect((half + 1) * cell, half * cell, half * cell, cell);
  zoomInk.strokeStyle = "#fff";
  zoomInk.strokeRect(half * cell - 0.5, half * cell - 0.5, cell + 1, cell + 1);
  where.textContent = `${p.x}, ${p.y}`;

  // Below and right of the pointer, on the other side near an edge.
  const gap = 20;
  const cx = (p.x - m.x) / scale();
  const cy = (p.y - m.y) / scale();
  const left = cx + gap + lens.offsetWidth > innerWidth ? cx - gap - lens.offsetWidth : cx + gap;
  const top = cy + gap + lens.offsetHeight > innerHeight ? cy - gap - lens.offsetHeight : cy + gap;
  lens.style.left = `${left}px`;
  lens.style.top = `${top}px`;
}

// ---- Selecting

/** How many steps outward from the smallest panel the mouse wheel has moved. */
let level = 0;
let levelFor = "";
const holds = (outer: Rect, inner: Rect) =>
  outer.x <= inner.x &&
  outer.y <= inner.y &&
  outer.x + outer.width >= inner.x + inner.width &&
  outer.y + outer.height >= inner.y + inner.height;

/** The panel or window under the pointer, else the whole screen. The wheel steps to what holds it. */
function pick(p: Point): Rect | null {
  const { picks, monitor } = open!;
  // No list means the user turned detection off: only dragging selects.
  if (!picks.length) return null;
  const screen = { x: monitor.x, y: monitor.y, width: monitor.width, height: monitor.height };
  const first = picks.find((r) => inside(r, p));
  if (!first) return screen;
  const key = `${first.x},${first.y},${first.width},${first.height}`;
  if (key !== levelFor) {
    levelFor = key;
    level = 0;
  }
  if (level === 0) return first;
  // Everything around it, smallest first: the panels that hold it, its window, the screen.
  const around = picks
    .filter((r) => r !== first && holds(r, first) && (r.width > first.width || r.height > first.height))
    .sort((a, b) => a.width * a.height - b.width * b.height);
  around.push(screen);
  level = Math.min(level, around.length);
  return around[level - 1];
}

/** A wheel sends one event per notch, a trackpad many small ones per swipe: add those up. */
const STEP_TURN = navigator.userAgent.includes("Mac") ? 8 : 0;
const STEP_PAUSE = navigator.userAgent.includes("Mac") ? 180 : 0; // ms
let turned = 0;
let steppedAt = 0;

addEventListener(
  "wheel",
  (e) => {
    if (!open || !painted || mode !== "hover" || !pointer || e.deltaY === 0) return;
    // A turn the other way starts over.
    turned = Math.sign(turned) === Math.sign(e.deltaY) ? turned + e.deltaY : e.deltaY;
    if (Math.abs(turned) < STEP_TURN || e.timeStamp - steppedAt < STEP_PAUSE) return;
    level = Math.max(0, level + (turned < 0 ? 1 : -1));
    turned = 0;
    steppedAt = e.timeStamp;
    track(pointer);
  },
  { passive: true },
);

function track(p: Point) {
  pointer = p;
  leading = true;
  if (press?.kind === "draw") {
    const far = Math.max(Math.abs(p.x - press.from.x), Math.abs(p.y - press.from.y));
    if (mode === "drag" || far >= DRAG_START) {
      mode = "drag";
      rect = span(press.from, p);
    }
  } else if (press?.kind === "edit") {
    rect = edit(press.start, press.dir, p.x - press.from.x, p.y - press.from.y);
  } else if (mode === "hover") {
    rect = pick(p);
  }
  redraw();
}

function confirm(isWindow: boolean) {
  if (!open || !rect) return;
  const { session } = open;
  const chosen = rect;
  close();
  invoke("overlay_confirm", { session, rect: chosen, window: isWindow }).catch((e) => console.error(e));
}

function cancel() {
  if (!open) return;
  const { session } = open;
  close();
  void invoke("overlay_cancel", { session });
}

addEventListener("pointermove", (e) => {
  if (open && painted) track(toPhysical(e));
});

addEventListener("pointerdown", (e) => {
  if (!open || !painted || e.button !== 0) return;
  document.documentElement.setPointerCapture(e.pointerId);
  const from = toPhysical(e);
  const target = e.target as HTMLElement;
  if (mode === "adjust" && rect && box.contains(target)) {
    const dir = { x: Number(target.dataset.x ?? 0), y: Number(target.dataset.y ?? 0) };
    press = { from, kind: "edit", dir, start: rect };
  } else {
    press = { from, kind: "draw" };
  }
  track(from);
});

// Everything ends on release, never on press: the release would otherwise land in the app below.
addEventListener("pointerup", (e) => {
  if (!open || !painted) return;
  if (e.button === 2) return cancel();
  if (e.button !== 0 || !press) return;
  track(toPhysical(e));
  press = null;
  if (mode === "hover") return confirm(true);
  // Releasing confirms. Holding Shift keeps the selection open to adjust it first.
  if (mode === "drag" && !e.shiftKey) return confirm(false);
  mode = "adjust";
  redraw();
});

addEventListener("pointercancel", () => {
  press = null;
  if (mode === "drag") mode = "adjust";
  redraw();
});

addEventListener("dblclick", () => {
  if (mode === "adjust") confirm(false);
});

document.documentElement.addEventListener("pointerleave", () => {
  if (press) return;
  pointer = null;
  if (mode === "hover") rect = null;
  redraw();
});

addEventListener("contextmenu", (e) => e.preventDefault());

const ARROWS: Record<string, Point> = {
  ArrowLeft: { x: -1, y: 0 },
  ArrowRight: { x: 1, y: 0 },
  ArrowUp: { x: 0, y: -1 },
  ArrowDown: { x: 0, y: 1 },
};

addEventListener("keydown", (e) => {
  if (!open || !painted) return;
  const arrow = ARROWS[e.key];
  if (e.key === "Escape") {
    cancel();
  } else if (e.key === "Enter") {
    if (!press) confirm(mode === "hover");
  } else if (arrow && mode === "adjust" && !press && rect) {
    // Arrows move the selection, Shift with arrows moves its bottom right corner.
    const dir = e.shiftKey ? { x: Math.abs(arrow.x), y: Math.abs(arrow.y) } : { x: 0, y: 0 };
    rect = edit(rect, dir, arrow.x, arrow.y);
    leading = true;
    redraw();
  } else if (arrow) {
    // Moves the real pointer; the pointermove that follows does the rest, also during a drag.
    void invoke("overlay_nudge", { dx: arrow.x, dy: arrow.y });
  } else {
    return;
  }
  e.preventDefault();
});

// ---- Opening and closing

/** Resolves after the browser has drawn. The timer covers a window that gets no frames. */
const nextPaint = () =>
  new Promise<void>((done) => {
    setTimeout(done, 150);
    requestAnimationFrame(() => requestAnimationFrame(() => done()));
  });

/** The frozen screen arrives as JPEG strips. The layout is described at encode_strips in overlay.rs. */
function decode(buffer: ArrayBuffer) {
  const head = new DataView(buffer);
  const count = head.getUint32(0, true);
  let at = 4 + count * 8;
  return Promise.all(
    Array.from({ length: count }, async (_, i) => {
      const top = head.getUint32(4 + i * 8, true);
      const from = at;
      at += head.getUint32(8 + i * 8, true);
      const jpeg = new Blob([new Uint8Array(buffer, from, at - from)], { type: "image/jpeg" });
      return { top, image: await createImageBitmap(jpeg, { colorSpaceConversion: "none" }) };
    }),
  );
}

async function start(next: Open) {
  if (open?.session === next.session) return;
  close();
  open = next;
  const { session, monitor } = next;
  const strips = await decode(await invoke<ArrayBuffer>("overlay_frame", { session }));
  if (open?.session !== session) return;
  frame.width = monitor.width;
  frame.height = monitor.height;
  for (const { top, image } of strips) {
    ink.drawImage(image, 0, top);
    image.close();
  }
  fit();
  asked.hidden = next.purpose !== "ask";
  asked.textContent = next.message ? `Claude asks: ${next.message}` : "Claude asks you to pick something";
  painted = true;
  const cursor = { x: next.cursor[0], y: next.cursor[1] };
  if (inside(monitor, cursor)) track(cursor);
  draw();
  await nextPaint();
  if (open?.session === session) await invoke("overlay_ready", { session });
}

/** One canvas pixel on one screen pixel. */
function fit() {
  if (!open) return;
  frame.style.width = `${open.monitor.width / scale()}px`;
  frame.style.height = `${open.monitor.height / scale()}px`;
}

/** Forget the session and the frozen screen. */
function close() {
  open = null;
  painted = false;
  mode = "hover";
  rect = press = pointer = null;
  leading = false;
  frame.width = frame.height = zoom.width = zoom.height = 0;
  box.hidden = size.hidden = lens.hidden = asked.hidden = true;
}

// The window can still be changing size or scale when the frame arrives.
addEventListener("resize", () => {
  if (!open || !painted) return;
  fit();
  redraw();
});

const self = getCurrentWebviewWindow();
const begin = (next: Open) => start(next).catch((e) => console.error("overlay:", e));

await Promise.all([
  self.listen<Open>("overlay-open", (e) => begin(e.payload)),
  self.listen("overlay-close", close),
  listen<Sync>("overlay-sync", ({ payload: p }) => {
    if (!open || p.session !== open.session || p.index === open.index) return;
    // Late news from a screen the pointer has left must not undo the selection here.
    if (press || (leading && p.mode === "hover")) return;
    ({ mode, rect } = p);
    leading = false;
    redraw();
  }),
]);
const waiting = await invoke<Open | null>("overlay_state");
if (waiting) void begin(waiting);
