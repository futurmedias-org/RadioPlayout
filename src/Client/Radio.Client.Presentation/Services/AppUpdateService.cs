using System.ComponentModel;
using System.Globalization;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;

namespace Radio.Client.Presentation.Services;

/// <summary>Version candidate lue dans le flux : numero, notes de version (Markdown) et le jeton opaque du mecanisme (UpdateInfo Velopack).</summary>
public sealed record UpdateCandidate(string Version, string? ReleaseNotes, object? Token = null);

/// <summary>
/// Mecanisme de mise a jour vu par <see cref="AppUpdateService"/> : Velopack en production (<see cref="VelopackUpdateChannel"/>),
/// double dans les tests. Aucune notion d'ecran ni d'antenne ici.
/// </summary>
public interface IUpdateChannel
{
    /// <summary>Faux hors installateur (lancement depuis bin\, zip portable) : le service ne verifie rien et le dit dans Parametres.</summary>
    bool IsInstalled { get; }
    /// <summary>Version installee (« 0.2.0 »).</summary>
    string CurrentVersion { get; }
    /// <summary>Lit le flux ; null si le poste est a jour. Leve une exception si le flux est injoignable ou illisible.</summary>
    Task<UpdateCandidate?> CheckAsync(string feedUrl, CancellationToken ct);
    /// <summary>Telecharge et verifie le paquet (delta ou complet) ; <paramref name="progress"/> recoit 0..100, depuis n'importe quel thread.</summary>
    Task DownloadAsync(UpdateCandidate candidate, Action<int> progress, CancellationToken ct);
    /// <summary>Programme l'application du paquet des que ce processus sera sorti (Update.exe attend), avec ou sans relance du poste.</summary>
    void ApplyAfterExit(UpdateCandidate candidate, bool restart);
}

/// <summary>
/// Mise a jour automatique du poste (ADR-0037), sans dependance a un framework d'interface : verification au lancement puis toutes les six heures et a la
/// demande, telechargement silencieux, application a la sortie du processus. La decision (proposer un redemarrage, attendre la
/// sortie, se taire) est celle de <see cref="UpdatePolicy"/> ; les vues se lient aux proprietes derivees. Les erreurs (reseau, flux
/// absent) vont au journal et dans Parametres, jamais devant l'operateur d'antenne. Les proprietes changent sur le thread qui les
/// produit (minuterie, progression du telechargement) : WPF renvoie lui-meme les notifications scalaires au thread d'interface, Avalonia non,
/// d'ou <c>notifyOn</c> ; aucune commande ne depend de CanExecute. Un serveur qui refuse le poste (contrat) rend la mise a jour obligatoire
/// (<see cref="RequireUpdate"/>) : une fois telechargee, le poste redemarre tout seul, sauf antenne ouverte.
/// </summary>
public sealed partial class AppUpdateService : ObservableObject, IDisposable
{
    private readonly IUpdateChannel _channel;
    private readonly Func<string?> _feedUrl;
    private readonly Action<string> _log;
    private readonly Func<DateTimeOffset> _now;
    private readonly TimeSpan _interval;
    private readonly object _gate = new();
    private Timer? _timer;
    private Task? _running;
    private UpdateCandidate? _candidate;
    private bool _downloaded;
    private bool _applyScheduled;
    private readonly Action<Action>? _notifyOn;
    private volatile bool _required;

    /// <param name="notifyOn">Fait passer les notifications de proprietes sur le fil d'interface (Avalonia) ; null = sur le fil qui les produit.</param>
    public AppUpdateService(IUpdateChannel channel, Func<string?> feedUrl, Action<string>? log = null, Func<DateTimeOffset>? clock = null, TimeSpan? interval = null, Action<Action>? notifyOn = null)
    {
        _channel = channel;
        _feedUrl = feedUrl;
        _log = log ?? (_ => { });
        _now = clock ?? (() => DateTimeOffset.Now);
        _interval = interval ?? UpdatePolicy.CheckInterval;
        _notifyOn = notifyOn;
    }

    protected override void OnPropertyChanged(PropertyChangedEventArgs e)
    {
        if (_notifyOn is { } post) post(() => base.OnPropertyChanged(e));
        else base.OnPropertyChanged(e);
    }

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IsVisible), nameof(IsDownloading), nameof(IsDownloaded), nameof(CanRestart), nameof(CanCheck), nameof(Decision), nameof(StatusLine), nameof(SettingsLine))]
    private UpdateStage _stage;

    [ObservableProperty][NotifyPropertyChangedFor(nameof(StatusLine), nameof(SettingsLine))] private int _progress;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(StatusLine), nameof(SettingsLine))] private string? _availableVersion;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasReleaseNotes), nameof(ReleaseNotesPreview))] private string? _releaseNotes;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(StatusLine), nameof(SettingsLine))] private string? _lastError;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SettingsLine))] private DateTimeOffset? _lastCheck;
    /// <summary>Une antenne est ouverte (fenetre d'antenne affichee, reliee ou en demonstration) : jamais de redemarrage propose.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CanRestart), nameof(Decision), nameof(StatusLine))] private bool _antennaOpen;
    /// <summary>« Plus tard » : la version telechargee attend la sortie du poste.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CanRestart), nameof(Decision), nameof(StatusLine))] private bool _postponed;

    public bool IsInstalled => _channel.IsInstalled;
    public string CurrentVersion => _channel.CurrentVersion;
    public bool HasFeed => !string.IsNullOrEmpty(_feedUrl());
    public UpdateSituation Situation => new(IsInstalled, HasFeed, Stage, AntennaOpen, Postponed);
    public UpdateAction Decision => UpdatePolicy.Decide(Situation);

    /// <summary>Ecran de connexion : la ligne n'apparait que lorsqu'il y a quelque chose a dire (disponible, en cours, telechargee).</summary>
    public bool IsVisible => Stage is UpdateStage.Available or UpdateStage.Downloading or UpdateStage.Downloaded;
    public bool IsDownloading => Stage == UpdateStage.Downloading;
    public bool IsDownloaded => Stage == UpdateStage.Downloaded;
    /// <summary>« Redemarrer pour mettre a jour » : telechargee, aucune antenne ouverte, pas remise a plus tard.</summary>
    public bool CanRestart => Decision == UpdateAction.OfferRestart;
    public bool CanCheck => IsInstalled && HasFeed && Stage is not (UpdateStage.Checking or UpdateStage.Downloading);
    public bool HasReleaseNotes => !string.IsNullOrWhiteSpace(ReleaseNotes);

    /// <summary>Premiere ligne des notes de version (titre), sans dieses ; le texte complet est en infobulle.</summary>
    public string? ReleaseNotesPreview
    {
        get
        {
            var first = ReleaseNotes?.Split('\n').Select(l => l.Trim().TrimStart('#', ' ', '-', '*')).FirstOrDefault(l => l.Length > 0);
            if (first is null) return null;
            return "Nouveautés : " + (first.Length > 140 ? first[..140] + "…" : first);
        }
    }

    public string StatusLine
    {
        get
        {
            string line = UpdatePolicy.StatusLine(Stage, CurrentVersion, AvailableVersion, Progress, LastError);
            if (Stage == UpdateStage.Downloaded && Decision == UpdateAction.ApplyAtExit) line += " Elle sera appliquée au prochain lancement du poste.";
            return line;
        }
    }

    /// <summary>Parametres › Serveur : hors installateur, sans flux, ou « dernière vérification : … ; résultat ».</summary>
    public string SettingsLine
    {
        get
        {
            switch (Decision)
            {
                case UpdateAction.ReportNotInstalled: return "Exécution hors installateur : pas de mise à jour automatique (lancement depuis bin\\ ou zip portable).";
                case UpdateAction.ReportNoFeed: return "Aucune adresse de mises à jour : renseignez le serveur, ou une adresse explicite.";
            }
            if (Stage == UpdateStage.Checking) return "Vérification en cours…";
            if (LastCheck is null) return "Aucune vérification pour l'instant.";
            string when = LastCheck.Value.ToString("dd/MM HH:mm", CultureInfo.CurrentCulture);
            string result = Stage switch
            {
                UpdateStage.Failed => "échec : " + LastError,
                UpdateStage.Downloading => $"téléchargement de {AvailableVersion}… {Progress} %",
                UpdateStage.Available => $"{AvailableVersion} disponible",
                UpdateStage.Downloaded => $"{AvailableVersion} téléchargée, appliquée au prochain lancement",
                _ => $"poste à jour ({CurrentVersion})",
            };
            return $"Dernière vérification : {when} ; {result}.";
        }
    }

    /// <summary>« Redemarrer pour mettre a jour » accepte : la vue ferme l'application, Update.exe applique puis relance.</summary>
    public event Action? ExitRequested;

    /// <summary>Au lancement : verification immediate en arriere-plan, puis toutes les <see cref="UpdatePolicy.CheckInterval"/>.</summary>
    public void Start()
    {
        if (_timer is not null) return;
        _ = CheckNowAsync();
        _timer = new Timer(_ => { if (UpdatePolicy.IsCheckDue(LastCheck, _now(), _interval)) _ = CheckNowAsync(); }, null, _interval, _interval);
    }

    /// <summary>Verification a la demande ; <paramref name="feedOverride"/> = adresse saisie dans Parametres, pas encore enregistree.</summary>
    public Task CheckNowAsync(string? feedOverride = null)
    {
        string? feed = feedOverride ?? _feedUrl();
        if (!IsInstalled || string.IsNullOrEmpty(feed)) { RefreshDerived(); return Task.CompletedTask; }
        lock (_gate)
        {
            if (_running is { IsCompleted: false } running) return running;
            _running = RunAsync(feed);
            return _running;
        }
    }

    [RelayCommand]
    private Task CheckNow() => CheckNowAsync();

    /// <summary>
    /// Le serveur refuse ce poste (contrat incompatible) : il ne peut plus servir tel quel. La version proposee par le serveur se telecharge et le poste
    /// redemarre dessus tout seul ; avec une antenne ouverte (reconnexion), elle attend la sortie comme les autres. <paramref name="feed"/> : le flux du serveur saisi.
    /// </summary>
    public Task RequireUpdate(string? feed)
    {
        _required = true;
        Postponed = false;
        if (IsDownloaded) { RestartIfRequired(); return Task.CompletedTask; }
        return CheckNowAsync(feed);
    }

    private void RestartIfRequired()
    {
        if (!_required || !CanRestart) return;
        _log("Mise à jour obligatoire : ce serveur refuse la version du poste, redémarrage");
        RestartNow();
    }

    private async Task RunAsync(string feed)
    {
        Stage = UpdateStage.Checking;
        LastError = null;
        try
        {
            var candidate = await _channel.CheckAsync(feed, CancellationToken.None);
            LastCheck = _now();
            if (candidate is null)
            {
                _candidate = null;
                AvailableVersion = null;
                Stage = UpdateStage.UpToDate;
                return;
            }
            if (_candidate is not null && _candidate.Version == candidate.Version && _downloaded)
            {
                // Meme version deja telechargee (verification periodique) : rien a refaire.
                Stage = UpdateStage.Downloaded;
                RestartIfRequired();
                return;
            }
            _candidate = candidate;
            _downloaded = false;
            _applyScheduled = false;
            AvailableVersion = candidate.Version;
            ReleaseNotes = candidate.ReleaseNotes;
            Postponed = false;
            Stage = UpdateStage.Available;
            _log($"Mise à jour {CurrentVersion} → {candidate.Version} disponible : téléchargement");
            if (Decision != UpdateAction.Download) return;
            Progress = 0;
            Stage = UpdateStage.Downloading;
            await _channel.DownloadAsync(candidate, p => Progress = Math.Clamp(p, 0, 100), CancellationToken.None);
            Progress = 100;
            _downloaded = true;
            Stage = UpdateStage.Downloaded;
            _log($"Mise à jour {candidate.Version} téléchargée : " + (Decision == UpdateAction.OfferRestart ? "proposée sur l'écran de connexion" : "appliquée à la sortie du poste"));
            RestartIfRequired();
        }
        catch (Exception ex)
        {
            LastCheck = _now();
            LastError = ex.Message;
            Stage = UpdateStage.Failed;
            _log($"Mise à jour : échec ({ex.GetType().Name}) {ex.Message}");
        }
    }

    /// <summary>La fenetre d'antenne s'ouvre (ou se ferme) : change ce que l'on propose, jamais ce que l'on a telecharge.</summary>
    public void SetAntennaOpen(bool open) => AntennaOpen = open;

    /// <summary>« Redemarrer pour mettre a jour » (ecran de connexion seulement) : Update.exe attend la sortie, applique, relance le poste.</summary>
    [RelayCommand]
    private void RestartNow()
    {
        if (!CanRestart) return;
        if (ScheduleApply(restart: true)) ExitRequested?.Invoke();
    }

    /// <summary>« Plus tard » : la version reste telechargee et sera appliquee a la sortie du poste, sans relance.</summary>
    [RelayCommand]
    private void Postpone()
    {
        if (IsDownloaded) Postponed = true;
    }

    /// <summary>A la sortie du processus : un paquet telecharge est applique par Update.exe, sans relance ; le prochain lancement est la nouvelle version.</summary>
    public void OnExit()
    {
        if (IsDownloaded) ScheduleApply(restart: false);
    }

    private bool ScheduleApply(bool restart)
    {
        if (_applyScheduled) return true;
        if (_candidate is null) return false;
        try
        {
            _channel.ApplyAfterExit(_candidate, restart);
            _applyScheduled = true;
            _log($"Mise à jour {_candidate.Version} : appliquée à la sortie du poste" + (restart ? ", puis relance" : ""));
            return true;
        }
        catch (Exception ex)
        {
            LastError = ex.Message;
            _log("Mise à jour : application impossible — " + ex.Message);
            return false;
        }
    }

    private void RefreshDerived()
    {
        OnPropertyChanged(nameof(Decision));
        OnPropertyChanged(nameof(CanCheck));
        OnPropertyChanged(nameof(SettingsLine));
    }

    public void Dispose()
    {
        _timer?.Dispose();
        _timer = null;
    }
}
