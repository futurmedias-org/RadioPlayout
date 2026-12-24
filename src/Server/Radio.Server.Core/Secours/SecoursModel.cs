using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Radio.Server.Encoders;

namespace Radio.Server.Core.Secours;

/// <summary>Reglages du processus de secours (ADR-0051). Les delais par defaut sont ceux de la production ; les tests les raccourcissent.</summary>
public sealed record SecoursOptions
{
    /// <summary>Suffixe du montage de secours : /radio-secours pour /radio.</summary>
    public const string MountSuffix = "-secours";

    public required string FfmpegPath { get; init; }
    /// <summary>Codes des stations couvertes ; null = toutes les stations actives de la base.</summary>
    public IReadOnlyList<string>? StationCodes { get; init; }
    /// <summary>Icecast maison (RADIO_ICECAST_*) : la sortie locale d'une station est celle qui le vise.</summary>
    public HouseIcecastOptions? Icecast { get; init; }
    /// <summary>Frequence du moteur : la meme que le serveur (--rate de « run »), sans quoi le flux changerait de frequence au passage.</summary>
    public int SampleRate { get; init; } = 48000;
    /// <summary>Gain du signal de secours en dB, limiteur compris (pas de Stereo Tool ici : le niveau se cale a l'oreille).</summary>
    public double GainDb { get; init; }
    public TimeSpan PollInterval { get; init; } = TimeSpan.FromMilliseconds(500);
    public TimeSpan SnapshotInterval { get; init; } = TimeSpan.FromSeconds(1);
    public TimeSpan StationsInterval { get; init; } = TimeSpan.FromSeconds(3);
    public TimeSpan PlanInterval { get; init; } = TimeSpan.FromSeconds(30);
    /// <summary>Delai avant le retour au silence quand la source est revenue : une source qui retombe aussitot retrouve le titre en cours.</summary>
    public TimeSpan ReturnDelay { get; init; } = TimeSpan.FromSeconds(3);
    public TimeSpan ReturnFade { get; init; } = TimeSpan.FromSeconds(1);
    /// <summary>Au demarrage du secours, attente de la source avant de la croire perdue (serveur et secours peuvent demarrer ensemble).</summary>
    public TimeSpan InitialGrace { get; init; } = TimeSpan.FromSeconds(10);
    /// <summary>En attente de source depuis ce delai : un avertissement au journal, une seule fois par episode. Assez court pour etre vu, assez long pour un redemarrage ou une sortie qu'on retouche.</summary>
    public TimeSpan WaitingWarning { get; init; } = TimeSpan.FromMinutes(1);
    /// <summary>Lecture d'un instantane frais a la perte de la source : au-dela, on joue ce qu'on a (la base a peut-etre disparu aussi).</summary>
    public TimeSpan LossRefreshTimeout { get; init; } = TimeSpan.FromMilliseconds(400);
    /// <summary>Heures de log a venir gardees en memoire.</summary>
    public int LogHours { get; init; } = 3;
    public bool CheckFilesExist { get; init; } = true;
    /// <summary>
    /// A la perte de la source, temps qu'il doit rester avant le segue de la ligne a l'antenne pour la reprendre (1 s ; le serveur : 3 s). Le secours suit l'antenne
    /// sans couture : les dernieres secondes du titre passent, et la suite part a son segue, la ou le serveur de retour la reprendra (complement ADR-0051 du 2026-11-08).
    /// </summary>
    public TimeSpan RestartResumeMinimum { get; init; } = TimeSpan.FromSeconds(1);
    /// <summary>Tests : moteur audio, decodeurs, encodeurs, relais.</summary>
    public AudioEngineOptions? Engine { get; init; }
    public IAudioDecoderFactory? Decoders { get; init; }
    public StreamEncoderOptions? Encoder { get; init; }
    public StreamRelayOptions? Relay { get; init; }

    public AudioFormat Format => new(SampleRate, 2);
}

public sealed record SecoursStationInfo(int Id, string Code, string Name, TimeZoneInfo TimeZone);

/// <summary>Ce que le secours lit en base toutes les secondes : playlist en cours, verrou d'antenne, sorties. Immuable, gardee en memoire si la base disparait.</summary>
public sealed record SecoursLive(
    IReadOnlyList<PlaylistEntry> Lines,
    IReadOnlyList<EncoderProfileDto> Profiles,
    IReadOnlyDictionary<long, string> Relays,
    LockHolderKind LockKind,
    string? LockHolder,
    DateTime? LockUntilUtc,
    DateTime ReadAtUtc)
{
    /// <summary>La ligne a l'antenne d'apres la base : la plus recente, pendant un enchainement celle qui entre.</summary>
    public PlaylistEntry? OnAirLine => Lines.LastOrDefault(l => l.Status == EntryStatus.Playing && l.StartedAtUtc is not null);

    /// <summary>Un studio tient l'antenne, bail en cours : le serveur n'y etait pas, le secours n'a rien a reprendre.</summary>
    public bool StudioHolds(DateTime nowUtc) => LockKind == LockHolderKind.Client && LockUntilUtc is { } until && until > nowUtc;
}

/// <summary>Une heure de log a venir, pas encore chargee dans la playlist par le serveur ; <paramref name="IsFree"/> : heure libre.</summary>
public sealed record SecoursLogHour(DateTime HourStartUtc, IReadOnlyList<PlaylistEntry> Entries, bool IsFree = false);

/// <summary>
/// Ce que le secours lit moins souvent : titres (gabarit) et heures du log a venir ; <paramref name="FreeHours"/> : heures libres recentes ou a venir, chargees ou
/// non (le secours suit la regle de l'heure libre) ; null ou vide sans heure libre.
/// </summary>
public sealed record SecoursPlan(NowPlayingOptions NowPlaying, IReadOnlyList<SecoursLogHour> Hours, DateTime ReadAtUtc, IReadOnlyCollection<DateTime>? FreeHours = null);

/// <summary>
/// Source PCM commutable d'un encodeur permanent : silence au rythme reel tant que rien n'est branche (<see cref="PcmPump"/> s'en charge, source muette), la prise du
/// moteur quand le secours joue. Rien a resynchroniser ni a relancer : FFmpeg et la connexion ne voient qu'un flux continu.
/// </summary>
public sealed class SwitchablePcmSource : IPcmSource
{
    private IPcmSource? _inner;

    public SwitchablePcmSource(AudioFormat format) => Format = format;

    public AudioFormat Format { get; }
    public void Attach(IPcmSource? source) => Volatile.Write(ref _inner, source);
    public int Read(Span<float> destination) => Volatile.Read(ref _inner)?.Read(destination) ?? 0;
    public bool IsLive => Volatile.Read(ref _inner)?.IsLive ?? false;
}

/// <summary>L'encodeur permanent d'une station vers son montage de secours.</summary>
public interface ISecoursOutput : IAsyncDisposable
{
    EncoderProfileDto Profile { get; }
    EncoderStatusDto Status { get; }
    void Start();
    void Attach(IPcmSource? source);
    void SetMetadata(string song);
}

/// <summary>Le moteur du secours, le temps d'une coupure.</summary>
public interface ISecoursPlayout : IAsyncDisposable
{
    /// <summary>Depart d'une ligne (position comprise pour une reprise). Leve sur la boucle du moteur.</summary>
    event Action<PlaylistEntry, TimeSpan>? LineStarted;
    IPcmSource Pcm { get; }
    PlaylistEntry? Current { get; }
    TimeSpan Position { get; }
    void Start(SecoursLive live, SecoursPlan? plan);
    /// <summary>Heures du log pas encore dans la playlist (sans effet sur une heure deja la).</summary>
    void AddHours(IReadOnlyList<SecoursLogHour> hours);
    void FadeOut(TimeSpan fade);
}

public interface ISecoursFactory
{
    ISecoursOutput CreateOutput(SecoursStationInfo station, EncoderProfileDto secoursProfile);
    ISecoursPlayout CreatePlayout(SecoursStationInfo station);
    IStreamRelay CreateRelay(SecoursStationInfo station, EncoderProfileDto target, string inputUrl);
}
