using System.Net.Http;
using Radio.Client.Presentation.Services;
using Velopack;
using Velopack.Locators;
using Velopack.Logging;
using Velopack.Sources;

namespace Radio.Client.Desktop.Platform.Updates;

/// <summary>
/// Velopack derriere <see cref="IUpdateChannel"/> (ADR-0037), Windows et macOS. Un <see cref="UpdateManager"/> par adresse de flux (dossier HTTP
/// du serveur : releases.win.json ou releases.osx.json, paquets) ; l'<see cref="UpdateInfo"/> de la derniere verification est le jeton du
/// candidat, reutilise pour le telechargement et l'application. Hors installateur (lancement depuis bin, archive portable),
/// <see cref="IsInstalled"/> est faux et rien n'est tente. Avec une fabrique de gestionnaire HTTP (politique de certificat du poste, ADR-0039),
/// le flux est lu par <see cref="SimpleWebSource"/> et un <see cref="PinnedFileDownloader"/> : un flux https auto-signe suit la meme confiance que l'API.
/// </summary>
public sealed class VelopackUpdateChannel : IUpdateChannel
{
    private readonly Func<HttpMessageHandler>? _handlerFactory;
    private readonly Lazy<IVelopackLocator?> _locator = new(Locator);
    private UpdateManager? _manager;
    private PinnedFileDownloader? _downloader;
    private string? _feed;

    /// <param name="handlerFactory">Gestionnaire HTTP du poste (un par flux) ; null = HttpClient de Velopack, validation standard des certificats.</param>
    public VelopackUpdateChannel(Func<HttpMessageHandler>? handlerFactory = null) => _handlerFactory = handlerFactory;

    public bool IsInstalled => _locator.Value?.CurrentlyInstalledVersion is not null;

    public string CurrentVersion => _locator.Value?.CurrentlyInstalledVersion?.ToString() ?? ClientVersion.Current;

    /// <summary>Localisateur du processus (pose par VelopackApp.Build().Run()) ; null si Velopack ne peut pas se situer (tests headless).</summary>
    private static IVelopackLocator? Locator()
    {
        try { return VelopackLocator.Current; }
        catch (Exception) { return null; }
    }

    private UpdateManager Manager(string feedUrl)
    {
        if (_manager is null || !string.Equals(_feed, feedUrl, StringComparison.Ordinal))
        {
            _downloader?.Dispose();
            _downloader = _handlerFactory is null ? null : new PinnedFileDownloader(_handlerFactory());
            _manager = _downloader is null ? new UpdateManager(feedUrl) : new UpdateManager(new SimpleWebSource(feedUrl, _downloader));
            _feed = feedUrl;
        }
        return _manager;
    }

    public async Task<UpdateCandidate?> CheckAsync(string feedUrl, CancellationToken ct)
    {
        var info = await Manager(feedUrl).CheckForUpdatesAsync();
        if (info is null) return null;
        var target = info.TargetFullRelease;
        return new UpdateCandidate(target.Version?.ToString() ?? "?", target.NotesMarkdown, info);
    }

    public Task DownloadAsync(UpdateCandidate candidate, Action<int> progress, CancellationToken ct)
        => Current().DownloadUpdatesAsync(Info(candidate), progress, ct);

    /// <summary>Le programme de mise a jour attend la sortie de ce processus (60 s au plus), applique le paquet en silence, relance le poste avec ses arguments d'origine si demande.</summary>
    public void ApplyAfterExit(UpdateCandidate candidate, bool restart)
        => Current().WaitExitThenApplyUpdates(Info(candidate).TargetFullRelease, silent: true, restart: restart, restartArgs: Environment.GetCommandLineArgs().Skip(1).ToArray());

    private UpdateManager Current() => _manager ?? throw new InvalidOperationException("Aucune verification prealable du flux de mise a jour");

    private static UpdateInfo Info(UpdateCandidate candidate) => candidate.Token as UpdateInfo ?? throw new InvalidOperationException("Candidat sans UpdateInfo Velopack");

    /// <summary>Journal Velopack (hooks, telechargement, application) vers le journal du poste : avertissements et erreurs seulement.</summary>
    public static IVelopackLogger Logger(Action<string> sink) => new SinkLogger(sink);

    private sealed class SinkLogger(Action<string> sink) : IVelopackLogger
    {
        public void Log(VelopackLogLevel logLevel, string? message, Exception? exception)
        {
            if (logLevel < VelopackLogLevel.Warning) return;
            sink($"Velopack {logLevel} : {message}{(exception is null ? "" : " — " + exception.Message)}");
        }
    }
}
