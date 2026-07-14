<script lang="ts">
  import { onDestroy } from "svelte";
  import { fade, scale } from "svelte/transition";
  import { cubicOut } from "svelte/easing";
  import { isRemoved, startUninstall } from "$lib/api";
  import { focusTrap } from "$lib/focusTrap";
  import type { Program, UninstallSnapshot, UninstallStart } from "$lib/types";

  let {
    program,
    onClose,
    onReview,
  }: {
    program: Program;
    onClose: (removed: boolean) => void;
    onReview: (snapshot: UninstallSnapshot) => void;
  } = $props();

  type Step = "confirm" | "launching" | "watching" | "done" | "error";
  let step = $state<Step>("confirm");
  let result = $state<UninstallStart | null>(null);
  let message = $state("");
  let elapsed = $state(0);

  let poll: ReturnType<typeof setInterval> | undefined;
  let clock: ReturnType<typeof setInterval> | undefined;

  const isStore = $derived(program.origin === "store");
  const snapshot = $derived(result?.snapshot ?? null);
  const command = $derived(result?.launchedCommand ?? program.uninstallString ?? "");

  async function launch() {
    step = "launching";
    try {
      const start = await startUninstall(program);
      result = start;
      if (start.kind === "completed") {
        step = "done";
      } else {
        step = "watching";
        beginWatch();
      }
    } catch (e) {
      message = String(e);
      step = "error";
    }
  }

  function beginWatch() {
    const probe = { registryKey: program.registryKey, packageFullName: program.packageFullName };
    poll = setInterval(async () => {
      try {
        if (await isRemoved(probe)) done();
      } catch {
        // Sonde transitoire : on continue de guetter la clé.
      }
    }, 1500);
    clock = setInterval(() => (elapsed += 1), 1000);
  }

  function stopWatch() {
    clearInterval(poll);
    clearInterval(clock);
    poll = clock = undefined;
  }

  function done() {
    stopWatch();
    step = "done";
  }

  onDestroy(stopWatch);

  function primary() {
    if (step === "confirm") launch();
    else onClose(false);
  }

  function startReview() {
    if (result) onReview(result.snapshot);
  }

  function dismiss() {
    stopWatch();
    onClose(step === "done");
  }
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === "Escape" && step !== "launching") {
      e.stopPropagation();
      dismiss();
    }
  }}
/>

<div
  class="fixed inset-0 z-50 flex items-center justify-center bg-black/60 px-6"
  role="dialog"
  aria-modal="true"
  tabindex="-1"
  transition:fade={{ duration: 120 }}
  use:focusTrap
>
  <div
    class="w-[480px] max-w-full rounded-xl border border-edge bg-surface shadow-2xl"
    in:scale={{ start: 0.96, duration: 150, easing: cubicOut }}
  >
    <div class="flex items-start justify-between gap-4 px-6 pt-5">
      <div class="min-w-0">
        <h2 class="text-head font-semibold leading-tight">
          {#if step === "done"}Désinstallation terminée{:else}Désinstaller {program.name}{/if}
        </h2>
        {#if step !== "done"}
          <p class="mt-0.5 text-faint">{program.publisher ?? program.name}</p>
        {/if}
      </div>
      {#if step !== "launching"}
        <button
          class="-mr-1 shrink-0 rounded-md p-1 text-faint hover:bg-raised hover:text-text"
          onclick={dismiss}
          title="Fermer (Échap)"
          aria-label="Fermer"
        >
          <svg viewBox="0 0 16 16" class="h-[15px] w-[15px]" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round">
            <path d="M4 4l8 8M12 4l-8 8" />
          </svg>
        </button>
      {/if}
    </div>

    <div class="px-6 py-4 text-dim">
      {#if step === "confirm"}
        {#if isStore}
          <p class="leading-relaxed">Windows va retirer ce paquet pour votre session. exérèse relèvera au passage ce qu'il laisse, en vue de l'analyse des résidus.</p>
        {:else}
          <p class="leading-relaxed">
            exérèse va lancer le désinstalleur d'origine, puis détecter automatiquement la fin de
            l'opération. Suivez ses fenêtres jusqu'au bout — il peut demander une élévation (UAC).
          </p>
          {#if command}
            <p class="mt-3 break-all rounded-md border border-edge bg-raised px-3 py-2 font-mono text-mono text-text">
              {command}
            </p>
          {/if}
        {/if}
        <p class="mt-3 text-faint">
          Rien n'est supprimé pour l'instant : à la fin, exérèse cherchera les résidus laissés et
          vous les présentera pour revue.
        </p>
      {:else if step === "launching"}
        <div class="flex items-center gap-3">
          <span class="h-2 w-2 rounded-full bg-accent animate-breathe"></span>
          <p>Lancement…</p>
        </div>
      {:else if step === "watching"}
        <div class="flex items-center gap-2.5">
          <span class="h-2 w-2 rounded-full bg-accent animate-breathe"></span>
          <p>Désinstallation en cours — terminez l'assistant, exérèse guette la fin.</p>
        </div>
        {#if command}
          <p class="mt-3 break-all rounded-md border border-edge bg-raised px-3 py-2 font-mono text-mono text-text">
            {command}
          </p>
        {/if}
        {#if elapsed >= 120}
          <p class="mt-3 text-faint">
            Toujours répertorié après {Math.floor(elapsed / 60)} min. Si vous avez annulé le
            désinstalleur, fermez cette fenêtre.
          </p>
        {/if}
      {:else if step === "done"}
        <p class="text-text">« {program.name} » n'est plus répertorié.</p>
        {#if snapshot}
          <p class="mt-2 leading-relaxed">
            Relevé avant l'opération : {snapshot.executables.length} exécutable{snapshot.executables.length > 1 ? "s" : ""},
            {snapshot.shortcuts.length} raccourci{snapshot.shortcuts.length > 1 ? "s" : ""}{#if snapshot.installDir}, dans
              <span class="font-mono text-mono text-dim">{snapshot.installDir}</span>{/if}.
          </p>
        {/if}
        <p class="mt-2 text-faint">
          exérèse peut maintenant chercher les fichiers, clés et raccourcis qu'il a laissés.
        </p>
      {:else if step === "error"}
        <p class="text-text">{message}</p>
      {/if}
    </div>

    <div class="flex justify-end gap-2 border-t border-edge px-6 py-4">
      {#if step === "confirm"}
        <button
          class="rounded-md border border-edge px-3.5 py-1.5 text-dim hover:bg-raised hover:text-text"
          onclick={dismiss}
        >
          Annuler
        </button>
        <button
          class="rounded-md bg-accent px-3.5 py-1.5 font-medium text-accent-ink hover:bg-accent-bright"
          onclick={primary}
        >
          Lancer la désinstallation
        </button>
      {:else if step === "launching"}
        <button disabled class="rounded-md border border-edge px-3.5 py-1.5 text-faint">
          Lancement…
        </button>
      {:else if step === "watching"}
        <button
          class="rounded-md border border-edge px-3.5 py-1.5 text-dim hover:bg-raised hover:text-text"
          onclick={dismiss}
        >
          Annuler le suivi
        </button>
      {:else if step === "done"}
        <button
          class="rounded-md border border-edge px-3.5 py-1.5 text-dim hover:bg-raised hover:text-text"
          onclick={() => onClose(true)}
        >
          Fermer
        </button>
        <button
          class="rounded-md bg-accent px-3.5 py-1.5 font-medium text-accent-ink hover:bg-accent-bright"
          onclick={startReview}
        >
          Rechercher les résidus
        </button>
      {:else}
        <button
          class="rounded-md bg-accent px-3.5 py-1.5 font-medium text-accent-ink hover:bg-accent-bright"
          onclick={primary}
        >
          Fermer
        </button>
      {/if}
    </div>
  </div>
</div>
