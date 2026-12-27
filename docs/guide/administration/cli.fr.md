# Référence de la ligne de commande

[English](cli.md) · **Français**

`radio-server` est à la fois le service d'antenne (`run`) et l'outil d'administration. Sans argument, il affiche toutes ses commandes.
Cette page les regroupe par thème, d'après cette aide intégrée, qui fait foi.

> [!NOTE]
> Ces commandes se lancent dans le conteneur du serveur : voir [Installer le serveur](installation-serveur.fr.md).
> Les dates sont des jours locaux de la station (`yyyy-MM-dd`) ; les heures, des heures locales.

## Base, stations et réglages

```bash
radio-server migrate                                         # applique les migrations du schéma (idempotent)
radio-server station add <code> <nom> [--tz Europe/Paris] [--if-missing]
radio-server station list
radio-server station show <code>
radio-server station set <code> [--filler-short CODE,CODE|default] [--filler-long CODE,CODE|default] [--emergency-category CODE|default]
radio-server station set <code> [--auto-generate on|off] [--auto-generate-at 03:30] [--auto-generate-days 14] [--auto-generate-alert 7]
```

`station set` règle à chaud les bouche-trous, le secours et la génération automatique (« default » = valeur par défaut).

## Médiathèque

```bash
radio-server category add <station> <code> <nom> [--kind Music|Jingle|Ad|News|Voicetrack|Bed|Sweeper|Id] [--color #hex]
radio-server root add <station> <dossier> [--kind Music] [--category CODE] [--no-recursive]
radio-server scan <station> [<dossier>] [--no-analyze] [--force] [--watch] [--parallel N] [--keep-metadata]
radio-server analyze <fichier>                               # sonie et marqueurs, sans base
radio-server search <station> <texte...> [--kind X] [--take N]
radio-server stats <station>
radio-server mask <station> <id> [--allow "lun,mar 6-9"] [--deny "all 0-5"] [--set <168 x 0/1>] [--clear]
radio-server mask import <station> <fichier>                 # lignes « id;masque168 »
radio-server stream add <station> <nom> <url> [--duration 3600] [--category CODE]
radio-server command add <station> <nom> --actions "InsertList list=PUB15; PlayNext" [--category CODE]
radio-server media delete <station> <id>... [--confirm]    # suppression définitive (fiche et fichier) ; sans --confirm : aperçu
radio-server media restore <station> <id>                   # remet en diffusion une fiche hors diffusion
```

## Migration mAirList

```bash
radio-server migrate-mairlist <station> --source "<connexion MySQL mAirList>" --root /srv/audio/radio \
  [--prefix "D:\mairlist"] [--mapping correspondance.json] [--screen-prefix ECRAN] [--dry-run] [--no-asrun] [--asrun-from yyyy-MM-dd] [--no-check-files]
radio-server clock screens <station> [--from-mairlist --source "<connexion MySQL mAirList>"] [--mapping correspondance.json] [--screen-prefix ECRAN] [--dry-run]
```

Relancer `migrate-mairlist` met à jour sans doubler. Voir [Lancer la migration](../../migration-mairlist.fr.md).

## Programmation

```bash
radio-server program demo <station> [--code STD]             # horloge standard + grille complète
radio-server program clocks <station>                        # horloges, grille, exceptions, règles
radio-server program grid <station> <jour|all> <heure|6-9|all> <horloge|none> [--rotation w1of2|month-first] [--list PUB15] [--sequence CODE|none]
radio-server program exception <station> <yyyy-MM-dd> <heure|day> <horloge> [--note ...]
radio-server program sequences <station>
radio-server program sequence set <station> <code> [--name X] --b1 CAT,CAT,... [--b2 ...] [--b3 ...]
radio-server program sequence import <station> <fichier.csv> # « CODE;Nom;bloc;CAT1,CAT2,... »
radio-server program lists <station>
radio-server program list add <station> <code> [--name X] [--minute 15] [--target 80]
radio-server program list remove <station> <code>
radio-server program rules <station> [--artist 60] [--title 180] [--album 30] [--track 180] [--window 15] [--tolerance 30] [--slow on|off]
                       [--max-penalty 0] [--p-track 100] [--p-title 80] [--p-artist 50] [--p-album 20] [--p-energy 10]
radio-server program category-rules <station>
radio-server program category-rule <station> <CODE> [--title N|none] [--artist N|none] [--track N|none] [--album N|none] [--max-per-hour N|none] [--max-penalty N|none] [--clear]
```

## Campagnes

```bash
radio-server program campaigns <station> [--all]
radio-server program campaign add <station> <nom> --media ID --from yyyy-MM-dd --to yyyy-MM-dd [--priority 0] [--advertiser X] [--inactive]
radio-server program campaign book|unbook <station> <id|nom> <jour|all> <heure|6-9|all> [--list PUB15] [--count 1]
radio-server program campaign report <station> <id|nom> [--from yyyy-MM-dd] [--to yyyy-MM-dd]
radio-server program campaign remove <station> <id|nom>
radio-server program campaign import <station> <fichier.csv>
```

## Génération et LOG

```bash
radio-server program preview <station> <yyyy-MM-dd> [<heures>=24] [--list X]
radio-server program generate <station> [<yyyy-MM-dd> [<heures>=24]] [--seed N] [--keep] [--keep-manual] [--list X]
radio-server program log <station> <yyyy-MM-dd> [<heure>] [--list X]
radio-server program vt <station> [--date yyyy-MM-dd] [--days 1]    # voix à préparer, heure par heure
radio-server program replace <station> <ligne> [--item ID]
radio-server program remove <station> <ligne>
radio-server program move <station> <ligne> <position>
radio-server program export <station> <yyyy-MM-dd> <heure> [--format xml|m3u] [--out fichier] [--list X]
radio-server program import <station> <yyyy-MM-dd> <heure> <fichier> [--list X]
radio-server program load <station> [--horizon 15]           # charge les heures planifiées dans la playlist
radio-server playlist fill <station> [--count N] [--hard HH:mm]
radio-server playlist show <station>
```

`program generate` sans `--list` génère **toutes les listes** (écrans d'abord) ; `--list MAIN` la principale seule ; une seule génération à
la fois par station (attente de 2 min au plus).

## Événements et actions

```bash
radio-server event list <station>
radio-server event add <station> <nom> (--at HH:mm[:ss] | --hourly 0,20,40 [--hours 6-9] | --once yyyy-MM-ddTHH:mm)
                  [--days lun,mar|we|all] [--from yyyy-MM-dd] [--to yyyy-MM-dd] [--lead 60] [--disabled] --actions "InsertMedia id=12 timing=Hard; PlayNext"
radio-server event remove <station> <nom>
radio-server event test <station> <nom> [--count 5]
radio-server event export <station> <fichier>
radio-server event import <station> <fichier> [--replace]
radio-server binding add <station> <Button|Hotkey|Gpio|Rest|ItemStart|ItemEnd|Silence|Startup|ModeChanged> <clé> [--name X] --actions "..."
radio-server binding list <station>
radio-server binding remove <station> <id>
radio-server actionlist add <station> <nom> --actions "..."
radio-server actionlist list <station>
radio-server actionlist remove <station> <nom>
```

Actions : `InsertMedia`, `InsertFromSource`, `InsertList`, `InsertHook count=3`, `PlayNext`, `Fade`, `Stop`, `SkipNext`, `Resume`,
`SetMode`, `TriggerCart`, `StopCarts`, `Log`, `RunList`.

## Diffusion

```bash
radio-server encoder add <station> <nom> [--kind icecast2|shoutcast] --host H --port P [--mount /live] --password X [--user source]
                     [--codec mp3|aac|opus|flac] [--bitrate 128] [--rate 48000] [--mono] [--stream-name ...] [--genre ...] [--url ...] [--public]
                     [--metadata off|immediate|delayed] [--delay 8] [--metadata-mount /radio]
                     [--source traite|brut] [--processor "..."] [--disabled]
radio-server encoder list <station>
radio-server encoder remove <station> <nom>
radio-server encoder enable|disable <station> <nom>
radio-server encoder test <station> <nom> [--seconds 20]
radio-server encoder relay <station> <nom> <montage|off>    # sortie relayée par le flux de secours
radio-server encoder listen [--port 8000] [--user source] [--password ...] [--strict]    # mini serveur Icecast de diagnostic
radio-server nowplaying <station> [--format "{artist} - {title}"] [--kinds Music,News] [--reset] [--text f] [--json f] [--xml f] [--webhook url]
```

`--metadata-mount -` efface le réglage.

## Stereo Tool

```bash
radio-server stereotool status <station>
radio-server stereotool enable <station> [--cmd /opt/stereotool/stereo_tool_cmd] [--port 8091] [--delay 2000] [--low-latency 0]
radio-server stereotool disable <station>
radio-server stereotool bypass <station> on|off
radio-server stereotool reduce <station> <dB>
radio-server stereotool sts <station> <fichier.sts> | --list | --restore <nom> | --export <fichier>
radio-server stereotool licence <station> [--clear]          # clé lue sur l'entrée standard
```

## Voice tracks et rapports

```bash
radio-server vt list <station> [--days 7]
radio-server vt purge <station> [--days 30]
radio-server vt register <station> <fichier.wav> [--by nom] [--title titre] [--after-log <ligne> | --before-log <ligne> | --over-log <ligne> --at <s> | --slot <ligne>]
radio-server vt clear <station> <ligne>                      # vide un emplacement de voice track
radio-server report summary <station> <yyyy-MM-dd> <yyyy-MM-dd>
radio-server report export <station> <de> <à> [--format csv|xml|sacem|sabam|suisa] [--out dossier]
```

## Comptes et TLS

```bash
radio-server user list
radio-server user show <login>
radio-server user add|set <login> [--password X] [--name "..."] [--allow DROITS] [--deny DROITS] [--clear] [--super|--no-super] [--disabled]
radio-server user enable|disable|remove <login>
radio-server user totp-reset <login>                         # téléphone perdu
radio-server tls fingerprint [--dir dossier]                 # empreinte SHA-256 du certificat de l'API
radio-server tls renew [--dir dossier]                       # nouveau certificat, puis redémarrer
```

`DROITS` : codes séparés par des virgules, joker et station en option, par exemple `antenne.*,piges.ecouter@RADIO`. Voir [Comptes et droits](comptes-droits.fr.md).

## Le service d'antenne

```bash
radio-server run [<station>] | run --all [--max-stations 10]
    [--minutes N] [--rate 48000] [--no-autoload] [--horizon 15] [--no-actions] [--no-encoders] [--vt-days 30]
    [--no-autogenerate] [--no-alerts] [--no-aircheck-s3]
    [--emergency-category CODE] [--silence-dbfs -50] [--silence-seconds 10]
    [--no-logger] [--logger-root dossier] [--logger-bitrate 128] [--logger-days 30]
    [--api-port 8080] [--api-bind 0.0.0.0] [--api-tls auto|off|/chemin/cert.pem] [--api-tls-port 8443] [--api-http public|local|off] [--no-api]
    [--gpio "COM3:9600:pupitre;/dev/ttyUSB0:115200:regie"]
    [--console dhd:<ip-console>[:2200][:dhd|:raw|:blocks16]] [--console-mapping console.json]
    [--gc-minutes N]
```

`run --all` tient toutes les stations actives de la base dans un même processus. `radio-server secours` lance le flux de secours, dans un processus à part : voir
[Flux de secours](../../kubernetes.fr.md#flux-de-secours).

## Variables

La plupart des options ont une variable `RADIO_*` équivalente : voir [Configuration](../../configuration.fr.md).
