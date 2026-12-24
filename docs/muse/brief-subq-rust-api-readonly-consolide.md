# URAAM — brief consolidé SubQ : étape Rust API JSON read-only

Brief autonome préparé par Muse le 2026-12-21, consolidant le spike, la preuve Bionic, l'étape API et les garde-fous complémentaires. Rien n'avait été envoyé à SubQ avant ce brief.

---

```text
SubQ, étape Rust URAAM : API JSON read-only, avec smoke Termux en porte d'entrée. Brief autonome, tout le contexte est dedans.

Contexte acquis :
- URAAM 5.3.0 publiée, lot d'audit A clôturé, aucun compte GitHub obligatoire pour l'utilisateur final.
- Spike Rust validé conditionnel : branche spike/rust-core, head 77e1cf5 sur main 54fe068, vérifiée sur GitHub. Noyau de politique typé (SafeRisk sans Unsafe/Unknown, SelectablePackage sans constructeur public, doctests compile_fail), validateur de profils hors ligne, différentiel 2 218 cas avec 0 divergence protection/risque/chargement et 168/169 verdicts validateur (seule divergence NaN, Rust restrictif et correct), binaire strippé 517 KiB ARM64 glibc / 557 KiB x86_64, une seule dépendance directe serde_json épinglée, 59 tests Rust + 2 doctests, suites existantes inchangées.
- Preuve Bionic largement levée : build NDK r28c aarch64-linux-android API 21, binaire dynamique réel (PT_INTERP linker64, 513 792 o strippé) exécuté sous qemu avec linker/libc Bionic d'image Android 24, variante statique exécutée nativement sur noyau Android, différentiels complets relancés sur binaire Bionic avec mêmes résultats, sorties des 31 profils identiques Python/glibc/Bionic. Limite restante : aucun run sur une vraie installation Termux.
- Exigences permanentes de Rom : aucune régression fonctionnelle ou sécuritaire, compatibilité intégrale profils/sauvegardes/configurations et formats, moteur Rust sans dépendance Python/Bash à l'exécution, Bionic et glibc distingués, Bash oracle de référence pendant toute la migration, aucune accélération revendiquée sans mesures réelles, dépendances Rust minimales et auditées, même dépôt et même historique.
- Trajectoire de référence, chaque étape avec Go/No-Go de Rom : 1 noyau de politique (validé), 2 API JSON read-only (cette étape), 3 transports simulés, 4 transports réels en lecture seule, 5 prévisualisation, 6 sauvegarde/restauration, 7 application des modifications, 8 intégration CLI/GUI, 9 retrait progressif du moteur Bash. Pas de réécriture GUI simultanée : le contrat JSON permet de remplacer le moteur sans perturber les utilisateurs. À terme, ce moteur pourra fonder une APK URAAM native avec intégration Shizuku, hors périmètre actuel. Six mois de migration maîtrisée valent mieux qu'une réécriture rapide qui détruit la confiance acquise.

Cadre strict de l'étape :
- Branche depuis spike/rust-core à 77e1cf5. Aucune fusion, aucun tag, aucune release sans validation de Rom. Aucun fichier du moteur Bash, de la GUI, des profils ou du catalogue modifié ; ajouts isolés uniquement.
- Read-only strict et par construction : aucune commande de l'API Rust ne peut muter l'appareil, les profils ou la configuration ; toute commande mutante de l'API actuelle est hors périmètre et refusée explicitement, pas ignorée en silence. Le binaire ne contient aucun chemin d'exécution permettant d'appeler ADB, Shizuku, su ou un processus externe : pas de std::process::Command ni équivalent, vérifié dans le code et rapporté. Le read-only est une propriété du binaire, pas seulement du contrat.
- Dépendances minimales et auditées : serde_json déjà justifiée, toute crate nouvelle justifiée individuellement (rôle, version épinglée, taille). Reproductibilité : version de Rust documentée, Cargo.lock versionné, compilation avec --locked pour toutes les cibles mesurées ; un build qui modifie le lockfile est un échec à rapporter.
- Compatibilité intégrale : contrat JSON, formats et codes de sortie inchangés pour les consommateurs actuels, GUI comprise.

Porte 0 — smoke Termux, avant tout code d'API :
- Exécute le binaire Bionic dynamique du spike (forme de distribution réelle, pas la variante statique de preuve) sur une vraie installation Termux : validation des 31 profils contre le catalogue bundlé, sortie identique au Python et au glibc, taille et temps mesurés sur place.
- Si l'exécution exige l'appareil de Rom, demande son accord explicite avant tout accès, lecture seule, aucune mutation. Si un environnement Termux fidèle est disponible sans son appareil, décris-le et ses limites.
- Si le smoke échoue : arrête-toi, rapporte l'échec exact avec logs, ne commence pas l'API. Un échec propre referme l'étape en connaissance de cause.

Étape 1 — contrat JSON gelé :
- Inventorie le contrat actuel de uraam-api.sh : commandes read-only, schémas de sortie, champs, types, bornes de taille, codes d'erreur et de sortie, comportements sur entrées malformées. Le contrat gelé est écrit dans le dépôt du spike et sert de référence au différentiel.
- Signale toute ambiguïté du contrat actuel (champ parfois absent, type variable, erreur non documentée) sans la corriger en silence : la parité se fait sur le contrat réel, les écarts se rapportent.

Étape 2 — implémentation Rust read-only :
- Réutilise le noyau de politique du spike ; aucune duplication des règles fail-closed hors du crate.
- Sources de données : fixtures et sorties simulées uniquement. Aucun ADB, Shizuku ou root réel ; le parsing d'inventaire déjà porté peut être réutilisé sur sorties fournies.
- Bornes et discipline d'affichage identiques à l'existant : limites de taille de sortie, validation stricte des champs rapportés (version moteur comprise, cf. amendement GUI 5.3.0), aucune injection markup ou caractère de contrôle.
- Entrées malveillantes couvertes : JSON surdimensionnés, imbrications excessives, UTF-8 invalide, tentatives de saturation mémoire (allocations bornées, refus propre avec code d'erreur du contrat, pas de crash ni d'OOM). Bornes documentées et comparées à celles de l'API Bash ; toute borne plus permissive côté Rust est une divergence à rapporter.

Étape 3 — différentiel et indépendance de l'oracle :
- Mêmes entrées et fixtures dans l'API Bash et l'API Rust, sorties comparées champ par champ après normalisation documentée (ordre des clés, formatage). Cas réels, fixtures adversariales et fuzz déterministe comme au spike.
- Toute divergence de verdict, de champ ou de code de sortie est rapportée avec analyse de quel côté a raison ; aucune divergence permissive acceptée, aucune alignée en silence.
- Le différentiel prouve la parité, pas la correction : complète-le par des tests de sécurité indépendants, écrits depuis les garanties attendues (fail-closed, refus des commandes mutantes, bornes, anti-injection, absence de chemin d'exécution externe) et non depuis les sorties de l'API Bash. Une erreur commune aux deux implémentations ne passe pas pour une réussite ; si un test indépendant contredit les deux, rapporte-le comme une découverte.
- Tests différentiels conservés dans la CI de la branche, sur les cibles réellement construites, pour empêcher toute divergence future ; si une cible ne peut pas tourner en CI, dis laquelle et ce qui la remplace.
- Suites existantes inchangées en nombre et vertes ; tests Rust ajoutés comptés ; clippy -D warnings propre.

Étape 4 — mesures et livraison :
- Tailles par cible réellement construite (glibc ARM64/x86_64, Bionic dynamique), temps de réponse des commandes read-only sur fixtures, méthode décrite, aucune accélération revendiquée sans mesures.
- Smoke Termux final du binaire API Bionic dynamique, mêmes exigences qu'en porte 0, avant toute recommandation de livraison.
- La GUI reste branchée sur l'API actuelle ; un branchement optionnel sur l'API Rust ne se fait que s'il est réversible, documenté et sans changement de comportement visible, sinon il attend une décision séparée de Rom.

Hors périmètre : transports réels, commandes mutantes, réécriture GUI, fusion, release. Les trois incohérences découvertes au spike (profil Safe-TCL apps vide accepté par le validateur mais refusé par le moteur, 4 clés catalogue mono-segment, divergence de grammaire API/moteur) restent en réserve sauf si le contrat gelé les rend bloquantes, auquel cas rapporte avant de corriger.

Rapport final attendu : résultat du smoke porte 0, contrat gelé et ses ambiguïtés, architecture et preuve d'absence de chemin d'exécution externe, différentiel complet divergences incluses, tests de sécurité indépendants et leurs découvertes éventuelles, compteurs avant/après, mesures par cible avec distinction Bionic/glibc, limites restantes, et recommandation argumentée pour ou contre l'étape 3 (transports simulés), sans la commencer. Aucune fusion sans validation de Rom.
```
