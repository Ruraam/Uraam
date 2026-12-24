# URAAM — lot d'audit A : confiance sans compte GitHub obligatoire

Message préparé par Muse le 2026-12-21, à transmettre à SubQ après validation de Rom.
Base auditée : `main` à `43a5763`, version 5.2.0, lecture du code et des workflows, aucun test exécuté par Muse, aucun appareil réel touché.

Décisions embarquées dans le message ci-dessous — le coller tel quel vaudrait validation :
1. « Aucun compte GitHub obligatoire » est interprété côté utilisateur final : installer, mettre à jour, valider les profils et utiliser URAAM ne doivent exiger ni compte, ni token, ni quota d'API GitHub. GitHub peut rester un hébergeur parmi d'autres, jamais un passage obligé authentifié.
2. Provenance minimale du lot : version épinglée + SHA-256 vérifié avant toute installation privilégiée. Un checksum hébergé au même endroit que le fichier ne prouve que l'intégrité, pas l'authenticité ; la signature (clé hors bande) est une décision séparée de Rom, SubQ ne doit pas inventer de clé.
3. Le `-g` d'`adb install` (octroi automatique de toutes les permissions runtime) est retiré par défaut ; un opt-in explicite et averti reste possible.
4. macOS : soit le verrou d'apply y fonctionne et est testé, soit la promesse publique est réduite honnêtement. Pas de support annoncé non démontré.

---

```text
SubQ, nouveau lot pour URAAM : lot d'audit A « confiance sans compte GitHub obligatoire ».

Point de départ figé : main à 43a5763, version 5.2.0. Avant tout correctif, rapporte l'état réel de départ : commit, suites de tests existantes et leurs compteurs, CI. Si main a bougé depuis 43a5763, arrête-toi et rapporte l'écart au lieu de rebaser en silence.

Contrainte de Rom, non négociable : aucun compte GitHub obligatoire pour l'utilisateur final. Installer, mettre à jour, valider les profils et utiliser URAAM ne doivent exiger ni compte GitHub, ni token, ni quota de l'API GitHub. GitHub peut rester un hébergeur optionnel ; un chemin local/hors ligne (fichier .deb ou archive fourni par l'utilisateur) doit toujours exister. Toute solution qui déplace l'obligation vers un autre compte ou service authentifié est refusée.

Protocole habituel : reproduction du défaut avant correctif, une PR par item, dans l'ordre A1 -> A2 -> A3 -> A4 -> A5 -> A6, tests de non-régression pour chaque défaut corrigé, aucun test destructif sur appareil réel (mocks uniquement ; la validation matérielle appartient à Rom), rapport final honnête avec compteurs de tests avant/après, échecs et sautés inclus, et limitations restantes. Ne fusionne rien : Rom valide les fusions une par une.

Hors périmètre strict : pas de GUI mutante (elle reste read-only), pas de fusion ni de rebase des PR #16 et #6, pas de nouveaux profils de debloat, pas de mise à jour du catalogue UAD-NG, pas de renommage, pas de nouvelle fonctionnalité. Si un item exige un choix de conception non tranché ci-dessous, arrête-toi et rapporte les options au lieu d'improviser.

A1 — L'installation standalone est incomplète.
Constat : standalone_uraam() dans installer.sh installe uniquement uraam.sh dans /usr/local/bin (ou $PREFIX/bin sous Termux), sans Configs/uad/uad_lists.json ni profils. install_standalone_gui() installe la GUI dans /usr/local/share/uraam, également sans Configs/. Or uraam.sh cherche le catalogue dans $SCRIPT_DIR/Configs/uad/ puis /usr/share/uraam/Configs/uad/ : dans ces deux layouts, le catalogue est absent, tout paquet devient Unknown et l'apply est bloqué. L'installation « réussie » livre donc un debloater inutilisable. Même famille : uninstall_uraam() sous Termux tente `dpkg -r uraam-termux` alors que le paquet s'appelle `uraam`.
Attendu : chaque layout d'installation supporté (standalone Linux, standalone Termux, GUI standalone, .deb Debian, .deb Termux, clone portable) contient le catalogue UAD-NG et les profils, ou l'installeur refuse proprement en expliquant pourquoi. Désinstallation cohérente avec les noms de paquets réels, données utilisateur préservées.
Preuves : test de layout simulé par mode d'installation vérifiant la présence et la lisibilité du catalogue et d'au moins un profil, plus un test de désinstallation Termux sur le bon nom de paquet.

A2 — Retirer l'API GitHub du chemin critique d'installation et de mise à jour.
Constat : deb_uraam() dans installer.sh et check_and_update() dans uraam.sh interrogent api.github.com sans authentification : quota anonyme partagé par IP, donc échec d'installation possible derrière un NAT partagé, sans aucun recours sauf créer un compte — exactement ce que Rom refuse. De plus, la regex d'asset de l'installeur (uraam(-debian)?[^/]*\.deb) peut sélectionner l'asset Termux à la place de l'asset Debian selon l'ordre de la liste, et check_and_update() ne compare que l'égalité des versions : une release plus ancienne serait proposée comme « mise à jour ».
Attendu : résolution de la dernière version et de l'asset sans API GitHub et sans compte (par exemple redirection stable de release + nom d'asset déterministe, ou manifeste statique), sélection exacte de l'asset Debian vs Termux, refus de tout downgrade par comparaison de versions Debian partout, et chemin de secours par fichier local fourni par l'utilisateur. Un échec réseau doit laisser l'installation existante intacte et expliquer le recours local.
Preuves : tests mockés couvrant API bloquée/403, ordre d'assets inversé (Termux avant Debian), version distante inférieure, égale et supérieure, et installation depuis un fichier local sans réseau.

A3 — Provenance et atomicité des mises à jour.
Constat : l'updater de uraam.sh télécharge script et métadonnées depuis la branche main mutable, sans checksum ni signature, puis les remplace l'un après l'autre : un échec entre les deux laisse un mélange script/métadonnées de versions différentes. L'installeur et l'updater installent un .deb téléchargé via sudo après un simple contrôle de format dpkg-deb --info. Détail : update_uraam() termine par exec "$target_bin" "$@" où $@ désigne les arguments de la fonction, pas ceux du script.
Attendu : mises à jour uniquement vers une version épinglée (jamais main), SHA-256 publié avec la release et vérifié avant toute écriture privilégiée, remplacement script+métadonnées atomique ou rollback complet en cas d'échec, refus de downgrade, arguments du script préservés au redémarrage. Documente honnêtement qu'un checksum hébergé au même endroit que le fichier prouve l'intégrité, pas l'authenticité ; n'invente aucune clé de signature, ce choix appartient à Rom.
Preuves : tests mockés checksum invalide (aucune écriture), échec simulé entre les deux remplacements (état initial restauré), version distante inférieure refusée.

A4 — Validation des profils hors ligne et complète.
Constat : scripts/validate-debloat-json.py télécharge le catalogue UAD-NG depuis raw.githubusercontent.com au lieu d'utiliser le catalogue bundlé Configs/uad/uad_lists.json : la validation dépend du réseau et de GitHub, et la révision est dupliquée entre le script et Configs/uad/source.json, donc peut diverger. Le workflow validate-debloat-configs.yml ne valide que les profils modifiés : si le catalogue change, les profils Safe-* existants ne sont jamais revalidés. Le validateur accepte aussi des identifiants de paquets que le runtime rejette (simple chaîne non vide contre regex stricte).
Attendu : validation entièrement hors ligne contre le catalogue bundlé, source unique pour la révision épinglée, revalidation de tous les profils quand le catalogue, le validateur ou le workflow changent, et même regex d'identifiant de paquet que le runtime.
Preuves : validation réussie réseau coupé (mock), un profil Safe-* contenant un paquet reclassé non-Recommended fait échouer la CI même sans modification du profil, identifiant invalide rejeté.

A5 — Parité de sécurité pour l'installation d'APK et la restauration.
Constat : install_one_apk() utilise `pm install -r -g` / `adb install -r -g` : -g accorde automatiquement toutes les permissions runtime à l'APK, sans avertissement, alors que le debloat exige sélection manuelle et confirmation exacte. uraam_restore() et l'installation d'APK passent par run_device sans timeout borné, sans revalidation d'identité d'appareil, et les erreurs sont avalées par >/dev/null.
Attendu : retrait du -g par défaut (opt-in explicite et averti si tu le conserves), commandes bornées par le même timeout que le debloat, identité d'appareil revérifiée avant le lot, erreurs rapportées avec leur cause quand elle est connue. Le modèle debloat (journal, verrou, APPLY N) n'est pas à dupliquer tel quel ; vise la parité des garanties, pas la copie du mécanisme.
Preuves : tests mockés vérifiant l'absence de -g par défaut, le timeout sur commande bloquée, et l'abandon si l'identité d'appareil a changé.

A6 — CI et promesses publiques honnêtes.
Constat : actions GitHub référencées par tag mutable (@v4, @v5, @v2) et non épinglées par SHA ; gui-foundation.yml écoute un chemin inexistant (.github/workflows/.build-releases.yml) ; installer.sh n'est couvert par aucun workflow sur push main ; le README annonce macOS alors que l'apply exige flock, absent par défaut sur macOS ; captures d'écran en placeholder malgré les assets existants ; dépôt marqué template et homepage pointant vers Telegram plutôt que la vitrine Ruraam.
Attendu : actions épinglées par SHA avec commentaire de version, chemins de déclenchement corrigés et couverture d'installer.sh, promesse macOS alignée sur le réel (verrou fonctionnel et testé, ou support réduit et documenté), README et métadonnées du dépôt alignés. Les réglages GitHub du dépôt (template, homepage) sont à signaler à Rom, pas à modifier toi-même.
Preuves : workflows relus et déclenchements vérifiés, aucun chemin mort.

Rapport final attendu : pour chaque item, défaut reproduit avant correctif (preuve), correctif, tests ajoutés et compteurs avant/après par suite, CI de chaque PR, ce qui reste non démontré (notamment : aucun appareil réel, aucune signature d'authenticité tant que Rom n'a pas tranché la question de la clé), et confirmation explicite qu'aucun parcours utilisateur n'exige de compte GitHub, token ou quota d'API.
```
