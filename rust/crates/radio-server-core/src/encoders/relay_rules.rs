//! Porte de `Encoders/RelayRules.cs` : regles d'une sortie relayee (ADR-0051). Elle recopie un montage local sans le reencoder (ffmpeg -c copy), donc
//! tout doit deja etre identique. Verifiees a l'enregistrement (refus clair) et par le processus de secours avant de lancer le relais (un profil a pu
//! changer entre-temps).

use radio_contracts::text::{eq_ignore_case, is_blank};
use radio_contracts::{EncoderProfileDto, StreamCodec, StreamServerKind};
use radio_server_encoders::FfmpegStreamEncoder;

use super::encoder_profile_service::signal_label;

/// « /radio » depuis « radio » ou « /radio » ; `None` si vide ou « - », « off », « none » (relais retire).
pub fn normalize(mount: Option<&str>) -> Option<String> {
    let text = mount.unwrap_or_default().trim();
    (!matches!(text, "" | "-" | "off" | "none")).then(|| format!("/{}", text.trim_start_matches('/')))
}

/// Le montage local d'ou vient le flux : la sortie Icecast de la station qui l'alimente, sinon `None`.
pub fn find_source<'p>(profiles: &'p [EncoderProfileDto], mount: &str, target_id: i64) -> Option<&'p EncoderProfileDto> {
    profiles
        .iter()
        .filter(|p| p.id != target_id && p.server_kind == StreamServerKind::Icecast2 && normalize(Some(&p.mount)).as_deref() == Some(mount))
        .min_by_key(|p| p.id)
}

/// Raison de refuser le relais, en phrase d'operateur ; `None` s'il est possible.
pub fn refusal(target: &EncoderProfileDto, source: Option<&EncoderProfileDto>, mount: &str, source_is_relayed: bool) -> Option<String> {
    let Some(source) = source else {
        return Some(format!(
            "aucune sortie Icecast de cette station ne diffuse vers {mount} : le relais n'a rien à recopier."
        ));
    };
    if source.id == target.id {
        return Some("une sortie ne peut pas se relayer elle-même.".to_owned());
    }
    if source_is_relayed {
        return Some(format!(
            "la sortie « {} » ({mount}) est elle-même relayée : un relais recopie un montage alimenté par le serveur.",
            source.name
        ));
    }
    if !source.is_enabled {
        return Some(format!(
            "la sortie « {} » ({mount}) est désactivée : le relais n'a rien à recopier.",
            source.name
        ));
    }
    if same_endpoint(target, source) {
        return Some(format!("la cible du relais est le montage local {mount} lui-même."));
    }
    if !matches!(target.codec, StreamCodec::Mp3 | StreamCodec::Aac) {
        return Some(format!(
            "un relais ne prend que MP3 et AAC (cette sortie est en {}) : un flux Ogg ne se recopie pas tel quel d'une source à l'autre.",
            name(target.codec)
        ));
    }
    let mut differences = Vec::new();
    if target.codec != source.codec {
        differences.push(format!("codec {} / {}", name(target.codec), name(source.codec)));
    }
    if target.bitrate_kbps != source.bitrate_kbps {
        differences.push(format!("débit {} / {} kb/s", target.bitrate_kbps, source.bitrate_kbps));
    }
    if target.sample_rate != source.sample_rate {
        differences.push(format!("fréquence {} / {} Hz", target.sample_rate, source.sample_rate));
    }
    if target.channels != source.channels {
        differences.push(format!("canaux {} / {}", target.channels, source.channels));
    }
    if target.signal_source != source.signal_source {
        differences.push(format!(
            "signal {} / {}",
            signal_label(target.signal_source),
            signal_label(source.signal_source)
        ));
    }
    if !differences.is_empty() {
        return Some(format!(
            "rien n'est réencodé par un relais : « {} » doit avoir le même format que « {} » ({mount}). Différences (cible / source) : {}.",
            target.name,
            source.name,
            differences.join(", ")
        ));
    }
    if !is_blank(target.processor_command.as_deref()) || !is_blank(target.extra_ffmpeg_args.as_deref()) {
        return Some(format!(
            "« {} » a un processeur externe ou des arguments ffmpeg : rien n'est réencodé par un relais, ils ne s'appliqueraient plus.",
            target.name
        ));
    }
    None
}

fn name(codec: StreamCodec) -> String {
    codec.to_string().to_ascii_uppercase()
}

fn same_endpoint(a: &EncoderProfileDto, b: &EncoderProfileDto) -> bool {
    a.server_kind == b.server_kind
        && a.port == b.port
        && eq_ignore_case(&a.host, &b.host)
        && normalize(Some(&a.mount)) == normalize(Some(&b.mount))
}

/// Adresse du montage local lue par ffmpeg : celle de la sortie qui l'alimente.
pub fn input_url(source: &EncoderProfileDto) -> String {
    format!("http://{}:{}/{}", source.host, source.port, source.mount.trim_start_matches('/'))
}

/// Description d'une sortie relayee pour le journal et la ligne de commande (sans mot de passe).
pub fn describe(target: &EncoderProfileDto, mount: &str) -> String {
    let to = if target.server_kind == StreamServerKind::Icecast2 {
        &target.mount
    } else {
        ""
    };
    format!(
        "{} : {mount} -> {}:{}{to} ({})",
        target.name,
        target.host,
        target.port,
        FfmpegStreamEncoder::describe(target.codec, target.bitrate_kbps)
    )
}
