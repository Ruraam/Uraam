# URAAM — préparation restauration Rust réelle (message pour SubQ)

Message préparé par Muse le 2026-12-22 après verdict de Rom sur le durcissement (`c99cf84`, PR #27 en attente de sa validation de fusion).
Décision de Rom : GO pour préparer la restauration Rust réelle, étape 8 encore suspendue, aucune mutation réelle sans accord explicite sur protocole rempli.

---

```text
SubQ, GO de Rom pour préparer la restauration Rust réelle URAAM. Préparer, pas exécuter : aucune mutation réelle sans son accord explicite sur le protocole rempli. Étape 8 suspendue, Bash référence de production, aucune fusion, aucun tag, aucune release sans validation. La PR #27 reste en attente de la décision de fusion de Rom, ne pas la fusionner de ta propre initiative.

Quatre points à traiter dans la préparation :
1. Transport réel de restauration Rust : variante typée unique Restore(RevalidatedOperation) ou équivalent, aucun Shell(String), scan source, refus par les transports simulés et réciproquement, mêmes garanties que l'apply (verrou commun, journal durable avant mutation, revalidation identité/inventaire/état sous verrou, confirmation explicite, vérification d'état précis après, uncertain bloquant, aucun retry). D'abord simulation et différentiel Bash/Rust, injections d'échec incluses.
2. Véritable binaire Bionic de production exécuté sur le S24+ de Rom : build standard sans simulation, smoke lecture seule, transfert éphémère divulgué et supprimé, sorties comparées à glibc, fixture refusée démontrée sur l'appareil.
3. Compatibilité des verrous Bash/Rust en coexistence : même fichier de verrou, exclusion mutuelle prouvée dans les deux sens (apply Bash pendant restore Rust simulé et réciproque, installeur inclus), journaux incompatibles refusés des deux côtés, comportement documenté quand les deux moteurs partagent le même répertoire d'état.
4. Catalogue non épinglé même approuvé : prouver par tests qu'il ne peut jamais neutraliser les protections fondamentales — paquets protégés, Unsafe, inconnus et mono-segment restent bloqués quelle que soit l'entrée du catalogue approuvé, politique de restauration par catégorie inchangée. L'approbation autorise une donnée, jamais un assouplissement du moteur.

Traçabilité enrichie : distinguer dans les rapports mutation confirmée, mutation potentielle et mutation incertaine, au lieu du seul booléen device_mutated. Un incertain n'est jamais une absence certaine ; un partiel nomme ce qui est confirmé et ce qui ne l'est pas. Rapport original du premier test conservé sans réécriture.

Protocole du test réel du cycle complet à remplir pour validation de Rom : APK dédiée et catalogue de test isolé approuvé par hash de préférence, sauvegarde fraîche vérifiée, plan d'une opération, confirmations explicites, états précis avant/après/final vérifiés indépendamment (version, chemin APK, activation), journal complet, critères d'arrêt, filet de retour, nettoyage vérifié. Distinguer sauvegarde de l'état des paquets et données applicatives, aucune promesse de récupération de données non démontrée.

Rapport attendu : transport restore préparé et testé en simulation, smoke Bionic production, coexistence des verrous prouvée, protections sous catalogue approuvé prouvées, traçabilité à trois états, protocole rempli prêt à valider, compteurs avant/après, limites restantes.
```
