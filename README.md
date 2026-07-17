# exérèse

**Tout retirer. Ne rien toucher d'autre.**

En chirurgie, une exérèse retire la totalité d'une masse sans entamer les tissus
sains. C'est le contrat de cet outil : désinstaller un programme Windows *en
entier* — le désinstalleur d'origine d'abord, puis tous les résidus qu'il laisse
derrière lui — sans jamais atteindre quoi que ce soit dont le système a besoin.

Les désinstalleurs natifs laissent presque toujours des restes : un dossier sous
`AppData`, des clés de registre, des raccourcis morts, une entrée de démarrage,
parfois un service. exérèse les retrouve, explique pourquoi chacun appartient au
programme retiré, et ne les supprime qu'après revue — le tout réversible.

## Comment ça marche

L'écran d'accueil dresse l'inventaire des programmes installés, tel que Windows
les connaît (registre et applications du Store), avec leur éditeur, leur taille
et leur dossier d'installation résolu.

Le retrait suit toujours le même ordre. exérèse lance **le désinstalleur natif**
— lui seul sait défaire proprement services, pilotes et licences — puis, une fois
qu'il a rendu la main, **analyse les résidus**. Chaque candidat est noté par un
faisceau d'indices (ressemblance de nom, éditeur, valeurs de registre pointant
dans le dossier, cibles de raccourcis, dates) et présenté avec ses preuves, en
clair. Rien n'est coché d'avance sous le seuil de confiance le plus haut ; rien
n'est retiré sans un clic explicite.

La suppression passe par la corbeille, jamais par un effacement définitif ; toute
clé de registre est exportée en `.reg` avant d'être retirée ; chaque nettoyage
est journalisé et **annulable**. Un programme sans désinstalleur exploitable — un
orphelin, un portable posé à la main — se retire par le même chemin, en pointant
son dossier ou son exécutable.

## Ce qui protège la machine

Trois garde-fous, dans cet ordre :

- **Une liste blanche de zones.** L'analyse ne « filtre » pas `C:\Windows` : elle
  ne s'y aventure jamais. Elle ne parcourt que les endroits où des résidus
  d'applications vivent légitimement.
- **Des vetos absolus**, quel que soit le score : propriété de TrustedInstaller,
  runtimes partagés (Visual C++, .NET, WebView2…), dossier d'éditeur commun, ou
  chemin appartenant à une *autre* application installée.
- **La réversibilité de bout en bout.** Corbeille, sauvegarde `.reg`, journal
  d'opération avec annulation, point de restauration optionnel. Une erreur
  d'analyse doit rester un désagrément, jamais une catastrophe.

## Installation

Téléchargez `exerese_x.y.z_x64-setup.exe` depuis la page
[Releases](https://github.com/lineuae/exerese/releases) et lancez-le.
L'installation se fait pour l'utilisateur courant, **sans droits administrateur** ;
exérèse ne demande l'élévation qu'au moment de retirer un élément en zone machine
(sous `HKLM`, `Program Files`, ou un service), et seulement pour cet élément.

Requis : Windows 10 ou 11 64 bits, avec WebView2 (préinstallé sur Windows 11).

## SmartScreen et Windows Defender

exérèse n'est pas signé par un certificat d'éditeur. Au premier lancement,
SmartScreen affichera « Windows a protégé votre PC » : cliquez sur **Informations
complémentaires**, puis **Exécuter quand même**. C'est le comportement attendu de
tout exécutable récent sans réputation établie.

Windows Defender peut de son côté signaler l'application. C'est prévisible : un
programme non signé qui supprime des fichiers et des clés de registre en série
coche, par nature, les mêmes cases qu'un nettoyeur agressif. La réponse d'exérèse
tient dans sa conception — rien n'est retiré sans revue, tout passe par la
corbeille, chaque clé est sauvegardée avant suppression, et chaque nettoyage
s'annule. Si vous préférez ne rien exécuter que vous n'ayez vu, le plus sûr reste
de construire depuis les sources.

## Vérifier le téléchargement

À défaut de signature d'éditeur, exérèse rend son binaire *vérifiable* — plutôt
que de chercher à masquer l'avertissement. Deux garanties, du plus simple au plus
fort.

L'**empreinte SHA-256** accompagne chaque release (`exerese_x.y.z_x64-setup.exe.sha256`).
Comparez-la à celle du fichier reçu :

```powershell
(Get-FileHash exerese_x.y.z_x64-setup.exe -Algorithm SHA256).Hash
```

La **provenance de construction** va plus loin : les versions produites par
l'intégration continue portent une attestation Sigstore, inscrite au journal de
transparence Rekor, qui prouve que cet exécutable précis est sorti d'un commit
donné via le workflow public du dépôt — pas d'une machine tierce, sans retouche.
Avec [GitHub CLI](https://cli.github.com) :

```powershell
gh attestation verify exerese_x.y.z_x64-setup.exe --repo lineuae/exerese
```

L'identité engagée est celle du dépôt, jamais une identité personnelle. Rien de
tout cela ne lève l'avertissement SmartScreen — seule une réputation d'éditeur le
fait — mais on sait, de façon vérifiable, ce que l'on exécute.

## Construire depuis les sources

Prérequis : [Rust](https://rustup.rs) (chaîne MSVC), [Node](https://nodejs.org)
20 ou plus, et les Build Tools de Visual Studio (charge de travail C++).

```powershell
npm install
npm run tauri dev     # développement, rechargement à chaud
npm run tauri build   # → src-tauri/target/release/bundle/nsis/
```

Le build produit l'installateur `exerese_x.y.z_x64-setup.exe`. Détail de
l'architecture et du modèle de sécurité dans `PROJECT.md`.

## Licence

[MIT](LICENSE).
