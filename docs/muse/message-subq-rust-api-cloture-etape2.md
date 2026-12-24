# URAAM — clôture étape 2 Rust API : conditions avant Go étape 3

Message préparé par Muse le 2026-12-21, après rapport d'étape API de SubQ et avis concordant de ChatGPT transmis par Rom (GO conditionnel).
Note de lecture Muse : les ratios de latence Bash/Rust sur fixtures (×540, ×172, ×83) incluent le chargement du moteur Bash et un processus hôte par commande dans le mock ; ce ne sont pas des gains revendicables sur appareil réel, où ADB dominera. Le gain logiciel réel se mesurera à l'étape transports.

---

```text
SubQ, étape 2 Rust API read-only lue : verte sur le code, ambre sur la livraison. Porte 0 satisfaite, y compris le transfert éphémère dans le TMPDIR privé de Termux puis supprimé : aucun état persistant modifié, ce n'est pas une mutation au sens du garde-fou. Parité 120/120, read-only par construction, tests indépendants et contrat gelé convainquent.

Avant tout Go étape 3, clôture de l'étape 2, cinq conditions :

1. Pousse la branche spike/rust-api telle quelle (commit 06526f1 sur spike/rust-core 77e1cf5) sur origin, sans rebase, sans PR, sans fusion. Muse doit pouvoir vérifier le code indépendamment. Si le head a bougé, dis-le avec la raison.
2. Fais tourner le workflow CI ajouté sur la branche et rapporte les runs : différentiels Bash/Rust et tests des deux crates verts en CI, cibles réellement construites nommées, Bionic sans émulateur dit comme tel si c'est le cas.
3. Refaïs le smoke Termux final du binaire API Bionic dynamique sur le S24+ de Rom quand l'appareil sera reconnecté, avec son accord explicite, lecture seule : trois commandes read-only, sorties identiques à glibc, taille et temps sur place. Le remplacement qemu actuel ne suffit pas pour la livraison.
4. Exécute réellement le binaire x86_64 glibc (construit mais non exécuté jusqu'ici) : différentiel API complet ou, au minimum, les trois commandes sur fixtures avec sorties identiques. Si aucun hôte x86_64 n'est disponible, dis-le et propose le remplaçant CI.
5. Couverture Shizuku et octets bruts : ajoute une couverture différentielle SHIZUKU si l'environnement le permet sans appareil, sinon documente précisément pourquoi et ce qui la remplacera à l'étape transports ; et verrouille par tests les limites sur octets bruts découvertes en chemin (NUL supprimés par Bash avant comptage, entrées non-UTF-8 refusées proprement, bornes exactes et dépassements).

Hors périmètre : étape 3 transports simulés non commencée, aucune fusion, aucune release, GUI inchangée, incohérences en réserve toujours en réserve.

Rapport de clôture attendu : branche poussée et head, runs CI, smoke Termux final avec sorties brutes, exécution x86_64, état Shizuku et octets bruts, limites restantes mises à jour, recommandation renouvelée pour l'étape 3. Le Go étape 3 appartient à Rom après ce rapport.
```
