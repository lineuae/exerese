export type Origin = "msi" | "exe" | "store";
export type Scope = "machine" | "user";

export type LocationSource =
  | "installLocation"
  | "displayIcon"
  | "uninstallString"
  | "msiDatabase"
  | "appPaths"
  | "shortcut";

export type IconSource =
  | { kind: "file"; path: string; index: number }
  | { kind: "package"; fullName: string };

export interface Program {
  id: string;
  name: string;
  version: string | null;
  publisher: string | null;
  installedOn: string | null;
  sizeBytes: number | null;
  origin: Origin;
  scope: Scope;
  installDir: string | null;
  installDirSource: LocationSource | null;
  uninstallString: string | null;
  quietUninstallString: string | null;
  registryKey: string | null;
  packageFullName: string | null;
  orphan: boolean;
  icon: IconSource | null;
}

export interface Inventory {
  programs: Program[];
  warnings: string[];
}
