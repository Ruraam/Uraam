# URAAM — Gestionnaire d'applications Android

URAAM (Universal Ruvomain ADB App Manager) est un outil libre sous GPL-3.0 pour gérer les applications Android depuis un terminal, notamment sous Linux et Termux.

[ Télécharger la dernière version ](https://github.com/Ruraam/Uraam/releases/latest) · [Documentation complète en anglais](../README.md) · [Signaler un problème](https://github.com/Ruraam/Uraam/issues)

## Fonctionnalités

- Connexion ADB USB ou sans fil, Shizuku (rish) et root local selon l'environnement.
- Consultation des descriptions et niveaux de risque du catalogue UAD-NG.
- Sélection individuelle des applications, prévisualisation et simulation (dry-run).
- Désactivation ou désinstallation pour l'utilisateur Android 0, avec confirmation explicite.
- Export et restauration de listes de paquets système encore disponibles sur l'appareil.
- Installation groupée de fichiers APK.
- Mise à jour depuis la dernière release sans compte GitHub, avec vérification SHA-256 avant installation.
- Validation hors ligne des profils contre le catalogue UAD-NG embarqué.
- Interface GTK4 expérimentale pour consulter l'identité de l'appareil, la version réelle du moteur et l'inventaire des paquets. Les opérations de modification restent dans le terminal.

## Installation

Sous Debian ou Ubuntu, télécharger le paquet .deb depuis les releases et utiliser APT avec le nom exact du fichier téléchargé.

Aucun compte GitHub, token ni quota d'API n'est nécessaire pour installer, mettre à jour ou valider les profils ; un chemin local/hors ligne reste toujours possible (.deb local ou bundle source). Les noms d'assets sont déterministes : `uraam-debian_VERSION_all.deb` (Debian/Ubuntu) et `uraam-termux_VERSION_all.deb` (Termux). Télécharger aussi `SHA256SUMS` et vérifier avec `sha256sum -c SHA256SUMS` : cela prouve l'intégrité, pas l'authenticité (aucune signature publiée à ce jour).

Sous Termux ou Linux, consulter le [guide d'installation](../README.md#install). Examiner le script avant de l'exécuter. Termux utilise l'interface en ligne de commande.

## Première utilisation

1. Connecter et autoriser l'appareil Android.
2. Vérifier son identité et choisir le backend adapté.
3. Examiner les paquets et leurs avertissements.
4. Effectuer une simulation avant toute modification.
5. Confirmer uniquement les opérations comprises et souhaitées.

**Attention :** les niveaux de risque UAD-NG ne garantissent pas la sécurité d'une suppression. Une modification peut rendre certaines fonctions inutilisables. Les listes de restauration ne constituent pas une sauvegarde complète des applications, données ou du système.

Consulter le [guide de démarrage](Quick-Start-Guide.md), le [guide Shizuku et ADB sans fil](Shizuku_wireless.md) et les [consignes de sécurité](Safety-and-Recovery.md).

## Communauté

Les retours sur les appareils réels sont bienvenus. Préciser le modèle, la version Android, le backend et les étapes de reproduction, sans publier de données personnelles ni de numéro de série.

Si URAAM vous est utile, vous pouvez soutenir le projet en lui attribuant une étoile sur GitHub.

Découvrez les autres projets sur [Ruraam Technologies](https://ruraam.github.io/?v=2).
