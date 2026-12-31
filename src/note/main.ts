// The note window: one line of text for a shot, typed or dictated. The note is drawn here as a strip
// and Rust puts it above the picture, so it arrives wherever the picture does.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import "./style.css";

interface Current {
  id: number;
  note: string;
  width: number;
  ids: number[];
}

const root = document.getElementById("app")!;
root.innerHTML = `
  <main>
    <div class="shot"><img alt="" /><span></span></div>
    <div class="write">
      <textarea rows="3" maxlength="600" placeholder="What should be noticed here?" aria-label="Note"></textarea>
      <p role="status"></p>
    </div>
  </main>`;
const picture = root.querySelector("img")!;
const place = root.querySelector<HTMLSpanElement>(".shot span")!;
const input = root.querySelector("textarea")!;
const hint = root.querySelector("p")!;

let shot: Current | null = null;
let busy = false;

function say(text: string, error = false) {
  hint.textContent = text;
  hint.classList.toggle("error", error);
}

/** Show the shot Rust has in mind, or the first of the named ones that is still in the queue. */
async function load(ids: (number | null)[] = [null]) {
  let next: Current | null = null;
  for (const id of ids) {
    next = await invoke<Current | null>("note_current", { id });
    if (next) break;
  }
  if (!next) return close();
  shot = next;
  input.value = next.note;
  input.select();
  input.focus();
  const at = next.ids.indexOf(next.id) + 1;
  place.textContent = next.ids.length > 1 ? `${at} of ${next.ids.length}` : "";
  say(`Enter saves${next.ids.length > 1 ? ", Tab saves and goes to the next shot" : ""}, Esc cancels`);
  const bytes = await invoke<ArrayBuffer>("pill_thumb", { id: next.id });
  if (shot !== next) return;
  if (picture.src) URL.revokeObjectURL(picture.src);
  picture.src = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
}

const characters = new Intl.Segmenter();

/** The words of each line, broken where they no longer fit. */
function wrap(pen: CanvasRenderingContext2D, text: string, width: number) {
  const lines: string[] = [];
  for (const paragraph of text.split("\n")) {
    let line = "";
    for (const word of paragraph.split(/\s+/).filter(Boolean)) {
      const longer = line ? `${line} ${word}` : word;
      if (pen.measureText(longer).width <= width) {
        line = longer;
        continue;
      }
      if (line) lines.push(line);
      line = word;
      if (pen.measureText(line).width <= width) continue;
      // A word wider than the strip, such as a long address. Never cut inside a character: an
      // emoji is several units long.
      line = "";
      for (const { segment } of characters.segment(word)) {
        if (line && pen.measureText(line + segment).width > width) {
          lines.push(line);
          line = "";
        }
        line += segment;
      }
    }
    if (line) lines.push(line);
  }
  return lines;
}

/** Dark on yellow, so it is not taken for a part of the screenshot. */
async function strip(text: string, shotWidth: number): Promise<number[]> {
  const width = Math.max(shotWidth, 480);
  // AI tools shrink wide pictures: the letters grow with the width to stay readable.
  const size = Math.round(Math.min(56, Math.max(22, width / 56)));
  const [pad, bar, step] = [Math.round(size * 0.7), Math.round(size * 0.35), Math.round(size * 1.35)];
  const canvas = document.createElement("canvas");
  const pen = canvas.getContext("2d")!;
  const font = `600 ${size}px -apple-system, "Segoe UI", system-ui, sans-serif`;
  pen.font = font;
  const lines = wrap(pen, `Note: ${text}`, width - bar - 2 * pad);
  canvas.width = width;
  canvas.height = lines.length * step + 2 * pad;
  pen.fillStyle = "#fff3c4";
  pen.fillRect(0, 0, width, canvas.height);
  pen.fillStyle = "#e0a100";
  pen.fillRect(0, 0, bar, canvas.height);
  pen.fillStyle = "#1c1a12";
  pen.font = font; // a new size resets the canvas
  pen.textBaseline = "middle";
  lines.forEach((line, i) => pen.fillText(line, bar + pad, pad + step * (i + 0.5)));
  const blob = await new Promise<Blob | null>((done) => canvas.toBlob(done, "image/png"));
  if (!blob) throw new Error("the note could not be drawn");
  return Array.from(new Uint8Array(await blob.arrayBuffer()));
}

/** True when the note is on the shot. */
async function save() {
  if (!shot || busy) return false;
  const note = input.value.trim();
  if (note === shot.note) return true;
  busy = true;
  try {
    await invoke("note_save", { id: shot.id, note, strip: note ? await strip(note, shot.width) : [] });
    return true;
  } catch (e) {
    say(`Not saved: ${e}`, true);
    return false;
  } finally {
    busy = false;
  }
}

async function close() {
  shot = null;
  input.value = "";
  await getCurrentWindow().hide();
  await invoke("note_closed");
}

async function step(by: number) {
  if (!shot) return;
  const { id, ids } = shot;
  if (!(await save())) return;
  // The ones that left the queue since are skipped. The last to try is this shot itself.
  const at = ids.indexOf(id);
  await load(ids.map((_, i) => ids[(at + by * (i + 1) + ids.length * ids.length) % ids.length]));
}

window.addEventListener("keydown", (event) => {
  // While an input method composes a character, Enter and Esc belong to it.
  if (event.isComposing) return;
  if (event.key === "Escape") {
    event.preventDefault();
    void close();
  } else if (event.key === "Enter" && !event.shiftKey) {
    event.preventDefault();
    void save().then((saved) => (saved ? close() : undefined));
  } else if (event.key === "Tab") {
    event.preventDefault();
    void step(event.shiftKey ? -1 : 1);
  }
});
window.addEventListener("contextmenu", (event) => event.preventDefault());

// Opened for another shot while a note was being written: keep what is there.
void listen("note-load", async () => {
  if (shot && input.value.trim() !== shot.note) await save();
  await load();
});
void getCurrentWindow()
  .isVisible()
  .then((visible) => (visible ? load() : undefined));
