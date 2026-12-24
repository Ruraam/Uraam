SubQ, Go de Rom pour l'étape 4 de la migration Rust URAAM : transports réels en lecture seule.

État de départ : étape 3 close, PR #26 fusionnée, main à 5921acf (correction package:android en production, list-packages fonctionnel sur S24+ réel), branche spike/rust-transports à befbbc6. Garde-fou d'identité Rust plus strict que Bash conservé par décision de Rom.

Cadre strict : lecture seule absolue, aucune mutation d'appareil, aucune fusion, aucun tag, aucune release. Bash reste l'oracle. Go/No-Go de Rom à la fin de l'étape, comme les précédentes.

Porte 0, avant tout code de transport : smoke Termux du binaire API actuel (head befbbc6) avec vrai transport ADB sur le S24+ de Rom, avec son accord explicite au moment de l'exécution. Si l'ADB n'est pas connecté, demande à Rom de le reconnecter et attends ; ne simule pas la porte.

Travail demandé :
1. Rebase spike/rust-transports sur main 5921acf : le différentiel ne doit plus dépendre de URAAM_ALLOW_PRE_MERGE, l'oracle Bash corrigé est dans main. Rapporte tout conflit et sa résolution.
2. Transport ADB réel, lecture seule par construction : liste blanche fermée des commandes de lecture de l'API (device-info, list-packages, package-info), arguments construits par le code, jamais de chaîne shell libre ni d'argument utilisateur interpolé. Aucun chemin d'exécution hors liste blanche, prouvé par scan des sources comme à l'étape 3. Timeout borné par commande, sortie bornée en octets, codes d'erreur du contrat gelé.
3. Identité d'appareil : relecture des propriétés d'identité à chaque session, refus code 5 si l'identité change entre deux appels, comme prouvé en simulé à l'étape 3. Le numéro de série ne sort jamais dans les logs ni les rapports ; les fixtures réelles restent anonymisées comme real-inventory-anonymized.txt.
4. Shizuku et root : détection et lecture seule uniquement si le chemin est prouvable sans mutation ni demande de privilège nouvelle ; sinon, rapporte-les comme non couverts avec la raison exacte, sans les simuler en douce. Aucun contournement d'une autorisation refusée.
5. Différentiel réel : mêmes commandes via API Bash de main et API Rust, sur le S24+ réel via ADB, sorties comparées champ par champ ; toute divergence est listée, classée stricte ou permissive, aucune permissive acceptée. Mesures de latence sur appareil réel, médianes sur au moins 11 runs par commande, en distinguant le temps de transport ADB du temps de calcul ; aucun ratio revendiqué sans cette distinction.
6. Tests indépendants : liste blanche (commande hors liste refusée), timeout réel, sortie tronquée, appareil déconnecté en cours de session, identité changeante en transport réel si injectable sans mutation, sinon en simulé déjà couvert. Compteurs avant/après, suites Bash et Python inchangées, clippy propre, CI verte sur la branche.
7. Binaire Bionic : smoke Termux final du nouveau binaire sur le S24+, transfert éphémère supprimé et vérifié, comme aux étapes 2 et 3.

Hors périmètre : aucune commande mutante (apply, uninstall, disable, clear), aucune GUI, aucun packaging, aucune release. Les incohérences Safe-TCL et grammaire segments numériques restent en réserve.

Rapport final : head de branche, porte 0, différentiel réel complet, mesures appareil, couverture Shizuku/root honnête, limites restantes, recommandation pour l'étape 5. Le Go appartient à Rom.
