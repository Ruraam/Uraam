# URAAM — Étape 9, feuille de route vers 6.0.0

Préparée le 2026-12-23 à partir du découpage validé par Rom le 2026-12-22
(9A → 9H, une porte Go/No-Go par lot). Le découpage, les contraintes et le
critère final sont ceux de Rom ; les critères de sortie détaillés ci-dessous
sont une proposition de Muse, à valider lot par lot avant transmission à SubQ.
Rien de ce document n'a été transmis.

État de départ : URAAM 5.4.0 hybride publié, `main` `96c6b02`, tag `v5.4.0`,
Bash moteur par défaut, Rust expérimental en opt-in réversible, GTK4 Rust en
lecture seule, Shizuku/root via Bash. Fonctionne depuis DebAI-Launcher
(confirmé par Rom).

## Critère final (posé par Rom)

L'autonomie fonctionnelle du moteur Rust, pas simplement la suppression des
fichiers Bash. Traduction proposée, vérifiable en 9G : sur une installation
propre, sans invoquer Bash, Python ni jq à l'exécution, un utilisateur peut
accomplir tout le parcours URAAM — connexion (ADB filaire/sans fil, Shizuku,
root), inventaire, prévisualisation, debloat avec confirmations, sauvegarde,
restauration, installation APK, profils — avec les mêmes protections
(fail-closed, politique guaranteed/conditional/unavailable, protections UAD
prioritaires, journal, aucun retry après mutation incertaine) et les mêmes
contrats externes (API JSON, codes de sortie) que la 5.4.0, sauf écarts
documentés et validés.

## Contraintes permanentes (toutes les étapes)

- Aucune régression fonctionnelle ou sécuritaire ; divergence permissive
  interdite sans décision explicite de Rom.
- Bash reste l'oracle de référence tant que la parité n'est pas démontrée.
- Dépendances minimales et auditées, `--locked`, aucune dépendance lourde
  sans justification écrite.
- Aucune mutation réelle sans accord explicite de Rom, au moment de
  l'opération ; confirmations distinctes par opération.
- Une porte Go/No-Go par lot ; aucune fusion, aucun tag, aucune release
  sans validation de Rom sur le rapport du lot.
- Preuves étiquetées simulé / CI / matériel, jamais confondues ; performances
  mesurées à périmètre identique.
- Aucun compte GitHub obligatoire pour l'utilisateur final ; chemin local et
  hors ligne toujours possible.
- Ne pas disperser SubQ : un lot à la fois.

## 9A — Audit de parité complète (validé, en cours d'envoi)

Lecture seule, aucun code produit. Inventaire depuis le code (fichier/fonction
pour chaque ligne), pas depuis la documentation : fonctionnalités Bash,
interactif CLI (menus, confirmations, annulations, interruptions),
dépendances d'exécution (Bash, Python, jq, coreutils) et lesquelles
disparaîtront réellement, contrats externes (Debup, DebAI-Launcher, scripts
utilisateurs), état Rust de chaque fonctionnalité avec preuve étiquetée,
défauts historiques Bash distingués des régressions Rust, bloquants 6.0.0
séparés des facultatifs, stratégie de maintenance 5.x proposée, plan chiffré
9B → 9H.
Sortie : tableau de parité complet + écarts classés et priorisés.
Grille de lecture figée : `workspace/proactivity/uraam-etape9a-grille-lecture-2026-12-22.md`.

## 9B — Transports natifs Shizuku/rish et root

Objectif : les trois transports (ADB filaire/sans fil, Shizuku, root)
exécutés par le moteur Rust, chacun qualifié séparément.
À définir dans le lot : ce que « natif » veut dire exactement pour chaque
transport (sous-processus adb/rish/su borné en liste blanche typée, comme
`DeviceCommand` pour ADB, ou protocole direct) — le mot ne doit pas masquer
un simple déplacement du shell.
Séquence : mocks et différentiels contre Bash d'abord, puis validation
matérielle séparée de chaque transport, lecture seule puis mutation sur
paquet réversible avec accord de Rom à chaque opération.
Sortie : parité de comportement et d'erreurs par transport, aucun transport
mutant activé sans sa propre validation réelle.

## 9C — Sauvegarde et restauration (issue #29, journaux)

Objectif : sauvegarde/restauration des APK utilisateur, split APKs compris,
sans jamais confondre sauvegarde APK et données applicatives.
Points durs : intégrité et identité des APK sauvegardés, compatibilité
(version, architecture, splits), espace de stockage borné et dit, restauration
refusée proprement si l'APK ne correspond plus ; sauvegarde portant le hash
du catalogue ; unification ou migration sécurisée des journaux Bash/Rust
(aucune réconciliation destructive : un journal incompatible reste une preuve,
il se réconcilie par son moteur écrivain ou s'archive, il ne s'efface pas).
Sortie : cycle sauvegarde → debloat → restauration démontré sur matériel,
splits compris, échecs nommés et bloquants.

## 9D — CLI Rust complète

Objectif : toutes les commandes et fonctions Bash restantes portées,
interactif compris, zéro recours au moteur Bash à l'exécution.
Points durs : parité des erreurs, codes de sortie et messages (contrats
externes), profils/configurations/sauvegardes existants préservés et relus,
interruptions (Ctrl-C) sans état incertain non journalisé.
Sortie : différentiels CLI complets verts, inventaire 9A soldé ligne par
ligne ou écart validé par Rom.

## 9E — GTK4 complète sur moteur Rust

Objectif : debloat, prévisualisation, installation APK, sauvegardes et
restauration dans la GUI, exclusivement via le moteur Rust, interface
actuelle préservée, adaptation smartphone/tablette/PC, aucun blocage du
thread graphique.
Décision de Rom à prendre avant ce lot : les mutations GUI exigent-elles les
mêmes confirmations renforcées que la CLI (APPLY N / APPLY N CONDITIONAL),
et sous quelle forme ?
Sortie : parcours GUI complet validé sur appareil réel, déconnexions et
reconnexions testées, aucun apply sans confirmation équivalente à la CLI.

## 9F — Distribution native

Objectif : Linux x86_64 et ARM64 glibc, Android ARM64 Bionic et Termux ;
étude de faisabilité ARMv7 et Android x86_64 (décision après mesure, pas
d'annonce avant) ; installation hors ligne, binaires strippés, intégrité
vérifiée, compatibilité Debup et DebAI-Launcher.
Points durs : tailles finales par architecture, provenance des binaires,
checksums présentés comme intégrité, jamais comme reproductibilité.
Sortie : artefacts de chaque cible construits par le workflow officiel,
installés et testés depuis les artefacts finaux.

## 9G — Qualification et bascule

Objectif : parité fonctionnelle et sécuritaire démontrée, pas déclarée.
Différentiels et tests indépendants, mesures performances/mémoire/taille à
périmètre identique, validation matérielle des fonctionnalités, migration
depuis 5.4.0 et rollback testés, dernière version Bash stable conservée et
accessible.
Test d'autonomie proposé : le parcours complet du critère final, sur
installation propre, sans Bash/Python/jq invoqués à l'exécution, preuve par
trace d'exécution et pas par affirmation.
Sortie : rapport Go/No-Go argumenté pour 6.0.0. La bascule reste la décision
de Rom, distincte de la validation du rapport.

## 9H — URAAM 6.0.0

Retrait du moteur Bash de la distribution principale, Rust moteur unique,
documentation, changelog, packaging, release. Maintenance de la branche 5.x
selon la stratégie arrêtée en 9A/9G (correctifs de sécurité, durée,
communication aux utilisateurs).
Sortie : release 6.0.0 publiée après validation finale de Rom, artefacts
vérifiés depuis les fichiers publiés, comme pour la 5.4.0.

## Séquence et dépendances

9A d'abord, il conditionne le périmètre réel de tout le reste. 9B et 9C sont
les deux chantiers à risque matériel : ils précèdent 9D/9E, qui consomment
transports et sauvegarde. 9F peut avancer en parallèle de 9E côté packaging,
mais un seul lot actif à la fois pour SubQ. 9G ne commence que lorsque
9B → 9F sont validés ; 9H est une publication, pas un lot de développement.

## Décisions de Rom en attente (pas avant leur lot)

- 9E : forme des confirmations de mutation dans la GUI.
- 9F : ARMv7 et Android x86_64, après étude de faisabilité chiffrée.
- 9G/9H : durée et périmètre de maintenance de la branche 5.x Bash.
- Chaque lot : Go/No-Go sur rapport, fusion, et toute mutation réelle.
