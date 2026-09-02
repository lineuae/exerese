// Piège à focus pour les surfaces modales : à l'ouverture le focus entre dans la
// surface, Tab et Shift+Tab y tournent en boucle, et à la fermeture il revient sur
// l'élément qui l'avait avant. Sans ça, la tabulation s'échappe derrière l'overlay.
//
// Cible initiale : l'élément marqué `data-autofocus` s'il existe (le choix sûr d'un
// dialogue destructif), sinon le conteneur lui-même (annoncé comme dialogue, aucun
// bouton « pressé » par surprise). Le conteneur doit porter `tabindex="-1"`.

const FOCUSABLE = [
  "a[href]",
  "button:not([disabled])",
  "input:not([disabled])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  '[tabindex]:not([tabindex="-1"])',
].join(",");

export function focusTrap(node: HTMLElement) {
  const restore = document.activeElement as HTMLElement | null;

  const focusables = () =>
    Array.from(node.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(
      (el) => el.offsetWidth > 0 || el.offsetHeight > 0 || el === document.activeElement,
    );

  // `preventScroll` : entrer dans la surface ne doit jamais faire défiler son
  // contenu (une cible en pied de panneau, sinon, tire la vue vers le bas).
  (node.querySelector<HTMLElement>("[data-autofocus]") ?? node).focus({ preventScroll: true });

  function onKeydown(e: KeyboardEvent) {
    if (e.key !== "Tab") return;
    const items = focusables();
    if (items.length === 0) {
      e.preventDefault();
      return;
    }
    const first = items[0];
    const last = items[items.length - 1];
    const active = document.activeElement;
    if (active === node || !node.contains(active)) {
      e.preventDefault();
      (e.shiftKey ? last : first).focus();
    } else if (e.shiftKey && active === first) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && active === last) {
      e.preventDefault();
      first.focus();
    }
  }

  node.addEventListener("keydown", onKeydown);

  return {
    destroy() {
      node.removeEventListener("keydown", onKeydown);
      if (restore?.isConnected) restore.focus();
    },
  };
}
