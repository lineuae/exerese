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
├── package.json              npm ; scripts dev/build/check/tauri
├── svelte.config.js          adapter-static, fallback index.html (SPA)
├── vite.config.js            port 1420 fixe, src-tauri ignoré
├── src/
│   ├── app.css               jetons provisoires : rampe neutre, pas d'accent (phase design)
│   ├── app.html              coquille, lang="fr", fond sombre anti-flash
│   ├── lib/                  types.ts (miroir du contrat IPC), api.ts (invoke), format.ts (fr)
│   └── routes/               +page : inventaire — table triable + panneau de détail
├── src-tauri/
│   ├── tauri.conf.json       fenêtre unique, CSP stricte, NSIS
│   ├── capabilities/         minimales : core:default + dialog + opener
│   ├── icons/                générées depuis assets/icon-source.png
│   └── src/
│       ├── lib.rs            plugins + enregistrement des commandes
│       ├── commands.rs       list_programs, load_icons, open_registry_key
│       ├── registry.rs       lecture seule du registre, vues WOW64 explicites
│       ├── shortcuts.rs      cibles des .lnk du menu Démarrer (IShellLinkW) — resservira au scan
│       └── inventory/        registry_apps + store_apps + resolve (chaîne de replis) + icons
├── scripts/gen-icon.ps1      icône placeholder (GDI+, sans outillage externe)
└── assets/icon-source.png    1024×1024, nourrit `npm run tauri -- icon`
```

Les tests backend s'exécutent sur la machine réelle et impriment leur
rapport : `cargo test --lib -- --nocapture` depuis src-tauri.

## Lancer le projet

```powershell
npm install                # première fois
npm run tauri dev          # dev avec rechargement à chaud
npm run check              # svelte-check
cargo check                # (depuis src-tauri)
npm run tauri build        # → src-tauri/target/release/ + bundle/nsis/
```

## Toolchain (critique)

- **Rust doit résoudre vers MSVC, pas GNU/mingw.** Même piège que winglass et
  lavoir : si le link échoue avec `export ordinal too large`, un Rust GNU
  autonome passe devant rustup. Correctif immédiat :
  `$env:Path = "$env:USERPROFILE\.cargo\bin;" + $env:Path`.
- Node 20+, VS Build Tools (workload VC++), WebView2 (préinstallé Win11).
- **Élévation UAC à trancher en phase 2** : HKLM et Program Files exigent
  admin. Piste : relance élevée à la demande plutôt que requireAdministrator
  permanent. Les apps Store se gèrent mal élevé — à vérifier à l'inventaire.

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
- Associations : ProgIDs, `OpenWithProgids`, protocoles URL (`discord://`)
- Traces d'exécution : MuiCache, UserAssist, AppCompatFlags — catégorie à part
  dans l'UI, purement cosmétique

Objets système — **uniquement via leur API officielle, jamais le registre
brut** : services (SCM), tâches planifiées (ITaskService), règles de pare-feu
(INetFwPolicy2).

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
3. **Vetos absolus, quel que soit le score** : fichier signé Microsoft,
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

Pas encore arrêté — c'est une phase à part entière. L'identité (référence
produit, accent, vraie icône, ton) sera propre au projet ; en attendant,
app.css ne contient qu'une rampe neutre et l'icône est un placeholder
(scripts/gen-icon.ps1). UI en français, verbes précis (« Désinstaller »,
« Inspecter », « Retirer »), jamais d'emojis.

## Style de travail

- Petits commits atomiques, messages conventionnels en anglais
  (`feat:`, `fix:`, `chore:`…).
- Tester dans `npm run tauri dev` avant de considérer une chose finie ;
  un type-check qui passe n'est pas une preuve de fonctionnement.
- Le moteur de scan se développe **en dry-run d'abord** : il rapporte, il ne
  touche à rien tant que la phase 5 n'est pas là.
- Cocher TODO.md au fil de l'avancement ; mettre à jour ce fichier quand
  l'architecture bouge.
