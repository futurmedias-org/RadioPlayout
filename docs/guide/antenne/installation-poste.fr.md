# Installer le poste et se connecter

[English](installation-poste.md) · **Français**

Le poste s'installe depuis le serveur d'antenne, sans droits administrateur, puis se met à jour tout seul. Au premier contact, il
enregistre l'empreinte du certificat du serveur et refuse ensuite tout autre certificat.

## Prérequis

- Windows 10 ou 11, 64 bits, ou macOS sur Apple Silicon.
- Accès réseau au serveur : port **8443/tcp** sur un réseau local, ou l'adresse HTTPS de l'Ingress.
- Un compte sur le serveur, et l'application d'authentification de son téléphone (double authentification, active par défaut).
- Une carte son pour l'antenne et, de préférence, une seconde pour la pré-écoute au casque, réglées en 48 kHz.

## Installer

1. Dans un navigateur, ouvrir `https://<serveur>/admin/telecharger` et se connecter avec son compte. La page donne l'installateur de chaque système et ses étapes.
   Avec un certificat auto-signé, le navigateur avertit : c'est attendu.
2. Lancer l'installateur : ni droits administrateur ni .NET à installer. S'il n'est pas signé, Windows (SmartScreen) ou macOS (Gatekeeper) avertit au premier
   lancement ; la page de téléchargement dit quoi répondre.
3. Le poste démarre sur l'écran de connexion.

| Où ça vit sous Windows | Chemin |
|---|---|
| Programme (version active, paquets, `Update.exe`) | `%LocalAppData%\RadioPlayoutPoste\` |
| Réglages, cache, journaux, prises | `%LocalAppData%\RadioPlayout\` (jamais touché par l'installation ni la désinstallation) |
| Journal d'erreurs du poste | `%LocalAppData%\RadioPlayout\ui-errors.log` |

Sous macOS, les réglages sont dans `~/.local/share/RadioPlayout`. L'option `--settings-dir <dossier>` ou la variable `RADIO_SETTINGS_DIR` désigne un autre dossier,
par exemple pour un essai.

## Se connecter

1. **Serveur** : son adresse, `https://<serveur>:8443`. L'état de la liaison (chiffrée ou non) est écrit au-dessus du champ.
2. **Compte** : identifiant et mot de passe, puis **Se connecter** (Entrée). Le mot de passe n'est jamais conservé. **Rester connecté** garde la session sur ce
   poste : à laisser décoché sur un ordinateur partagé.
3. **Code du téléphone** : à la première connexion, l'écran guide pas à pas pour relier l'application ; ensuite, il demande seulement les six chiffres.
4. **L'antenne**, puis **le mode** : *Télécommande* (le serveur joue, ce poste le pilote) ou *Studio local* (ce poste joue sur sa carte son).
5. **Ouvrir l'antenne RADIO** (Entrée).

Une erreur s'écrit sous le champ qu'elle concerne et dit quoi faire : serveur injoignable, certificat refusé ou version incompatible sous
l'adresse ; identifiants refusés sous le mot de passe ; aucune station ou studio local refusé sous l'antenne.

## Le certificat du serveur (premier contact)

Le serveur présente un certificat auto-signé. Le poste applique la règle « confiance au premier contact », comme SSH :

1. Au premier contact, l'empreinte SHA-256 est **enregistrée** pour cette adresse (« Nouveau serveur : empreinte … enregistrée »).
2. Elle s'affiche dans **Paramètres › Connexion au serveur** : « Certificat du serveur : empreinte SHA-256 …, auto-signé, enregistré le … ».
   **La comparer une fois** à celle que donne l'administrateur (`radio-server tls fingerprint`).
3. Si elle change un jour, le poste **refuse** la connexion et l'écrit : « Le certificat du serveur a changé (…). Si le serveur a été
   réinstallé ou son certificat renouvelé, oubliez l'empreinte dans Paramètres › Connexion au serveur. »
4. Après un renouvellement voulu : Paramètres › Connexion au serveur › **Oublier l'empreinte** (agit tout de suite), puis reconnexion.

> [!NOTE]
> Un poste encore réglé sur `http://<serveur>:8080` lit `/api/health`, voit que le serveur propose TLS et **bascule tout seul** en
> `https://<serveur>:8443` en exigeant l'empreinte annoncée (« Connexion chiffrée activée »). Si le port 8443 est bloqué, il reste en http
> et l'écrit : « Connexion NON chiffrée : le serveur annonce TLS sur le port 8443 mais il est injoignable (pare-feu ?) ».

## Les mises à jour

- Le poste vérifie le flux `…/updates/` à chaque lancement, puis **toutes les 6 heures**, et à la demande (Paramètres › Mises à jour › « Vérifier maintenant »).
- Une version plus récente est téléchargée en silence. Sur l'écran de connexion : **Redémarrer pour mettre à jour** ou **Plus tard**.
- **Antenne ouverte : jamais de redémarrage.** La version s'applique à la fermeture du poste.
- Pas de réseau, flux absent : rien ne bloque, et Paramètres › Mises à jour dit ce qui a échoué.
- Lancé hors installateur (archive portable, sources) : pas de mise à jour automatique, Paramètres l'indique.

## La session

La session se renouvelle toute seule tant que le poste tourne. Le code du téléphone est redemandé à intervalle régulier, dans un volet qui ne coupe rien. Si la session
expire quand même, un bandeau propose **Se reconnecter** : l'antenne reste ouverte, et en studio local le poste continue de jouer. **Se déconnecter**, dans la barre de
titre, termine la session et rend d'abord l'antenne au serveur. Voir [Comptes et droits](../administration/comptes-droits.fr.md#la-session-du-poste).

## Mode démonstration

**Mode démonstration**, sur l'écran de connexion, ou l'option `--demo` au lancement, ouvre le poste sans serveur : l'antenne est simulée, la pré-écoute et le cartoucheur
jouent des sons de démonstration. La variable `RADIO_DEMO_MEDIA` désigne un dossier de fichiers audio à utiliser à la place.

Voir aussi : [Paramètres du poste](parametres.fr.md), [TLS de l'API](../administration/tls.fr.md),
[ADR-0037](../../adr/0037-installateur-windows-velopack.fr.md), [ADR-0039](../../adr/0039-tls-api.fr.md).
