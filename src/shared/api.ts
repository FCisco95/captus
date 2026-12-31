// Types and calls every window may use. Owned by the scaffold: add, do not change.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Origin = "region" | "window" | "fullscreen" | "clipboard" | "editor" | "recording";

export interface ShotMeta {
  id: number;
  width: number;
  height: number;
  created_ms: number;
  origin: Origin;
  /** The user's note, already drawn above the picture. */
  note: string;
  /** Changes when the picture does. The id stays. */
  version: number;
}

export const queueList = () => invoke<ShotMeta[]>("queue_list");
export const queueClear = () => invoke<void>("queue_clear");
export const shotRemove = (id: number) => invoke<void>("shot_remove", { id });

/** PNG bytes of one shot. */
export const shotPng = async (id: number) => new Uint8Array(await invoke<ArrayBuffer>("shot_png", { id }));

/** An object URL for an <img>. Revoke it when done. */
export const shotUrl = async (id: number) =>
  URL.createObjectURL(new Blob([await shotPng(id)], { type: "image/png" }));

export const onQueueChanged = (fn: (shots: ShotMeta[]) => void): Promise<UnlistenFn> =>
  listen<ShotMeta[]>("queue-changed", (e) => fn(e.payload));

export const configGet = () => invoke<Record<string, unknown>>("config_get");
export const configSet = (config: Record<string, unknown>) => invoke<void>("config_set", { config });
