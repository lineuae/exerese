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

export interface ShortcutFact {
  lnk: string;
  target: string;
}

export interface UninstallSnapshot {
  name: string;
  flatName: string;
  publisher: string | null;
  version: string | null;
  origin: Origin;
  scope: Scope;
  installDir: string | null;
  sizeBytes: number | null;
  installedOn: string | null;
  registryKey: string | null;
  productCode: string | null;
  packageFullName: string | null;
  executables: string[];
  shortcuts: ShortcutFact[];
  capturedAt: string;
}

export type UninstallKind = "watch" | "completed";

export interface UninstallStart {
  kind: UninstallKind;
  snapshot: UninstallSnapshot;
  snapshotPath: string | null;
  launchedCommand: string;
}

/**
 * Le cadre de la revue : nettoyage réel après désinstallation native, aperçu
 * non destructif d'un programme encore installé, ou retrait forcé (orphelin /
 * portable, sans désinstalleur). Seul l'aperçu interdit le retrait.
 */
export type ReviewMode = "cleanup" | "preview" | "forced";

export type ResidueKind =
  | "folder"
  | "file"
  | "shortcut"
  | "registryKey"
  | "registryValue"
  | "service"
  | "scheduledTask"
  | "firewallRule";
export type Category = "files" | "registry" | "startup" | "shortcuts" | "system" | "traces";
export type Confidence = "tresSur" | "sur" | "douteux";

export interface Residue {
  kind: ResidueKind;
  category: Category;
  /** Chemin de fichier ou clé complète (HKEY_…\…). */
  path: string;
  label: string;
  valueName: string | null;
  confidence: Confidence;
  score: number;
  /** Preuves rédigées en français, à afficher telles quelles. */
  evidence: string[];
  /** Raison du veto quand l'item est protégé — jamais retirable. */
  protected: string | null;
}

export interface ScanTarget {
  name: string;
  publisher: string | null;
  installDir: string | null;
  registryKey: string | null;
}

export interface ScanReport {
  target: ScanTarget;
  residues: Residue[];
  scannedAt: string;
  notes: string[];
}

export interface RemovalItem {
  kind: ResidueKind;
  category: Category;
  path: string;
  label: string;
  valueName: string | null;
}

export interface RemovalRequest {
  target: ScanTarget;
  items: RemovalItem[];
  restorePoint: boolean;
}

export type ItemState = "recycled" | "removed" | "skipped" | "refused" | "needsElevation" | "failed";

/** Adjacent-tagged côté Rust : `reason` absent pour les états sans motif. */
export interface ItemStatus {
  state: ItemState;
  reason?: string | null;
}

export interface ItemOutcome {
  kind: ResidueKind;
  category: Category;
  path: string;
  label: string;
  valueName: string | null;
  status: ItemStatus;
  backup: string | null;
}

export interface OperationRecord {
  id: string;
  target: ScanTarget;
  startedAt: string;
  restorePoint: string;
  items: ItemOutcome[];
  undoneAt: string | null;
}

export interface UndoOutcome {
  registryRestored: number;
  registryFailed: number;
  filesInRecycleBin: number;
  /** Objets système retirés : non recréés (définition conservée au journal). */
  systemRemoved: number;
  note: string;
}

export interface RunningProcess {
  pid: number;
  name: string;
  exePath: string;
}

export interface Settings {
  /** Cocher d'avance le point de restauration dans la confirmation de retrait. */
  restorePointDefault: boolean;
  /** Inclure la catégorie cosmétique « traces d'exécution » dans les analyses. */
  scanTraces: boolean;
}
