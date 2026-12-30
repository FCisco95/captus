// The stop bar: a red dot, a running timer and Stop. Owner: the recording builder.
import "./style.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

type Status =
  | { state: "idle" }
  | { state: "recording"; elapsed_ms: number }
  | { state: "saving" }
  | { state: "done"; path: string; copied: boolean }
  | { state: "failed"; message: string };

const root = document.getElementById("app")!;
root.innerHTML = `
  <div class="bar" data-tauri-drag-region>
    <span class="dot"></span>
    <span class="text" data-tauri-drag-region></span>
    <button type="button" hidden></button>
  </div>`;
const bar = root.querySelector<HTMLDivElement>(".bar")!;
const text = root.querySelector<HTMLSpanElement>(".text")!;
const button = root.querySelector<HTMLButtonElement>("button")!;

let timer: number | undefined;

const clock = (ms: number) => {
  const seconds = Math.floor(ms / 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  const hours = Math.floor(seconds / 3600);
  const rest = `${pad(Math.floor(seconds / 60) % 60)}:${pad(seconds % 60)}`;
  return hours > 0 ? `${hours}:${rest}` : rest;
};

function setButton(label: string | null, command?: "recording_stop" | "recording_dismiss") {
  button.hidden = label === null;
  button.disabled = false;
  button.textContent = label;
  button.onclick = command
    ? () => {
        button.disabled = true;
        invoke(command).catch(() => (button.disabled = false));
      }
    : null;
}

function render(status: Status) {
  window.clearInterval(timer);
  bar.dataset.state = status.state;
  text.title = "";

  switch (status.state) {
    case "recording": {
      const startedAt = Date.now() - status.elapsed_ms;
      const tick = () => (text.textContent = clock(Date.now() - startedAt));
      tick();
      timer = window.setInterval(tick, 200);
      setButton("Stop", "recording_stop");
      break;
    }
    case "saving":
      text.textContent = "Saving...";
      setButton(null);
      break;
    case "done":
      text.textContent = status.copied ? "Copied, ready to paste" : "Saved to your folder";
      text.title = status.path;
      setButton(null);
      break;
    case "failed":
      text.textContent = status.message;
      text.title = status.message;
      setButton("Close", "recording_dismiss");
      break;
    default:
      text.textContent = "";
      setButton(null);
  }
}

window.addEventListener("contextmenu", (e) => e.preventDefault());

// Listen first, then ask, so no change can slip between the two.
void listen<Status>("recording-changed", (e) => render(e.payload)).then(async () =>
  render(await invoke<Status>("recording_status")),
);
