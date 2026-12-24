# URAAM — Go étape 7 Rust : application des modifications, simulation d'abord

Message préparé par Muse le 2026-12-22, après étape 6 sauvegarde/dry-run verte (`spike/rust-backup` `ab8531c`).
Décisions embarquées : élargissement `DeviceCommand` limité à la commande mutante du moteur actuel, simulation complète d'abord, aucun apply réel sur appareil dans cette étape sans Go séparé de Rom après rapport.

---

```text
SubQ, Go de Rom pour l'étape 7 de la migration Rust URAAM : application des modifications, simulation d'abord. État de départ : étape 6 close, sauvegarde compatible croisée et dry-run fail-closed prouvés, legacy_unverified nommé, branche spike/rust-backup à ab8531c, CI verte.

Cadre strict, inchangé : aucune fusion, aucun tag, aucune release sans validation de Rom, GUI inchangée, dépendances minimales auditées, --locked, Bash oracle, différentiels conservés en CI, tests de sécurité indépendants de l'oracle, garde-fous Rust plus stricts préservés, confidentialité des identifiants, aucune accélération revendiquée sans mesures comparables.

Périmètre borné par Rom : simulation complète d'abord. Aucun apply réel sur un appareil, aucune mutation d'appareil dans cette étape. Un test appareil encadré pourra être proposé dans le rapport, il ne s'exécute qu'après Go séparé de Rom. Shizuku et root réels toujours hors périmètre.

Élargissement DeviceCommand, en revue explicite :
- Une seule commande mutante ajoutée, celle du moteur actuel pour l'opération planifiée, typée : elle ne prend qu'un SelectablePackage déjà validé par le plan, jamais une chaîne libre, jamais un Shell(String). Aucune autre variante mutante ; tout élargissement supplémentaire s'arrête et se rapporte à Rom.
- Le scan source prouve que le module transport reste le seul à nommer une API de processus, et que la variante mutante n'est constructible que depuis un plan revalidé.

Chaîne d'apply simulée, parité avec les garanties du moteur Bash :
- Confirmation exacte APPLY N, N égal au nombre d'opérations du plan ; toute autre saisie annule sans effet.
- Verrou exclusif acquis avant toute opération ; revalidation identité d'appareil, inventaire, risque et protection après acquisition du verrou, pas seulement avant. Plan périmé ou identité changée = refus entier, aucune opération partielle silencieuse.
- Journal d'opération started/uncertain/cleared, écrit et synchronisé avant chaque commande destructive simulée, permissions 0600 ; récupération au démarrage : un journal uncertain bloque tout nouvel apply et exige une réconciliation manuelle explicite, dans l'esprit de RECONCILE du moteur actuel.
- Timeout ou déconnexion simulés = résultat incertain, arrêt immédiat, aucun retry automatique, rapport paquet par paquet de l'état exact : fait, incertain, non tenté.
- Échec d'une opération : comportement en parité avec Bash documenté cas par cas, jamais plus permissif.
- Sauvegarde préalable exigée : aucun apply simulé sans sauvegarde intègre et revalidée produite à l'étape 6 ; sauvegarde legacy_unverified refusée pour l'apply sans décision explicite de Rom rapportée comme telle.

Différentiel et tests :
- Même plan, même transport simulé scripté dans Bash et Rust : séquences d'opérations, journal, codes de sortie et rapports comparés. Échecs injectés : timeout, déconnexion, identité changeante après verrou, inventaire changé après verrou, journal préexistant uncertain, confirmation fausse, sauvegarde altérée.
- Tests de sécurité indépendants : aucun chemin ne produit une commande mutante sur un paquet protégé, Unsafe, inconnu ou mono-segment ; aucun apply sans APPLY N exact ; aucun apply sur plan périmé ; aucun second apply concurrent sous verrou.
- Différentiel réel en lecture seule conservé : plan et dry-run sur le S24+ de Rom avec son accord, aucune mutation, série rédigée, transfert éphémère divulgué et supprimé.
- Mesures : tailles par cible, temps de la chaîne simulée avec transport distingué.

Hors périmètre : apply réel, restauration réelle, transports privilégiés réels, intégration CLI/GUI (étape 8), fusion, release, dette suivie listée sans correction hors périmètre.

Rapport final attendu : élargissement DeviceCommand prouvé par scan et types, chaîne d'apply simulée complète avec journal et récupération démontrés, différentiel et échecs injectés, tests indépendants, compteurs, CI, mesures, limites, dette suivie mise à jour, et proposition précise de test appareil encadré (paquet réversible choisi, sauvegarde préalable, confirmation, critères d'arrêt, restauration de retour) sans l'exécuter. Le Go du test réel appartient à Rom.
```

## Addendum audit étape 6 intégré le 2026-12-22

Points d'audit Muse sur `ab8531c`, à traiter dans l'étape 7 avant tout apply, même simulé :

```text
Audit indépendant étape 6 par Muse, points à traiter dans l'étape 7 :
1. Politique de restauration à justifier explicitement : le code réutilise le risque de désinstallation (removal) pour décider de la restauration, et bloque protégés, Unsafe, inconnus et absents du catalogue. Or restaurer (install-existing user 0) n'a pas le même risque que désinstaller. Documente la justification par catégorie, ou propose une politique différenciée à Rom ; en attendant, le blocage par défaut reste, aucun assouplissement sans sa décision.
2. Intégrité n'est pas authenticité : le SHA-256 est dans le même document, recalculable par quiconque modifie la sauvegarde. Le nommer comme tel dans le code, les sorties et la documentation ; aucune formulation laissant croire à une signature. legacy_unverified reste le modèle.
3. Écriture atomique : ajouter la synchronisation du répertoire après renommage pour la durabilité, documenter que le no-overwrite ne vaut que pour les écrivains coopérants sous verrou consultatif, et le sort du fichier temporaire orphelin après interruption.
4. Dette : processus descendants gardant stdout et synchronisation ENGINE_VERSION/URAAM_VERSION traités ou suivis avec étape de résolution nommée, pas seulement listés.
5. Vérification de l'état réel après chaque opération simulée : relire l'inventaire via le transport et confirmer l'effet attendu paquet par paquet ; écart entre effet attendu et état relu = arrêt et journal uncertain, aucun retry.
```
