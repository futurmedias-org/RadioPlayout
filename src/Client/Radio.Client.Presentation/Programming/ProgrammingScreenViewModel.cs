using System.ComponentModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Abstractions;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Programming;

/// <summary>
/// Un onglet de la Programmation : nom ecrit, icone, geste (Alt+1 a Alt+7), « ● » quand il garde des modifications non enregistrees, compte
/// ecrit apres le nom (VOICE TRACK : voix a enregistrer).
/// </summary>
public sealed partial class ProgrammingTabItem : ObservableObject
{
    public ProgrammingTabItem(ProgrammingTab tab, string iconKey, string summary)
    {
        Tab = tab;
        Label = ProgrammingTabs.Name(tab);
        IconKey = iconKey;
        Summary = summary;
        Gesture = ShortcutCatalog.Display($"Alt+D{(int)tab + 1}");
    }

    public ProgrammingTab Tab { get; }
    public string Label { get; }
    public string IconKey { get; }
    public string Gesture { get; }
    /// <summary>Ce que l'onglet fait (infobulle).</summary>
    public string Summary { get; }
    public string ToolTip => $"{Label} · {Summary} ({Gesture})" + (HasUnsaved ? "\nModifications non enregistrées" : "") + (HasCount ? $"\n{CountText} voix à enregistrer" : "");
    [ObservableProperty] private bool _isSelected;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ToolTip))] private bool _hasUnsaved;
    /// <summary>Compte ecrit apres le nom (VOICE TRACK : voix a enregistrer de la periode affichee) ; vide = rien.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasCount), nameof(ToolTip))] private string _countText = "";
    public bool HasCount => CountText.Length > 0;
}

/// <summary>
/// Ecran Programmation du poste Avalonia (lot 3), entree « Programmation » du rail (Ctrl+L) : six onglets dans l'ordre du metier — LOG, GRILLE,
/// HORLOGES, SÉQUENCES, RÈGLES, CAMPAGNES — et le dialogue Générer / Régénérer. Compose les ViewModels
/// (<see cref="LogEditorViewModel"/> et ses editeurs) : l'ecran ajoute la sous-navigation, le clavier de chaque onglet (catalogue, regle T6),
/// la garde des modifications non enregistrees (badge « ● » du rail et des onglets, phrase qui nomme ce qui serait perdu), le volet des
/// touches (F1) et le voice track d'une heure planifiee ouvert dans l'ecran Voice track. L'antenne continue derriere.
/// Contrat 1.13 : septieme onglet VOICE TRACK (<see cref="VoiceTrackPageViewModel"/>), les voix a preparer a l'avance. Droits du serveur : le
/// programmateur et l'administrateur ont les sept onglets ; l'animateur (et l'observateur, en lecture) n'a que VOICE TRACK, le reste de la
/// programmation ne lui est pas montre.
/// </summary>
public sealed partial class ProgrammingScreenViewModel : ScreenViewModel, IScreenKeyHandler
{
    private readonly StationSession _session;
    private readonly TimeZoneInfo _tz;
    private Task? _init;

    public ProgrammingScreenViewModel(StationSession session, IUiClock clock, IDialogService dialogs, Func<DateTime>? utcNow = null, TimeZoneInfo? tz = null)
        : base("programmation", "Programmation", "Icon.calendar-clock")
    {
        _session = session;
        _tz = tz ?? TimeZoneInfo.Local;
        Dialogs = dialogs;
        // Les onglets de la programmation : a qui peut y modifier quelque chose. Sinon, les voix seules, comme avant.
        CanProgram = session.Can(Perm.ProgrammationLog) || session.Can(Perm.ProgrammationGenerer) || session.Can(Perm.ProgrammationHorloges) || session.Can(Perm.ProgrammationGrille) || session.Can(Perm.ProgrammationRegles) || session.Can(Perm.ProgrammationCampagnes);
        Log = new LogEditorViewModel(session.Log, dialogs, session.StationId, session.Main.StationName, tz, utcNow, session.Media)
        {
            // « Régénérer l'heure » / « Régénérer la suite » : droit « Générer » ; la suite entre dans la playlist d'antenne : droit de charger les heures
            // en plus (le serveur les verifie de toute facon : 403 avec le droit manquant).
            CanGenerate = session.Can(Perm.ProgrammationGenerer),
            CanLoadHours = session.Can(Perm.AntenneHeures),
        };
        var media = new MediaBrowserViewModel(session.Media, clock, Log.HourInsertTarget, session.MediaPfl, canEdit: false, dialogs) { PflVolume = session.Listening?.Pfl };
        LogPage = new LogPageViewModel(Log, media) { MediaStore = session.Media };
        // Double-clic ou F2 dans le volet Médiathèque : la fiche s'ouvre dans l'ecran Médiathèque, ou elle vit.
        media.DetailRequested += id => OpenMediaSheet?.Invoke(id);
        GridPage = new GridPageViewModel(Log.GridEditor);
        CampaignPage = new CampaignPageViewModel(Log.CampaignEditor, utcNow is null ? null : () => DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(utcNow(), tz ?? TimeZoneInfo.Local)));
        VoicePage = new VoiceTrackPageViewModel(session.Log, dialogs, session.StationId, session.Can(Perm.VoixEnregistrer), tz, utcNow, clock)
        {
            Audition = session.Studio?.PflAudition,
            ListenVolume = session.Listening?.Pfl,
            ResolveVoiceFile = ResolveVoiceFileAsync,
            OpenInLogRequested = CanProgram ? OpenInLog : null,
        };
        VoicePage.HourChanged += hour => Log.ApplyEditedHour(hour);
        Log.GenerateRequested += vm => Generate = vm;
        var all = new[]
        {
            new ProgrammingTabItem(ProgrammingTab.Log, "Icon.list", "la journée heure par heure, conflits, retouches"),
            new ProgrammingTabItem(ProgrammingTab.Grid, "Icon.layout-grid", "horloge et séquence de chaque heure de la semaine"),
            new ProgrammingTabItem(ProgrammingTab.Clocks, "Icon.clock", "le déroulé d'une heure, créneau par créneau"),
            new ProgrammingTabItem(ProgrammingTab.Sequences, "Icon.list-music", "l'ordre des catégories musicales de chaque bloc"),
            new ProgrammingTabItem(ProgrammingTab.Rules, "Icon.sliders-horizontal", "séparations et assouplissement du tirage"),
            new ProgrammingTabItem(ProgrammingTab.Campaigns, "Icon.megaphone", "spots, période et passages réservés par écran"),
            new ProgrammingTabItem(ProgrammingTab.VoiceTracks, "Icon.mic", "les voix à préparer à l'avance, heure par heure"),
        };
        Tabs = CanProgram ? all : all.Where(t => t.Tab == ProgrammingTab.VoiceTracks).ToArray();
        if (!CanProgram) Log.SelectedTab = ProgrammingTab.VoiceTracks;
        foreach (var t in Tabs) t.IsSelected = t.Tab == SelectedTab;
        Log.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName != nameof(LogEditorViewModel.SelectedTabIndex)) return;
            OnTabChanged();
            OnPropertyChanged(nameof(CanEditSelectedTab));
            OnPropertyChanged(nameof(ReadOnlyHint));
            OnPropertyChanged(nameof(ShowReadOnlyHint));
        };
        VoicePage.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(VoiceTrackPageViewModel.Schedule)) RefreshVoiceCount(); };
        foreach (var editor in new INotifyPropertyChanged[] { Log.GridEditor, Log.ClockEditor, Log.SequenceEditor, Log.RulesEditor, Log.CampaignEditor })
            editor.PropertyChanged += (_, e) => { if (e.PropertyName is "IsDirty" or "HasPendingInput" or "DirtyCount" or "Code" or "Name" or "IsNew") RefreshUnsaved(); };
        session.Sync.Changed += OnSync;
    }

    /// <summary>Programmateur ou administrateur : les sept onglets ; sinon VOICE TRACK seulement (droits du serveur, contrat 1.13).</summary>
    public bool CanProgram { get; }

    /// <summary>Droit qu'il faut pour modifier un onglet (ADR-0059).</summary>
    public static string EditPermission(ProgrammingTab tab) => tab switch
    {
        ProgrammingTab.Log => Perm.ProgrammationLog,
        ProgrammingTab.Grid => Perm.ProgrammationGrille,
        ProgrammingTab.Clocks or ProgrammingTab.Sequences => Perm.ProgrammationHorloges,
        ProgrammingTab.Rules => Perm.ProgrammationRegles,
        ProgrammingTab.Campaigns => Perm.ProgrammationCampagnes,
        _ => Perm.VoixEnregistrer,
    };

    /// <summary>Ce compte peut modifier l'onglet ouvert.</summary>
    public bool CanEditSelectedTab => _session.Can(EditPermission(SelectedTab));
    /// <summary>Sur un onglet que le compte peut lire sans le modifier, la raison, en haut de l'onglet ; le serveur refuse de toute facon.</summary>
    public string ReadOnlyHint => CanEditSelectedTab || SelectedTab == ProgrammingTab.VoiceTracks ? "" : $"Lecture seule : votre compte n'a pas le droit « {PermissionCatalog.LabelOf(EditPermission(SelectedTab))} » sur cette station. Ce que vous essayerez de changer sera refusé.";
    public bool ShowReadOnlyHint => ReadOnlyHint.Length > 0;
    /// <summary>Programmation › VOICE TRACK : les voix a preparer a l'avance (contrat 1.13).</summary>
    public VoiceTrackPageViewModel VoicePage { get; }
    private ProgrammingTabItem? TabOf(ProgrammingTab tab) => Tabs.FirstOrDefault(t => t.Tab == tab);

    private void RefreshVoiceCount()
    {
        if (TabOf(ProgrammingTab.VoiceTracks) is { } tab) tab.CountText = VoicePage.ToRecord > 0 ? VoicePage.ToRecord.ToString(System.Globalization.CultureInfo.InvariantCulture) : "";
    }

    /// <summary>
    /// Enregistrement des emplacements voice track dans l'ecran Voice track (pose par la coquille) : une voix ou la suite ; null = « Enregistrer »
    /// grise (dans VOICE TRACK et dans le LOG).
    /// </summary>
    public Func<VoiceSlotRecording, Task<bool>>? OpenSlotRecording
    {
        get => _openSlotRecording;
        set
        {
            _openSlotRecording = value;
            VoicePage.OpenRecorder = value;
            if (_openVoiceTrack is not null) Log.VoiceTracks = new ScreenVoiceTracks(this);
        }
    }
    private Func<VoiceSlotRecording, Task<bool>>? _openSlotRecording;

    /// <summary>« Ouvrir dans le LOG » : l'onglet LOG sur la journee, l'heure et la ligne de la voix.</summary>
    private void OpenInLog(VoiceTrackScheduleItemDto item)
    {
        SelectedTab = ProgrammingTab.Log;
        _init ??= Task.CompletedTask;
        _ = Log.GoToEntryAsync(item.HourStartUtc, item.LogEntryId);
    }

    /// <summary>
    /// Fichier lisible d'une voix enregistree (« Écouter ») : celui du voice track rendu lisible sur ce poste (rapatrie du serveur, ou partage
    /// monte), sinon celui de la ligne de log quand il est visible d'ici (demonstration).
    /// </summary>
    private async Task<string?> ResolveVoiceFileAsync(VoiceTrackScheduleItemDto item)
    {
        if (item.MediaItemId is { } id)
        {
            try { if (await _session.MediaCues.GetAsync(id) is { FilePath.Length: > 0 } cue && File.Exists(cue.FilePath)) return cue.FilePath; }
            catch (Exception) { }
        }
        try
        {
            var hours = await _session.Log.GetHoursAsync(_session.StationId, item.HourStartUtc, item.HourStartUtc.AddHours(1));
            var line = hours.SelectMany(h => h.Entries).FirstOrDefault(e => e.Id == item.LogEntryId);
            string? path = item.Kind == VoiceTrackScheduleKind.Overlay ? line?.Overlay?.FilePath : line?.FilePath;
            return path is { Length: > 0 } && File.Exists(path) ? path : null;
        }
        catch (Exception) { return null; }
    }

    public IDialogService Dialogs { get; }
    public LogEditorViewModel Log { get; }
    public LogPageViewModel LogPage { get; }
    public GridPageViewModel GridPage { get; }
    public GridEditorViewModel Grid => Log.GridEditor;
    public ClockEditorViewModel Clocks => Log.ClockEditor;
    public SequenceEditorViewModel Sequences => Log.SequenceEditor;
    public RulesEditorViewModel Rules => Log.RulesEditor;
    public CampaignPageViewModel CampaignPage { get; }
    public CampaignEditorViewModel Campaigns => Log.CampaignEditor;
    public IReadOnlyList<ProgrammingTabItem> Tabs { get; }
    public override bool AntennaKeysActive => false;

    /// <summary>Navigation de la coquille (posee par elle) : Échap revient a l'antenne, « Ouvrir la médiathèque » y va.</summary>
    public Action<string>? Navigate { get; set; }

    /// <summary>Fiche d'un element du volet Médiathèque (posee par la coquille : l'ecran Médiathèque s'ouvre sur sa fiche) ; null = sans effet.</summary>
    public Action<long>? OpenMediaSheet { get; set; }

    /// <summary>Ouverture du voice track d'une heure planifiee dans l'ecran Voice track (posee par la coquille) ; null = menus grises.</summary>
    public Func<LogVoiceTrackRequest, Action<LogHourDto, string>, Action<string>?, Task<bool>>? OpenVoiceTrack
    {
        get => _openVoiceTrack;
        set { _openVoiceTrack = value; Log.VoiceTracks = value is null ? null : new ScreenVoiceTracks(this); }
    }
    private Func<LogVoiceTrackRequest, Action<LogHourDto, string>, Action<string>?, Task<bool>>? _openVoiceTrack;

    // ------------------------------------------------------------------ chargement

    /// <summary>
    /// Premiere visite : la journee courante (les autres onglets se chargent a leur premiere ouverture) ; sans droit de programmation, les voix
    /// a preparer seulement.
    /// </summary>
    public Task EnsureLoadedAsync()
    {
        if (SelectedTab == ProgrammingTab.VoiceTracks) _ = VoicePage.EnsureLoadedAsync();
        return _init ??= CanProgram ? Log.LoadAsync() : VoicePage.EnsureLoadedAsync();
    }

    public override void OnActivated()
    {
        _ = EnsureLoadedAsync();
        ApplyPendingSync();
    }

    public override void OnDeactivated()
    {
        // La pre-ecoute du volet Médiathèque, ou l'ecoute d'une voix, ne continue pas derriere un autre ecran.
        if (LogPage.Media is { IsPflPlaying: true } m && m.PflCommand.CanExecute(null)) m.PflCommand.Execute(null);
        VoicePage.StopListening();
    }

    // ------------------------------------------------------------------ onglets

    public ProgrammingTab SelectedTab
    {
        get => Log.SelectedTab;
        set => Log.SelectedTab = value;
    }

    public bool IsLogTab => SelectedTab == ProgrammingTab.Log;
    public bool IsGridTab => SelectedTab == ProgrammingTab.Grid;
    public bool IsClocksTab => SelectedTab == ProgrammingTab.Clocks;
    public bool IsSequencesTab => SelectedTab == ProgrammingTab.Sequences;
    public bool IsRulesTab => SelectedTab == ProgrammingTab.Rules;
    public bool IsCampaignsTab => SelectedTab == ProgrammingTab.Campaigns;
    public bool IsVoiceTracksTab => SelectedTab == ProgrammingTab.VoiceTracks;

    [RelayCommand]
    private void SelectTab(ProgrammingTabItem? tab) { if (tab is not null) SelectedTab = tab.Tab; }

    private void OnTabChanged()
    {
        // Un onglet que ce compte n'a pas (lien d'un autre ecran, palette) ramene a VOICE TRACK.
        if (TabOf(SelectedTab) is null) { SelectedTab = Tabs[0].Tab; return; }
        foreach (var t in Tabs) t.IsSelected = t.Tab == SelectedTab;
        OnPropertyChanged(nameof(SelectedTab));
        OnPropertyChanged(nameof(IsLogTab)); OnPropertyChanged(nameof(IsGridTab)); OnPropertyChanged(nameof(IsClocksTab));
        OnPropertyChanged(nameof(IsSequencesTab)); OnPropertyChanged(nameof(IsRulesTab)); OnPropertyChanged(nameof(IsCampaignsTab));
        OnPropertyChanged(nameof(IsVoiceTracksTab));
        OnPropertyChanged(nameof(Keys));
        OnPropertyChanged(nameof(KeysTitle));
        if (SelectedTab == ProgrammingTab.Grid) GridPage.Validate();
        if (SelectedTab == ProgrammingTab.VoiceTracks) _ = VoicePage.EnsureLoadedAsync();
        else VoicePage.StopListening();
        ApplyPendingSync();
    }

    private void StepTab(int delta)
    {
        int n = Tabs.Count;
        int i = Math.Max(0, Tabs.ToList().FindIndex(t => t.Tab == SelectedTab));
        SelectedTab = Tabs[((i + delta) % n + n) % n].Tab;
    }

    // ------------------------------------------------------------------ modifications non enregistrees

    public bool HasUnsavedChanges => Log.HasUnsavedChanges;
    /// <summary>« Non enregistré : la grille (3 cases), l'horloge MATIN » ; vide quand tout est enregistre.</summary>
    public string UnsavedText => Log.UnsavedParts() is { Count: > 0 } parts ? "Non enregistré : " + string.Join(", ", parts) : "";
    public bool HasUnsavedText => UnsavedText.Length > 0;

    private void RefreshUnsaved()
    {
        if (TabOf(ProgrammingTab.Grid) is { } grid) grid.HasUnsaved = Grid.DirtyCount > 0;
        if (TabOf(ProgrammingTab.Clocks) is { } clocks) clocks.HasUnsaved = Clocks.IsDirty || Clocks.HasPendingInput; // une heure tapee pas encore appliquee compte
        if (TabOf(ProgrammingTab.Sequences) is { } sequences) sequences.HasUnsaved = Sequences.IsDirty;
        if (TabOf(ProgrammingTab.Rules) is { } rules) rules.HasUnsaved = Rules.IsDirty;
        if (TabOf(ProgrammingTab.Campaigns) is { } campaigns) campaigns.HasUnsaved = Campaigns.IsDirty;
        ResumeDeferredSync();
        Badge = HasUnsavedChanges ? "●" : "";
        BadgeTone = "warning";
        OnPropertyChanged(nameof(HasUnsavedChanges));
        OnPropertyChanged(nameof(UnsavedText));
        OnPropertyChanged(nameof(HasUnsavedText));
    }

    /// <summary>
    /// Avant de fermer le poste : confirmation dans la fenetre qui nomme ce qui serait perdu (« Non enregistré : la grille (3 cases), l'horloge
    /// MATIN »), focus sur « Continuer l'édition ». Vrai si rien n'est en cours ou si l'operateur abandonne ses modifications.
    /// </summary>
    public Task<bool> ConfirmDiscardAllAsync()
        => !HasUnsavedChanges ? Task.FromResult(true)
        : Dialogs.ConfirmAsync("Quitter sans enregistrer la programmation ?", $"{UnsavedText}. Ces modifications seront perdues.",
            "Quitter sans enregistrer", ConfirmSeverity.Destructive, "Continuer l'édition");

    /// <summary>Va a l'onglet qui garde la premiere modification non enregistree (lien de la phrase « Non enregistré »).</summary>
    [RelayCommand]
    private void ShowUnsaved()
    {
        if (Tabs.FirstOrDefault(t => t.HasUnsaved) is { } tab) SelectedTab = tab.Tab;
    }

    // ------------------------------------------------------------------ change ailleurs (contrat 1.14)

    /// <summary>
    /// Ce que lit chaque onglet : ce qu'il affiche et modifie (« propre » : un editeur modifie le signale par le bandeau) et ce dont il tire ses
    /// listes de choix (« contexte » : relu en silence des qu'il n'a plus rien en attente, sans bandeau).
    /// </summary>
    private static readonly IReadOnlyDictionary<ProgrammingTab, (IReadOnlySet<string> Own, IReadOnlySet<string> Context)> TabDomains =
        new Dictionary<ProgrammingTab, (IReadOnlySet<string>, IReadOnlySet<string>)>
        {
            [ProgrammingTab.Log] = (StationSync.Set(SyncDomains.Log), StationSync.Set(SyncDomains.Lists)),
            [ProgrammingTab.Grid] = (StationSync.Set(SyncDomains.Grid), StationSync.Set(SyncDomains.Clocks, SyncDomains.Sequences, SyncDomains.Lists)),
            [ProgrammingTab.Clocks] = (StationSync.Set(SyncDomains.Clocks), StationSync.Set(SyncDomains.Categories, SyncDomains.Sequences, SyncDomains.Lists)),
            [ProgrammingTab.Sequences] = (StationSync.Set(SyncDomains.Sequences), StationSync.Set(SyncDomains.Categories, SyncDomains.Clocks, SyncDomains.Grid)),
            [ProgrammingTab.Rules] = (StationSync.Set(SyncDomains.Rules), StationSync.Set(SyncDomains.Categories)),
            [ProgrammingTab.Campaigns] = (StationSync.Set(SyncDomains.Campaigns), StationSync.Set(SyncDomains.Lists, SyncDomains.Media)),
            [ProgrammingTab.VoiceTracks] = (StationSync.Set(SyncDomains.Voice, SyncDomains.Log), StationSync.Set()),
        };

    /// <summary>Domaines a relire par onglet : onglet cache, ecran ferme, ou editeur qui garde des modifications.</summary>
    private readonly Dictionary<ProgrammingTab, HashSet<string>> _pendingSync = new();
    /// <summary>Onglets dont un editeur modifie voit sa propre donnee changer ailleurs : bandeau « Modifié ailleurs · Recharger ».</summary>
    private readonly HashSet<ProgrammingTab> _externalTabs = new();
    /// <summary>Derniere fois qu'un editeur est redevenu propre (enregistre, abandonne) : son propre enregistrement revient du serveur juste apres.</summary>
    private readonly Dictionary<ProgrammingTab, DateTime> _cleanAtUtc = new();
    private readonly HashSet<ProgrammingTab> _wasDirty = new();
    private bool _mediaStale;
    /// <summary>Delai pendant lequel l'echo d'un enregistrement fait ici n'allume pas le bandeau d'un editeur de nouveau modifie.</summary>
    public static readonly TimeSpan OwnSaveEcho = TimeSpan.FromSeconds(3);

    /// <summary>L'onglet affiche garde des modifications alors que sa donnee a change ailleurs : le bandeau le dit, avec « Recharger ».</summary>
    public bool HasExternalChange => _externalTabs.Contains(SelectedTab);
    public string ExternalChangeText => SyncText.ModifiedElsewhere;
    public string ExternalReloadLabel => SyncText.Reload;
    public string ExternalReloadHint => SyncText.ReloadHint;

    private bool IsTabVisible(ProgrammingTab tab) => IsActive && SelectedTab == tab;

    private bool IsTabLoaded(ProgrammingTab tab) => tab switch
    {
        ProgrammingTab.Log => CanProgram && _init is not null,
        ProgrammingTab.VoiceTracks => VoicePage.IsLoaded,
        _ => CanProgram && Log.IsTabLoaded(tab),
    };

    private bool IsTabDirty(ProgrammingTab tab) => tab switch
    {
        ProgrammingTab.Grid => Grid.DirtyCount > 0,
        ProgrammingTab.Clocks => Clocks.IsDirty || Clocks.HasPendingInput, // une heure en cours de saisie compte : une relecture l'effacerait
        ProgrammingTab.Sequences => Sequences.IsDirty,
        ProgrammingTab.Rules => Rules.IsDirty,
        ProgrammingTab.Campaigns => Campaigns.IsDirty,
        _ => false,
    };

    /// <summary>
    /// Domaines changes ailleurs : chaque onglet deja lu qui en depend se relit en silence s'il est affiche (selection gardee), plus tard sinon
    /// (a son ouverture) ; un editeur qui garde des modifications n'est jamais relu : le bandeau le dit si sa propre donnee a change, et il se
    /// relit des qu'il redevient propre. Le volet Médiathèque du LOG suit la mediatheque.
    /// </summary>
    private void OnSync(IReadOnlySet<string> domains)
    {
        if (domains.Overlaps(StationSync.Library) && LogPage.IsMediaLoaded && LogPage.Media is { } media)
        {
            if (IsTabVisible(ProgrammingTab.Log) && Log.IsMediaOpen) _ = media.ReloadSilentlyAsync(); else _mediaStale = true;
        }
        var now = DateTime.UtcNow;
        foreach (var tab in Tabs.Select(t => t.Tab))
        {
            if (!IsTabLoaded(tab)) continue;
            var (own, context) = TabDomains[tab];
            var hit = domains.Where(d => own.Contains(d) || context.Contains(d)).ToList();
            if (hit.Count == 0) continue;
            if (!_pendingSync.TryGetValue(tab, out var pending)) _pendingSync[tab] = pending = new HashSet<string>(StringComparer.Ordinal);
            pending.UnionWith(hit);
            if (IsTabDirty(tab))
            {
                bool echo = _cleanAtUtc.TryGetValue(tab, out var clean) && now - clean < OwnSaveEcho;
                if (!echo && hit.Any(own.Contains)) _externalTabs.Add(tab);
            }
            else if (IsTabVisible(tab)) _ = ReloadTabAsync(tab);
        }
        OnPropertyChanged(nameof(HasExternalChange));
    }

    /// <summary>Onglet affiche (ouverture de l'ecran, changement d'onglet) : ce qui a change pendant qu'il etait cache se relit maintenant.</summary>
    private void ApplyPendingSync()
    {
        OnPropertyChanged(nameof(HasExternalChange));
        if (!IsActive) return;
        var tab = SelectedTab;
        if (_pendingSync.ContainsKey(tab) && !IsTabDirty(tab)) _ = ReloadTabAsync(tab);
        if (_mediaStale && tab == ProgrammingTab.Log && Log.IsMediaOpen && LogPage.Media is { } media) { _mediaStale = false; _ = media.ReloadSilentlyAsync(); }
    }

    /// <summary>Un editeur redevient propre (enregistre, abandonne) : ce qui avait change ailleurs se relit (affiche) ou attend son ouverture.</summary>
    private void ResumeDeferredSync()
    {
        foreach (var tab in new[] { ProgrammingTab.Grid, ProgrammingTab.Clocks, ProgrammingTab.Sequences, ProgrammingTab.Rules, ProgrammingTab.Campaigns })
        {
            bool dirty = IsTabDirty(tab);
            if (dirty) { _wasDirty.Add(tab); continue; }
            if (_wasDirty.Remove(tab)) _cleanAtUtc[tab] = DateTime.UtcNow;
            if (!_pendingSync.ContainsKey(tab)) continue;
            _externalTabs.Remove(tab);
            if (IsTabVisible(tab)) _ = ReloadTabAsync(tab);
        }
        OnPropertyChanged(nameof(HasExternalChange));
    }

    /// <summary>Relit un onglet en gardant ce qui y est choisi (journee, heure, ligne, horloge, creneau, sequence, campagne, voix).</summary>
    private async Task ReloadTabAsync(ProgrammingTab tab)
    {
        // Une relecture a la fois par onglet : ce qui change pendant qu'elle tourne la relance a la fin (jamais deux chargements meles).
        if (!_reloadingTabs.Add(tab)) return;
        try
        {
            do
            {
                _pendingSync.Remove(tab, out var domains);
                domains ??= new HashSet<string>(StringComparer.Ordinal);
                _externalTabs.Remove(tab);
                OnPropertyChanged(nameof(HasExternalChange));
                switch (tab)
                {
                    case ProgrammingTab.Log: await Log.ReloadFromServerAsync(lists: domains.Contains(SyncDomains.Lists)); break;
                    case ProgrammingTab.Grid: await Grid.ReloadFromServerAsync(lists: domains.Contains(SyncDomains.Lists)); break;
                    case ProgrammingTab.Clocks: await Clocks.ReloadFromServerAsync(); break;
                    case ProgrammingTab.Sequences: await Sequences.LoadAsync(); break;
                    case ProgrammingTab.Rules: await Rules.LoadAsync(); break;
                    case ProgrammingTab.Campaigns: await Campaigns.ReloadFromServerAsync(lists: domains.Contains(SyncDomains.Lists), spots: domains.Contains(SyncDomains.Media)); break;
                    case ProgrammingTab.VoiceTracks: await VoicePage.LoadAsync(); break;
                }
            } while (_pendingSync.ContainsKey(tab) && !IsTabDirty(tab) && IsTabVisible(tab));
        }
        finally { _reloadingTabs.Remove(tab); }
    }

    private readonly HashSet<ProgrammingTab> _reloadingTabs = new();

    /// <summary>« Recharger » du bandeau : la version du serveur remplace les modifications de l'onglet, apres confirmation qui dit ce qui sera perdu.</summary>
    [RelayCommand]
    private async Task ReloadExternal()
    {
        var tab = SelectedTab;
        if (IsTabDirty(tab) && !await Dialogs.ConfirmAsync($"Recharger l'onglet {ProgrammingTabs.Name(tab)} ?",
                $"{UnsavedText}. La version du serveur, modifiée ailleurs, remplacera ces modifications.", "Recharger", ConfirmSeverity.Destructive, "Continuer l'édition"))
            return;
        // L'onglet n'a plus de modifications a garder : la grille ne redemande pas (ses cases reprennent leur valeur enregistree).
        if (tab == ProgrammingTab.Grid) Grid.DiscardEdits();
        // Les sequences de meme : leur relecture garde une modification en cours, ici l'operateur a accepte de la perdre.
        if (tab == ProgrammingTab.Sequences) Sequences.DiscardEdits();
        await ReloadTabAsync(tab);
    }

    // ------------------------------------------------------------------ dialogue Générer / Régénérer

    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsGenerateOpen))] private GenerateViewModel? _generate;
    public bool IsGenerateOpen => Generate is not null;

    /// <summary>« Régénérer… » : le dialogue sur la journee affichee (apercu obligatoire avant d'ecrire).</summary>
    [RelayCommand]
    private void OpenGenerate()
    {
        if (!_session.Can(Perm.ProgrammationGenerer))
        {
            _ = Dialogs.InfoAsync("Génération indisponible", $"Votre compte n'a pas le droit « {PermissionCatalog.LabelOf(Perm.ProgrammationGenerer)} » sur cette station.");
            return;
        }
        if (Log.OpenGenerateCommand.CanExecute(null)) Log.OpenGenerateCommand.Execute(null);
    }

    partial void OnGenerateChanged(GenerateViewModel? value)
    {
        // A l'ouverture : une generation en cours sur le serveur (lancee avant une fermeture ou une coupure, ou par un autre poste) se suit ; sinon
        // l'apercu se calcule, on lit d'abord ce qui sera ecrit.
        if (value is not null) _ = value.OpenAsync();
    }

    /// <summary>
    /// Fermer pendant une generation ne l'arrete pas (complement ADR-0011 du 2026-11-09) : elle continue sur le serveur, le dialogue ferme la suit encore
    /// (le meme, retrouve a la reouverture : une seule interrogation) et le LOG se relit a la fin. Jour par jour face a un serveur ancien : le jour en
    /// cours va au bout, les suivants ne partent pas, et le LOG le dit.
    /// </summary>
    [RelayCommand]
    private void CloseGenerate()
    {
        if (Generate is { IsRunning: true } running)
        {
            Log.Status = running.Detach();
            Log.HasError = false;
        }
        Generate = null;
    }

    // ------------------------------------------------------------------ touches (F1)

    [ObservableProperty] private bool _showKeys;
    [RelayCommand] private void ToggleKeys() => ShowKeys = !ShowKeys;

    public static ShortcutScope ScopeOf(ProgrammingTab tab) => tab switch
    {
        ProgrammingTab.Grid => ShortcutScope.Grid,
        ProgrammingTab.Clocks => ShortcutScope.Clocks,
        ProgrammingTab.Sequences => ShortcutScope.Sequences,
        ProgrammingTab.Rules => ShortcutScope.Rules,
        ProgrammingTab.Campaigns => ShortcutScope.Campaigns,
        ProgrammingTab.VoiceTracks => ShortcutScope.VoiceTracks,
        _ => ShortcutScope.Log,
    };

    /// <summary>Touches de l'onglet affiche puis celles de toute la Programmation (aide F1), du catalogue.</summary>
    public IReadOnlyList<KeyUse> Keys => ShortcutCatalog.UsesIn(ScopeOf(SelectedTab)).Concat(ShortcutCatalog.UsesIn(ShortcutScope.Programming)).ToList();
    public string KeysTitle => $"Touches · {ShortcutCatalog.ScopeName(ScopeOf(SelectedTab))}";

    // ------------------------------------------------------------------ clavier (catalogue, portees Programmation, LOG, GRILLE…)

    /// <summary>La vue donne le focus au volet de modification du creneau (Entrée dans la liste des creneaux).</summary>
    public event Action? FocusSlotEditorRequested;

    public bool HandleKey(KeyChord chord, bool inTextInput)
    {
        var mods = chord.Modifiers;
        string key = ShortcutMap.Normalize(chord.Key);
        bool plain = mods == KeyModifiers.None, ctrl = mods == KeyModifiers.Control, alt = mods == KeyModifiers.Alt, ctrlShift = mods == (KeyModifiers.Control | KeyModifiers.Shift);
        bool Run(System.Windows.Input.ICommand c, object? p = null) { if (c.CanExecute(p)) c.Execute(p); return true; }

        // 1. dialogue Générer : ses touches (F5 apercu, Ctrl+Entrée ecrire, Échap fermer) ; les touches des onglets ne passent pas dessous,
        //    le reste va a ses champs ; FADE, STOP et les modes restent valables (le dialogue n'est pas modal pour l'antenne).
        if (Generate is { } gen)
        {
            if (key == "Escape" && plain) { CloseGenerate(); return true; }
            if (key == "F5" && plain) return Run(gen.PreviewCommand);
            if (key == "Return" && ctrl) return Run(gen.RunCommand);
            return false;
        }
        // 2. volets : touches (F1), aide des conflits
        if (ShowKeys && (key is "Escape" or "F1") && plain) { ShowKeys = false; return true; }
        if (LogPage.ShowConflictHelp && key == "Escape" && plain) { LogPage.ShowConflictHelp = false; return true; }
        if (key == "F1" && plain) { ShowKeys = !ShowKeys; return true; }
        // 3. onglets : Alt+1 a Alt+7 (ceux du compte), Ctrl+Page suiv. / préc.
        if (alt && key.Length == 2 && key[0] == 'D' && key[1] is >= '1' and <= '7')
        {
            if (TabOf((ProgrammingTab)(key[1] - '1')) is { } tab) SelectedTab = tab.Tab;
            return true;
        }
        if (ctrl && key == "PageDown") { StepTab(+1); return true; }
        if (ctrl && key == "PageUp") { StepTab(-1); return true; }

        return SelectedTab switch
        {
            ProgrammingTab.Log => LogKey(key, plain, ctrl, alt, ctrlShift, mods, inTextInput, Run),
            ProgrammingTab.Grid => GridKey(key, plain, ctrl, mods, inTextInput, Run),
            ProgrammingTab.Clocks => ClockKey(key, plain, ctrl, inTextInput, Run),
            ProgrammingTab.Sequences => SequenceKey(key, plain, ctrl, inTextInput, Run),
            ProgrammingTab.Rules => key == "S" && ctrl && Run(Rules.SaveCommand),
            ProgrammingTab.Campaigns => CampaignKey(key, plain, ctrl, inTextInput, Run),
            ProgrammingTab.VoiceTracks => VoiceTrackKey(key, plain, ctrl, alt, inTextInput, Run),
            _ => false,
        };
    }

    /// <summary>
    /// VOICE TRACK : Alt+← → (jour), Alt+Origine (aujourd'hui), F5, Entrée (enregistrer la voix choisie), Ctrl+Entrée (enregistrer la suite),
    /// Suppr (vider, confirme), Ctrl+P (ecouter / arreter), Échap (arrete l'ecoute, sinon revient a l'antenne) ; Espace ne joue rien (regle T6).
    /// </summary>
    private bool VoiceTrackKey(string key, bool plain, bool ctrl, bool alt, bool inTextInput, Func<System.Windows.Input.ICommand, object?, bool> run)
    {
        bool Run(System.Windows.Input.ICommand c, object? p = null) => run(c, p);
        var page = VoicePage;
        switch (key)
        {
            case "Left" when alt: return Run(page.PreviousDayCommand);
            case "Right" when alt: return Run(page.NextDayCommand);
            case "Home" when alt: return Run(page.GoTodayCommand);
            case "F5" when plain: return Run(page.RefreshCommand);
            case "Return" when ctrl: return Run(page.RecordNextCommand);
            case "P" when ctrl: return Run(page.ListenCommand);
        }
        if (inTextInput) return false;
        switch (key)
        {
            case "Return" when plain: return Run(page.RecordCommand);
            case "Delete" when plain: return Run(page.ClearCommand);
            case "Escape" when plain:
                if (page.IsListening) { page.StopListening(); return true; }
                Navigate?.Invoke("antenne");
                return true;
            case "Space" when plain: return true; // rien ne joue dans une liste (regle T6)
        }
        return false;
    }

    private bool LogKey(string key, bool plain, bool ctrl, bool alt, bool ctrlShift, KeyModifiers mods, bool inTextInput, Func<System.Windows.Input.ICommand, object?, bool> run)
    {
        bool Run(System.Windows.Input.ICommand c, object? p = null) => run(c, p);
        if (LogAddKey(key, plain, ctrl, mods, inTextInput) is { } added) return added;
        switch (key)
        {
            case "Left" when alt: return Run(Log.PreviousDayCommand);
            case "Right" when alt: return Run(Log.NextDayCommand);
            case "Home" when alt: return Run(Log.TodayCommand);
            case "Up" when alt: return Run(Log.PreviousHourCommand);
            case "Down" when alt: return Run(Log.NextHourCommand);
            case "N" when ctrlShift: return Run(Log.GoToNowCommand);
            case "G" when ctrlShift: OpenGenerate(); return true;
            case "E" when ctrlShift: return Run(Log.ExportHourCommand, "xml");
            case "I" when ctrl: return Run(Log.ImportHourCommand);
            case "F5" when plain: return Run(Log.RefreshCommand);
            case "M" when ctrl:
                if (LogPage.Media is null) return true;
                Log.IsMediaOpen = !Log.IsMediaOpen;
                if (Log.IsMediaOpen) LogPage.RequestMediaSearch();
                return true;
            case "F" when ctrl:
                if (LogPage.Media is null) return true;
                Log.IsMediaOpen = true;
                LogPage.RequestMediaSearch();
                return true;
        }
        // Volet Médiathèque : Entrée insere apres la ligne choisie, Maj+Entrée en fin d'heure (comme dans la mediatheque).
        if (LogPage.FocusInMedia && LogPage.Media is { } media)
        {
            if (key == "Return" && plain) return Run(media.InsertNextCommand);
            if (key == "Return" && mods == KeyModifiers.Shift) return Run(media.InsertEndCommand);
            if (key == "Escape" && plain && !inTextInput) { Log.IsMediaOpen = false; return true; }
            if (key == "P" && ctrl) return Run(media.PflCommand);
            if (key == "F2" && plain && !inTextInput) return Run(media.OpenDetailCommand);
            return false;
        }
        if (inTextInput) return false;
        switch (key)
        {
            case "R" when plain: return Run(Log.ReplaceSelectedCommand);
            case "Delete" when plain: return Run(Log.RemoveSelectedCommand);
            case "Up" when ctrl: return Run(Log.MoveUpCommand);
            case "Down" when ctrl: return Run(Log.MoveDownCommand);
            // Plusieurs lignes : Maj+↑ / ↓ etendent la selection, Ctrl+A prend l'heure, Suppr les retire (RemoveSelected).
            case "Up" when mods == KeyModifiers.Shift: return Run(Log.ExtendSelectionCommand, -1);
            case "Down" when mods == KeyModifiers.Shift: return Run(Log.ExtendSelectionCommand, 1);
            case "A" when ctrl: return Run(Log.SelectAllInHourCommand);
            case "Return" when plain && LogPage.SelectedRow is LogHourRow hour: return Run(LogPage.ToggleHourCommand, hour);
            case "Escape" when plain:
                if (Log.IsMediaOpen) { Log.IsMediaOpen = false; return true; }
                if (Log.HasMultiSelection) { Log.ClearMarks(); return true; } // plusieurs lignes : Échap revient a une seule
                Navigate?.Invoke("antenne");
                return true;
            case "Space" when plain: return true; // rien ne joue dans une liste (regle T6)
        }
        return false;
    }

    private bool GridKey(string key, bool plain, bool ctrl, KeyModifiers mods, bool inTextInput, Func<System.Windows.Input.ICommand, object?, bool> run)
    {
        bool Run(System.Windows.Input.ICommand c, object? p = null) => run(c, p);
        if (key == "S" && ctrl) return Run(Grid.SaveCommand);
        if (inTextInput) return false;
        bool shift = mods == KeyModifiers.Shift;
        switch (key)
        {
            case "Up" or "Down" or "Left" or "Right" when plain: return Run(Grid.MoveCursorCommand, key.ToLowerInvariant());
            case "Up" or "Down" or "Left" or "Right" when shift: return Run(Grid.ExtendCursorCommand, key.ToLowerInvariant());
            case "Return" when plain: return Run(Grid.AssignCommand);
            case "Delete" when plain: return Run(Grid.ClearCellsCommand);
            case "Escape" when plain: return Run(Grid.ClearSelectionCommand);
            case "A" when ctrl: return Run(Grid.SelectAllCommand);
            case "C" when ctrl: return Run(Grid.CopyCursorDayCommand);
            case "V" when ctrl: return Run(Grid.PasteCursorDayCommand);
            case "B" when ctrl: return Run(Grid.TogglePaintModeCommand);
            case "Space" when plain: return true;
        }
        return false;
    }

    private bool ClockKey(string key, bool plain, bool ctrl, bool inTextInput, Func<System.Windows.Input.ICommand, object?, bool> run)
    {
        bool Run(System.Windows.Input.ICommand c, object? p = null) => run(c, p);
        if (key == "S" && ctrl) return Run(Clocks.SaveCommand);
        if (key == "F2" && plain) return Run(Clocks.RenameCommand);
        if (inTextInput) return false;
        switch (key)
        {
            case "Insert" when plain: return Run(Clocks.InsertSlotCommand);
            case "D" when ctrl: return Run(Clocks.DuplicateSlotCommand);
            case "Delete" when plain: return Run(Clocks.RemoveSlotCommand);
            case "Up" when ctrl: return Run(Clocks.MoveSlotUpCommand);
            case "Down" when ctrl: return Run(Clocks.MoveSlotDownCommand);
            case "Return" when plain: FocusSlotEditorRequested?.Invoke(); return true;
            case "Space" when plain: return true;
        }
        return false;
    }

    /// <summary>Categorie choisie dans un bloc de la sequence affichee (Ctrl+↑/↓, Suppr) ; posee par la vue.</summary>
    [ObservableProperty] private SequenceSlotViewModel? _selectedSequenceSlot;

    /// <summary>
    /// Le clavier est dans le volet des categories ou dans la fenetre d'ajout : Suppr, Inser et Ctrl+↑/↓ ne visent pas la
    /// categorie choisie dans un bloc, l'arbre garde ses touches. Pose par la vue.
    /// </summary>
    public bool SequencePickerHasFocus { get; set; }

    partial void OnSelectedSequenceSlotChanged(SequenceSlotViewModel? value)
    {
        if (value is not null) Sequences.CurrentSlot = value;
    }

    private bool SequenceKey(string key, bool plain, bool ctrl, bool inTextInput, Func<System.Windows.Input.ICommand, object?, bool> run)
    {
        bool Run(System.Windows.Input.ICommand c, object? p = null) => run(c, p);
        if (key == "S" && ctrl) return Run(Sequences.SaveCommand);
        if (inTextInput || SequencePickerHasFocus) return false;
        // Inser : la fenetre d'ajout, pour placer une categorie apres celle choisie (a defaut en fin du premier bloc).
        if (key == "Insert" && plain)
        {
            if (SelectedSequenceSlot is { } current && Sequences.Blocks.Contains(current.Block)) return Run(Sequences.OpenAddAfterCommand, current);
            return Run(Sequences.OpenAddCommand, Sequences.Blocks.FirstOrDefault());
        }
        if (SelectedSequenceSlot is not { } slot) return false;
        switch (key)
        {
            case "Up" when ctrl: return Run(Sequences.MoveSlotUpCommand, slot);
            case "Down" when ctrl: return Run(Sequences.MoveSlotDownCommand, slot);
            case "Delete" when plain:
                Run(Sequences.RemoveSlotCommand, slot);
                SelectedSequenceSlot = null;
                return true;
        }
        return false;
    }

    private bool CampaignKey(string key, bool plain, bool ctrl, bool inTextInput, Func<System.Windows.Input.ICommand, object?, bool> run)
    {
        bool Run(System.Windows.Input.ICommand c, object? p = null) => run(c, p);
        if (key == "S" && ctrl) return Run(Campaigns.SaveCommand);
        if (inTextInput) return false;
        if (key == "Escape" && plain && CampaignPage.ShowReport) { CampaignPage.ShowReport = false; return true; }
        return false;
    }

    // ------------------------------------------------------------------ voice track d'une heure planifiee

    /// <summary>
    /// Les menus « Voice track avant / après / pendant » du LOG ouvrent l'ecran Voice track (lot 2) ; la validation modifie l'heure. Depuis le
    /// contrat 1.13, « Enregistrer la voix » / « Réenregistrer » sur un emplacement relit sa voix dans la liste des voix (contexte, marqueurs
    /// d'avant la prise) puis ouvre le meme ecran.
    /// </summary>
    private sealed class ScreenVoiceTracks : ILogVoiceTrackOpener
    {
        private readonly ProgrammingScreenViewModel _screen;
        public ScreenVoiceTracks(ProgrammingScreenViewModel screen) => _screen = screen;

        public void Open(LogVoiceTrackRequest request, Action<LogHourDto, string> applied, Action<string>? failed = null)
        {
            if (_screen.OpenVoiceTrack is not { } open) { failed?.Invoke("voice track indisponible sur ce poste"); return; }
            _ = open(request, applied, failed);
        }

        public bool SupportsSlots => _screen.OpenSlotRecording is not null;

        public void OpenSlot(LogEntryDto slot, string hourLabel, Action<LogHourDto, string> applied, Action<string>? failed = null)
            => _ = _screen.OpenSlotFromLogAsync(slot, hourLabel, applied, failed);
    }

    /// <summary>Emplacement choisi dans le LOG : sa voix relue dans la liste des voix de sa journee, puis l'ecran Voice track.</summary>
    private async Task OpenSlotFromLogAsync(LogEntryDto slot, string hourLabel, Action<LogHourDto, string> applied, Action<string>? failed)
    {
        if (OpenSlotRecording is not { } open) { failed?.Invoke("voice track indisponible sur ce poste"); return; }
        try
        {
            var day = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(slot.HourStartUtc, DateTimeKind.Utc), _tz));
            if (await VoicePage.ResolveAsync(slot.Id, day) is not { } item) { failed?.Invoke("emplacement introuvable dans la liste des voix (heure régénérée ?) : actualisez le LOG."); return; }
            if (!item.Editable) { failed?.Invoke("cette heure ne se prépare plus (chargée ou commencée)."); return; }
            await open(new VoiceSlotRecording(item, hourLabel, null, (hour, message) =>
            {
                applied(hour, message);
                if (VoicePage.Schedule is not null) _ = VoicePage.LoadAsync();
            }, failed));
        }
        catch (Exception ex) { failed?.Invoke(ex.Message); }
    }

    /// <summary>« Retour à la médiathèque » : depuis le volet du LOG, la mediatheque complete (fiche, ajouts).</summary>
    [RelayCommand] private void OpenLibrary() => Navigate?.Invoke("mediatheque");
}
