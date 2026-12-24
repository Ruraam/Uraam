# URAAM — préparation de la release 5.3.0

Message préparé par Muse le 2026-12-21, après clôture du lot d'audit A (`main` à `c5b9bd6`).
Version 5.3.0 choisie par Rom. Publication réservée à Rom : SubQ prépare, ne tague pas, ne publie pas.

Occurrences de version vérifiées par Muse sur GitHub : `URAAM_VERSION` dans `uraam.sh`, `CURRENT_VERSION` dans `installer.sh`, `CHANGELOG.md`. Les `5.2.0` dans les tests sont des fixtures mockées, pas des versions à bumper aveuglément.

---

```text
SubQ, préparation de la release URAAM 5.3.0. Le lot d'audit A est clôturé, main à c5b9bd6. Rom a choisi le numéro 5.3.0. Tu prépares, tu ne publies pas : aucun tag, aucune release GitHub, Rom publiera lui-même après fusion.

Une seule PR de préparation depuis main à c5b9bd6. Si main a bougé, arrête-toi et rapporte.

Contenu de la PR :
1. Bump de version 5.2.0 -> 5.3.0 partout où elle est normative : URAAM_VERSION dans uraam.sh, CURRENT_VERSION dans installer.sh, et toute autre occurrence que tu trouveras (cherche, ne suppose pas ; les 5.2.0 des fixtures de tests mockées ne sont pas normatives, laisse-les ou justifie chaque changement). Vérifie aussi la version exposée par uraam-api.sh / la GUI : elle doit suivre uraam.sh, pas diverger.
2. Entrée CHANGELOG.md [5.3.0] datée du jour de la PR, dans le style des entrées existantes, couvrant le lot A : layouts d'installation réparés (catalogue et profils partout), résolution de release sans API GitHub et sans compte, provenance SHA-256 et remplacement atomique, validation des profils hors ligne et nettoyage conservateur des profils Safe-*, -g APK en opt-in, macOS best effort, CI épinglée. Mentionne honnêtement : le checksum prouve l'intégrité, pas l'authenticité ; aucun appareil réel validé pour cette release tant que Rom n'a pas fait son test matériel.
3. Aucun changement de comportement au-delà du bump et du changelog. Si tu trouves un défaut en route, rapporte-le, ne le corrige pas dans cette PR.

Vérifications exigées avant rapport :
- Suites complètes relancées, compteurs identiques à la clôture du lot A (aucune baisse) : shell 24+3+2+9+17+8 PASS, validateur 6 tests, Python 119+22, 31 profils hors ligne, catalogue 5399 entrées ; suites bridge/gui-smoke/json-api vertes en CI.
- CI de la PR verte, y compris build-releases en mode PR.
- Simulation locale de la génération d'assets de release pour la version 5.3.0 : les quatre assets exacts doivent être produits avec les noms déterministes attendus par l'installeur et l'updater (uraam-debian_5.3.0_all.deb, uraam-termux_5.3.0_all.deb, uraam-source_5.3.0.tar.gz avec un seul répertoire racine contenant uraam.sh, uraam-api.sh, uraam-gui, GUI/, Configs/uad/uad_lists.json, Configs/debloat/*.json, assets/uraam_logo.svg, et SHA256SUMS au format sha256 + deux espaces + nom exact des trois assets). Vérifie que SHA256SUMS se valide par sha256sum -c sur les assets simulés.
- Contrôle de cohérence : la version du tag attendu (v5.3.0, le workflow retire le v), URAAM_VERSION, CURRENT_VERSION et le changelog disent tous 5.3.0.

Rapport attendu : PR unique avec diff limité au bump + changelog, compteurs, CI, résultat de la simulation d'assets, et le texte de notes de release prêt à coller ci-dessous relu et corrigé si un fait y est inexact. Ne fusionne pas sans validation de Rom.
```

## Notes de release proposées (à relire par SubQ, à publier par Rom)

```markdown
## URAAM 5.3.0

Trust and installation hardening release. No GitHub account, token or API quota is required to install, update or use URAAM.

### Fixed
- Standalone and desktop installations now ship the bundled UAD-NG catalogue and debloat profiles in every layout; previously a standalone install could not debloat at all.
- Termux uninstall now targets the real package name.

### Changed
- Release resolution no longer uses the GitHub API: updates resolve through the public latest-release redirect with deterministic asset names, refuse downgrades, and always offer a local `.deb` fallback.
- Updates are pinned to a release version and verified against the published `SHA256SUMS` before any privileged write; script and metadata replacement is transactional with rollback. A checksum proves integrity, not authenticity — release signing remains a future step.
- Debloat profile validation runs fully offline against the bundled UAD-NG catalogue and revalidates every profile when the catalogue changes. A conservative cleanup removed 76 non-conforming entries from six `Safe-*` profiles, plus duplicates and invalid metadata; no profile was added.
- APK installation no longer grants all runtime permissions by default (`-g` is now explicit opt-in with a warning); install and restore commands are time-bounded and re-check device identity.
- macOS is now documented as best effort instead of supported.

### CI
- GitHub Actions pinned by SHA, workflow triggers fixed, installer covered on push.

### Known limits
- Standalone updates require the assets of this release (source bundle and `SHA256SUMS`); updating from 5.2.0 standalone fails closed with a local `.deb` fallback until 5.3.0 is installed.
- No real-device validation is claimed for this release yet; transports are covered by mocked tests and CI.
```

## Après fusion (Rom)

1. Publier la release GitHub avec le tag `v5.3.0` sur le commit de fusion ; vérifier que `build-releases.yml` attache les 4 assets exacts et que `/releases/latest` redirige vers `v5.3.0`.
2. Vérifier `SHA256SUMS` contre les assets téléchargés.
3. Test matériel non destructif sur le S24+ : installation standalone Termux, catalogue présent, preview + dry-run, aucun apply.
4. Réglages dépôt : décocher template, homepage vers https://ruraam.github.io/.
5. Optionnel : supprimer les branches `audit/a1…a6` conservées.
