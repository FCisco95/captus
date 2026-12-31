// The editor's fixed furniture: toolbar, stage, short notes and a small question box.

import type { Shape } from "./geometry";

export type Tool = Shape["kind"] | "select" | "crop";

export const TOOLS: { tool: Tool; key: string; label: string; icon: string }[] = [
  { tool: "select", key: "v", label: "Select", icon: '<path d="M6 3l13 9-6 1-3 6z"/>' },
  { tool: "arrow", key: "a", label: "Arrow", icon: '<path d="M5 19L19 5M9 5h10v10"/>' },
  { tool: "rect", key: "r", label: "Rectangle", icon: '<rect x="4" y="5" width="16" height="14" rx="2"/>' },
  { tool: "ellipse", key: "o", label: "Ellipse", icon: '<ellipse cx="12" cy="12" rx="9" ry="7"/>' },
  { tool: "line", key: "l", label: "Line", icon: '<path d="M5 19L19 5"/>' },
  { tool: "pen", key: "p", label: "Pen", icon: '<path d="M4 20l1-4L16 5l3 3L8 19zM14 7l3 3"/>' },
  { tool: "highlighter", key: "h", label: "Highlighter", icon: '<path d="M8 15l-1-4 8-8 6 6-8 8zM8 15l-3 3h6l2-1M4 22h16"/>' },
  { tool: "text", key: "t", label: "Text", icon: '<path d="M5 7V4h14v3M12 4v16M9 20h6"/>' },
  { tool: "step", key: "n", label: "Numbered step", icon: '<circle cx="12" cy="12" r="9"/><path d="M10 10l2.5-2v9"/>' },
  { tool: "blur", key: "b", label: "Blur", icon: '<path d="M12 3c4 5 6 8 6 11a6 6 0 0 1-12 0c0-3 2-6 6-11z"/>' },
  { tool: "pixelate", key: "x", label: "Pixelate", icon: '<path d="M4 4h5v5H4zM15 4h5v5h-5zM4 15h5v5H4zM15 15h5v5h-5zM9.5 9.5h5v5h-5z"/>' },
  { tool: "crop", key: "c", label: "Crop", icon: '<path d="M7 2v15h15M2 7h15v15"/>' },
];

export const COLORS = [
  { name: "Red", value: "#ff3b30" },
  { name: "Orange", value: "#ff9500" },
  { name: "Yellow", value: "#ffd60a" },
  { name: "Green", value: "#34c759" },
  { name: "Blue", value: "#0a84ff" },
  { name: "Purple", value: "#af52de" },
  { name: "Black", value: "#111114" },
  { name: "White", value: "#ffffff" },
];

/** Sizes in screen points; multiplied by the screenshot's unit. */
export const SIZES = [
  { name: "small", line: 2, text: 15, step: 11 },
  { name: "medium", line: 4, text: 22, step: 14 },
  { name: "large", line: 6, text: 32, step: 19 },
  { name: "extra large", line: 10, text: 48, step: 27 },
];

/** Shortcuts in a tooltip, as the keys are named on this system. */
const keys = (text: string) =>
  navigator.userAgent.includes("Mac") ? text.replaceAll("Ctrl+", "⌘").replaceAll("Shift+", "⇧") : text;

const svg = (body: string) => `<svg viewBox="0 0 24 24" aria-hidden="true">${body}</svg>`;

const button = (data: string, title: string, body: string, cls = "") =>
  `<button type="button" class="${cls}" ${data} title="${title}" aria-label="${title}">${body}</button>`;

const find = <T extends Element>(selector: string) => document.querySelector(selector) as T;

export function buildShell(root: HTMLElement) {
  root.innerHTML = `
    <header class="toolbar">
      <div class="group" role="group" aria-label="Tools">${TOOLS.map((t) =>
        button(`data-tool="${t.tool}"`, `${t.label} (${t.key.toUpperCase()})`, svg(t.icon)),
      ).join("")}</div>
      <div class="group" role="group" aria-label="Color">${COLORS.map((c, i) =>
        button(`data-color="${c.value}" style="--c:${c.value}"`, `${c.name} (${i + 1})`, "", "swatch"),
      ).join("")}</div>
      <div class="group" role="group" aria-label="Size">${SIZES.map((s, i) =>
        button(`data-size="${i}"`, `Size ${s.name} ([ and ])`, `<i class="dot" style="--d:${4 + i * 3}px"></i>`, "size"),
      ).join("")}</div>
      <div class="group" role="group" aria-label="History">
        ${button('data-action="undo"', keys("Undo (Ctrl+Z)"), svg('<path d="M9 7l-5 5 5 5M4 12h11a5 5 0 0 1 0 10"/>'))}
        ${button('data-action="redo"', keys("Redo (Ctrl+Shift+Z)"), svg('<path d="M15 7l5 5-5 5M20 12H9a5 5 0 0 0 0 10"/>'))}
      </div>
      <div class="spacer"></div>
      <div class="group">
        ${button('data-action="zoom"', keys("Fit or full size (Ctrl+0, Ctrl+1)"), "100%", "label zoom")}
        ${button('data-action="ocr"', "Copy the text in this screenshot", "Copy text", "label")}
        ${button('data-action="secrets"', "Hide secrets: cover keys, passwords, emails and card numbers (S)", svg('<rect x="5" y="11" width="14" height="9" rx="2"/><path d="M8 11V8a4 4 0 0 1 8 0v3M9 15.5h6"/>'))}
        ${button('data-action="copy"', keys("Copy image (Ctrl+C)"), svg('<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M15 5V4H5a1 1 0 0 0-1 1v10h1"/>'))}
        ${button('data-action="export"', keys("Save as file (Ctrl+S)"), svg('<path d="M12 4v11M7 11l5 5 5-5M5 20h14"/>'))}
        ${button('data-action="done"', "Save to the queue and close (Enter)", "Done", "label primary")}
      </div>
    </header>
    <main class="stage">
      <canvas></canvas>
      <textarea class="textedit" hidden wrap="off" spellcheck="false"></textarea>
      <p class="empty">No screenshot open</p>
    </main>
    <div class="note" role="status" hidden></div>
    <div class="veil" hidden><div class="dialog" role="alertdialog"><p></p><div class="choices"></div></div></div>`;
  return {
    toolbar: find<HTMLElement>(".toolbar"),
    stage: find<HTMLElement>(".stage"),
    canvas: find<HTMLCanvasElement>(".stage canvas"),
    area: find<HTMLTextAreaElement>(".textedit"),
    empty: find<HTMLElement>(".empty"),
  };
}

let noteTimer = 0;

export function note(message: string, isError = false) {
  const el = find<HTMLElement>(".note");
  el.textContent = message;
  el.classList.toggle("error", isError);
  el.hidden = false;
  clearTimeout(noteTimer);
  noteTimer = window.setTimeout(() => (el.hidden = true), isError ? 7000 : Math.max(2500, message.length * 60));
}

export interface Choice {
  id: string;
  label: string;
  /** `KeyboardEvent.key` in lower case. The last choice is the safe one. */
  key: "enter" | "escape" | "d";
}

let question: { choices: Choice[]; answer: (id: string) => void } | null = null;

export const asking = () => question !== null;

export function ask(message: string, choices: Choice[]): Promise<string> {
  // A newer question replaces an open one, which counts as its safe answer.
  question?.answer(question.choices[question.choices.length - 1].id);
  return new Promise((resolve) => {
    const veil = find<HTMLElement>(".veil");
    const answer = (id: string) => {
      question = null;
      veil.hidden = true;
      resolve(id);
    };
    question = { choices, answer };
    find<HTMLElement>(".dialog p").textContent = message;
    const buttons = choices.map((choice, i) => {
      const el = document.createElement("button");
      el.type = "button";
      el.className = i === 0 ? "label primary" : "label";
      el.textContent = choice.label;
      const hint = document.createElement("kbd");
      hint.textContent = { enter: "Enter", escape: "Esc", d: "D" }[choice.key];
      el.append(hint);
      el.onclick = () => answer(choice.id);
      return el;
    });
    find<HTMLElement>(".choices").replaceChildren(...buttons);
    veil.hidden = false;
    buttons[0].focus();
  });
}

/** While a question is open it takes the keyboard. True if the event was used. */
export function questionKey(e: KeyboardEvent): boolean {
  if (!question) return false;
  const key = e.key.toLowerCase();
  // Tab, and Enter on a focused button, keep their usual behaviour.
  if (key === "tab" || (key === "enter" && e.target instanceof HTMLButtonElement)) return true;
  e.preventDefault();
  const choice = question.choices.find((c) => c.key === key);
  if (choice && !e.repeat) question.answer(choice.id);
  return true;
}
