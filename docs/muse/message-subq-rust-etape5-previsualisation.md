# URAAM — Go étape 5 Rust : prévisualisation des opérations

Message préparé par Muse le 2026-12-22, après étape 4 transports réels lecture seule verte (`spike/rust-transports` `0e2cf9b`).
Décisions embarquées : prévisualisation strictement sans mutation, `DeviceCommand` non élargi, Shizuku/root réels toujours hors périmètre tant que Rom n'a pas décidé leur sort.

---

```text
SubQ, Go de Rom pour l'étape 5 de la migration Rust URAAM : prévisualisation des opérations. État de départ : étape 4 close, transport ADB réel read-only en liste blanche fermée prouvé sur S24+, différentiel réel identique champ par champ, branche spike/rust-transports à 0e2cf9b sur main 5921acf, CI verte.

Cadre strict, inchangé : aucune fusion, aucun tag, aucune release sans validation de Rom, GUI inchangée, dépendances minimales auditées, --locked, Bash oracle, différentiels conservés en CI, tests de sécurité indépendants de l'oracle, aucune accélération revendiquée sans mesures comparables, transport distingué du calcul dans toutes les mesures.

Périmètre de l'étape : le moteur Rust calcule et présente le plan d'opérations qu'un apply exécuterait, sans jamais l'exécuter. Sélection depuis profils et inventaire réel, classification par risque et protection, plan ordonné avec verdict par paquet, dry-run complet. Aucune mutation, aucun chemin d'exécution mutante dans le binaire : DeviceCommand n'est pas élargi au-delà des commandes de lecture de l'étape 4, toute demande d'élargissement s'arrête et se rapporte à Rom pour revue explicite.

Exigences :
- Parité de plan : mêmes profils, même inventaire, même catalogue dans le moteur Bash et le moteur Rust ; plans comparés paquet par paquet, verdict par verdict, ordre compris, après normalisation documentée. Cas réels (profils Safe bundlés contre inventaire du S24+ anonymisé), fixtures adversariales et fuzz déterministe. Toute divergence rapportée avec analyse de quel côté a raison ; aucune divergence permissive, un paquet que Bash bloque et Rust laisse passer est un rouge immédiat.
- Fail-closed par les types : Unsafe, inconnu, protégé et mono-segment ne peuvent pas entrer dans un plan d'action, seulement dans la section refusée du plan avec raison nommée. Aucun select-all, sélection manuelle et profils comme dans le moteur actuel.
- Revalidation : le plan porte l'identité d'appareil et l'empreinte d'inventaire sur lesquels il a été calculé ; un plan calculé sur un inventaire puis présenté contre un autre inventaire ou une autre identité est refusé ou marqué périmé, jamais silencieusement réutilisable. C'est la préparation de la revalidation avant apply des étapes suivantes, sans apply.
- Bornes et entrées malveillantes : profils énormes, inventaires énormes, doublons, identifiants adversariaux, catalogue absent ou vide ; refus propre, allocations bornées, aucun crash.
- Tests de sécurité indépendants, écrits depuis les garanties et non depuis les sorties Bash : aucun plan ne contient d'action sur un paquet protégé, Unsafe, inconnu ou mono-segment, quel que soit le profil ou l'inventaire fourni ; un transport simulé contradictoire entre inventaire et métadonnées ne produit jamais un plan plus permissif.
- Différentiel réel conservé dans la boucle : sur le S24+ de Rom, avec son accord explicite, lecture seule, plan Rust contre preview Bash sur au moins un profil Safe réel, sorties comparées, numéro de série rédigé des rapports. Transfert éphémère Termux divulgué et supprimé comme aux étapes précédentes.
- Shizuku et root réels : toujours hors périmètre, déclarés simulés. Leur sort se décide avant toute action privilégiée, pas dans cette étape ; si la prévisualisation révèle un besoin qui les exige, rapporte-le sans les implémenter.
- Mesures : tailles par cible, temps de calcul de plan sur fixtures et sur inventaire réel avec transport distingué, méthode décrite.

Hors périmètre : apply, sauvegarde/restauration (étape 6), transports privilégiés réels, réécriture GUI, fusion, release, incohérences en réserve (Safe-TCL apps vide, grammaire segments numériques) sauf blocage rapporté avant correction.

Rapport final attendu : architecture du plan et de sa revalidation, différentiel complet divergences incluses, différentiel réel S24+, tests indépendants, compteurs avant/après, CI, mesures par cible, limites restantes, recommandation argumentée pour ou contre l'étape 6 sauvegarde/restauration, sans la commencer. Le Go étape 6 appartient à Rom.
```
