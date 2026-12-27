# ADR-0007 — Tests d'intégration MariaDB : Testcontainers, sinon MariaDB portable, sinon ignorés

[English](0007-mariadb-tests-portable-ou-conteneur.md) · **Français**

**Statut** : accepté (2026-09-20)

**Contexte** : MariaDB est le backend de référence et doit être testé réellement (migrations, FULLTEXT,
contraintes). Le poste de développement n'a pas Docker côté Windows et le Docker de WSL n'a pas de DNS.

**Décision** : `MariaDbFixture` choisit dans l'ordre : `RADIO_TEST_MARIADB` (base jetable fournie), puis
Testcontainers (`mariadb:10.11`, CI et postes avec Docker), puis une **MariaDB 10.11 portable** dans
`tools/mariadb/win-x64` lancée sur un port libre avec un datadir temporaire (poste Windows), sinon les
tests MariaDB sont **ignorés avec la raison affichée**, jamais silencieusement verts.

Le test `Schema_matches_the_model_after_migration` compare le snapshot de la dernière migration au modèle
courant : oublier `dotnet ef migrations add` fait échouer la suite.

SQLite ne sert qu'aux tests unitaires rapides (schéma créé par `EnsureCreated`, jamais par migration) et
n'est pas un backend de production.
