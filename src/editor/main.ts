// The editor window: what the pointer and keyboard do, and the calls into Rust.
// Everything stays a list of shapes until it is saved.

import "./style.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { shotPng } from "../shared/api";
import {
  bounds,
  contains,
  dropShape,
  handleAt,
  handlePoints,
  hit,
  isHiding,
  moveShape,
  pixelRect,
  putShape,
  rectBetween,
  rectHandles,
  resizeRect,
  resizeShape,
  snap45,
  squareFrom,
  topHit,
  type Doc,
  type Handle,
  type Point,
  type Rect,
  type Shape,
  type TextShape,
} from "./geometry";
import { History } from "./history";
import { drawScene, flatten, LINE_HEIGHT, measureText, Picture } from "./render";
import { ask, asking, buildShell, COLORS, note, questionKey, SIZES, TOOLS, type Choice, type Tool } from "./ui";

type Drag =
  | { kind: "pan"; from: Point; origin: Point }
  | { kind: "draw"; from: Point; shape: Shape }
  | { kind: "move"; from: Point; original: Shape; created: boolean }
  | { kind: "resize"; handle: Handle; original: Shape }
  | { kind: "crop"; from: Point; original: Rect; handle: Handle | "move" | "new" };

const EMPTY: Doc = { shapes: [], crop: null };

const { toolbar, stage, canvas, area, empty } = buildShell(document.getElementById("app")!);
const ctx = canvas.getContext("2d")!;

let shotId = 0; // 0 means nothing is open
let picture: Picture | null = null;
let history = new History<Doc>(EMPTY);
let savedDoc = history.present;
let draft: Doc | null = null; // the document as it looks during a drag
let drag: Drag | null = null;
let tool: Tool = "arrow";
let selected = 0;
let lastShapeId = 0;
let inkColor = COLORS[0].value;
let markerColor = COLORS[2].value;
let sizeIndex = 1;
let editing: { shape: TextShape; before: TextShape | null } | null = null;
let spaceDown = false;
let busy = false;
/** `zoom` is screen pixels per image pixel; `x`, `y` place the image origin on the canvas. */
const view = { zoom: 1, x: 0, y: 0, fit: true };

const dpr = () => window.devicePixelRatio || 1;
const doc = () => draft ?? history.present;
const current = () => history.present.shapes.find((s) => s.id === selected);
const whole = (): Rect => ({ x: 0, y: 0, w: picture!.width, h: picture!.height });
/** What fills the window: the crop, except while cropping. */
const content = (): Rect => (tool !== "crop" && doc().crop) || whole();
/** How close the pointer must be, in image pixels. */
const reach = () => (7 * dpr()) / view.zoom;
const isDirty = () => picture !== null && history.present !== savedDoc;

// ---------------------------------------------------------------- view

let scheduled = false;
function requestRender() {
  if (scheduled) return;
  scheduled = true;
  requestAnimationFrame(render);
}

function fit() {
  const a = content();
  const margin = 32 * dpr();
  view.zoom = Math.max(0.02, Math.min(1, (canvas.width - margin) / a.w, (canvas.height - margin) / a.h));
  view.x = Math.round((canvas.width - a.w * view.zoom) / 2 - a.x * view.zoom);
  view.y = Math.round((canvas.height - a.h * view.zoom) / 2 - a.y * view.zoom);
}

function zoomTo(zoom: number, cx = canvas.width / 2, cy = canvas.height / 2) {
  const next = Math.min(16, Math.max(0.05, zoom));
  view.x = cx - ((cx - view.x) * next) / view.zoom;
  view.y = cy - ((cy - view.y) * next) / view.zoom;
  view.zoom = next;
  view.fit = false;
  requestRender();
}

function fitView() {
  view.fit = true;
  requestRender();
}

const toScreen = (p: Point): Point => ({ x: view.x + p.x * view.zoom, y: view.y + p.y * view.zoom });

function toImage(e: { clientX: number; clientY: number }): Point {
  const box = canvas.getBoundingClientRect();
  return {
    x: ((e.clientX - box.left) * dpr() - view.x) / view.zoom,
    y: ((e.clientY - box.top) * dpr() - view.y) / view.zoom,
  };
}

function render() {
  scheduled = false;
  const box = stage.getBoundingClientRect();
  const width = Math.round(box.width * dpr());
  const height = Math.round(box.height * dpr());
  if (canvas.width !== width || canvas.height !== height) {
    canvas.width = width;
    canvas.height = height;
  }
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, width, height);
  empty.hidden = picture !== null;
  if (!picture) return;
  if (view.fit) fit();

  const d = doc();
  const a = content();
  ctx.save();
  ctx.setTransform(view.zoom, 0, 0, view.zoom, view.x, view.y);
  ctx.imageSmoothingEnabled = view.zoom < 2;
  ctx.imageSmoothingQuality = "high";
  ctx.beginPath();
  ctx.rect(a.x, a.y, a.w, a.h);
  ctx.clip();
  const shapes = editing ? d.shapes.filter((s) => s.id !== editing!.shape.id) : d.shapes;
  drawScene(ctx, picture, shapes, view.zoom);
  ctx.restore();

  if (tool === "crop") drawCrop(d.crop ?? whole());
  else {
    const s = d.shapes.find((shape) => shape.id === selected);
    if (s) drawSelection(s);
  }
  zoomLabel.textContent = `${Math.round(view.zoom * 100)}%`;
  placeText();
}

function drawHandles(points: Point[]) {
  const u = dpr();
  ctx.lineWidth = u;
  ctx.fillStyle = "#ffffff";
  ctx.strokeStyle = "#0a84ff";
  for (const point of points) {
    const p = toScreen(point);
    ctx.fillRect(p.x - 4 * u, p.y - 4 * u, 8 * u, 8 * u);
    ctx.strokeRect(p.x - 4 * u, p.y - 4 * u, 8 * u, 8 * u);
  }
}

function drawSelection(s: Shape) {
  const u = dpr();
  ctx.save();
  if (s.kind !== "arrow" && s.kind !== "line") {
    const b = bounds(s, measureText);
    const p = toScreen(b);
    ctx.lineWidth = u;
    ctx.setLineDash([4 * u, 4 * u]);
    for (const [color, offset] of [["#ffffff", 0], ["#0a84ff", 4 * u]] as const) {
      ctx.strokeStyle = color;
      ctx.lineDashOffset = offset;
      ctx.strokeRect(p.x, p.y, b.w * view.zoom, b.h * view.zoom);
    }
    ctx.setLineDash([]);
  }
  drawHandles(handlePoints(s, measureText));
  ctx.restore();
}

function drawCrop(crop: Rect) {
  const u = dpr();
  const p = toScreen(crop);
  const w = crop.w * view.zoom;
  const h = crop.h * view.zoom;
  ctx.save();
  ctx.fillStyle = "rgba(0,0,0,0.6)";
  ctx.beginPath();
  ctx.rect(0, 0, canvas.width, canvas.height);
  ctx.rect(p.x, p.y, w, h);
  ctx.fill("evenodd");
  ctx.strokeStyle = "#ffffff";
  ctx.lineWidth = u;
  ctx.strokeRect(p.x, p.y, w, h);
  drawHandles(rectHandles(crop));
  const label = `${crop.w} x ${crop.h}`;
  ctx.font = `${12 * u}px system-ui, sans-serif`;
  ctx.fillStyle = "rgba(0,0,0,0.75)";
  ctx.fillRect(p.x + 8 * u, p.y + 8 * u, ctx.measureText(label).width + 12 * u, 20 * u);
  ctx.fillStyle = "#ffffff";
  ctx.textBaseline = "middle";
  ctx.fillText(label, p.x + 14 * u, p.y + 18 * u);
  ctx.restore();
}

// ---------------------------------------------------------------- toolbar state

const zoomLabel = toolbar.querySelector<HTMLButtonElement>('[data-action="zoom"]')!;

function syncUi() {
  const shape = editing?.shape ?? current();
  const color = shape && "color" in shape ? shape.color : tool === "highlighter" ? markerColor : inkColor;
  for (const el of toolbar.querySelectorAll<HTMLButtonElement>("button")) {
    const { tool: t, color: c, size, action } = el.dataset;
    if (t) el.setAttribute("aria-pressed", String(t === tool));
    if (c) el.setAttribute("aria-pressed", String(c === color));
    if (size) el.setAttribute("aria-pressed", String(Number(size) === sizeIndex));
    if (action) el.disabled = !picture || (action === "undo" && !history.canUndo) || (action === "redo" && !history.canRedo);
  }
}

function commit(next: Doc) {
  history.push(next);
  syncUi();
  requestRender();
}

function cancelDrag() {
  drag = null;
  draft = null;
  requestRender();
}

function setTool(next: Tool) {
  commitText();
  cancelDrag();
  if (tool === "crop" || next === "crop") view.fit = true;
  if (next !== "select") selected = 0;
  tool = next;
  syncUi();
  updateCursor();
  requestRender();
}

function setColor(color: string) {
  const target = editing?.shape ?? current();
  if (target ? target.kind === "highlighter" : tool === "highlighter") markerColor = color;
  else inkColor = color;
  if (editing) {
    editing.shape.color = color;
    area.style.color = color;
  } else if (target && "color" in target && target.color !== color) {
    history.push(putShape(history.present, { ...target, color }));
  }
  syncUi();
  requestRender();
}

function setSize(index: number) {
  sizeIndex = Math.min(SIZES.length - 1, Math.max(0, index));
  const size = SIZES[sizeIndex];
  const unit = picture?.unit ?? dpr();
  const target = current();
  if (editing) {
    editing.shape.size = size.text * unit;
  } else if (target && !isHiding(target)) {
    const sized: Shape =
      target.kind === "text"
        ? { ...target, size: size.text * unit }
        : target.kind === "step"
          ? { ...target, radius: size.step * unit }
          : { ...target, width: size.line * unit };
    history.push(putShape(history.present, sized));
  }
  syncUi();
  requestRender();
}

function travel(direction: "undo" | "redo") {
  commitText();
  cancelDrag();
  const crop = history.present.crop;
  history[direction]();
  if (history.present.crop !== crop) view.fit = true;
  if (!current()) selected = 0;
  syncUi();
  requestRender();
}

// ---------------------------------------------------------------- text

function placeText() {
  if (!editing) return;
  const { shape } = editing;
  const scale = view.zoom / dpr();
  const p = toScreen(shape.at);
  const size = measureText(area.value || " ", shape.size);
  area.style.left = `${p.x / dpr()}px`;
  area.style.top = `${p.y / dpr()}px`;
  area.style.fontSize = `${shape.size * scale}px`;
  area.style.lineHeight = String(LINE_HEIGHT);
  area.style.width = `${(size.w + shape.size) * scale}px`;
  area.style.height = `${size.h * scale}px`;
}

function startText(shape: TextShape, before: TextShape | null) {
  editing = { shape: { ...shape }, before };
  selected = 0;
  area.value = shape.text;
  area.style.color = shape.color;
  area.hidden = false;
  placeText();
  area.focus();
  syncUi();
  requestRender();
}

/** Close the text box, keeping what was typed unless `keep` is false. */
function commitText(keep = true) {
  if (!editing) return;
  const { shape, before } = editing;
  const text = area.value.replace(/\s+$/, "");
  editing = null;
  area.hidden = true;
  area.blur();
  if (keep) {
    if (!text) {
      if (before) history.push(dropShape(history.present, before.id));
    } else if (!before || before.text !== text || before.color !== shape.color || before.size !== shape.size) {
      history.push(putShape(history.present, { ...shape, text }));
    }
  }
  syncUi();
  requestRender();
}

area.addEventListener("input", placeText);
area.addEventListener("keydown", (e) => {
  if (e.isComposing) return;
  const save = (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s";
  if ((e.key === "Enter" && !e.shiftKey) || e.key === "Escape" || save) {
    e.preventDefault();
    e.stopPropagation();
    commitText(e.key !== "Escape");
    if (save) void exportImage();
  }
});

// ---------------------------------------------------------------- pointer

function newShape(p: Point): Shape | null {
  const id = ++lastShapeId;
  const unit = picture!.unit;
  const size = SIZES[sizeIndex];
  const width = size.line * unit;
  const box = { x: p.x, y: p.y, w: 0, h: 0 };
  switch (tool) {
    case "arrow":
    case "line":
      return { id, kind: tool, a: p, b: p, color: inkColor, width };
    case "rect":
    case "ellipse":
      return { id, kind: tool, box, color: inkColor, width };
    case "pen":
      return { id, kind: tool, points: [p], color: inkColor, width };
    case "highlighter":
      return { id, kind: tool, points: [p], color: markerColor, width };
    case "blur":
    case "pixelate":
      return { id, kind: tool, box, seed: crypto.getRandomValues(new Uint32Array(1))[0] };
    case "step":
      return { id, kind: tool, at: p, color: inkColor, radius: size.step * unit };
    case "text": {
      const text = size.text * unit;
      // The click lands in the middle of the first line.
      return { id, kind: tool, at: { x: p.x, y: p.y - (text * LINE_HEIGHT) / 2 }, text: "", color: inkColor, size: text };
    }
    default:
      return null;
  }
}

/** The new shape as the pointer is dragged from `from` to `p`. */
function stretch(shape: Shape, from: Point, p: Point, shift: boolean): Shape {
  switch (shape.kind) {
    case "arrow":
    case "line":
      return { ...shape, b: shift ? snap45(from, p) : p };
    case "rect":
    case "ellipse":
    case "blur":
    case "pixelate":
      return { ...shape, box: rectBetween(from, shift ? squareFrom(from, p) : p) };
    case "pen":
    case "highlighter": {
      if (shift) return { ...shape, points: [from, snap45(from, p)] };
      const last = shape.points[shape.points.length - 1];
      return Math.hypot(p.x - last.x, p.y - last.y) * view.zoom < 1 ? shape : { ...shape, points: [...shape.points, p] };
    }
    default:
      return shape;
  }
}

/** A click that barely moved should not leave a shape behind. */
function isTiny(shape: Shape): boolean {
  const min = (4 * dpr()) / view.zoom;
  switch (shape.kind) {
    case "arrow":
    case "line":
      return Math.hypot(shape.b.x - shape.a.x, shape.b.y - shape.a.y) < min;
    case "rect":
    case "ellipse":
    case "blur":
    case "pixelate":
      return shape.box.w < min / 2 || shape.box.h < min / 2;
    default:
      return false;
  }
}

function cropDrag(p: Point): Drag {
  const crop = history.present.crop;
  const original = crop ?? whole();
  const handle = handleAt(rectHandles(original), p, reach() * 1.5);
  return { kind: "crop", from: p, original, handle: handle ?? (crop && contains(crop, p) ? "move" : "new") };
}

function cropTo(d: Extract<Drag, { kind: "crop" }>, p: Point): Rect {
  const { width, height } = picture!;
  if (d.handle === "move") {
    const x = Math.round(Math.min(width - d.original.w, Math.max(0, d.original.x + p.x - d.from.x)));
    const y = Math.round(Math.min(height - d.original.h, Math.max(0, d.original.y + p.y - d.from.y)));
    return { ...d.original, x, y };
  }
  return pixelRect(d.handle === "new" ? rectBetween(d.from, p) : resizeRect(d.original, d.handle, p), width, height);
}

function startDrag(e: PointerEvent): Drag | null {
  if (e.button === 1 || (e.button === 0 && spaceDown)) {
    return { kind: "pan", from: { x: e.clientX, y: e.clientY }, origin: { x: view.x, y: view.y } };
  }
  if (e.button !== 0) return null;
  if (editing) {
    commitText();
    return null;
  }
  const p = toImage(e);
  if (tool === "crop") return cropDrag(p);

  const shape = current();
  if (shape) {
    const handle = handleAt(handlePoints(shape, measureText), p, reach() * 1.5);
    if (handle) return { kind: "resize", handle, original: shape };
  }
  const shapes = history.present.shapes;
  const move = (original: Shape): Drag => {
    selected = original.id;
    return { kind: "move", from: p, original, created: false };
  };
  if (tool === "select") {
    const under = topHit(shapes, p, reach(), measureText);
    if (under) return move(under);
    selected = 0;
    return null;
  }
  // Drawing tools still move the shape that is selected, when the pointer is right on it.
  if (shape && tool !== "pen" && tool !== "highlighter" && hit(shape, p, reach(), measureText) === "edge") {
    return move(shape);
  }
  if (tool === "text" || tool === "step") {
    const same = topHit(shapes, p, reach(), measureText);
    if (same?.kind === "text" && tool === "text") {
      startText(same, same);
      return null;
    }
    if (same?.kind === "step" && tool === "step") return move(same);
  }

  const created = newShape(p);
  if (!created) return null;
  selected = 0;
  if (created.kind === "text") {
    startText(created, null);
    return null;
  }
  if (created.kind === "step") {
    selected = created.id;
    draft = putShape(history.present, created);
    return { kind: "move", from: p, original: created, created: true };
  }
  return { kind: "draw", from: p, shape: created };
}

canvas.addEventListener("pointerdown", (e) => {
  e.preventDefault(); // keeps focus in the text box that this click may open
  if (!picture || busy || drag) return;
  drag = startDrag(e);
  if (drag) canvas.setPointerCapture(e.pointerId);
  syncUi();
  requestRender();
});

canvas.addEventListener("pointermove", (e) => {
  if (!picture) return;
  const p = toImage(e);
  if (!drag) return updateCursor(p);
  switch (drag.kind) {
    case "pan":
      view.x = drag.origin.x + (e.clientX - drag.from.x) * dpr();
      view.y = drag.origin.y + (e.clientY - drag.from.y) * dpr();
      view.fit = false;
      break;
    case "draw":
      drag.shape = stretch(drag.shape, drag.from, p, e.shiftKey);
      draft = putShape(history.present, drag.shape);
      break;
    case "move": {
      const dx = p.x - drag.from.x;
      const dy = p.y - drag.from.y;
      draft = dx || dy || drag.created ? putShape(history.present, moveShape(drag.original, dx, dy)) : null;
      break;
    }
    case "resize":
      draft = putShape(history.present, resizeShape(drag.original, drag.handle, p, measureText));
      break;
    case "crop":
      draft = { ...history.present, crop: cropTo(drag, p) };
      break;
  }
  requestRender();
});

canvas.addEventListener("pointerup", () => {
  const done = drag;
  let next = draft;
  drag = null;
  draft = null;
  requestRender();
  if (!done || done.kind === "pan" || !next) return;
  if (done.kind === "draw") {
    if (isTiny(done.shape)) return;
    // Strokes are not selected, so the next one can start on top of them.
    if (done.shape.kind !== "pen" && done.shape.kind !== "highlighter") selected = done.shape.id;
  }
  if (done.kind === "crop") {
    const crop = next.crop!;
    if (crop.w < 8 || crop.h < 8) return;
    if (crop.w === picture!.width && crop.h === picture!.height) next = { ...next, crop: null };
  }
  commit(next);
});

canvas.addEventListener("pointercancel", cancelDrag);

canvas.addEventListener("dblclick", (e) => {
  if (!picture || tool === "crop" || editing) return;
  const under = topHit(history.present.shapes, toImage(e), reach(), measureText);
  if (under?.kind === "text") startText(under, under);
});

const RESIZE_CURSORS: Record<Handle, string> = {
  nw: "nwse-resize",
  se: "nwse-resize",
  ne: "nesw-resize",
  sw: "nesw-resize",
  n: "ns-resize",
  s: "ns-resize",
  e: "ew-resize",
  w: "ew-resize",
  a: "move",
  b: "move",
};

function updateCursor(p?: Point) {
  let cursor = tool === "select" ? "default" : tool === "text" ? "text" : "crosshair";
  if (spaceDown) cursor = "grab";
  else if (p && picture) {
    const crop = history.present.crop;
    const shape = current();
    const handles = tool === "crop" ? rectHandles(crop ?? whole()) : shape ? handlePoints(shape, measureText) : [];
    const handle = handleAt(handles, p, reach() * 1.5);
    if (handle) cursor = RESIZE_CURSORS[handle];
    else if (tool === "crop") {
      if (crop && contains(crop, p)) cursor = "move";
    } else if (tool === "select") {
      if (topHit(history.present.shapes, p, reach(), measureText)) cursor = "move";
    } else if (shape && tool !== "pen" && tool !== "highlighter" && hit(shape, p, reach(), measureText) === "edge") {
      cursor = "move";
    }
  }
  canvas.style.cursor = cursor;
}

stage.addEventListener(
  "wheel",
  (e) => {
    e.preventDefault();
    if (!picture) return;
    if (e.ctrlKey || e.metaKey) {
      const box = canvas.getBoundingClientRect();
      const at = { x: (e.clientX - box.left) * dpr(), y: (e.clientY - box.top) * dpr() };
      zoomTo(view.zoom * Math.exp(-e.deltaY * 0.002), at.x, at.y);
      return;
    }
    view.x -= (e.shiftKey ? e.deltaY : e.deltaX) * dpr();
    view.y -= (e.shiftKey ? 0 : e.deltaY) * dpr();
    view.fit = false;
    requestRender();
  },
  { passive: false },
);

// A pinch on a Mac trackpad. Other webviews send Ctrl with the wheel instead, handled above.
interface Pinch extends UIEvent {
  scale: number;
  clientX: number;
  clientY: number;
}
let pinchFrom = 1;
for (const type of ["gesturestart", "gesturechange", "gestureend"]) {
  stage.addEventListener(type, (event) => {
    event.preventDefault();
    if (!picture) return;
    const e = event as Pinch;
    if (type === "gesturestart") pinchFrom = view.zoom;
    if (type !== "gesturechange") return;
    const box = canvas.getBoundingClientRect();
    zoomTo(pinchFrom * e.scale, (e.clientX - box.left) * dpr(), (e.clientY - box.top) * dpr());
  });
}

// ---------------------------------------------------------------- save, copy, close

const idHeader = () => ({ headers: { "x-shot-id": String(shotId) } });

/** Run one call into Rust at a time, and say when it fails. */
async function guarded<T>(failure: string, job: () => Promise<T>): Promise<T | undefined> {
  if (!picture || busy) return undefined;
  commitText();
  cancelDrag();
  busy = true;
  try {
    return await job();
  } catch (e) {
    note(`${failure}: ${e}`, true);
    return undefined;
  } finally {
    busy = false;
  }
}

/** "uncopied" means the queue has the new image but the clipboard does not. */
async function save(): Promise<"ok" | "uncopied" | "failed"> {
  const result = await guarded("Not saved", async () => {
    const saving = history.present;
    const png = flatten(picture!, saving);
    const saved = await invoke<{ id: number; warning: string | null }>("editor_save", png, idHeader());
    shotId = saved.id;
    savedDoc = saving;
    if (saved.warning) note(saved.warning, true);
    return saved.warning ? ("uncopied" as const) : ("ok" as const);
  });
  return result ?? "failed";
}

async function done() {
  if (asking() || busy) return;
  if (!picture) return close();
  if ((await save()) === "ok") await close();
}

async function copyImage() {
  await guarded("Not copied", async () => {
    await invoke("editor_copy", flatten(picture!, history.present));
    note("Image copied");
  });
}

async function exportImage() {
  await guarded("Not saved", async () => {
    const png = flatten(picture!, history.present);
    note(`Saved ${await invoke<string>("editor_export", png, idHeader())}`);
  });
}

/** What a document hides: the crop and the redactions. */
const hidden = (d: Doc) => JSON.stringify([d.crop, d.shapes.filter(isHiding)]);

async function copyText() {
  if (!picture || busy) return;
  commitText();
  const now = history.present;
  // Text is read from the queued image, so unsaved redactions must be saved first.
  if ((now.crop || now.shapes.some(isHiding)) && hidden(now) !== hidden(savedDoc)) {
    const choice = await ask("Text is read from the saved screenshot. Save first, so hidden text stays hidden.", [
      { id: "save", label: "Save and copy text", key: "enter" },
      { id: "cancel", label: "Cancel", key: "escape" },
    ]);
    if (choice !== "save" || (await save()) === "failed") return;
  }
  await guarded("Could not copy text", async () => {
    note("Reading text...");
    const found = await invoke<boolean>("ocr_shot", { id: shotId });
    note(found ? "Text copied" : "No text found");
  });
}

/** Cover what looks like a secret with ordinary marks, all in one undo step. */
async function hideSecrets() {
  await guarded("Could not look for secrets", async () => {
    const searched = picture!;
    note("Looking for secrets...");
    // Send the marks that already hide something, so a second run finds only what is left.
    const png = flatten(searched, { shapes: history.present.shapes.filter(isHiding), crop: null });
    const areas = await invoke<Rect[]>("editor_secrets", png);
    if (picture !== searched) return;
    if (!areas.length) return note("No secrets found. This check can miss some, so look before you send.");
    const marks = areas.map((box): Shape => ({ id: ++lastShapeId, kind: "pixelate", box, seed: 0, solid: true }));
    commit({ ...history.present, shapes: [...history.present.shapes, ...marks] });
    const count = marks.length === 1 ? "1 place" : `${marks.length} places`;
    note(`Covered ${count}. This check can miss some, so look before you send.`);
  });
}

/** Show another screenshot, or none. */
function adopt(bitmap: ImageBitmap | null, id: number) {
  picture?.dispose();
  picture = bitmap ? new Picture(bitmap, dpr()) : null;
  shotId = id;
  history = new History<Doc>({ ...EMPTY });
  savedDoc = history.present;
  draft = null;
  drag = null;
  editing = null;
  area.hidden = true;
  selected = 0;
  tool = "arrow";
  view.fit = true;
  syncUi();
  updateCursor();
  requestRender();
}

let wanted = 0;
let opening = false;

async function open(id: number) {
  wanted = id;
  if (opening) return;
  opening = true;
  try {
    for (;;) {
      // Let a save finish first. Asking about changes it is saving, or closing after it, would
      // leave this window empty instead of showing the new shot. The shot being saved can be
      // asked for again too, so wait before comparing.
      while (busy) await new Promise((resolve) => setTimeout(resolve, 20));
      if (!wanted || wanted === shotId) break;
      commitText();
      if (isDirty()) {
        const choice = await ask("Save your changes to the previous screenshot?", UNSAVED);
        if (choice === "keep" || (choice === "save" && (await save()) === "failed")) break;
      }
      const next = wanted;
      const png = new Blob([await shotPng(next)], { type: "image/png" });
      const bitmap = await createImageBitmap(png, { colorSpaceConversion: "none" });
      if (next === wanted) adopt(bitmap, next);
      else bitmap.close();
    }
  } catch (e) {
    note(`Could not open the screenshot: ${e}`, true);
  } finally {
    opening = false;
    wanted = 0;
  }
}

/** Forget the screenshot and hide the window, which is kept for next time. */
async function close() {
  adopt(null, 0);
  render(); // clear now, so the old image does not flash when the window returns
  await new Promise((resolve) => setTimeout(resolve, 30));
  // Another shot is on its way, or already here: hiding now would hide that one.
  if (wanted || picture) return;
  await getCurrentWindow().hide();
  await invoke("editor_closed");
}

const UNSAVED: Choice[] = [
  { id: "save", label: "Save", key: "enter" },
  { id: "discard", label: "Discard", key: "d" },
  { id: "keep", label: "Keep editing", key: "escape" },
];

async function requestClose() {
  if (asking() || busy) return;
  commitText();
  if (isDirty()) {
    const choice = await ask("You have unsaved changes.", UNSAVED);
    if (choice === "keep" || (choice === "save" && (await save()) !== "ok")) return;
  }
  await close();
}

// ---------------------------------------------------------------- toolbar and keys

const ACTIONS: Record<string, () => unknown> = {
  undo: () => travel("undo"),
  redo: () => travel("redo"),
  zoom: () => (view.fit ? zoomTo(1) : fitView()),
  ocr: copyText,
  secrets: hideSecrets,
  copy: copyImage,
  export: exportImage,
  done,
};

// Buttons never take focus, so Enter and Space stay editor keys.
toolbar.addEventListener("mousedown", (e) => e.preventDefault());
toolbar.addEventListener("click", (e) => {
  const button = (e.target as Element).closest("button");
  if (!button || busy) return;
  const { tool: t, color, size, action } = button.dataset;
  if (t) setTool(t as Tool);
  if (color) setColor(color);
  if (size) setSize(Number(size));
  if (action) ACTIONS[action]();
});

const NUDGE: Record<string, [number, number]> = {
  arrowleft: [-1, 0],
  arrowright: [1, 0],
  arrowup: [0, -1],
  arrowdown: [0, 1],
};

window.addEventListener("keydown", (e) => {
  if (questionKey(e) || e.target === area) return;
  const key = e.key.toLowerCase();
  if (e.ctrlKey || e.metaKey) {
    const shortcuts: Record<string, () => unknown> = {
      z: () => travel(e.shiftKey ? "redo" : "undo"),
      y: () => travel("redo"),
      c: copyImage,
      s: exportImage,
      "0": fitView,
      "1": () => zoomTo(1),
      "=": () => zoomTo(view.zoom * 1.25),
      "+": () => zoomTo(view.zoom * 1.25),
      "-": () => zoomTo(view.zoom / 1.25),
    };
    // Also swallow the webview's own reload, find and print keys.
    if (key in shortcuts || "rfpg".includes(key)) e.preventDefault();
    if (picture) shortcuts[key]?.();
    return;
  }
  if (e.altKey) return;
  if (["enter", " ", "f5"].includes(key)) e.preventDefault();
  if (key === "escape") {
    e.preventDefault();
    if (drag) cancelDrag();
    else void requestClose();
    return;
  }
  if (busy) return;
  if (key === "enter") {
    if (!e.repeat) void done();
  } else if (key === " ") {
    spaceDown = true;
    updateCursor();
  } else if (!picture || drag) {
    return;
  } else if (key === "delete" || key === "backspace") {
    e.preventDefault();
    if (current()) commit(dropShape(history.present, selected));
    selected = 0;
  } else if (key in NUDGE) {
    e.preventDefault();
    const shape = current();
    const step = e.shiftKey ? 10 : 1;
    if (shape) commit(putShape(history.present, moveShape(shape, NUDGE[key][0] * step, NUDGE[key][1] * step)));
  } else if (key === "[" || key === "]") {
    setSize(sizeIndex + (key === "]" ? 1 : -1));
  } else if (key === "s") {
    if (!e.repeat) void hideSecrets();
  } else if (COLORS[Number(key) - 1]) {
    setColor(COLORS[Number(key) - 1].value);
  } else {
    const match = TOOLS.find((t) => t.key === key);
    if (match) setTool(match.tool);
  }
});

const releaseSpace = () => {
  spaceDown = false;
  updateCursor();
};
window.addEventListener("keyup", (e) => e.key === " " && releaseSpace());
window.addEventListener("blur", releaseSpace);
window.addEventListener("contextmenu", (e) => e.preventDefault());
window.addEventListener("wheel", (e) => e.ctrlKey && e.preventDefault(), { passive: false });
new ResizeObserver(requestRender).observe(stage);

async function start() {
  syncUi();
  await getCurrentWindow().onCloseRequested((event) => {
    event.preventDefault();
    void requestClose();
  });
  // Listen first, then ask: a shot requested while this page was loading is not missed.
  await listen<number>("editor-load", (event) => void open(event.payload));
  const id = await invoke<number | null>("editor_current");
  if (id) await open(id);
}

void start();
