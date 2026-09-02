<script lang="ts">
  import { onMount, type Snippet } from "svelte";
  import { fade, fly } from "svelte/transition";
  import { cubicOut } from "svelte/easing";
  import { revealItemInDir } from "@tauri-apps/plugin-opener";
  import { open as openDialog } from "@tauri-apps/plugin-dialog";
  import {
    acknowledgeTrust,
    listPrograms,
    loadIcons,
    openRegistryKey,
    scanInstalled,
    scanPath,
    scanSnapshot,
    trustPending,
  } from "$lib/api";
  import { fold, formatBytes, formatDate } from "$lib/format";
  import { focusTrap } from "$lib/focusTrap";
  import type { LocationSource, Program, ReviewMode, ScanReport, UninstallSnapshot } from "$lib/types";
  import Review from "$lib/Review.svelte";
  import Uninstall from "$lib/Uninstall.svelte";
  import History from "$lib/History.svelte";
  import Settings from "$lib/Settings.svelte";
  import FirstRun from "$lib/FirstRun.svelte";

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
  // Ligne servant de point de tabulation (roving tabindex) : une seule ligne est
  // dans l'ordre de tabulation, les flèches déplacent le focus de ligne en ligne.
  let activeRowId = $state<string | null>(null);
  let removing = $state<Program | null>(null);
  let review = $state<{ report: ScanReport; mode: ReviewMode } | null>(null);
  let scanning = $state<string | null>(null);
  // L'écran occupant l'aire principale, choisi au rail ; la revue passe devant
  // l'inventaire sans changer de rail (le halo « Inventaire » reste allumé).
  let view = $state<"inventory" | "history" | "settings">("inventory");
  let forcedMenu = $state(false);
  let forcedError = $state("");
  let notice = $state("");
  // Panneau de confiance du tout premier lancement (les garanties + la vérification).
  let firstRun = $state(false);

  const collator = new Intl.Collator("fr", { sensitivity: "base" });

  const railActive = $derived(review ? "inventory" : view);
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

  const tabbableRowId = $derived(
    visible.some((p) => p.id === activeRowId) ? activeRowId : (visible[0]?.id ?? null),
  );

  // Clavier sur la table : Entrée/Espace sélectionne, les flèches déplacent le
  // focus (les lignes sont sœurs dans le tbody), Origine/Fin sautent aux bouts.
  function rowKeydown(e: KeyboardEvent, id: string) {
    const row = e.currentTarget as HTMLElement;
    const move = (to: Element | null | undefined) => {
      if (to instanceof HTMLElement) {
        e.preventDefault();
        to.focus();
      }
    };
    switch (e.key) {
      case "Enter":
      case " ":
        e.preventDefault();
        selectedId = id;
        break;
      case "ArrowDown":
        move(row.nextElementSibling);
        break;
      case "ArrowUp":
        move(row.previousElementSibling);
        break;
      case "Home":
        move(row.parentElement?.firstElementChild);
        break;
      case "End":
        move(row.parentElement?.lastElementChild);
        break;
    }
  }

  const originLabels = { msi: "MSI", exe: "EXE", store: "Store" } as const;
  const scopeLabels = { machine: "Machine (tous les utilisateurs)", user: "Utilisateur courant" };
  const scopeChips = { machine: "Machine", user: "Utilisateur" };
  const sourceLabels: Record<LocationSource, string> = {
    installLocation: "déclaré à l'installation",
    displayIcon: "déduit de l'icône",
    uninstallString: "déduit du désinstalleur",
    msiDatabase: "base Windows Installer",
    appPaths: "App Paths",
    shortcut: "déduit d'un raccourci",
  };

  function go(next: "inventory" | "history" | "settings") {
    review = null;
    view = next;
  }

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
      view = "inventory";
      review = { report: await scanInstalled(program), mode: "preview" };
    } catch (e) {
      flash(String(e));
    } finally {
      scanning = null;
    }
  }

  async function runCleanup(snapshot: UninstallSnapshot) {
    scanning = snapshot.name;
    try {
      view = "inventory";
      review = { report: await scanSnapshot(snapshot), mode: "cleanup" };
    } catch (e) {
      flash(String(e));
    } finally {
      scanning = null;
    }
  }

  // Retrait forcé d'un orphelin déjà répertorié : même scan que l'aperçu, mais
  // la revue autorise le retrait — aucun désinstalleur natif ne viendra avant.
  async function runForced(program: Program) {
    scanning = program.name;
    try {
      view = "inventory";
      review = { report: await scanInstalled(program), mode: "forced" };
    } catch (e) {
      flash(String(e));
    } finally {
      scanning = null;
    }
  }

  // Retrait forcé d'un programme non répertorié (portable) pointé à la main.
  async function runForcedPath(path: string) {
    scanning = path.split(/[\\/]/).pop() || path;
    try {
      view = "inventory";
      review = { report: await scanPath(path), mode: "forced" };
    } catch (e) {
      forcedError = String(e);
    } finally {
      scanning = null;
    }
  }

  async function pickForced(directory: boolean) {
    forcedMenu = false;
    try {
      const path = await openDialog({
        directory,
        multiple: false,
        title: directory ? "Dossier du programme à retirer" : "Exécutable du programme à retirer",
        filters: directory ? undefined : [{ name: "Exécutable", extensions: ["exe"] }],
      });
      if (typeof path === "string") runForcedPath(path);
    } catch (e) {
      forcedError = String(e);
    }
  }

  let noticeTimer: ReturnType<typeof setTimeout>;
  function flash(message: string) {
    notice = message;
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => (notice = ""), 2600);
  }

  // Acquitté une fois, le panneau ne revient plus : on referme aussitôt et on
  // persiste en arrière-plan — au pire il reparaît au prochain lancement.
  function dismissFirstRun() {
    firstRun = false;
    void acknowledgeTrust().catch(() => {});
  }

  onMount(() => {
    refresh();
    trustPending()
      .then((pending) => {
        if (pending) firstRun = true;
      })
      .catch(() => {});
  });
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key !== "Escape") return;
    if (forcedMenu) {
      forcedMenu = false;
    } else if (forcedError) {
      forcedError = "";
    } else if (removing || review || scanning) {
      // Ces vues gèrent leur propre Échap.
    } else if (view !== "inventory") {
      view = "inventory";
    } else {
      selectedId = null;
    }
  }}
/>

<div class="flex h-screen">
  <nav class="flex w-[78px] shrink-0 flex-col items-center gap-1 border-r border-edge bg-surface py-3">
    {@render railButton("inventory", "Inventaire", iconInventory)}
    {@render railButton("history", "Historique", iconClock)}
    <div class="flex-1"></div>
    {@render railButton("settings", "Réglages", iconGear)}
  </nav>

  <div class="relative min-w-0 flex-1 overflow-hidden">
    {#if review}
      {#key review}
        <div class="absolute inset-0" in:fly={{ y: 6, duration: 200, easing: cubicOut }}>
          <Review report={review.report} mode={review.mode} onClose={() => (review = null)} onBack={() => (review = null)} />
        </div>
      {/key}
    {:else if view === "history"}
      <div class="absolute inset-0" in:fly={{ y: 6, duration: 200, easing: cubicOut }}>
        <History />
      </div>
    {:else if view === "settings"}
      <div class="absolute inset-0" in:fly={{ y: 6, duration: 200, easing: cubicOut }}>
        <Settings />
      </div>
    {:else}
      <div class="absolute inset-0 flex flex-col" in:fly={{ y: 6, duration: 200, easing: cubicOut }}>
        <div class="flex items-end justify-between gap-6 px-[26px] pb-4 pt-[22px]">
          <div>
            <h1 class="font-display text-title font-semibold tracking-[-0.02em]">Programmes installés</h1>
            <p class="mt-1.5 text-dim">
              {#if phase === "ready"}
                {#if query.trim() !== ""}
                  {visible.length} sur {programs.length} programmes
                {:else}
                  <span class="text-text">{programs.length}</span> programmes
                  <span class="mx-1 text-faint">·</span>
                  {formatBytes(totalSize)} déclarés
                {/if}
              {:else}
                &nbsp;
              {/if}
            </p>
          </div>
          <div class="flex items-center gap-2">
            <div class="relative flex items-center">
              <span class="pointer-events-none absolute left-2.5 text-faint">
                {@render iconSearch()}
              </span>
              <input
                type="search"
                placeholder="Rechercher un programme ou un éditeur"
                bind:value={query}
                class="w-[250px] rounded-lg border border-edge bg-surface py-2 pl-8 pr-3
                       placeholder:text-faint focus:border-dim focus:outline-none"
              />
            </div>
            <div class="relative">
              <button
                onclick={() => (forcedMenu = !forcedMenu)}
                class="btn btn-ghost px-3 py-2"
              >
                {@render iconTarget()}
                Retrait forcé
              </button>
              {#if forcedMenu}
                <button
                  class="fixed inset-0 z-10 cursor-default"
                  aria-label="Fermer le menu"
                  tabindex="-1"
                  onclick={() => (forcedMenu = false)}
                ></button>
                <div
                  class="absolute right-0 top-full z-20 mt-1.5 w-72 rounded-lg border border-edge bg-surface p-1 shadow-2xl"
                  role="menu"
                  tabindex="-1"
                  use:focusTrap
                >
                  <button
                    onclick={() => pickForced(true)}
                    class="block w-full rounded-md px-3 py-2 text-left text-dim hover:bg-raised hover:text-text"
                    data-autofocus
                  >
                    Choisir le dossier du programme…
                  </button>
                  <button
                    onclick={() => pickForced(false)}
                    class="block w-full rounded-md px-3 py-2 text-left text-dim hover:bg-raised hover:text-text"
                  >
                    Choisir un exécutable (.exe)…
                  </button>
                  <p class="px-3 pb-1.5 pt-1.5 leading-snug text-faint">
                    Pour un programme orphelin ou portable, sans désinstalleur. Rien n'est retiré sans revue.
                  </p>
                </div>
              {/if}
            </div>
            <button onclick={refresh} disabled={refreshing} class="btn btn-ghost px-3 py-2">
              {refreshing ? "Actualisation…" : "Actualiser"}
            </button>
          </div>
        </div>

        {#each warnings as warning (warning)}
          <p class="border-t border-edge-soft bg-surface px-[26px] py-2 text-faint">{warning}</p>
        {/each}

        <div class="flex min-h-0 flex-1 border-t border-edge-soft">
          <div class="min-w-0 flex-1 overflow-y-auto overscroll-none">
            {#if phase === "loading"}
              <div class="flex items-center justify-center gap-3 px-7 py-20 text-dim">
                <span class="h-2 w-2 rounded-full bg-accent animate-breathe"></span>
                Inventaire en cours…
              </div>
            {:else if phase === "failed"}
              <div class="flex flex-col items-center px-7 py-20 text-center">
                <span class="mb-3 flex h-10 w-10 items-center justify-center rounded-full border border-edge text-danger">
                  {@render iconWarn()}
                </span>
                <p class="max-w-md text-dim">{error}</p>
                <button onclick={refresh} class="btn btn-ghost mt-4 px-3 py-1.5">Réessayer</button>
              </div>
            {:else if visible.length === 0}
              <p class="px-7 py-20 text-center text-dim">
                Aucun programme ne correspond à « {query.trim()} ».
              </p>
            {:else}
              <table class="w-full table-fixed">
                <colgroup>
                  <col />
                  <col class="w-[200px]" />
                  <col class="w-[72px]" />
                  <col class="w-[96px]" />
                  <col class="w-[120px]" />
                </colgroup>
                <thead>
                  <tr class="text-left text-meta uppercase tracking-[0.08em] text-faint">
                    <th class="sticky top-0 z-10 bg-bg px-3 py-[9px] pl-[26px] font-normal">
                      {@render sortable("name", "Programme")}
                    </th>
                    <th class="sticky top-0 z-10 bg-bg px-3 py-[9px] font-normal">
                      {@render sortable("publisher", "Éditeur")}
                    </th>
                    <th class="sticky top-0 z-10 bg-bg px-3 py-[9px] font-normal">Origine</th>
                    <th class="sticky top-0 z-10 bg-bg px-3 py-[9px] text-right font-normal">
                      {@render sortable("sizeBytes", "Taille")}
                    </th>
                    <th class="sticky top-0 z-10 bg-bg px-3 py-[9px] pr-[26px] font-normal">
                      {@render sortable("installedOn", "Installé le")}
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {#each visible as program (program.id)}
                    <tr
                      tabindex={program.id === tabbableRowId ? 0 : -1}
                      aria-selected={selectedId === program.id}
                      class="group cursor-default border-t border-edge-soft transition-colors hover:bg-raised
                             focus-visible:bg-raised focus-visible:outline-none focus-visible:shadow-[inset_2px_0_0_var(--color-accent)]
                             {selectedId === program.id ? 'bg-selected hover:bg-selected' : ''}"
                      onclick={() => (selectedId = program.id)}
                      onfocus={() => (activeRowId = program.id)}
                      onkeydown={(e) => rowKeydown(e, program.id)}
                    >
                      <td class="relative py-2.5 pl-[26px] pr-3">
                        {#if selectedId === program.id}
                          <span
                            class="pointer-events-none absolute inset-y-0 left-0 w-[3px] bg-accent shadow-[0_0_14px_1px_var(--color-glow)]"
                          ></span>
                          <span
                            class="pointer-events-none absolute inset-y-0 left-0 w-[220px]
                                   bg-[radial-gradient(80%_120%_at_0%_50%,var(--color-glow-soft),transparent_70%)]"
                          ></span>
                        {/if}
                        <div class="relative flex min-w-0 items-center gap-3">
                          {#if icons[program.id]}
                            <img src={icons[program.id]} alt="" class="h-[30px] w-[30px] shrink-0 rounded-[7px]" />
                          {:else}
                            <span
                              class="flex h-[30px] w-[30px] shrink-0 items-center justify-center rounded-[7px]
                                     border border-edge bg-raised text-faint"
                            >
                              {@render appmark("h-4 w-4")}
                            </span>
                          {/if}
                          <span class="truncate" title={program.name}>{program.name}</span>
                          {#if program.orphan}
                            {@render badge("orphelin", true)}
                          {/if}
                        </div>
                      </td>
                      <td class="truncate px-3 py-2.5 text-dim" title={program.publisher ?? ""}>
                        {program.publisher ?? "—"}
                      </td>
                      <td class="px-3 py-2.5">
                        {@render badge(originLabels[program.origin], false)}
                      </td>
                      <td class="px-3 py-2.5 text-right tabular-nums text-dim">
                        {program.sizeBytes !== null ? formatBytes(program.sizeBytes) : "—"}
                      </td>
                      <td class="px-3 py-2.5 pr-[26px] tabular-nums text-dim">
                        {program.installedOn !== null ? formatDate(program.installedOn) : "—"}
                      </td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {/if}
          </div>

          {#if selected}
            <aside class="relative w-[392px] shrink-0 overflow-y-auto overscroll-none border-l border-edge bg-surface">
              <div
                class="pointer-events-none absolute inset-x-0 top-0 h-40
                       bg-[radial-gradient(90%_100%_at_80%_0%,var(--color-glow-soft),transparent_65%)]"
              ></div>
              <div class="relative px-[22px] pb-[26px] pt-[22px]">
                <div class="flex items-start gap-3.5">
                  {#if icons[selected.id]}
                    <img src={icons[selected.id]} alt="" class="h-[46px] w-[46px] shrink-0 rounded-[10px]" />
                  {:else}
                    <span
                      class="flex h-[46px] w-[46px] shrink-0 items-center justify-center rounded-[10px]
                             border border-edge bg-raised text-faint"
                    >
                      {@render appmark("h-5 w-5")}
                    </span>
                  {/if}
                  <div class="min-w-0">
                    <h2 class="text-head font-semibold leading-snug">{selected.name}</h2>
                    <div class="mt-2 flex gap-1.5">
                      {@render badge(originLabels[selected.origin], false)}
                      {@render badge(scopeChips[selected.scope], false)}
                      {#if selected.orphan}
                        {@render badge("orphelin", true)}
                      {/if}
                    </div>
                  </div>
                  <button
                    class="btn btn-quiet -mr-1 ml-auto shrink-0 p-1.5"
                    onclick={() => (selectedId = null)}
                    title="Fermer (Échap)"
                    aria-label="Fermer"
                  >
                    {@render iconClose()}
                  </button>
                </div>

                <div class="mt-5 flex flex-col gap-2">
                  {#if selected.orphan}
                    <button
                      class="btn btn-gold w-full px-3 py-2"
                      onclick={() => runForced(selected!)}
                      disabled={scanning !== null}
                    >
                      Retrait forcé
                    </button>
                  {:else}
                    <button class="btn btn-gold w-full px-3 py-2" onclick={() => (removing = selected)}>
                      Désinstaller
                    </button>
                  {/if}
                  <button
                    class="btn btn-ghost w-full px-3 py-2"
                    onclick={() => runPreview(selected!)}
                    disabled={scanning !== null}
                  >
                    {scanning === selected.name ? "Analyse en cours…" : "Analyser les résidus"}
                  </button>
                  {#if selected.orphan}
                    <p class="text-faint">
                      Son désinstalleur d'origine est introuvable. Le retrait forcé repère et retire ses
                      fichiers et clés directement — réversible, mais sans défaire d'éventuels services ou
                      licences.
                    </p>
                  {/if}
                </div>

                <dl class="mt-6 flex flex-col gap-4">
                  {#if selected.publisher !== null}
                    {@render field("Éditeur", selected.publisher)}
                  {/if}
                  {#if selected.version !== null}
                    {@render field("Version", selected.version)}
                  {/if}
                  {#if selected.installedOn !== null}
                    {@render field("Installé le", formatDate(selected.installedOn))}
                  {/if}
                  {#if selected.sizeBytes !== null}
                    {@render field("Taille déclarée", formatBytes(selected.sizeBytes))}
                  {/if}
                  {@render field("Portée", scopeLabels[selected.scope])}
                  {#if selected.installDir !== null}
                    <div>
                      <dt class="text-meta uppercase tracking-[0.08em] text-faint">
                        Dossier d'installation
                        {#if selected.installDirSource !== null && selected.installDirSource !== "installLocation"}
                          <span class="normal-case tracking-normal">— {sourceLabels[selected.installDirSource]}</span>
                        {/if}
                      </dt>
                      <dd class="mt-1 select-text break-all font-mono text-mono text-dim">{selected.installDir}</dd>
                      <div class="mt-2 flex gap-1.5">
                        <button class="btn btn-ghost px-2.5 py-1 text-meta" onclick={() => reveal(selected.installDir!)}>
                          Ouvrir dans l'Explorateur
                        </button>
                      </div>
                    </div>
                  {/if}
                  {#if selected.registryKey !== null}
                    <div>
                      <dt class="text-meta uppercase tracking-[0.08em] text-faint">Clé de registre</dt>
                      <dd class="mt-1 select-text break-all font-mono text-mono text-dim">{selected.registryKey}</dd>
                      <div class="mt-2 flex gap-1.5">
                        <button class="btn btn-ghost px-2.5 py-1 text-meta" onclick={() => openKey(selected.registryKey!)}>
                          Ouvrir dans regedit
                        </button>
                        <button
                          class="btn btn-ghost px-2.5 py-1 text-meta"
                          onclick={() => copy(selected.registryKey!, "Chemin de clé")}
                        >
                          Copier
                        </button>
                      </div>
                    </div>
                  {/if}
                  {#if selected.uninstallString !== null}
                    <div>
                      <dt class="text-meta uppercase tracking-[0.08em] text-faint">Commande de désinstallation</dt>
                      <dd class="mt-1 select-text break-all font-mono text-mono text-dim">{selected.uninstallString}</dd>
                      <div class="mt-2 flex gap-1.5">
                        <button class="btn btn-ghost px-2.5 py-1 text-meta" onclick={() => copy(selected.uninstallString!, "Commande")}>
                          Copier
                        </button>
                      </div>
                    </div>
                  {/if}
                  {#if selected.quietUninstallString !== null}
                    <div>
                      <dt class="text-meta uppercase tracking-[0.08em] text-faint">Commande silencieuse</dt>
                      <dd class="mt-1 select-text break-all font-mono text-mono text-dim">
                        {selected.quietUninstallString}
                      </dd>
                    </div>
                  {/if}
                  {#if selected.packageFullName !== null}
                    <div>
                      <dt class="text-meta uppercase tracking-[0.08em] text-faint">Paquet</dt>
                      <dd class="mt-1 select-text break-all font-mono text-mono text-dim">
                        {selected.packageFullName}
                      </dd>
                    </div>
                  {/if}
                </dl>

                {#if notice !== ""}
                  <p class="mt-4 text-faint">{notice}</p>
                {/if}
              </div>
            </aside>
          {/if}
        </div>
      </div>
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

{#if forcedError}
  <div
    class="fixed inset-0 z-50 flex items-center justify-center bg-black/60 px-6"
    role="dialog"
    aria-modal="true"
    aria-label="Retrait forcé impossible"
    tabindex="-1"
    transition:fade={{ duration: 120 }}
    use:focusTrap
  >
    <div class="w-[440px] max-w-full rounded-xl border border-edge bg-surface shadow-2xl">
      <div class="px-6 pt-5">
        <h2 class="text-head font-semibold leading-tight">Retrait forcé impossible</h2>
      </div>
      <div class="px-6 py-4 text-dim">
        <p class="leading-relaxed">{forcedError}</p>
      </div>
      <div class="flex justify-end border-t border-edge px-6 py-4">
        <button class="btn btn-gold px-3.5 py-1.5" onclick={() => (forcedError = "")} data-autofocus>
          Compris
        </button>
      </div>
    </div>
  </div>
{/if}

{#if scanning}
  <div class="fixed inset-0 z-30 flex items-center justify-center bg-bg/85">
    <div class="flex items-center gap-3 text-dim">
      <span class="h-2 w-2 rounded-full bg-accent animate-breathe"></span>
      Analyse des résidus de « {scanning} »…
    </div>
  </div>
{/if}

{#if firstRun}
  <FirstRun onClose={dismissFirstRun} />
{/if}

{#snippet railButton(id: "inventory" | "history" | "settings", label: string, icon: Snippet)}
  <button
    class="relative flex w-[60px] flex-col items-center gap-1.5 rounded-[10px] py-2 text-[0.625rem] tracking-[0.02em] transition-colors
           {railActive === id ? 'text-accent-bright' : 'text-faint hover:bg-raised hover:text-dim'}"
    onclick={() => go(id)}
    aria-current={railActive === id ? "page" : undefined}
  >
    {#if railActive === id}
      <span
        class="absolute left-[-9px] top-1/2 h-[22px] w-[3px] -translate-y-1/2 rounded-r-[3px] bg-accent shadow-[0_0_12px_1px_var(--color-glow)]"
      ></span>
    {/if}
    <span class={railActive === id ? "[filter:drop-shadow(0_0_7px_var(--color-glow))]" : ""}>
      {@render icon()}
    </span>
    {label}
  </button>
{/snippet}

{#snippet sortable(key: SortKey, label: string)}
  <button class="flex items-center gap-1 uppercase tracking-[0.08em] hover:text-dim" onclick={() => toggleSort(key)}>
    {label}
    {#if sortKey === key}<span class="text-accent">{sortAsc ? "↑" : "↓"}</span>{/if}
  </button>
{/snippet}

{#snippet badge(text: string, dashed: boolean)}
  <span
    class="shrink-0 rounded-[5px] px-1.5 py-px text-meta uppercase tracking-[0.05em] text-dim
           {dashed ? 'border border-dashed border-faint text-faint' : 'border border-edge'}"
  >
    {text}
  </span>
{/snippet}

{#snippet field(label: string, value: string)}
  <div>
    <dt class="text-meta uppercase tracking-[0.08em] text-faint">{label}</dt>
    <dd class="mt-1 select-text">{value}</dd>
  </div>
{/snippet}

{#snippet iconInventory()}
  <svg viewBox="0 0 24 24" class="h-[21px] w-[21px]" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round">
    <path d="M4 6h16M4 12h16M4 18h10" />
  </svg>
{/snippet}

{#snippet iconClock()}
  <svg viewBox="0 0 24 24" class="h-[21px] w-[21px]" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
    <circle cx="12" cy="12" r="8.5" />
    <path d="M12 7v5l3.5 2" />
  </svg>
{/snippet}

{#snippet iconGear()}
  <svg viewBox="0 0 24 24" class="h-[21px] w-[21px]" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round">
    <circle cx="12" cy="12" r="3" />
    <path d="M12 2.5v2.6M12 18.9v2.6M21.5 12h-2.6M5.1 12H2.5M18.7 5.3l-1.8 1.8M7.1 16.9l-1.8 1.8M18.7 18.7l-1.8-1.8M7.1 7.1 5.3 5.3" />
  </svg>
{/snippet}

{#snippet iconSearch()}
  <svg viewBox="0 0 16 16" class="h-[15px] w-[15px]" fill="none" stroke="currentColor" stroke-width="1.4">
    <circle cx="7" cy="7" r="4.5" />
    <path d="M10.5 10.5 14 14" stroke-linecap="round" />
  </svg>
{/snippet}

{#snippet iconTarget()}
  <svg viewBox="0 0 16 16" class="h-[15px] w-[15px]" fill="none" stroke="currentColor" stroke-width="1.4">
    <circle cx="8" cy="8" r="5.5" />
    <path d="M8 1.5v2.2M8 12.3v2.2M1.5 8h2.2M12.3 8h2.2" stroke-linecap="round" />
  </svg>
{/snippet}

{#snippet iconWarn()}
  <svg viewBox="0 0 16 16" class="h-[18px] w-[18px]" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">
    <path d="M8 2.5 14.5 13.5H1.5L8 2.5Z" />
    <path d="M8 6.5v3.2M8 11.6v.01" />
  </svg>
{/snippet}

{#snippet iconClose()}
  <svg viewBox="0 0 16 16" class="h-[15px] w-[15px]" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round">
    <path d="M4 4l8 8M12 4l-8 8" />
  </svg>
{/snippet}

{#snippet appmark(cls: string)}
  <svg viewBox="0 0 16 16" class={cls} fill="none" stroke="currentColor" stroke-width="1.3">
    <rect x="2.5" y="2.5" width="11" height="11" rx="2.5" />
    <path d="M2.5 6.5h11" />
  </svg>
{/snippet}
