# URAAM — cadrage premier test réel apply Rust (aucune mutation avant Go de Rom)

Message préparé par Muse le 2026-12-22, après audit indépendant de l'étape 7 (`spike/rust-apply` `268c03d`, code lu).
Constats d'audit intégrés : journal sans identité ni référence plan/sauvegarde, réconciliation sur le seul nom, `clear()` qui écrase l'historique, relecture post-opération limitée à l'inventaire actif, erreur de relecture après succès qui ne passe pas le journal en uncertain, confirmation vérifiée avant l'inspection du journal.

---

```text
SubQ, cadrage du premier test réel d'apply Rust URAAM. Aucune mutation réelle avant le Go explicite de Rom sur ce cadrage rempli : tu prépares, tu prouves en simulation, tu proposes le protocole exact, tu n'exécutes rien sur l'appareil. Étape 8, intégration CLI/GTK4, fusions et releases restent suspendues à cette validation. Shizuku et root feront l'objet de validations distinctes ; ce test est ADB uniquement, un seul paquet de test.

Audit Muse de l'étape 7, à traiter d'abord en simulation :
1. Journal enrichi : identité d'appareil, empreinte du plan, référence et hash de la sauvegarde préalable, état du paquet avant opération, horodatages. Aujourd'hui le journal ne porte que paquet, action, index, total, timestamp : insuffisant pour récupérer.
2. Réconciliation renforcée : elle vérifie l'identité de l'appareil et l'état réel du paquet (installé, désinstallé pour user 0, désactivé), pas seulement la correspondance du nom. Un acquittement sur un autre appareil ou un état incohérent est refusé.
3. Préservation : clear() ne doit plus effacer l'information de récupération ; historique du journal conservé ou archivé, chaque transition started/uncertain/cleared traçable après coup.
4. État précis du paquet avant et après chaque opération : installé actif, installé désactivé, désinstallé pour user 0 mais présent dans l'inventaire complet, absent. Pas seulement la présence dans l'inventaire actif.
5. Erreur de relecture après succès simulé : le journal passe en uncertain et le rapport est produit, jamais une erreur qui perd l'état. Même discipline pour tout échec d'écriture du journal en cours de chaîne.
6. Journal inspecté avant la confirmation : un journal uncertain préexistant bloque et se rapporte même si la confirmation est fausse ou absente.
7. Interruptions brutales testées aux frontières de persistance : kill du processus avant started, après started fsyncé, pendant l'opération simulée, après succès avant cleared, après cleared ; à chaque frontière, redémarrage et état du journal démontrés, aucune réutilisation silencieuse, récupération documentée.

Protocole du test réel proposé, à valider par Rom avant exécution :
- APK de test dédiée, sans données personnelles, installée pour le test, plutôt qu'une application du quotidien. Identifiant, version et chemin APK rapportés.
- Réversibilité prouvée avant, pas supposée : paquet présent dans l'inventaire complet, chemin APK existant sur l'appareil, install-existing applicable démontré par l'état du paquet ; si la restauration n'est pas prouvable avant, le test ne part pas.
- Préalables : sauvegarde Rust vérifiée et fraîche, plan d'une seule opération, journal connu et archivé, verrou libre, identité d'appareil confirmée, Rom présent, confirmation APPLY 1 tapée par Rom.
- Déroulé : état précis avant, apply ADB réel d'une opération, état précis après relu indépendamment, restauration install-existing, état précis final comparé à l'état initial, journal complet rapporté.
- Critères d'arrêt : journal uncertain, état incohérent, timeout, déconnexion, identité changée, paquet non restauré : arrêt, rapport, réconciliation manuelle, aucun retry automatique, aucune seconde tentative sans nouveau Go.
- Toutes les protections existantes maintenues, sans exception pour faciliter le test : revalidation sous verrou, sauvegarde préalable vérifiée, confirmation exacte, journal avant mutation, vérification après.

Rapport de préparation attendu : points d'audit traités avec tests, différentiel Bash/Rust maintenu, protocole exact du test avec APK de test proposée et preuve de réversibilité, limites restantes, dette suivie. Aucune mutation réelle, aucune fusion, aucun tag, aucune release sans le Go explicite de Rom.
```
