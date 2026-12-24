using System.Collections.ObjectModel;
using System.ComponentModel;
using CommunityToolkit.Mvvm.ComponentModel;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;
using Fmt = Radio.Client.Presentation.ViewModels.TimeText;

namespace Radio.Client.Presentation.Antenne;

/// <summary>Une alerte d'antenne lue d'un coup d'oeil : texte ecrit, gravite, icone.</summary>
public sealed record AntenneAlert(string Text, Severity Severity, string IconKey);

/// <summary>
/// Ecran Antenne du nouveau poste (ecran de reference). Toute la logique d'antenne reste dans <see cref="MainViewModel"/> (la meme que le
/// ancien client Windows : enchainement, verrou AUTO, backtiming, decks, PFL, cartwall) ; cet ecran n'ajoute que ce qui se lit d'un coup d'oeil.
/// <para>
/// Disposition (complement 2026-11 : le cartoucheur a son ecran, <see cref="CartwallScreenViewModel"/>) : a gauche la playlist sur toute la hauteur ; a droite les alertes, la
/// prochaine heure fixe, les actions de la playlist et les decks. Le deck a l'antenne est le repere principal (<see cref="PrimaryDeck"/>, en haut, la seule tres grande heure de l'ecran :
/// reste, heure de fin, progression) ; l'autre deck dessous (<see cref="SecondaryDeck"/> : depart prevu, duree, intro). Les places suivent les
/// roles et non les lettres : le grand compteur ne change jamais de place quand A et B alternent. Puis le temps jusqu'a la prochaine heure
/// fixe avec l'ecart projete, et les alertes ecrites (rien quand il n'y en a pas).
/// </para>
/// </summary>
public sealed partial class AntenneScreenViewModel : ScreenViewModel, IScreenKeyHandler
{
    private DateTime _now = DateTime.Now;
    private long _lastSecond = -1;

    public AntenneScreenViewModel(MainViewModel air, IUiClock clock) : base("antenne", "Antenne", "Icon.radio-tower")
    {
        Air = air;
        air.PropertyChanged += OnAirChanged;
        air.AddItemRequested += OpenAddPicker;
        foreach (var d in air.Decks) d.PropertyChanged += OnDeckChanged;
        clock.Tick += OnTick;
        RefreshDecks();
        RefreshGlance();
    }

    // ------------------------------------------------------------------ ajouter un element (Inser)

    /// <summary>Recherche « Ajouter un élément… » ouverte (null : fermee).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsAddPickerOpen))] private PlaylistAddPickerViewModel? _addPicker;
    public bool IsAddPickerOpen => AddPicker is not null;

    /// <summary>Ouvre la recherche, ancree sur <paramref name="anchor"/> ; sans recherche de mediatheque sur ce poste, la phrase le dit.</summary>
    public void OpenAddPicker(PlaylistItemViewModel? anchor)
    {
        if (Air.MediaSearcher is not { } search) { Air.LastInfo = "Médiathèque indisponible sur ce poste : ajout impossible."; return; }
        AddPicker = new PlaylistAddPickerViewModel(Air, anchor, search, CloseAddPicker);
    }

    public void CloseAddPicker() => AddPicker = null;

    public override void OnDeactivated() => CloseAddPicker();

    /// <summary>
    /// Recherche ouverte : la frappe reste au champ, ↑ ↓ choisissent, Entrée insere, Échap ferme. Sous la recherche, les touches qui agiraient sur
    /// la ligne de la playlist (Espace, Suppr, Inser, Ctrl+↑ ↓, Ctrl+Entrée) ne font rien ; FADE, STOP, les carts et les modes passent.
    /// </summary>
    public bool HandleKey(KeyChord chord, bool inTextInput)
    {
        if (AddPicker is not { } picker) return false;
        var key = ShortcutMap.Normalize(chord.Key);
        bool ctrl = chord.Has(KeyModifiers.Control);
        switch (key)
        {
            case "Escape":
                picker.CancelCommand.Execute(null);
                return true;
            case "Down" when !ctrl:
                picker.MoveSelection(+1);
                return true;
            case "Up" when !ctrl:
                picker.MoveSelection(-1);
                return true;
            case "Return" when !ctrl:
                if (picker.ConfirmCommand.CanExecute(null)) picker.ConfirmCommand.Execute(null);
                return true;
            case "Up" or "Down" or "Return":
                return true;
            case "Space" or "Delete" or "Insert":
                return !inTextInput;
            default:
                return false;
        }
    }

    /// <summary>Le ViewModel d'antenne partage (commandes, playlist, decks, cartwall, modes, PFL).</summary>
    public MainViewModel Air { get; }

    /// <summary>Volume de la pre-ecoute (PFL de la playlist et des decks) ; pose par la coquille.</summary>
    public ListenVolumeViewModel? PflVolume { get; init; }
    public DeckViewModel DeckA => Air.Decks[0];
    public DeckViewModel DeckB => Air.Decks[1];

    /// <summary>Raison de l'inaction ecrite sous la barre de transport : le droit manquant, ou la phrase du verrou AUTO.</summary>
    public string TransportLockHint => Air.TransportLockHint;

    // ------------------------------------------------------------------ a l'antenne / suivant

    /// <summary>Deck a l'antenne (celui qui joue, sinon celui en fondu) ; null quand rien ne joue.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasOnAir))] private DeckViewModel? _onAirDeck;

    /// <summary>Deck pret (le suivant charge).</summary>
    [ObservableProperty] private DeckViewModel? _nextDeck;

    public bool HasOnAir => OnAirDeck is not null;

    /// <summary>
    /// Deck en haut, repere principal : celui a l'antenne ; quand rien ne joue, il garde sa place (le deck pret reste dessous, pret a partir) ;
    /// au premier affichage, le deck qui n'est pas pret (A s'ils le sont tous les deux).
    /// </summary>
    [ObservableProperty] private DeckViewModel _primaryDeck = null!;
    /// <summary>Deck dessous : l'autre (le suivant pret, ou le deck en fondu pendant un enchainement).</summary>
    [ObservableProperty] private DeckViewModel _secondaryDeck = null!;

    // ------------------------------------------------------------------ prochaine heure fixe

    [ObservableProperty] private bool _hasHardTime;
    /// <summary>Nom de l'element a heure fixe (« Tunnel pub 09:15 — 4 spots »).</summary>
    [ObservableProperty] private string _hardTimeTitle = "";
    /// <summary>Heure fixe (« 09:15:00 »).</summary>
    [ObservableProperty] private string _hardTimeAt = "";
    /// <summary>Temps jusqu'a l'heure fixe (« 4:32 », « 1:02:10 »).</summary>
    [ObservableProperty] private string _hardTimeCountdown = "";
    /// <summary>Ecart projete a l'heure fixe (« +0:12 » : l'element precedent sera coupe ; « −0:45 » : trou a combler).</summary>
    [ObservableProperty] private string _hardTimeBalanceText = "";
    /// <summary>Lecture de l'ecart en mots : « coupure de 0:12 », « trou de 0:45 », « pile à l'heure ».</summary>
    [ObservableProperty] private string _hardTimeBalanceWords = "";
    [ObservableProperty] private Severity _hardTimeBalanceSeverity = Severity.Ok;

    // ------------------------------------------------------------------ resume de la playlist

    /// <summary>« 14 à venir · fin 10:42:05 ».</summary>
    [ObservableProperty] private string _playlistSummary = "";

    // ------------------------------------------------------------------ antenne absente du serveur (contrat 1.15)

    /// <summary>Code de la station ouverte (« TEST-1 »), pose par la coquille ; ecrit dans l'etat vide.</summary>
    public string StationCode { get; init; } = "";

    /// <summary>
    /// L'antenne de la station ne tourne pas sur le serveur (arretee, en demarrage, en attente, en erreur) : l'ecran montre un etat vide qui le
    /// dit au lieu d'une playlist et de decks vides ; le reste du poste fonctionne.
    /// </summary>
    public bool ShowAirNotHosted => Air.IsAirNotHosted;
    public string AirNotHostedTitle => StationHostingText.Title(Air.AirHostingState);
    public string AirNotHostedMessage => StationHostingText.Explain(StationCode.Length > 0 ? StationCode : Air.StationName, Air.AirHostingState, Air.AirHostingReason);
    public string AirNotHostedDetail => StationHostingText.StillAvailable;
    public string AirNotHostedIconKey => StationHostingText.IconOf(Air.AirHostingState);
    /// <summary>Puce de l'etat (« ARRÊTÉE », « DÉMARRAGE »…) et sa gravite.</summary>
    public string AirNotHostedPill => StationHostingText.Pill(Air.AirHostingState);
    public Severity AirNotHostedSeverity => StationHostingText.SeverityOf(Air.AirHostingState);

    /// <summary>Ouvre la page Stations de l'administration (navigateur) ; posee par la coquille pour un administrateur relie, null sinon.</summary>
    public Action? OpenServerAdmin { get; set; }
    /// <summary>Le bouton « Ouvrir l'administration (Stations) » existe : administrateur, poste relie.</summary>
    public bool CanOpenServerAdmin => OpenServerAdmin is not null;

    [CommunityToolkit.Mvvm.Input.RelayCommand]
    private void OpenAdministration() => OpenServerAdmin?.Invoke();

    // ------------------------------------------------------------------ alertes

    public ObservableCollection<AntenneAlert> Alerts { get; } = new();
    [ObservableProperty] private bool _hasAlerts;

    private void OnAirChanged(object? sender, PropertyChangedEventArgs e)
    {
        switch (e.PropertyName)
        {
            case nameof(MainViewModel.AirHostingState):
            case nameof(MainViewModel.AirHostingReason):
                OnPropertyChanged(nameof(ShowAirNotHosted));
                OnPropertyChanged(nameof(AirNotHostedTitle));
                OnPropertyChanged(nameof(AirNotHostedMessage));
                OnPropertyChanged(nameof(AirNotHostedIconKey));
                OnPropertyChanged(nameof(AirNotHostedPill));
                OnPropertyChanged(nameof(AirNotHostedSeverity));
                break;
            case nameof(MainViewModel.TransportLockHint):
                OnPropertyChanged(nameof(TransportLockHint));
                break;
            case nameof(MainViewModel.Next):
            case nameof(MainViewModel.Current):
            case nameof(MainViewModel.HourBalance):
            case nameof(MainViewModel.QueuedCount):
            case nameof(MainViewModel.PlaylistEndText):
                RefreshGlance();
                break;
        }
    }

    private void OnDeckChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(DeckViewModel.State) or nameof(DeckViewModel.Item)) RefreshDecks();
    }

    private void RefreshDecks()
    {
        OnAirDeck = Air.Decks.FirstOrDefault(d => d.State == DeckState.Playing) ?? Air.Decks.FirstOrDefault(d => d.IsOnAir);
        NextDeck = Air.Decks.FirstOrDefault(d => d.IsReady);
        var primary = OnAirDeck
            ?? (PrimaryDeck is { } kept && !ReferenceEquals(kept, NextDeck) ? kept : null)
            ?? Air.Decks.FirstOrDefault(d => !ReferenceEquals(d, NextDeck))
            ?? Air.Decks[0];
        PrimaryDeck = primary;
        SecondaryDeck = Air.Decks.First(d => !ReferenceEquals(d, primary));
    }

    private void OnTick(TimeSpan delta, DateTime now)
    {
        _now = now;
        long second = now.Ticks / TimeSpan.TicksPerSecond;
        if (second == _lastSecond) return;
        _lastSecond = second;
        RefreshGlance();
    }

    /// <summary>Ce qui se lit d'un coup d'oeil, recalcule a chaque seconde (et aux changements de suivant, de reste, de playlist).</summary>
    public void RefreshGlance()
    {
        foreach (var p in Air.Playlist) { bool next = ReferenceEquals(p, Air.Next); if (p.IsNextUp != next) p.IsNextUp = next; }
        // Gardes de l'edition en direct : puces PRÊT / PART, gestes grises avec leur raison ; le temps les fait changer.
        Air.RefreshEditGuards();

        var hard = Air.Playlist.FirstOrDefault(p => p.Status == ItemStatus.Queued && p.Timing == ItemTiming.Hard);
        HasHardTime = hard is not null;
        if (hard is not null)
        {
            HardTimeTitle = hard.ItemLabel;
            HardTimeAt = Fmt.TimeOfDay(hard.ScheduledAt);
            var until = hard.ScheduledAt - _now;
            HardTimeCountdown = Fmt.Duration(until < TimeSpan.Zero ? TimeSpan.Zero : until);
            if (Air.HourBalance is { } b)
            {
                HardTimeBalanceText = Fmt.Signed(b);
                HardTimeBalanceWords = b.TotalSeconds >= 1 ? $"coupure de {Fmt.Duration(b)}" : b.TotalSeconds <= -1 ? $"trou de {Fmt.Duration(-b)}" : "pile à l'heure";
                HardTimeBalanceSeverity = Air.IsHourBalanceLarge ? Severity.Warning : Severity.Ok;
            }
            else { HardTimeBalanceText = ""; HardTimeBalanceWords = ""; HardTimeBalanceSeverity = Severity.Ok; }
        }

        PlaylistSummary = Air.QueuedCount switch
        {
            0 => Air.HasCurrent ? $"rien à venir · fin {Air.PlaylistEndText}" : "playlist vide",
            1 => $"1 à venir · fin {Air.PlaylistEndText}",
            var q => $"{q} à venir · fin {Air.PlaylistEndText}",
        };

        RefreshAlerts();
    }

    private void RefreshAlerts()
    {
        var list = new List<AntenneAlert>();
        // Antenne absente du serveur : l'etat vide le dit, sans alerte d'antenne en plus (rien ne joue, rien n'est en panne).
        if (Air.IsAirNotHosted && !Air.IsSessionExpired)
        {
            if (Alerts.Count > 0) Alerts.Clear();
            HasAlerts = false;
            return;
        }
        foreach (var a in Air.ActiveAlerts) list.Add(new AntenneAlert(a, Severity.Error, "Icon.octagon-alert"));
        foreach (var p in Air.Playlist.Where(p => p.Status == ItemStatus.Missing).Take(2))
            list.Add(new AntenneAlert($"Fichier manquant : {p.ItemQuoted} à {Fmt.TimeOfDay(p.ScheduledAt)}", Severity.Warning, "Icon.triangle-alert"));
        foreach (var p in Air.Playlist.Where(p => p.HasHourEnd && p.IsHourEndAlert).Take(1))
            list.Add(new AntenneAlert(p.HourEndText!, Severity.Warning, "Icon.clock"));
        if (Air.IsOffsetLarge) list.Add(new AntenneAlert($"Décalage de {Air.OffsetText} sur l'heure prévue", Severity.Warning, "Icon.timer"));
        // Session expiree : le bandeau de la coquille le dit et propose de se reconnecter ; l'alerte ne reste que la ou ce bouton n'existe pas.
        if (Air.IsSessionExpired && Air.ReconnectHandler is null) list.Add(new AntenneAlert(Air.SessionExpiredText, Severity.Error, "Icon.cloud-off"));

        if (list.SequenceEqual(Alerts)) return;
        Alerts.Clear();
        foreach (var a in list) Alerts.Add(a);
        HasAlerts = Alerts.Count > 0;
    }
}
