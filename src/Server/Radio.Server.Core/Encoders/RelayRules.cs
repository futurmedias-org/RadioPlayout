using Radio.Contracts;
using Radio.Server.Encoders;

namespace Radio.Server.Core.Encoders;

/// <summary>
/// Regles d'une sortie relayee (ADR-0051) : elle recopie un montage local sans le reencoder (ffmpeg -c copy), donc tout doit deja etre identique.
/// Verifiees a l'enregistrement (refus clair) et par le processus de secours avant de lancer le relais (un profil a pu changer entre-temps).
/// </summary>
public static class RelayRules
{
    /// <summary>« /radio » depuis « radio » ou « /radio » ; null si vide ou « - », « off », « none » (relais retire).</summary>
    public static string? Normalize(string? mount)
    {
        string text = (mount ?? "").Trim();
        if (text.Length == 0 || text is "-" or "off" or "none") return null;
        return "/" + text.TrimStart('/');
    }

    /// <summary>Le montage local d'ou vient le flux : la sortie Icecast de la station qui l'alimente, sinon null.</summary>
    public static EncoderProfileDto? FindSource(IEnumerable<EncoderProfileDto> profiles, string mount, long targetId)
        => profiles.Where(p => p.Id != targetId && p.ServerKind == StreamServerKind.Icecast2 && string.Equals(Normalize(p.Mount), mount, StringComparison.Ordinal)).OrderBy(p => p.Id).FirstOrDefault();

    /// <summary>Raison de refuser le relais, en phrase d'operateur ; null s'il est possible.</summary>
    public static string? Refusal(EncoderProfileDto target, EncoderProfileDto? source, string mount, bool sourceIsRelayed = false)
    {
        if (source is null) return $"aucune sortie Icecast de cette station ne diffuse vers {mount} : le relais n'a rien à recopier.";
        if (source.Id == target.Id) return "une sortie ne peut pas se relayer elle-même.";
        if (sourceIsRelayed) return $"la sortie « {source.Name} » ({mount}) est elle-même relayée : un relais recopie un montage alimenté par le serveur.";
        if (!source.IsEnabled) return $"la sortie « {source.Name} » ({mount}) est désactivée : le relais n'a rien à recopier.";
        if (SameEndpoint(target, source)) return $"la cible du relais est le montage local {mount} lui-même.";
        if (target.Codec is not (StreamCodec.Mp3 or StreamCodec.Aac))
            return $"un relais ne prend que MP3 et AAC (cette sortie est en {target.Codec.ToString().ToUpperInvariant()}) : un flux Ogg ne se recopie pas tel quel d'une source à l'autre.";
        var differences = new List<string>();
        if (target.Codec != source.Codec) differences.Add($"codec {Name(target.Codec)} / {Name(source.Codec)}");
        if (target.BitrateKbps != source.BitrateKbps) differences.Add($"débit {target.BitrateKbps} / {source.BitrateKbps} kb/s");
        if (target.SampleRate != source.SampleRate) differences.Add($"fréquence {target.SampleRate} / {source.SampleRate} Hz");
        if (target.Channels != source.Channels) differences.Add($"canaux {target.Channels} / {source.Channels}");
        if (target.SignalSource != source.SignalSource) differences.Add($"signal {EncoderProfileService.SignalLabel(target.SignalSource)} / {EncoderProfileService.SignalLabel(source.SignalSource)}");
        if (differences.Count > 0)
            return $"rien n'est réencodé par un relais : « {target.Name} » doit avoir le même format que « {source.Name} » ({mount}). Différences (cible / source) : {string.Join(", ", differences)}.";
        if (!string.IsNullOrWhiteSpace(target.ProcessorCommand) || !string.IsNullOrWhiteSpace(target.ExtraFfmpegArgs))
            return $"« {target.Name} » a un processeur externe ou des arguments ffmpeg : rien n'est réencodé par un relais, ils ne s'appliqueraient plus.";
        return null;
    }

    private static string Name(StreamCodec codec) => codec.ToString().ToUpperInvariant();

    private static bool SameEndpoint(EncoderProfileDto a, EncoderProfileDto b)
        => a.ServerKind == b.ServerKind && a.Port == b.Port && string.Equals(a.Host, b.Host, StringComparison.OrdinalIgnoreCase) && string.Equals(Normalize(a.Mount), Normalize(b.Mount), StringComparison.Ordinal);

    /// <summary>Adresse du montage local lue par ffmpeg : celle de la sortie qui l'alimente.</summary>
    public static string InputUrl(EncoderProfileDto source) => $"http://{source.Host}:{source.Port}/{source.Mount.TrimStart('/')}";

    /// <summary>Description d'une sortie relayee pour le journal et la ligne de commande (sans mot de passe).</summary>
    public static string Describe(EncoderProfileDto target, string mount) => $"{target.Name} : {mount} -> {target.Host}:{target.Port}{(target.ServerKind == StreamServerKind.Icecast2 ? target.Mount : "")} ({FfmpegStreamEncoder.Describe(target.Codec, target.BitrateKbps)})";
}
