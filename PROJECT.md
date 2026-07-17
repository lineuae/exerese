# exérèse — guide développeur

Guide pour reprendre le développement de ce projet.
À tenir à jour quand l'architecture bouge.

## Ce qu'est exérèse

En chirurgie, une exérèse retire la totalité d'une masse sans toucher aux
tissus sains. Ici : désinstaller un programme Windows **en entier** — le
désinstalleur natif d'abord, puis tous les résidus qu'il laisse (fichiers,
registre, raccourcis, démarrage automatique…) — sans jamais atteindre quoi
que ce soit dont la machine a besoin.

Trois engagements, dans cet ordre :

- **Le système est hors d'atteinte.** On ne « filtre » pas C:\Windows : on ne
  le visite jamais. Le scan ne parcourt qu'une liste blanche de zones où des
  résidus d'applications vivent légitimement, et des vetos absolus s'appliquent
  quel que soit le score (cf. Modèle de sécurité).
- **Sur preuves.** Chaque résidu proposé porte les indices qui l'ont fait
  matcher et un score de confiance. Rien n'est présélectionné sous le seuil
  haut ; rien n'est supprimé sans revue.
- **Réversible.** Corbeille (jamais de suppression définitive par défaut),
  export .reg avant toute clé supprimée, journal d'opération avec annulation.
  Une erreur de scan doit rester un désagrément, jamais une catastrophe.

Signature du produit : « Tout retirer. Ne rien toucher d'autre. »

Tauri 2 + SvelteKit 5 (runes) + Tailwind 4, backend Rust. Windows x64
uniquement. UI en français.

**Le plan de construction vit dans `TODO.md`** : phases, décisions actées,
pièges du domaine (à relire avant d'écrire le scanner). Ce fichier-ci décrit
comment travailler ; TODO.md décrit quoi faire et où on en est.

## Arborescence

```
exerese/
├── PROJECT.md / TODO.md      ← ce guide + le plan de construction
├── README.md / LICENSE       présentation publique (fr) + MIT ; note SmartScreen/Defender
├── package.json              npm ; scripts dev/build/check/tauri
├── svelte.config.js          adapter-static, fallback index.html (SPA)
├── vite.config.js            port 1420 fixe, src-tauri ignoré
├── src/
│   ├── app.css               identité (phase 6) : rampe neutre froide + accent or, échelle fermée, battement
│   ├── app.html              coquille, lang="fr", fond sombre anti-flash
│   ├── lib/                  types.ts (miroir du contrat IPC), api.ts (invoke), format.ts (fr : octets, date, date+heure)
│   │                         Uninstall.svelte : overlay de désinstallation (confirmer → suivre → terminé → revue)
│   │                         Review.svelte : revue puis retrait réversible réel (confirmer → travail → récapitulatif par état → annuler) ; retrait ouvert au nettoyage et au retrait forcé, jamais à l'aperçu (mode : cleanup | preview | forced)
│   │                         History.svelte : historique des nettoyages (journal relu, cartes dépliables, annuler / ouvrir la corbeille)
│   │                         Settings.svelte : réglages (panneau du rail) — point de restauration par défaut, analyse des traces, accès aux journaux
│   └── routes/               +page : rail persistant (Inventaire · Historique · Réglages) commutant l'aire principale en place ; inventaire — table triable + panneau de détail (Désinstaller · Analyser les résidus · Retrait forcé pour un orphelin) ; entrée « Retrait forcé » en tête (dossier / exe pointé) pour un portable non listé ; Historique et Réglages en panneaux intégrés, Revue et Désinstallation en surface
├── src-tauri/
│   ├── tauri.conf.json       fenêtre unique, CSP stricte, bundle NSIS par-utilisateur (éditeur / licence / URL → entrée Uninstall exemplaire, installation sans admin)
│   ├── capabilities/         minimales : core:default + dialog + opener
│   ├── icons/                générées depuis assets/icon-source.png
│   └── src/
│       ├── lib.rs            plugins, setup (restauration de l'état de fenêtre + journal de lancement), enregistrement des commandes, persistance de fenêtre à la fermeture, branche headless --elevated-op
│       ├── commands.rs       list_programs, load_icons, open_registry_key, start_uninstall, is_removed, scan_snapshot, scan_installed, scan_path (retrait forcé), directory_size (récup. différée, sans reparse), processes_in_dir, close_process, perform_removal, undo_operation, elevate_operation (reprise en administrateur), list_operations, open_recycle_bin, open_logs_dir
│       ├── appdata.rs        disposition %APPDATA%\exerese\ (base/dir/local_now/slug) : snapshots, reports, operations, logs ; settings.json et window.json à la racine
│       ├── settings.rs       préférences (settings.json) : point de restauration par défaut, analyse des traces ; get_settings/set_settings
│       ├── log.rs            journal de diagnostic append-only (…\logs\, un fichier/jour), best-effort — distinct des journaux d'opération (annulation)
│       ├── window_state.rs   géométrie fenêtre (window.json) : bornes normales via événements, position validée sur les écrans présents, écrite à la fermeture
│       ├── registry.rs       lecture seule du registre, vues WOW64 explicites, énumération clés + valeurs, split_display (HKEY_…\… → ruche + sous-chemin, partagé)
│       ├── shortcuts.rs      cibles des .lnk (IShellLinkW) : start_menu_shortcuts (résolution) + all_shortcuts (instantané/scan)
│       ├── process.rs        processus tournant depuis un dossier (Toolhelp + QueryFullProcessImageNameW, approche winglass) + fermeture propre/forcée — nourrit la revue phase 4
│       ├── version_info.rs   lecture du bloc VS_VERSIONINFO d'un exe (nom du produit, éditeur) — amorce l'identité du retrait forcé quand aucune clé Uninstall ne décrit le programme
│       ├── forced.rs         retrait forcé (phase 7) : amorce un scan pour un orphelin ou un portable depuis un dossier ou un exe pointé ; refuse d'emblée une cible dangereuse (zone partagée, dossier de Windows, programme installé sain → sa désinstallation native)
│       ├── inventory/        registry_apps + store_apps + resolve (chaîne de replis) + icons
│       ├── uninstall/        snapshot (instantané pré-désinstallation) + launch (parse/ShellExecute/Store) + probe de fin
│       ├── scan/             moteur pur : env (joint d'environnement : les quatre finders lisent l'OS via des traits Registry/RegKey, FileSystem, SystemObjects, Shortcuts — providers Live en prod, fixtures en mémoire pour les tests —, socle du rejeu déterministe et des rapports dorés), name (normalisation+Sift4), files/links/registry/system (finders par zone ; files couvre le dossier d'installation, les zones blanches et le dossier racine resté vide quand l'install dir était un sous-dossier ; links = raccourcis résolus (COM) + dossiers de menu vides ; registry couvre Software\App, App Paths, Run, et les associations ProgID/protocoles sous Classes ; system = services SCM + tâches planifiées dont l'exe est dans le dossier d'installation), score (signaux→confiance+preuves FR), signature (signataire Authenticode d'un fichier via CryptQueryObject/CertGetNameStringW), veto (cross-réf, runtimes, TrustedInstaller, fichier signé Microsoft ou éditeur tiers — Guard réutilisée par remove), mod (seed→run/run_in→report→persist ; run_in injecte les providers, socle des rapports dorés sur instantanés réels)
│       └── remove/            retrait réversible (phase 5+) : preflight (existence+vetos, inventaire frais), files (Recycler IFileOperation, RAII COM), registry (export/import reg.exe, .reg d'une valeur, RegDeleteTree/Value), system (services SCM + tâches ; définition journalisée puis suppression API, sans corbeille), restore_point (SRSetRestorePoint), elevate (reprise élevée : relance « runas » côté GUI + rejeu headless de la branche --elevated-op), journal (manifeste + .reg + défs système), mod (pré-vol→sauvegarde→retrait→balayage des parents vides **multi-niveaux**, arrêté aux racines de zone→journal ; undo ; history ; elevate_operation ; replay_from_dir)
├── scripts/gen-icon.ps1      icône placeholder (GDI+, sans outillage externe)
└── assets/icon-source.png    1024×1024, nourrit `npm run tauri -- icon`
```

Les tests backend se lisent en deux paliers. Par défaut, `cargo test --lib`
(depuis src-tauri) exécute le palier vérifiable : la logique pure (poids et
seuils du scoring, vetos, sérialisation .reg), les scans dorés des quatre finders
(registre, fichiers, objets système, raccourcis) rejoués sur un environnement en
mémoire (le joint `scan/env.rs`), les rapports dorés de bout en bout — un
instantané réel (`…\snapshots\`) rejoué par `run_in` sur son environnement
reconstitué (`scan/mod.rs`) —, et
l'intégration déterministe sur cibles jetables (clés HKCU, dossiers %TEMP%,
tâches par-utilisateur) — c'est ce que la CI passera. Les harnais d'inspection et de mesure, eux, dépendent de la
machine (inventaire réel, choix d'une app installée, perf) : marqués
`#[ignore]`, ils se lancent à la main pour relire le rapport et calibrer,
`cargo test --lib -- --ignored --nocapture`.

## Lancer le projet

```powershell
npm install                # première fois
npm run tauri dev          # dev avec rechargement à chaud
npm run check              # svelte-check
cargo check                # (depuis src-tauri)
npm run tauri build        # → src-tauri/target/release/ + bundle/nsis/
```

L'installateur `bundle/nsis/exerese_<version>_x64-setup.exe` s'installe pour
l'utilisateur courant, sans admin (l'élévation propre d'exérèse reste à la
demande, cf. plus bas). Non signé : SmartScreen préviendra au premier lancement —
attendu, documenté côté README, la réversibilité étant la réponse de fond.

## Toolchain (critique)

- **Rust doit résoudre vers MSVC, pas GNU/mingw.** Même piège que winglass et
  lavoir : si le link échoue avec `export ordinal too large`, un Rust GNU
  autonome passe devant rustup. Correctif immédiat :
  `$env:Path = "$env:USERPROFILE\.cargo\bin;" + $env:Path`.
- Node 20+, VS Build Tools (workload VC++), WebView2 (préinstallé Win11).
- **Élévation UAC** : exérèse ne s'élève pas pour lancer un désinstalleur —
  chacun s'auto-élève via son manifeste (`ShellExecuteExW` « open »), msiexec via
  le service MSI, le Store via WinRT sans élévation. Son besoin propre (supprimer
  sous HKLM / Program Files, retirer un service) se fait par **relance élevée à la
  demande, avec reprise**, jamais en permanent : un retrait laisse ces items à
  l'état « droits requis », et « Retirer en administrateur » relance exérèse élevé
  (`ShellExecuteEx` « runas ») sur la branche headless `--elevated-op <dossier>`,
  qui rejoue les seuls items en attente et réécrit le journal. La branche est
  détectée en tête de `run`, avant Tauri — donc hors instance unique. Détail dans
  `remove/elevate.rs`.

## Le domaine — comment Windows (dés)installe

Trois familles de programmes, trois traitements :

- **Installateurs classiques** (MSI, NSIS, Inno Setup, Squirrel…). Chacun
  s'enregistre sous une clé `Uninstall`, à **trois** emplacements à lire
  systématiquement :
  `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall` (64 bits),
  `HKLM\SOFTWARE\WOW6432Node\…\Uninstall` (32 bits),
  `HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall` (par-utilisateur :
  VS Code, Discord…). Champs utiles : DisplayName, DisplayVersion, Publisher,
  InstallDate, EstimatedSize (en Ko), DisplayIcon, InstallLocation,
  UninstallString / QuietUninstallString, WindowsInstaller, SystemComponent
  (= 1 : ne pas lister).
- **Apps Store / MSIX** : inventaire via WinRT PackageManager, désinstallation
  gérée par Windows, résidus limités (`%LOCALAPPDATA%\Packages`).
- **Portables** : aucune trace d'installation ; uniquement le mode forcé
  (phase 7).

Règle d'or : **toujours le désinstalleur natif d'abord** — lui seul sait
défaire ses services, drivers et licences. exérèse ne le remplace jamais ;
il nettoie après. Le mode forcé (programme cassé, portable, déjà à moitié
désinstallé) se seede avec le VS_VERSIONINFO de l'exe pointé
(ProductName / CompanyName).

## Zones de résidus (la liste blanche du scan)

Fichiers — les seuls endroits que le scanner visite :

- `%ProgramFiles%`, `%ProgramFiles(x86)%`, `%ProgramData%`
- `%APPDATA%`, `%LOCALAPPDATA%`, `%LOCALAPPDATA%\Programs`, AppData\LocalLow
- `%USERPROFILE%\.<app>` (dossiers-point des outils dev), `Documents\<App>`
- `%TEMP%`
- Raccourcis : menu Démarrer (utilisateur + commun), Bureau (utilisateur +
  public), SendTo

Registre :

- `Software\<Éditeur>` sous HKCU et HKLM (+ WOW6432Node)
- La clé `Uninstall` orpheline elle-même, `App Paths`
- Démarrage : `…\CurrentVersion\Run`, `RunOnce`
- Associations sous `Classes` (scannées) : ProgID / types de fichiers,
  protocoles URL (`discord://`, `hitools-delivery://`), fiches
  `Applications\<exe>`. Zone partagée : jamais une extension `.mp4` ni un
  conteneur système/COM ; on retient une clé nommée d'après le programme ou
  l'éditeur (exact/sous-chaîne, pas de flou) ou dont la commande d'ouverture
  renvoie dans le dossier d'installation (seul lien qui présélectionne). Restent
  à faire : les valeurs `OpenWithProgids` sous `.ext`, et le CLSID/COM (hors v1)
- Traces d'exécution : MuiCache, UserAssist, AppCompatFlags — catégorie à part
  dans l'UI, purement cosmétique

Objets système — **uniquement via leur API officielle, jamais le registre
brut**, et **seulement liés au dossier d'installation** (binaire du service /
action de la tâche dedans ; jamais une ressemblance de nom). Services (SCM) et
tâches planifiées (planificateur) livrés en phase 7 ; règles de pare-feu
(INetFwPolicy2) reportées (leur énumération passe par IEnumVARIANT, non exposé
par `windows` 0.61). Pas de corbeille possible : définition journalisée d'abord,
retrait définitif ensuite, jamais présélectionné, annulation non automatique.

Hors périmètre v1 : drivers, enregistrements COM/extensions du shell, profils
des autres utilisateurs.

## Modèle de sécurité (le cœur — relire avant toute ligne du scanner)

1. **Liste blanche de zones.** Le scanner ne sort jamais des zones ci-dessus.
   C:\Windows n'est pas « exclu », il n'est jamais parcouru.
2. **Score par faisceau d'indices, jamais de match binaire.** Indices :
   distance de chaîne entre nom du dossier/clé et DisplayName (rejet de toute
   chaîne de correspondance < 5 caractères), éditeur, valeurs de registre
   pointant dans le dossier d'installation, cibles des raccourcis, proximité
   des dates. Pénalité quand une autre app installée porte un nom proche
   (« AppX » vs « AppX Extended »). Cross-référencement : un chemin situé dans
   l'InstallLocation d'une **autre** app installée est intouchable.
3. **Vetos absolus, quel que soit le score** : fichier signé Microsoft — ou
   par un éditeur autre que celui qu'on retire (signature Authenticode lue par
   `scan/signature.rs`, sans WinVerifyTrust) —,
   propriété TrustedInstaller, runtimes partagés (VC++ Redistributable, .NET,
   Java, WebView2), dossier d'éditeur partagé (`Adobe\…` : ne retirer que le
   sous-dossier de l'app, le dossier éditeur seulement s'il finit vide).
4. **Tout est réversible** : corbeille via IFileOperation (pas de suppression
   définitive par défaut), export .reg de chaque clé avant suppression,
   journal daté de tout ce qui a été retiré + « annuler ce nettoyage »,
   point de restauration optionnel (souvent désactivé ou throttlé — dégrader
   proprement).

## Références du domaine

- **Bulk Crap Uninstaller** (github.com/Klocman/Bulk-Crap-Uninstaller,
  Apache-2.0, C#) — l'implémentation de référence, active depuis dix ans.
  Tout l'intérêt est sous `source/UninstallTools/Junk` : un finder par zone
  (Drive / Registry / Misc) + le système `Confidence` (distance Sift4).
  À relire avant la phase 3 — les idées, pas le code.
- Vocabulaire Revo, utile pour chercher : leftover scan, traced programs,
  forced uninstall.
- Concurrence : Microsoft PC Manager a un « Deep Uninstall » depuis 2025.
  Notre différence : les preuves par item, l'annulation réelle, l'UX.

## Design

Identité « éclairage opératoire », arrêtée en phase 6. Référence de ton : la
précision sobre de Linear/Warp — sombre, dense, sans esbroufe. Les jetons
vivent dans `src/app.css` :

- **Champ sombre froid + un seul accent chaud.** L'or (`--color-accent`,
  #d9a441) est la seule couleur porteuse : action primaire, sélection, barres
  de confiance, sélection de ligne. Le rouge (`--color-danger`) est tenu en
  réserve pour le seul échec réel (retrait impossible, « forcer » un process) —
  le retrait vers la corbeille étant réversible, son bouton reste en or, sans
  alarme.
- **Échelle de texte fermée** à quatre tailles (`text-meta` / `text-body` /
  `text-head` / `text-title`) plus `text-mono` pour les chemins. Ne pas
  rouvrir l'échelle ni le nuancier « en attendant » quoi que ce soit.
- **Icône** : l'incision d'or éclairée (halo → tranche → cœur vif) sur le champ
  sombre, `scripts/gen-icon.ps1` → `npm run tauri -- icon`.
- **Mouvement signifiant seulement** : entrée en fondu des overlays, battement
  (`animate-breathe`) des procédés vivants (scan, retrait), rien d'autre.

UI en français, verbes précis (« Désinstaller », « Inspecter », « Retirer »),
jamais d'emojis. Liseré or au clavier (`:focus-visible`).

## Style de travail

- Petits commits atomiques, messages conventionnels en anglais
  (`feat:`, `fix:`, `chore:`…).
- Tester dans `npm run tauri dev` avant de considérer une chose finie ;
  un type-check qui passe n'est pas une preuve de fonctionnement.
- Le moteur de scan reste **pur** : il rapporte, il n'écrit rien. Le seul
  module qui touche au disque et au registre est `remove/` (phase 5), et
  toujours dans l'ordre sauvegarde → retrait, jamais l'inverse.
- Cocher TODO.md au fil de l'avancement ; mettre à jour ce fichier quand
  l'architecture bouge.
