# Sécurité

[English](SECURITY.md) · **Français**

## Signaler une faille

Ne pas ouvrir d'issue publique. Utiliser le [signalement privé](https://github.com/futurmedias-org/RadioPlayout/security/advisories/new) de GitHub (onglet *Security*, puis
*Report a vulnerability*) et indiquer :

- la version touchée, du serveur ou du poste ;
- ce que la faille permet, et avec quel droit de départ ;
- les étapes pour la reproduire.

*Please report vulnerabilities privately through the link above, in French or English.*

Les mainteneurs répondent dans le signalement, préparent la correction en privé, puis publient un avis avec la version corrigée. Votre nom y est cité si vous le souhaitez.

## Versions suivies

Seule la dernière version publiée reçoit des corrections de sécurité.

## Ce qui protège une installation

- L'API et l'administration ne s'ouvrent qu'aux studios : réseau local, VPN ou ingress avec TLS. Voir [TLS](docs/guide/administration/tls.fr.md).
- La double authentification est active par défaut et chaque compte ne reçoit que [les droits utiles](docs/guide/administration/comptes-droits.fr.md).
- Les ports des métriques et de l'interface de Stereo Tool n'ont pas de mot de passe : ils ne se publient jamais tels quels.
