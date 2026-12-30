// The settings window. Every change is saved at once. Owner: the shell builder.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { configGet, configSet } from "../shared/api";
import { isMac, label, record } from "./keys";
import "./style.css";

type ShortcutName = "region" | "fullscreen" | "paste_queue" | "clear_queue" | "record" | "text" | "scroll";
type MouseName = `mouse_${ShortcutName}`;
const mouseOf = (name: ShortcutName) => `mouse_${name}` as MouseName;
const MOUSE_LABELS: Record<string, string> = { X1: "Mouse 4", X2: "Mouse 5" };

interface Config {
  hotkeys: Record<ShortcutName | MouseName, string>;
  after_capture: { copy: boolean; open_editor: boolean; save_dir: string };
  paste: {
    mode: "files" | "sequence" | "stitched";
    clear_after: boolean;
    sequence_delay_ms: number;
    watch_clipboard: boolean;
    auto_queue: boolean;
    pill: "full" | "mini" | "hidden";
  };
  recording: { fps: number; format: string; save_dir: string };
  capture: { detect_windows: boolean; magnifier: boolean; pixel_panels: boolean; split_tall: boolean };
}

interface Status {
  name: ShortcutName | MouseName;
  state: "off" | "active" | "taken" | "duplicate" | "invalid" | "unsupported" | "failed";
}

const STATES: Record<Status["state"], string> = {
  off: "",
  active: "Active",
  taken: "In use by another app",
  duplicate: "Same as another shortcut",
  invalid: "Not a valid shortcut",
  unsupported: "Not built on macOS yet",
  failed: "The system refused it",
};

const read = async () => (await configGet()) as unknown as Config;

/** Each control adds how to show the current settings in itself. */
const painters: ((config: Config) => void)[] = [];
const statusCells = new Map<string, HTMLElement>();
const keyButtons = new Map<ShortcutName, HTMLButtonElement>();
const mouseButtons = new Map<ShortcutName, HTMLButtonElement>();
let recording: ShortcutName | null = null;
let recordingHint = 0;

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Partial<HTMLElementTagNameMap[K]> = {},
  ...children: (Node | string)[]
): HTMLElementTagNameMap[K] {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

const message = el("div", { className: "message", role: "status" });
let messageTimer = 0;
function say(text: string, error = false) {
  message.textContent = text;
  message.classList.toggle("error", error);
  message.classList.add("shown");
  clearTimeout(messageTimer);
  messageTimer = window.setTimeout(() => message.classList.remove("shown"), error ? 6000 : 1200);
}

async function refresh() {
  const [config, status] = await Promise.all([read(), invoke<Status[]>("hotkey_status")]);
  painters.forEach((paint) => paint(config));
  for (const { name, state } of status) {
    const cell = statusCells.get(name);
    if (!cell) continue;
    cell.textContent = STATES[state];
    cell.className = `state ${state}`;
  }
}

// One save at a time, each starting from the latest settings.
let saving = Promise.resolve();
function save(change: (config: Config) => void): Promise<void> {
  saving = saving
    .then(async () => {
      const config = await read();
      change(config);
      await configSet(config as unknown as Record<string, unknown>);
      say("Saved");
    })
    .catch((e) => say(`Not saved: ${e}`, true))
    .then(refresh)
    .catch((e) => say(String(e), true));
  return saving;
}

// ---- recording a shortcut ----
// Click either field of a row, then press keys or a mouse side button. Whatever arrives is
// stored: keys in the keys field, a side button in the mouse field.

async function stopRecording(change?: (config: Config) => void) {
  const name = recording;
  if (!name) return;
  recording = null;
  clearTimeout(recordingHint);
  keyButtons.get(name)!.classList.remove("recording");
  mouseButtons.get(name)!.classList.remove("recording");
  if (change) await save(change);
  // Saving registers everything again; this covers a cancel or a failed save.
  await invoke("hotkeys_resume");
  await refresh();
}

async function startRecording(name: ShortcutName) {
  await stopRecording();
  // Without this the current shortcuts and the side-button hook would swallow the input
  // before the window sees it.
  await invoke("hotkeys_pause");
  recording = name;
  const keys = keyButtons.get(name)!;
  keys.textContent = "Press keys or mouse";
  keys.classList.add("recording");
  mouseButtons.get(name)!.classList.add("recording");
  keys.blur();
  mouseButtons.get(name)!.blur();
  clearTimeout(recordingHint);
  recordingHint = window.setTimeout(() => {
    if (recording === name) {
      say("Nothing arrived yet. If you pressed a mouse button, your mouse software may be keeping it for itself.", true);
    }
  }, 6000);
}

function onKey(event: KeyboardEvent) {
  const name = recording;
  if (!name) return;
  event.preventDefault();
  // Windows reports Print Screen on release only.
  if (event.type === "keyup" && event.code !== "PrintScreen") return;
  const bare = !event.ctrlKey && !event.altKey && !event.metaKey && !event.shiftKey;
  if (bare && event.key === "Escape") return void stopRecording();
  const result = record(event);
  if (!result) return;
  if ("problem" in result) return say(result.problem, true);
  void stopRecording((c) => (c.hotkeys[name] = result.accelerator));
}

/** Browser button 3 is the back side button (mouse 4), 4 the forward one (mouse 5). */
const sideButton = (event: MouseEvent) => (event.button === 3 ? "X1" : event.button === 4 ? "X2" : "");

function onMouseDown(event: MouseEvent) {
  const button = sideButton(event);
  if (button) event.preventDefault();
  const name = recording;
  if (!name) return;
  if (button) {
    return void stopRecording((c) => {
      // One button does one thing: taking it here frees it everywhere else.
      for (const other of keyButtons.keys()) {
        if (c.hotkeys[mouseOf(other)] === button) c.hotkeys[mouseOf(other)] = "";
      }
      c.hotkeys[mouseOf(name)] = button;
    });
  }
  if (event.target !== keyButtons.get(name) && event.target !== mouseButtons.get(name)) void stopRecording();
}

// A side button must never make the settings page go back or forward.
const noNavigation = (event: MouseEvent) => {
  if (sideButton(event)) event.preventDefault();
};

window.addEventListener("keydown", onKey, true);
window.addEventListener("keyup", onKey, true);
window.addEventListener("blur", () => void stopRecording());
window.addEventListener("mousedown", onMouseDown, true);
window.addEventListener("mouseup", noNavigation, true);
window.addEventListener("auxclick", noNavigation, true);

// ---- controls ----

function shortcutRow(name: ShortcutName, title: string) {
  const keys = el("button", { className: "keys", type: "button", title: "Click, then press keys or a mouse button" });
  const mouse = el("button", { className: "keys mouse", type: "button", title: "Click, then press a mouse side button" });
  keys.addEventListener("click", () => void startRecording(name));
  mouse.addEventListener("click", () => void startRecording(name));
  const off = el("button", { className: "off", type: "button", title: "Turn off", ariaLabel: `Turn off ${title}` }, "✕");
  off.addEventListener("click", () =>
    void save((c) => {
      c.hotkeys[name] = "";
      c.hotkeys[mouseOf(name)] = "";
    }),
  );
  const state = el("span", { className: "state" });
  keyButtons.set(name, keys);
  mouseButtons.set(name, mouse);
  statusCells.set(name, state);
  painters.push((c) => {
    if (recording !== name) keys.textContent = label(c.hotkeys[name]);
    const button = c.hotkeys[mouseOf(name)];
    mouse.textContent = MOUSE_LABELS[button] ?? "+ Mouse";
    mouse.classList.toggle("empty", !button);
  });
  return el("div", { className: "row shortcut" }, el("span", {}, title), keys, mouse, off, state);
}

function checkbox(title: string, get: (c: Config) => boolean, set: (c: Config, on: boolean) => void, hint = "") {
  const box = el("input", { type: "checkbox" });
  box.addEventListener("change", () => {
    const on = box.checked;
    void save((c) => set(c, on));
  });
  painters.push((c) => (box.checked = get(c)));
  return el("label", { className: "check" }, box, el("span", {}, title, el("small", {}, hint)));
}

function field(
  title: string,
  input: HTMLInputElement | HTMLSelectElement,
  get: (c: Config) => string,
  set: (c: Config, value: string) => void,
) {
  input.addEventListener("change", () => {
    const value = input.value.trim();
    void save((c) => set(c, value));
  });
  painters.push((c) => {
    // Do not overwrite what is being typed.
    if (document.activeElement !== input) input.value = get(c);
  });
  return el("label", { className: "row field" }, el("span", {}, title), input);
}

const select = (options: [string, string][]) =>
  el("select", {}, ...options.map(([value, text]) => el("option", { value }, text)));

const folder = (placeholder: string) => el("input", { type: "text", placeholder, spellcheck: false });

function pasteMode(mode: Config["paste"]["mode"], title: string, hint: string) {
  const radio = el("input", { type: "radio", name: "mode", value: mode });
  radio.addEventListener("change", () => void save((c) => (c.paste.mode = mode)));
  painters.push((c) => (radio.checked = c.paste.mode === mode));
  return el("label", { className: "check" }, radio, el("span", {}, title, el("small", {}, hint)));
}

const section = (title: string, ...children: (Node | string)[]) =>
  el("section", {}, el("h2", {}, title), ...children);

const delay = el("input", { type: "number", min: "0", max: "5000", step: "50" });
painters.push((c) => (delay.disabled = c.paste.mode !== "sequence"));

document.getElementById("app")!.append(
  el("header", {}, el("h1", {}, "Captus"), el("p", {}, "Changes save as you make them.")),
  section(
    "Shortcuts",
    shortcutRow("region", "Capture region"),
    shortcutRow("fullscreen", "Capture full screen"),
    shortcutRow("text", "Capture text"),
    shortcutRow("scroll", "Scrolling capture"),
    shortcutRow("record", "Record or stop"),
    shortcutRow("paste_queue", "Paste queue"),
    shortcutRow("clear_queue", "Clear queue"),
    el(
      "p",
      { className: "note" },
      "Click a field and press what you want: keys, or a mouse side button. If your mouse software turns a button into a keystroke, that keystroke is recorded instead." +
        (isMac()
          ? ""
          : " To use Print Screen, first turn off “Use the Print screen key to open screen capture” in Windows keyboard settings."),
    ),
  ),
  section(
    "After capture",
    checkbox("Copy to clipboard", (c) => c.after_capture.copy, (c, on) => (c.after_capture.copy = on)),
    checkbox("Open the editor", (c) => c.after_capture.open_editor, (c, on) => (c.after_capture.open_editor = on)),
    field(
      "Save folder",
      folder("Empty: shots are not saved to disk"),
      (c) => c.after_capture.save_dir,
      (c, value) => (c.after_capture.save_dir = value),
    ),
  ),
  section(
    "Paste",
    checkbox(
      "Queue on normal paste",
      (c) => c.paste.auto_queue,
      (c, on) => (c.paste.auto_queue = on),
      "On: your own Ctrl+V pastes every shot taken since the last paste, then the queue empties. Off: Ctrl+V pastes the last shot only.",
    ),
    field(
      "Queue on screen",
      select([["full", "Thumbnails"], ["mini", "Only the count"], ["hidden", "Hidden"]]),
      (c) => c.paste.pill,
      (c, value) => (c.paste.pill = value as Config["paste"]["pill"]),
    ),
    el("h3", {}, "How several shots are pasted"),
    pasteMode("files", "All files at once", "For chat apps and AI tools that take attachments: one paste adds every shot."),
    pasteMode("sequence", "One after another", "For apps that take one image per paste. Raise the delay if some go missing."),
    pasteMode("stitched", "One stitched image", "For places that accept a single picture: all shots joined top to bottom."),
    field("Delay between pastes (ms)", delay, (c) => String(c.paste.sequence_delay_ms), (c, value) => {
      c.paste.sequence_delay_ms = Math.min(5000, Math.max(0, Math.round(Number(value) || 0)));
    }),
    checkbox("Clear the queue after pasting", (c) => c.paste.clear_after, (c, on) => (c.paste.clear_after = on)),
    checkbox(
      "Collect images copied by other apps",
      (c) => c.paste.watch_clipboard,
      (c, on) => (c.paste.watch_clipboard = on),
      "Anything another app copies as an image joins the queue.",
    ),
  ),
  section(
    "Capture",
    checkbox("Detect windows and panels under the pointer", (c) => c.capture.detect_windows, (c, on) => (c.capture.detect_windows = on)),
    checkbox(
      "Find panels inside flat windows (experimental)",
      (c) => c.capture.pixel_panels,
      (c, on) => (c.capture.pixel_panels = on),
      "Splits a virtual machine or a browser page into panels from the picture. It also splits ordinary windows, so a click may select a part instead of the whole window.",
    ),
    checkbox(
      "Cut scrolling captures into readable pieces",
      (c) => c.capture.split_tall,
      (c, on) => (c.capture.split_tall = on),
      "A very tall picture gets shrunk by chat apps and AI tools until the text cannot be read. Pieces stay sharp and paste together.",
    ),
    checkbox("Show the magnifier", (c) => c.capture.magnifier, (c, on) => (c.capture.magnifier = on)),
  ),
  section(
    "Recording",
    field(
      "Frames per second",
      select([["10", "10"], ["15", "15"], ["24", "24"], ["30", "30"], ["60", "60"]]),
      (c) => String(c.recording.fps),
      (c, value) => (c.recording.fps = Number(value)),
    ),
    field(
      "Format",
      select([["mp4", "MP4 video"], ["gif", "GIF"]]),
      (c) => c.recording.format,
      (c, value) => (c.recording.format = value),
    ),
    field(
      "Folder",
      folder("Empty: your Videos folder"),
      (c) => c.recording.save_dir,
      (c, value) => (c.recording.save_dir = value),
    ),
  ),
  message,
);

void listen("config-changed", () => void refresh());
refresh().catch((e) => say(String(e), true));
