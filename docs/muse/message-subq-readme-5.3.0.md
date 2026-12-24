SubQ, mise à jour du README URAAM après la release 5.3.0. Une seule petite PR de documentation depuis main à 6eba417, sans changement de code, sans tag, sans release. Tu prépares la PR et tu t'arrêtes : aucune fusion sans validation explicite de Rom.

État vérifié : release v5.3.0 publiée et marquée latest, tag sur 6eba417, quatre assets exactement (uraam-debian_5.3.0_all.deb, uraam-termux_5.3.0_all.deb, uraam-source_5.3.0.tar.gz, SHA256SUMS), sha256sum -c OK en téléchargement public sans authentification, parcours sans compte GitHub prouvé de bout en bout.

Objectif : le README doit refléter ce que la 5.3.0 apporte réellement, sans casser la mise en page existante. Conserve la structure, les titres, les ancres, les tableaux, les badges et les captures tels quels ; interventions chirurgicales dans les sections existantes, pas de réécriture, pas de nouvelle section sauf si une information ne rentre nulle part, auquel cas propose-la dans ton rapport au lieu de l'ajouter.

À intégrer, aux endroits naturels :
1. Installation sans compte GitHub : ni compte, ni token, ni quota d'API pour installer, mettre à jour ou valider ; le chemin local/hors ligne (.deb local, bundle source) reste toujours possible. C'est la promesse centrale du lot d'audit A, elle doit être visible dès la section Install.
2. Vérification d'intégrité : les assets de release sont accompagnés de SHA256SUMS ; montrer la commande sha256sum -c à lancer après téléchargement, en disant honnêtement qu'elle prouve l'intégrité, pas l'authenticité (pas de signature à ce jour).
3. Noms d'assets exacts et déterministes pour Debian et Termux, en gardant le placeholder VERSION là où il sert d'exemple générique.
4. Toute mention devenue fausse ou incomplète après le lot A et la 5.3.0 : parcours d'installation/mise à jour, profils validés hors ligne contre le catalogue bundlé, GUI affichant la version réelle du moteur. Ne touche qu'à ce qui est factuellement dépassé.
5. Même mise à jour, à parité de sens, dans Docs/README.fr.md, sans allonger démesurément la version française qui est une introduction.

Interdits : promettre une signature, une validation sur appareil réel (le test matériel S24+ reste à faire par Rom), un support macOS au-delà du best effort déjà documenté, ou des chiffres de catalogue/profils qui ne soient pas ceux du dépôt (5 399 entrées, 31 profils dont 20 Safe validés hors ligne).

Vérifications avant rapport : rendu Markdown relu (tableaux, ancres du sommaire, liens internes), aucun lien cassé introduit, diff limité aux deux README, CI verte. Rapport : diff résumé section par section, ce que tu as volontairement laissé inchangé, limitations restantes.
