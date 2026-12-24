# URAAM — étape Rust API JSON read-only, smoke Termux en porte d'entrée

Message préparé par Muse le 2026-12-21. Décision de Rom : préparer l'étape API read-only après spike vert conditionnel et preuve Bionic largement levée (branche `spike/rust-core` head `77e1cf5` vérifiée sur GitHub).
Réserve de livraison actée : aucun run sur vraie installation Termux à ce jour ; le smoke Termux est une porte d'entrée, pas une formalité de fin.

---

```text
SubQ, étape Rust URAAM : API JSON read-only. Périmètre étroit et conditionnel, dans la continuité du spike : le noyau de politique typé et la parité différentielle justifient l'étape, pas la vitesse. Bash reste l'oracle, la GUI ne change pas, aucun transport réel, aucune mutation, pas de migration du moteur.

Cadre strict :
- Branche depuis spike/rust-core à 77e1cf5. Aucune fusion, aucun tag, aucune release sans validation de Rom. Aucun fichier du moteur Bash, de la GUI, des profils ou du catalogue modifié ; ajouts isolés uniquement.
- Read-only strict : aucune commande de l'API Rust ne doit pouvoir muter l'appareil, les profils ou la configuration. Toute commande mutante de l'API actuelle est hors périmètre et doit être refusée explicitement par l'implémentation Rust, pas ignorée en silence.
- Dépendances minimales et auditées comme au spike : serde_json déjà justifiée, toute crate nouvelle justifiée individuellement. Le code Rust ne dépend ni de Python ni de Bash à l'exécution, hors oracle de test différentiel.
- Compatibilité intégrale : contrat JSON, formats et codes de sortie existants inchangés pour les consommateurs actuels, GUI comprise.

Porte 0 — smoke Termux, avant tout code d'API :
- Exécute le binaire Bionic dynamique du spike (forme de distribution réelle, pas la variante statique de preuve) sur une vraie installation Termux : validation des 31 profils contre le catalogue bundlé, sortie identique au Python et au glibc, taille et temps mesurés sur place.
- Si l'exécution exige l'appareil de Rom, demande son accord explicite avant tout accès, lecture seule, aucune mutation. Si un environnement Termux fidèle est disponible sans son appareil, décris-le et ses limites.
- Si le smoke échoue : arrête-toi, rapporte l'échec exact avec logs, ne commence pas l'API. Un échec propre referme l'étape en connaissance de cause.

Étape 1 — contrat JSON gelé :
- Inventorie le contrat actuel de uraam-api.sh : commandes read-only, schémas de sortie, champs, types, bornes de taille, codes d'erreur et de sortie, comportements sur entrées malformées. Le contrat gelé est écrit dans le dépôt du spike et sert de référence au différentiel.
- Signale toute ambiguïté du contrat actuel (champ parfois absent, type variable, erreur non documentée) sans la corriger en silence : la parité se fait sur le contrat réel, les écarts se rapportent.

Étape 2 — implémentation Rust read-only :
- Réutilise le noyau de politique du spike ; aucune duplication des règles fail-closed hors du crate.
- Sources de données : fixtures et sorties simulées uniquement dans cette étape. Aucun ADB, Shizuku ou root réel ; le parsing d'inventaire déjà porté peut être réutilisé sur sorties fournies.
- Bornes et discipline d'affichage identiques à l'existant : limites de taille de sortie, validation stricte des champs rapportés (version moteur comprise, cf. amendement GUI 5.3.0), aucune injection markup ou caractère de contrôle.

Étape 3 — différentiel de sorties :
- Mêmes entrées et fixtures dans l'API Bash et l'API Rust, sorties comparées champ par champ après normalisation documentée (ordre des clés, formatage). Cas réels, fixtures adversariales et fuzz déterministe comme au spike.
- Toute divergence de verdict, de champ ou de code de sortie est rapportée avec analyse de quel côté a raison ; aucune divergence permissive acceptée, aucune alignée en silence.
- Suites existantes inchangées en nombre et vertes ; tests Rust ajoutés comptés ; clippy -D warnings propre.

Étape 4 — mesures et livraison :
- Tailles par cible réellement construite (glibc ARM64/x86_64, Bionic dynamique), temps de réponse des commandes read-only sur fixtures, méthode décrite, aucune accélération revendiquée sans mesures.
- Smoke Termux final du binaire API Bionic dynamique, mêmes exigences qu'en porte 0, avant toute recommandation de livraison.
- La GUI reste branchée sur l'API actuelle ; un branchement optionnel sur l'API Rust ne se fait que s'il est réversible, documenté et sans changement de comportement visible, sinon il attend une décision séparée de Rom.

Rapport final attendu : résultat du smoke porte 0, contrat gelé et ses ambiguïtés, architecture, différentiel complet divergences incluses, compteurs avant/après, mesures par cible, limites restantes, et recommandation argumentée pour ou contre l'étape suivante (transports mockés puis réels), sans la commencer. Les trois incohérences en réserve (Safe-TCL apps vide, clés mono-segment, grammaire API/moteur) restent hors périmètre sauf si le contrat gelé les rend bloquantes, auquel cas rapporte avant de corriger. Aucune fusion sans validation de Rom.
```
