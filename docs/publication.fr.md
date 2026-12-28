# Publier une version

[English](publication.md) · **Français**

Pour les mainteneurs. Le serveur, le poste, l'image et le chart portent le même numéro, `X.Y.Z`.

## Choisir le numéro

- **Correctif** (`Z`) : corrections seulement.
- **Mineure** (`Y`) : nouveautés. Tant que le projet est en 0.x, un changement incompatible y passe aussi, annoncé en tête des notes.
- Le numéro ne redescend jamais : c'est lui que compare la mise à jour automatique des postes.

## Publier la version C#

La CI ne vérifie plus le code C#. Lancer d'abord ses tests à la main : `dotnet test RadioPlayout.sln`.

1. Dans une pull request, mettre `X.Y.Z` dans `Directory.Build.props` et dans `deploy/helm/radio-server/Chart.yaml`, et dater la section du
   [journal des versions](../CHANGELOG.fr.md).
2. Facultatif : lancer le workflow **Release** à la main sur la branche. Il construit tout sans rien publier.
3. Une fois la pull request fusionnée et la CI de `main` verte, poser le tag :

   ```bash
   git switch main && git pull
   git tag -a vX.Y.Z -m "Radio Playout X.Y.Z"
   git push origin vX.Y.Z
   ```

Le workflow refuse un tag qui n'est pas sur `main`. S'il échoue faute de machine macOS (« job not acquired »), relancer les jobs en échec. Il produit :

| Quoi | Où |
|---|---|
| Image du serveur (amd64, arm64) | `ghcr.io/futurmedias-org/radio-server:X.Y.Z`, `X.Y` et `latest` |
| Chart Helm | `oci://ghcr.io/futurmedias-org/charts/radio-server`, version `X.Y.Z` |
| Poste Windows et macOS, flux de mise à jour, `SHA256SUMS` | la [version GitHub](https://github.com/futurmedias-org/RadioPlayout/releases) |

À la toute première publication, rendre publics les deux paquets `radio-server` et `charts/radio-server` dans les réglages de l'organisation GitHub : ils naissent
privés.

Les serveurs qui suivent les versions du projet ([réglage](guide/administration/publication-poste.fr.md#suivre-les-versions-du-projet)) reprennent le poste d'eux-mêmes ;
aucun serveur n'est mis à jour tout seul.

## Version Rust

Le workflow **Rust packages** construit et essaie l'image du serveur (amd64, arm64) et les postes Windows et macOS de la version Rust. Il ne publie rien : lancé à la main,
il garde les paquets 90 jours dans les artefacts du passage. Le numéro est celui de `rust/Cargo.toml` (`tools/rust-version.sh`) ; un suffixe `-rc.N` annonce une version
d'essai.

```bash
gh workflow run rust-packages.yml
gunzip -c radio-server-rust-X.Y.Z-amd64.tar.gz | docker load     # l'image téléchargée
```

## Signature

Les paquets publiés ne sont pas signés par un éditeur reconnu : Windows et macOS avertissent au premier lancement. Pour les signer, `tools/package-macos.sh` et
`tools/pack-installer.sh` lisent les variables `RADIO_MAC_*` et `RADIO_WIN_SIGN_TEMPLATE` décrites dans leur en-tête ; il reste à les fournir au workflow par des secrets
du dépôt.

L'origine de chaque fichier se vérifie quand même : `gh attestation verify <fichier> --repo futurmedias-org/RadioPlayout`.
