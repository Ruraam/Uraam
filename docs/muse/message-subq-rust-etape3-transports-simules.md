# URAAM — Go étape 3 Rust : transports simulés + correction grammaire d'inventaire

Message préparé par Muse le 2026-12-21, après clôture de l'étape 2 (smoke Termux final vert, découverte `package:android`) et avis concordant de ChatGPT transmis par Rom.
Décision embarquée signalée à Rom : la correction de grammaire touche aussi le moteur/API Bash actuel, en PR séparée, car le défaut affecte URAAM 5.3.0 en production ; l'envoyer tel quel vaut validation de ce périmètre.

---

```text
SubQ, Go de Rom pour l'étape 3 de la migration Rust URAAM : transports simulés, avec correction de la grammaire d'inventaire découverte au smoke final. Étape 2 close : parité API démontrée sur S24+ réel, CI verte, x86_64 natif exécuté, différentiel Shizuku fait. Reste le défaut package:android, à corriger avant les transports réels de l'étape 4.

Cadre strict, inchangé : branche depuis spike/rust-api à 77c26c7, aucune fusion, aucun tag, aucune release sans validation de Rom, GUI inchangée, read-only strict, aucun transport réel, aucun accès appareil dans cette étape, dépendances minimales auditées, --locked, Bash oracle, différentiels conservés en CI, tests de sécurité indépendants de l'oracle, aucune accélération revendiquée sans mesures comparables.

Volet A — correction grammaire d'inventaire, dans les deux moteurs :
- Le défaut : l'inventaire réel du S24+ contient package:android, identifiant mono-segment refusé par la grammaire d'inventaire ; tout l'inventaire est rejeté, list-packages échoue en code 5 côté Rust comme côté Bash. Comportement existant d'URAAM 5.3.0, pas une régression du portage.
- Distingue explicitement trois choses : la validité d'un identifiant dans l'inventaire Android, l'autorisation de le sélectionner, l'autorisation de le modifier ou désinstaller. Le paquet système android doit être reconnu dans l'inventaire tout en restant protégé contre toute mutation.
- Comportement cible : les identifiants mono-segment présents dans l'inventaire réel sont acceptés à l'inventaire, classés protégés et non sélectionnables par construction (côté Rust, aucun chemin de types vers SelectablePackage ; côté Bash, protection équivalente prouvée par tests), et leur présence est signalée dans la sortie plutôt qu'avalée en silence. Aucun élargissement de la grammaire des profils : un profil ne peut toujours pas nommer un identifiant mono-segment.
- Fixture d'inventaire réelle anonymisée incluant package:android, plus cas adversariaux : mono-segment inconnu, mono-segment dans un profil, tentative de sélection d'un mono-segment, inventaire mixte valide et invalide. Différentiel Bash/Rust sur ces cas, verdicts identiques ou divergence rapportée avec analyse.
- Côté Bash, la correction part en PR séparée et identifiable, car elle touche le produit 5.3.0 en production ; tests de non-régression avant/après, compteurs rapportés. Aucune fusion sans validation de Rom. Si la correction Bash exige de toucher au-delà de la grammaire d'inventaire et de la protection, arrête-toi et rapporte avant d'élargir.

Volet B — transports simulés :
- Modélise les trois transports (ADB, Shizuku via rish, root via su) derrière une interface de transport explicite dans le crate, avec implémentations simulées uniquement : réponses scriptées, latences et échecs injectables (timeout, sortie tronquée, code de sortie non nul, appareil absent, identité d'appareil changeante).
- Aucun chemin d'exécution externe dans le binaire livré : pas de Command ni équivalent, comme à l'étape 2, vérifié et rapporté. Les transports réels sont l'étape 4, pas celle-ci.
- Les commandes read-only de l'API passent par cette interface simulée ; parité différentielle maintenue contre l'API Bash sur fixtures, y compris scénarios d'échec de transport. Toute divergence rapportée, aucune permissive acceptée.
- Tests de sécurité indépendants : un transport simulé malveillant ou défaillant (sortie énorme, UTF-8 invalide, identité incohérente, réponses contradictoires entre deux appels) ne doit jamais produire une sélection ou un verdict plus permissif ; fail-closed prouvé.
- Mesures : tailles par cible, temps sur fixtures simulées, méthode décrite. Les temps n'incluent aucune communication ADB réelle ; ne les présente pas comme des temps appareil.

Hors périmètre : transports réels, commandes mutantes, réécriture GUI, fusion, release, correction des deux autres incohérences en réserve (Safe-TCL apps vide, grammaire API/moteur sur segments commençant par un chiffre) sauf si le volet A les rend bloquantes, auquel cas rapporte avant de corriger.

Rapport final attendu : volet A avec comportement avant/après des deux moteurs, PR Bash séparée identifiée, différentiel grammaire ; volet B avec architecture de transport, scénarios simulés couverts, différentiel et tests indépendants ; compteurs avant/après, CI, mesures par cible, limites restantes, recommandation argumentée pour ou contre l'étape 4 transports réels en lecture seule, sans la commencer. Le Go étape 4 appartient à Rom.
```
