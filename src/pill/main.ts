// The queue pill: the shots waiting to be pasted, oldest first. Owner: the queue builder.
// Showing, hiding and sizing the window happens in src-tauri/src/queue.rs.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { configGet, configSet, onQueueChanged, queueList, shotRemove, type ShotMeta } from "../shared/api";
import "./pill.css";

document.getElementById("app")!.innerHTML = `
  <main class="pill">
    <header>
      <span class="status" role="status"></span>
      <div class="actions">
        <button id="copy" title="Copy every shot, then paste by hand">Copy all</button>
        <button id="clear" title="Remove every shot">Clear</button>
        <button id="mini" title="Show only the count" aria-label="Show only the count">&minus;</button>
      </div>
    </header>
    <ol class="shots"></ol>
    <button id="count" title="Show the queue"></button>
  </main>`;

const pill = document.querySelector<HTMLElement>(".pill")!;
const status = document.querySelector<HTMLElement>(".status")!;
const list = document.querySelector<HTMLOListElement>(".shots")!;

const count = document.querySelector<HTMLButtonElement>("#count")!;

const items = new Map<number, HTMLLIElement>();

// ---- full or small. The window is sized in src-tauri/src/queue.rs from the same setting.
type Paste = { pill: "full" | "mini" | "hidden" };
async function setView(view: Paste["pill"]) {
  const config = await configGet();
  (config.paste as Paste).pill = view;
  await configSet(config);
}
async function showView() {
  const config = await configGet();
  pill.classList.toggle("mini", (config.paste as Paste).pill === "mini");
}
let noticeTimer: number | undefined;

function showCount() {
  window.clearTimeout(noticeTimer);
  status.textContent = `${items.size} ${items.size === 1 ? "shot" : "shots"}`;
  count.textContent = String(items.size);
  status.title = "";
  status.classList.remove("notice");
}

function notify(text: string) {
  window.clearTimeout(noticeTimer);
  status.textContent = text;
  status.title = text;
  status.classList.add("notice");
  noticeTimer = window.setTimeout(showCount, 5000);
}

function createItem(id: number): HTMLLIElement {
  const li = document.createElement("li");
  li.innerHTML = `
    <button class="thumb" aria-label="Open in the editor"><img alt="" draggable="false" /></button>
    <button class="note" title="Add a note" aria-label="Add a note">
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 20l1-5L16 4l4 4L9 19z" /></svg>
    </button>
    <button class="remove" title="Remove" aria-label="Remove">&times;</button>`;
  li.querySelector(".thumb")!.addEventListener("click", () => {
    invoke("editor_open", { id }).catch(() => notify("The editor did not open"));
  });
  li.querySelector(".note")!.addEventListener("click", () => {
    invoke("note_open", { id }).catch(() => notify("The note did not open"));
  });
  li.querySelector(".remove")!.addEventListener("click", () => void shotRemove(id));
  return li;
}

// The editor or a note can change a shot and keep its id: `version` tells. Thumbnails of the other
// shots stay, or a long queue would shrink every full picture again after each capture.
async function loadThumb(id: number, li: HTMLLIElement, version: string) {
  if (li.dataset.version === version) return;
  li.dataset.version = version;
  const bytes = await invoke<ArrayBuffer>("pill_thumb", { id }).catch(() => null);
  if (li.dataset.version !== version || items.get(id) !== li) return;
  if (!bytes) {
    delete li.dataset.version; // the next change tries again
    return;
  }
  const img = li.querySelector("img")!;
  const old = img.src;
  img.src = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
  if (old) URL.revokeObjectURL(old);
}

function render(shots: ShotMeta[]) {
  const ids = new Set(shots.map((s) => s.id));
  for (const [id, li] of items) {
    if (ids.has(id)) continue;
    const src = li.querySelector("img")!.src;
    if (src) URL.revokeObjectURL(src);
    li.remove();
    items.delete(id);
  }

  let added = false;
  for (const [at, shot] of shots.entries()) {
    let li = items.get(shot.id);
    if (!li) {
      li = createItem(shot.id);
      items.set(shot.id, li);
      added = true;
    }
    // Shots that were brought back go in front of the others.
    if (list.children[at] !== li) list.insertBefore(li, list.children[at] ?? null);
    li.title = shot.note || `${shot.width} x ${shot.height}, click to edit`;
    li.classList.toggle("noted", shot.note !== "");
    // A shot removed in the meantime has no thumbnail to show.
    void loadThumb(shot.id, li, String(shot.version));
  }

  showCount();
  if (added) list.scrollLeft = list.scrollWidth;
}

document.getElementById("copy")!.addEventListener("click", () => void invoke("queue_copy_all"));
document.getElementById("clear")!.addEventListener("click", () => void invoke("pill_clear"));
document.getElementById("mini")!.addEventListener("click", () => void setView("mini"));
count.addEventListener("click", () => void setView("full"));
void listen("config-changed", () => void showView());
void showView();

// Anywhere that is not a button or a shot drags the pill.
pill.addEventListener("pointerdown", (e) => {
  if (e.button !== 0 || (e.target as Element).closest("button, li")) return;
  e.preventDefault();
  void invoke("pill_drag");
});

list.addEventListener("wheel", (e) => (list.scrollLeft += e.deltaY), { passive: true });
// The window widens after a shot arrives: keep the newest in view.
window.addEventListener("resize", () => (list.scrollLeft = list.scrollWidth));
window.addEventListener("contextmenu", (e) => e.preventDefault());

void listen<string>("pill-notice", (e) => notify(e.payload));
void onQueueChanged(render).then(queueList).then(render);
