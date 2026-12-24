# URAAM — publication de la release 5.3.0 par SubQ

Message préparé par Muse le 2026-12-21. Rom a autorisé SubQ à publier la release complète, génération des `.deb` et de tous les assets comprise.
État vérifié par Muse : PR #24 fusionnée, `main` à `6eba417`, aucun tag `v5.3.0`, dernière release `v5.2.0`.

---

```text
SubQ, Rom t'autorise à publier la release URAAM 5.3.0 complète, génération des .deb et de tous les assets comprise.

État de départ : PR #24 fusionnée, main à 6eba417, aucun tag v5.3.0, dernière release v5.2.0. Si main a bougé depuis 6eba417 ou si un tag/release v5.3.0 existe déjà, arrête-toi et rapporte avant de publier quoi que ce soit.

Publication :
1. Crée la release GitHub avec le tag v5.3.0 pointant exactement sur 6eba417, titre « URAAM 5.3.0 », marquée comme dernière release (latest), pas en brouillon, pas en pré-version.
2. Notes de release : reprends tes notes rédigées lors de la préparation, version anglaise puis version française dans la même release. Vérifie chaque fait avant publication ; les limites honnêtes restent (checksum = intégrité, pas authenticité ; aucune validation sur appareil réel revendiquée).
3. Laisse le workflow build-releases.yml générer et attacher les assets sur l'événement release. N'attache aucun asset construit localement à la main : les assets publiés doivent venir du workflow, pour prouver la chaîne réelle.

Vérifications après publication, toutes exigées :
- Le workflow de release est vert ; donne son identifiant de run.
- La release contient exactement les quatre assets attendus, aux noms déterministes : uraam-debian_5.3.0_all.deb, uraam-termux_5.3.0_all.deb, uraam-source_5.3.0.tar.gz, SHA256SUMS. Aucun asset manquant, aucun asset en trop.
- Télécharge les quatre assets depuis la release publique, sans authentification, et valide SHA256SUMS par sha256sum -c : les trois assets OK.
- Contrôle le contenu : les deux .deb en Package=uraam, Version=5.3.0, Architecture=all ; le bundle source à racine unique uraam-source_5.3.0/ contenant uraam.sh, uraam-api.sh, uraam-gui, GUI/, Configs/uad/uad_lists.json, Configs/debloat/*.json et assets/uraam_logo.svg ; la version dans le bundle dit 5.3.0.
- Vérifie que /releases/latest redirige vers v5.3.0, car c'est le chemin de résolution sans API ni compte utilisé par l'installeur et l'updater.
- Test de bout en bout sans compte GitHub : dans un environnement propre et sans token, simule le parcours utilisateur de résolution de release (redirection latest -> noms d'assets déterministes -> téléchargement -> vérification SHA-256) avec les outils du dépôt, sans toucher à un appareil réel et sans installation privilégiée sur une machine de production. Rapporte exactement ce qui a été exécuté et ce qui reste mocké.
- Si le workflow échoue, si un asset manque ou si une vérification échoue : ne supprime pas la release en silence, ne republie pas par-dessus, arrête-toi et rapporte l'état exact avec les logs du run. La correction se décidera avec Rom.

Rapport final attendu : URL de la release, tag et commit pointé, run du workflow, liste des assets avec tailles, résultat sha256sum -c, redirection latest vérifiée, résultat du test sans compte, et limites restantes (validation matérielle S24+ par Rom, réglages template/homepage du dépôt toujours à Rom).
```
