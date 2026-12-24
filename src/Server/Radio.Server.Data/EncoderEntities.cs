using System.ComponentModel.DataAnnotations;
using Radio.Contracts;

namespace Radio.Server.Data;

/// <summary>Profil d'encodeur de flux d'une station (voir Radio.Contracts.EncoderProfileDto).</summary>
public sealed class EncoderProfileRow
{
    public long Id { get; set; }
    public int StationId { get; set; }
    [MaxLength(64)] public string Name { get; set; } = "";
    public bool IsEnabled { get; set; } = true;
    public StreamServerKind ServerKind { get; set; }
    [MaxLength(255)] public string Host { get; set; } = "localhost";
    public int Port { get; set; } = 8000;
    [MaxLength(128)] public string Mount { get; set; } = "/live";
    [MaxLength(64)] public string User { get; set; } = "source";
    [MaxLength(128)] public string Password { get; set; } = "";
    public StreamCodec Codec { get; set; } = StreamCodec.Mp3;
    public int BitrateKbps { get; set; } = 128;
    public int SampleRate { get; set; } = 48000;
    public int Channels { get; set; } = 2;
    [MaxLength(128)] public string? StreamName { get; set; }
    [MaxLength(256)] public string? Description { get; set; }
    [MaxLength(64)] public string? Genre { get; set; }
    [MaxLength(256)] public string? Url { get; set; }
    public bool IsPublic { get; set; }
    public MetadataMode MetadataMode { get; set; } = MetadataMode.Delayed;
    public int MetadataDelaySeconds { get; set; } = 8;
    [MaxLength(1024)] public string? ProcessorCommand { get; set; }
    [MaxLength(512)] public string? ExtraFfmpegArgs { get; set; }
    /// <summary>Mount Icecast qui recoit les titres quand ce n'est pas celui alimente (ADR-0040) ; null = le mount alimente.</summary>
    [MaxLength(128)] public string? MetadataMount { get; set; }
    /// <summary>Signal pris quand Stereo Tool est integre (ADR-0041) : traite (0, defaut, valeur de la base pour les anciennes lignes) ou brut (1).</summary>
    public EncoderSignalSource SignalSource { get; set; } = EncoderSignalSource.Processed;
    /// <summary>
    /// Sortie relayee (ADR-0051) : point de montage de l'Icecast local recopie tel quel (ffmpeg -c copy) vers cette cible par le processus de secours ;
    /// le serveur ne lance plus cet encodeur. Null = encodeur normal. Hors du contrat du poste : <see cref="Apply"/> n'y touche pas, une modification
    /// de la sortie depuis le poste ne defait pas le relais.
    /// </summary>
    [MaxLength(128)] public string? RelayFromMount { get; set; }
    public DateTime UpdatedAtUtc { get; set; } = DateTime.UtcNow;

    public EncoderProfileDto ToDto() => new(Id, StationId, Name, IsEnabled, ServerKind, Host, Port, Mount, User, Password, Codec, BitrateKbps, SampleRate, Channels,
        StreamName, Description, Genre, Url, IsPublic, MetadataMode, MetadataDelaySeconds, ProcessorCommand, ExtraFfmpegArgs, MetadataMount, SignalSource);

    public void Apply(EncoderProfileDto d)
    {
        Name = d.Name; IsEnabled = d.IsEnabled; ServerKind = d.ServerKind; Host = d.Host; Port = d.Port; Mount = d.Mount; User = d.User; Password = d.Password; Codec = d.Codec;
        BitrateKbps = d.BitrateKbps; SampleRate = d.SampleRate; Channels = d.Channels; StreamName = d.StreamName; Description = d.Description; Genre = d.Genre; Url = d.Url; IsPublic = d.IsPublic;
        MetadataMode = d.MetadataMode; MetadataDelaySeconds = d.MetadataDelaySeconds; ProcessorCommand = d.ProcessorCommand; ExtraFfmpegArgs = d.ExtraFfmpegArgs; MetadataMount = d.MetadataMount; SignalSource = d.SignalSource; UpdatedAtUtc = DateTime.UtcNow;
    }
}

/// <summary>Reglages now-playing d'une station (une ligne par station ; valeurs par defaut sinon).</summary>
public sealed class NowPlayingSettingsRow
{
    public int StationId { get; set; }
    [MaxLength(128)] public string TitleFormat { get; set; } = "{artist} - {title}";
    [MaxLength(128)] public string? DefaultDisplay { get; set; }
    /// <summary>Types d'elements qui mettent a jour le titre, separes par des virgules (Music par defaut).</summary>
    [MaxLength(128)] public string Kinds { get; set; } = "Music";
    public bool ResetOnOtherKinds { get; set; }
    [MaxLength(512)] public string? TextFile { get; set; }
    [MaxLength(512)] public string? JsonFile { get; set; }
    [MaxLength(512)] public string? XmlFile { get; set; }
    [MaxLength(512)] public string? WebhookUrl { get; set; }
    public DateTime UpdatedAtUtc { get; set; } = DateTime.UtcNow;
}
