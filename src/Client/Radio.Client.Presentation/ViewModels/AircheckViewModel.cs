using System.Collections.ObjectModel;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shortcuts;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Etat d'une ligne de la bande TÉLÉCHARGEMENTS, toujours ecrit en toutes lettres a cote de la barre.</summary>
public enum AircheckDownloadState
{
    Pending = 0,
    Downloading = 1,
    Done = 2,
    /// <summary>Le fichier existait deja sur le poste avec la meme taille : rien n'est retelecharge.</summary>
    AlreadyThere = 3,
    Cancelled = 4,
    Error = 5,
}

/// <summary>Une ligne de la bande TÉLÉCHARGEMENTS : une heure, son fichier cible, sa progression et son etat ecrit.</summary>
public sealed partial class AircheckDownloadItem : ObservableObject
{
    internal AircheckDownloadItem(AircheckHourViewModel source, string targetPath)
    {
        Source = source;
        Date = source.Day.Date;
        Hour = source.Hour;
        FileName = source.FileName;
        SizeBytes = source.SizeBytes;
        SizeText = MediaImportQueue.SizeLabel(source.SizeBytes);
        TargetPath = targetPath;
    }

    internal AircheckHourViewModel Source { get; }
    public DateOnly Date { get; }
    public int Hour { get; }
    public string FileName { get; }
    public long SizeBytes { get; }
    public string SizeText { get; }
    public string TargetPath { get; }
    /// <summary>« 24/09 10h ».</summary>
    public string Label => $"{Date.ToString("dd/MM", CultureInfo.InvariantCulture)} {Hour:00}h";

    [ObservableProperty][NotifyPropertyChangedFor(nameof(StateText), nameof(IsFinished), nameof(IsActive), nameof(CanCancel), nameof(IsSuccess))] private AircheckDownloadState _state;
    /// <summary>Part recue (0..1).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(StateText))] private double _progress;
    /// <summary>Message d'erreur ou precision (« déjà téléchargé »).</summary>
    [ObservableProperty] private string _message = "";

    public bool IsFinished => State is AircheckDownloadState.Done or AircheckDownloadState.AlreadyThere or AircheckDownloadState.Cancelled or AircheckDownloadState.Error;
    public bool IsActive => State == AircheckDownloadState.Downloading;
    public bool IsSuccess => State is AircheckDownloadState.Done or AircheckDownloadState.AlreadyThere;
    public bool CanCancel => !IsFinished;
    public string StateText => State switch
    {
        AircheckDownloadState.Pending => "EN ATTENTE",
        AircheckDownloadState.Downloading => $"{(int)Math.Round(Math.Clamp(Progress, 0, 1) * 100)} %",
        AircheckDownloadState.Done => "TERMINÉ",
        AircheckDownloadState.AlreadyThere => "DÉJÀ LÀ",
        AircheckDownloadState.Cancelled => "ANNULÉ",
        _ => "ERREUR",
    };

    internal CancellationTokenSource? Cancellation { get; set; }
}

/// <summary>
/// Une case de la grille des 24 heures, son etat ecrit justement (regle T10) : en cours (pastille), incomplete, absente (heure passee
/// sans enregistrement : serveur arrete ou pige purgee), a venir (heure future de la journee : pas encore enregistree), cochee pour le
/// telechargement.
/// </summary>
public sealed partial class AircheckHourViewModel : ObservableObject
{
    public AircheckHourViewModel(AircheckDayViewModel day, int hour)
    {
        Day = day;
        Hour = hour;
        Label = $"{hour:00}h";
    }

    public AircheckDayViewModel Day { get; }
    public int Hour { get; }
    public string Label { get; }
    /// <summary>Nom du fichier telecharge (« DEMO_2026-09-23_21h.mp3 ») ; celui du serveur, sinon la convention.</summary>
    public string FileName { get; private set; } = "";

    [ObservableProperty][NotifyPropertyChangedFor(nameof(SizeText), nameof(Hint), nameof(AutomationName))] private long _sizeBytes;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CanDownload), nameof(StateText), nameof(IsMissing), nameof(IsIncomplete), nameof(Hint), nameof(AutomationName), nameof(SizeText))] private bool _exists;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CanDownload), nameof(StateText), nameof(IsIncomplete), nameof(Hint), nameof(AutomationName))] private bool _isRecording;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(StateText), nameof(IsIncomplete), nameof(Hint))] private bool _isComplete;
    /// <summary>Heure future de la journee (rien d'enregistre, et c'est normal) : « à venir », jamais « absente ».</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(StateText), nameof(IsMissing), nameof(Hint), nameof(AutomationName), nameof(SizeText))] private bool _isUpcoming;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Hint))] private DateTime? _startedUtc;
    [ObservableProperty] private bool _isSelected;
    /// <summary>Heure chargee dans le lecteur d'ecoute (ecran Piges du nouveau poste) : la case l'ecrit (« ÉCOUTE »).</summary>
    [ObservableProperty] private bool _isListening;

    /// <summary>Heure passee sans enregistrement (serveur arrete, pige purgee).</summary>
    public bool IsMissing => !Exists && !IsUpcoming;
    public bool IsIncomplete => Exists && !IsRecording && !IsComplete;
    /// <summary>Telechargeable : le fichier existe et n'est plus en cours d'ecriture (une heure incomplete l'est).</summary>
    public bool CanDownload => Exists && !IsRecording;
    public string SizeText => Exists ? MediaImportQueue.SizeLabel(SizeBytes) : IsUpcoming ? "" : "—";
    public string StateText => IsRecording ? "EN COURS" : Exists ? (!IsComplete ? "INCOMPLÈTE" : "") : IsUpcoming ? "à venir" : "absente";

    public string Hint
    {
        get
        {
            string when = $"Pige du {Day.Date.ToString("dd/MM/yyyy", CultureInfo.InvariantCulture)} de {Hour:00}h à {(Hour + 1) % 24:00}h";
            if (IsRecording) return $"{when} · enregistrement en cours ({SizeText}) : disponible à la prochaine heure ronde";
            if (!Exists && IsUpcoming) return $"{when} · à venir : pas encore enregistrée, téléchargeable après {(Hour + 1) % 24:00}h";
            if (!Exists) return $"{when} · absente : aucun enregistrement (serveur arrêté à cette heure, ou pige déjà supprimée par la rétention)";
            string start = StartedUtc is { } s ? $" · enregistrée à partir de {TimeText.HourMinute(s.ToLocalTime())}" : "";
            return IsComplete ? $"{when} · {SizeText}{start}" : $"{when} · {SizeText} · incomplète : le serveur a démarré ou s'est arrêté en cours d'heure{start}";
        }
    }

    public string AutomationName => IsRecording ? $"Pige de {Hour:00} heures, enregistrement en cours"
        : Exists ? $"Pige de {Hour:00} heures, {SizeText}"
        : IsUpcoming ? $"Pige de {Hour:00} heures, à venir" : $"Pige de {Hour:00} heures, absente";

    internal void Apply(AircheckHourDto? dto, string stationCode, bool upcoming = false)
    {
        Exists = dto is not null;
        IsUpcoming = dto is null && upcoming;
        SizeBytes = dto?.SizeBytes ?? 0;
        IsRecording = dto?.IsRecording ?? false;
        IsComplete = dto?.IsComplete ?? false;
        StartedUtc = dto?.StartedUtc;
        FileName = dto?.FileName is { Length: > 0 } f ? f : AircheckConventions.FileName(stationCode, Day.Date, Hour);
        if (!CanDownload) IsSelected = false;
    }
}

/// <summary>Une journee de piges : 24 cases (00 a 23), nombre d'heures et poids, pastille si l'heure en cours est dedans.</summary>
public sealed partial class AircheckDayViewModel : ObservableObject
{
    public AircheckDayViewModel(DateOnly date)
    {
        Date = date;
        var local = date.ToDateTime(TimeOnly.MinValue);
        Label = local.ToString("ddd dd/MM/yyyy", MediaBrowserFormat.Fr);
        string title = local.ToString("dddd d MMMM yyyy", MediaBrowserFormat.Fr);
        Title = char.ToUpper(title[0], MediaBrowserFormat.Fr) + title[1..];
        Hours = new ReadOnlyCollection<AircheckHourViewModel>(Enumerable.Range(0, 24).Select(h => new AircheckHourViewModel(this, h)).ToList());
    }

    public DateOnly Date { get; }
    /// <summary>« mer. 24/09/2026 ».</summary>
    public string Label { get; }
    /// <summary>« Mercredi 24 septembre 2026 ».</summary>
    public string Title { get; }
    public IReadOnlyList<AircheckHourViewModel> Hours { get; }

    [ObservableProperty] private string _countText = "";
    /// <summary>Ligne sous le titre de la journee affichee : « 11 heures enregistrées · 576,6 Mo · 13 à venir » (les absentes comptees quand il y en a).</summary>
    [ObservableProperty] private string _summary = "";
    [ObservableProperty] private long _totalBytes;
    [ObservableProperty] private int _fileCount;
    [ObservableProperty] private bool _hasRecording;
    [ObservableProperty] private bool _isToday;

    public IEnumerable<AircheckHourViewModel> Downloadable => Hours.Where(h => h.CanDownload);

    /// <param name="upcomingFrom">Premiere heure « à venir » de la journee (24 = aucune : journee passee).</param>
    internal void Apply(AircheckDayDto dto, DateOnly today, string stationCode, int upcomingFrom = 24)
    {
        var byHour = dto.Hours.ToDictionary(h => h.Hour);
        foreach (var hour in Hours) hour.Apply(byHour.GetValueOrDefault(hour.Hour), stationCode, upcoming: hour.Hour >= upcomingFrom);
        FileCount = dto.Hours.Count;
        TotalBytes = dto.TotalBytes;
        HasRecording = dto.Hours.Any(h => h.IsRecording);
        IsToday = dto.LocalDate == today;
        string prefix = dto.LocalDate == today ? "aujourd'hui · " : dto.LocalDate == today.AddDays(-1) ? "hier · " : "";
        CountText = $"{prefix}{FileCount} heure{(FileCount > 1 ? "s" : "")} · {MediaImportQueue.SizeLabel(TotalBytes)}";
        int upcoming = Hours.Count(h => h.IsUpcoming), missing = Hours.Count(h => h.IsMissing);
        var parts = new List<string> { $"{FileCount} heure{(FileCount > 1 ? "s" : "")} enregistrée{(FileCount > 1 ? "s" : "")} · {MediaImportQueue.SizeLabel(TotalBytes)}" };
        if (missing > 0) parts.Add($"{missing} absente{(missing > 1 ? "s" : "")}");
        if (upcoming > 0) parts.Add($"{upcoming} à venir");
        Summary = string.Join(" · ", parts);
    }
}

/// <summary>Un debit propose pour les piges : valeur, libelle ecrit (« 128 kb/s (recommandé) ») et encombrement d'une heure (« ≈ 58 Mo par heure »).</summary>
public sealed record AircheckBitrateChoice(int Kbps, string Label, string HourText);

/// <summary>
/// Fenetre Piges (Ctrl+G) : les heures enregistrees par le logger d'antenne du serveur, journee par journee, a telecharger sur le poste
/// (une heure : fichier choisi ; plusieurs ou la journee : dossier), avec la retention et la qualite d'enregistrement reglables par le
/// programmateur. Rafraichie toutes les 60 s sur l'horloge UI et a l'activation de la fenetre. Sans dependance a un framework d'interface : la vue ne fait que lier.
/// </summary>
public sealed partial class AircheckViewModel : ObservableObject, IDisposable
{
    public const int Parallelism = 2;
    public static readonly TimeSpan RefreshPeriod = TimeSpan.FromSeconds(60);
    private static readonly TimeSpan ActivationThrottle = TimeSpan.FromSeconds(5);
    public const string FileFilter = "Piges MP3 (*.mp3)|*.mp3|Tous les fichiers (*.*)|*.*";
    /// <summary>Retention supposee pour l'estimation tant que le serveur n'a pas repondu (le defaut du serveur).</summary>
    private const int AssumedRetentionDays = 30;

    /// <summary>Debits proposes, du plus leger au plus lourd ; les libelles guident le choix (voix, recommande, haute qualite, maximum).</summary>
    public static readonly IReadOnlyList<AircheckBitrateChoice> AllBitrateChoices =
        AircheckConventions.BitrateChoices.Select(k => new AircheckBitrateChoice(k, BitrateLabel(k), $"≈ {HourMegabytes(k)} Mo par heure")).ToList();

    private static string BitrateLabel(int kbps) => kbps switch
    {
        64 => "64 kb/s (voix)",
        128 => "128 kb/s (recommandé)",
        192 => "192 kb/s (haute qualité)",
        320 => "320 kb/s (maximum)",
        _ => $"{kbps} kb/s",
    };

    /// <summary>MP3 a debit constant : kb/s × 1000 / 8 × 3600 octets par heure, en Mo decimaux arrondis (« 58 » pour 128 kb/s).</summary>
    public static int HourMegabytes(int kbps) => (int)Math.Round(kbps * 1000.0 / 8 * 3600 / 1_000_000, MidpointRounding.AwayFromZero);

    /// <summary>Encombrement de la retention entiere en Go decimaux arrondis (« 41 » pour 128 kb/s sur 30 jours).</summary>
    public static int PeriodGigabytes(int kbps, int days) => (int)Math.Round(kbps * 1000.0 / 8 * 3600 * 24 * days / 1_000_000_000, MidpointRounding.AwayFromZero);

    /// <summary>« 128 kb/s ≈ 58 Mo par heure · 41 Go pour 30 jours ».</summary>
    public static string EstimateText(int kbps, int days) => $"{kbps} kb/s ≈ {HourMegabytes(kbps)} Mo par heure · {PeriodGigabytes(kbps, days)} Go pour {days} jour{(days > 1 ? "s" : "")}";

    private readonly IAircheckStore _store;
    private readonly IUiClock _clock;
    private readonly IDialogService _dialogs;
    private readonly Action<string> _openFolder;
    private readonly Func<DateTime> _utcNow;
    private readonly AircheckSettings _prefs;
    private TimeSpan _sinceRefresh;
    private DateTime _lastRefreshUtc = DateTime.MinValue;
    private bool _refreshing;
    private bool _pumping;

    public AircheckViewModel(IAircheckStore store, IUiClock clock, IDialogService dialogs, string stationCode, bool canEditRetention,
        AircheckSettings? preferences = null, Action<string>? openFolder = null, Func<DateTime>? utcNow = null)
    {
        _store = store;
        _clock = clock;
        _dialogs = dialogs;
        StationCode = stationCode;
        CanEditRetention = canEditRetention;
        _prefs = preferences ?? AircheckSettings.Load();
        _openFolder = openFolder ?? OpenInExplorer;
        _utcNow = utcNow ?? (() => DateTime.UtcNow);
        _lastFolder = _prefs.LastFolder;
        RetentionHint = canEditRetention
            ? $"De {AircheckConventions.MinRetentionDays} à {AircheckConventions.MaxRetentionDays} jours. Les piges plus anciennes sont supprimées sur le serveur à chaque heure ronde."
            : "Lecture seule : changer la rétention et la qualité demande le droit « Régler les piges ».";
        QualityHint = canEditRetention
            ? "Qualité appliquée à partir de la prochaine heure ronde ; les piges déjà enregistrées gardent leur qualité."
            : RetentionHint;
        SaveHint = canEditRetention
            ? "Enregistrer la rétention et la qualité sur le serveur : l'une et l'autre s'appliquent à la prochaine heure ronde."
            : RetentionHint;
        Downloads.CollectionChanged += (_, _) => { OnPropertyChanged(nameof(HasDownloads)); UpdateDownloadSummary(); };
        clock.Tick += OnTick;
    }

    public string StationCode { get; }
    /// <summary>Role programmateur : la retention et la qualite se modifient ; sinon les deux sont en lecture seule, avec la raison ecrite.</summary>
    public bool CanEditRetention { get; }
    public string RetentionHint { get; }
    public string QualityHint { get; }
    public string SaveHint { get; }

    // ------------------------------------------------------------------ jours et heures

    public ObservableCollection<AircheckDayViewModel> Days { get; } = new();

    [ObservableProperty][NotifyPropertyChangedFor(nameof(Hours), nameof(SelectedDayTitle))] private AircheckDayViewModel? _selectedDay;
    public IReadOnlyList<AircheckHourViewModel>? Hours => SelectedDay?.Hours;
    public string SelectedDayTitle => SelectedDay?.Title ?? "Aucune journée";

    /// <summary>« EN COURS : 24/09 10h, 12,4 Mo » ou « ARRÊTÉ ».</summary>
    [ObservableProperty] private string _statusText = "ARRÊTÉ";
    [ObservableProperty] private bool _isRecording;
    /// <summary>« Rétention : 30 jours · 128 kb/s · 612 fichiers · 17,2 Go ».</summary>
    [ObservableProperty] private string _retentionLine = "";
    /// <summary>« 612 fichiers · 17,2 Go utilisés · 410 Go libres · /var/lib/radio-server/logger/DEMO ».</summary>
    [ObservableProperty] private string _usageLine = "";
    [ObservableProperty] private bool _isLoading;
    /// <summary>Aucune journee sur le serveur (apres un premier chargement reussi).</summary>
    [ObservableProperty] private bool _isEmpty;
    /// <summary>Erreur du dernier rafraichissement (serveur injoignable, piges indisponibles), en badge ; vide quand tout va bien.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(FooterStatus), nameof(HasError))] private string _errorText = "";
    /// <summary>
    /// La derniere lecture a echoue faute de reseau (serveur arrete, liaison coupee, delai depasse) et non sur un refus du serveur : l'ecran
    /// Piges du nouveau poste ecrit alors « hors serveur » plutot qu'une erreur.
    /// </summary>
    [ObservableProperty] private bool _isUnreachable;
    /// <summary>Heure locale de la derniere lecture reussie (« 10:42 ») ; vide tant qu'aucune lecture n'a abouti.</summary>
    [ObservableProperty] private string _lastLoadedText = "";
    /// <summary>Une premiere lecture a abouti (liste ou reglages) : une erreur suivante n'efface pas ce qui est affiche.</summary>
    [ObservableProperty] private bool _hasLoaded;
    /// <summary>Derniere information non bloquante (fichier enregistre, retention appliquee).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(FooterStatus))] private string _lastInfo = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(DownloadLabel), nameof(SelectionText))] private int _selectedCount;
    /// <summary>« Télécharger (3) » : le verbe et le nombre d'heures cochees (casse de phrase, regle T12).</summary>
    public string DownloadLabel => SelectedCount > 0 ? $"Télécharger ({SelectedCount})" : "Télécharger";
    /// <summary>Ligne de la barre de selection : « 3 heures cochées · 165,0 Mo » ou ce qu'il faut faire.</summary>
    public string SelectionText => SelectedCount == 0
        ? $"Cochez les heures à télécharger ({ShortcutCatalog.Display("Ctrl+A")} : toute la journée)."
        : $"{SelectedCount} heure{(SelectedCount > 1 ? "s" : "")} cochée{(SelectedCount > 1 ? "s" : "")} · {MediaImportQueue.SizeLabel(SelectedHours().Sum(h => h.SizeBytes))}";
    /// <summary>Contexte de l'en-tete : la station et ce que fait la fenetre (jamais une antiseche de raccourcis, qui va dans l'aide F1).</summary>
    public string Context => $"{StationCode} · l'antenne enregistrée heure par heure sur le serveur";
    /// <summary>Pied : l'erreur du dernier rafraichissement (badge ambre), sinon la derniere information.</summary>
    public string FooterStatus => ErrorText.Length > 0 ? ErrorText : LastInfo;
    public bool HasError => ErrorText.Length > 0;

    partial void OnSelectedDayChanged(AircheckDayViewModel? value)
    {
        DownloadDayCommand.NotifyCanExecuteChanged();
        SelectAllCommand.NotifyCanExecuteChanged();
    }

    partial void OnSelectedCountChanged(int value)
    {
        DownloadSelectedCommand.NotifyCanExecuteChanged();
        ClearSelectionCommand.NotifyCanExecuteChanged();
    }

    /// <summary>Premier chargement (a l'ouverture de la fenetre).</summary>
    public Task LoadAsync() => RefreshAsync();

    /// <summary>Relit la liste et les reglages ; les erreurs s'ecrivent en badge, jamais en modale. Un rafraichissement a la fois.</summary>
    [RelayCommand]
    public async Task RefreshAsync()
    {
        if (_refreshing) return;
        _refreshing = true;
        IsLoading = true;
        try
        {
            var today = DateOnly.FromDateTime(_utcNow().ToLocalTime());
            try
            {
                var list = await _store.ListAsync(today.AddDays(-AircheckConventions.MaxRetentionDays - 1), today.AddDays(1));
                Apply(list, today);
                ErrorText = "";
                IsUnreachable = false;
                HasLoaded = true;
                LastLoadedText = TimeText.HourMinute(_utcNow().ToLocalTime());
            }
            catch (Exception ex) when (ex is not OperationCanceledException || ex is TaskCanceledException { InnerException: TimeoutException })
            {
                // Antenne absente du serveur (contrat 1.15) : le logger de piges ne tourne qu'avec elle ; ce n'est pas une panne du serveur.
                ErrorText = ex is Radio.Client.Core.Api.ApiException { IsStationNotHosted: true } notHosted
                    ? "Piges indisponibles : l'antenne de cette station ne tourne pas sur le serveur" + (notHosted.NotHostedReason is { } why ? $" ({why})." : ".")
                    : "Piges indisponibles : " + ex.Message;
                IsUnreachable = IsNetworkFailure(ex);
            }
            try { Settings = await _store.GetSettingsAsync(); }
            catch (Exception ex) when (ex is not OperationCanceledException) { if (ErrorText.Length == 0) ErrorText = "Rétention illisible : " + ex.Message; }
            _lastRefreshUtc = _utcNow();
            _sinceRefresh = TimeSpan.Zero;
        }
        finally { IsLoading = false; _refreshing = false; }
    }

    /// <summary>Echec de reseau (aucune reponse du serveur) plutot que refus : HttpRequestException, socket, delai depasse.</summary>
    public static bool IsNetworkFailure(Exception ex)
    {
        for (var e = ex; e is not null; e = e.InnerException)
            if (e is System.Net.Http.HttpRequestException { StatusCode: null } or System.Net.Sockets.SocketException or TimeoutException or IOException { InnerException: System.Net.Sockets.SocketException }) return true;
        return ex is TaskCanceledException;
    }

    /// <summary>Fusionne une liste dans les journees affichees (les cases gardent leur coche, la journee selectionnee reste selectionnee).</summary>
    internal void Apply(IReadOnlyList<AircheckDayDto> list, DateOnly today)
    {
        var ordered = list.OrderByDescending(d => d.LocalDate).ToList();
        var keep = new HashSet<DateOnly>(ordered.Select(d => d.LocalDate));
        for (int i = Days.Count - 1; i >= 0; i--)
        {
            if (keep.Contains(Days[i].Date)) continue;
            foreach (var h in Days[i].Hours) { h.IsSelected = false; h.PropertyChanged -= OnHourChanged; }
            Days.RemoveAt(i);
        }
        int index = 0;
        int nowHour = _utcNow().ToLocalTime().Hour;
        foreach (var dto in ordered)
        {
            var day = Days.FirstOrDefault(d => d.Date == dto.LocalDate);
            if (day is null)
            {
                day = new AircheckDayViewModel(dto.LocalDate);
                foreach (var h in day.Hours) h.PropertyChanged += OnHourChanged;
                Days.Insert(Math.Min(index, Days.Count), day);
            }
            else if (Days.IndexOf(day) != index) Days.Move(Days.IndexOf(day), index);
            day.Apply(dto, today, StationCode, UpcomingFrom(dto, today, nowHour));
            index++;
        }
        if (SelectedDay is null || !Days.Contains(SelectedDay)) SelectedDay = Days.FirstOrDefault();
        IsEmpty = Days.Count == 0;
        var recording = Days.SelectMany(d => d.Hours).FirstOrDefault(h => h.IsRecording);
        IsRecording = recording is not null;
        StatusText = recording is null ? "ARRÊTÉ" : $"EN COURS : {recording.Day.Date.ToString("dd/MM", CultureInfo.InvariantCulture)} {recording.Hour:00}h, {recording.SizeText}";
        UpdateSelection();
        DownloadDayCommand.NotifyCanExecuteChanged();
        SelectAllCommand.NotifyCanExecuteChanged();
    }

    /// <summary>
    /// Premiere heure « à venir » d'une journee : apres l'heure en cours d'enregistrement quand le serveur enregistre aujourd'hui (son
    /// horloge fait foi), sinon apres l'heure courante du poste ; aucune pour une journee passee, toutes pour une journee future.
    /// </summary>
    private static int UpcomingFrom(AircheckDayDto dto, DateOnly today, int nowHour)
    {
        if (dto.LocalDate < today) return 24;
        if (dto.LocalDate > today) return 0;
        var recording = dto.Hours.FirstOrDefault(h => h.IsRecording);
        return (recording?.Hour ?? nowHour) + 1;
    }

    private void OnHourChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(AircheckHourViewModel.IsSelected) or nameof(AircheckHourViewModel.CanDownload)) UpdateSelection();
    }

    private void UpdateSelection()
    {
        SelectedCount = SelectedHours().Count();
        OnPropertyChanged(nameof(SelectionText));
    }

    /// <summary>Heures cochees et telechargeables, toutes journees confondues, de la plus ancienne a la plus recente.</summary>
    public IEnumerable<AircheckHourViewModel> SelectedHours() => Days.SelectMany(d => d.Hours).Where(h => h.IsSelected && h.CanDownload).OrderBy(h => h.Day.Date).ThenBy(h => h.Hour);

    /// <summary>Rafraichissement periodique (60 s) ; l'ecran Piges du nouveau poste le coupe quand il est cache (une requete par minute pour rien).</summary>
    public bool AutoRefresh { get; set; } = true;

    private void OnTick(TimeSpan delta, DateTime now)
    {
        if (!AutoRefresh) return;
        _sinceRefresh += delta;
        if (_sinceRefresh < RefreshPeriod) return;
        _sinceRefresh = TimeSpan.Zero;
        if (!_refreshing) _ = RefreshAsync();
    }

    /// <summary>Activation de la fenetre : rafraichit si la derniere lecture date de plus de quelques secondes.</summary>
    public void OnActivated()
    {
        if (_refreshing || _utcNow() - _lastRefreshUtc < ActivationThrottle) return;
        _ = RefreshAsync();
    }

    private bool CanSelectAll() => SelectedDay?.Downloadable.Any() == true;

    /// <summary>Coche toutes les heures telechargeables de la journee affichee.</summary>
    [RelayCommand(CanExecute = nameof(CanSelectAll))]
    private void SelectAll()
    {
        if (SelectedDay is null) return;
        foreach (var h in SelectedDay.Downloadable) h.IsSelected = true;
    }

    private bool CanClearSelection() => SelectedCount > 0;

    [RelayCommand(CanExecute = nameof(CanClearSelection))]
    private void ClearSelection()
    {
        foreach (var h in Days.SelectMany(d => d.Hours)) h.IsSelected = false;
    }

    // ------------------------------------------------------------------ telechargements

    public ObservableCollection<AircheckDownloadItem> Downloads { get; } = new();
    public bool HasDownloads => Downloads.Count > 0;
    [ObservableProperty] private string _downloadsSummary = "";

    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasLastFolder))] private string? _lastFolder;
    public bool HasLastFolder => !string.IsNullOrEmpty(LastFolder);

    partial void OnLastFolderChanged(string? value)
    {
        _prefs.LastFolder = value;
        _prefs.Save();
        OpenFolderCommand.NotifyCanExecuteChanged();
    }

    /// <summary>Le compte peut garder une copie (droit piges.telecharger) ; sinon il ecoute seulement, et les boutons le disent.</summary>
    public bool MayDownload
    {
        get => _mayDownload;
        set
        {
            _mayDownload = value;
            DownloadSelectedCommand.NotifyCanExecuteChanged();
            DownloadDayCommand.NotifyCanExecuteChanged();
            OnPropertyChanged();
            OnPropertyChanged(nameof(DownloadRefusal));
        }
    }
    private bool _mayDownload = true;
    /// <summary>La raison, a cote des boutons ; vide si le compte peut telecharger.</summary>
    public string DownloadRefusal => MayDownload ? "" : $"Votre compte n'a pas le droit « {PermissionCatalog.LabelOf(Perm.PigesTelecharger)} » sur cette station.";

    private bool CanDownloadSelected() => MayDownload && SelectedCount > 0;

    /// <summary>
    /// TÉLÉCHARGER : une heure cochee = choix du fichier (nom propose « DEMO_2026-09-23_21h.mp3 ») ; plusieurs = choix d'un dossier, memes noms.
    /// Selecteurs asynchrones (dialogues du systeme dans le nouveau poste) ; l'ancien client Windows repond tout de suite (variantes synchrones).
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanDownloadSelected))]
    private async Task DownloadSelectedAsync()
    {
        var hours = SelectedHours().ToList();
        if (hours.Count == 0) return;
        if (hours.Count == 1)
        {
            string? file = await _dialogs.SaveFileAsync(FileFilter, hours[0].FileName);
            if (file is null) { LastInfo = "Téléchargement annulé"; return; }
            LastFolder = Path.GetDirectoryName(Path.GetFullPath(file)) ?? LastFolder;
            Enqueue(hours[0], file);
            return;
        }
        await EnqueueToFolderAsync(hours, $"Dossier des {hours.Count} piges à télécharger");
    }

    private bool CanDownloadDay() => MayDownload && SelectedDay?.Downloadable.Any() == true;

    /// <summary>TÉLÉCHARGER LA JOURNÉE : toutes les heures disponibles de la journee affichee, dans un dossier.</summary>
    [RelayCommand(CanExecute = nameof(CanDownloadDay))]
    private async Task DownloadDayAsync()
    {
        if (SelectedDay is null) return;
        var hours = SelectedDay.Downloadable.ToList();
        if (hours.Count == 0) return;
        await EnqueueToFolderAsync(hours, $"Dossier des piges du {SelectedDay.Label}");
    }

    private async Task EnqueueToFolderAsync(List<AircheckHourViewModel> hours, string title)
    {
        string? folder = await _dialogs.PickFolderAsync(title, LastFolder);
        if (folder is null) { LastInfo = "Téléchargement annulé"; return; }
        LastFolder = folder;
        int added = 0;
        foreach (var h in hours) if (Enqueue(h, Path.Combine(folder, h.FileName))) added++;
        if (added > 0) LastInfo = $"{added} pige{(added > 1 ? "s" : "")} en file vers {folder}";
    }

    /// <summary>Met une heure en file vers un fichier cible ; pas deux fois la meme cible tant qu'elle n'est pas terminee.</summary>
    internal bool Enqueue(AircheckHourViewModel hour, string targetPath)
    {
        if (Downloads.Any(d => !d.IsFinished && string.Equals(d.TargetPath, targetPath, StringComparison.OrdinalIgnoreCase))) return false;
        Downloads.Add(new AircheckDownloadItem(hour, targetPath));
        Pump();
        return true;
    }

    private void Pump()
    {
        if (_pumping) return;
        _pumping = true;
        try
        {
            while (Downloads.Count(d => d.IsActive) < Parallelism)
            {
                var next = Downloads.FirstOrDefault(d => d.State == AircheckDownloadState.Pending);
                if (next is null) break;
                _ = RunAsync(next);
            }
        }
        finally { _pumping = false; }
        UpdateDownloadSummary();
    }

    private async Task RunAsync(AircheckDownloadItem item)
    {
        var cts = new CancellationTokenSource();
        item.Cancellation = cts;
        item.State = AircheckDownloadState.Downloading;
        item.Progress = 0;
        UpdateDownloadSummary();
        try
        {
            if (File.Exists(item.TargetPath) && item.SizeBytes > 0 && new FileInfo(item.TargetPath).Length == item.SizeBytes)
            {
                item.Progress = 1;
                item.State = AircheckDownloadState.AlreadyThere;
                item.Message = "déjà sur le poste, même taille : rien à refaire";
            }
            else
            {
                await _store.DownloadAsync(item.Date, item.Hour, item.TargetPath, new ItemProgress(item), cts.Token);
                item.Progress = 1;
                item.State = AircheckDownloadState.Done;
                item.Message = "";
                LastInfo = $"{item.FileName} enregistré dans {Path.GetDirectoryName(item.TargetPath)}";
            }
            item.Source.IsSelected = false;
        }
        catch (OperationCanceledException) { item.State = AircheckDownloadState.Cancelled; item.Message = "fichier partiel gardé : relancer reprend là où il s'est arrêté"; }
        catch (Exception ex) { item.State = AircheckDownloadState.Error; item.Message = ex.Message; }
        finally { item.Cancellation = null; cts.Dispose(); }
        Pump();
    }

    /// <summary>Progression rapportee par le magasin : appliquee sur le fil qui a lance le telechargement (thread UI sous WPF), tout de suite dans les tests.</summary>
    private sealed class ItemProgress : IProgress<double>
    {
        private readonly AircheckDownloadItem _item;
        private readonly SynchronizationContext? _context = SynchronizationContext.Current;
        public ItemProgress(AircheckDownloadItem item) => _item = item;
        public void Report(double value)
        {
            if (_context is null || SynchronizationContext.Current == _context) Apply(value);
            else _context.Post(_ => Apply(value), null);
        }
        private void Apply(double value)
        {
            if (_item.State == AircheckDownloadState.Downloading) _item.Progress = Math.Clamp(value, 0, 1);
        }
    }

    /// <summary>Annuler une ligne : en attente = retiree de la course ; en cours = le transfert est interrompu (le « .part » reste pour une reprise).</summary>
    [RelayCommand]
    private void CancelDownload(AircheckDownloadItem? item)
    {
        if (item is null || item.IsFinished) return;
        if (item.State == AircheckDownloadState.Pending) { item.State = AircheckDownloadState.Cancelled; item.Message = ""; UpdateDownloadSummary(); Pump(); return; }
        item.Cancellation?.Cancel();
    }

    private bool CanCancelAllDownloads() => Downloads.Any(d => !d.IsFinished);

    [RelayCommand(CanExecute = nameof(CanCancelAllDownloads))]
    private void CancelAllDownloads()
    {
        foreach (var d in Downloads.Where(d => d.State == AircheckDownloadState.Pending).ToList()) { d.State = AircheckDownloadState.Cancelled; d.Message = ""; }
        foreach (var d in Downloads.Where(d => d.IsActive).ToList()) d.Cancellation?.Cancel();
        UpdateDownloadSummary();
    }

    private bool CanClearFinishedDownloads() => Downloads.Any(d => d.IsFinished);

    [RelayCommand(CanExecute = nameof(CanClearFinishedDownloads))]
    private void ClearFinishedDownloads()
    {
        foreach (var d in Downloads.Where(d => d.IsFinished).ToList()) Downloads.Remove(d);
        UpdateDownloadSummary();
    }

    private void UpdateDownloadSummary()
    {
        int pending = Downloads.Count(d => d.State == AircheckDownloadState.Pending), active = Downloads.Count(d => d.IsActive);
        int done = Downloads.Count(d => d.State == AircheckDownloadState.Done), there = Downloads.Count(d => d.State == AircheckDownloadState.AlreadyThere);
        int err = Downloads.Count(d => d.State == AircheckDownloadState.Error), cancelled = Downloads.Count(d => d.State == AircheckDownloadState.Cancelled);
        var parts = new List<string>();
        if (active > 0) parts.Add($"{active} en cours");
        if (pending > 0) parts.Add($"{pending} en attente");
        if (done > 0) parts.Add($"{done} terminé{(done > 1 ? "s" : "")}");
        if (there > 0) parts.Add($"{there} déjà là");
        if (err > 0) parts.Add($"{err} erreur{(err > 1 ? "s" : "")}");
        if (cancelled > 0) parts.Add($"{cancelled} annulé{(cancelled > 1 ? "s" : "")}");
        DownloadsSummary = string.Join(" · ", parts);
        CancelAllDownloadsCommand.NotifyCanExecuteChanged();
        ClearFinishedDownloadsCommand.NotifyCanExecuteChanged();
    }

    public bool HasActiveDownloads => Downloads.Any(d => !d.IsFinished);

    /// <summary>
    /// Fermeture de la fenetre : confirmation si des telechargements sont en cours (ils seraient annules). Rien n'est perdu (les fichiers
    /// partiels reprennent au prochain telechargement) : question normale, le choix sur est de continuer.
    /// </summary>
    public bool ConfirmClose()
    {
        if (!HasActiveDownloads) return true;
        if (!_dialogs.Confirm("Fermer les piges et annuler les téléchargements ?",
            "Les téléchargements en cours ou en attente s'arrêtent ; les fichiers partiels restent sur le poste et reprennent au prochain téléchargement.",
            "Fermer et annuler", ConfirmSeverity.Normal, "Continuer les téléchargements")) return false;
        CancelAllDownloads();
        return true;
    }

    private bool CanOpenFolder() => HasLastFolder;

    /// <summary>OUVRIR LE DOSSIER : le dernier dossier de telechargement, dans l'Explorateur.</summary>
    [RelayCommand(CanExecute = nameof(CanOpenFolder))]
    private void OpenFolder()
    {
        if (LastFolder is null) return;
        try { _openFolder(LastFolder); }
        catch (Exception ex) { LastInfo = "Dossier impossible à ouvrir : " + ex.Message; }
    }

    private static void OpenInExplorer(string folder)
    {
        if (!Directory.Exists(folder)) throw new DirectoryNotFoundException(folder);
        Process.Start(new ProcessStartInfo("explorer.exe", "\"" + folder + "\"") { UseShellExecute = true });
    }

    // ------------------------------------------------------------------ retention et qualite

    [ObservableProperty] private AircheckSettingsDto? _settings;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(RetentionValue))] private string _retentionInput = "";
    /// <summary>Erreur de saisie ou refus du serveur (retention ou qualite), en ambre a cote du champ ; vide quand tout va bien.</summary>
    [ObservableProperty] private string _retentionError = "";
    [ObservableProperty] private bool _isSavingRetention;
    /// <summary>Debit choisi dans la liste ; null tant que le serveur n'a pas repondu (ou s'il annonce un debit hors liste).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(BitrateValue), nameof(BitrateEstimate))] private AircheckBitrateChoice? _selectedBitrate;

    /// <summary>Valeur saisie si elle est valide (1 a 365), sinon null.</summary>
    public int? RetentionValue => int.TryParse(RetentionInput.Trim(), NumberStyles.Integer, CultureInfo.InvariantCulture, out int v) && AircheckConventions.IsValidRetention(v) ? v : null;

    public IReadOnlyList<AircheckBitrateChoice> BitrateChoices => AllBitrateChoices;

    public int? BitrateValue => SelectedBitrate?.Kbps;

    /// <summary>« 128 kb/s ≈ 58 Mo par heure · 41 Go pour 30 jours » : le debit choisi sur la retention saisie (sinon celle du serveur).</summary>
    public string BitrateEstimate => BitrateValue is { } kbps ? EstimateText(kbps, RetentionValue ?? Settings?.RetentionDays ?? AssumedRetentionDays) : "";

    partial void OnSettingsChanged(AircheckSettingsDto? value)
    {
        if (value is null) { RetentionLine = ""; UsageLine = ""; return; }
        RetentionInput = value.RetentionDays.ToString(CultureInfo.InvariantCulture);
        SelectedBitrate = AllBitrateChoices.FirstOrDefault(c => c.Kbps == value.BitrateKbps);
        RetentionError = "";
        string files = $"{value.FilesKept} fichier{(value.FilesKept > 1 ? "s" : "")}";
        RetentionLine = $"Rétention : {value.RetentionDays} jour{(value.RetentionDays > 1 ? "s" : "")} · {value.BitrateKbps} kb/s · {files} · {MediaImportQueue.SizeLabel(value.UsedBytes)}";
        string free = value.FreeBytes >= 0 ? $" · {MediaImportQueue.SizeLabel(value.FreeBytes)} libres" : "";
        UsageLine = $"{files} · {MediaImportQueue.SizeLabel(value.UsedBytes)} utilisés{free} · {value.RootDirectory}";
        OnPropertyChanged(nameof(BitrateEstimate));
        SaveRetentionCommand.NotifyCanExecuteChanged();
    }

    partial void OnRetentionInputChanged(string value)
    {
        RetentionError = value.Trim().Length == 0 || RetentionValue is not null ? "" : $"Entre {AircheckConventions.MinRetentionDays} et {AircheckConventions.MaxRetentionDays} jours";
        OnPropertyChanged(nameof(BitrateEstimate));
        SaveRetentionCommand.NotifyCanExecuteChanged();
    }

    partial void OnSelectedBitrateChanged(AircheckBitrateChoice? value) => SaveRetentionCommand.NotifyCanExecuteChanged();

    /// <summary>Un seul Enregistrer pour les deux reglages : la retention saisie doit etre valide, et l'une des deux valeurs differer du serveur.</summary>
    private bool CanSaveRetention()
        => CanEditRetention && !IsSavingRetention && RetentionValue is { } v && (v != Settings?.RetentionDays || (BitrateValue is { } b && b != Settings?.BitrateKbps));

    /// <summary>
    /// Enregistrer : retention et qualite dans un seul envoi, persistees sur le serveur, appliquees a la prochaine heure ronde (la qualite au fichier
    /// suivant, les piges deja enregistrees gardent la leur) ; un refus (role, bornes, debit hors liste) s'ecrit a cote du champ.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanSaveRetention))]
    private async Task SaveRetentionAsync()
    {
        if (RetentionValue is not { } days) return;
        int? bitrate = BitrateValue;
        bool retentionChanged = days != Settings?.RetentionDays;
        bool bitrateChanged = bitrate is { } chosen && chosen != Settings?.BitrateKbps;
        IsSavingRetention = true;
        SaveRetentionCommand.NotifyCanExecuteChanged();
        try
        {
            Settings = await _store.SaveSettingsAsync(days, bitrate);
            string retentionText = $"{days} jour{(days > 1 ? "s" : "")}";
            LastInfo = (retentionChanged, bitrateChanged) switch
            {
                (true, true) => $"Rétention {retentionText} et qualité {bitrate} kb/s enregistrées — appliquées sur le serveur à la prochaine heure ronde ; les piges déjà enregistrées gardent leur qualité",
                (false, true) => $"Qualité enregistrée : {bitrate} kb/s — appliquée sur le serveur à partir de la prochaine heure ronde ; les piges déjà enregistrées gardent leur qualité",
                _ => $"Rétention enregistrée : {retentionText} — appliquée sur le serveur à la prochaine heure ronde",
            };
        }
        catch (Exception ex) when (ex is not OperationCanceledException) { RetentionError = ex.Message; }
        finally { IsSavingRetention = false; SaveRetentionCommand.NotifyCanExecuteChanged(); }
    }

    public void Dispose() => _clock.Tick -= OnTick;
}
