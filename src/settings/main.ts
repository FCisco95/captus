// The settings window. Every change is saved at once. Owner: the shell builder.
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { configGet, configSet } from "../shared/api";
import { isMac, label, record } from "./keys";
import appIcon from "../../src-tauri/icons/64x64.png";
import "./style.css";

type ShortcutName =
  | "region" | "last_region" | "fullscreen" | "paste_queue" | "clear_queue" | "record" | "text" | "scroll" | "bring_back" | "note" | "paste";
type MouseName = `mouse_${ShortcutName}`;
const mouseOf = (name: ShortcutName) => `mouse_${name}` as MouseName;
const MOUSE_LABELS: Record<string, string> = { X1: "Mouse 4", X2: "Mouse 5" };
/** Key codes of the keys that mice usually type. */
const TYPED: Record<string, string> = {
  0: "A", 6: "Z", 7: "X", 8: "C", 9: "V", 13: "W", 16: "Y", 17: "T",
  30: "]", 33: "[", 53: "Esc", 123: "←", 124: "→", 125: "↓", 126: "↑",
};
/** "Key:1:9" is a mouse button that types Ctrl+V (macOS). */
function mouseLabel(value: string) {
  const typed = /^Key:(\d+):(\d+)$/.exec(value);
  if (!typed) return MOUSE_LABELS[value];
  const signs = ["⌃", "⌥", "⇧", "⌘"].filter((_, i) => Number(typed[1]) & (1 << i)).join("");
  return `Mouse ${signs}${TYPED[typed[2]] ?? ` key ${typed[2]}`}`;
}

interface Config {
  hotkeys: Record<ShortcutName | MouseName, string>;
  after_capture: { copy: boolean; open_editor: boolean; save_dir: string; keep_days: number; ask_note: boolean };
  paste: {
    mode: "files" | "sequence" | "stitched";
    clear_after: boolean;
    sequence_delay_ms: number;
    watch_clipboard: boolean;
    auto_queue: boolean;
    pill: "full" | "mini" | "hidden";
  };
  recording: { fps: number; format: string; save_dir: string };
  agent: { allow: boolean; hidden: string[] };
  capture: { detect_windows: boolean; magnifier: boolean; pixel_panels: boolean; split_tall: boolean };
}

interface Status {
  name: ShortcutName | MouseName;
  state: "off" | "active" | "taken" | "duplicate" | "invalid" | "needs_permission" | "failed";
}

const STATES: Record<Status["state"], string> = {
  off: "Off",
  active: "Active",
  taken: "in use by another app",
  duplicate: "same as another action",
  invalid: "not a valid shortcut",
  needs_permission: "needs the Accessibility permission",
  failed: "the system refused it",
};

const read = async () => (await configGet()) as unknown as Config;

/** Each control adds how to show the current settings in itself. */
const painters: ((config: Config) => void)[] = [];
const statusCells = new Map<ShortcutName, HTMLElement>();
const titles = new Map<ShortcutName, string>();
const keyButtons = new Map<ShortcutName, HTMLButtonElement>();
const mouseButtons = new Map<ShortcutName, HTMLButtonElement>();
let recording: ShortcutName | null = null;
/** Which of the two fields was clicked: Delete clears that one. */
let recordingMouse = false;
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

const message = el("div", { className: "toast", role: "status" });
let messageTimer = 0;
function say(text: string, error = false, ms = error ? 6000 : 1200) {
  message.textContent = text;
  message.classList.toggle("error", error);
  message.classList.add("shown");
  clearTimeout(messageTimer);
  messageTimer = window.setTimeout(() => message.classList.remove("shown"), ms);
}

/** What the user allowed on a Mac. Null on Windows, which has nothing to ask for. */
interface Granted {
  screen: boolean;
  accessibility: boolean;
  login: boolean;
}
const granted = async () => (isMac() ? await invoke<Granted>("permissions_status") : null);
const grantPainters: ((now: Granted) => void)[] = [];
async function refreshGranted() {
  const now = await granted();
  if (now) grantPainters.forEach((paint) => paint(now));
  return now;
}

async function refresh() {
  void refreshGranted();
  const [config, status] = await Promise.all([read(), invoke<Status[]>("hotkey_status")]);
  painters.forEach((paint) => paint(config));
  const states = new Map(status.map((s) => [s.name, s.state]));
  const works = (state: Status["state"]) => state === "off" || state === "active";
  for (const [name, cell] of statusCells) {
    const keys = states.get(name) ?? "off";
    const mouse = states.get(mouseOf(name)) ?? "off";
    // Each problem says which of the two fields it is about; one can work while the other does not.
    const problems: string[] = [];
    if (keys === "duplicate") {
      const holder = [...titles.keys()].find(
        (other) => other !== name && config.hotkeys[other] === config.hotkeys[name] && states.get(other) !== "duplicate",
      );
      problems.push(holder ? `Keys do nothing: “${titles.get(holder)}” has them` : `Keys: ${STATES[keys]}`);
    } else if (!works(keys)) problems.push(`Keys: ${STATES[keys]}`);
    if (!works(mouse)) problems.push(`Mouse: ${STATES[mouse]}`);
    const state = !works(keys) ? keys : !works(mouse) ? mouse : keys === "active" ? keys : mouse;
    cell.textContent = problems.join(". ") || STATES[state];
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

async function startRecording(name: ShortcutName, onMouse: boolean) {
  await stopRecording();
  // Without this the current shortcuts and the side-button hook would swallow the input
  // before the window sees it.
  await invoke("hotkeys_pause");
  recording = name;
  recordingMouse = onMouse;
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
  if (bare && (event.key === "Backspace" || event.key === "Delete")) {
    const field = recordingMouse ? mouseOf(name) : name;
    return void stopRecording((c) => (c.hotkeys[field] = ""));
  }
  const result = record(event);
  if (!result) return;
  if ("problem" in result) return say(result.problem, true);
  void stopRecording((c) => (c.hotkeys[name] = result.accelerator));
}

/** Browser button 3 is the back side button (mouse 4), 4 the forward one (mouse 5). */
const sideButton = (event: MouseEvent) => (event.button === 3 ? "X1" : event.button === 4 ? "X2" : "");

function takeButton(button: string) {
  const name = recording;
  if (!name) return;
  let from = "";
  void stopRecording((c) => {
    // One button does one thing: taking it here frees it everywhere else.
    for (const other of keyButtons.keys()) {
      if (other === name || c.hotkeys[mouseOf(other)] !== button) continue;
      c.hotkeys[mouseOf(other)] = "";
      from = titles.get(other) ?? "";
    }
    c.hotkeys[mouseOf(name)] = button;
  }).then(() => {
    if (from) say(`Saved. ${mouseLabel(button)} no longer does “${from}”`, false, 6000);
  });
}

// A mouse button that types keys never reaches this window: Rust tells it from the keyboard.
void listen<string>("mouse-recorded", (event) => takeButton(event.payload));

function onMouseDown(event: MouseEvent) {
  const button = sideButton(event);
  if (button) event.preventDefault();
  const name = recording;
  if (!name) return;
  if (button) return takeButton(button);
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
// Every setting is a row with data-label: the search box matches on it.

let ids = 0;
const nextId = () => `setting-${++ids}`;

/** The name and a short hint on the left, the control on the right. */
function row(title: string, hint: string | Node, controls: Node[], forId = "", kind = "") {
  const name = forId
    ? el("label", { className: "set-name", htmlFor: forId }, title)
    : el("span", { className: "set-name" }, title);
  const node = el(
    "div",
    { className: `set-row ${kind}` },
    el("div", { className: "set-text" }, name, el("p", {}, hint)),
    el("div", { className: "set-control" }, ...controls),
  );
  node.dataset.label = title;
  return node;
}

function shortcutRow(name: ShortcutName, title: string) {
  const keys = el("button", { className: "btn keys", type: "button", title: "Click, then press keys or a mouse button" });
  const mouse = el("button", { className: "btn keys mouse", type: "button", title: "Click, then press a mouse side button" });
  keys.addEventListener("click", () => void startRecording(name, false));
  mouse.addEventListener("click", () => void startRecording(name, true));
  const off = el(
    "button",
    { className: "btn btn-quiet turn-off", type: "button", title: "Turn off", ariaLabel: `Turn off ${title}` },
    "✕",
  );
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
  titles.set(name, title);
  painters.push((c) => {
    if (recording !== name) keys.textContent = label(c.hotkeys[name]);
    keys.classList.toggle("empty", !c.hotkeys[name]);
    const button = c.hotkeys[mouseOf(name)];
    mouse.textContent = mouseLabel(button) ?? "+ Mouse";
    mouse.classList.toggle("empty", !button);
    // Dimmed, not disabled: a disabled button would swallow a side button while recording.
    off.classList.toggle("idle", !button && !c.hotkeys[name]);
  });
  return row(title, state, [keys, mouse, off], "", "shortcut");
}

function toggle(title: string, hint: string, get: (c: Config) => boolean, set: (c: Config, on: boolean) => void) {
  const box = el("input", { type: "checkbox", className: "switch", id: nextId() });
  box.setAttribute("role", "switch");
  box.addEventListener("change", () => {
    const on = box.checked;
    void save((c) => set(c, on));
  });
  painters.push((c) => (box.checked = get(c)));
  return row(title, hint, [box], box.id);
}

function field(
  title: string,
  hint: string,
  input: HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement,
  get: (c: Config) => string,
  set: (c: Config, value: string) => void,
  problem: (value: string) => string = () => "",
) {
  input.id = nextId();
  let typing = 0;
  let shown = "";
  const commit = (finished: boolean) => {
    clearTimeout(typing);
    const value = input.value.trim();
    if (value === shown) return;
    const wrong = problem(value);
    if (wrong) return finished ? say(`Not saved: ${wrong}`, true) : undefined;
    shown = value;
    void save((c) => set(c, value));
  };
  input.addEventListener("change", () => commit(true));
  // Closing the window sends no "change", so a pause in the typing saves too.
  input.addEventListener("input", () => {
    clearTimeout(typing);
    if (!(input instanceof HTMLSelectElement)) typing = window.setTimeout(() => commit(false), 800);
  });
  painters.push((c) => {
    const value = get(c);
    // What is really saved, so leaving the field tries again after a save that failed.
    shown = value;
    // Do not overwrite what is being typed.
    if (document.activeElement === input && !(input instanceof HTMLSelectElement)) return;
    // A value set by hand in the file, such as 25 frames, would leave the list blank.
    if (input instanceof HTMLSelectElement && ![...input.options].some((o) => o.value === value)) {
      input.add(new Option(value, value));
    }
    input.value = value;
  });
  let control: HTMLElement = input;
  if (input instanceof HTMLSelectElement) {
    control = el("span", { className: "select-wrap" }, input);
    control.insertAdjacentHTML("beforeend", '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 9l6 6 6-6"/></svg>');
  }
  return row(title, hint, [control], input.id);
}

const select = (options: [string, string][]) =>
  el("select", {}, ...options.map(([value, text]) => el("option", { value }, text)));

/** A folder is saved as typed, so it must not depend on where Captus was started. */
const folderProblem = (value: string) =>
  !value || (isMac() ? /^(\/|~(\/|$))/ : /^(~?[\\/]|~$|[a-z]:[\\/])/i).test(value) ? "" : `write the whole path, such as ${isMac() ? "~/Pictures/Shots" : "C:\\Shots"}`;

const folder = (placeholder: string) => el("input", { type: "text", className: "input", placeholder, spellcheck: false });

function pasteMode(mode: Config["paste"]["mode"], title: string, hint: string) {
  const radio = el("input", { type: "radio", className: "radio", name: "mode", value: mode });
  radio.addEventListener("change", () => void save((c) => (c.paste.mode = mode)));
  painters.push((c) => (radio.checked = c.paste.mode === mode));
  const node = el("label", { className: "choice" }, radio, el("span", {}, el("b", {}, title), el("small", {}, hint)));
  node.dataset.label = title;
  return node;
}

/** A card of rows, with an optional heading outside it. */
const group = (title: string, ...rows: Node[]) =>
  el("section", { className: "card-group" }, ...(title ? [el("h2", {}, title)] : []), el("div", { className: "group-card" }, ...rows));

const note = (text: string) => el("p", { className: "note" }, text);

const delay = el("input", { type: "number", className: "input", min: "0", max: "5000", step: "50" });
const delayRow = field(
  "Delay between pastes (ms)",
  "Only for one after another.",
  delay,
  (c) => String(c.paste.sequence_delay_ms),
  (c, value) => {
    c.paste.sequence_delay_ms = Math.min(5000, Math.max(0, Math.round(Number(value) || 0)));
  },
);
painters.push((c) => {
  delay.disabled = c.paste.mode !== "sequence";
  delayRow.classList.toggle("unused", delay.disabled);
});

// ---- About ----

const versionText = el("p", {}, "Version");
const versionFoot = el("span", { className: "sidebar-version" });
void getVersion().then((version) => {
  versionText.textContent = `Version ${version}`;
  versionFoot.textContent = `v${version}`;
});

const identity = el(
  "div",
  { className: "set-row identity" },
  el("img", { src: appIcon, alt: "", width: 40, height: 40 }),
  el("div", { className: "set-text" }, el("span", { className: "set-name" }, "Captus"), versionText),
);
identity.dataset.label = "Captus version";

const privacy = el(
  "div",
  { className: "set-row" },
  el(
    "div",
    { className: "set-text" },
    el("span", { className: "set-name" }, "Privacy"),
    el("p", {}, "Screenshots never leave this computer."),
  ),
);
privacy.dataset.label = "Privacy";

// ---- macOS only: permissions, and opening at login ----

function permissionRow(kind: "screen" | "accessibility", title: string, hint: string) {
  const state = el("span", { className: "state" });
  const button = el("button", { className: "btn", type: "button" }, "Allow");
  button.addEventListener("click", () => void invoke("permission_ask", { which: kind }));
  grantPainters.push((now) => {
    state.textContent = now[kind] ? "Allowed" : "Missing";
    state.className = `state ${now[kind] ? "active" : "failed"}`;
    button.hidden = now[kind];
  });
  return row(title, hint, [state, button]);
}

function restartRow() {
  const button = el("button", { className: "btn", type: "button" }, "Restart");
  button.addEventListener("click", () => void invoke("app_restart"));
  const node = row("Restart Captus", "macOS gives Screen Recording only to a fresh start.", [button]);
  grantPainters.push((now) => (node.hidden = now.screen));
  return node;
}

function loginRow() {
  const box = el("input", { type: "checkbox", className: "switch", id: nextId() });
  box.setAttribute("role", "switch");
  box.addEventListener("change", () => {
    invoke("login_item_set", { on: box.checked })
      .then(() => say("Saved"))
      .catch((e) => say(`Not saved: ${e}`, true))
      .finally(() => void refreshGranted());
  });
  grantPainters.push((now) => (box.checked = now.login));
  return row("Open at login", "Captus waits in the menu bar after you start this Mac.", [box], box.id);
}

// ---- pages ----

const paste = isMac() ? "Cmd+V" : "Ctrl+V";

const PAGES: { title: string; sub: string; icon: string; body: Node[] }[] = [
  {
    title: "General",
    sub: "What happens right after you take a screenshot.",
    icon: '<path d="M4 7h9M19 7h1M4 17h1M11 17h9"/><circle cx="16" cy="7" r="2.5"/><circle cx="8" cy="17" r="2.5"/>',
    body: [
      group(
        "After a capture",
        toggle("Copy to clipboard", "Paste each new shot right away.", (c) => c.after_capture.copy, (c, on) => (c.after_capture.copy = on)),
        toggle("Open the editor", "Draw, blur and crop right after a capture.", (c) => c.after_capture.open_editor, (c, on) => (c.after_capture.open_editor = on)),
        toggle("Ask for a note", "Type or dictate a line that goes above the picture.", (c) => c.after_capture.ask_note, (c, on) => (c.after_capture.ask_note = on)),
      ),
      group(
        "Saved shots",
        field(
          "Save folder",
          "Also save each shot here as a PNG.",
          folder("Empty: not saved to disk"),
          (c) => c.after_capture.save_dir,
          (c, value) => (c.after_capture.save_dir = value),
          folderProblem,
        ),
        field(
          "Clean up",
          `Old shots go to the ${isMac() ? "Trash" : "Recycle Bin"}. Files you save from the editor or rename stay.`,
          select([["0", "Never"], ["7", "After 7 days"], ["30", "After 30 days"], ["90", "After 90 days"]]),
          (c) => String(c.after_capture.keep_days),
          (c, value) => (c.after_capture.keep_days = Number(value)),
        ),
      ),
      ...(isMac() ? [group("This Mac", loginRow())] : []),
    ],
  },
  {
    title: "Shortcuts",
    sub: "Keys and mouse side buttons for each action.",
    icon: '<rect x="3" y="6" width="18" height="12" rx="2"/><path d="M7 10h.01M11 10h.01M15 10h.01M8 14h8"/>',
    body: [
      group(
        "",
        shortcutRow("region", "Capture region"),
        shortcutRow("last_region", "Capture last region"),
        shortcutRow("fullscreen", "Capture full screen"),
        shortcutRow("text", "Capture text"),
        shortcutRow("scroll", "Scrolling capture"),
        shortcutRow("record", "Record or stop"),
        shortcutRow("paste", `Paste, like ${isMac() ? "Cmd" : "Ctrl"}+V`),
        shortcutRow("paste_queue", "Paste queue"),
        shortcutRow("clear_queue", "Clear queue"),
        shortcutRow("bring_back", "Bring back last shots"),
        shortcutRow("note", "Add a note to the last shot"),
      ),
      note(
        "Click a field, then press keys or a mouse side button. Esc cancels, Delete clears the field. If your mouse software turns a button into a keystroke, that keystroke is recorded instead.",
      ),
      ...(isMac()
        ? []
        : [note("To use Print Screen, first turn off “Use the Print screen key to open screen capture” in Windows keyboard settings.")]),
    ],
  },
  {
    title: "Capture",
    sub: "How you pick what to capture.",
    icon: '<path d="M4 9V5a1 1 0 0 1 1-1h4M15 4h4a1 1 0 0 1 1 1v4M20 15v4a1 1 0 0 1-1 1h-4M9 20H5a1 1 0 0 1-1-1v-4"/>',
    body: [
      group(
        "",
        toggle(
          "Detect windows and panels under the pointer",
          "Click to take one. The mouse wheel steps out to what holds it.",
          (c) => c.capture.detect_windows,
          (c, on) => (c.capture.detect_windows = on),
        ),
        toggle(
          "Find panels inside flat windows (experimental)",
          "Reads panels from the picture, inside a virtual machine or a web page. It also splits ordinary windows, so a click may take only a part.",
          (c) => c.capture.pixel_panels,
          (c, on) => (c.capture.pixel_panels = on),
        ),
        toggle("Show the magnifier", "A zoomed view beside the pointer, for exact edges.", (c) => c.capture.magnifier, (c, on) => (c.capture.magnifier = on)),
      ),
    ],
  },
  {
    title: "Queue and paste",
    sub: "Where shots wait, and how they reach other apps.",
    icon: '<rect x="8" y="8" width="12" height="12" rx="2"/><path d="M16 4H6a2 2 0 0 0-2 2v10"/>',
    body: [
      group(
        "Queue",
        toggle(
          "Queue on normal paste",
          `Your own ${paste} pastes every shot since the last paste, then the queue empties. Off: it pastes the last shot only.`,
          (c) => c.paste.auto_queue,
          (c, on) => (c.paste.auto_queue = on),
        ),
        field(
          "Queue on screen",
          "The small panel with the waiting shots.",
          select([["full", "Thumbnails"], ["mini", "Only the count"], ["hidden", "Hidden"]]),
          (c) => c.paste.pill,
          (c, value) => (c.paste.pill = value as Config["paste"]["pill"]),
        ),
        toggle("Clear the queue after pasting", "The paste shortcut starts a new batch.", (c) => c.paste.clear_after, (c, on) => (c.paste.clear_after = on)),
        toggle(
          "Collect images copied by other apps",
          "Anything another app copies as an image joins the queue.",
          (c) => c.paste.watch_clipboard,
          (c, on) => (c.paste.watch_clipboard = on),
        ),
      ),
      group(
        "How several shots are pasted",
        pasteMode("files", "All files at once", "For chat apps and AI tools that take attachments: one paste adds every shot."),
        pasteMode("sequence", "One after another", "For apps that take one image per paste. Raise the delay if some go missing."),
        pasteMode("stitched", "One stitched image", "For places that accept a single picture: all shots joined top to bottom."),
        delayRow,
      ),
    ],
  },
  {
    title: "Scrolling capture",
    sub: "One tall picture of a page that does not fit on screen.",
    icon: '<path d="M12 3v13M7 12l5 5 5-5M5 21h14"/>',
    body: [
      group(
        "",
        toggle(
          "Cut scrolling captures into readable pieces",
          "Chat apps and AI tools shrink a very tall picture until the text cannot be read. Pieces stay sharp and paste together.",
          (c) => c.capture.split_tall,
          (c, on) => (c.capture.split_tall = on),
        ),
      ),
      note(`Start it with its shortcut or from the ${isMac() ? "menu bar" : "tray menu"}, then pick an area. Captus turns the mouse wheel and joins what passes by. Esc ends it.`),
    ],
  },
  {
    title: "Recording",
    sub: "Record part of the screen as a video or a GIF.",
    icon: '<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="3.5"/>',
    body: [
      group(
        "",
        field(
          "Frames per second",
          "Higher is smoother and makes bigger files.",
          select([["10", "10"], ["15", "15"], ["24", "24"], ["30", "30"], ["60", "60"]]),
          (c) => String(c.recording.fps),
          (c, value) => (c.recording.fps = Number(value)),
        ),
        field(
          "Format",
          "MP4 for video, GIF for a short loop.",
          select([["mp4", "MP4 video"], ["gif", "GIF"]]),
          (c) => c.recording.format,
          (c, value) => (c.recording.format = value),
        ),
        field(
          "Folder",
          "Where recordings are saved.",
          folder(`Empty: your ${isMac() ? "Movies" : "Videos"} folder`),
          (c) => c.recording.save_dir,
          (c, value) => (c.recording.save_dir = value),
          folderProblem,
        ),
      ),
      note(isMac() ? "GIF needs ffmpeg (brew install ffmpeg). MP4 works without it." : "Recording needs ffmpeg installed on this computer."),
    ],
  },
  ...(isMac()
    ? [
        {
          title: "Claude",
          sub: "Screenshots for Claude Code and other tools on this Mac.",
          icon: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 9l3 3-3 3M13 15h4"/>',
          body: [
            group(
              "",
              toggle(
                "Let Claude take screenshots",
                "Any program you run can then see the screen through the captus command. The menu bar says so each time.",
                (c) => c.agent.allow,
                (c, on) => (c.agent.allow = on),
              ),
              field(
                "Never show Claude",
                "Windows with one of these words in the app name or title are left out of its pictures. Separate them with commas.",
                el("textarea", { className: "input words", rows: 5, spellcheck: false }),
                (c) => c.agent.hidden.join(", "),
                (c, value) => (c.agent.hidden = value.split(/[,\n]/).map((w) => w.trim()).filter(Boolean)),
              ),
            ),
            note(
              "Claude can take a screen, a window or an area, read the text in it, ask you to point at something, and fetch the shots in your queue. What you capture yourself is never changed. For the list of commands, run: captus help",
            ),
          ],
        },
        {
          title: "Permissions",
          sub: "What macOS asks you to allow. Nothing leaves this Mac.",
          icon: '<path d="M12 3l7 3v5c0 4.5-3 8-7 10-4-2-7-5.5-7-10V6z"/><path d="M9 12l2 2 4-4"/>',
          body: [
            group(
              "",
              permissionRow("screen", "Screen Recording", "To take screenshots, read text and record."),
              restartRow(),
              permissionRow(
                "accessibility",
                "Accessibility",
                "To paste the queue and scroll for you, and to notice your own Cmd+V, the mouse side buttons and Esc.",
              ),
            ),
            note(
              "If the list in System Settings shows Captus as on and it is still missing here, select it there, remove it with the minus button, and press Allow again. This happens after installing a new build.",
            ),
          ],
        },
      ]
    : []),
  {
    title: "About",
    sub: "Which Captus this is.",
    icon: '<circle cx="12" cy="12" r="9"/><path d="M12 11v5M12 8h.01"/>',
    body: [group("", identity, privacy)],
  },
];

// ---- navigation and search ----

function icon(body: string) {
  const node = el("span", { className: "icon" });
  node.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true">${body}</svg>`;
  return node;
}

let current = 0;
const search = el("input", { type: "search", placeholder: "Search", ariaLabel: "Search settings", spellcheck: false });
const nothing = el("p", { className: "nothing", hidden: true, role: "status" });

const pages = PAGES.map((page, index) => {
  const tab = el("button", { className: "sidebar-item", type: "button" }, icon(page.icon), el("span", {}, page.title));
  tab.addEventListener("click", () => {
    current = index;
    search.value = "";
    showPages();
  });
  const node = el(
    "section",
    { className: "page" },
    el("header", {}, el("h1", {}, page.title), el("p", {}, page.sub)),
    ...page.body,
  );
  return { tab, node };
});

// The settings file was damaged at the start: say so, on every page.
const damaged = el("p", { className: "damaged", hidden: true, role: "alert" });
void invoke<string | null>("config_problem").then((text) => {
  damaged.textContent = text;
  damaged.hidden = !text;
});

const surface = el("main", { className: "surface" }, damaged, ...pages.map((p) => p.node), nothing);

/** One section at a time; while searching, every row whose label matches. */
function showPages() {
  const query = search.value.trim().toLowerCase();
  surface.classList.toggle("searching", query !== "");
  let found = 0;
  pages.forEach(({ tab, node }, index) => {
    let inPage = 0;
    for (const card of node.querySelectorAll<HTMLElement>(".card-group")) {
      const heading = card.querySelector("h2")?.textContent ?? "";
      let inCard = 0;
      for (const item of card.querySelectorAll<HTMLElement>("[data-label]")) {
        item.hidden = !`${item.dataset.label} ${heading}`.toLowerCase().includes(query);
        if (!item.hidden) inCard++;
      }
      card.hidden = inCard === 0;
      inPage += inCard;
    }
    node.hidden = query ? inPage === 0 : index !== current;
    if (!query && index === current) tab.setAttribute("aria-current", "page");
    else tab.removeAttribute("aria-current");
    found += inPage;
  });
  nothing.hidden = !query || found > 0;
  nothing.textContent = `No settings match “${search.value.trim()}”`;
  surface.scrollTop = 0;
}

search.addEventListener("input", showPages);
search.addEventListener("keydown", (event) => {
  // While a shortcut is being recorded the key belongs to the recorder.
  if (event.key !== "Escape" || event.defaultPrevented) return;
  search.value = "";
  showPages();
});

const magnifier = '<circle cx="11" cy="11" r="6.5"/><path d="M16 16l4 4"/>';

document.getElementById("app")!.append(
  el(
    "nav",
    { className: "sidebar", ariaLabel: "Settings sections" },
    el("label", { className: "sidebar-search" }, icon(magnifier), search),
    ...pages.map((p) => p.tab),
    versionFoot,
  ),
  surface,
  message,
);
showPages();

void listen("config-changed", () => void refresh());
void listen("permissions-changed", () => void refresh());
refresh().catch((e) => say(String(e), true));

// Something is missing: start on that page, and notice when the user allows it.
void granted().then((now) => {
  if (!now || (now.screen && now.accessibility)) return;
  current = PAGES.findIndex((page) => page.title === "Permissions");
  showPages();
  const timer = window.setInterval(async () => {
    const next = await refreshGranted();
    if (next?.screen && next.accessibility) clearInterval(timer);
  }, 1500);
});
