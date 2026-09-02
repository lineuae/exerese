<script lang="ts">
  import { fade } from "svelte/transition";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { focusTrap } from "$lib/focusTrap";

  let { onClose }: { onClose: () => void } = $props();

  async function openRepo() {
    try {
      await openUrl("https://github.com/lineuae/exerese");
    } catch {
      // Sans navigateur, on n'insiste pas — le dépôt reste la source.
    }
  }
</script>

<div
  class="fixed inset-0 z-[60] flex items-center justify-center overflow-y-auto overscroll-none bg-bg/80 p-7 backdrop-blur-sm"
  role="dialog"
  aria-modal="true"
  aria-labelledby="firstrun-title"
  tabindex="-1"
  transition:fade={{ duration: 160 }}
  use:focusTrap
  onkeydown={(e) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      onClose();
    }
  }}
>
  <div
    class="relative my-auto flex w-full max-w-[580px] flex-col overflow-hidden rounded-2xl border border-edge bg-surface shadow-2xl"
  >
    <!-- La scialytique : un halo d'or au-dessus de l'aire opératoire. -->
    <div
      class="pointer-events-none absolute inset-x-0 top-0 h-40
             bg-[radial-gradient(90%_130%_at_50%_-15%,var(--color-glow),transparent_62%)]"
    ></div>

    <div class="relative overflow-y-auto overscroll-none px-9 pb-6 pt-7" style="max-height: calc(100vh - 5rem);">
      <div class="flex flex-col items-center text-center">
        <span
          class="flex h-[54px] w-[54px] items-center justify-center rounded-[15px] border border-edge bg-[#0f1012]
                 shadow-[0_0_0_1px_var(--color-glow-soft),0_12px_30px_-12px_var(--color-glow)]"
        >
          {@render incision()}
        </span>
        <p class="mt-4 text-meta uppercase tracking-[0.22em] text-accent">exérèse</p>
        <h1 id="firstrun-title" class="mt-1.5 font-display text-title font-semibold tracking-[-0.02em]">
          Tout retirer. Ne rien toucher d'autre.
        </h1>
        <p class="mt-2.5 max-w-md text-balance leading-relaxed text-dim">
          Désinstaller un programme en entier, puis les résidus qu'il laisse, sans jamais toucher ce
          dont Windows a besoin. Trois garde-fous&nbsp;:
        </p>
      </div>

      <ol class="mx-auto mt-5 flex max-w-[500px] flex-col gap-3">
        {@render guarantee(
          "1",
          "Le système est hors d'atteinte.",
          "L'analyse ne parcourt qu'une liste blanche de zones où vivent des résidus d'applications. C:\\Windows n'est pas filtré : il n'est jamais visité.",
        )}
        {@render guarantee(
          "2",
          "Rien sans preuves.",
          "Chaque résidu porte les indices qui l'ont fait matcher et un score. Rien n'est coché d'avance sous le seuil le plus haut ; rien n'est retiré sans revue.",
        )}
        {@render guarantee(
          "3",
          "Tout est réversible.",
          "Corbeille plutôt qu'effacement, export .reg avant chaque clé, journal annulable. Une erreur reste un désagrément, jamais une catastrophe.",
        )}
      </ol>

      <div class="mx-auto mt-5 max-w-[500px] rounded-xl border border-edge-soft bg-bg/50 px-4 py-3.5">
        <p class="text-body font-medium text-text">Non signé, mais vérifiable</p>
        <p class="mt-1 leading-relaxed text-faint">
          Faute de certificat d'éditeur, SmartScreen préviendra au premier lancement. La parade n'est pas
          de masquer l'alerte mais de rendre le binaire vérifiable : empreinte SHA-256 et provenance
          Sigstore prouvent qu'il sort bien du dépôt public, sans retouche.
        </p>
        <button
          onclick={openRepo}
          class="mt-2 inline-flex items-center gap-1 rounded font-mono text-mono text-accent
                 transition-colors hover:text-accent-bright"
        >
          github.com/lineuae/exerese
          <span aria-hidden="true">→</span>
        </button>
      </div>
    </div>

    <div class="flex items-center justify-between gap-4 border-t border-edge px-9 py-4">
      <p class="text-meta text-faint">Vous ne verrez cet écran qu'une fois.</p>
      <button class="btn btn-gold px-6 py-2.5" onclick={onClose} data-autofocus>Commencer</button>
    </div>
  </div>
</div>

{#snippet incision()}
  <svg
    viewBox="0 0 64 64"
    class="h-10 w-10"
    fill="none"
    stroke-linecap="round"
    style="filter: drop-shadow(0 0 9px var(--color-glow)) drop-shadow(0 0 2px var(--color-accent-line));"
  >
    <line x1="18" y1="46" x2="46" y2="18" stroke="var(--color-accent)" stroke-width="3.4" />
    <line x1="18" y1="46" x2="46" y2="18" stroke="var(--color-accent-bright)" stroke-width="1.3" />
  </svg>
{/snippet}

{#snippet guarantee(index: string, lead: string, support: string)}
  <li class="flex gap-3.5">
    <span
      class="mt-px flex h-[26px] w-[26px] shrink-0 items-center justify-center rounded-full border border-accent-line
             font-display text-body font-semibold text-accent shadow-[0_0_16px_-4px_var(--color-glow)]"
    >
      {index}
    </span>
    <div class="min-w-0">
      <p class="text-body font-medium text-text">{lead}</p>
      <p class="mt-0.5 leading-snug text-faint">{support}</p>
    </div>
  </li>
{/snippet}
