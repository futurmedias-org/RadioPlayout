{{/* Noms, étiquettes et valeurs dérivées du chart radio-server. */}}

{{- define "radio-server.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" }}
{{- end }}

{{- define "radio-server.fullname" -}}
{{- if .Values.fullnameOverride }}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- $name := default .Chart.Name .Values.nameOverride }}
{{- if contains $name .Release.Name }}
{{- .Release.Name | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" }}
{{- end }}
{{- end }}
{{- end }}

{{/* Noms des composants (tronqués pour garder la place du suffixe). */}}
{{- define "radio-server.mariadb.fullname" -}}
{{- printf "%s-mariadb" (include "radio-server.fullname" . | trunc 55 | trimSuffix "-") }}
{{- end }}

{{- define "radio-server.icecast.fullname" -}}
{{- printf "%s-icecast" (include "radio-server.fullname" . | trunc 55 | trimSuffix "-") }}
{{- end }}

{{- define "radio-server.metrics.fullname" -}}
{{- printf "%s-metrics" (include "radio-server.fullname" . | trunc 55 | trimSuffix "-") }}
{{- end }}

{{- define "radio-server.secours.fullname" -}}
{{- printf "%s-secours" (include "radio-server.fullname" . | trunc 55 | trimSuffix "-") }}
{{- end }}

{{- define "radio-server.chart" -}}
{{- printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" | trunc 63 | trimSuffix "-" }}
{{- end }}

{{- define "radio-server.labels" -}}
{{- if not (kindIs "string" (.Values.image.tag | default "")) }}
{{- fail (printf "image.tag doit être une chaîne : mettez-le entre guillemets (tag: \"%v\"), sinon un commit tout en chiffres devient un nombre" .Values.image.tag) }}
{{- end }}
helm.sh/chart: {{ include "radio-server.chart" . }}
{{ include "radio-server.selectorLabels" . }}
app.kubernetes.io/version: {{ .Values.image.tag | default .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
app.kubernetes.io/part-of: radio-playout
{{- end }}

{{- define "radio-server.selectorLabels" -}}
app.kubernetes.io/name: {{ include "radio-server.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end }}

{{/*
Étiquettes du gabarit de pod d'un composant qui doit survivre à une mise à jour du serveur (Icecast, MariaDB, flux de secours, ADR-0051) :
ni la version (le tag du serveur), ni helm.sh/chart (la version du chart suit celle du serveur) ; toute valeur qui change ici recrée le pod.
*/}}
{{- define "radio-server.stablePodLabels" -}}
{{ include "radio-server.selectorLabels" . }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
app.kubernetes.io/part-of: radio-playout
{{- end }}

{{/* Sélecteurs par composant (la base et Icecast partagent name / instance). */}}
{{- define "radio-server.serverSelectorLabels" -}}
{{ include "radio-server.selectorLabels" . }}
app.kubernetes.io/component: server
{{- end }}

{{- define "radio-server.mariadbSelectorLabels" -}}
{{ include "radio-server.selectorLabels" . }}
app.kubernetes.io/component: mariadb
{{- end }}

{{- define "radio-server.icecastSelectorLabels" -}}
{{ include "radio-server.selectorLabels" . }}
app.kubernetes.io/component: icecast
{{- end }}

{{- define "radio-server.secoursSelectorLabels" -}}
{{ include "radio-server.selectorLabels" . }}
app.kubernetes.io/component: secours
{{- end }}

{{- define "radio-server.serviceAccountName" -}}
{{- if .Values.serviceAccount.create }}
{{- default (include "radio-server.fullname" .) .Values.serviceAccount.name }}
{{- else }}
{{- default "default" .Values.serviceAccount.name }}
{{- end }}
{{- end }}

{{- define "radio-server.image" -}}
{{- printf "%s:%s" .Values.image.repository (.Values.image.tag | default .Chart.AppVersion | toString) }}
{{- end }}

{{/*
Valeur d'un secret généré une fois puis conservé : relue dans le secret existant (lookup, helm install / upgrade), sinon tirée au hasard.
Avec « helm template » (Argo CD, Flux en rendu côté client), lookup ne voit rien : fournir les secrets existants (existingSecret).
Paramètres : dict "ctx" . "secret" "nom-du-secret" "key" "nom-de-clé". Résultat encodé en base64.
*/}}
{{- define "radio-server.generatedSecretValue" -}}
{{- $existing := lookup "v1" "Secret" .ctx.Release.Namespace .secret }}
{{- if and $existing $existing.data (hasKey $existing.data .key) }}
{{- index $existing.data .key }}
{{- else }}
{{- randAlphaNum 32 | b64enc }}
{{- end }}
{{- end }}

{{/* Secret généré par le chart nécessaire ? (mots de passe MariaDB, administrateur initial) */}}
{{- define "radio-server.needsGeneratedSecret" -}}
{{- if or (and .Values.mariadb.enabled (not .Values.mariadb.auth.existingSecret)) (not .Values.admin.existingSecret) }}true{{- end }}
{{- end }}

{{- define "radio-server.mariadbSecretName" -}}
{{- .Values.mariadb.auth.existingSecret | default (include "radio-server.fullname" .) }}
{{- end }}

{{- define "radio-server.adminSecretName" -}}
{{- .Values.admin.existingSecret | default (include "radio-server.fullname" .) }}
{{- end }}

{{- define "radio-server.adminSecretKey" -}}
{{- if .Values.admin.existingSecret }}{{ .Values.admin.passwordKey }}{{ else }}admin-password{{ end }}
{{- end }}

{{- define "radio-server.icecastSecretName" -}}
{{- .Values.icecast.existingSecret | default (include "radio-server.icecast.fullname" .) }}
{{- end }}

{{- define "radio-server.dataClaimName" -}}
{{- .Values.persistence.existingClaim | default (printf "%s-data" (include "radio-server.fullname" .)) }}
{{- end }}

{{/* Un ingress du chart est-il actif ? */}}
{{- define "radio-server.anyIngress" -}}
{{- if or .Values.ingress.enabled .Values.adminIngress.enabled .Values.stereoToolIngress.enabled }}true{{- end }}
{{- end }}

{{/* RADIO_TRUSTED_PROXIES : liste donnée, sinon réseaux privés quand seul le contrôleur d'ingress joint le pod, sinon vide. */}}
{{- define "radio-server.trustedProxies" -}}
{{- if .Values.api.trustedProxies }}
{{- join "," .Values.api.trustedProxies }}
{{- else if and (eq (include "radio-server.anyIngress" .) "true") .Values.networkPolicy.enabled }}
{{- "10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,100.64.0.0/10" }}
{{- end }}
{{- end }}

{{/* Interface web de Stereo Tool exposée sur un port du pod ? */}}
{{- define "radio-server.stereoToolUi" -}}
{{- if and .Values.stereoTool.enabled (gt (int .Values.stereoTool.uiPort) 0) }}true{{- end }}
{{- end }}

{{/* Hôte de l'interface Stereo Tool derrière l'ingress (stereoToolIngress) : le sien, sinon celui de l'hôte d'administration. */}}
{{- define "radio-server.stereoToolHost" -}}
{{- .Values.stereoToolIngress.host | default .Values.adminIngress.host -}}
{{- end }}

{{/* Mode plusieurs stations (station.mode: all, ADR-0049) ? */}}
{{- define "radio-server.multiStation" -}}
{{- if eq (toString .Values.station.mode) "all" }}true{{- end }}
{{- end }}

{{/* RADIO_STATIONS en mode all : « * » (toutes les stations actives) ou la liste stations.codes. */}}
{{- define "radio-server.stationsSelection" -}}
{{- if .Values.stations.codes }}{{ join "," .Values.stations.codes }}{{ else }}*{{ end }}
{{- end }}

{{/*
Flux de secours (ADR-0051) : stations couvertes, secours.stations, sinon stations.codes en mode all, sinon station.code en mode single.
Résultat : liste YAML de codes, vide si le secours est désactivé. En mode all sans liste, la validation refuse le rendu : Icecast n'a pas de
repli par motif, chaque point de montage doit être nommé dans icecast.xml.
*/}}
{{- define "radio-server.secoursStations" -}}
{{- if .Values.secours.enabled }}
{{- if .Values.secours.stations }}
{{- toYaml .Values.secours.stations }}
{{- else if eq (include "radio-server.multiStation" .) "true" }}
{{- with .Values.stations.codes }}{{ toYaml . }}{{ end }}
{{- else }}
{{- toYaml (list .Values.station.code) }}
{{- end }}
{{- end }}
{{- end }}

{{/* Points de montage des stations couvertes par le secours : /<code en minuscules> (liste YAML). */}}
{{- define "radio-server.secoursMounts" -}}
{{- $mounts := list }}
{{- range (include "radio-server.secoursStations" . | fromYamlArray) }}
{{- $mounts = append $mounts (printf "/%s" (lower (toString .))) }}
{{- end }}
{{- if $mounts }}{{ toYaml $mounts }}{{ end }}
{{- end }}

{{/* Image du flux de secours : son propre tag, jamais image.tag (la validation refuse un tag vide). */}}
{{- define "radio-server.secoursImage" -}}
{{- printf "%s:%s" (.Values.secours.image.repository | default .Values.image.repository) (.Values.secours.image.tag | toString) }}
{{- end }}

{{/* Variables RADIO_ICECAST_* remplies par le chart : Icecast intégré et sorties automatiques actives. */}}
{{- define "radio-server.icecastAuto" -}}
{{- if and .Values.icecast.enabled .Values.icecast.autoEncoders }}true{{- end }}
{{- end }}

{{/* RADIO_ICECAST_PUBLIC_URL : icecast.publicUrl, sinon l'hôte de l'ingress du flux, sinon rien. */}}
{{- define "radio-server.icecastPublicUrl" -}}
{{- if .Values.icecast.publicUrl }}
{{- .Values.icecast.publicUrl | trimSuffix "/" }}
{{- else if .Values.icecast.ingress.enabled }}
{{- printf "%s://%s" (ternary "https" "http" .Values.icecast.ingress.tls.enabled) .Values.icecast.ingress.host }}
{{- end }}
{{- end }}

{{/* Points de montage exacts publiés par l'ingress du flux (liste YAML) ; vide en mode all sans liste (expression régulière). */}}
{{- define "radio-server.streamMounts" -}}
{{- if .Values.icecast.ingress.mounts }}
{{- toYaml .Values.icecast.ingress.mounts }}
{{- else if ne (include "radio-server.multiStation" .) "true" }}
{{- toYaml (list (printf "/%s" (lower .Values.station.code))) }}
{{- end }}
{{- end }}

{{/* Nom du port des sondes dans le conteneur (port dédié, ou celui de l'API). */}}
{{- define "radio-server.probePortName" -}}
{{- if gt (int .Values.probes.port) 0 }}probes{{ else }}http{{ end }}
{{- end }}

{{/* Annotations d'un ingress : valeurs par défaut ingress-nginx, cert-manager, puis celles de l'utilisateur (prioritaires). */}}
{{- define "radio-server.ingressAnnotations" -}}
{{- $out := dict }}
{{- if and .nginxDefaults (eq (toString .className) "nginx") }}
{{- $_ := set $out "nginx.ingress.kubernetes.io/proxy-body-size" "0" }}
{{- $_ := set $out "nginx.ingress.kubernetes.io/proxy-request-buffering" "off" }}
{{- $_ := set $out "nginx.ingress.kubernetes.io/proxy-buffering" "off" }}
{{- $_ := set $out "nginx.ingress.kubernetes.io/proxy-read-timeout" "3600" }}
{{- $_ := set $out "nginx.ingress.kubernetes.io/proxy-send-timeout" "3600" }}
{{- end }}
{{- if .clusterIssuer }}
{{- $_ := set $out "cert-manager.io/cluster-issuer" .clusterIssuer }}
{{- end }}
{{- range $k, $v := .extra }}
{{- $_ := set $out $k ($v | toString) }}
{{- end }}
{{- if $out }}
{{- toYaml $out }}
{{- end }}
{{- end }}

{{/* Validations : erreurs lisibles avant tout rendu. */}}
{{- define "radio-server.validate" -}}
{{- $type := .Values.media.type }}
{{- if and (eq $type "existingClaim") (not .Values.media.existingClaim) }}
{{- fail "media.type existingClaim : renseigner media.existingClaim (nom de la PVC de la médiathèque)" }}
{{- end }}
{{- if and (eq $type "nfs") (or (not .Values.media.nfs.server) (not .Values.media.nfs.path)) }}
{{- fail "media.type nfs : renseigner media.nfs.server et media.nfs.path" }}
{{- end }}
{{- if and (eq $type "smb") (or (not .Values.media.smb.source) (not .Values.media.smb.secretName)) }}
{{- fail "media.type smb : renseigner media.smb.source (//serveur/partage) et media.smb.secretName (secret username / password)" }}
{{- end }}
{{- if and (eq $type "hostPath") (not .Values.media.hostPath.path) }}
{{- fail "media.type hostPath : renseigner media.hostPath.path (dossier du nœud)" }}
{{- end }}
{{- if not .Values.mariadb.enabled }}
{{- if and (not .Values.externalDatabase.connectionStringSecret) (or (not .Values.externalDatabase.host) (not .Values.externalDatabase.existingSecret)) }}
{{- fail "mariadb.enabled false : renseigner externalDatabase.host et externalDatabase.existingSecret (mot de passe), ou externalDatabase.connectionStringSecret" }}
{{- end }}
{{- end }}
{{- $src := .Values.stereoTool.binary.source }}
{{- if and .Values.stereoTool.enabled (eq $src "existingClaim") (not .Values.stereoTool.binary.existingClaim) }}
{{- fail "stereoTool.binary.source existingClaim : renseigner stereoTool.binary.existingClaim" }}
{{- end }}
{{- if and .Values.stereoTool.enabled (eq $src "hostPath") (not .Values.stereoTool.binary.hostPath) }}
{{- fail "stereoTool.binary.source hostPath : renseigner stereoTool.binary.hostPath (dossier du nœud qui contient stereo_tool_cmd)" }}
{{- end }}
{{- if and .Values.ingress.enabled (not .Values.ingress.host) }}
{{- fail "ingress.enabled : renseigner ingress.host" }}
{{- end }}
{{- if and .Values.adminIngress.enabled (not .Values.adminIngress.host) }}
{{- fail "adminIngress.enabled : renseigner adminIngress.host" }}
{{- end }}
{{- if .Values.oidc.enabled }}
{{- if or (not .Values.oidc.issuer) (not .Values.oidc.emailDomain) (not .Values.oidc.clients) }}
{{- fail "oidc.enabled : renseigner oidc.issuer, oidc.emailDomain et au moins une application dans oidc.clients" }}
{{- end }}
{{- $oidcIds := list }}
{{- range .Values.oidc.clients }}{{ $oidcIds = append $oidcIds .id }}{{ end }}
{{- if ne (len $oidcIds) (len (uniq $oidcIds)) }}
{{- fail (printf "oidc.clients : identifiants en double (%v)" $oidcIds) }}
{{- end }}
{{- end }}
{{- if .Values.stereoToolIngress.enabled }}
{{- if ne (include "radio-server.stereoToolUi" .) "true" }}
{{- fail "stereoToolIngress.enabled exige stereoTool.enabled (et stereoTool.uiPort > 0)" }}
{{- end }}
{{- $stHost := include "radio-server.stereoToolHost" . }}
{{- if not $stHost }}
{{- fail "stereoToolIngress.enabled : renseigner stereoToolIngress.host ou adminIngress.host" }}
{{- end }}
{{- /* La connexion (auth-signin par défaut : https://<hôte>/admin/login) doit être servie sur ce même hôte : le cookie de session ne passe pas d'un hôte à l'autre. */}}
{{- $adminOnHost := or (and .Values.adminIngress.enabled (eq $stHost .Values.adminIngress.host)) (and .Values.ingress.enabled (eq $stHost .Values.ingress.host)) }}
{{- if and (not .Values.stereoToolIngress.authSignin) (not $adminOnHost) }}
{{- fail (printf "stereoToolIngress : /admin n'est pas routé sur %s (activer adminIngress avec ce même hôte, ou utiliser l'hôte de l'ingress des postes) ; la session de l'administration web ne passe pas d'un hôte à l'autre" $stHost) }}
{{- end }}
{{- end }}
{{- $ports := list (int .Values.api.port) }}
{{- if .Values.api.tls.enabled }}{{ $ports = append $ports (int .Values.api.tls.port) }}{{ end }}
{{- if gt (int .Values.probes.port) 0 }}{{ $ports = append $ports (int .Values.probes.port) }}{{ end }}
{{- if eq (include "radio-server.stereoToolUi" .) "true" }}{{ $ports = append $ports (int .Values.stereoTool.uiPort) }}{{ end }}
{{- if .Values.metrics.enabled }}{{ $ports = append $ports (int .Values.metrics.port) }}{{ end }}
{{- if ne (len $ports) (len (uniq $ports)) }}
{{- fail (printf "api.port, api.tls.port, probes.port, stereoTool.uiPort et metrics.port doivent être distincts (%v)" $ports) }}
{{- end }}
{{- if not .Values.metrics.enabled }}
{{- if .Values.metrics.serviceMonitor.enabled }}{{ fail "metrics.serviceMonitor.enabled exige metrics.enabled" }}{{ end }}
{{- if .Values.metrics.prometheusRule.enabled }}{{ fail "metrics.prometheusRule.enabled exige metrics.enabled" }}{{ end }}
{{- if .Values.metrics.grafanaDashboard.enabled }}{{ fail "metrics.grafanaDashboard.enabled exige metrics.enabled" }}{{ end }}
{{- end }}
{{- if and .Values.persistence.enabled (not .Values.persistence.existingClaim) (not .Values.persistence.size) }}
{{- fail "persistence.size : taille du volume de données requise" }}
{{- end }}
{{- if not (has (toString .Values.station.mode) (list "single" "all")) }}
{{- fail (printf "station.mode : single ou all (pas « %s »)" (toString .Values.station.mode)) }}
{{- end }}
{{- if lt (int .Values.stations.max) 1 }}
{{- fail "stations.max : 1 au moins" }}
{{- end }}
{{- $iceIng := .Values.icecast.ingress }}
{{- if $iceIng.enabled }}
{{- if not .Values.icecast.enabled }}
{{- fail "icecast.ingress.enabled exige icecast.enabled (l'Icecast du chart)" }}
{{- end }}
{{- if not $iceIng.host }}
{{- fail "icecast.ingress.enabled : renseigner icecast.ingress.host" }}
{{- end }}
{{- if not (has (toString $iceIng.controller) (list "ingress-nginx" "nginx-inc" "other")) }}
{{- fail "icecast.ingress.controller : ingress-nginx, nginx-inc ou other" }}
{{- end }}
{{- if and (eq (toString $iceIng.controller) "other") (not $iceIng.mounts) (eq (include "radio-server.multiStation" .) "true") }}
{{- fail "icecast.ingress : en mode all avec controller other, lister les points de montage dans icecast.ingress.mounts (l'expression régulière exige ingress-nginx ou nginx-inc)" }}
{{- end }}
{{- if and .Values.ingress.enabled (eq $iceIng.host .Values.ingress.host) }}
{{- fail "icecast.ingress.host doit différer de ingress.host : le flux public n'est jamais servi sur l'hôte des postes et de l'administration" }}
{{- end }}
{{- end }}
{{- if .Values.secours.enabled }}
{{- if not .Values.icecast.enabled }}
{{- fail "secours.enabled exige icecast.enabled : le repli (fallback-mount) se règle sur l'Icecast du chart" }}
{{- end }}
{{- if not (kindIs "string" .Values.secours.image.tag) }}
{{- fail (printf "secours.image.tag doit être une chaîne : mettez-le entre guillemets (tag: \"%v\"), sinon un commit tout en chiffres devient un nombre" .Values.secours.image.tag) }}
{{- end }}
{{- if not .Values.secours.image.tag }}
{{- fail "secours.enabled : renseigner secours.image.tag. Il est volontairement distinct de image.tag : c'est ce qui permet au secours de survivre à une mise à jour du serveur (docs/kubernetes.md, « Flux de secours »)" }}
{{- end }}
{{- if not (include "radio-server.secoursStations" . | fromYamlArray) }}
{{- fail "secours.enabled en mode all : lister les stations dans secours.stations ou stations.codes (chaque point de montage doit être nommé dans icecast.xml, Icecast n'a pas de repli par motif)" }}
{{- end }}
{{- end }}
{{- end }}

{{/*
Variables de la base : RADIO_DB (chaîne de connexion MySqlConnector). Le mot de passe vient d'un secret (DB_PASSWORD, sans préfixe RADIO_)
et s'insère par l'expansion $(DB_PASSWORD) de Kubernetes, entre guillemets (« ; » et « ' » admis) : jamais en clair dans un objet.
*/}}
{{- define "radio-server.databaseEnv" -}}
{{- if .Values.mariadb.enabled }}
- name: DB_PASSWORD
  valueFrom:
    secretKeyRef:
      name: {{ include "radio-server.mariadbSecretName" . }}
      key: mariadb-password
- name: RADIO_DB
  value: {{ printf "Server=%s;Port=3306;Database=%s;User=%s;Password=\"$(DB_PASSWORD)\";CharSet=utf8mb4" (include "radio-server.mariadb.fullname" .) .Values.mariadb.database .Values.mariadb.username | quote }}
{{- else if .Values.externalDatabase.connectionStringSecret }}
- name: RADIO_DB
  valueFrom:
    secretKeyRef:
      name: {{ .Values.externalDatabase.connectionStringSecret }}
      key: {{ .Values.externalDatabase.connectionStringKey }}
{{- else }}
- name: DB_PASSWORD
  valueFrom:
    secretKeyRef:
      name: {{ .Values.externalDatabase.existingSecret }}
      key: {{ .Values.externalDatabase.passwordKey }}
- name: RADIO_DB
  value: {{ printf "Server=%s;Port=%v;Database=%s;User=%s;Password=\"$(DB_PASSWORD)\"%s" .Values.externalDatabase.host .Values.externalDatabase.port .Values.externalDatabase.database .Values.externalDatabase.username (ternary (printf ";%s" (.Values.externalDatabase.options | trimPrefix ";")) "" (ne (toString .Values.externalDatabase.options) "")) | quote }}
{{- end }}
{{- end }}

{{/* Identité dans le verrou d'antenne : nom de la release (stable) ou nom du pod (instanceId: pod). */}}
{{- define "radio-server.instanceIdEnv" -}}
{{- if eq (toString .Values.instanceId) "pod" }}
- name: RADIO_INSTANCE_ID
  valueFrom:
    fieldRef:
      fieldPath: metadata.name
{{- else }}
- name: RADIO_INSTANCE_ID
  value: {{ .Values.instanceId | default (include "radio-server.fullname" .) | quote }}
{{- end }}
{{- end }}

{{/* Applications déclarées (OIDC, ADR-0058) : RADIO_OIDC_CLIENTS, sans aucun secret ; chacun est un fichier du volume oidc-secrets. */}}
{{- define "radio-server.oidcClients" -}}
{{- $clients := list }}
{{- range .Values.oidc.clients }}
{{- $client := dict "id" .id "redirectUri" .redirectUri "secretFile" (printf "/etc/radio-server/oidc/%s" .id) }}
{{- with .minRole }}{{ $_ := set $client "minRole" . }}{{ end }}
{{- with .label }}{{ $_ := set $client "label" . }}{{ end }}
{{- with .url }}{{ $_ := set $client "url" . }}{{ end }}
{{- $clients = append $clients $client }}
{{- end }}
{{- toJson $clients }}
{{- end }}
