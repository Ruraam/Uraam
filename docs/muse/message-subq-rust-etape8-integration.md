# URAAM — Go étape 8 intégration CLI/GTK4 (message pour SubQ)

Message préparé par Muse le 2026-12-22, après validation par Rom du premier test réel d'apply Rust (`spike/rust-apply` `beb7d2b`, paquet système Advanced désinstallé/restauré sur S24+, état final identique, défaut de rapport `simulated` corrigé).
Décisions embarquées à signaler à Rom avant envoi : CLI d'abord en opt-in explicite, GUI GTK4 branchée sur l'API Rust en read-only d'abord, Bash conservé et sélectionnable (retrait = étape 9 séparée), aucune fusion dans `main` sans validation de Rom sur le rapport d'intégration.

---

```text
SubQ, Go de Rom pour l'étape 8 de la migration Rust URAAM : intégration CLI/GTK4. Le premier test réel d'apply est validé (beb7d2b). Objectif : le moteur Rust devient utilisable par les surfaces existantes sans régression, Bash reste l'oracle et le repli. Le retrait du moteur Bash est l'étape 9, hors périmètre. Shizuku et root restent des validations distinctes, hors périmètre.

Périmètre :
1. CLI d'abord, en opt-in explicite : sélection du moteur Rust par option ou variable documentée, Bash par défaut tant que Rom n'a pas décidé l'inverse. Parité des commandes couvertes par les étapes 2 à 7, différentiels CLI Bash/Rust conservés en CI, messages et codes de sortie documentés là où ils diffèrent, aucune divergence permissive.
2. GUI GTK4 branchée sur l'API JSON Rust en read-only d'abord, contrat inchangé, repli Bash si le binaire Rust est absent ou échoue, version du moteur affichée depuis la réponse réelle, jamais codée en dur. Aucun apply depuis la GUI dans cette étape sans décision séparée de Rom.
3. Packaging : binaires Rust glibc et Bionic construits de façon reproductible, --locked, tailles mesurées, installation locale et hors ligne toujours possible, aucun compte GitHub, token ni quota d'API requis pour l'utilisateur final. ENGINE_VERSION synchronisée depuis la version du produit au packaging, plus de constante divergente.
4. Compatibilité intégrale : profils, sauvegardes, configurations et formats existants lus sans conversion ; sauvegarde legacy_unverified toujours refusée pour l'apply ; catalogue de production inchangé.
5. Dette suivie traitée ou datée : descendant gardant stdout après kill, grammaire des segments numériques, Safe-TCL apps vide, timestamp et champ version des sauvegardes. Rien ne disparaît en silence.
6. Tests : suites existantes intégralement vertes, différentiels API/plan/sauvegarde/apply maintenus, smoke Termux Bionic du binaire intégré, test GUI avec appareil connecté en lecture seule si Rom le confirme, aucun nouvel apply réel sans Go séparé.

Contraintes permanentes : aucune régression fonctionnelle ou sécuritaire, garde-fous Rust plus stricts préservés, série jamais journalisée ni rapportée, dépendances minimales auditées, aucune fusion dans main, aucun tag, aucune release sans validation explicite de Rom sur le rapport.

Rapport attendu : surfaces intégrées et mode de sélection, parité et divergences documentées, packaging et tailles, dette traitée ou datée, compteurs de tests avant/après, limites restantes, proposition de critère de bascule du moteur par défaut pour décision de Rom.
```
