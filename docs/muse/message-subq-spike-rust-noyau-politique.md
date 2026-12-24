# URAAM — spike Rust : noyau de politique + validateur de profils

Message préparé par Muse le 2026-12-21, après avis concordant de ChatGPT transmis par Rom.
Décision de Rom : tester la conversion en Rust maintenant qu'URAAM est fiabilisé (lot A + 5.3.0), en spike borné précédé d'un inventaire succinct, pas en réécriture complète ni en longue étude.
Exigences intégrées : aucune régression fonctionnelle ou sécuritaire, compatibilité intégrale profils/sauvegardes/configurations, aucune dépendance Python/Bash pour le moteur Rust final, distinction Android/Bionic vs Linux/glibc, Bash conservé comme référence pendant toute la migration, aucune accélération revendiquée sans mesures réelles, dépendances Rust minimales et auditées, même dépôt et même historique (pas de second dépôt URAAM).

---

```text
SubQ, spike Rust URAAM : noyau de politique + validateur de profils. Objectif : prouver ou réfuter, mesures à l'appui, qu'un cœur Rust peut porter les garanties actuelles sans régression, avant toute décision de migration. Ce n'est pas une réécriture du moteur et ce n'est pas une release.

Cadre strict :
- Même dépôt, branche spike/rust-core depuis main actuel. Aucune fusion, aucun tag, aucune release sans validation de Rom.
- Bash reste l'oracle de référence pendant tout le spike : aucun comportement existant modifié, aucun fichier du moteur Bash touché hors ajouts isolés du spike.
- Aucun accès appareil, aucune mutation, aucun transport ADB/Shizuku/root dans ce spike. Politique pure et validation hors ligne uniquement.
- Aucune régression fonctionnelle ou sécuritaire acceptée ; compatibilité intégrale avec les profils, sauvegardes et configurations existants, formats inchangés.
- Le code Rust du spike ne dépend ni de Python ni de Bash à l'exécution.
- Dépendances Rust minimales et auditées : chaque crate ajoutée est justifiée dans le rapport (rôle, version épinglée, taille apportée) ; pas de dépendance pour ce que la std fait correctement.

Étape 0 — inventaire succinct, avant tout code :
- Modules actuels et tailles (moteur Bash, API, GUI Python, validateur, installeur, tests), frontières réelles entre politique de sécurité, catalogue, transports et interfaces.
- Cibles de build à distinguer explicitement : Linux x86_64 glibc, Linux ARM64 glibc (Debian), Android/Termux Bionic aarch64. Pour chacune : chaîne disponible, faisabilité CI, taille de binaire attendue. Si une cible est infaisable proprement, dis-le à cette étape plutôt qu'après le code.
- Rapport d'inventaire court, puis enchaîne le spike seulement si aucun bloqueur structurel n'apparaît ; sinon arrête-toi et rapporte.

Étape 1 — crate noyau de politique :
- Types explicites pour les états dangereux : niveaux de risque du catalogue (Recommended/Advanced/Expert/Unsafe), inconnu/non listé, protégé, sélectionnabilité. Un paquet Unsafe, inconnu ou protégé doit être non sélectionnable par construction de types ou par refus typé, pas par convention.
- Règles fail-closed actuelles portées fidèlement, y compris les cas limites du lot A.
- Chargement du catalogue UAD-NG bundlé (5 399 entrées, révision épinglée) et des profils existants, formats inchangés.

Étape 2 — validateur de profils hors ligne en Rust :
- Équivalent du validateur Python actuel : validation des 31 profils (dont 20 Safe) contre le catalogue bundlé, même regex d'identifiant que le runtime, mêmes refus.
- Tests différentiels obligatoires : mêmes entrées dans le validateur Python et le validateur Rust, verdicts identiques exigés, sur les profils réels et sur des fixtures adversariales (entrées non conformes type lot A4, doublons, métadonnées manquantes, JSON invalide, identifiants malformés, markup/caractères de contrôle). Toute divergence est un échec du spike à rapporter, pas un détail à aligner en silence : dis quel côté a raison et pourquoi.
- Suite de tests Rust native, compteurs rapportés ; les suites existantes Bash/Python restent vertes et inchangées en nombre.

Étape 3 — mesures honnêtes, aucune accélération revendiquée sans elles :
- Taille du binaire par cible construite, avec et sans strip, profil release documenté.
- Temps de validation des 31 profils, Rust contre Python, même machine, médiane de plusieurs runs, méthode décrite.
- Temps de compilation propre et incrémental, taille des dépendances.
- Comparaison de sobriété explicite : binaire Rust autonome contre script Bash/Python réutilisant l'existant. Si Rust coûte plus cher en taille pour ce périmètre, écris-le.

Rapport final attendu : inventaire, architecture du crate et ses types de politique, résultats différentiels complets (divergences incluses), compteurs de tests avant/après, mesures par cible avec distinction Bionic/glibc, dépendances justifiées, limites restantes, et recommandation argumentée pour ou contre l'étape suivante (API JSON read-only en Rust, GUI inchangée), sans la commencer. Aucune fusion sans validation de Rom.
```
