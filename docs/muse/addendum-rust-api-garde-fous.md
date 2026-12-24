# URAAM — addendum garde-fous étape API Rust read-only

Addendum préparé par Muse le 2026-12-21, à partir des compléments de ChatGPT transmis par Rom. À coller à SubQ à la suite du message d'étape API, avant tout code.
Trajectoire de migration actée comme référence (chaque étape avec son Go/No-Go de Rom) : 1 noyau de politique (validé), 2 API JSON read-only, 3 transports simulés, 4 transports réels en lecture seule, 5 prévisualisation, 6 sauvegarde/restauration, 7 application des modifications, 8 intégration CLI/GUI, 9 retrait progressif du moteur Bash. Pas de réécriture GUI simultanée ; le contrat JSON est ce qui permet de remplacer le moteur sans perturber les utilisateurs. À terme, le moteur Rust pourra fonder une APK URAAM native avec intégration Shizuku, hors périmètre actuel.

---

```text
Addendum à l'étape API Rust read-only, garde-fous complémentaires, strictement dans le périmètre de l'étape. Ils précisent les acceptations existantes, ils n'ajoutent aucun sujet.

1. Contrôle des capacités : le binaire Rust de cette étape ne doit contenir aucun chemin d'exécution permettant d'appeler ADB, Shizuku, su ou un processus externe. Pas de std::process::Command, pas d'équivalent, vérifié dans le code et rapporté. Le read-only doit être une propriété du binaire, pas seulement du contrat.

2. Entrées malveillantes : le différentiel et les tests Rust couvrent les JSON surdimensionnés, les imbrications excessives, l'UTF-8 invalide et les tentatives de saturation mémoire (allocations bornées, refus propre avec code d'erreur du contrat, pas de crash ni d'OOM). Les bornes choisies sont documentées et comparées à celles de l'API Bash actuelle ; toute borne plus permissive côté Rust est une divergence à rapporter.

3. Reproductibilité : version de Rust documentée dans le rapport, Cargo.lock versionné, compilation avec --locked pour toutes les cibles mesurées. Un build qui modifie le lockfile est un échec à rapporter.

4. CI multiplateforme : les tests différentiels Bash/Rust sont conservés dans la CI de la branche pour empêcher toute divergence future, sur les cibles réellement construites. Si une cible ne peut pas tourner en CI, dis laquelle et ce qui la remplace.

5. Indépendance de l'oracle : le différentiel prouve la parité, pas la correction. Complète-le par des tests de sécurité indépendants, écrits depuis les garanties attendues (fail-closed, refus des commandes mutantes, bornes, anti-injection) et non depuis les sorties de l'API Bash. Une erreur commune aux deux implémentations ne doit pas passer pour une réussite ; si un test indépendant contredit les deux implémentations, rapporte-le comme une découverte, ne l'aligne pas.

Trajectoire de référence, pour situer l'étape sans l'élargir : 1 noyau de politique validé, 2 API read-only (cette étape), 3 transports simulés, 4 transports réels lecture seule, 5 prévisualisation, 6 sauvegarde/restauration, 7 application, 8 intégration CLI/GUI, 9 retrait progressif de Bash. Chaque étape aura son Go/No-Go de Rom. Pas de réécriture GUI simultanée.
```
