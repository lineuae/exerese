import { invoke } from "@tauri-apps/api/core";
import type {
  IconSource,
  Inventory,
  OperationRecord,
  Program,
  RemovalRequest,
  RunningProcess,
  ScanReport,
  Settings,
  UndoOutcome,
  UninstallSnapshot,
  UninstallStart,
} from "./types";

export function listPrograms(): Promise<Inventory> {
  return invoke("list_programs");
}

export function startUninstall(program: Program): Promise<UninstallStart> {
  return invoke("start_uninstall", { program });
}

export function isRemoved(probe: {
  registryKey: string | null;
  packageFullName: string | null;
}): Promise<boolean> {
  return invoke("is_removed", { probe });
}

export function loadIcons(
  items: { id: string; source: IconSource }[],
): Promise<Record<string, string>> {
  return invoke("load_icons", { items });
}

export function openRegistryKey(key: string): Promise<void> {
  return invoke("open_registry_key", { key });
}

/** Scan des résidus après une désinstallation native (flux réel phase 3→4). */
export function scanSnapshot(snapshot: UninstallSnapshot): Promise<ScanReport> {
  return invoke("scan_snapshot", { snapshot });
}

/** Aperçu des résidus d'un programme encore installé, sans le désinstaller. */
export function scanInstalled(program: Program): Promise<ScanReport> {
  return invoke("scan_installed", { program });
}

/** Retrait forcé : amorce un scan depuis un dossier ou un exécutable pointé. */
export function scanPath(path: string): Promise<ScanReport> {
  return invoke("scan_path", { path });
}

/** Taille récupérable d'un fichier ou dossier, calculée à la demande (différé). */
export function directorySize(path: string): Promise<number> {
  return invoke("directory_size", { path });
}

/** Processus tournant encore depuis un dossier — leurs fichiers sont verrouillés. */
export function processesInDir(dir: string): Promise<RunningProcess[]> {
  return invoke("processes_in_dir", { dir });
}

/** Ferme un processus : proprement (WM_CLOSE), de force sur demande explicite. */
export function closeProcess(pid: number, force: boolean): Promise<void> {
  return invoke("close_process", { pid, force });
}

/** Retire réversiblement la sélection revue (phase 5) et journalise l'opération. */
export function performRemoval(request: RemovalRequest): Promise<OperationRecord> {
  return invoke("perform_removal", { request });
}

/** Annule un nettoyage : réimport .reg + décompte des fichiers en corbeille. */
export function undoOperation(operationId: string): Promise<UndoOutcome> {
  return invoke("undo_operation", { operationId });
}

/** Reprend en administrateur les items en zone machine d'une opération journalisée. */
export function elevateOperation(operationId: string): Promise<OperationRecord> {
  return invoke("elevate_operation", { operationId });
}

/** Les opérations passées, de la plus récente à la plus ancienne. */
export function listOperations(): Promise<OperationRecord[]> {
  return invoke("list_operations");
}

/** Ouvre la corbeille — repli honnête quand la restauration auto n'est pas sûre. */
export function openRecycleBin(): Promise<void> {
  return invoke("open_recycle_bin");
}

/** Préférences persistées (point de restauration par défaut, analyse des traces). */
export function getSettings(): Promise<Settings> {
  return invoke("get_settings");
}

export function setSettings(settings: Settings): Promise<void> {
  return invoke("set_settings", { settings });
}

/** Ouvre le dossier des journaux de diagnostic dans l'Explorateur. */
export function openLogsDir(): Promise<void> {
  return invoke("open_logs_dir");
}

/** Vrai au tout premier lancement, tant que le panneau de confiance n'a pas été vu. */
export function trustPending(): Promise<boolean> {
  return invoke("trust_pending");
}

/** Acquitte le panneau de confiance — il ne reparaîtra plus. */
export function acknowledgeTrust(): Promise<void> {
  return invoke("acknowledge_trust");
}
