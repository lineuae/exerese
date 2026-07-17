# Manifestes winget

Source des manifestes soumis à [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs)
pour `winget install lineuae.exerese`.

À chaque release :

1. Relever l'empreinte dans l'asset `…_x64-setup.exe.sha256` de la release.
2. Remplacer `{{VERSION}}` (sans le `v`) et `{{SHA256}}` dans les trois fichiers.
3. Les copier sous `manifests/l/lineuae/exerese/<version>/` dans un fork de
   winget-pkgs, valider (`winget validate <dossier>`, `winget install --manifest
   <dossier>` en bac à sable), puis ouvrir la PR.

`Scope: user` et `InstallerType: nullsoft` reflètent l'installateur NSIS
per-utilisateur défini dans `src-tauri/tauri.conf.json`. Vérifier une fois le
`DisplayName` de `AppsAndFeaturesEntries` contre l'entrée réelle d'exérèse dans
Applications (il sert à winget pour la détection de mise à jour).
