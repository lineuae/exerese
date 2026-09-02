<script lang="ts">
  import { onMount } from "svelte";
  import { getSettings, openLogsDir, setSettings } from "$lib/api";
  import type { Settings } from "$lib/types";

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
  async function persist(patch: Partial<Settings>) {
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

<div class="flex h-full flex-col">
  <div class="flex items-end justify-between gap-6 px-[26px] pb-4 pt-[22px]">
    <div>
      <h1 class="font-display text-title font-semibold tracking-[-0.02em]">Réglages</h1>
      <p class="mt-1.5 text-dim">Deux préférences, pas une de plus. La sûreté reste régie par le moteur.</p>
    </div>
  </div>

  <div class="min-h-0 flex-1 overflow-y-auto overscroll-none border-t border-edge-soft px-[26px] pb-8 pt-1">
    <div class="max-w-xl">
      <div class="flex items-start justify-between gap-6 border-b border-edge-soft py-[18px]">
        <div class="min-w-0">
          <p class="text-text">Point de restauration par défaut</p>
          <p class="mt-1 max-w-md leading-snug text-faint">
            Coche d'avance la création d'un point de restauration dans la confirmation de retrait.
            Windows le refuse ou le throttle souvent — mieux vaut un choix conscient.
          </p>
        </div>
        {@render toggleSwitch(settings.restorePointDefault, () => persist({ restorePointDefault: !settings.restorePointDefault }), "Point de restauration par défaut")}
      </div>

      <div class="flex items-start justify-between gap-6 border-b border-edge-soft py-[18px]">
        <div class="min-w-0">
          <p class="text-text">Analyser les traces d'exécution</p>
          <p class="mt-1 max-w-md leading-snug text-faint">
            MuiCache, UserAssist, compatibilité — cosmétique, jamais présélectionné au retrait. Décoche
            pour les tenir hors des analyses.
          </p>
        </div>
        {@render toggleSwitch(settings.scanTraces, () => persist({ scanTraces: !settings.scanTraces }), "Analyser les traces d'exécution")}
      </div>

      <div class="flex items-start justify-between gap-6 border-b border-edge-soft py-[18px]">
        <div class="min-w-0">
          <p class="text-text">Journaux de diagnostic</p>
          <p class="mt-1 max-w-md leading-snug text-faint">
            Un fichier par jour, en local. Distinct des journaux d'opération qui pilotent l'annulation.
          </p>
        </div>
        <button class="btn btn-ghost shrink-0 px-3 py-1.5" onclick={openLogs}>Ouvrir le dossier</button>
      </div>

      {#if notice !== ""}
        <p class="mt-4 text-faint">{notice}</p>
      {/if}
    </div>
  </div>
</div>

{#snippet toggleSwitch(on: boolean, onToggle: () => void, label: string)}
  <button
    role="switch"
    aria-checked={on}
    aria-label={label}
    onclick={onToggle}
    class="relative mt-0.5 h-[23px] w-10 shrink-0 rounded-xl border transition-colors
           {on ? 'border-accent-line bg-accent/20' : 'border-edge bg-raised'}"
  >
    <span
      class="absolute left-0.5 top-0.5 h-[17px] w-[17px] rounded-full transition-transform
             {on ? 'translate-x-[17px] bg-accent shadow-[0_0_10px_var(--color-glow)]' : 'bg-faint'}"
    ></span>
  </button>
{/snippet}
