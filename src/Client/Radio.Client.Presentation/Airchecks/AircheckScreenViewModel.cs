using Radio.Contracts;
using System.ComponentModel;
using System.Globalization;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Abstractions;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Presentation.Airchecks;

/// <summary>
/// Ecran Piges du poste Avalonia (lot 4), entree « Piges » du rail (Ctrl+G) : les heures d'antenne enregistrees sur le serveur, jour par jour,
/// l'ecoute au casque d'une heure (position, avance, recul ; jamais a l'antenne), un extrait a exporter (debut I, fin O, fichier choisi par le
/// selecteur du systeme) et les telechargements d'heures entieres. Compose <see cref="AircheckViewModel"/> (liste,
/// coches, file des telechargements) ; la retention et la qualite d'enregistrement sont des reglages du serveur : l'ecran les lit et renvoie
/// a l'administration du serveur, il ne les modifie pas. Etats ecrits : chargement, aucune pige, erreur, hors serveur.
/// </summary>
public sealed partial class AircheckScreenViewModel : ScreenViewModel, IScreenKeyHandler
{
    /// <summary>Pas des fleches (regle T6) : ← → 30 s, Maj ×10 (5 min), Ctrl ÷10 (3 s).</summary>
    public const int StepMs = 30_000;

    private readonly StationSession _session;
    private readonly IDialogService _dialogs;
    private readonly IAircheckListenSource _listen;
    private readonly ICueAudition? _audition;
    private readonly IFolderLauncher? _folders;
    private readonly Func<bool> _serverLost;
    private CancellationTokenSource? _prepare;
    private bool _ownsAudition;
    private Task? _init;

    public AircheckScreenViewModel(StationSession session, IUiClock clock, IDialogService dialogs, IAircheckListenSource listen, ICueAudition? audition,
        IFolderLauncher? folders = null, string? preferencesPath = null, Func<DateTime>? utcNow = null, IAircheckStore? store = null)
        : base("piges", "Piges", "Icon.archive")
    {
        _session = session;
        _dialogs = dialogs;
        _listen = listen;
        _audition = audition;
        _folders = folders;
        _serverLost = () => !session.IsDemo && session.Main.IsServerChipAlert;
        Airchecks = new AircheckViewModel(store ?? session.Airchecks, clock, dialogs, session.StationCode, canEditRetention: false,
            AircheckSettings.Load(preferencesPath), OpenFolder, utcNow)
        { AutoRefresh = false };
        Airchecks.MayDownload = session.Can(Perm.PigesTelecharger);
        Airchecks.PropertyChanged += OnAirchecksChanged;
        Airchecks.Days.CollectionChanged += (_, _) => RefreshState();
        session.Main.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(MainViewModel.IsServerChipAlert)) RefreshState(); };
        clock.Tick += OnTick;
    }

    public AircheckViewModel Airchecks { get; }
    public override bool AntennaKeysActive => false;

    /// <summary>Volume de l'ecoute d'une pige : celui de la pre-ecoute (meme bus casque, meme curseur que l'Antenne et la Médiathèque).</summary>
    public ListenVolumeViewModel? ListenVolume => _session.Listening?.Pfl;

    /// <summary>Navigation de la coquille (posee par elle) : Échap revient a l'antenne.</summary>
    public Action<string>? Navigate { get; set; }
    /// <summary>Administration du serveur dans le navigateur (posee par la coquille) : la retention et la qualite s'y reglent.</summary>
    public Action? OpenServerAdmin { get; set; }

    public bool IsDemo => _session.IsDemo;
    public string StationLine => IsDemo ? "Radio Démo · l'antenne enregistrée heure par heure (démonstration)" : $"{_session.Main.StationName} · l'antenne enregistrée heure par heure sur le serveur";
    public bool CanOpenServerAdmin => _session.CanOpenAdmin && _session.ApiBase is not null;
    public string ServerAdminHint => CanOpenServerAdmin
        ? "La rétention et la qualité des piges sont des réglages du serveur : elles se changent dans l'administration du serveur (navigateur)."
        : IsDemo ? "Rétention et qualité des piges : réglées dans l'administration du serveur (indisponible en démonstration)."
        : "Rétention et qualité des piges : réglées dans l'administration du serveur, avec le droit de le faire.";

    [RelayCommand(CanExecute = nameof(CanOpenServerAdmin))]
    private void OpenAdmin() => OpenServerAdmin?.Invoke();

    private void OpenFolder(string path)
    {
        if (_folders is null || !_folders.OpenFolder(path)) throw new DirectoryNotFoundException(path);
    }

    // ------------------------------------------------------------------ chargement et etats

    public Task EnsureLoadedAsync() => _init ??= Airchecks.LoadAsync();

    public override void OnActivated()
    {
        Airchecks.AutoRefresh = true;
        if (_init is null) _ = EnsureLoadedAsync();
        else Airchecks.OnActivated();
    }

    public override void OnDeactivated()
    {
        Airchecks.AutoRefresh = false;
        // L'ecoute ne continue pas derriere un autre ecran ; la position reste.
        Pause();
    }

    /// <summary>Le serveur ne repond pas (liaison perdue, aucune reponse a la derniere lecture) : « hors serveur ».</summary>
    public bool IsOffline => Airchecks.IsUnreachable || _serverLost();
    public bool HasDays => Airchecks.Days.Count > 0;
    public bool ShowLoading => Airchecks.IsLoading && !Airchecks.HasLoaded && !HasDays && !Airchecks.HasError;
    public bool ShowContent => HasDays;
    public bool ShowEmpty => Airchecks.HasLoaded && !HasDays && !Airchecks.HasError && !IsOffline;
    public bool ShowError => !HasDays && Airchecks.HasError && !IsOffline;
    public bool ShowOffline => !HasDays && IsOffline;
    /// <summary>Hors serveur avec une liste deja lue : bandeau au-dessus de la liste (elle reste lisible, l'ecoute de ce qui est en cache aussi).</summary>
    public bool ShowOfflineBanner => HasDays && IsOffline;
    public string OfflineText => Airchecks.LastLoadedText.Length > 0
        ? $"Serveur injoignable : liste lue à {Airchecks.LastLoadedText}. Les piges sont sur le serveur ; écoute et téléchargements reprennent dès que la liaison revient."
        : "Serveur injoignable : les piges sont enregistrées sur le serveur. Elles s'affichent dès que la liaison revient ; les fichiers déjà téléchargés restent sur ce poste.";
    public string ErrorText => Airchecks.ErrorText;

    private void OnAirchecksChanged(object? sender, PropertyChangedEventArgs e)
    {
        switch (e.PropertyName)
        {
            case nameof(AircheckViewModel.IsLoading):
            case nameof(AircheckViewModel.HasLoaded):
            case nameof(AircheckViewModel.ErrorText):
            case nameof(AircheckViewModel.IsUnreachable):
            case nameof(AircheckViewModel.LastLoadedText):
                RefreshState();
                break;
            case nameof(AircheckViewModel.SelectedDay):
                OnPropertyChanged(nameof(DayTitle));
                PreviousDayCommand.NotifyCanExecuteChanged();
                NextDayCommand.NotifyCanExecuteChanged();
                break;
        }
    }

    private void RefreshState()
    {
        foreach (var name in new[] { nameof(IsOffline), nameof(HasDays), nameof(ShowLoading), nameof(ShowContent), nameof(ShowEmpty), nameof(ShowError), nameof(ShowOffline), nameof(ShowOfflineBanner), nameof(OfflineText), nameof(ErrorText) })
            OnPropertyChanged(name);
        PreviousDayCommand.NotifyCanExecuteChanged();
        NextDayCommand.NotifyCanExecuteChanged();
    }

    public string DayTitle => Airchecks.SelectedDay?.Title ?? "Aucune journée";

    // ------------------------------------------------------------------ jours et heures

    private bool CanPreviousDay() => Airchecks.SelectedDay is { } d && Airchecks.Days.IndexOf(d) < Airchecks.Days.Count - 1;
    private bool CanNextDay() => Airchecks.SelectedDay is { } d && Airchecks.Days.IndexOf(d) > 0;

    /// <summary>Jour precedent (Alt+←) : les journees sont rangees de la plus recente a la plus ancienne.</summary>
    [RelayCommand(CanExecute = nameof(CanPreviousDay))]
    private void PreviousDay() { if (Airchecks.SelectedDay is { } d) Airchecks.SelectedDay = Airchecks.Days[Airchecks.Days.IndexOf(d) + 1]; }

    [RelayCommand(CanExecute = nameof(CanNextDay))]
    private void NextDay() { if (Airchecks.SelectedDay is { } d) Airchecks.SelectedDay = Airchecks.Days[Airchecks.Days.IndexOf(d) - 1]; }

    /// <summary>Heures ecoutables, de la plus ancienne a la plus recente, toutes journees confondues.</summary>
    private List<AircheckHourViewModel> Listenable() => Airchecks.Days.SelectMany(d => d.Hours).Where(h => h.CanDownload).OrderBy(h => h.Day.Date).ThenBy(h => h.Hour).ToList();

    /// <summary>Heure precedente (Alt+↑) ou suivante (Alt+↓) de celle ecoutee, ecoutee depuis son debut ; la journee suit.</summary>
    public Task StepHourAsync(int delta)
    {
        var all = Listenable();
        if (all.Count == 0) return Task.CompletedTask;
        int at = ListenHour is { } h ? all.IndexOf(h) : -1;
        int next = at < 0 ? (delta > 0 ? 0 : all.Count - 1) : Math.Clamp(at + delta, 0, all.Count - 1);
        if (next == at) return Task.CompletedTask;
        var hour = all[next];
        Airchecks.SelectedDay = hour.Day;
        return ListenAsync(hour);
    }

    // ------------------------------------------------------------------ ecoute (casque, jamais a l'antenne)

    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasListen), nameof(ListenTitle), nameof(ListenSubtitle), nameof(ClockText), nameof(CanListenControls))] private AircheckHourViewModel? _listenHour;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(DurationMs), nameof(DurationText), nameof(CanListenControls), nameof(ListenSubtitle), nameof(CanExport))] private AircheckListenFile? _listenFile;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CanListenControls))] private bool _isPreparing;
    [ObservableProperty] private double _prepareProgress;
    [ObservableProperty] private string _prepareText = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(PlayLabel), nameof(PlayIconKey))] private bool _isPlaying;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(PositionText), nameof(RemainingText), nameof(ClockText))] private int _positionMs;
    /// <summary>Derniere information de l'ecoute ou de l'extrait (« Extrait enregistré … », refus), ecrite sous le lecteur.</summary>
    [ObservableProperty] private string _playerStatus = "";
    [ObservableProperty] private bool _playerStatusIsError;

    public bool HasListen => ListenHour is not null;
    public bool CanListenControls => ListenFile is not null && !IsPreparing;
    public int DurationMs => ListenFile?.DurationMs ?? 3_600_000;
    public string PositionText => TimeText.Duration(PositionMs);
    public string DurationText => TimeText.Duration(DurationMs);
    public string RemainingText => "−" + TimeText.Duration(Math.Max(0, DurationMs - PositionMs));
    /// <summary>Heure d'antenne a la position d'ecoute (« 10:12:34 ») : ce qui passait a ce moment-la.</summary>
    public string ClockText => ListenHour is { } h ? TimeText.TimeOfDay(h.Day.Date.ToDateTime(new TimeOnly(h.Hour, 0)).AddMilliseconds(PositionMs)) : "--:--:--";
    public string ListenTitle => ListenHour is { } h ? $"{h.Day.Title} · {h.Hour:00}h → {(h.Hour + 1) % 24:00}h" : "Aucune pige à l'écoute";
    public string ListenSubtitle => ListenHour is null ? "Cliquez une heure enregistrée pour l'écouter au casque (jamais à l'antenne)."
        : ListenFile is { IsSimulated: true } ? "Démonstration : heure synthétisée sur ce poste, au casque"
        : ListenFile is not null ? $"{ListenHour.FileName} · au casque" : "Préparation de l'écoute…";
    public string PlayLabel => IsPlaying ? "Pause" : "Écouter";
    public string PlayIconKey => IsPlaying ? "Icon.pause" : "Icon.play";

    /// <summary>Clic sur une heure : elle se prepare (copie dans le cache du poste, ou synthese en demonstration) puis s'ecoute depuis son debut.</summary>
    [RelayCommand]
    private Task Listen(AircheckHourViewModel? hour) => hour is null ? Task.CompletedTask : ListenAsync(hour);

    /// <summary>Le compte peut ecouter une pige (droit piges.ecouter).</summary>
    public bool MayListen => _session.Can(Perm.PigesEcouter);

    public async Task ListenAsync(AircheckHourViewModel hour, int startMs = 0)
    {
        if (!MayListen)
        {
            Airchecks.ErrorText = $"Votre compte n'a pas le droit « {PermissionCatalog.LabelOf(Perm.PigesEcouter)} » sur cette station.";
            return;
        }
        if (!hour.CanDownload)
        {
            SetStatus(hour.IsRecording ? $"{hour.Hour:00}h est encore à l'antenne : elle s'écoute à la prochaine heure ronde." : $"{hour.Hour:00}h : {hour.StateText}, rien à écouter.", false);
            return;
        }
        Pause();
        _prepare?.Cancel();
        var cts = _prepare = new CancellationTokenSource();
        if (ListenHour is { } old) old.IsListening = false;
        ListenHour = hour;
        hour.IsListening = true;
        ListenFile = null;
        ClearExcerpt();
        PositionMs = 0;
        IsPreparing = true;
        PrepareProgress = 0;
        PrepareText = IsDemo ? "Préparation de l'écoute (démonstration)…" : "Copie de la pige sur ce poste…";
        SetStatus("", false);
        try
        {
            var file = await _listen.PrepareAsync(hour.Day.Date, hour.Hour, hour.FileName, hour.SizeBytes, new Progress<double>(p => { if (!cts.IsCancellationRequested) PrepareProgress = p; }), cts.Token);
            if (cts.IsCancellationRequested) return;
            ListenFile = file;
            PositionMs = Math.Clamp(startMs, 0, Math.Max(0, file.DurationMs - 1000));
            Play();
        }
        catch (OperationCanceledException) { }
        catch (Exception ex) when (!cts.IsCancellationRequested)
        {
            SetStatus(AircheckViewModel.IsNetworkFailure(ex) ? "Écoute impossible : serveur injoignable." : "Écoute impossible : " + ex.Message, true);
        }
        finally
        {
            if (ReferenceEquals(_prepare, cts)) { IsPreparing = false; PrepareText = ""; }
        }
    }

    /// <summary>Écouter / pause (Espace).</summary>
    [RelayCommand]
    private void TogglePlay()
    {
        if (IsPlaying) { Pause(); return; }
        if (ListenFile is null)
        {
            if (ListenHour is { } h) _ = ListenAsync(h);
            else if (Airchecks.SelectedDay?.Downloadable.LastOrDefault() is { } last) _ = ListenAsync(last);
            return;
        }
        Play();
    }

    private void Play()
    {
        if (ListenFile is not { } file) return;
        if (_audition is null || !_audition.IsAvailable) { SetStatus("Écoute indisponible : aucune sortie casque sur ce poste.", true); return; }
        if (PositionMs >= file.DurationMs - 200) PositionMs = 0;
        _audition.Play(file.Path, PositionMs, null, 0f);
        _ownsAudition = true;
        IsPlaying = true;
    }

    /// <summary>Met l'ecoute en pause (la position reste) ; sans effet si rien ne joue.</summary>
    public void Pause()
    {
        if (!IsPlaying) return;
        if (_audition is { IsPlaying: true } a && _ownsAudition) PositionMs = Math.Clamp(a.PositionMs, 0, DurationMs);
        if (_ownsAudition) _audition?.Stop();
        _ownsAudition = false;
        IsPlaying = false;
    }

    /// <summary>Deplace la position de <paramref name="deltaMs"/> (fleches) ; l'ecoute continue de la nouvelle position.</summary>
    public void SeekBy(int deltaMs) => SeekTo(PositionMs + deltaMs);

    /// <summary>Position absolue (clic sur la frise, Origine) ; bornee a la pige.</summary>
    public void SeekTo(double ms)
    {
        if (ListenFile is null) return;
        PositionMs = (int)Math.Clamp(ms, 0, Math.Max(0, DurationMs - 500));
        if (IsPlaying && _audition is not null) _audition.Play(ListenFile.Path, PositionMs, null, 0f);
    }

    [RelayCommand] private void Rewind() => SeekBy(-StepMs);
    [RelayCommand] private void Forward() => SeekBy(StepMs);
    [RelayCommand] private void ToStart() => SeekTo(0);
    /// <summary>Clic ou glisser sur la frise de l'heure (parametre : position en ms).</summary>
    [RelayCommand] private void Seek(double ms) => SeekTo(ms);

    private void OnTick(TimeSpan delta, DateTime now)
    {
        if (!IsPlaying || _audition is null) return;
        if (_audition.IsPlaying) { PositionMs = Math.Clamp(_audition.PositionMs, 0, DurationMs); return; }
        // Fin de la pige, ou un autre ecran a pris la pre-ecoute (editeur de cue) : l'ecoute s'arrete, la position reste.
        if (DurationMs - PositionMs < 1500) PositionMs = DurationMs;
        _ownsAudition = false;
        IsPlaying = false;
    }

    // ------------------------------------------------------------------ extrait

    [ObservableProperty][NotifyPropertyChangedFor(nameof(ExcerptText), nameof(CanExport), nameof(ExcerptStartValue), nameof(HasExcerpt))] private int? _excerptStartMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ExcerptText), nameof(CanExport), nameof(ExcerptEndValue), nameof(HasExcerpt))] private int? _excerptEndMs;

    /// <summary>Bornes pour la frise (−1 = non posee).</summary>
    public double ExcerptStartValue => ExcerptStartMs ?? -1;
    public double ExcerptEndValue => ExcerptEndMs ?? -1;
    public bool HasExcerpt => ExcerptStartMs is not null || ExcerptEndMs is not null;
    public bool CanExport => ListenFile is not null && ExcerptStartMs is { } s && ExcerptEndMs is { } e && e > s;

    /// <summary>« Extrait : 12:30 → 15:00 · 2:30 (10:12:30 → 10:15:00) », ou ce qu'il faut faire.</summary>
    public string ExcerptText
    {
        get
        {
            if (ExcerptStartMs is null && ExcerptEndMs is null) return "Aucun extrait : I pose le début, O la fin, à la position d'écoute.";
            if (ExcerptEndMs is null) return $"Extrait depuis {TimeText.Duration(ExcerptStartMs!.Value)} : posez la fin (O).";
            int s = ExcerptStartMs ?? 0, e = ExcerptEndMs.Value;
            string wall = ListenHour is { } h ? $" ({Wall(h, s)} → {Wall(h, e)})" : "";
            return $"Extrait : {TimeText.Duration(s)} → {TimeText.Duration(e)} · {TimeText.Duration(e - s)}{wall}";
        }
    }

    private static string Wall(AircheckHourViewModel h, int ms) => TimeText.TimeOfDay(h.Day.Date.ToDateTime(new TimeOnly(h.Hour, 0)).AddMilliseconds(ms));

    /// <summary>Début de l'extrait a la position d'ecoute (I).</summary>
    [RelayCommand]
    private void MarkIn()
    {
        if (ListenFile is null) return;
        ExcerptStartMs = CurrentPosition();
        if (ExcerptEndMs is { } e && e <= ExcerptStartMs) ExcerptEndMs = null;
    }

    /// <summary>Fin de l'extrait a la position d'ecoute (O) ; sans debut, l'extrait part du debut de l'heure.</summary>
    [RelayCommand]
    private void MarkOut()
    {
        if (ListenFile is null) return;
        int pos = CurrentPosition();
        if (pos <= (ExcerptStartMs ?? 0)) { SetStatus("La fin de l'extrait doit suivre son début.", true); return; }
        ExcerptStartMs ??= 0;
        ExcerptEndMs = pos;
    }

    [RelayCommand]
    private void ClearExcerpt()
    {
        ExcerptStartMs = null;
        ExcerptEndMs = null;
    }

    private int CurrentPosition() => IsPlaying && _audition is { IsPlaying: true } a ? Math.Clamp(a.PositionMs, 0, DurationMs) : PositionMs;

    /// <summary>Nom propose pour l'extrait : « DEMO_2026-10-30_10h_12m30-15m00.mp3 ».</summary>
    public string ExcerptFileName()
    {
        string stem = Path.GetFileNameWithoutExtension(ListenHour?.FileName ?? "pige");
        static string Mark(int ms) => $"{ms / 60_000:00}m{ms / 1000 % 60:00}";
        string ext = ListenFile is { } f ? AircheckMedia.ExtensionOf(f.Path) : ".mp3";
        return $"{stem}_{Mark(ExcerptStartMs ?? 0)}-{Mark(ExcerptEndMs ?? 0)}{ext}";
    }

    /// <summary>Exporter l'extrait (Ctrl+Maj+E) : emplacement choisi par le selecteur du systeme, format de la pige (trames recopiees).</summary>
    [RelayCommand]
    private async Task ExportExcerptAsync()
    {
        if (!CanExport || ListenFile is not { } file) { SetStatus("Posez d'abord le début (I) et la fin (O) de l'extrait.", true); return; }
        string name = ExcerptFileName();
        string filter = name.EndsWith(".wav", StringComparison.OrdinalIgnoreCase) ? "Extrait WAV (*.wav)|*.wav" : "Extrait MP3 (*.mp3)|*.mp3";
        string? target = await _dialogs.SaveFileAsync(filter, name);
        if (target is null) { SetStatus("Export de l'extrait annulé.", false); return; }
        int s = ExcerptStartMs!.Value, e = ExcerptEndMs!.Value;
        try
        {
            int written = await Task.Run(() => AircheckMedia.WriteExcerpt(file.Path, s, e, target));
            string folder = Path.GetDirectoryName(Path.GetFullPath(target)) ?? "";
            Airchecks.LastFolder = folder;
            SetStatus($"Extrait enregistré : {Path.GetFileName(target)} ({TimeText.Duration(written)}) dans {folder}", false);
        }
        catch (Exception ex) { SetStatus("Export impossible : " + ex.Message, true); }
    }

    private void SetStatus(string text, bool error)
    {
        PlayerStatus = text;
        PlayerStatusIsError = error;
    }

    // ------------------------------------------------------------------ touches (F1) et clavier

    [ObservableProperty] private bool _showKeys;
    [RelayCommand] private void ToggleKeys() => ShowKeys = !ShowKeys;
    public IReadOnlyList<KeyUse> Keys => ShortcutCatalog.UsesIn(ShortcutScope.AircheckScreen);
    public string KeysTitle => "Touches · Piges";

    public bool HandleKey(KeyChord chord, bool inTextInput)
    {
        var mods = chord.Modifiers;
        string key = ShortcutMap.Normalize(chord.Key);
        bool plain = mods == KeyModifiers.None, ctrl = mods == KeyModifiers.Control, alt = mods == KeyModifiers.Alt, shift = mods == KeyModifiers.Shift;
        bool Run(System.Windows.Input.ICommand c, object? p = null) { if (c.CanExecute(p)) c.Execute(p); return true; }

        if (ShowKeys && plain && key is "Escape" or "F1") { ShowKeys = false; return true; }
        if (plain && key == "F1") { ShowKeys = true; return true; }
        if (plain && key == "F5") return Run(Airchecks.RefreshCommand);
        if (mods == (KeyModifiers.Control | KeyModifiers.Shift) && key == "S") return Run(Airchecks.DownloadSelectedCommand);
        if (mods == (KeyModifiers.Control | KeyModifiers.Shift) && key == "E") return Run(ExportExcerptCommand);
        if (ctrl && key == "O") return Run(Airchecks.OpenFolderCommand);
        if (alt && key == "Left") return Run(PreviousDayCommand);
        if (alt && key == "Right") return Run(NextDayCommand);
        if (alt && key == "Up") { _ = StepHourAsync(-1); return true; }
        if (alt && key == "Down") { _ = StepHourAsync(+1); return true; }
        if (inTextInput) return false;
        if (ctrl && key == "A") return Run(Airchecks.SelectAllCommand);
        switch (key)
        {
            case "Space" when plain: TogglePlay(); return true;
            case "Left" when plain: SeekBy(-StepMs); return true;
            case "Right" when plain: SeekBy(StepMs); return true;
            case "Left" when shift: SeekBy(-StepMs * 10); return true;
            case "Right" when shift: SeekBy(StepMs * 10); return true;
            case "Left" when ctrl: SeekBy(-StepMs / 10); return true;
            case "Right" when ctrl: SeekBy(StepMs / 10); return true;
            case "Home" when plain: SeekTo(0); return true;
            case "I" when plain: MarkIn(); return true;
            case "O" when plain: MarkOut(); return true;
            case "Escape" when plain:
                Pause();
                Navigate?.Invoke("antenne");
                return true;
        }
        return false;
    }

    /// <summary>Telechargements encore en cours (fermeture du poste : confirmation).</summary>
    public bool HasActiveDownloads => Airchecks.HasActiveDownloads;
}
