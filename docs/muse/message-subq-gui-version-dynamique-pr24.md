# URAAM — version GUI dynamique, amendement à la PR #24

Message préparé par Muse le 2026-12-21. Décision de Rom : corriger la version GUI codée en dur avant fusion de la PR #24 et publication de la 5.3.0, dans la même PR.
Constat vérifié par Muse sur `main` : `GUI/main.py` code « 5.1.0 » en dur dans la carte « URAAM engine » (état initial et réinitialisation sans appareil) ; le payload `device-info` de l'API expose déjà `version`, sourcée de `$URAAM_VERSION`.

---

```text
SubQ, amendement à la PR #24 (release/5.3.0, head 3eb34c2) avant fusion : Rom veut corriger la version GUI codée en dur que tu as signalée, dans cette même PR, pour que la 5.3.0 parte propre. Pas de nouvelle PR, pas de fusion ni de publication sans validation de Rom.

Défaut : GUI/main.py affiche une version codée en dur dans la carte « URAAM engine » (état initial, réinitialisation sans appareil, et repli éventuel), alors que le payload device-info de l'API expose déjà le champ version, sourcé de $URAAM_VERSION dans uraam.sh. Résultat constaté : la GUI a affiché 5.1.0 pendant deux releases.

Correctif attendu :
1. La carte « URAAM engine » affiche la version rapportée par le payload device-info quand elle est présente et valide.
2. Avant la première réponse de l'API, et si le payload ne contient pas de version valide, affichage neutre (« — » ou équivalent déjà utilisé dans l'interface) : jamais un numéro codé en dur, jamais une ancienne version présentée comme courante. Si l'appareil se déconnecte après une lecture réussie, choisis et documente : soit retour au neutre, soit dernière version connue explicitement marquée comme telle ; pas d'état ambigu.
3. Validation d'affichage : la version vient d'un payload, donc même discipline que le reste de l'API d'affichage — format strict attendu (type x.y.z, suffixes éventuels à définir), toute valeur non conforme retombe sur l'affichage neutre, aucun markup ni caractère de contrôle ne doit atteindre l'interface.
4. Retire les valeurs 5.3.0 codées en dur introduites par le bump dans GUI/main.py ; l'exemple de payload dans Docs/GUI-Architecture.md peut rester un exemple, mais signale-le comme tel s'il ne l'est pas déjà.
5. Aucun autre changement de comportement. Le reste de la PR #24 (bump, changelog, fixture) est inchangé.

Tests exigés :
- Payload avec une version différente de toute valeur du code (par exemple 9.9.9) : la carte affiche 9.9.9. C'est la preuve que rien n'est codé en dur.
- Payload sans version, version malformée et version contenant du markup/caractères de contrôle : affichage neutre, aucune injection.
- État initial et déconnexion : comportement conforme au point 2.
- Compteurs : aucune baisse par rapport à la PR #24 actuelle ; les suites touchées (display-safety, bridge, gui-smoke, protocole API) vertes en CI, et dis explicitement si un compteur augmente.

Rapport attendu : nouveau head de la PR #24, diff de l'amendement seul, compteurs avant/après, CI verte, et confirmation qu'il ne reste aucun numéro de version codé en dur dans GUI/main.py (grep à l'appui). Ne fusionne pas sans validation de Rom.
```
