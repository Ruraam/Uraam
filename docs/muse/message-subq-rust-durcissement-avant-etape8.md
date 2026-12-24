# URAAM — durcissement avant étape 8 (message pour SubQ)

Message préparé par Muse le 2026-12-22 après audit indépendant du complément de validation (`spike/rust-apply` `65f6b5c`, code lu).
Constats d'audit : feature `simulation` active par défaut dans `Cargo.toml` ; catalogue chargé depuis un chemin libre `--catalogue` avec manifeste adjacent, révision lue comme métadonnée jamais vérifiée, repli `unknown` accepté — substitution silencieuse possible ; différentiel API passé de 131 à 128 cas sans justification au rapport.

---

```text
SubQ, durcissement du moteur Rust URAAM avant l'étape 8, qui reste suspendue. Bash reste la référence de production. Aucune nouvelle mutation réelle, aucune fusion, aucun tag, aucune release sans accord explicite de Rom. Conserver les preuves et tests existants, et la distinction entre résistance à SIGKILL démontrée et durabilité lors d'une véritable coupure électrique non démontrée.

1. PR Bash séparée, prioritaire : corriger le défaut de verrouillage de uraam_restore(). Verrou commun à toutes les opérations mutantes Bash, refus tant qu'un journal est started/uncertain, tests de concurrence apply/restore, CI verte. Fusion seulement après validation de Rom. C'est un défaut du moteur en production, il ne se corrige pas dans la branche Rust.
2. Mêmes garanties au futur moteur de restauration Rust : verrou commun apply/restore, refus sur journal incertain, réconciliation identité + état réel, historique préservé. Cycle natif ACTIVE → UNINSTALLED_FOR_USER → ACTIVE vérifié d'abord en simulation et différentiel, injections d'échec incluses ; test réel seulement après accord explicite de Rom sur protocole rempli, APK dédiée et catalogue de test isolé de préférence.
3. Simulation opt-in : retirer simulation des features par défaut, un build standard est un build de production. Fixtures et transport scripté inatteignables sans opt-in explicite, CI vérifiant les deux configurations, scans source maintenus.
4. Catalogue de production non substituable silencieusement : aujourd'hui --catalogue accepte un chemin libre, la révision du manifeste adjacent est une métadonnée jamais vérifiée et le repli unknown est accepté. Exiger une approbation explicite et traçable de tout catalogue non épinglé : hash du catalogue rapporté et journalisé, révision distincte nommée, refus par défaut en build de production sauf opt-in explicite borné. Le catalogue de test reste possible, jamais silencieux.
5. Justifier le passage de 131 à 128 cas différentiels API : quels cas, pourquoi, preuve d'absence de perte de couverture, ou restauration des cas. Aucune couverture ne disparaît sans justification nommée.
6. Revalider le dernier binaire Bionic sur le S24+ de Rom lorsque ADB sera de nouveau disponible : smoke lecture seule, transfert éphémère divulgué et supprimé, sorties comparées à glibc. Aucune mutation.
7. Traçabilité maintenue : simulated et device_mutated corrects dans les cas réussi, refusé, partiel et incertain ; un incertain jamais rapporté comme absence certaine de mutation ; rapport original du premier test conservé sans réécriture.

Rapport attendu : PR Bash proposée avec tests, garanties restore Rust simulées, simulation opt-in prouvée en CI, politique catalogue implémentée et testée, justification des 128 cas, smoke Bionic ou état ADB, compteurs avant/après, limites restantes. Étape 8 toujours suspendue à la décision de Rom.
```
