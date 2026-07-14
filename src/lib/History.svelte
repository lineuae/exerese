<script lang="ts">
  import { onMount } from "svelte";
  import { fade } from "svelte/transition";
  import { elevateOperation, listOperations, openRecycleBin, undoOperation } from "$lib/api";
  import { focusTrap } from "$lib/focusTrap";
  import { formatDateTime } from "$lib/format";
  import type { ItemState, OperationRecord } from "$lib/types";

  let { onClose }: { onClose: () => void } = $props();

  let ops = $state<OperationRecord[]>([]);
  let phase = $state<"loading" | "ready" | "failed">("loading");
  let error = $state("");
  let expanded = $state<Record<string, boolean>>({});
  let undoingId = $state<string | null>(null);
  let elevatingId = $state<string | null>(null);
  let notice = $state("");

  const stateOrder: ItemState[] = ["recycled", "removed", "needsElevation", "failed", "refused", "skipped"];
  const stateLabels: Record<ItemState, string> = {
    recycled: "à la corbeille",
    removed: "retiré du registre",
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

  const summaryOf = (op: OperationRecord) => {
    const counts = new Map<ItemState, number>();
    for (const it of op.items) counts.set(it.status.state, (counts.get(it.status.state) ?? 0) + 1);
    return stateOrder.filter((s) => counts.has(s)).map((s) => ({ state: s, n: counts.get(s)! }));
  };
  const removedAny = (op: OperationRecord) =>
    op.items.some((it) => it.status.state === "recycled" || it.status.state === "removed");
  const recycledAny = (op: OperationRecord) =>
    op.items.some((it) => it.status.state === "recycled");
  // Un nettoyage non élevé peut avoir laissé des items en zone machine : tant
  // qu'il n'est pas annulé, on peut les reprendre en administrateur.
  const pendingElevation = (op: OperationRecord) =>
    !op.undoneAt && op.items.some((it) => it.status.state === "needsElevation");

  async function load() {
    phase = "loading";
    try {
      ops = await listOperations();
      phase = "ready";
      error = "";
    } catch (e) {
      error = String(e);
      phase = "failed";
    }
  }

  function toggle(id: string) {
    expanded = { ...expanded, [id]: !expanded[id] };
  }

  async function undo(op: OperationRecord) {
    if (undoingId) return;
    undoingId = op.id;
    try {
      const outcome = await undoOperation(op.id);
      flash(outcome.note);
      await load();
    } catch (e) {
      flash(String(e));
    } finally {
      undoingId = null;
    }
  }

  async function elevate(op: OperationRecord) {
    if (elevatingId) return;
    elevatingId = op.id;
    try {
      await elevateOperation(op.id);
      await load();
    } catch (e) {
      flash(String(e));
    } finally {
      elevatingId = null;
    }
  }

  let noticeTimer: ReturnType<typeof setTimeout>;
  function flash(message: string) {
    notice = message;
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => (notice = ""), 3200);
  }

  onMount(load);
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      onClose();
    }
  }}
/>

<div
  class="fixed inset-0 z-40 flex flex-col bg-bg"
  role="dialog"
  aria-modal="true"
  aria-label="Historique des nettoyages"
  tabindex="-1"
  in:fade={{ duration: 130 }}
  use:focusTrap
>
  <header class="flex items-start justify-between gap-6 px-7 pb-4 pt-5">
    <div>
      <h1 class="text-title font-semibold tracking-tight">Historique des nettoyages</h1>
      <p class="mt-1 text-dim">
        {#if phase === "ready" && ops.length}
          {ops.length} opération{ops.length > 1 ? "s" : ""}
          {#if notice}<span class="text-faint"> · {notice}</span>{/if}
        {:else}
          &nbsp;
        {/if}
      </p>
    </div>
    <button
      class="-mr-1 shrink-0 rounded-md p-1.5 text-faint hover:bg-raised hover:text-text"
      onclick={onClose}
      title="Fermer (Échap)"
      aria-label="Fermer"
    >
      <svg viewBox="0 0 16 16" class="h-[15px] w-[15px]" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round">
        <path d="M4 4l8 8M12 4l-8 8" />
      </svg>
    </button>
  </header>

  <div class="min-h-0 flex-1 overflow-y-auto border-t border-edge">
    {#if phase === "loading"}
      <div class="flex items-center justify-center gap-3 px-7 py-20 text-dim">
        <span class="h-2 w-2 rounded-full bg-accent animate-breathe"></span>
        Lecture du journal…
      </div>
    {:else if phase === "failed"}
      <div class="flex flex-col items-center px-7 py-20 text-center">
        <p class="max-w-md text-dim">{error}</p>
        <button onclick={load} class="mt-4 rounded-md border border-edge px-3 py-1.5 hover:bg-raised">
          Réessayer
        </button>
      </div>
    {:else if ops.length === 0}
      <div class="flex flex-col items-center justify-center px-7 py-24 text-center">
        <span class="mb-4 flex h-11 w-11 items-center justify-center rounded-full border border-edge text-faint">
          <svg viewBox="0 0 16 16" class="h-5 w-5" fill="none" stroke="currentColor" stroke-width="1.3">
            <circle cx="8" cy="8" r="6" />
            <path d="M8 4.5V8l2.5 1.5" stroke-linecap="round" stroke-linejoin="round" />
          </svg>
        </span>
        <p class="text-head text-text">Aucun nettoyage enregistré</p>
        <p class="mt-1.5 max-w-md text-dim">
          Les nettoyages que vous confirmez apparaîtront ici — avec leurs sauvegardes .reg et la
          possibilité de les annuler.
        </p>
      </div>
    {:else}
      <div class="mx-auto max-w-3xl space-y-3 px-7 py-6">
        {#each ops as op (op.id)}
          <section class="overflow-hidden rounded-lg border border-edge bg-surface">
            <button
              class="flex w-full items-center gap-3 px-4 py-3 text-left hover:bg-raised"
              onclick={() => toggle(op.id)}
            >
              <span class="inline-block leading-none text-faint transition-transform duration-150 {expanded[op.id] ? 'rotate-90' : ''}">›</span>
              <div class="min-w-0 flex-1">
                <div class="flex items-center gap-2">
                  <span class="truncate text-text" title={op.target.name}>{op.target.name}</span>
                  {#if op.undoneAt}
                    <span class="shrink-0 rounded border border-edge px-1.5 py-px text-meta uppercase tracking-[0.06em] text-faint">
                      annulé
                    </span>
                  {/if}
                </div>
                <p class="mt-0.5 text-faint">{formatDateTime(op.startedAt)}</p>
              </div>
              <div class="flex shrink-0 flex-wrap items-center justify-end gap-2.5">
                {#each summaryOf(op) as s (s.state)}
                  <span class="flex items-center gap-1.5 tabular-nums text-dim" title={stateLabels[s.state]}>
                    <span class="h-1.5 w-1.5 rounded-full {stateTone[s.state]}"></span>
                    {s.n}
                  </span>
                {/each}
              </div>
            </button>

            {#if expanded[op.id]}
              <div class="border-t border-edge">
                <ul class="divide-y divide-edge/40">
                  {#each op.items as it (it.path + (it.valueName ?? ""))}
                    <li class="flex gap-3 px-4 py-2">
                      <span
                        class="mt-[7px] h-1.5 w-1.5 shrink-0 rounded-full {stateTone[it.status.state]}"
                        title={stateLabels[it.status.state]}
                      ></span>
                      <div class="min-w-0 flex-1">
                        <div class="flex items-baseline justify-between gap-4">
                          <span class="truncate text-dim" title={it.label}>{it.label}</span>
                          <span class="shrink-0 text-faint">{stateLabels[it.status.state]}</span>
                        </div>
                        <p class="truncate font-mono text-mono text-faint" title={it.path}>{it.path}</p>
                        {#if it.status.reason}
                          <p class="text-faint">{it.status.reason}</p>
                        {/if}
                      </div>
                    </li>
                  {/each}
                </ul>

                <div class="flex items-center justify-between gap-4 border-t border-edge px-4 py-3">
                  <p class="min-w-0 text-faint">
                    {#if op.undoneAt}
                      Annulé le {formatDateTime(op.undoneAt)}.
                    {:else if op.restorePoint !== "non demandé"}
                      Point de restauration : {op.restorePoint}.
                    {:else}
                      Sauvegardes .reg conservées avec l'opération.
                    {/if}
                  </p>
                  <div class="flex shrink-0 items-center gap-2">
                    {#if recycledAny(op)}
                      <button
                        class="rounded-md border border-edge px-3 py-1.5 text-dim hover:bg-raised hover:text-text"
                        onclick={() => openRecycleBin().catch(() => flash("La corbeille n'a pas pu être ouverte."))}
                      >
                        Ouvrir la corbeille
                      </button>
                    {/if}
                    {#if !op.undoneAt && removedAny(op)}
                      <button
                        class="rounded-md border border-edge px-3 py-1.5 text-dim hover:bg-raised hover:text-text disabled:opacity-40"
                        disabled={undoingId === op.id}
                        onclick={() => undo(op)}
                      >
                        {undoingId === op.id ? "Annulation…" : "Annuler ce nettoyage"}
                      </button>
                    {/if}
                    {#if pendingElevation(op)}
                      <button
                        class="rounded-md bg-accent px-3 py-1.5 font-medium text-accent-ink hover:bg-accent-bright disabled:cursor-not-allowed disabled:opacity-60"
                        disabled={elevatingId === op.id}
                        onclick={() => elevate(op)}
                      >
                        {elevatingId === op.id ? "Élévation…" : "Retirer en administrateur"}
                      </button>
                    {/if}
                  </div>
                </div>
              </div>
            {/if}
          </section>
        {/each}
      </div>
    {/if}
  </div>
</div>
