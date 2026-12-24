# URAAM — lot de validation Rust : restauration native, traçabilité, transports (message pour SubQ)

Message préparé par Muse le 2026-12-22 à la demande de Rom, après validation du premier test réel d'apply (`spike/rust-apply` `beb7d2b`).
Cadre : GO pour poursuivre la validation, pas pour remplacer Bash en production ni fusionner. Le Go étape 8 préparé précédemment est suspendu au profit de ce lot : l'intégration CLI/GTK4 se prépare, elle ne s'entame pas.
Décisions embarquées : ordre des portes, restauration native d'abord en simulation puis test réel seulement après accord explicite séparé de Rom, APK dédiée + catalogue de test isolé comme voie préférée.

---

```text
SubQ, lot de validation du moteur Rust URAAM, suite du premier test réel d'apply validé dans son périmètre (beb7d2b). GO de Rom pour poursuivre la validation, pas pour remplacer Bash en production, pas de fusion, pas de tag, pas de release sans sa validation. Bash reste la référence tant que la parité fonctionnelle et sécuritaire complète n'est pas démontrée.

PORTE 0 — état figé. Branche, head, compteurs de tests avant, rapport original du premier test conservé sans réécriture. Aucun nouveau test mutant sur l'appareil de Rom sans son accord explicite séparé ; ce lot commence en simulation et en lecture seule.

1. RESTAURATION RUST NATIVE
- Prouver le cycle complet ACTIVE → UNINSTALLED_FOR_USER → ACTIVE intégralement exécuté par le moteur Rust : apply et restore natifs, pas de restauration manuelle ADB. La restauration manuelle du premier test prouve la réversibilité de l'état d'installation, pas le moteur Restore.
- D'abord en simulation et différentiel Bash/Rust, injections d'échec incluses ; le test réel du cycle complet exige l'accord explicite de Rom sur le protocole rempli.
- État final vérifié indépendamment : présence active et complète, version, chemin APK, état d'activation.
- Distinguer explicitement sauvegarde de l'état des paquets et sauvegarde des données applicatives, dans le code, les sorties et la documentation. Ne jamais promettre une récupération de données non démontrée.

2. TRAÇABILITÉ
- Valider la correction des indicateurs simulated et device_mutated : mutations réussies, refusées, partielles et incertaines couvertes par tests nommés, sur matériel réel en lecture seule ou simulation selon le cas, sans mutation non autorisée.
- Un état incertain n'est jamais rapporté comme une absence de mutation certaine.
- Rapport original du premier test conservé tel quel.

3. SÉCURITÉ
- Toutes les garanties maintenues : fail-closed, protection des paquets, revalidation sous verrou, identité appareil, sauvegarde vérifiée, confirmation explicite, journal durable, série jamais journalisée ni rapportée.
- Aucun assouplissement de politique pour faciliter un test. Voie préférée pour tout test réel futur : APK dédiée avec catalogue de test isolé, hash et révision distincte rapportés, catalogue et politique de production intacts, copie supprimée après test et suppression vérifiée.
- Aucun retry automatique après mutation incertaine.

4. TRANSPORTS
- Parité Shizuku et root avec ADB préparée par mocks et tests différentiels d'abord : mêmes variantes typées, mêmes refus, particularités et limites de permissions de chaque transport documentées.
- Aucun transport mutant activé en production sans validation réelle et autorisation séparée de Rom, transport par transport.

5. QUALITÉ ET PORTABILITÉ
- Toutes les suites existantes conservées avec compteurs avant/après, tests indépendants de l'oracle Bash ajoutés, clippy -D warnings, Cargo.lock maîtrisé et --locked, CI verte.
- Cibles maintenues : Linux x86_64, Linux ARM64, Android ARM64 Bionic dynamique, smoke Termux en lecture seule.
- Tailles de binaires et performances mesurées sans sacrifier les garanties ; aucun ratio revendiqué sans mesures comparables.

6. INTÉGRATION FUTURE — préparation seulement
- Étape 8 CLI/GTK4 préparée sans être entamée : compatibilité des contrats JSON, profils, sauvegardes et configurations vérifiée, sélection explicite et réversible du moteur Bash ou Rust conçue et documentée, critère de bascule proposé pour décision de Rom. Aucune surface modifiée dans ce lot.

CRITÈRES D'ACCEPTATION
- Cycle complet simulé et différentiel verts, protocole de test réel du cycle complet rempli et prêt à valider.
- Indicateurs de traçabilité corrects dans les quatre cas, tests nommés.
- Transports Shizuku/root en parité simulée documentée, aucun mutant réel.
- Compteurs, CI, clippy, cibles et tailles rapportés ; dette suivie traitée ou datée.
- Aucune fusion, aucun tag, aucune release, aucune mutation d'appareil non autorisée.

PORTES GO/NO-GO DE ROM
- Porte A : rapport de ce lot, avant tout test réel du cycle complet.
- Porte B : accord explicite pour le test réel restore natif, protocole rempli, APK dédiée et catalogue de test isolé de préférence.
- Porte C : validation réelle de chaque transport mutant, séparément.
- Porte D : démarrage effectif de l'étape 8, puis critère de bascule du moteur par défaut, puis étape 9 retrait de Bash. Chacune séparée.

Objectif inchangé : moteur Rust natif, autonome, léger, sécurisé et multiplateforme, capable à terme de remplacer intégralement Bash sans régression. Pas de raccourci, pas de régression silencieuse.
```
