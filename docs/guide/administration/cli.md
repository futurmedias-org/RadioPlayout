# Command-line reference

**English** · [Français](cli.fr.md)

`radio-server` is both the on-air service (`run`) and the administration tool. With no argument, it prints all its commands.
This page groups them by theme, from that built-in help, which is authoritative.

> [!NOTE]
> These commands are run inside the server container: see [Install the server](installation-serveur.md).
> Dates are local days of the station (`yyyy-MM-dd`); times are local times.

## Database, stations and settings

```bash
radio-server migrate                                         # applies the schema migrations (idempotent)
radio-server station add <code> <name> [--tz Europe/Paris] [--if-missing]
radio-server station list
radio-server station show <code>
radio-server station set <code> [--filler-short CODE,CODE|default] [--filler-long CODE,CODE|default] [--emergency-category CODE|default]
radio-server station set <code> [--auto-generate on|off] [--auto-generate-at 03:30] [--auto-generate-days 14] [--auto-generate-alert 7]
```

`station set` adjusts the fillers, the fallback and the automatic generation on the fly ("default" = default value).

## Library

```bash
radio-server category add <station> <code> <name> [--kind Music|Jingle|Ad|News|Voicetrack|Bed|Sweeper|Id] [--color #hex]
radio-server root add <station> <folder> [--kind Music] [--category CODE] [--no-recursive]
radio-server scan <station> [<folder>] [--no-analyze] [--force] [--watch] [--parallel N] [--keep-metadata]
radio-server analyze <file>                                  # loudness and markers, without a database
radio-server search <station> <text...> [--kind X] [--take N]
radio-server stats <station>
radio-server mask <station> <id> [--allow "lun,mar 6-9"] [--deny "all 0-5"] [--set <168 x 0/1>] [--clear]
radio-server mask import <station> <file>                    # lines "id;mask168"
radio-server stream add <station> <name> <url> [--duration 3600] [--category CODE]
radio-server command add <station> <name> --actions "InsertList list=PUB15; PlayNext" [--category CODE]
radio-server media delete <station> <id>... [--confirm]    # permanent deletion (item details and file); without --confirm: preview
radio-server media restore <station> <id>                   # puts an item that was taken off air back on air
```

## mAirList migration

```bash
radio-server migrate-mairlist <station> --source "<mAirList MySQL connection>" --root /srv/audio/radio \
  [--prefix "D:\mairlist"] [--mapping correspondance.json] [--screen-prefix ECRAN] [--dry-run] [--no-asrun] [--asrun-from yyyy-MM-dd] [--no-check-files]
radio-server clock screens <station> [--from-mairlist --source "<mAirList MySQL connection>"] [--mapping correspondance.json] [--screen-prefix ECRAN] [--dry-run]
```

Running `migrate-mairlist` again updates without duplicating. See [Running the migration](../../migration-mairlist.md).

## Scheduling

```bash
radio-server program demo <station> [--code STD]             # standard clock + full weekly grid
radio-server program clocks <station>                        # clocks, weekly grid, exceptions, rules
radio-server program grid <station> <day|all> <hour|6-9|all> <clock|none> [--rotation w1of2|month-first] [--list PUB15] [--sequence CODE|none]
radio-server program exception <station> <yyyy-MM-dd> <hour|day> <clock> [--note ...]
radio-server program sequences <station>
radio-server program sequence set <station> <code> [--name X] --b1 CAT,CAT,... [--b2 ...] [--b3 ...]
radio-server program sequence import <station> <file.csv>    # "CODE;Name;block;CAT1,CAT2,..."
radio-server program lists <station>
radio-server program list add <station> <code> [--name X] [--minute 15] [--target 80]
radio-server program list remove <station> <code>
radio-server program rules <station> [--artist 60] [--title 180] [--album 30] [--track 180] [--window 15] [--tolerance 30] [--slow on|off]
                       [--max-penalty 0] [--p-track 100] [--p-title 80] [--p-artist 50] [--p-album 20] [--p-energy 10]
radio-server program category-rules <station>
radio-server program category-rule <station> <CODE> [--title N|none] [--artist N|none] [--track N|none] [--album N|none] [--max-per-hour N|none] [--max-penalty N|none] [--clear]
```

## Campaigns

```bash
radio-server program campaigns <station> [--all]
radio-server program campaign add <station> <name> --media ID --from yyyy-MM-dd --to yyyy-MM-dd [--priority 0] [--advertiser X] [--inactive]
radio-server program campaign book|unbook <station> <id|name> <day|all> <hour|6-9|all> [--list PUB15] [--count 1]
radio-server program campaign report <station> <id|name> [--from yyyy-MM-dd] [--to yyyy-MM-dd]
radio-server program campaign remove <station> <id|name>
radio-server program campaign import <station> <file.csv>
```

## Generation and LOG

```bash
radio-server program preview <station> <yyyy-MM-dd> [<hours>=24] [--list X]
radio-server program generate <station> [<yyyy-MM-dd> [<hours>=24]] [--seed N] [--keep] [--keep-manual] [--list X]
radio-server program log <station> <yyyy-MM-dd> [<hour>] [--list X]
radio-server program vt <station> [--date yyyy-MM-dd] [--days 1]    # voices to prepare, hour by hour
radio-server program replace <station> <line> [--item ID]
radio-server program remove <station> <line>
radio-server program move <station> <line> <position>
radio-server program export <station> <yyyy-MM-dd> <hour> [--format xml|m3u] [--out file] [--list X]
radio-server program import <station> <yyyy-MM-dd> <hour> <file> [--list X]
radio-server program load <station> [--horizon 15]           # loads the planned hours into the playlist
radio-server playlist fill <station> [--count N] [--hard HH:mm]
radio-server playlist show <station>
```

`program generate` without `--list` generates **all the lists** (breaks first); `--list MAIN` the main one only; only one generation at a time per
station (waits 2 min at most).

## Events and actions

```bash
radio-server event list <station>
radio-server event add <station> <name> (--at HH:mm[:ss] | --hourly 0,20,40 [--hours 6-9] | --once yyyy-MM-ddTHH:mm)
                  [--days lun,mar|we|all] [--from yyyy-MM-dd] [--to yyyy-MM-dd] [--lead 60] [--disabled] --actions "InsertMedia id=12 timing=Hard; PlayNext"
radio-server event remove <station> <name>
radio-server event test <station> <name> [--count 5]
radio-server event export <station> <file>
radio-server event import <station> <file> [--replace]
radio-server binding add <station> <Button|Hotkey|Gpio|Rest|ItemStart|ItemEnd|Silence|Startup|ModeChanged> <key> [--name X] --actions "..."
radio-server binding list <station>
radio-server binding remove <station> <id>
radio-server actionlist add <station> <name> --actions "..."
radio-server actionlist list <station>
radio-server actionlist remove <station> <name>
```

Actions: `InsertMedia`, `InsertFromSource`, `InsertList`, `InsertHook count=3`, `PlayNext`, `Fade`, `Stop`, `SkipNext`, `Resume`,
`SetMode`, `TriggerCart`, `StopCarts`, `Log`, `RunList`.

## Broadcast

```bash
radio-server encoder add <station> <name> [--kind icecast2|shoutcast] --host H --port P [--mount /live] --password X [--user source]
                     [--codec mp3|aac|opus|flac] [--bitrate 128] [--rate 48000] [--mono] [--stream-name ...] [--genre ...] [--url ...] [--public]
                     [--metadata off|immediate|delayed] [--delay 8] [--metadata-mount /radio]
                     [--source traite|brut] [--processor "..."] [--disabled]
radio-server encoder list <station>
radio-server encoder remove <station> <name>
radio-server encoder enable|disable <station> <name>
radio-server encoder test <station> <name> [--seconds 20]
radio-server encoder relay <station> <name> <mount|off>     # output relayed by the fallback stream
radio-server encoder listen [--port 8000] [--user source] [--password ...] [--strict]    # diagnostic mini Icecast server
radio-server nowplaying <station> [--format "{artist} - {title}"] [--kinds Music,News] [--reset] [--text f] [--json f] [--xml f] [--webhook url]
```

`--metadata-mount -` clears the setting.

## Stereo Tool

```bash
radio-server stereotool status <station>
radio-server stereotool enable <station> [--cmd /opt/stereotool/stereo_tool_cmd] [--port 8091] [--delay 2000] [--low-latency 0]
radio-server stereotool disable <station>
radio-server stereotool bypass <station> on|off
radio-server stereotool reduce <station> <dB>
radio-server stereotool sts <station> <file.sts> | --list | --restore <name> | --export <file>
radio-server stereotool licence <station> [--clear]          # key read from standard input
```

## Voice tracks and reports

```bash
radio-server vt list <station> [--days 7]
radio-server vt purge <station> [--days 30]
radio-server vt register <station> <file.wav> [--by name] [--title title] [--after-log <line> | --before-log <line> | --over-log <line> --at <s> | --slot <line>]
radio-server vt clear <station> <line>                       # empties a voice track slot
radio-server report summary <station> <yyyy-MM-dd> <yyyy-MM-dd>
radio-server report export <station> <from> <to> [--format csv|xml|sacem|sabam|suisa] [--out folder]
```

## Accounts and TLS

```bash
radio-server user list
radio-server user show <login>
radio-server user add|set <login> [--password X] [--name "..."] [--allow PERMISSIONS] [--deny PERMISSIONS] [--clear] [--super|--no-super] [--disabled]
radio-server user enable|disable|remove <login>
radio-server user totp-reset <login>                         # lost phone
radio-server tls fingerprint [--dir folder]                  # SHA-256 fingerprint of the API certificate
radio-server tls renew [--dir folder]                        # new certificate, then restart
```

`PERMISSIONS`: comma-separated codes, with an optional wildcard and station, for example `antenne.*,piges.ecouter@RADIO`. See [Accounts and permissions](comptes-droits.md).

## The on-air service

```bash
radio-server run [<station>] | run --all [--max-stations 10]
    [--minutes N] [--rate 48000] [--no-autoload] [--horizon 15] [--no-actions] [--no-encoders] [--vt-days 30]
    [--no-autogenerate] [--no-alerts] [--no-aircheck-s3]
    [--emergency-category CODE] [--silence-dbfs -50] [--silence-seconds 10]
    [--no-logger] [--logger-root folder] [--logger-bitrate 128] [--logger-days 30]
    [--api-port 8080] [--api-bind 0.0.0.0] [--api-tls auto|off|/path/cert.pem] [--api-tls-port 8443] [--api-http public|local|off] [--no-api]
    [--gpio "COM3:9600:pupitre;/dev/ttyUSB0:115200:regie"]
    [--console dhd:<console-ip>[:2200][:dhd|:raw|:blocks16]] [--console-mapping console.json]
    [--gc-minutes N]
```

`run --all` runs all the active stations of the database in a single process. `radio-server secours` starts the fallback stream, in a separate process: see
[Fallback stream](../../kubernetes.md#fallback-stream).

## Variables

Most options have an equivalent `RADIO_*` variable: see [Configuration](../../configuration.md).
