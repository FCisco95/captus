// The queue pill: the shots waiting to be pasted, oldest first. Owner: the queue builder.
// Showing, hiding and sizing the window happens in src-tauri/src/queue.rs.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { onQueueChanged, queueList, shotRemove, type ShotMeta } from "../shared/api";
import "./pill.css";

document.getElementById("app")!.innerHTML = `
  <main class="pill">
    <header>
      <span class="status" role="status"></span>
      <div class="actions">
        <button id="copy" title="Copy every shot, then paste by hand">Copy all</button>
        <button id="clear" title="Remove every shot">Clear</button>
      </div>
    </header>
    <ol class="shots"></ol>
  </main>`;

const pill = document.querySelector<HTMLElement>(".pill")!;
const status = document.querySelector<HTMLElement>(".status")!;
const list = document.querySelector<HTMLOListElement>(".shots")!;

const items = new Map<number, HTMLLIElement>();
let latest = 0;
let noticeTimer: number | undefined;

function showCount() {
  window.clearTimeout(noticeTimer);
  status.textContent = `${items.size} ${items.size === 1 ? "shot" : "shots"}`;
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
    <button class="remove" title="Remove" aria-label="Remove">&times;</button>`;
  li.querySelector(".thumb")!.addEventListener("click", () => {
    invoke("editor_open", { id }).catch(() => notify("The editor did not open"));
  });
  li.querySelector(".remove")!.addEventListener("click", () => void shotRemove(id));
  return li;
}

// The editor can change a shot and keep its id, so every thumbnail is fetched again on each change.
// The Rust side sends a small one.
async function loadThumb(id: number, li: HTMLLIElement, generation: number) {
  const bytes = await invoke<ArrayBuffer>("pill_thumb", { id });
  if (generation !== latest) return;
  const img = li.querySelector("img")!;
  const old = img.src;
  img.src = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
  if (old) URL.revokeObjectURL(old);
}

function render(shots: ShotMeta[]) {
  const generation = ++latest;
  const ids = new Set(shots.map((s) => s.id));
  for (const [id, li] of items) {
    if (ids.has(id)) continue;
    const src = li.querySelector("img")!.src;
    if (src) URL.revokeObjectURL(src);
    li.remove();
    items.delete(id);
  }

  let added = false;
  for (const shot of shots) {
    let li = items.get(shot.id);
    if (!li) {
      li = createItem(shot.id);
      items.set(shot.id, li);
      list.append(li);
      added = true;
    }
    li.title = `${shot.width} x ${shot.height}, click to edit`;
    // A shot removed in the meantime has no thumbnail to show.
    loadThumb(shot.id, li, generation).catch(() => {});
  }

  showCount();
  if (added) list.scrollLeft = list.scrollWidth;
}

document.getElementById("copy")!.addEventListener("click", () => void invoke("queue_copy_all"));
document.getElementById("clear")!.addEventListener("click", () => void invoke("pill_clear"));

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
