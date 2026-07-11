import { invoke } from "@tauri-apps/api/core";
import type { IconSource, Inventory } from "./types";

export function listPrograms(): Promise<Inventory> {
  return invoke("list_programs");
}

export function loadIcons(
  items: { id: string; source: IconSource }[],
): Promise<Record<string, string>> {
  return invoke("load_icons", { items });
}

export function openRegistryKey(key: string): Promise<void> {
  return invoke("open_registry_key", { key });
}
