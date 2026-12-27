# Médiathèque côté serveur

[English](mediatheque-serveur.md) · **Français**

Le serveur détient la médiathèque : il scanne des dossiers (racines), lit les tags, analyse la sonie et les marqueurs, garde les formes
d'onde en base. Une station a des catégories en arbre ; chaque racine de scan a une catégorie par défaut.

## Stations

Plusieurs stations peuvent vivre dans une même base ; un élément appartient à **une** station (le même fichier pour deux antennes donne deux
éléments, avec des marqueurs et un historique indépendants).

```bash
radio-server station add RADIO "Ma Radio" --tz Europe/Paris
radio-server station list
```

## Catégories

Les catégories forment un arbre (« 1 MUSIQUE › 3 Hit »), avec une **nature** (famille) et une couleur. Les créer **avant** les racines :
une racine refuse un code de catégorie inconnu.

```bash
radio-server category add RADIO MUSIQUE "Musique" --kind Music
radio-server category add RADIO CURRENT "Nouveautés" --kind Music --color #3B82F6
radio-server category add RADIO ID "Identifiants" --kind Id
```

Natures : `Music`, `Jingle`, `Ad`, `News`, `Voicetrack`, `Bed`, `Sweeper`, `Id`. La migration mAirList crée l'arbre complet depuis les
dossiers mAirList.

## Racines et scan

```bash
radio-server root add RADIO /srv/audio/musique --kind Music --category CURRENT
radio-server scan RADIO                        # toutes les racines de la station
radio-server scan RADIO /srv/audio/radio/Musique --parallel 4
radio-server scan RADIO --keep-metadata        # après une migration : ne pas écraser titres et artistes curés
radio-server stats RADIO                       # compteurs, manquants, analyse
radio-server search RADIO "zaho eclairs"
radio-server analyze fichier.flac             # sonie et marqueurs sans base
```

| Le scan | |
|---|---|
| Parcours | récursif (`--no-recursive` sur la racine pour l'éviter) ; les fichiers cachés et « ._x.mp3 » (Mac) sont ignorés |
| Tags | ID3, Vorbis, MP4, ASF ; compositeur et ISRC quand ils existent |
| Dédoublonnage | par empreinte de contenu (taille + 256 Ko de début + 256 Ko de fin), dans la station |
| Fichiers manquants | **marqués, jamais supprimés** |
| Analyse | sonie EBU R128 (intégrée, LRA, true peak, ReplayGain à −18 LUFS), début / fin à −50 dBFS, outro et enchaînement par chute de 9 dB, extrait (les 10 s les plus énergiques), forme d'onde (un octet par 20 ms, 15 Ko pour 5 min) |
| Robustesse | une erreur sur un fichier n'arrête jamais le scan ; analyses FFmpeg en parallèle, écritures par lots |
| Options | `--no-analyze`, `--force`, `--watch` (surveillance continue), `--parallel N`, `--keep-metadata` |

Un élément jamais analysé est analysé à la première ouverture de l'éditeur de cue (deux à la fois au plus). Le serveur `run` ne lance pas
de surveillance : relancer `scan` après un dépôt de fichiers hors poste.

## Droits sur les dossiers

- Le service tourne sous l'utilisateur `radio` (UID et GID 999 dans l'image) : il doit **lire** toutes les racines.
- Pour que les postes ajoutent des fichiers, il doit aussi **écrire** dans les racines :

  ```bash
  chown -R 999:999 /srv/audio/radio
  find /srv/audio/radio -type d -exec chmod 2775 {} +
  ```

- Médiathèque sur un partage (NFS, SMB) : la monter sous un chemin stable ; côté postes, la correspondance de chemins permet de lire les
  fichiers par une lettre réseau, sinon ils sont téléchargés par l'API.

> [!NOTE]
> Un fichier ajouté depuis un poste va dans le dossier où sa catégorie a déjà ses fichiers. Une racine que l'utilisateur du service ne peut pas écrire fait échouer
> l'ajout, avec la raison.

## Suppression et éléments spéciaux

```bash
radio-server media delete RADIO 512            # aperçu : ce qui sera supprimé, refusé, changé dans les heures à venir
radio-server media delete RADIO 512 --confirm  # fiche et fichier supprimés, définitivement (audit media.delete)
radio-server media restore RADIO 512           # remet en diffusion une fiche hors diffusion (ancienne corbeille)
radio-server stream add RADIO "Direct extérieur" <url> --duration 1800
radio-server command add RADIO "Écran H15" --actions "InsertList list=PUB15; PlayNext"
radio-server mask RADIO 512 --deny "all 0-5"
```

Décisions : [ADR-0006](../../adr/0006-schema-mediatheque-multi-stations.fr.md), [ADR-0009](../../adr/0009-editeur-de-cue-formes-d-onde-en-base.fr.md),
[ADR-0035](../../adr/0035-mediatheque-ajout-depuis-le-poste.fr.md).
