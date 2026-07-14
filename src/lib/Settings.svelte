<script lang="ts">
  import { onMount } from "svelte";
  import { fade, scale } from "svelte/transition";
  import { cubicOut } from "svelte/easing";
  import { getSettings, openLogsDir, setSettings } from "$lib/api";
  import { focusTrap } from "$lib/focusTrap";
  import type { Settings } from "$lib/types";

  let { onClose }: { onClose: () => void } = $props();

  let settings = $state<Settings>({ restorePointDefault: false, scanTraces: true });
  let notice = $state("");

  onMount(async () => {
    try {
      settings = await getSettings();
    } catch {
      // Défauts déjà en place si la lecture échoue.
    }
  });

  // Chaque bascule persiste aussitôt : pas de bouton « Enregistrer », l'état
  // affiché est l'état sur disque — d'où le retour arrière si l'écriture échoue.
  async function toggle(patch: Partial<Settings>) {
    const previous = settings;
    settings = { ...settings, ...patch };
    try {
      await setSettings(settings);
    } catch (e) {
      settings = previous;
      flash(String(e));
    }
  }

  async function openLogs() {
    try {
      await openLogsDir();
    } catch (e) {
      flash(String(e));
    }
  }

  let noticeTimer: ReturnType<typeof setTimeout>;
  function flash(message: string) {
    notice = message;
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => (notice = ""), 2600);
  }
</script>

<svelte:window onkeydown={(e) => e.key === "Escape" && onClose()} />

<div
  class="fixed inset-0 z-50 flex items-center justify-center bg-black/60 px-6"
  role="dialog"
  aria-modal="true"
  aria-label="Réglages"
  tabindex="-1"
  transition:fade={{ duration: 120 }}
  use:focusTrap
>
  <button class="absolute inset-0 cursor-default" aria-label="Fermer" tabindex="-1" onclick={onClose}></button>
  <div
    class="relative w-[468px] max-w-full overflow-hidden rounded-xl border border-edge bg-surface shadow-2xl"
    transition:scale={{ duration: 150, start: 0.97, easing: cubicOut }}
  >
    <header class="flex items-center justify-between border-b border-edge px-6 py-4">
      <h2 class="text-head font-semibold">Réglages</h2>
      <button
        class="-mr-1 rounded-md p-1 text-faint hover:bg-raised hover:text-text"
        onclick={onClose}
        aria-label="Fermer"
      >
        {@render closeIcon()}
      </button>
    </header>

    <div class="px-6">
      {@render row(
        "Point de restauration par défaut",
        "Coche d'avance la création d'un point de restauration dans la confirmation de retrait. Windows le refuse ou le throttle souvent — mieux vaut un choix conscient.",
        settings.restorePointDefault,
        () => toggle({ restorePointDefault: !settings.restorePointDefault }),
      )}
      <div class="border-t border-edge/60"></div>
      {@render row(
        "Analyser les traces d'exécution",
        "MuiCache, UserAssist, compatibilité — cosmétique, jamais présélectionné au retrait. Décoche pour les tenir hors des analyses.",
        settings.scanTraces,
        () => toggle({ scanTraces: !settings.scanTraces }),
      )}
    </div>

    <div class="border-t border-edge bg-bg/40 px-6 py-4">
      <div class="flex items-center justify-between gap-4">
        <div class="min-w-0">
          <p class="font-medium">Journaux de diagnostic</p>
          <p class="mt-0.5 leading-snug text-faint">
            exérèse consigne ses retraits et annulations, un fichier par jour, pour le dépannage.
          </p>
        </div>
        <button
          class="shrink-0 rounded-md border border-edge px-3 py-1.5 text-dim hover:bg-raised hover:text-text"
          onclick={openLogs}
        >
          Ouvrir le dossier
        </button>
      </div>
      {#if notice !== ""}
        <p class="mt-3 text-faint">{notice}</p>
      {/if}
    </div>
  </div>
</div>

{#snippet row(title: string, desc: string, on: boolean, onToggle: () => void)}
  <div class="flex items-start justify-between gap-5 py-4">
    <div class="min-w-0">
      <p class="font-medium">{title}</p>
      <p class="mt-0.5 leading-snug text-faint">{desc}</p>
    </div>
    <button
      role="switch"
      aria-checked={on}
      aria-label={title}
      onclick={onToggle}
      class="mt-0.5 flex h-5 w-9 shrink-0 items-center rounded-full border transition-colors
             {on ? 'border-accent bg-accent/90' : 'border-edge bg-raised'}"
    >
      <span
        class="h-3.5 w-3.5 rounded-full transition-transform
               {on ? 'translate-x-[18px] bg-accent-ink' : 'translate-x-[2px] bg-faint'}"
      ></span>
    </button>
  </div>
{/snippet}

{#snippet closeIcon()}
  <svg viewBox="0 0 16 16" class="h-[15px] w-[15px]" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round">
    <path d="M4 4l8 8M12 4l-8 8" />
  </svg>
{/snippet}
