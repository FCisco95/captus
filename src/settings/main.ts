// The settings window. Every change is saved at once. Owner: the shell builder.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { configGet, configSet } from "../shared/api";
import { isMac, label, record } from "./keys";
import "./style.css";

type ShortcutName = "region" | "fullscreen" | "paste_queue" | "clear_queue" | "record" | "text";
type MouseName = "mouse_region" | "mouse_paste_queue";

interface Config {
  hotkeys: Record<ShortcutName | MouseName, string>;
  after_capture: { copy: boolean; open_editor: boolean; save_dir: string };
  paste: {
    mode: "files" | "sequence" | "stitched";
    clear_after: boolean;
    sequence_delay_ms: number;
    watch_clipboard: boolean;
  };
  recording: { fps: number; format: string; save_dir: string };
  capture: { detect_windows: boolean; magnifier: boolean };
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
let recording: ShortcutName | null = null;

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

async function stopRecording(accelerator?: string) {
  const name = recording;
  if (!name) return;
  recording = null;
  keyButtons.get(name)!.classList.remove("recording");
  if (accelerator !== undefined) await save((c) => (c.hotkeys[name] = accelerator));
  // Saving registers everything again; this covers a cancel or a failed save.
  await invoke("hotkeys_resume");
  await refresh();
}

async function startRecording(name: ShortcutName) {
  await stopRecording();
  // Without this the current shortcuts would swallow the keys before the window sees them.
  await invoke("hotkeys_pause");
  recording = name;
  const button = keyButtons.get(name)!;
  button.textContent = "Press the keys (Esc cancels)";
  button.classList.add("recording");
  button.blur();
}

function onKey(event: KeyboardEvent) {
  if (!recording) return;
  event.preventDefault();
  // Windows reports Print Screen on release only.
  if (event.type === "keyup" && event.code !== "PrintScreen") return;
  const bare = !event.ctrlKey && !event.altKey && !event.metaKey && !event.shiftKey;
  if (bare && event.key === "Escape") return void stopRecording();
  if (bare && (event.key === "Backspace" || event.key === "Delete")) return void stopRecording("");
  const result = record(event);
  if (!result) return;
  if ("problem" in result) return say(result.problem, true);
  void stopRecording(result.accelerator);
}

window.addEventListener("keydown", onKey, true);
window.addEventListener("keyup", onKey, true);
window.addEventListener("blur", () => void stopRecording());
window.addEventListener("mousedown", (event) => {
  if (recording && event.target !== keyButtons.get(recording)) void stopRecording();
});

// ---- controls ----

function shortcutRow(name: ShortcutName, title: string) {
  const button = el("button", { className: "keys", type: "button" });
  button.addEventListener("click", () => void startRecording(name));
  const off = el("button", { className: "off", type: "button", title: "Turn off", ariaLabel: `Turn off ${title}` }, "✕");
  off.addEventListener("click", () => void save((c) => (c.hotkeys[name] = "")));
  const state = el("span", { className: "state" });
  keyButtons.set(name, button);
  statusCells.set(name, state);
  painters.push((c) => {
    if (recording !== name) button.textContent = label(c.hotkeys[name]);
  });
  return el("div", { className: "row shortcut" }, el("span", {}, title), button, off, state);
}

function mouseRow(name: MouseName, other: MouseName, title: string) {
  const select = el(
    "select",
    { ariaLabel: title },
    el("option", { value: "" }, "Off"),
    el("option", { value: "X1" }, "Mouse 4 (back)"),
    el("option", { value: "X2" }, "Mouse 5 (forward)"),
  );
  select.addEventListener("change", () => {
    const value = select.value;
    // One button does one thing: taking it here frees it there.
    void save((c) => {
      c.hotkeys[name] = value;
      if (value && c.hotkeys[other] === value) c.hotkeys[other] = "";
    });
  });
  const state = el("span", { className: "state" });
  statusCells.set(name, state);
  painters.push((c) => (select.value = c.hotkeys[name]));
  return el("div", { className: "row shortcut" }, el("span", {}, title), select, el("span"), state);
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
    shortcutRow("record", "Record or stop"),
    shortcutRow("paste_queue", "Paste queue"),
    shortcutRow("clear_queue", "Clear queue"),
    el("h3", {}, "Mouse side buttons"),
    mouseRow("mouse_region", "mouse_paste_queue", "Capture region"),
    mouseRow("mouse_paste_queue", "mouse_region", "Paste queue"),
    el(
      "p",
      { className: "note" },
      "If your mouse software turns a side button into a keystroke, record that keystroke above instead." +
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
