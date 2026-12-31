// Turn a key press into the shortcut syntax the Rust side registers ("Ctrl+Alt+A").

export type Recorded = { accelerator: string } | { problem: string } | null;

export const isMac = () => navigator.userAgent.includes("Mac");

const MODIFIERS = new Set(["Control", "Alt", "AltGraph", "Shift", "Meta", "OS"]);

// Key codes the shortcut parser knows by the same name.
const NAMED =
  /^(F([1-9]|1\d|2[0-4])|Numpad(\d|Add|Subtract|Multiply|Divide|Decimal|Enter)|Minus|Equal|BracketLeft|BracketRight|Backslash|Semicolon|Quote|Comma|Period|Slash|Backquote|Space|Tab|Enter|Backspace|Delete|Insert|Home|End|PageUp|PageDown|PrintScreen|ScrollLock|Pause)$/;

// Keys that may be a shortcut on their own without breaking normal typing.
const ALONE = /^(F\d+|PrintScreen|ScrollLock|Pause)$/;

function keyName(event: KeyboardEvent): string | null {
  // A letter follows the keyboard layout; with AltGr the key is a symbol, so fall back to the code.
  if (/^[a-z]$/i.test(event.key)) return event.key.toUpperCase();
  const match = /^(?:Key|Digit|Arrow)(\w+)$/.exec(event.code);
  if (match) return match[1];
  return NAMED.test(event.code) ? event.code : null;
}

/** Null while only modifiers are held. */
export function record(event: KeyboardEvent): Recorded {
  if (MODIFIERS.has(event.key)) return null;
  const key = keyName(event);
  if (!key) return { problem: "That key cannot be used" };
  if (!event.ctrlKey && !event.altKey && !event.metaKey && !ALONE.test(key)) {
    return { problem: isMac() ? "Add Ctrl, Option or Cmd" : "Add Ctrl, Alt or Win" };
  }
  // Captus would take these from every app.
  const main = isMac() ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  if (main && !event.altKey && !event.shiftKey && /^[ACVXZ]$/.test(key)) {
    return { problem: "Every app needs that one for copy, paste or undo. Add another key" };
  }
  const parts = [
    event.ctrlKey && "Ctrl",
    event.altKey && "Alt",
    event.shiftKey && "Shift",
    event.metaKey && "Super",
    key,
  ];
  return { accelerator: parts.filter(Boolean).join("+") };
}

/** How a stored shortcut reads on screen. */
export function label(accelerator: string): string {
  if (!accelerator) return "Not set";
  if (isMac()) {
    // ⌃⌥A, in the order macOS writes them.
    const signs: Record<string, string> = { Ctrl: "⌃", Alt: "⌥", Shift: "⇧", Super: "⌘" };
    const arrows: Record<string, string> = { Up: "↑", Down: "↓", Left: "←", Right: "→" };
    const parts = accelerator.split("+");
    const key = parts[parts.length - 1];
    return Object.keys(signs).filter((m) => parts.slice(0, -1).includes(m)).map((m) => signs[m]).join(" ")
      + ` ${arrows[key] ?? key}`;
  }
  const names: Record<string, string> = {
    Super: "Win",
    PrintScreen: "Print Screen",
  };
  return accelerator
    .split("+")
    .map((part) => names[part] ?? part)
    .join(" + ");
}
