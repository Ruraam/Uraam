# URAAM — Go étape 6 Rust : sauvegarde et restauration, dry-run d'abord

Message préparé par Muse le 2026-12-22, après étape 5 prévisualisation verte (`spike/rust-preview` `ff9abde`) et choix de Rom : dry-run et sauvegarde en lecture seule d'abord.
Décisions embarquées : aucune restauration réelle sur appareil dans cette étape, aucune mutation d'appareil, `DeviceCommand` non élargi, Shizuku/root réels hors périmètre.

---

```text
SubQ, Go de Rom pour l'étape 6 de la migration Rust URAAM : sauvegarde et restauration, en commençant par le dry-run et la sauvegarde en lecture seule. État de départ : étape 5 close, plan fail-closed par les types et revalidation périmée prouvés, différentiel de plan 26/26 et réel S24+ identique, branche spike/rust-preview à ff9abde, CI verte.

Cadre strict, inchangé : aucune fusion, aucun tag, aucune release sans validation de Rom, GUI inchangée, dépendances minimales auditées, --locked, Bash oracle, différentiels conservés en CI, tests de sécurité indépendants de l'oracle, aucune accélération revendiquée sans mesures comparables, transport distingué du calcul.

Périmètre borné par Rom : cette étape ne restaure rien sur un appareil réel et ne mute aucun appareil. DeviceCommand n'est pas élargi au-delà des commandes de lecture ; toute demande d'élargissement s'arrête et se rapporte à Rom. Shizuku et root réels restent hors périmètre et déclarés simulés ; leur sort se tranche avant toute action privilégiée.

Volet A — sauvegarde en lecture seule :
- Le moteur Rust produit une sauvegarde depuis l'inventaire et les métadonnées lus en read-only, au format compatible avec les sauvegardes du moteur Bash actuel : une sauvegarde produite par Rust est relue par Bash, une sauvegarde produite par Bash est relue par Rust, prouvé par différentiel dans les deux sens. Toute incompatibilité de format est rapportée, pas contournée par un nouveau format silencieux.
- La sauvegarde porte identité d'appareil, empreinte d'inventaire, révision de catalogue, horodatage et intégrité vérifiable (hash du contenu) ; une sauvegarde altérée, tronquée ou d'une autre identité est refusée proprement à la relecture, jamais partiellement acceptée.
- Écriture locale atomique : fichier temporaire puis renommage, permissions restrictives, aucun écrasement silencieux d'une sauvegarde existante. L'écriture est côté hôte uniquement ; l'appareil n'est jamais écrit.
- Limites honnêtes documentées comme dans le produit actuel : restauration limitée à pm install-existing --user 0, pas une sauvegarde complète des données ; la sauvegarde Rust ne promet rien de plus que Bash.

Volet B — restauration en dry-run et simulée :
- Dry-run de restauration : depuis une sauvegarde et un inventaire courant, le moteur Rust calcule le plan de restauration exact (paquets à réinstaller, déjà présents, absents du catalogue, protégés, refusés avec raisons nommées), sans l'exécuter. Parité différentielle contre le comportement Bash sur fixtures et cas adversariaux ; aucune divergence permissive.
- Revalidation exigée avant tout plan de restauration : identité d'appareil et inventaire courants comparés à la sauvegarde ; écart = plan refusé ou marqué périmé avec raisons nommées, jamais réutilisable en silence.
- Restauration simulée uniquement : transport simulé scripté, échecs injectables (timeout, code non nul, identité changeante en cours de séquence, sortie tronquée) ; le moteur doit s'arrêter proprement, rapporter l'état exact paquet par paquet, sans retry automatique, dans l'esprit du journal et de la réconciliation manuelle du moteur actuel. Aucun appel réel de réinstallation.
- Tests de sécurité indépendants : sauvegarde forgée nommant un paquet protégé, Unsafe, inconnu ou mono-segment ne produit jamais d'action sur ce paquet ; sauvegarde d'un autre appareil refusée ; hash altéré refusé ; transport simulé contradictoire ne produit jamais un plan plus permissif.
- Différentiel réel conservé : sur le S24+ de Rom, avec son accord explicite, lecture seule, sauvegarde Rust produite depuis l'inventaire réel et relue par Bash, dry-run de restauration comparé, numéro de série rédigé des rapports, transfert éphémère Termux divulgué et supprimé. Aucune restauration réelle, aucune mutation.
- Mesures : tailles par cible, temps de sauvegarde et de dry-run avec transport distingué, méthode décrite.

Exigences complémentaires de Rom :
- Séparation stricte en trois temps : sauvegarde, simulation de restauration, restauration effective. Cette étape couvre les deux premiers uniquement ; la restauration effective exige une autorisation explicite séparée de Rom, elle n'est pas implicite dans ce Go.
- Garde-fous Rust plus stricts que Bash préservés quand ils améliorent la sécurité (catalogue vide refusé, identité vérifiée) : ne pas les aligner vers le bas pour la parité ; les documenter comme divergences assumées dans le sens restrictif.
- Confidentialité : plans et sauvegardes contiennent identité d'appareil et inventaire ; permissions restrictives, numéro de série jamais journalisé ni rapporté, aucun envoi réseau, aucune donnée d'appareil dans les fixtures commitées au-delà de l'anonymisé déjà en place.
- Investigation Shizuku et root, sans autorisation d'opérations privilégiées : documenter ce qu'un vrai chemin rish/su exigerait (privilège, surface, preuves possibles sans mutation), sans l'implémenter ni l'exécuter sur l'appareil. La décision appartient à Rom après ce rapport.
- Compatibilité préservée : glibc et Bionic, API JSON existante et GUI GTK4 inchangées, dépendances Rust minimales, taille des binaires mesurée par cible.
- Dette suivie explicitement, pas oubliée : processus descendants gardant stdout après kill, synchronisation ENGINE_VERSION/URAAM_VERSION, incohérences de grammaire restantes (segments numériques, Safe-TCL apps vide) listées dans le rapport avec état et étape de traitement envisagée, sans les corriger hors périmètre.
- Objectif : un moteur plus robuste, plus sûr et plus maintenable que l'implémentation Bash, sans aucune régression fonctionnelle.

Hors périmètre : restauration réelle, apply (étape 7), transports privilégiés réels, réécriture GUI, fusion, release, incohérences en réserve sauf blocage rapporté avant correction.

Rapport final attendu : format de sauvegarde et compatibilité croisée prouvée, intégrité et refus, dry-run et restauration simulée avec échecs injectés, différentiel complet et réel S24+, tests indépendants, compteurs avant/après, CI, mesures par cible, limites restantes, et recommandation argumentée pour ou contre l'étape 7 application des modifications, en nommant précisément ce qu'elle exigerait (élargissement DeviceCommand, confirmation APPLY N, journal, revalidation après verrou) sans la commencer. Le Go étape 7 appartient à Rom.
```

