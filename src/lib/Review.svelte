<script lang="ts">
  import { onMount } from "svelte";
  import { fade, scale } from "svelte/transition";
  import { cubicOut } from "svelte/easing";
  import { revealItemInDir } from "@tauri-apps/plugin-opener";
  import {
    closeProcess,
    directorySize,
    elevateOperation,
    getSettings,
    openRecycleBin,
    openRegistryKey,
    performRemoval,
    processesInDir,
    undoOperation,
  } from "$lib/api";
  import { focusTrap } from "$lib/focusTrap";
  import { formatBytes } from "$lib/format";
  import type {
    Category,
    Confidence,
    ItemState,
    OperationRecord,
    Residue,
    ReviewMode,
    RunningProcess,
    ScanReport,
    UndoOutcome,
  } from "$lib/types";

  let { report, mode, onClose }: { report: ScanReport; mode: ReviewMode; onClose: () => void } =
    $props();

  const preview = $derived(mode === "preview");
  const forced = $derived(mode === "forced");
  // L'aperçu est la seule revue qui n'agit pas : on désinstalle d'abord.
  const canRemove = $derived(mode !== "preview");

  const GROUP_ORDER: Category[] = ["files", "registry", "startup", "shortcuts", "system", "traces"];
  const categoryLabels: Record<Category, string> = {
    files: "Fichiers",
    registry: "Registre",
    startup: "Démarrage automatique",
    shortcuts: "Raccourcis",
    system: "Objets système",
    traces: "Traces d'exécution",
  };
  const confidenceLabels: Record<Confidence, string> = {
    tresSur: "Très sûr",
    sur: "Sûr",
    douteux: "Douteux",
  };

  const keyOf = (r: Residue) => `${r.path.toLowerCase()} ${(r.valueName ?? "").toLowerCase()}`;
  const sizeable = (r: Residue) => r.kind === "folder" || r.kind === "file";
  const isRegistry = (r: Residue) => r.kind === "registryKey" || r.kind === "registryValue";
  // Objets système : retirés via leur API, sans corbeille — jamais présélectionnés.
  const isSystem = (r: Residue) => r.category === "system";
  const level = (c: Confidence) => (c === "tresSur" ? 3 : c === "sur" ? 2 : 1);
  const boxState = (s: "all" | "some" | "none") =>
    s === "all" ? "on" : s === "some" ? "mixed" : "off";

  const removable = $derived(report.residues.filter((r) => r.protected === null));
  const guarded = $derived(report.residues.filter((r) => r.protected !== null));
  const hasSizeable = $derived(removable.some(sizeable));

  // Présélection : rien sous le seuil haut (cf. modèle de sécurité). Seuls les
  // résidus « très sûrs » partent cochés ; le reste attend une revue explicite.
  // Le parent remonte le composant par rapport, donc cet instantané initial colle.
  let checked = $state<Record<string, boolean>>(initialSelection());

  function initialSelection(): Record<string, boolean> {
    return Object.fromEntries(
      report.residues
        .filter((r) => r.protected === null)
        .map((r) => [keyOf(r), r.confidence === "tresSur" && !isSystem(r)]),
    );
  }
  let sizes = $state<Record<string, number>>({});
  let collapsed = $state<Record<Category, boolean>>({
    files: false,
    registry: false,
    startup: false,
    shortcuts: false,
    system: false,
    traces: true,
  });
  let processes = $state<RunningProcess[]>([]);
  let confirming = $state(false);
  let removalPhase = $state<"confirm" | "working" | "done">("confirm");
  let restorePoint = $state(false);
  // Défaut piloté par les réglages ; chargé au montage, réappliqué à chaque reset.
  let restorePointDefault = $state(false);
  let result = $state<OperationRecord | null>(null);
  let undoResult = $state<UndoOutcome | null>(null);
  let undoing = $state(false);
  let elevating = $state(false);
  // L'issue d'une relance élevée (UAC refusé, échec) : affichée dans la boîte de
  // confirmation, car le bandeau `notice` du pied passe derrière l'overlay.
  let elevateError = $state("");
  let notice = $state("");

  const groups = $derived(
    GROUP_ORDER.map((cat) => ({ cat, items: removable.filter((r) => r.category === cat) })).filter(
      (g) => g.items.length > 0,
    ),
  );

  const bytesOf = (items: Residue[]) => items.reduce((sum, r) => sum + (sizes[keyOf(r)] ?? 0), 0);
  const recoverableBytes = $derived(bytesOf(removable));
  const measured = $derived(removable.filter(sizeable).every((r) => keyOf(r) in sizes));
  const selectedItems = $derived(removable.filter((r) => checked[keyOf(r)]));
  const selectedBytes = $derived(bytesOf(selectedItems));
  const selectedSystem = $derived(selectedItems.filter(isSystem).length);
  const allState = $derived(stateOf(removable));
  const selectedByGroup = $derived(
    GROUP_ORDER.map((cat) => ({
      cat,
      n: selectedItems.filter((r) => r.category === cat).length,
    })).filter((g) => g.n > 0),
  );

  function stateOf(items: Residue[]): "all" | "some" | "none" {
    const on = items.reduce((n, r) => n + (checked[keyOf(r)] ? 1 : 0), 0);
    return on === 0 ? "none" : on === items.length ? "all" : "some";
  }

  function toggle(r: Residue) {
    const k = keyOf(r);
    checked = { ...checked, [k]: !checked[k] };
  }

  function toggleGroup(items: Residue[]) {
    const target = stateOf(items) !== "all";
    const next = { ...checked };
    for (const r of items) next[keyOf(r)] = target;
    checked = next;
  }

  function toggleAll() {
    const target = allState !== "all";
    checked = Object.fromEntries(removable.map((r) => [keyOf(r), target]));
  }

  async function inspect(r: Residue) {
    try {
      if (isRegistry(r)) await openRegistryKey(r.path);
      else await revealItemInDir(r.path);
    } catch (e) {
      flash(isRegistry(r) ? String(e) : "L'Explorateur n'a pas pu ouvrir cet emplacement.");
    }
  }

  async function copyPath(r: Residue) {
    try {
      await navigator.clipboard.writeText(r.path);
      flash("Chemin copié.");
    } catch {
      flash("Copie impossible.");
    }
  }

  async function measureSizes() {
    const targets = removable.filter(sizeable);
    let next = 0;
    const worker = async () => {
      while (next < targets.length) {
        const r = targets[next++];
        let bytes = 0;
        try {
          bytes = await directorySize(r.path);
        } catch {
          // Best-effort : un chemin illisible reste à zéro, sans bloquer le total.
        }
        sizes = { ...sizes, [keyOf(r)]: bytes };
      }
    };
    await Promise.all(Array.from({ length: Math.min(4, targets.length) }, worker));
  }

  async function refreshProcesses() {
    if (!canRemove || !report.target.installDir) return;
    try {
      processes = await processesInDir(report.target.installDir);
    } catch {
      processes = [];
    }
  }

  async function endProcess(p: RunningProcess, force: boolean) {
    try {
      await closeProcess(p.pid, force);
    } catch (e) {
      flash(String(e));
    }
    // Laisser la fenêtre se fermer, puis refléter la réalité plutôt qu'un retour.
    setTimeout(refreshProcesses, 700);
  }

  let noticeTimer: ReturnType<typeof setTimeout>;
  function flash(message: string) {
    notice = message;
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => (notice = ""), 2600);
  }

  // Ordre, libellés et ton (couleur = gravité) des états dans le récapitulatif d'après-coup.
  const stateOrder: ItemState[] = ["recycled", "removed", "needsElevation", "failed", "refused", "skipped"];
  const stateLabels: Record<ItemState, string> = {
    recycled: "à la corbeille",
    removed: "retiré",
    needsElevation: "droits administrateur requis",
    failed: "en échec",
    refused: "protégé au dernier contrôle",
    skipped: "déjà absent",
  };
  const stateTone: Record<ItemState, string> = {
    recycled: "bg-accent",
    removed: "bg-accent",
    needsElevation: "bg-accent",
    failed: "bg-danger",
    refused: "bg-faint",
    skipped: "bg-faint",
  };
  const outcomeSummary = $derived.by(() => {
    const counts = new Map<ItemState, number>();
    for (const it of result?.items ?? []) counts.set(it.status.state, (counts.get(it.status.state) ?? 0) + 1);
    return stateOrder.filter((s) => counts.has(s)).map((s) => ({ state: s, n: counts.get(s)! }));
  });
  const removedAnything = $derived(
    (result?.items ?? []).some((it) => it.status.state === "recycled" || it.status.state === "removed"),
  );
  const needsElevationCount = $derived(
    (result?.items ?? []).filter((it) => it.status.state === "needsElevation").length,
  );

  async function runRemoval() {
    removalPhase = "working";
    try {
      result = await performRemoval({
        target: report.target,
        items: selectedItems.map((r) => ({
          kind: r.kind,
          category: r.category,
          path: r.path,
          label: r.label,
          valueName: r.valueName,
        })),
        restorePoint,
      });
      removalPhase = "done";
    } catch (e) {
      flash(String(e));
      removalPhase = "confirm";
    }
  }

  async function runUndo() {
    if (!result || undoing) return;
    undoing = true;
    try {
      undoResult = await undoOperation(result.id);
    } catch (e) {
      flash(String(e));
    } finally {
      undoing = false;
    }
  }

  // Reprend en administrateur les items restés en zone machine. La relance élevée
  // rejoue l'opération et réécrit le journal ; on remplace le récapitulatif par
  // le journal relu, qui recompte tout seul les états (dérivés de result.items).
  async function runElevation() {
    if (!result || elevating) return;
    elevating = true;
    elevateError = "";
    try {
      result = await elevateOperation(result.id);
    } catch (e) {
      elevateError = String(e);
    } finally {
      elevating = false;
    }
  }

  function closeConfirm() {
    confirming = false;
    removalPhase = "confirm";
    restorePoint = restorePointDefault;
    result = null;
    undoResult = null;
    elevateError = "";
  }

  onMount(() => {
    measureSizes();
    refreshProcesses();
    getSettings()
      .then((s) => {
        restorePointDefault = s.restorePointDefault;
        restorePoint = restorePointDefault;
      })
      .catch(() => {});
  });
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key !== "Escape") return;
    e.stopPropagation();
    if (!confirming) {
      onClose();
    } else if (removalPhase === "working") {
      // Un retrait en cours ne s'interrompt pas au clavier.
    } else if (removalPhase === "done") {
      onClose();
    } else {
      closeConfirm();
    }
  }}
/>

<div
  class="fixed inset-0 z-40 flex flex-col bg-bg"
  role="dialog"
  aria-modal="true"
  aria-label={preview ? "Aperçu du nettoyage" : forced ? "Retrait forcé" : "Résidus à retirer"}
  tabindex="-1"
  in:fade={{ duration: 130 }}
  use:focusTrap
>
  <header class="flex items-start justify-between gap-6 px-7 pb-4 pt-5">
    <div class="min-w-0">
      <h1 class="text-title font-semibold tracking-tight">
        {preview ? "Aperçu du nettoyage" : forced ? "Retrait forcé" : "Résidus à retirer"}
      </h1>
      <p class="mt-1 truncate text-dim">
        <span class="text-text">{report.target.name}</span>
        {#if removable.length}
          <span class="text-faint">·</span>
          {removable.length} résidu{removable.length > 1 ? "s" : ""}
          {#if hasSizeable}
            <span class="text-faint">·</span>
            <span class="text-text">{measured ? formatBytes(recoverableBytes) : `${formatBytes(recoverableBytes)}…`}</span>
            récupérable{recoverableBytes > 1024 ? "s" : ""}
          {/if}
        {:else}
          <span class="text-faint">·</span> aucun résidu à retirer
        {/if}
      </p>
    </div>
    <button
      class="-mr-1 shrink-0 rounded-md p-1.5 text-faint hover:bg-raised hover:text-text"
      onclick={onClose}
      title="Fermer (Échap)"
      aria-label="Fermer"
    >
      {@render close()}
    </button>
  </header>

  <div class="min-h-0 flex-1 overflow-y-auto border-t border-edge">
    {#if preview}
      <p class="border-b border-edge bg-surface px-7 py-2.5 text-dim">
        <span class="text-accent">Aperçu</span> — « {report.target.name} » est encore installé. Ceci
        simule le nettoyage qui suivrait sa désinstallation ; rien n'est retiré ici.
      </p>
    {:else if forced}
      <p class="border-b border-edge bg-surface px-7 py-2.5 text-dim">
        <span class="text-accent">Retrait forcé</span> — aucun désinstalleur n'a été exécuté ; « {report
          .target.name} » n'en a plus. exérèse retire directement les fichiers, clés et raccourcis
        repérés — d'éventuels services ou licences, eux, ne sont pas défaits. Tout part à la corbeille
        et reste annulable.
      </p>
    {/if}

    {#each report.notes as note (note)}
      <p class="border-b border-edge bg-surface px-7 py-2.5 text-faint">{note}</p>
    {/each}

    {#if processes.length}
      <div class="border-b border-edge bg-surface px-7 py-3.5">
        <p class="text-text">
          {processes.length} processus tourne{processes.length > 1 ? "nt" : ""} encore depuis ce dossier
          — ses fichiers resteront verrouillés tant qu'il est ouvert.
        </p>
        <ul class="mt-2.5 space-y-1.5">
          {#each processes as p (p.pid)}
            <li class="flex items-center gap-3">
              <span class="shrink-0 text-dim">{p.name}</span>
              <span class="shrink-0 font-mono text-mono text-faint">PID {p.pid}</span>
              <span class="min-w-0 flex-1 truncate font-mono text-mono text-faint" title={p.exePath}>
                {p.exePath}
              </span>
              <button
                class="shrink-0 rounded-md border border-edge px-2.5 py-1 text-meta text-dim hover:bg-raised hover:text-text"
                onclick={() => endProcess(p, false)}
              >
                Fermer
              </button>
              <button
                class="shrink-0 rounded-md px-2.5 py-1 text-meta text-danger hover:bg-danger/12"
                onclick={() => endProcess(p, true)}
              >
                Forcer
              </button>
            </li>
          {/each}
        </ul>
      </div>
    {/if}

    {#if removable.length}
      <div class="flex items-center gap-3 px-7 pb-2.5 pt-3.5">
        {@render checkbox(boxState(allState), toggleAll, "Tout sélectionner")}
        <span class="text-faint">
          Présélection : seuls les résidus <span class="text-dim">très sûrs</span> sont cochés. Revoyez
          le reste avant de retirer.
        </span>
      </div>

      {#each groups as g (g.cat)}
        <section>
          <div
            class="sticky top-0 z-10 flex items-center gap-3 border-y border-edge bg-bg px-7 py-2"
          >
            {@render checkbox(
              boxState(stateOf(g.items)),
              () => toggleGroup(g.items),
              `Tout ${categoryLabels[g.cat]}`,
            )}
            <button
              class="flex items-center gap-1.5 text-meta font-medium uppercase tracking-[0.09em] text-dim hover:text-text"
              onclick={() => (collapsed[g.cat] = !collapsed[g.cat])}
            >
              <span class="inline-block leading-none text-faint transition-transform duration-150 {collapsed[g.cat] ? '' : 'rotate-90'}">›</span>
              {categoryLabels[g.cat]}
            </button>
            <span class="tabular-nums text-meta text-faint">{g.items.length}</span>
            <div class="flex-1"></div>
            {#if g.items.some(sizeable)}
              <span class="tabular-nums text-meta text-faint">{formatBytes(bytesOf(g.items))}</span>
            {/if}
          </div>
          {#if !collapsed[g.cat]}
            <div class="divide-y divide-edge/40">
              {#each g.items as r (keyOf(r))}
                {@render row(r)}
              {/each}
            </div>
          {/if}
        </section>
      {/each}
    {:else}
      <div class="flex flex-col items-center justify-center px-7 py-24 text-center">
        <span class="mb-4 flex h-11 w-11 items-center justify-center rounded-full border border-edge text-faint">
          {@render check()}
        </span>
        <p class="text-head text-text">
          {guarded.length ? "Rien à retirer." : "Aucun résidu détecté."}
        </p>
        <p class="mt-1.5 max-w-md text-dim">
          {#if guarded.length}
            Les seuls éléments trouvés sont protégés par le filet de sécurité (ci-dessous) — exérèse
            n'y touchera pas.
          {:else}
            « {report.target.name} » est parti proprement : aucun fichier, clé ou raccourci résiduel
            dans les zones connues.
          {/if}
        </p>
      </div>
    {/if}

    {#if guarded.length}
      <section>
        <div class="sticky top-0 z-10 flex items-center gap-3 border-y border-edge bg-bg px-7 py-2">
          <span class="flex h-[18px] w-[18px] items-center justify-center text-faint">
            {@render lock()}
          </span>
          <span class="text-meta font-medium uppercase tracking-[0.09em] text-dim">
            Protégés — le filet de sécurité
          </span>
          <span class="tabular-nums text-meta text-faint">{guarded.length}</span>
        </div>
        <div class="divide-y divide-edge/40">
          {#each guarded as r (keyOf(r))}
            <div class="flex gap-3 px-7 py-2.5">
              <span
                class="mt-px flex h-[18px] w-[18px] shrink-0 items-center justify-center text-faint"
                title="Protégé — non retirable"
              >
                {@render lock()}
              </span>
              <div class="min-w-0 flex-1">
                <span class="text-dim">{r.label}</span>
                <p class="truncate font-mono text-mono text-faint" title={r.path}>{r.path}</p>
                <p class="mt-1 text-dim">Protégé — {r.protected}</p>
              </div>
            </div>
          {/each}
        </div>
      </section>
    {/if}
  </div>

  <footer class="flex items-center justify-between gap-4 border-t border-edge px-7 py-3">
    <div class="min-w-0 text-dim">
      {#if removable.length}
        {#if selectedItems.length}
          <span class="text-accent">{selectedItems.length}</span> sélectionné{selectedItems.length > 1
            ? "s"
            : ""}{#if selectedBytes > 0} · {formatBytes(selectedBytes)}{/if}
        {:else}
          Rien de sélectionné
        {/if}
      {/if}
      {#if notice}<span class="ml-3 text-faint">{notice}</span>{/if}
    </div>
    <div class="flex shrink-0 items-center gap-2">
      <button
        class="rounded-md border border-edge px-3.5 py-1.5 text-dim hover:bg-raised hover:text-text"
        onclick={onClose}
      >
        Fermer
      </button>
      {#if removable.length && canRemove}
        <button
          class="rounded-md bg-accent px-3.5 py-1.5 font-medium text-accent-ink hover:bg-accent-bright disabled:cursor-not-allowed disabled:bg-raised disabled:text-faint"
          disabled={selectedItems.length === 0}
          onclick={() => (confirming = true)}
        >
          Retirer la sélection
        </button>
      {/if}
    </div>
  </footer>
</div>

{#if confirming}
  <div
    class="fixed inset-0 z-50 flex items-center justify-center bg-black/60 px-6"
    role="dialog"
    aria-modal="true"
    tabindex="-1"
    transition:fade={{ duration: 120 }}
    use:focusTrap
  >
    <div
      class="w-[460px] max-w-full rounded-xl border border-edge bg-surface shadow-2xl"
      in:scale={{ start: 0.96, duration: 150, easing: cubicOut }}
    >
      <div class="px-6 pt-5">
        <h2 class="text-head font-semibold leading-tight">
          {#if removalPhase === "confirm"}
            Confirmer le retrait
          {:else if removalPhase === "working"}
            Retrait en cours
          {:else if undoResult}
            Nettoyage annulé
          {:else}
            Nettoyage terminé
          {/if}
        </h2>
      </div>

      <div class="px-6 py-4 text-dim">
        {#if removalPhase === "confirm"}
          <p class="leading-relaxed">
            <span class="text-text"
              >{selectedItems.length} élément{selectedItems.length > 1 ? "s" : ""}</span
            >{#if selectedBytes > 0} · <span class="text-text">{formatBytes(selectedBytes)}</span
              >{/if} à retirer.
          </p>
          <ul class="mt-3 space-y-1">
            {#each selectedByGroup as g (g.cat)}
              <li class="flex justify-between">
                <span>{categoryLabels[g.cat]}</span>
                <span class="tabular-nums text-faint">{g.n}</span>
              </li>
            {/each}
          </ul>
          {#if selectedSystem < selectedItems.length}
            <p class="mt-3.5 flex gap-2 text-faint">
              <span class="mt-px shrink-0 text-accent">{@render lock()}</span>
              Fichiers à la corbeille, clés de registre exportées en .reg avant suppression — ce
              nettoyage-là reste annulable.
            </p>
          {/if}
          {#if selectedSystem > 0}
            <p class="mt-3 flex gap-2 text-faint">
              <span class="mt-px shrink-0 text-danger">{@render lock()}</span>
              <span>
                <span class="text-text"
                  >{selectedSystem} objet{selectedSystem > 1 ? "s" : ""} système</span
                >
                (service, tâche) — retiré{selectedSystem > 1 ? "s" : ""} définitivement, sans
                corbeille. Leur définition complète est journalisée (réimportable), mais l'annulation
                ne les recrée pas.
              </span>
            </p>
          {/if}
          <button
            type="button"
            role="checkbox"
            aria-checked={restorePoint ? "true" : "false"}
            class="group mt-4 flex w-full items-start gap-2.5 text-left"
            onclick={() => (restorePoint = !restorePoint)}
          >
            {@render checkboxBox(restorePoint ? "on" : "off")}
            <span class="text-dim group-hover:text-text">
              Créer un point de restauration d'abord
              <span class="block text-faint">Nécessite les droits administrateur.</span>
            </span>
          </button>
        {:else if removalPhase === "working"}
          <div class="flex items-center gap-3 py-2">
            <span class="h-2 w-2 rounded-full bg-accent animate-breathe"></span>
            <span>Sauvegarde puis retrait de la sélection…</span>
          </div>
        {:else if undoResult}
          <p class="text-text">{undoResult.note}</p>
          {#if undoResult.filesInRecycleBin > 0}
            <p class="mt-2 text-faint">
              Les fichiers avaient été envoyés à la corbeille — ressortez-les de là si besoin, la
              restauration automatique n'étant pas garantie.
            </p>
          {/if}
        {:else}
          <ul class="space-y-1.5">
            {#each outcomeSummary as row (row.state)}
              <li class="flex items-center justify-between gap-4">
                <span class="flex items-center gap-2.5">
                  <span class="h-1.5 w-1.5 rounded-full {stateTone[row.state]}"></span>
                  {stateLabels[row.state]}
                </span>
                <span class="tabular-nums text-faint">{row.n}</span>
              </li>
            {/each}
          </ul>
          {#if result && result.restorePoint !== "non demandé"}
            <p class="mt-3 text-faint">Point de restauration : {result.restorePoint}.</p>
          {/if}
          {#if needsElevationCount > 0}
            <p class="mt-3 flex gap-2 text-faint">
              <span class="mt-px shrink-0 text-accent">{@render lock()}</span>
              <span>
                <span class="text-text"
                  >{needsElevationCount} élément{needsElevationCount > 1 ? "s" : ""}</span
                >
                en zone machine (HKLM, Program Files) {needsElevationCount > 1 ? "attendent" : "attend"}
                les droits administrateur. « Retirer en administrateur » relance exérèse élevé et reprend
                leur retrait, ici même.
              </span>
            </p>
          {/if}
          {#if elevateError}
            <p class="mt-3 text-dim">{elevateError}</p>
          {/if}
          <p class="mt-3 text-faint">
            Détail complet et sauvegardes .reg conservés dans le journal de l'opération.
          </p>
        {/if}
      </div>

      <div class="flex justify-end gap-2 border-t border-edge px-6 py-4">
        {#if removalPhase === "confirm"}
          <button
            class="rounded-md border border-edge px-3.5 py-1.5 text-dim hover:bg-raised hover:text-text"
            onclick={closeConfirm}
            data-autofocus
          >
            Revenir
          </button>
          <button
            class="rounded-md bg-accent px-3.5 py-1.5 font-medium text-accent-ink hover:bg-accent-bright"
            onclick={runRemoval}
          >
            {selectedSystem > 0 ? "Retirer la sélection" : "Envoyer à la corbeille"}
          </button>
        {:else if removalPhase === "working"}
          <button class="rounded-md border border-edge px-3.5 py-1.5 text-faint" disabled>
            Retrait en cours…
          </button>
        {:else if undoResult}
          {#if undoResult.filesInRecycleBin > 0}
            <button
              class="rounded-md border border-edge px-3.5 py-1.5 text-dim hover:bg-raised hover:text-text"
              onclick={() => openRecycleBin().catch(() => flash("La corbeille n'a pas pu être ouverte."))}
            >
              Ouvrir la corbeille
            </button>
          {/if}
          <button
            class="rounded-md bg-accent px-3.5 py-1.5 font-medium text-accent-ink hover:bg-accent-bright"
            onclick={onClose}
          >
            Terminer
          </button>
        {:else}
          {#if removedAnything}
            <button
              class="rounded-md border border-edge px-3.5 py-1.5 text-dim hover:bg-raised hover:text-text disabled:opacity-40"
              disabled={undoing || elevating}
              onclick={runUndo}
            >
              {undoing ? "Annulation…" : "Annuler ce nettoyage"}
            </button>
          {/if}
          <button
            class="rounded-md px-3.5 py-1.5 font-medium {needsElevationCount > 0
              ? 'border border-edge text-dim hover:bg-raised hover:text-text'
              : 'bg-accent text-accent-ink hover:bg-accent-bright'}"
            onclick={onClose}
          >
            Terminer
          </button>
          {#if needsElevationCount > 0}
            <button
              class="rounded-md bg-accent px-3.5 py-1.5 font-medium text-accent-ink hover:bg-accent-bright disabled:cursor-not-allowed disabled:opacity-60"
              disabled={elevating}
              onclick={runElevation}
            >
              {elevating ? "Élévation en cours…" : "Retirer en administrateur"}
            </button>
          {/if}
        {/if}
      </div>
    </div>
  </div>
{/if}

{#snippet checkboxBox(state: "on" | "off" | "mixed")}
  <span
    class="flex h-[18px] w-[18px] shrink-0 items-center justify-center rounded-[5px] border transition-colors
           {state === 'off' ? 'border-faint group-hover:border-dim' : 'border-accent bg-accent'}"
  >
    {#if state === "on"}
      <svg
        viewBox="0 0 12 12"
        class="h-3 w-3 text-accent-ink"
        fill="none"
        stroke="currentColor"
        stroke-width="1.9"
        stroke-linecap="round"
        stroke-linejoin="round"
      >
        <path d="M2.5 6.2 5 8.4 9.5 3.4" />
      </svg>
    {:else if state === "mixed"}
      <span class="h-[2px] w-2.5 rounded-full bg-accent-ink"></span>
    {/if}
  </span>
{/snippet}

{#snippet checkbox(state: "on" | "off" | "mixed", onToggle: () => void, label: string)}
  <button
    type="button"
    role="checkbox"
    aria-checked={state === "on" ? "true" : state === "mixed" ? "mixed" : "false"}
    aria-label={label}
    onclick={(e) => {
      e.stopPropagation();
      onToggle();
    }}
    class="group flex rounded-[5px]"
  >
    {@render checkboxBox(state)}
  </button>
{/snippet}

{#snippet meter(c: Confidence)}
  <span class="flex items-center gap-2" title={`Confiance : ${confidenceLabels[c]}`}>
    <span class="text-meta text-faint">{confidenceLabels[c]}</span>
    <span class="flex items-center gap-[2px]">
      {#each [0, 1, 2] as i (i)}
        <span class="h-2.5 w-[3px] rounded-full {i < level(c) ? 'bg-accent' : 'bg-edge'}"></span>
      {/each}
    </span>
  </span>
{/snippet}

{#snippet lock()}
  <svg viewBox="0 0 12 12" class="h-3 w-3" fill="none" stroke="currentColor" stroke-width="1">
    <rect x="2.5" y="5.5" width="7" height="4.5" rx="1" />
    <path d="M4 5.5V4a2 2 0 0 1 4 0v1.5" />
  </svg>
{/snippet}

{#snippet check()}
  <svg viewBox="0 0 16 16" class="h-4 w-4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">
    <path d="M3.5 8.5 6.5 11.5 12.5 5" />
  </svg>
{/snippet}

{#snippet close()}
  <svg viewBox="0 0 16 16" class="h-[15px] w-[15px]" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round">
    <path d="M4 4l8 8M12 4l-8 8" />
  </svg>
{/snippet}

{#snippet row(r: Residue)}
  <div class="group flex gap-3 px-7 py-2.5 hover:bg-surface">
    {@render checkbox(checked[keyOf(r)] ? "on" : "off", () => toggle(r), `Sélectionner ${r.label}`)}
    <div class="min-w-0 flex-1">
      <div class="flex items-baseline justify-between gap-4">
        <span class="truncate text-text" title={r.label}>{r.label}</span>
        <div class="flex shrink-0 items-center gap-3">
          {@render meter(r.confidence)}
          {#if sizeable(r)}
            <span class="w-16 text-right tabular-nums text-dim">
              {keyOf(r) in sizes ? formatBytes(sizes[keyOf(r)]) : "…"}
            </span>
          {/if}
        </div>
      </div>
      <p class="mt-0.5 truncate font-mono text-mono text-faint" title={r.path}>{r.path}</p>
      {#if r.evidence.length}
        <ul class="mt-1.5 space-y-0.5 border-l border-edge pl-2.5">
          {#each r.evidence as e (e)}
            <li class="leading-snug text-dim">{e}</li>
          {/each}
        </ul>
      {/if}
      <div
        class="mt-1.5 flex gap-4 text-faint opacity-0 transition-opacity focus-within:opacity-100 group-hover:opacity-100"
      >
        {#if !isSystem(r)}
          <button class="hover:text-accent" onclick={() => inspect(r)}>
            {isRegistry(r) ? "Ouvrir dans regedit" : "Ouvrir dans l'Explorateur"}
          </button>
        {/if}
        <button class="hover:text-accent" onclick={() => copyPath(r)}>
          {isSystem(r) ? "Copier le nom" : "Copier le chemin"}
        </button>
      </div>
    </div>
  </div>
{/snippet}
