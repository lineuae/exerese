<script lang="ts">
  import { onMount } from "svelte";
  import { revealItemInDir } from "@tauri-apps/plugin-opener";
  import { listPrograms, loadIcons, openRegistryKey, scanInstalled, scanSnapshot } from "$lib/api";
  import { fold, formatBytes, formatDate } from "$lib/format";
  import type { LocationSource, Program, ScanReport, UninstallSnapshot } from "$lib/types";
  import Review from "$lib/Review.svelte";
  import Uninstall from "$lib/Uninstall.svelte";

  let programs = $state<Program[]>([]);
  let warnings = $state<string[]>([]);
  let icons = $state<Record<string, string>>({});
  let phase = $state<"loading" | "ready" | "failed">("loading");
  let error = $state("");
  let refreshing = $state(false);

  let query = $state("");
  type SortKey = "name" | "publisher" | "sizeBytes" | "installedOn";
  let sortKey = $state<SortKey>("name");
  let sortAsc = $state(true);
  let selectedId = $state<string | null>(null);
  let removing = $state<Program | null>(null);
  let review = $state<{ report: ScanReport; preview: boolean } | null>(null);
  let scanning = $state<string | null>(null);
  let notice = $state("");

  const collator = new Intl.Collator("fr", { sensitivity: "base" });

  const selected = $derived(programs.find((p) => p.id === selectedId) ?? null);
  const totalSize = $derived(programs.reduce((sum, p) => sum + (p.sizeBytes ?? 0), 0));

  const visible = $derived.by(() => {
    const needle = fold(query.trim());
    const filtered = needle
      ? programs.filter(
          (p) =>
            fold(p.name).includes(needle) ||
            (p.publisher !== null && fold(p.publisher).includes(needle)),
        )
      : programs;
    if (sortKey === "name") {
      const rows = [...filtered].sort((a, b) => collator.compare(a.name, b.name));
      return sortAsc ? rows : rows.reverse();
    }
    const value = (p: Program) =>
      sortKey === "publisher" ? p.publisher : sortKey === "sizeBytes" ? p.sizeBytes : p.installedOn;
    const present = filtered.filter((p) => value(p) !== null);
    const absent = filtered
      .filter((p) => value(p) === null)
      .sort((a, b) => collator.compare(a.name, b.name));
    present.sort((a, b) => {
      const va = value(a)!;
      const vb = value(b)!;
      const cmp =
        typeof va === "number" ? va - (vb as number) : collator.compare(va, vb as string);
      return (sortAsc ? 1 : -1) * (cmp || collator.compare(a.name, b.name));
    });
    return [...present, ...absent];
  });

  const originLabels = { msi: "MSI", exe: "EXE", store: "Store" } as const;
  const scopeLabels = { machine: "Machine (tous les utilisateurs)", user: "Utilisateur courant" };
  const sourceLabels: Record<LocationSource, string> = {
    installLocation: "déclaré à l'installation",
    displayIcon: "déduit de l'icône",
    uninstallString: "déduit du désinstalleur",
    msiDatabase: "base Windows Installer",
    appPaths: "App Paths",
    shortcut: "déduit d'un raccourci",
  };

  async function refresh() {
    refreshing = true;
    try {
      const inventory = await listPrograms();
      programs = inventory.programs;
      warnings = inventory.warnings;
      phase = "ready";
      error = "";
      void fetchMissingIcons();
    } catch (e) {
      error = String(e);
      if (phase !== "ready") phase = "failed";
    } finally {
      refreshing = false;
    }
  }

  async function fetchMissingIcons() {
    const missing = programs
      .filter((p) => p.icon !== null && !(p.id in icons))
      .map((p) => ({ id: p.id, source: p.icon! }));
    for (let i = 0; i < missing.length; i += 32) {
      try {
        const chunk = await loadIcons(missing.slice(i, i + 32));
        icons = { ...icons, ...chunk };
      } catch {
        break;
      }
    }
  }

  function toggleSort(key: SortKey) {
    if (sortKey === key) {
      sortAsc = !sortAsc;
    } else {
      sortKey = key;
      sortAsc = key === "name" || key === "publisher";
    }
  }

  async function copy(text: string, label: string) {
    try {
      await navigator.clipboard.writeText(text);
      flash(`${label} copié.`);
    } catch {
      flash("Copie impossible.");
    }
  }

  async function reveal(path: string) {
    try {
      await revealItemInDir(path);
    } catch {
      flash("L'Explorateur n'a pas pu ouvrir ce dossier.");
    }
  }

  async function openKey(key: string) {
    try {
      await openRegistryKey(key);
    } catch (e) {
      flash(String(e));
    }
  }

  async function runPreview(program: Program) {
    scanning = program.name;
    try {
      review = { report: await scanInstalled(program), preview: true };
    } catch (e) {
      flash(String(e));
    } finally {
      scanning = null;
    }
  }

  async function runCleanup(snapshot: UninstallSnapshot) {
    scanning = snapshot.name;
    try {
      review = { report: await scanSnapshot(snapshot), preview: false };
    } catch (e) {
      flash(String(e));
    } finally {
      scanning = null;
    }
  }

  let noticeTimer: ReturnType<typeof setTimeout>;
  function flash(message: string) {
    notice = message;
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => (notice = ""), 2600);
  }

  onMount(() => {
    refresh();
  });
</script>

<svelte:window
  onkeydown={(e) => {
    if (removing || review || scanning) return;
    if (e.key === "Escape") selectedId = null;
  }}
/>

<div class="flex h-screen flex-col">
  <header class="flex items-end justify-between gap-6 px-6 pb-4 pt-5">
    <div>
      <h1 class="text-[19px] font-semibold tracking-tight">Programmes installés</h1>
      <p class="mt-1 text-[13px] text-dim">
        {#if phase === "ready"}
          {#if query.trim() !== ""}
            {visible.length} sur {programs.length} programmes
          {:else}
            {programs.length} programmes · {formatBytes(totalSize)} déclarés
          {/if}
        {:else}
          &nbsp;
        {/if}
      </p>
    </div>
    <div class="flex items-center gap-2.5">
      <input
        type="search"
        placeholder="Rechercher un programme ou un éditeur"
        bind:value={query}
        class="w-72 rounded-md border border-edge bg-surface px-3 py-1.5 text-[13px]
               placeholder:text-faint focus:border-faint focus:outline-none"
      />
      <button
        onclick={refresh}
        disabled={refreshing}
        class="rounded-md border border-edge px-3 py-1.5 text-[13px] text-dim
               hover:bg-raised hover:text-text disabled:opacity-50"
      >
        {refreshing ? "Actualisation…" : "Actualiser"}
      </button>
    </div>
  </header>

  {#each warnings as warning (warning)}
    <p class="border-t border-edge bg-surface px-6 py-2 text-[12px] text-dim">{warning}</p>
  {/each}

  <div class="flex min-h-0 flex-1 border-t border-edge">
    <div class="min-w-0 flex-1 overflow-y-auto">
      {#if phase === "loading"}
        <p class="px-6 py-16 text-center text-[13px] text-dim">Inventaire en cours…</p>
      {:else if phase === "failed"}
        <div class="px-6 py-16 text-center">
          <p class="text-[13px] text-dim">{error}</p>
          <button
            onclick={refresh}
            class="mt-4 rounded-md border border-edge px-3 py-1.5 text-[13px] hover:bg-raised"
          >
            Réessayer
          </button>
        </div>
      {:else if visible.length === 0}
        <p class="px-6 py-16 text-center text-[13px] text-dim">
          Aucun programme ne correspond à « {query.trim()} ».
        </p>
      {:else}
        <table class="w-full table-fixed text-[13px]">
          <colgroup>
            <col class="w-[36%]" />
            <col class="w-[24%]" />
            <col class="w-[84px]" />
            <col class="w-[92px]" />
            <col class="w-[110px]" />
            <col />
          </colgroup>
          <thead>
            <tr class="text-left text-[11px] uppercase tracking-[0.08em] text-faint">
              <th class="sticky top-0 bg-bg px-3 py-2 pl-6 font-medium">
                <button class="hover:text-dim" onclick={() => toggleSort("name")}>
                  Programme
                  {#if sortKey === "name"}<span>{sortAsc ? "↑" : "↓"}</span>{/if}
                </button>
              </th>
              <th class="sticky top-0 bg-bg px-3 py-2 font-medium">
                <button class="hover:text-dim" onclick={() => toggleSort("publisher")}>
                  Éditeur
                  {#if sortKey === "publisher"}<span>{sortAsc ? "↑" : "↓"}</span>{/if}
                </button>
              </th>
              <th class="sticky top-0 bg-bg px-3 py-2 font-medium">Origine</th>
              <th class="sticky top-0 bg-bg px-3 py-2 text-right font-medium">
                <button class="hover:text-dim" onclick={() => toggleSort("sizeBytes")}>
                  Taille
                  {#if sortKey === "sizeBytes"}<span>{sortAsc ? "↑" : "↓"}</span>{/if}
                </button>
              </th>
              <th class="sticky top-0 bg-bg px-3 py-2 font-medium">
                <button class="hover:text-dim" onclick={() => toggleSort("installedOn")}>
                  Installé le
                  {#if sortKey === "installedOn"}<span>{sortAsc ? "↑" : "↓"}</span>{/if}
                </button>
              </th>
              <th class="sticky top-0 bg-bg px-3 py-2 pr-6 font-medium">Version</th>
            </tr>
          </thead>
          <tbody>
            {#each visible as program (program.id)}
              <tr
                class="cursor-default border-t border-edge/50 hover:bg-surface
                       {selectedId === program.id ? 'bg-raised hover:bg-raised' : ''}"
                onclick={() => (selectedId = program.id)}
              >
                <td class="px-3 py-[7px] pl-6">
                  <div class="flex items-center gap-2.5">
                    {#if icons[program.id]}
                      <img src={icons[program.id]} alt="" class="h-5 w-5 shrink-0 rounded-[4px]" />
                    {:else}
                      <span class="h-5 w-5 shrink-0 rounded-[4px] border border-edge bg-raised"></span>
                    {/if}
                    <span class="truncate" title={program.name}>{program.name}</span>
                    {#if program.orphan}
                      <span
                        class="shrink-0 rounded border border-dashed border-faint px-1.5 py-px
                               text-[10px] uppercase tracking-[0.06em] text-dim"
                      >
                        orphelin
                      </span>
                    {/if}
                  </div>
                </td>
                <td class="truncate px-3 py-[7px] text-dim" title={program.publisher ?? ""}>
                  {program.publisher ?? "—"}
                </td>
                <td class="px-3 py-[7px]">
                  <span
                    class="rounded border border-edge px-1.5 py-px text-[10px] uppercase
                           tracking-[0.06em] text-dim"
                  >
                    {originLabels[program.origin]}
                  </span>
                </td>
                <td class="px-3 py-[7px] text-right tabular-nums text-dim">
                  {program.sizeBytes !== null ? formatBytes(program.sizeBytes) : "—"}
                </td>
                <td class="px-3 py-[7px] tabular-nums text-dim">
                  {program.installedOn !== null ? formatDate(program.installedOn) : "—"}
                </td>
                <td class="truncate px-3 py-[7px] pr-6 text-dim" title={program.version ?? ""}>
                  {program.version ?? "—"}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
    </div>

    {#if selected}
      <aside class="w-[360px] shrink-0 overflow-y-auto border-l border-edge px-5 py-5">
        <div class="flex items-start justify-between gap-3">
          <div class="flex items-center gap-3">
            {#if icons[selected.id]}
              <img src={icons[selected.id]} alt="" class="h-8 w-8 rounded-[5px]" />
            {/if}
            <div>
              <h2 class="text-[15px] font-semibold leading-tight">{selected.name}</h2>
              <div class="mt-1.5 flex gap-1.5">
                <span
                  class="rounded border border-edge px-1.5 py-px text-[10px] uppercase
                         tracking-[0.06em] text-dim"
                >
                  {originLabels[selected.origin]}
                </span>
                {#if selected.orphan}
                  <span
                    class="rounded border border-dashed border-faint px-1.5 py-px text-[10px]
                           uppercase tracking-[0.06em] text-dim"
                  >
                    orphelin
                  </span>
                {/if}
              </div>
            </div>
          </div>
          <button
            class="text-[15px] leading-none text-faint hover:text-text"
            onclick={() => (selectedId = null)}
            title="Fermer (Échap)"
          >
            ×
          </button>
        </div>

        <div class="mt-5 space-y-2">
          {#if selected.orphan}
            <button
              disabled
              class="w-full rounded-md border border-edge px-3 py-2 text-[13px] text-faint"
            >
              Désinstalleur introuvable
            </button>
          {:else}
            <button
              class="w-full rounded-md bg-text px-3 py-2 text-[13px] font-medium text-bg hover:bg-text/90"
              onclick={() => (removing = selected)}
            >
              Désinstaller
            </button>
          {/if}
          <button
            class="w-full rounded-md border border-edge px-3 py-2 text-[13px] text-dim
                   hover:bg-raised hover:text-text disabled:opacity-50"
            onclick={() => runPreview(selected!)}
            disabled={scanning !== null}
          >
            {scanning === selected.name ? "Analyse en cours…" : "Analyser les résidus"}
          </button>
          {#if selected.orphan}
            <p class="text-[12px] text-faint">
              Le retrait forcé de ce programme orphelin arrivera dans une prochaine version. En
              attendant, l'analyse repère déjà ses fichiers et clés.
            </p>
          {/if}
        </div>

        <dl class="mt-6 space-y-3.5 text-[13px]">
          {#if selected.publisher !== null}
            <div>
              <dt class="text-[11px] uppercase tracking-[0.08em] text-faint">Éditeur</dt>
              <dd class="mt-0.5 select-text">{selected.publisher}</dd>
            </div>
          {/if}
          {#if selected.version !== null}
            <div>
              <dt class="text-[11px] uppercase tracking-[0.08em] text-faint">Version</dt>
              <dd class="mt-0.5 select-text">{selected.version}</dd>
            </div>
          {/if}
          {#if selected.installedOn !== null}
            <div>
              <dt class="text-[11px] uppercase tracking-[0.08em] text-faint">Installé le</dt>
              <dd class="mt-0.5">{formatDate(selected.installedOn)}</dd>
            </div>
          {/if}
          {#if selected.sizeBytes !== null}
            <div>
              <dt class="text-[11px] uppercase tracking-[0.08em] text-faint">Taille déclarée</dt>
              <dd class="mt-0.5">{formatBytes(selected.sizeBytes)}</dd>
            </div>
          {/if}
          <div>
            <dt class="text-[11px] uppercase tracking-[0.08em] text-faint">Portée</dt>
            <dd class="mt-0.5">{scopeLabels[selected.scope]}</dd>
          </div>
          {#if selected.installDir !== null}
            <div>
              <dt class="text-[11px] uppercase tracking-[0.08em] text-faint">
                Dossier d'installation
                {#if selected.installDirSource !== null && selected.installDirSource !== "installLocation"}
                  <span class="normal-case tracking-normal">— {sourceLabels[selected.installDirSource]}</span>
                {/if}
              </dt>
              <dd class="mt-0.5 select-text break-all font-mono text-[12px]">{selected.installDir}</dd>
              <button
                class="mt-1.5 rounded-md border border-edge px-2.5 py-1 text-[12px] text-dim
                       hover:bg-raised hover:text-text"
                onclick={() => reveal(selected.installDir!)}
              >
                Ouvrir dans l'Explorateur
              </button>
            </div>
          {/if}
          {#if selected.registryKey !== null}
            <div>
              <dt class="text-[11px] uppercase tracking-[0.08em] text-faint">Clé de registre</dt>
              <dd class="mt-0.5 select-text break-all font-mono text-[12px]">{selected.registryKey}</dd>
              <div class="mt-1.5 flex gap-1.5">
                <button
                  class="rounded-md border border-edge px-2.5 py-1 text-[12px] text-dim
                         hover:bg-raised hover:text-text"
                  onclick={() => openKey(selected.registryKey!)}
                >
                  Ouvrir dans regedit
                </button>
                <button
                  class="rounded-md border border-edge px-2.5 py-1 text-[12px] text-dim
                         hover:bg-raised hover:text-text"
                  onclick={() => copy(selected.registryKey!, "Chemin de clé")}
                >
                  Copier
                </button>
              </div>
            </div>
          {/if}
          {#if selected.uninstallString !== null}
            <div>
              <dt class="text-[11px] uppercase tracking-[0.08em] text-faint">Commande de désinstallation</dt>
              <dd class="mt-0.5 select-text break-all font-mono text-[12px]">{selected.uninstallString}</dd>
              <button
                class="mt-1.5 rounded-md border border-edge px-2.5 py-1 text-[12px] text-dim
                       hover:bg-raised hover:text-text"
                onclick={() => copy(selected.uninstallString!, "Commande")}
              >
                Copier
              </button>
            </div>
          {/if}
          {#if selected.quietUninstallString !== null}
            <div>
              <dt class="text-[11px] uppercase tracking-[0.08em] text-faint">Commande silencieuse</dt>
              <dd class="mt-0.5 select-text break-all font-mono text-[12px]">
                {selected.quietUninstallString}
              </dd>
            </div>
          {/if}
          {#if selected.packageFullName !== null}
            <div>
              <dt class="text-[11px] uppercase tracking-[0.08em] text-faint">Paquet</dt>
              <dd class="mt-0.5 select-text break-all font-mono text-[12px]">
                {selected.packageFullName}
              </dd>
            </div>
          {/if}
        </dl>

        {#if notice !== ""}
          <p class="mt-4 text-[12px] text-dim">{notice}</p>
        {/if}
      </aside>
    {/if}
  </div>
</div>

{#if removing}
  <Uninstall
    program={removing}
    onClose={(removed) => {
      removing = null;
      if (removed) refresh();
    }}
    onReview={(snapshot) => {
      removing = null;
      refresh();
      runCleanup(snapshot);
    }}
  />
{/if}

{#if review}
  {#key review}
    <Review report={review.report} preview={review.preview} onClose={() => (review = null)} />
  {/key}
{/if}

{#if scanning}
  <div class="fixed inset-0 z-30 flex items-center justify-center bg-bg/85">
    <div class="flex items-center gap-3 text-[13px] text-dim">
      <span class="h-2 w-2 animate-pulse rounded-full bg-dim"></span>
      Analyse des résidus de « {scanning} »…
    </div>
  </div>
{/if}
