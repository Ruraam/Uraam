# URAAM — fusions du lot d'audit A

Message préparé par Muse le 2026-12-21 après vérification GitHub du rapport de SubQ.
PR vérifiées ouvertes, CI verte, empilement cumulatif depuis `main` à `43a5763` :
#18 A1 `8e7ccd3`, #19 A2 `dec5b93`, #20 A3 `ab1ae73`, #21 A4 `0de03f7`, #22 A5 `07f82b3`, #23 A6 `38a8260`.
Aucune fusion sans validation explicite de Rom.

---

```text
SubQ, lot d'audit A URAAM validé pour fusion, dans l'ordre #18 -> #19 -> #20 -> #21 -> #22 -> #23.

Les six branches partent de la même base main à 43a5763 et sont cumulatives. Fusion une par une : après chaque fusion, mets la branche suivante à jour sur le nouveau main, résous les conflits sans perdre aucun test ni aucun correctif, relance les suites concernées et attends la CI verte avant de fusionner la suivante. Si un compteur de tests baisse, si un conflit touche la logique de sécurité (catalogue, provenance, sélection, timeouts) ou si la CI échoue pour une raison non transitoire, arrête-toi et rapporte avant de continuer.

Points d'attention connus :
- A3 : la release v5.2.0 actuelle ne contient ni bundle source ni SHA256SUMS ; les mises à jour standalone échouent donc fermées jusqu'à la prochaine release. Ne publie aucune release toi-même : Rom décidera de la publication et de son numéro de version. Prépare seulement, dans ton rapport, la liste exacte des assets que la prochaine release devra contenir pour que A1/A2/A3 fonctionnent de bout en bout.
- A4 : le nettoyage conservateur des profils (76 entrées non conformes retirées dans six profils Safe-*, doublons, métadonnées manquantes, JSON invalide) est accepté tel quel ; aucun profil ajouté, aucune entrée réintroduite.
- A6 : macOS « best effort » accepté ; les réglages GitHub du dépôt (template, homepage) restent à Rom, ne les modifie pas.
- Les PR #6 et #16 restent hors périmètre : ne les touche pas.

Rapport final attendu : main final, ordre et commits de fusion, CI verte à chaque étape, compteurs de tests finaux par suite, branches du lot supprimées ou non, et la liste des assets de release requis ci-dessus. Aucune validation sur appareil réel ne doit être prétendue : elle appartient à Rom après publication.
```
