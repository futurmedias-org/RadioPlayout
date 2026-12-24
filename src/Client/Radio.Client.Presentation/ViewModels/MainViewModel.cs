using Radio.Contracts;
using System.Collections.ObjectModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using CommunityToolkit.Mvvm.Messaging;
using Radio.Client.Presentation.Messaging;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shortcuts;
using Fmt = Radio.Client.Presentation.ViewModels.TimeText;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// ViewModel de la fenetre d'antenne. Sans dependance a un framework d'interface : pilote par IUiClock, IMessenger, IDialogService.
/// Jalon 1 : la progression est simulee par l'horloge UI (donnees de test). Le moteur reel arrivera par IMessenger.
/// </summary>
public sealed partial class MainViewModel : ObservableObject, IRecipient<AlertMessage>, IRecipient<ModeChangeRequest>
{
    private static readonly TimeSpan CountdownAlertThreshold = TimeSpan.FromSeconds(10);
    private readonly IDialogService _dialogs;
    private readonly ISkinManager _skins;
    private readonly IMessenger _messenger;
    private DateTime _now = DateTime.Now;

    public MainViewModel(IUiClock clock, IMessenger messenger, IDialogService dialogs, ISkinManager skins, CartwallViewModel cartwall)
    {
        _dialogs = dialogs;
        _skins = skins;
        _messenger = messenger;
        Cartwall = cartwall;
        var actions = new DeckActions(PlayDeck, StopDeck, FadeDeck, PauseDeck, PflDeck, SetDeckGain);
        Decks = new ObservableCollection<DeckViewModel>
        {
            new("A", "Deck A", actions),
            new("B", "Deck B", actions),
        };
        SetDeckHints("Espace", "F10", "F12");
        foreach (var d in Decks) d.IsTransportLocked = IsTransportLocked;
        foreach (var d in Decks) d.PropertyChanged += (s, e) =>
        {
            if (s is not DeckViewModel deck) return;
            if (e.PropertyName == nameof(DeckViewModel.Item)) OnDeckItemChanged(deck);
            if (e.PropertyName == nameof(DeckViewModel.State)) RefreshDeckExclusivity();
        };
        Encoders.CollectionChanged += OnEncodersChanged;
        // Inscriptions explicites (pas RegisterAll : reflexion, incompatible Native AOT).
        messenger.Register<MainViewModel, AlertMessage>(this, static (r, m) => r.Receive(m));
        messenger.Register<MainViewModel, ModeChangeRequest>(this, static (r, m) => r.Receive(m));
        clock.Tick += OnTick;
    }

    // ------------------------------------------------------------------
    // Decks : pause, PFL, fader, forme d'onde, niveaux
    // ------------------------------------------------------------------

    /// <summary>Antenne en pause (players figes). En mode relie, l'etat vient du serveur ; en demonstration, les compteurs s'arretent.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(PauseLabel))]
    private bool _isPaused;

    public string PauseLabel => IsPaused ? "REPRENDRE" : "PAUSE";

    partial void OnIsPausedChanged(bool value)
    {
        foreach (var d in Decks) d.IsPaused = value;
        // Reprise, d'ou qu'elle vienne (ce poste, le serveur, un autre operateur) : le micro que la pause avait ouvert se referme.
        if (!value) CloseMicOpenedByPause();
    }

    private bool CanTogglePause() => HasControl && MayPilot && HasCurrent && !IsTransportLocked;

    /// <summary>
    /// PAUSE / REPRENDRE. En LIVE, PAUSE fige la musique et ouvre le micro s'il etait ferme : on n'entend plus que le micro. REPRENDRE relance
    /// la musique et ne referme le micro que si c'est la pause qui l'avait ouvert ; un micro ouvert a la main reste ouvert.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanTogglePause))]
    private void TogglePause()
    {
        if (RefusedInAuto()) return;
        bool pause = !IsPaused;
        if (Air is not null) { Send(a => pause ? a.PauseAsync() : a.UnpauseAsync(), onSuccess: () => AfterPauseCommand(pause)); return; }
        // Demonstration : une seule phrase par geste (celle du micro quand il bouge).
        if (pause)
        {
            IsPaused = true;
            if (!AfterPauseCommand(true)) LastInfo = "Antenne en pause";
        }
        else
        {
            bool micClosing = _micOpenedByPause && IsMicOpen;
            IsPaused = false; // OnIsPausedChanged referme le micro de la pause et l'ecrit
            if (!micClosing) LastInfo = "Reprise";
        }
    }

    /// <summary>Apres une pause ou une reprise acceptee : micro ouvert par la pause en LIVE, referme a la reprise. Vrai si le micro a bouge (phrase ecrite).</summary>
    private bool AfterPauseCommand(bool paused)
    {
        if (!paused) return CloseMicOpenedByPause();
        if (!IsLive || IsMicOpen || !CanUseMic) return false;
        if (!SetMic(true)) return true; // la raison du refus est ecrite
        _micOpenedByPause = true;
        LastInfo = IsMicSimulated ? "Antenne en pause : seul le micro est à l'antenne (micro simulé)" : "Antenne en pause : seul le micro est à l'antenne";
        return true;
    }

    private bool CloseMicOpenedByPause()
    {
        if (!_micOpenedByPause) return false;
        _micOpenedByPause = false;
        if (!IsMicOpen) return false;
        SetMic(false);
        LastInfo = "Reprise : micro refermé";
        return true;
    }

    // ------------------------------------------------------------------
    // Micro a l'antenne (studio local ; simule en demonstration)
    // ------------------------------------------------------------------

    private Radio.Client.Core.ILiveMicrophone? _microphone;
    private bool _micOpenedByPause;
    private double _micShownDb = MicFloorDb;
    private const double MicFloorDb = -60;

    /// <summary>
    /// Micro du poste pour l'antenne (pose par la racine de composition) : studio local = l'entree reelle sur le bus du player A, jamais le PFL ;
    /// demonstration = micro simule. Null = aucun (telecommande seule, ancien client Windows) : le bouton MICRO est grise.
    /// </summary>
    public Radio.Client.Core.ILiveMicrophone? Microphone
    {
        get => _microphone;
        set
        {
            if (ReferenceEquals(_microphone, value)) return;
            if (_microphone is { IsOpen: true } old) old.Close();
            _microphone = value;
            _micOpenedByPause = false;
            IsMicOpen = false;
            RefreshMic();
        }
    }

    /// <summary>Le micro est ouvert a l'antenne (voyant rouge « MICRO OUVERT »).</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(MicLabel), nameof(MicHint), nameof(MicToolTip), nameof(MicIconKey))]
    private bool _isMicOpen;

    /// <summary>Niveau du micro a l'antenne pour le petit vumetre du voyant, en dBFS (plancher −60).</summary>
    [ObservableProperty] private double _micLevelDb = MicFloorDb;

    /// <summary>L'antenne est generee par le serveur (telecommande, ou studio local qui n'a pas l'antenne) : le micro passe par la console.</summary>
    public bool IsMicOnServerAir => Air is not null && !Air.CanSetGain;

    /// <summary>Ce poste peut mettre son micro a l'antenne : il a un micro, tient l'antenne, et c'est lui qui la joue.</summary>
    public bool CanUseMic => Microphone is not null && HasControl && !IsMicOnServerAir;

    public bool IsMicSimulated => Microphone?.IsSimulated == true;

    /// <summary>Phrase du bouton grise en mode relie au serveur (ecrite sous la barre d'antenne et dans l'infobulle).</summary>
    public const string MicServerAirText = "Antenne sur le serveur : le micro passe par la console";

    /// <summary>Raison pour laquelle le micro ne s'ouvre pas d'ici (vide quand il peut s'ouvrir).</summary>
    public string MicUnavailableText => CanUseMic ? ""
        : IsMicOnServerAir ? MicServerAirText
        : Microphone is null ? "Micro à l'antenne : disponible en studio local, dans le nouveau poste d'antenne"
        : "Micro à l'antenne : ce poste ne tient pas l'antenne";

    /// <summary>La phrase « antenne sur le serveur » s'ecrit sous la barre d'antenne.</summary>
    public bool ShowMicServerHint => IsMicOnServerAir;

    public string MicLabel => IsMicOpen ? "MICRO OUVERT" : "MICRO";
    public string MicIconKey => IsMicOpen ? "Icon.mic" : "Icon.mic-off";

    /// <summary>Seconde ligne du bouton : « micro simulé » en demonstration, « par la console » quand le serveur joue, sinon la touche.</summary>
    public string MicHint => IsMicOnServerAir ? "par la console" : Microphone is null ? "indisponible" : IsMicSimulated ? "micro simulé" : ShortcutCatalog.Display(MicKeyGesture);

    /// <summary>Geste du bouton MICRO (remappable ; pose par la coquille avec les gestes du poste).</summary>
    public string MicKeyGesture
    {
        get => _micKeyGesture;
        set { if (SetProperty(ref _micKeyGesture, value)) { OnPropertyChanged(nameof(MicHint)); OnPropertyChanged(nameof(MicToolTip)); } }
    }
    private string _micKeyGesture = ShortcutCatalog.All.First(d => d.Key == "Microphone").DefaultGesture;

    public string MicToolTip
    {
        get
        {
            if (!CanUseMic) return MicUnavailableText;
            if (IsTransportLocked) return TransportLock.Hint;
            string what = IsMicSimulated ? " (micro simulé : rien ne part à l'antenne)" : Microphone is { } m ? $" ({m.Description})" : "";
            return (IsMicOpen ? "Fermer le micro" : "Ouvrir le micro à l'antenne") + what + $" — {ShortcutCatalog.Display(MicKeyGesture)} ; en LIVE, PAUSE l'ouvre aussi";
        }
    }

    private bool CanToggleMic() => CanUseMic && !IsTransportLocked;

    /// <summary>Bouton MICRO : ouvre ou ferme le micro a l'antenne. Refuse en AUTO (meme phrase que le transport) et quand le serveur joue l'antenne.</summary>
    [RelayCommand(CanExecute = nameof(CanToggleMic))]
    private void ToggleMic()
    {
        if (RefusedInAuto()) return;
        if (!CanUseMic) { LastInfo = MicUnavailableText; return; }
        bool open = !IsMicOpen;
        if (!SetMic(open)) return;
        _micOpenedByPause = false; // ouvert ou ferme a la main : la reprise n'y touche plus
        LastInfo = open ? (IsMicSimulated ? "Micro ouvert (micro simulé)" : "Micro ouvert à l'antenne") : "Micro fermé";
    }

    /// <summary>Touche du micro : comme le bouton ; en AUTO, ou quand le serveur joue l'antenne, rien ne s'ouvre et la raison s'ecrit.</summary>
    [RelayCommand(CanExecute = nameof(CanAct))]
    private void ToggleMicKey()
    {
        if (RefusedInAuto()) return;
        if (!CanUseMic) { LastInfo = MicUnavailableText; return; }
        ToggleMic();
    }

    /// <summary>Ouvre ou ferme le micro ; faux (et la raison ecrite) si l'entree refuse de s'ouvrir.</summary>
    private bool SetMic(bool open)
    {
        if (Microphone is not { } mic) return false;
        if (open)
        {
            if (!mic.IsOpen && mic.Open() is { } refusal) { LastInfo = "Micro impossible à ouvrir : " + refusal; return false; }
        }
        else mic.Close();
        IsMicOpen = mic.IsOpen;
        if (!IsMicOpen) { _micShownDb = MicFloorDb; MicLevelDb = MicFloorDb; }
        return true;
    }

    /// <summary>Disponibilite du micro recalculee (controleur, verrou, mode) ; un micro qui ne peut plus partir a l'antenne se ferme.</summary>
    private void RefreshMic()
    {
        if (IsMicOpen && !CanUseMic)
        {
            SetMic(false);
            _micOpenedByPause = false;
            LastInfo = IsMicOnServerAir ? "Micro fermé : l'antenne est repassée au serveur" : "Micro fermé : ce poste ne tient plus l'antenne";
        }
        _lastCanUseMic = CanUseMic;
        OnPropertyChanged(nameof(CanUseMic));
        OnPropertyChanged(nameof(IsMicOnServerAir));
        OnPropertyChanged(nameof(IsMicSimulated));
        OnPropertyChanged(nameof(MicUnavailableText));
        OnPropertyChanged(nameof(ShowMicServerHint));
        OnPropertyChanged(nameof(MicHint));
        OnPropertyChanged(nameof(MicToolTip));
        ToggleMicCommand.NotifyCanExecuteChanged();
        ToggleMicKeyCommand.NotifyCanExecuteChanged();
    }

    private bool _lastCanUseMic;

    /// <summary>Petit vumetre du voyant : crete du micro a chaque tic, retombee de 30 dB/s.</summary>
    private void TickMic(TimeSpan delta)
    {
        bool can = CanUseMic;
        if (can != _lastCanUseMic) { _lastCanUseMic = can; RefreshMic(); }
        if (!IsMicOpen || Microphone is not { } mic) return;
        double peak = mic.TakePeakDbfs();
        double fallen = _micShownDb - 30 * Math.Max(0, delta.TotalSeconds);
        _micShownDb = Math.Max(MicFloorDb, Math.Max(double.IsFinite(peak) ? peak : MicFloorDb, fallen));
        if (Math.Abs(_micShownDb - MicLevelDb) > 0.05) MicLevelDb = _micShownDb;
    }

    private void PauseDeck(DeckViewModel deck) { if (RefusedInAuto()) return; if (TogglePauseCommand.CanExecute(null)) TogglePause(); }

    /// <summary>
    /// Raccourcis ecrits sur les boutons des decks (PLAY du deck pret = PLAY NEXT, FADE et STOP du deck a l'antenne) ; les gestes par
    /// defaut du catalogue sont poses a la construction, la racine de composition peut passer les gestes remappes.
    /// </summary>
    public void SetDeckHints(string play, string fade, string stop)
    {
        foreach (var d in Decks) { d.PlayHint = play; d.FadeHint = fade; d.StopHint = stop; }
    }

    /// <summary>PFL d'un deck pret : ecoute au casque de l'element charge, sans toucher a l'antenne ; le bouton PFL du deck reste allume le temps de l'ecoute.</summary>
    private async void PflDeck(DeckViewModel deck)
    {
        if (Pfl is null || deck.Item is null) return;
        if (IsPflPlaying) { Pfl.Stop(); PflTitle = null; OnPropertyChanged(nameof(IsPflPlaying)); return; }
        bool ok;
        try { ok = await Pfl.PlayAsync(deck.Item); }
        catch (Exception ex) { LastInfo = "Pré-écoute impossible : " + ex.Message; return; }
        if (!ok) { LastInfo = $"Pré-écoute impossible : fichier de {deck.Item.ItemQuoted} introuvable depuis ce poste"; return; }
        PflTitle = deck.Item.Title;
        deck.IsPflPlaying = true;
        OnPropertyChanged(nameof(IsPflPlaying));
    }

    private void SetDeckGain(DeckViewModel deck, double gainDb)
    {
        if (Air is not { CanSetGain: true } air || deck.Item is null) return;
        long id = deck.Item.Id;
        Send(a => a.SetGainAsync(id, gainDb));
    }

    /// <summary>Charge marqueurs et forme d'onde d'un element (pose par la racine de composition ; null = pas de forme d'onde).</summary>
    public Func<PlaylistItemViewModel, Task<Radio.Contracts.MediaCueDto?>>? CueLoader { get; set; }

    private async void OnDeckItemChanged(DeckViewModel deck)
    {
        var item = deck.Item;
        deck.ResetGain();
        deck.ClearLevels();
        deck.FaderEnabled = Air is { CanSetGain: true };
        await LoadDeckCuesAsync(deck);
    }

    /// <summary>Marqueurs et forme d'onde du deck, sans toucher au gain ni aux niveaux (aussi apres une retouche des reperes de sa ligne).</summary>
    private async Task LoadDeckCuesAsync(DeckViewModel deck)
    {
        var item = deck.Item;
        if (item is null || CueLoader is null) { deck.SetCues(null); return; }
        try
        {
            var cue = await CueLoader(item);
            // Le deck montre les reperes que la ligne joue (ceux du moteur), pas ceux de la fiche : une ligne generee avant une retouche de la fiche,
            // ou retouchee seule (editeur ouvert depuis l'Antenne, « Supprimer » compris), garde les siens. Sans reperes de ligne (demonstration) : la fiche.
            if (cue is not null && item.Cues is { } line) cue = cue with { Effective = DeckCues(line, cue.Effective) };
            if (ReferenceEquals(deck.Item, item)) { deck.SetCues(cue); SyncIntro(deck); }
        }
        catch (Exception) { if (ReferenceEquals(deck.Item, item)) deck.SetCues(null); }
    }

    /// <summary>
    /// Reperes du deck : ceux que la ligne porte vraiment (debut, fin, fin d'intro, outro, enchainement, fondus, gain), ceux de la fiche pour les marqueurs
    /// etendus que les lignes du serveur ne transportent pas (intro 2 et 3, extrait, boucle, ancre). Intro 2 et 3 ne valent que si la ligne a une fin
    /// d'intro : une ligne sans intro n'a pas de points de parole.
    /// </summary>
    public static CuePointsDto DeckCues(CuePointsDto line, CuePointsDto library) => line with
    {
        Intro2Ms = line.Intro2Ms ?? (line.IntroEndMs is null ? null : library.Intro2Ms),
        Intro3Ms = line.Intro3Ms ?? (line.IntroEndMs is null ? null : library.Intro3Ms),
        HookInMs = line.HookInMs ?? library.HookInMs,
        HookFadeMs = line.HookFadeMs ?? library.HookFadeMs,
        HookOutMs = line.HookOutMs ?? library.HookOutMs,
        LoopInMs = line.LoopInMs ?? library.LoopInMs,
        LoopOutMs = line.LoopOutMs ?? library.LoopOutMs,
        AnchorMs = line.AnchorMs ?? library.AnchorMs,
    };

    /// <summary>Les reperes d'une ligne ont change (serveur, autre poste, voix posee) : un deck qui la tient les relit, sans toucher au gain.</summary>
    public void OnLineCuesChanged(PlaylistItemViewModel item)
    {
        foreach (var deck in Decks) if (ReferenceEquals(deck.Item, item)) _ = LoadDeckCuesAsync(deck);
    }

    /// <summary>
    /// La ligne de la playlist reprend le decompte d'intro du deck a l'antenne (colonne d'etat « INTRO 0:07 ») : a chaque tic, et des que
    /// les marqueurs du deck arrivent, pour que la ligne et la puce du deck ne disent jamais deux secondes differentes.
    /// </summary>
    private static void SyncIntro(DeckViewModel deck)
    {
        if (!deck.IsOnAir || deck.Item is not { } item) return;
        item.IntroRemaining = deck.IsInIntro ? deck.IntroRemaining : TimeSpan.Zero;
        item.IntroLabel = deck.IntroLabel;
    }

    /// <summary>Recharge marqueurs et formes d'onde des decks deja garnis (apres le branchement du chargeur par la racine de composition).</summary>
    public void ReloadDeckCues() { foreach (var d in Decks) if (d.Item is not null) OnDeckItemChanged(d); }

    /// <summary>Niveaux recus (serveur ou moteur local) : le deck a l'antenne les affiche ; les autres restent au plancher.</summary>
    public void SetLevels(double peakL, double peakR, double rmsL, double rmsR)
    {
        foreach (var d in Decks)
        {
            if (d.IsOnAir) d.SetLevels(peakL, peakR, rmsL, rmsR);
            else d.ClearLevels();
        }
    }

    /// <summary>Le fader n'agit qu'en studio local : recalcule apres un changement de controleur ou de verrou.</summary>
    public void RefreshFaders() { bool on = Air is { CanSetGain: true }; foreach (var d in Decks) d.FaderEnabled = on; }

    // ------------------------------------------------------------------
    // Etat d'antenne
    // ------------------------------------------------------------------

    [ObservableProperty] private string _stationName = "—";

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(ModeLabel), nameof(IsAuto), nameof(IsAssist), nameof(IsLive), nameof(IsTransportLocked), nameof(ShowTransportLockHint),
        nameof(PlayNextToolTip), nameof(FadeToolTip), nameof(StopToolTip), nameof(PlayNowToolTip))]
    [NotifyCanExecuteChangedFor(nameof(PlayNextCommand), nameof(FadeCurrentCommand), nameof(StopAllCommand), nameof(PlaySelectedNowCommand), nameof(TogglePauseCommand))]
    private PlayoutMode _mode = PlayoutMode.Auto;

    public string ModeLabel => Labels.Mode(Mode);
    public bool IsAuto => Mode == PlayoutMode.Auto;
    public bool IsAssist => Mode == PlayoutMode.Assist;
    public bool IsLive => Mode == PlayoutMode.Live;

    // ------------------------------------------------------------------ verrou de transport en AUTO (complement ADR-0008 du 2026-10)

    /// <summary>
    /// AUTO verrouille le transport : l'automation tient l'antenne seule, aucun geste ne doit l'interrompre par accident. PLAY NEXT, FADE, STOP,
    /// ON et, sur chaque deck, PLAY, PAUSE / REPRENDRE, FADE et STOP sont desactives ; leurs touches ecrivent <see cref="TransportLock.Hint"/>.
    /// Le passage en ASSIST ou LIVE reactive tout aussitot.
    /// </summary>
    public bool IsTransportLocked => TransportLock.Applies(Mode);

    /// <summary>Ligne d'aide ecrite sous les decks : quand le verrou AUTO ou le droit manquant est la raison pour laquelle ce poste ne peut pas agir (pas en lecture seule).</summary>
    public bool ShowTransportLockHint => (IsTransportLocked || !MayPilot) && HasControl;

    /// <summary>Texte de cette ligne : le droit manquant d'abord (conseiller de passer en ASSIST n'aiderait pas ce compte), la phrase du verrou sinon.</summary>
    public string TransportLockHint => !MayPilot ? NoRight(Perm.AntennePiloter) : TransportLock.Hint;

    /// <summary>Le compte peut piloter : lancer, fondre, arreter, changer de mode (droit antenne.piloter). Faux : les boutons se grisent, avec cette raison ; le son continue.</summary>
    [ObservableProperty] private bool _mayPilot = true;
    /// <summary>Le compte peut modifier la playlist (droit antenne.playlist).</summary>
    [ObservableProperty] private bool _mayEditPlaylist = true;
    /// <summary>Le compte peut charger ou retirer une heure, vider ce qui reste a venir (droit antenne.heures).</summary>
    [ObservableProperty] private bool _mayManageHours = true;

    private static string NoRight(string permission) => $"Votre compte n'a pas le droit « {PermissionCatalog.LabelOf(permission)} » sur cette station.";

    /// <summary>Infobulles des boutons d'antenne : le droit manquant, la phrase du verrou en AUTO, leur role sinon.</summary>
    public string PlayNextToolTip => !MayPilot ? NoRight(Perm.AntennePiloter) : IsTransportLocked ? TransportLock.Hint : "PLAY NEXT : lancer le suivant (Espace)";
    public string FadeToolTip => !MayPilot ? NoRight(Perm.AntennePiloter) : IsTransportLocked ? TransportLock.Hint : "FADE : fondu de l'élément à l'antenne (F10)";
    public string StopToolTip => !MayPilot ? NoRight(Perm.AntennePiloter) : IsTransportLocked ? TransportLock.Hint : "STOP : arrêt de l'antenne (F12)";
    public string PlayNowToolTip => !MayPilot ? NoRight(Perm.AntennePiloter) : IsTransportLocked ? TransportLock.Hint : $"ON : la ligne choisie part tout de suite (fondu de l'élément en cours) — {ShortcutCatalog.Display("Ctrl+Return")}";

    partial void OnMayPilotChanged(bool value)
    {
        PlayNextCommand.NotifyCanExecuteChanged();
        FadeCurrentCommand.NotifyCanExecuteChanged();
        StopAllCommand.NotifyCanExecuteChanged();
        SetModeCommand.NotifyCanExecuteChanged();
        PlaySelectedNowCommand.NotifyCanExecuteChanged();
        TogglePauseCommand.NotifyCanExecuteChanged();
        OnPropertyChanged(nameof(PlayNextToolTip));
        OnPropertyChanged(nameof(FadeToolTip));
        OnPropertyChanged(nameof(StopToolTip));
        OnPropertyChanged(nameof(PlayNowToolTip));
        OnPropertyChanged(nameof(ShowTransportLockHint));
        OnPropertyChanged(nameof(TransportLockHint));
        foreach (var d in Decks) d.RightRefusal = value ? null : NoRight(Perm.AntennePiloter);
    }

    partial void OnMayEditPlaylistChanged(bool value)
    {
        PlaySelectedNextCommand.NotifyCanExecuteChanged();
        RemoveSelectedCommand.NotifyCanExecuteChanged();
        MoveSelectedUpCommand.NotifyCanExecuteChanged();
        MoveSelectedDownCommand.NotifyCanExecuteChanged();
        RecycleSelectedCommand.NotifyCanExecuteChanged();
        OpenAddItemCommand.NotifyCanExecuteChanged();
        RefreshEditGuards();
    }

    partial void OnMayManageHoursChanged(bool value) => RemoveHourCommand.NotifyCanExecuteChanged();

    /// <summary>En AUTO, ou sans le droit de piloter : rien ne part, la raison s'ecrit dans la derniere information (jamais de boite de dialogue) ; vrai = refuse.</summary>
    private bool RefusedInAuto()
    {
        if (!MayPilot) { LastInfo = NoRight(Perm.AntennePiloter); return true; }
        if (!IsTransportLocked) return false;
        LastInfo = TransportLock.Hint;
        return true;
    }

    partial void OnModeChanged(PlayoutMode value)
    {
        foreach (var d in Decks) d.IsTransportLocked = IsTransportLocked;
        // AUTO : l'automation tient l'antenne seule, le bouton MICRO est verrouille ; un micro reste ouvert serait impossible a fermer d'ici.
        if (IsTransportLocked && IsMicOpen)
        {
            SetMic(false);
            _micOpenedByPause = false;
            LastInfo = "Micro fermé : passage en AUTO";
        }
        RefreshMic();
    }

    /// <summary>Qui tient l'antenne : "SERVEUR" ou "CE POSTE". Lecture seule si ce n'est pas nous.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IsReadOnly), nameof(ControlLabel), nameof(ShowTransportLockHint))]
    private bool _hasControl;

    public bool IsReadOnly => !HasControl;
    public string ControlLabel => ControlDescription ?? (HasControl ? "ANTENNE : CE POSTE" : "ANTENNE : SERVEUR (lecture seule)");

    /// <summary>Libelle precis de qui tient l'antenne, fourni par la liaison serveur (null = libelle par defaut).</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(ControlLabel))]
    private string? _controlDescription;

    /// <summary>
    /// Destinataire des commandes d'antenne quand le poste est relie a un serveur (telecommande ou studio local).
    /// Null en demonstration : la fenetre simule alors l'enchainement elle-meme.
    /// </summary>
    public Services.IAirController? Air
    {
        get => _air;
        set { _air = value; RefreshMic(); }
    }
    private Services.IAirController? _air;
    public bool IsLinked => Air is not null;

    /// <summary>Alerte nommee active ou non (silence, encodeur, base, fichier, antenne) : libelle toujours ecrit.</summary>
    public void SetAlert(AlertKind kind, string label, bool active)
    {
        string text = label;
        bool present = ActiveAlerts.Contains(text);
        if (active && !present) ActiveAlerts.Add(text);
        else if (!active && present) ActiveAlerts.Remove(text);
        else return;
        OnPropertyChanged(nameof(HasAlerts));
    }

    /// <summary>Envoie une commande au serveur (ou au moteur local) et affiche le refus eventuel (ou <paramref name="successInfo"/> si elle passe).</summary>
    private async void Send(Func<Services.IAirController, Task<string?>> command, string? successInfo = null, Action? onSuccess = null)
    {
        if (Air is null) return;
        try
        {
            string? refusal = await command(Air);
            if (refusal is not null) LastInfo = refusal;
            else
            {
                if (successInfo is not null) LastInfo = successInfo;
                onSuccess?.Invoke();
            }
        }
        catch (Exception ex) { LastInfo = "Commande impossible : " + ex.Message; }
    }

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(OffsetText), nameof(IsOffsetLarge))]
    private TimeSpan _offset;

    public string OffsetText => Fmt.Signed(Offset);
    public bool IsOffsetLarge => Offset.Duration() >= TimeSpan.FromSeconds(30);

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(DatabaseLabel), nameof(IsTechnicalOk), nameof(ServerChipText), nameof(ShowServerChip), nameof(TechnicalDetail))]
    private bool _databaseConnected = true;

    public string DatabaseLabel => DatabaseConnected ? "BASE OK" : "BASE PERDUE";

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(ServerLabel), nameof(IsServerChipAlert), nameof(IsTechnicalOk), nameof(ServerChipText), nameof(ShowServerChip), nameof(TechnicalDetail))]
    private bool _serverConnected = true;

    /// <summary>Liaison chiffree (https / wss, ADR-0039) : vrai, faux (http en clair), null quand il n'y a pas de serveur (demonstration).</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(ServerLabel), nameof(ServerChipText), nameof(TechnicalDetail))]
    private bool? _serverEncrypted;

    /// <summary>
    /// Etat de l'antenne sur le serveur quand elle n'y tourne pas (contrat 1.15) : starting, stopping, stopped, pending ou error
    /// (<see cref="Radio.Contracts.StationHostingStates"/>) ; null quand elle tourne, en demonstration, ou avec un serveur qui ne le dit pas.
    /// Pose par la liaison serveur. Ce n'est pas une panne du serveur : la puce dit « ANTENNE ARRÊTÉE » (pas « SERVEUR PERDU »), la base reste
    /// OK, Médiathèque et Programmation fonctionnent.
    /// </summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IsAirNotHosted), nameof(AirHostingLabel), nameof(AirHostingDetail), nameof(ServerLabel), nameof(IsServerChipAlert), nameof(IsTechnicalOk),
        nameof(ServerChipText), nameof(ShowServerChip), nameof(TechnicalDetail))]
    private string? _airHostingState;

    /// <summary>Raison donnee par le serveur (« station désactivée », « démarrage en échec : … ») ; null sans raison.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(AirHostingDetail), nameof(TechnicalDetail))]
    private string? _airHostingReason;

    /// <summary>L'antenne de la station ouverte ne tourne pas sur le serveur (arretee, en demarrage, en attente, en erreur).</summary>
    public bool IsAirNotHosted => AirHostingState is not null;

    /// <summary>« ANTENNE ARRÊTÉE », « ANTENNE EN DÉMARRAGE », « ANTENNE EN ERREUR »… ; vide quand l'antenne tourne.</summary>
    public string AirHostingLabel => IsAirNotHosted ? Services.StationHostingText.Chip(AirHostingState) : "";

    /// <summary>Infobulle de la puce : l'etat, la raison du serveur, et ce qui reste disponible.</summary>
    public string AirHostingDetail => !IsAirNotHosted ? ""
        : $"Antenne {Services.StationHostingText.Words(AirHostingState)} sur le serveur{(string.IsNullOrWhiteSpace(AirHostingReason) ? "" : " : " + AirHostingReason)}. "
          + "Le serveur répond : ce n'est pas une panne. " + Services.StationHostingText.StillAvailable;

    /// <summary>Etat du lien et, relie, si la liaison est chiffree (ecrit, jamais par la couleur seule) : la puce en panne, et le detail de « TECHNIQUE OK ».</summary>
    public string ServerLabel => IsSessionExpired ? "SESSION EXPIRÉE"
        : !ServerConnected ? "SERVEUR PERDU" : IsAirNotHosted ? AirHostingLabel
        : ServerEncrypted switch { true => "SERVEUR OK · CHIFFRÉ", false => "SERVEUR OK · NON CHIFFRÉ", _ => "SERVEUR OK" };

    /// <summary>La puce du serveur passe en ambre : lien perdu, session expiree ou antenne absente du serveur (le libelle dit lequel).</summary>
    public bool IsServerChipAlert => IsSessionExpired || !ServerConnected || IsAirNotHosted;

    // ------------------------------------------------------------------ technique : une puce quand tout va bien, chaque panne ecrite (refonte 2026-10, lot A)

    /// <summary>
    /// Traitement Stereo Tool integre au serveur (ADR-0041), pousse par la liaison : <see cref="ProcessingState.Off"/> quand le serveur n'en a pas
    /// (rien d'ecrit), TRAITÉ quand tout va bien (dans le detail seulement), BYPASS / SECOURS BRUT / DÉMARRAGE ecrits en ambre.
    /// </summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IsProcessingAlert), nameof(ProcessingLabel), nameof(IsTechnicalOk), nameof(ServerChipText), nameof(ShowServerChip), nameof(TechnicalDetail))]
    private Radio.Contracts.ProcessingState _processingState = Radio.Contracts.ProcessingState.Off;

    /// <summary>Phrase du serveur sur le traitement (« Stereo Tool ne répond plus : redémarrage dans 2 s »), infobulle de la puce.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(TechnicalDetail))]
    private string? _processingDetail;

    /// <summary>Le son des sorties « traité » n'est pas traite en ce moment : bypass voulu, secours automatique ou demarrage.</summary>
    public bool IsProcessingAlert => ProcessingState is Radio.Contracts.ProcessingState.Bypass or Radio.Contracts.ProcessingState.Failsafe or Radio.Contracts.ProcessingState.Starting;

    /// <summary>« TRAITEMENT : BYPASS », « TRAITEMENT : SECOURS BRUT », « TRAITEMENT : DÉMARRAGE » ; « TRAITÉ » ; vide sans traitement integre.</summary>
    public string ProcessingLabel => ProcessingState switch
    {
        Radio.Contracts.ProcessingState.Bypass => "TRAITEMENT : BYPASS",
        Radio.Contracts.ProcessingState.Failsafe => "TRAITEMENT : SECOURS BRUT",
        Radio.Contracts.ProcessingState.Starting => "TRAITEMENT : DÉMARRAGE",
        Radio.Contracts.ProcessingState.Processed => "TRAITÉ",
        _ => "",
    };

    /// <summary>
    /// Logger d'antenne en panne vu par la sante du serveur (complement ADR-0013 du 2026-10-08) : la phrase du serveur (« BLOQUÉ (05.mp3
    /// immobile depuis 12 s, relance n° 1) », « arrêté : … disque »), null quand il enregistre ou sans logger. Pose par la liaison serveur.
    /// </summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IsLoggerAlert), nameof(IsTechnicalOk), nameof(ServerChipText), nameof(ShowServerChip), nameof(TechnicalDetail))]
    private string? _loggerAlert;

    /// <summary>La puce LOGGER COUPÉ est ecrite (ambre) : les piges de l'heure ne s'enregistrent pas.</summary>
    public bool IsLoggerAlert => LoggerAlert is not null;

    /// <summary>Serveur, base, encodeurs, logger, traitement et console (quand ils existent) vont bien : la bande d'etat n'ecrit qu'une puce « TECHNIQUE OK ».</summary>
    public bool IsTechnicalOk => !IsServerChipAlert && DatabaseConnected && Encoders.All(e => e.IsConnected) && !IsLoggerAlert && !IsProcessingAlert && !(HasConsole && !ConsoleConnected);

    /// <summary>
    /// Texte de la puce du serveur : la panne du serveur quand il y en a une (« SERVEUR PERDU », « SESSION EXPIRÉE »), sinon le resume
    /// « TECHNIQUE OK » quand tout va bien (« · NON CHIFFRÉ » quand la liaison passe en clair : la securite reste ecrite).
    /// </summary>
    public string ServerChipText => IsServerChipAlert ? ServerLabel : IsTechnicalOk ? (ServerEncrypted == false ? "TECHNIQUE OK · NON CHIFFRÉ" : "TECHNIQUE OK") : "";

    /// <summary>La puce du serveur existe quand le serveur est en panne, ou comme resume quand rien n'est en panne ; sinon seules les pannes sont ecrites.</summary>
    public bool ShowServerChip => IsServerChipAlert || IsTechnicalOk;

    /// <summary>Detail de tous les etats techniques, une ligne chacun (infobulle des puces) : rien n'est cache, seulement replie.</summary>
    public string TechnicalDetail
    {
        get
        {
            var lines = new List<string>
            {
                IsSessionExpired ? "Serveur : session expirée" : !ServerConnected ? "Serveur : liaison perdue"
                    : IsAirNotHosted ? $"Serveur : OK ; antenne {Services.StationHostingText.Words(AirHostingState)}{(string.IsNullOrWhiteSpace(AirHostingReason) ? "" : " — " + AirHostingReason)}"
                    : ServerEncrypted switch { true => "Serveur : OK, liaison chiffrée", false => "Serveur : OK, liaison NON chiffrée", _ => "Serveur : OK" },
                DatabaseConnected ? "Base : OK" : "Base : perdue",
            };
            foreach (var e in Encoders) lines.Add($"{e.Name} ({e.Format}) : {(e.IsConnected ? "OK" : e.IsStalled ? "BLOQUÉ" : "coupé")}");
            if (LoggerAlert is not null) lines.Add("Logger d'antenne : " + LoggerAlert);
            if (ProcessingState != Radio.Contracts.ProcessingState.Off)
                lines.Add("Traitement Stereo Tool : " + (ProcessingState switch
                {
                    Radio.Contracts.ProcessingState.Processed => "traité",
                    Radio.Contracts.ProcessingState.Bypass => "BYPASS (son brut voulu)",
                    Radio.Contracts.ProcessingState.Failsafe => "SECOURS BRUT",
                    _ => "démarrage (son brut)",
                }) + (string.IsNullOrWhiteSpace(ProcessingDetail) ? "" : " — " + ProcessingDetail));
            if (HasConsole) lines.Add(ConsoleConnected ? "Console : OK" : "Console : " + (ConsoleLabel ?? "perdue").Replace("CONSOLE", "").Trim(' ', ':').ToLowerInvariant());
            return string.Join(Environment.NewLine, lines);
        }
    }

    private void NotifyTechnical()
    {
        OnPropertyChanged(nameof(IsTechnicalOk));
        OnPropertyChanged(nameof(ServerChipText));
        OnPropertyChanged(nameof(ShowServerChip));
        OnPropertyChanged(nameof(TechnicalDetail));
    }

    private void OnEncodersChanged(object? sender, System.Collections.Specialized.NotifyCollectionChangedEventArgs e)
    {
        if (e.NewItems is not null) foreach (EncoderStatusViewModel enc in e.NewItems) enc.PropertyChanged += OnEncoderChanged;
        if (e.OldItems is not null) foreach (EncoderStatusViewModel enc in e.OldItems) enc.PropertyChanged -= OnEncoderChanged;
        NotifyTechnical();
    }

    private void OnEncoderChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(EncoderStatusViewModel.IsConnected) or nameof(EncoderStatusViewModel.IsStalled)) NotifyTechnical();
    }

    // ------------------------------------------------------------------
    // Session expiree (ADR-0016, complement du 2026-09-26) : jeton refuse et non renouvelable
    // ------------------------------------------------------------------

    /// <summary>
    /// Session expiree : heartbeat, sondages et WebSocket sont arretes (plus aucune requete au serveur), la puce ecrit SESSION EXPIREE en
    /// ambre et un bandeau propose « Se reconnecter ». Pose par la liaison serveur.
    /// </summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(ServerLabel), nameof(IsServerChipAlert), nameof(IsTechnicalOk), nameof(ServerChipText), nameof(ShowServerChip), nameof(TechnicalDetail))]
    [NotifyCanExecuteChangedFor(nameof(ReconnectCommand))]
    private bool _isSessionExpired;

    /// <summary>Le poste tenait l'antenne en studio local quand la session a expire : il continue de jouer, le bandeau le dit.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(SessionExpiredDetail))]
    private bool _sessionExpiredWhileOnAir;

    public string SessionExpiredText => "Session expirée : reconnectez-vous pour reprendre la télécommande.";

    public string SessionExpiredDetail => SessionExpiredWhileOnAir
        ? "Ce poste continue de jouer l'antenne en studio local ; sans reconnexion, le serveur la reprendra à la fin du bail."
        : "Plus aucune requête n'est envoyée au serveur : l'antenne continue sur le serveur, ce poste ne la pilote plus.";

    /// <summary>Ouvre l'ecran de connexion (identifiant prerempli) ; pose par la racine de composition, null en demonstration.</summary>
    public Action? ReconnectHandler { get; set; }

    private bool CanReconnect() => IsSessionExpired && ReconnectHandler is not null;

    [RelayCommand(CanExecute = nameof(CanReconnect))]
    private void Reconnect() => ReconnectHandler?.Invoke();

    [ObservableProperty] private string _clockText = "--:--:--";
    /// <summary>Jour et date en toutes lettres sous l'horloge (« lundi 21.09.2026 »).</summary>
    [ObservableProperty] private string _dateText = "";

    // ------------------------------------------------------------------
    // Resume de playlist (en-tete) : nombre d'elements a venir, fin projetee, prochain point fixe, ecart au point fixe
    // ------------------------------------------------------------------

    [ObservableProperty] private int _queuedCount;
    /// <summary>Heure projetee de fin du dernier element en attente.</summary>
    [ObservableProperty] private string _playlistEndText = "—";
    /// <summary>Prochain element a heure fixe (« E 16:58:00 » chez mAirList) ; vide s'il n'y en a pas.</summary>
    [ObservableProperty] private string _nextFixedText = "";
    /// <summary>Ecart projete au prochain point fixe : negatif = trou a combler, positif = coupure (l'element precedent sera ecourte).</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(HourBalanceText), nameof(IsHourBalanceLarge), nameof(HasHourBalance))]
    private TimeSpan? _hourBalance;

    public bool HasHourBalance => HourBalance is not null;
    public string HourBalanceText => HourBalance is { } b ? Fmt.Signed(b) : "—";
    public bool IsHourBalanceLarge => HourBalance is { } b && b.Duration() >= TimeSpan.FromSeconds(30);

    // ------------------------------------------------------------------
    // Pre-ecoute (PFL) de la ligne selectionnee, sur le bus casque
    // ------------------------------------------------------------------

    public Services.IPflPlayer? Pfl { get; set; }

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(PflLabel))]
    private string? _pflTitle;

    public bool IsPflPlaying => PflTitle is not null;
    public string PflLabel => PflTitle is null ? "PFL" : "PFL : " + PflTitle;

    public ObservableCollection<EncoderStatusViewModel> Encoders { get; } = new();
    public ObservableCollection<string> ActiveAlerts { get; } = new();
    public bool HasAlerts => ActiveAlerts.Count > 0;

    // ------------------------------------------------------------------
    // Element en cours / suivant
    // ------------------------------------------------------------------

    public ObservableCollection<DeckViewModel> Decks { get; }
    public ObservableCollection<PlaylistItemViewModel> Playlist { get; } = new();

    [ObservableProperty] private PlaylistItemViewModel? _selectedItem;

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(CurrentTitle), nameof(CurrentArtist), nameof(HasCurrent))]
    private PlaylistItemViewModel? _current;

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(NextTitle), nameof(NextArtist), nameof(NextIntroText), nameof(HasNext))]
    private PlaylistItemViewModel? _next;

    public bool HasCurrent => Current is not null;
    public string CurrentTitle => Current?.Title ?? "RIEN À L'ANTENNE";
    public string CurrentArtist => Current?.Artist ?? "";
    public bool HasNext => Next is not null;
    public string NextTitle => Next?.Title ?? "— fin de playlist —";
    public string NextArtist => Next?.Artist ?? "";
    public string NextIntroText => Next is { Intro: var i } && i > TimeSpan.Zero ? "intro " + Fmt.Duration(i) : "";

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(CountdownText), nameof(IsCountdownAlert))]
    private TimeSpan _remaining;

    public string CountdownText => Fmt.Remaining(Remaining, withSign: false);
    public bool IsCountdownAlert => HasCurrent && Remaining <= CountdownAlertThreshold;

    // ------------------------------------------------------------------
    // Cartwall
    // ------------------------------------------------------------------

    /// <summary>Cartwall (pages, cellules, solo/mix, edition) : sous-ViewModel adosse au moteur de cartwall.</summary>
    public CartwallViewModel Cartwall { get; }

    public IReadOnlyList<string> Skins => _skins.Skins;

    // ------------------------------------------------------------------
    // Commandes d'antenne (instantanees : STOP, FADE, PLAY NEXT, cartwall)
    // ------------------------------------------------------------------

    private bool CanAct() => HasControl;

    /// <summary>Boutons de transport : ce poste tient l'antenne et le mode n'est pas AUTO (verrou de transport).</summary>
    private bool CanTransport() => HasControl && MayPilot && !IsTransportLocked;

    /// <summary>Changer de mode : ce poste tient l'antenne et le compte peut piloter.</summary>
    private bool CanPilot() => HasControl && MayPilot;

    [RelayCommand(CanExecute = nameof(CanTransport))]
    private void PlayNext()
    {
        if (RefusedInAuto()) return;
        StartNext();
    }

    /// <summary>Enchainement : commande PLAY NEXT au controleur, ou, en demonstration, le suivant part (aussi utilise par l'AUTO simule, jamais verrouille).</summary>
    private void StartNext()
    {
        if (Air is not null) { Send(a => a.PlayNextAsync()); return; }
        var deck = Decks.FirstOrDefault(d => d.State == DeckState.Ready) ?? Decks.FirstOrDefault(d => !d.IsOnAir);
        if (deck is null) return;
        foreach (var d in Decks.Where(d => d.IsOnAir)) d.State = DeckState.Fading;
        StartDeck(deck);
    }

    [RelayCommand(CanExecute = nameof(CanTransport))]
    private void FadeCurrent()
    {
        if (RefusedInAuto()) return;
        if (Air is not null) { Send(a => a.FadeAsync()); return; }
        foreach (var d in Decks.Where(d => d.State == DeckState.Playing)) d.State = DeckState.Fading;
    }

    [RelayCommand(CanExecute = nameof(CanTransport))]
    private void StopAll()
    {
        if (RefusedInAuto()) return;
        if (Air is not null) { Send(a => a.StopAsync()); return; }
        foreach (var d in Decks.Where(d => d.IsOnAir)) FinishDeck(d);
        Current = null;
        Remaining = TimeSpan.Zero;
    }

    // ------------------------------------------------------------------ touches de transport (Espace, F10, F12, Ctrl+Entrée et leurs gestes remappés)

    /// <summary>
    /// Les touches de transport passent par ces commandes, executables des que ce poste tient l'antenne : hors AUTO, elles font ce que fait le
    /// bouton ; en AUTO, rien ne part et la phrase du verrou s'ecrit dans la derniere information (la touche dit pourquoi elle ne fait rien).
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanAct))]
    private void PlayNextKey() => TransportKey(PlayNextCommand);

    [RelayCommand(CanExecute = nameof(CanAct))]
    private void FadeKey() => TransportKey(FadeCurrentCommand);

    [RelayCommand(CanExecute = nameof(CanAct))]
    private void StopKey() => TransportKey(StopAllCommand);

    [RelayCommand(CanExecute = nameof(CanAct))]
    private void PlaySelectedNowKey() => TransportKey(PlaySelectedNowCommand);

    private void TransportKey(System.Windows.Input.ICommand command)
    {
        if (RefusedInAuto()) return;
        if (command.CanExecute(null)) command.Execute(null);
    }

    [RelayCommand(CanExecute = nameof(CanPilot))]
    private void SetMode(PlayoutMode mode)
    {
        if (mode == Mode) return;
        // Bascule a chaud, sans coupure : aucune confirmation, le mode ne touche pas l'audio en cours.
        if (Air is not null) { Send(a => a.SetModeAsync(mode)); return; }
        Mode = mode;
    }

    [RelayCommand(CanExecute = nameof(CanAct))]
    private void TriggerCart(string? indexText) => Cartwall.TriggerCommand.Execute(indexText);

    /// <summary>
    /// Touche de cart du poste (« 1 » a « 24 » : F1–F12 puis Maj+F1–F12) : avec deux volets, F joue le cartwall de gauche et Maj+F celui de
    /// droite (<see cref="CartwallViewModel.TriggerKey"/>) ; avec un seul, comme <see cref="TriggerCartCommand"/>.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanAct))]
    private void TriggerCartKey(string? keyText) => Cartwall.TriggerKeyTextCommand.Execute(keyText);

    // ------------------------------------------------------------------
    // Edition de playlist (reversible ou confirmee)
    // ------------------------------------------------------------------

    private bool CanEditSelection() => MayEditPlaylist && SelectedItem is { Status: ItemStatus.Queued };

    // ------------------------------------------------------------------ gardes de l'edition en direct (PlaylistEditRules)

    /// <summary>
    /// Studio local : la ligne est deja engagee par le moteur du poste (<see cref="Radio.Automation.AutomationEngine.IsCommitted"/>) ; posee par
    /// la racine de composition. Null : seul le temps compte (depart estime dans moins de 20 s).
    /// </summary>
    public Func<long, bool>? CommittedProbe { get; set; }

    /// <summary>
    /// En ASSIST, l'automation qui tient l'antenne tire-t-elle les heures fixes (<see cref="Radio.Automation.AutomationOptions.HardTimesFireInAssist"/>) ?
    /// Pose par la racine de composition : le reglage du moteur du poste quand le studio local tient l'antenne, celui de la simulation en
    /// demonstration ; null quand le poste ne le sait pas (le serveur tient l'antenne : le contrat ne le dit pas).
    /// </summary>
    public Func<bool?>? AssistHardTimesProbe { get; set; }

    /// <summary>
    /// Etat de l'antenne vu du poste, comme <see cref="Radio.Automation.AutomationEngine.EditContext"/> : maintenant, reste avant le depart du
    /// suivant, enchainement automatique (AUTO, pas en pause), heures fixes tirees (AUTO, ou ASSIST selon <see cref="AssistHardTimesProbe"/>, une
    /// fois l'antenne lancee). Null quand le poste ne sait pas si les heures fixes sont tirees (ASSIST relie au serveur) : il ne pre-juge rien,
    /// le serveur tranche et sa raison s'affiche.
    /// </summary>
    private Radio.Automation.PlaylistEditContext? EditContext()
    {
        bool? fire = Mode switch { PlayoutMode.Auto => true, PlayoutMode.Live => false, _ => AssistHardTimesProbe?.Invoke() };
        if (fire is not { } hardsFire) return null;
        bool auto = Mode == PlayoutMode.Auto;
        // « Lancee » comme le moteur (en marche et deja parti) : le poste n'en est sur que si une ligne est a l'antenne ; une ligne deja jouee
        // ne suffit pas (antenne arretee depuis) : sans ligne a l'antenne, rien n'enchaine et aucune heure fixe n'est pre-jugee.
        bool live = Current is not null;
        TimeSpan? remaining = Current is not null ? Remaining : live && auto && !IsPaused ? TimeSpan.Zero : null;
        return new(_now, remaining, AutoChain: live && auto && !IsPaused, HardTimesFire: hardsFire && live, IsCommitted: CommittedProbe);
    }

    /// <summary>Nature de l'element pour la regle : une Commande ne prend jamais l'antenne (ni depart estime, ni barriere).</summary>
    private static ItemKind KindOf(ItemType t) => t switch
    {
        ItemType.Jingle => ItemKind.Jingle,
        ItemType.Ad => ItemKind.Ad,
        ItemType.News => ItemKind.News,
        ItemType.Voicetrack => ItemKind.Voicetrack,
        ItemType.Bed => ItemKind.Bed,
        ItemType.Hook => ItemKind.Hook,
        ItemType.Stream => ItemKind.Stream,
        ItemType.Command => ItemKind.Command,
        _ => ItemKind.Music,
    };

    /// <summary>
    /// La playlist affichee, dans la forme que juge la regle partagee (meme regle que le serveur et le studio local). Nature reelle (une
    /// Commande reste une commande). Temps d'antenne : celui de la ligne (mesure du moteur), porte par la duree avec des marqueurs neutres ;
    /// l'heure fixe est deja l'instant de depart, avance de l'ancre deduite (<see cref="LiveStationBinder.FixedAt"/>) : aucune ancre a rededuire.
    /// </summary>
    private List<Radio.Automation.PlaylistEntry> EditEntries() => Playlist.Select(p => new Radio.Automation.PlaylistEntry
    {
        Id = p.Id,
        Title = p.Title,
        Kind = KindOf(p.Type),
        FilePath = p.Type == ItemType.Command ? Radio.Automation.PlaylistEntry.CommandScheme : "",
        DurationMs = (int)Math.Max(0, p.AirLength.TotalMilliseconds),
        Status = p.Status switch
        {
            ItemStatus.Queued => Radio.Automation.EntryStatus.Queued,
            ItemStatus.Playing => Radio.Automation.EntryStatus.Playing,
            ItemStatus.Played => Radio.Automation.EntryStatus.Played,
            _ => Radio.Automation.EntryStatus.Error,
        },
        Timing = p.Timing switch { ItemTiming.Hard => Radio.Automation.EntryTiming.Hard, ItemTiming.Soft => Radio.Automation.EntryTiming.Soft, _ => Radio.Automation.EntryTiming.Normal },
        FixedTimeUtc = p.Timing == ItemTiming.Hard ? p.FixedAt ?? p.ScheduledAt : p.FixedAt,
        Screen = p.Screen,
    }).ToList();

    /// <summary>Playlist et contexte d'une passe de <see cref="RefreshEditGuards"/> : construits une fois, partages par toutes les evaluations de la passe.</summary>
    private (List<Radio.Automation.PlaylistEntry> Entries, Radio.Automation.PlaylistEditContext? Context)? _pass;

    /// <summary>Verdict de la regle partagee pour un geste sur une ligne ; <paramref name="toIndex"/> : index final voulu (deplacement).</summary>
    public Radio.Automation.PlaylistEditVerdict EvaluateEdit(PlaylistItemViewModel item, Radio.Automation.PlaylistEdit edit, int toIndex = 0)
    {
        var (entries, ctx) = _pass ?? (EditEntries(), EditContext());
        return ctx is not null ? Radio.Automation.PlaylistEditRules.Evaluate(entries, item.Id, edit, ctx, toIndex) : new(null, toIndex, null);
    }

    /// <summary>
    /// Pourquoi ce geste est refuse sur cette ligne (phrase d'operateur), null s'il est permis. Pour un deplacement sans destination : pourquoi la
    /// ligne ne peut aller nulle part (<see cref="MoveRefusal"/>).
    /// </summary>
    public string? EditRefusal(PlaylistItemViewModel? item, Radio.Automation.PlaylistEdit edit)
    {
        if (item is null || !Playlist.Contains(item)) return null;
        if (!MayEditPlaylist) return NoRight(Perm.AntennePlaylist);
        if (item.Status != ItemStatus.Queued) return null; // ligne passee ou a l'antenne : le geste n'existe pas, il est simplement grise
        if (edit == Radio.Automation.PlaylistEdit.Move) return MoveRefusal(item);
        return EvaluateEdit(item, edit).Refusal;
    }

    // Verdicts de la ligne choisie, calcules une fois par passe et partages par les infobulles et les commandes.
    private string? _removeWhy, _nextWhy, _moveWhy;
    private bool _canUp, _canDown;

    /// <summary>Raison du refus de « Retirer » sur la ligne choisie (infobulle du bouton et du menu), sinon son role.</summary>
    public string RemoveToolTip => _removeWhy ?? $"Retirer la ligne ({ShortcutCatalog.Display("Delete")}, confirmation)";
    /// <summary>Raison du refus de « Jouer ensuite » sur la ligne choisie, sinon son role.</summary>
    public string PlaySelectedNextToolTip => _nextWhy ?? $"Jouer ensuite : la ligne passe en suivant ({ShortcutCatalog.Display("Ctrl+N")})";
    /// <summary>Raison du refus d'un deplacement de la ligne choisie, sinon le role des fleches.</summary>
    public string MoveToolTip => _moveWhy
        ?? $"Monter ou descendre la ligne ({ShortcutCatalog.Display("Ctrl+Up")} · {ShortcutCatalog.Display("Ctrl+Down")}), ou la glisser à la souris";

    /// <summary>
    /// Studio local : le poste tient l'antenne, ses decks sont ceux du moteur (« PRÊT » est vrai) ; posee par la racine de composition. Sans elle,
    /// relie a un serveur, le poste ne sait pas ce que le serveur a vraiment charge : la ligne suivante dit seulement « SUIVANT ».
    /// </summary>
    public Func<bool>? HoldsAirProbe { get; set; }

    /// <summary>Marge ajoutee a la garde de 20 s pour choisir les lignes a juger (le reste part trop tard pour etre protege).</summary>
    private static readonly TimeSpan CandidateMargin = TimeSpan.FromSeconds(30);

    private string _guardKey = "";

    /// <summary>
    /// Gardes recalculees (chaque seconde et a chaque changement de selection) : commandes grisees ou non, infobulles qui disent pourquoi, puces
    /// « PRÊT » / « PART » / « SUIVANT » des lignes a venir. Une passe construit la playlist jugee et le contexte une seule fois ; seules les lignes
    /// qui peuvent etre protegees sont jugees (la premiere a venir, depart projete ou heure fixe proche, ligne engagee). Ne notifie que ce qui a change.
    /// </summary>
    public void RefreshEditGuards()
    {
        var ctx = EditContext();
        _pass = (EditEntries(), ctx);
        try
        {
            bool decksKnown = Air is null || HoldsAirProbe?.Invoke() == true;
            var armed = decksKnown ? Decks.Where(d => d.IsReady && d.Item is not null).Select(d => d.Item!).ToHashSet() : new HashSet<PlaylistItemViewModel>();
            var horizon = _now + Radio.Automation.PlaylistEditRules.ImminentGuard + CandidateMargin;
            bool first = true;
            foreach (var p in Playlist)
            {
                string? label = null, tip = null;
                if (p.Status == ItemStatus.Queued)
                {
                    bool candidate = first || p.ScheduledAt <= horizon || (p.FixedAt is { } f && f <= horizon) || CommittedProbe?.Invoke(p.Id) == true;
                    first = false;
                    if (ctx is not null && candidate && EvaluateEdit(p, Radio.Automation.PlaylistEdit.Remove).Refusal is { } why)
                    { label = "PART"; tip = why; }
                    else if (armed.Contains(p)) { label = "PRÊT"; tip = "Chargée sur un deck, prête à partir : elle se retire ou se déplace encore."; }
                    else if (p.IsNextUp) { label = "SUIVANT"; tip = "La prochaine à partir."; }
                }
                if (p.AirStateLabel != label) p.AirStateLabel = label;
                if (p.AirStateTip != tip) p.AirStateTip = tip;
            }
            var s = SelectedItem;
            _removeWhy = EditRefusal(s, Radio.Automation.PlaylistEdit.Remove);
            _nextWhy = EditRefusal(s, Radio.Automation.PlaylistEdit.MakeNext);
            _moveWhy = EditRefusal(s, Radio.Automation.PlaylistEdit.Move);
            _canUp = s is not null && DropIndexFor(s, Playlist.IndexOf(s) - 1) >= 0;
            _canDown = s is not null && DropIndexFor(s, Playlist.IndexOf(s) + 2) >= 0;
        }
        finally { _pass = null; }
        string key = string.Join("|", _removeWhy, _nextWhy, _moveWhy, _canUp, _canDown, SelectedItem?.Id, MayEditPlaylist);
        if (key == _guardKey) return;
        _guardKey = key;
        OnPropertyChanged(nameof(RemoveToolTip));
        OnPropertyChanged(nameof(PlaySelectedNextToolTip));
        OnPropertyChanged(nameof(MoveToolTip));
        PlaySelectedNextCommand.NotifyCanExecuteChanged();
        RemoveSelectedCommand.NotifyCanExecuteChanged();
        MoveSelectedUpCommand.NotifyCanExecuteChanged();
        MoveSelectedDownCommand.NotifyCanExecuteChanged();
    }

    private bool CanMakeSelectedNext() => CanEditSelection() && _nextWhy is null;
    private bool CanRemoveSelected() => CanEditSelection() && _removeWhy is null;
    private bool CanMoveSelectedUp() => CanEditSelection() && _canUp;
    private bool CanMoveSelectedDown() => CanEditSelection() && _canDown;

    /// <summary>
    /// Un geste grise demande au clavier (Suppr, Ctrl+N, Ctrl+↑ ↓) : la raison s'ecrit dans le bandeau au lieu d'un silence. Vrai si une raison
    /// a ete ecrite.
    /// </summary>
    public bool ExplainRefused(System.Windows.Input.ICommand command)
    {
        Radio.Automation.PlaylistEdit? edit = ReferenceEquals(command, RemoveSelectedCommand) ? Radio.Automation.PlaylistEdit.Remove
            : ReferenceEquals(command, PlaySelectedNextCommand) ? Radio.Automation.PlaylistEdit.MakeNext
            : ReferenceEquals(command, MoveSelectedUpCommand) || ReferenceEquals(command, MoveSelectedDownCommand) ? Radio.Automation.PlaylistEdit.Move
            : null;
        if (edit is not { } e || SelectedItem is not { Status: ItemStatus.Queued } s) return false;
        string? why = EditRefusal(s, e);
        if (why is null && e == Radio.Automation.PlaylistEdit.Move)
        {
            int at = Playlist.IndexOf(s);
            why = DropRefusal(s, ReferenceEquals(command, MoveSelectedUpCommand) ? at - 1 : at + 2);
        }
        if (why is null) return false;
        SayRefusal(why);
        return true;
    }

    /// <summary>Ecrit un refus dans le bandeau, meme s'il repete le precedent (deux essais = deux bandeaux).</summary>
    public void SayRefusal(string why)
    {
        if (LastInfo == why) LastInfo = "";
        LastInfo = why;
    }

    [RelayCommand(CanExecute = nameof(CanMakeSelectedNext))]
    private void PlaySelectedNext()
    {
        if (SelectedItem is null) return;
        if (Air is not null) { long id = SelectedItem.Id; Send(a => a.MakeNextAsync(id)); return; }
        // Demonstration : verdict rejuge au moment du geste (celui des commandes date de la derniere passe, jusqu'a une seconde).
        if (EditRefusal(SelectedItem, Radio.Automation.PlaylistEdit.MakeNext) is { } why) { SayRefusal(why); return; }
        int firstQueued = FirstQueuedIndex();
        int idx = Playlist.IndexOf(SelectedItem);
        if (idx < 0 || firstQueued < 0 || idx == firstQueued) return;
        Playlist.Move(idx, firstQueued);
        RecomputeBacktiming();
    }

    [RelayCommand(CanExecute = nameof(CanRemoveSelected))]
    private void RemoveSelected()
    {
        if (SelectedItem is not { } item) return;
        // Verdict rejuge au moment du geste : celui qui grise la commande date de la derniere passe (jusqu'a une seconde).
        if (EditRefusal(item, Radio.Automation.PlaylistEdit.Remove) is { } before) { SayRefusal(before); return; }
        // Regle T7 : la question nomme l'element (« Artiste — Titre », le titre seul pour un jingle), le bouton porte le verbe.
        if (!_dialogs.Confirm($"Retirer {item.ItemQuoted} de la playlist ?",
                "L'élément quitte la playlist d'antenne ; il reste dans la médiathèque et peut y être repris.",
                "Retirer", ConfirmSeverity.Destructive)) return;
        if (Air is not null) { long id = item.Id; Send(a => a.RemoveAsync(id)); return; }
        // Demonstration : l'antenne a avance pendant la confirmation, la ligne part peut-etre deja ; rejugee juste avant le retrait.
        if (EditRefusal(item, Radio.Automation.PlaylistEdit.Remove) is { } after) { SayRefusal(after); return; }
        Playlist.Remove(item);
        RecomputeBacktiming();
        LastInfo = $"{item.ItemQuoted} retiré de la playlist";
    }

    // ------------------------------------------------------------------ deplacement a chaud (glisser-deposer, Ctrl+Haut / Ctrl+Bas)

    /// <summary>
    /// Seule une ligne encore en attente se deplace ; les lignes passees et celle a l'antenne restent en place, et la regle partagee garde la
    /// ligne qui part (engagee, ou depart dans moins de 20 s) et celle a heure fixe ou souple (<see cref="MoveRefusal"/>).
    /// </summary>
    public bool CanMoveItem(PlaylistItemViewModel? item) => MayEditPlaylist && item is { Status: ItemStatus.Queued } && Playlist.Contains(item) && MoveRefusal(item) is null;

    /// <summary>
    /// Pourquoi cette ligne ne se deplace pas du tout (elle part, son heure decide de sa place, ou elle est coincee) : la regle partagee refuse de
    /// la monter comme de la descendre d'un rang. Null si elle peut bouger, ou s'il n'y a nulle part ou aller.
    /// </summary>
    public string? MoveRefusal(PlaylistItemViewModel? item)
    {
        if (item is not { Status: ItemStatus.Queued } || !Playlist.Contains(item)) return null;
        if (!MayEditPlaylist) return NoRight(Perm.AntennePlaylist);
        int at = Playlist.IndexOf(item), first = FirstQueuedIndex();
        string? refusal = null;
        foreach (int to in new[] { at - 1, at + 1 })
        {
            if (to < first || to < 0 || to > Playlist.Count - 1) continue;
            if (EvaluateEdit(item, Radio.Automation.PlaylistEdit.Move, to).Refusal is not { } why) return null;
            refusal ??= why;
        }
        return refusal;
    }

    /// <summary>
    /// Index final d'une ligne lachee avant la position <paramref name="insertAt"/> (0..Count) ; -1 si le depot est refuse
    /// (ligne non deplacable, cible dans la zone deja passee, position inchangee, ou refus de la regle partagee : <see cref="DropRefusal"/>).
    /// Un depot au milieu d'un ecran est ramene a son bord, comme le fera le serveur.
    /// </summary>
    public int DropIndexFor(PlaylistItemViewModel? item, int insertAt)
    {
        var (index, _) = Drop(item, insertAt);
        return index;
    }

    /// <summary>Pourquoi le depot de <paramref name="item"/> avant <paramref name="insertAt"/> est refuse (phrase d'operateur) ; null s'il passe, ou si rien ne bouge.</summary>
    public string? DropRefusal(PlaylistItemViewModel? item, int insertAt) => Drop(item, insertAt).Refusal;

    private (int Index, string? Refusal) Drop(PlaylistItemViewModel? item, int insertAt)
    {
        if (item is null || !MayEditPlaylist || item.Status != ItemStatus.Queued || !Playlist.Contains(item)) return (-1, null);
        int from = Playlist.IndexOf(item);
        int target = insertAt > from ? insertAt - 1 : insertAt;
        int firstQueued = FirstQueuedIndex();
        if (target > Playlist.Count - 1 || target == from) return (-1, null);
        if (target < firstQueued) return (-1, "Une ligne ne remonte pas au-dessus de ce qui est déjà passé ou à l'antenne.");
        var verdict = EvaluateEdit(item, Radio.Automation.PlaylistEdit.Move, target);
        if (verdict.Refusal is { } why) return (-1, why);
        // Recalee au bord d'un ecran, la ligne retombe a sa place : rien ne bouge, et la raison se dit (Ctrl+↑ ↓, glisser).
        if (verdict.Index == from)
            return (-1, verdict.Snapped is { } screen ? $"{item.ItemQuoted} reste à sa place : l'écran « {screen} » ne se coupe pas." : null);
        return (verdict.Index, null);
    }

    /// <summary>
    /// Deplace une ligne en attente a l'index <paramref name="newIndex"/> (borne a la zone en attente). Relie au serveur : commande
    /// Move, la playlist revient par l'etat serveur ; en local : deplacement immediat et recalcul du backtiming.
    /// </summary>
    public void MoveItem(PlaylistItemViewModel item, int newIndex)
    {
        if (!CanMoveItem(item)) return;
        int from = Playlist.IndexOf(item);
        int firstQueued = FirstQueuedIndex();
        int target = Math.Clamp(newIndex, firstQueued, Playlist.Count - 1);
        if (target == from) return;
        if (Air is not null) { long id = item.Id; Send(a => a.MoveAsync(id, target)); return; }
        // Demonstration : verdict rejuge au moment du geste, ramene au bord d'un ecran comme le ferait le serveur.
        var verdict = EvaluateEdit(item, Radio.Automation.PlaylistEdit.Move, target);
        if (verdict.Refusal is { } why) { SayRefusal(why); return; }
        target = verdict.Index;
        if (target == from) return;
        Playlist.Move(from, target);
        RecomputeBacktiming();
        LastInfo = $"{item.ItemQuoted} déplacé : {target - firstQueued + 1}ᵉ à venir";
    }

    [RelayCommand(CanExecute = nameof(CanMoveSelectedUp))]
    private void MoveSelectedUp() { if (SelectedItem is { } s && DropIndexFor(s, Playlist.IndexOf(s) - 1) is >= 0 and var to) MoveItem(s, to); }

    [RelayCommand(CanExecute = nameof(CanMoveSelectedDown))]
    private void MoveSelectedDown() { if (SelectedItem is { } s && DropIndexFor(s, Playlist.IndexOf(s) + 2) is >= 0 and var to) MoveItem(s, to); }

    /// <summary>
    /// ON : la ligne selectionnee passe en suivant et demarre tout de suite (fondu de l'element en cours). Meme effet d'interruption que PLAY
    /// NEXT : verrouille en AUTO comme lui (bouton, clic droit, Ctrl+Entrée).
    /// </summary>
    private bool CanPlaySelectedNow() => HasControl && MayPilot && !IsTransportLocked && SelectedItem is { Status: ItemStatus.Queued };

    [RelayCommand(CanExecute = nameof(CanPlaySelectedNow))]
    private void PlaySelectedNow()
    {
        if (SelectedItem is null || RefusedInAuto()) return;
        if (Air is not null) { long id = SelectedItem.Id; Send(a => a.PlayNowAsync(id)); return; }
        int firstQueued = FirstQueuedIndex();
        int idx = Playlist.IndexOf(SelectedItem);
        if (idx >= 0 && firstQueued >= 0 && idx != firstQueued) Playlist.Move(idx, firstQueued);
        // Le deck pret tient peut-etre un autre element : on le decharge pour que le suivant soit bien la selection.
        foreach (var d in Decks.Where(d => d.IsReady && !ReferenceEquals(d.Item, SelectedItem))) { d.Item = null; d.State = DeckState.Empty; }
        LoadNextIntoFreeDeck();
        StartNext();
    }

    /// <summary>Recycler : remet un element deja passe en attente, juste apres l'element en cours (copie ; l'historique reste).</summary>
    private bool CanRecycleSelected() => MayEditPlaylist && SelectedItem is { Status: ItemStatus.Played };

    [RelayCommand(CanExecute = nameof(CanRecycleSelected))]
    private void RecycleSelected()
    {
        if (SelectedItem is null) return;
        // Le serveur (ou le studio local) recale la copie par les gardes de l'insertion : le recalage (« placé après … ») se dit.
        if (Air is not null) { long id = SelectedItem.Id; Send(a => a.RecycleAsync(id), onSuccess: () => { if (Air?.LastNotice is { } moved) LastInfo = moved; }); return; }
        var src = SelectedItem;
        long newId = Playlist.Count == 0 ? 1 : Playlist.Max(p => p.Id) + 1;
        var copy = new PlaylistItemViewModel(newId, src.Type, src.Artist, src.Title, src.Duration, src.Intro, src.Outro, src.Category) { MediaItemId = src.MediaItemId, FilePath = src.FilePath, Status = ItemStatus.Queued };
        // Demonstration : memes gardes que l'insertion (jamais devant la ligne qui part, ni au milieu d'un ecran), comme le serveur.
        int firstQueued = FirstQueuedIndex();
        var (target, moved) = GuardedInsertIndex(firstQueued < 0 ? Playlist.Count : firstQueued);
        Playlist.Insert(target, copy);
        LoadNextIntoFreeDeck();
        RecomputeBacktiming();
        LastInfo = moved is not null ? $"{src.ItemQuoted} recyclé, {moved}" : $"{src.ItemQuoted} recyclé en suivant";
    }

    // ------------------------------------------------------------------ nettoyage de la playlist (retour staging : « juste l'heure en cours, et le clear »)

    /// <summary>Charger l'heure suivante des maintenant : le serveur met la prochaine heure planifiee dans la playlist sans attendre son chargement automatique (vers H:45).</summary>
    [RelayCommand]
    private void LoadNextHour()
    {
        if (!MayEditPlaylist) { LastInfo = NoRight(Perm.AntennePlaylist); return; }
        if (Air is null) { LastInfo = "Sans serveur relié, il n'y a pas de programmation à charger"; return; }
        Send(a => a.LoadNextHourAsync(), "Heure suivante chargée dans la playlist");
    }

    /// <summary>
    /// Menu « HEURES » de la barre de la playlist (contrat 1.16) : « Vider la playlist… » en tete, puis les heures du jour a charger ; relu a
    /// chaque ouverture du menu.
    /// </summary>
    public ObservableCollection<LoadHourChoice> HourChoices { get; } = new();

    /// <summary>Heures de log de [from, to[ lues au serveur (liste principale) ; null sans serveur relie.</summary>
    public Func<DateTime, DateTime, CancellationToken, Task<IReadOnlyList<LogHourDto>>>? LogHoursSource { get; set; }

    /// <summary>Fuseau de la station, pour dire les heures (« 22h ») comme la grille.</summary>
    public TimeZoneInfo StationTimeZone { get; set; } = TimeZoneInfo.Local;

    /// <summary>Menu « HEURES » : vider ce qui reste a venir, puis les heures du jour, l'heure en cours calee sur l'heure ou en entier.</summary>
    [RelayCommand]
    private async Task RefreshHourChoices()
    {
        HourChoices.Clear();
        HourChoices.Add(new LoadHourChoice(new LoadHourSpec(default, "", "Vider la playlist (ce qui reste à venir)…", "", false, true, false), ClearPendingCommand));
        foreach (var hour in Playlist.Where(p => p.LogHourUtc is not null && p.Status == ItemStatus.Queued).GroupBy(p => p.LogHourUtc!.Value).OrderBy(g => g.Key))
        {
            string label = PlaylistItemViewModel.HourLabel(hour.Key, StationTimeZone);
            var hourUtc = hour.Key;
            HourChoices.Add(new LoadHourChoice(new LoadHourSpec(default, label, $"Retirer {label} de la playlist ({Elements(hour.Count())})…", "", false, true, false),
                new RelayCommand(() => RemoveLogHour(hourUtc))));
            // LOG modifie depuis le chargement (contrat 1.35) : « Recharger » ici aussi.
            if (_logChangedHours.Contains(hourUtc) && hour.FirstOrDefault() is { } first)
                HourChoices.Add(new LoadHourChoice(new LoadHourSpec(default, label, $"Recharger {label} (LOG modifié)…", "", false, true, false),
                    new RelayCommand(() => ReloadHourCommand.Execute(first), () => ReloadHourCommand.CanExecute(first))));
        }
        if (Air is null || LogHoursSource is null) { HourChoices.Add(Unavailable("Sans serveur relié, il n'y a pas de programmation à charger")); return; }
        var now = DateTime.UtcNow;
        var (from, to) = LoadHourChoices.Window(now, StationTimeZone);
        IReadOnlyList<LogHourDto> hours;
        try { hours = await LogHoursSource(from, to, CancellationToken.None); }
        catch (Exception ex) { HourChoices.Add(Unavailable("Programmation illisible : " + ex.Message)); return; }
        foreach (var spec in LoadHourChoices.Build(hours, now, StationTimeZone))
            HourChoices.Add(new LoadHourChoice(spec, new RelayCommand(() => LoadHour(spec), () => spec.IsAvailable)));
    }

    private static LoadHourChoice Unavailable(string why) => new(new LoadHourSpec(default, "", why, "", false, false, false), new RelayCommand(() => { }, () => false));

    /// <summary>
    /// Charge l'heure choisie. L'heure en cours remplace tout ce qui reste a venir (confirmation quand il y a quelque chose a venir) ; une autre
    /// heure part en suivant et remplace seulement ses propres lignes a venir (cote serveur).
    /// </summary>
    private void LoadHour(LoadHourSpec spec)
    {
        if (!MayManageHours) { LastInfo = NoRight(Perm.AntenneHeures); return; }
        int pending = Playlist.Count(p => p.Status == ItemStatus.Queued);
        if (spec.IsCurrent && pending > 0)
        {
            string what = pending == 1 ? "L'élément à venir est remplacé" : $"Les {pending} éléments à venir sont remplacés";
            string how = spec.AtCurrentTime
                ? "calée sur l'heure : les lignes déjà passées quand l'antenne se libère arrivent expirées, l'heure reprend à la ligne prévue à ce moment-là"
                : "en entier, depuis son début";
            if (!_dialogs.Confirm($"Remplacer la playlist par l'heure {spec.Hour} ?",
                    $"{what} par l'heure {spec.Hour}, {how}. L'élément à l'antenne va jusqu'au bout.\n\nLes heures suivantes retirées reviendront d'elles-mêmes à leur heure.",
                    $"Charger {spec.Hour}", ConfirmSeverity.Destructive)) return;
        }
        Send(a => a.LoadHourAsync(spec.HourStartUtc, spec.AtCurrentTime), spec.IsCurrent
            ? spec.AtCurrentTime
                ? $"Heure {spec.Hour} calée sur l'heure à la place de ce qui était à venir : les lignes passées sont expirées"
                : $"Heure {spec.Hour} en entier à la place de ce qui était à venir"
            : $"Heure {spec.Hour} chargée en entier, en suivant");
    }

    private static string Elements(int n) => n == 1 ? "1 élément" : $"{n} éléments";

    // ------------------------------------------------------------------ LOG modifie et « Recharger l'heure » (contrat 1.35)

    /// <summary>« Recharger l'heure » : apercu (faux) ou confirmation avec le jeton de l'apercu ; null sans serveur relie.</summary>
    public Func<DateTime, bool, string?, CancellationToken, Task<LoadedHourReloadDto>>? ReloadHourSource { get; set; }

    /// <summary>Le serveur relie accepte le LOG d'une heure chargee et sait la recharger (contrat 1.35) ; null ou faux : ni puce ni bouton.</summary>
    public Func<bool>? ReloadsHours { get; set; }

    /// <summary>Heures de la playlist dont le LOG a change depuis le chargement (relues au serveur).</summary>
    private HashSet<DateTime> _logChangedHours = new();
    /// <summary>Heures (et version jouee) deja annoncees : l'alerte ne se dit qu'une fois.</summary>
    private readonly HashSet<(DateTime Hour, int? Loaded)> _logChangedAnnounced = new();
    /// <summary>Heures presentes a la derniere lecture : une heure qui arrive dans la playlist fait relire.</summary>
    private HashSet<DateTime> _watchedHours = new();
    /// <summary>Numero de la derniere lecture des heures modifiees : une reponse plus ancienne est ignoree.</summary>
    private int _logChangedTicket;

    /// <summary>Une heure de log arrive dans la playlist ou en part : les heures modifiees sont relues.</summary>
    private void WatchLogHours()
    {
        if (ReloadHourSource is null || LogHoursSource is null) return;
        var hours = Playlist.Where(p => p.LogHourUtc is not null && p.Status == ItemStatus.Queued).Select(p => p.LogHourUtc!.Value).ToHashSet();
        if (hours.SetEquals(_watchedHours)) return;
        _watchedHours = hours;
        _ = RefreshLogChangedAsync();
    }

    /// <summary>
    /// Relit au serveur les heures de la playlist dont le LOG a change depuis leur chargement (synchronisation du domaine « log », arrivee d'une heure,
    /// apres un rechargement) : leur en-tete porte « LOG MODIFIÉ » et « RECHARGER… ». Une alerte, une seule fois par heure modifiee. Rien ne change a
    /// l'antenne : seul le geste de l'operateur recharge.
    /// </summary>
    public async Task RefreshLogChangedAsync()
    {
        // Lectures qui se croisent (synchronisation, arrivee d'une heure, rechargement) : seule la plus recente s'applique.
        int ticket = ++_logChangedTicket;
        HashSet<DateTime> changed = new();
        var hours = Playlist.Where(p => p.LogHourUtc is not null && p.Status == ItemStatus.Queued).Select(p => p.LogHourUtc!.Value).ToList();
        if (LogHoursSource is not null && ReloadHourSource is not null && ReloadsHours?.Invoke() == true && hours.Count > 0)
        {
            IReadOnlyList<LogHourDto> dtos;
            try { dtos = await LogHoursSource(hours.Min(), hours.Max().AddHours(1), CancellationToken.None); }
            catch (Exception) { return; } // lecture impossible : l'etat affiche reste le dernier connu
            if (ticket != _logChangedTicket) return; // une lecture plus recente est partie : elle decide
            foreach (var h in dtos.Where(LoadedHourReload.ChangedSinceLoad))
            {
                changed.Add(h.HourStartUtc);
                if (_logChangedAnnounced.Add((h.HourStartUtc, h.LoadedVersion)))
                    LastInfo = $"LOG de l'heure {PlaylistItemViewModel.HourLabel(h.HourStartUtc, StationTimeZone)} modifié : la playlist d'antenne passe telle qu'elle était chargée. "
                        + "« RECHARGER… » dans l'en-tête de l'heure y applique le LOG.";
            }
        }
        _logChangedHours = changed;
        PlaylistItemViewModel.ApplyHourHeaders(Playlist, StationTimeZone, _logChangedHours);
        ReloadHourCommand.NotifyCanExecuteChanged();
    }

    private bool CanReloadHour(PlaylistItemViewModel? line) => ReloadHourSource is not null && line?.LogHourUtc is { } h && _logChangedHours.Contains(h);

    /// <summary>« RECHARGER… » de l'en-tete d'heure et du menu de la ligne : apercu du serveur, confirmation qui reprend ses phrases, puis rechargement.</summary>
    [RelayCommand(CanExecute = nameof(CanReloadHour))]
    private async Task ReloadHour(PlaylistItemViewModel? line)
    {
        if (line?.LogHourUtc is not { } hourUtc || ReloadHourSource is not { } reload) return;
        if (!MayManageHours) { LastInfo = NoRight(Perm.AntenneHeures); return; }
        string label = PlaylistItemViewModel.HourLabel(hourUtc, StationTimeZone);
        LoadedHourReloadDto preview;
        try { preview = await reload(hourUtc, false, null, CancellationToken.None); }
        catch (NotSupportedException ex) { LastInfo = ex.Message; return; }
        catch (Exception ex) { LastInfo = $"Heure {label} : aperçu impossible ({ex.Message})"; return; }
        if (preview.Refusal is { } why)
        {
            LastInfo = $"Heure {label} non rechargée : {why}";
            await RefreshLogChangedAsync();
            return;
        }
        if (!await _dialogs.ConfirmAsync(preview.ConfirmQuestion ?? LoadedHourReload.Question(label), preview.ConfirmDetail ?? "", LoadedHourReload.Label,
                preview.RemovesSpot ? ConfirmSeverity.Destructive : ConfirmSeverity.Normal, "Garder la playlist"))
            return;
        LoadedHourReloadDto done;
        try { done = await reload(hourUtc, true, preview.PreviewToken, CancellationToken.None); }
        catch (Radio.Client.Core.GenerationOutcomeUnknownException unknown)
        {
            // Sans reponse, l'heure a peut-etre ete rechargee : jamais « refusé », l'etat est relu.
            LastInfo = unknown.Message;
            await RefreshLogChangedAsync();
            return;
        }
        catch (Exception ex) { LastInfo = $"Heure {label} non rechargée : {ex.Message}"; return; }
        LastInfo = done.Refusal is { } refused ? $"Heure {label} non rechargée : {refused}" : done.Message ?? $"Heure {label} rechargée";
        await RefreshLogChangedAsync();
    }

    private bool CanRemoveHour(PlaylistItemViewModel? line) => MayManageHours && line?.LogHourUtc is { } h && Playlist.Any(p => p.LogHourUtc == h && p.Status == ItemStatus.Queued);

    /// <summary>Retirer l'heure entiere d'une ligne : bouton de l'en-tete d'heure et menu de la ligne.</summary>
    [RelayCommand(CanExecute = nameof(CanRemoveHour))]
    private void RemoveHour(PlaylistItemViewModel? line)
    {
        if (line?.LogHourUtc is { } hourUtc) RemoveLogHour(hourUtc);
    }

    /// <summary>
    /// Les lignes a venir d'une heure de log quittent la playlist apres confirmation ; la ligne a l'antenne va au bout. L'heure ne revient pas
    /// d'elle-meme (contrat 1.17) : le menu HEURES la remet.
    /// </summary>
    private void RemoveLogHour(DateTime hourUtc)
    {
        int upcoming = Playlist.Count(p => p.LogHourUtc == hourUtc && p.Status == ItemStatus.Queued);
        string label = PlaylistItemViewModel.HourLabel(hourUtc, StationTimeZone);
        if (upcoming == 0) { LastInfo = $"Plus rien à venir pour l'heure {label}"; return; }
        string what = upcoming == 1 ? "L'élément à venir de cette heure quitte la playlist" : $"Les {upcoming} éléments à venir de cette heure quittent la playlist";
        string back = Air is null ? "" : "\n\nL'heure ne reviendra pas d'elle-même : pour la remettre, passez par le menu HEURES.";
        if (!_dialogs.Confirm($"Retirer l'heure {label} de la playlist ?", $"{what} ; l'élément à l'antenne va jusqu'au bout.{back}", $"Retirer {label}", ConfirmSeverity.Destructive)) return;
        if (Air is not null) { Send(a => a.RemoveHourAsync(hourUtc), $"Heure {label} retirée de la playlist"); return; }
        var removed = Playlist.Where(p => p.LogHourUtc == hourUtc && p.Status is ItemStatus.Queued or ItemStatus.Missing).ToHashSet();
        foreach (var p in removed) Playlist.Remove(p);
        foreach (var d in Decks.Where(d => d.Item is { } i && removed.Contains(i) && !d.IsOnAir)) { d.Item = null; d.State = DeckState.Empty; }
        if (SelectedItem is { } s && removed.Contains(s)) SelectedItem = null;
        if (Next is { } n && removed.Contains(n)) Next = null;
        LoadNextIntoFreeDeck();
        RecomputeBacktiming();
        LastInfo = $"Heure {label} retirée de la playlist : {Elements(removed.Count)}";
    }

    /// <summary>Retirer les elements joues : l'historique affiche part ; la ligne a l'antenne et ce qui reste a venir restent (l'as-run garde tout).</summary>
    [RelayCommand]
    private void ClearPlayed()
    {
        if (!MayEditPlaylist) { LastInfo = NoRight(Perm.AntennePlaylist); return; }
        if (Air is not null) { Send(a => a.ClearPlayedAsync(), "Éléments joués retirés de la playlist"); return; }
        var played = Playlist.Where(p => p.Status == ItemStatus.Played).ToList();
        if (played.Count == 0) { LastInfo = "Aucun élément joué à retirer"; return; }
        foreach (var p in played) Playlist.Remove(p);
        if (SelectedItem is { } s && !Playlist.Contains(s)) SelectedItem = null;
        RecomputeBacktiming();
        LastInfo = played.Count == 1 ? "1 élément joué retiré de la playlist" : $"{played.Count} éléments joués retirés de la playlist";
    }

    /// <summary>Vider la playlist : tout ce qui reste a venir part, apres confirmation ; l'element a l'antenne va jusqu'au bout.</summary>
    [RelayCommand]
    private void ClearPending()
    {
        if (!MayManageHours) { LastInfo = NoRight(Perm.AntenneHeures); return; }
        // En demonstration, une ligne MANQUANT est encore a venir ; reliee a une antenne, elle est terminee (erreur) et le serveur decide.
        int pending = Air is null ? Playlist.Count(p => p.Status is ItemStatus.Queued or ItemStatus.Missing) : Playlist.Count(p => p.Status == ItemStatus.Queued);
        if (pending == 0) { LastInfo = "La playlist ne contient plus rien à venir"; return; }
        string modeNote = Mode == PlayoutMode.Auto
            ? "En AUTO, la playlist vide déclenche la catégorie de secours (anti-silence) si elle est configurée sur le serveur, sinon le silence."
            : "En ASSIST / LIVE, rien ne repartira tout seul : l'antenne s'arrêtera à la fin de l'élément en cours.";
        string what = pending == 1 ? "L'élément à venir quitte la playlist" : $"Les {pending} éléments à venir quittent la playlist";
        // Serveur 1.16 : les heures suivantes retirees reviennent a H:45 ; l'heure en cours se remet avec « Charger une heure ».
        if (Air is not null) modeNote += "\n\nLes heures suivantes reviendront d'elles-mêmes à leur heure ; l'heure en cours se recharge avec « Charger une heure ».";
        if (!_dialogs.Confirm("Vider la playlist ?", $"{what} ; l'élément à l'antenne va jusqu'au bout.\n\n{modeNote}",
                "Vider la playlist", ConfirmSeverity.Destructive)) return;
        if (Air is not null) { Send(a => a.ClearPendingAsync(), Mode == PlayoutMode.Auto ? "Playlist vidée : la catégorie de secours prendra le relais" : "Playlist vidée"); return; }
        var removed = Playlist.Where(p => p.Status is ItemStatus.Queued or ItemStatus.Missing).ToHashSet();
        foreach (var p in removed) Playlist.Remove(p);
        foreach (var d in Decks.Where(d => d.Item is { } i && removed.Contains(i) && !d.IsOnAir)) { d.Item = null; d.State = DeckState.Empty; }
        if (SelectedItem is { } s && removed.Contains(s)) SelectedItem = null;
        Next = null;
        RecomputeBacktiming();
        LastInfo = removed.Count == 1 ? "Playlist vidée : 1 élément retiré" : $"Playlist vidée : {removed.Count} éléments retirés";
    }

    /// <summary>PFL : pre-ecoute de la ligne selectionnee au casque ; un second appui arrete.</summary>
    private bool CanPflSelected() => Pfl is { IsAvailable: true } && (SelectedItem is not null || IsPflPlaying);

    [RelayCommand(CanExecute = nameof(CanPflSelected))]
    private async Task PflSelected()
    {
        if (Pfl is null) return;
        if (IsPflPlaying) { Pfl.Stop(); PflTitle = null; OnPropertyChanged(nameof(IsPflPlaying)); return; }
        if (SelectedItem is null) return;
        var item = SelectedItem;
        bool ok;
        try { ok = await Pfl.PlayAsync(item); }
        catch (Exception ex) { LastInfo = "Pré-écoute impossible : " + ex.Message; return; }
        if (!ok) { LastInfo = $"Pré-écoute impossible : fichier de {item.ItemQuoted} introuvable depuis ce poste"; return; }
        PflTitle = item.Title;
        OnPropertyChanged(nameof(IsPflPlaying));
    }

    /// <summary>Demande d'ouverture de l'editeur de cue pour l'element selectionne (la vue ouvre la fenetre detachable).</summary>
    /// <summary>Ouverture de l'editeur de log (programmation) : fenetre detachable geree par la vue.</summary>
    public event Action? LogEditorRequested;

    [RelayCommand]
    private void OpenLogEditor() => LogEditorRequested?.Invoke();

    /// <summary>Fenetre Parametres du poste (serveur, audio par bus, fichiers, voice tracking, raccourcis).</summary>
    public event Action? SettingsRequested;

    [RelayCommand]
    private void OpenSettings() => SettingsRequested?.Invoke();

    /// <summary>
    /// « Administration du serveur… » de la barre du haut (poste 0.3.4) : sorties, Stereo Tool, comptes et reglages de la station dans le
    /// navigateur. Pose par la racine de composition une fois connecte ; hors connexion (demonstration), desactivee avec sa raison en infobulle.
    /// </summary>
    [ObservableProperty]
    [NotifyCanExecuteChangedFor(nameof(OpenServerAdminCommand))]
    private ServerAdminLink _serverAdmin = ServerAdminLink.Offline();

    private bool CanOpenServerAdmin() => ServerAdmin.CanOpen;

    [RelayCommand(CanExecute = nameof(CanOpenServerAdmin))]
    private void OpenServerAdmin() => LastInfo = ServerAdmin.Open().Message;

    /// <summary>Navigateur de mediatheque (fenetre detachable, Ctrl+M).</summary>
    public event Action? MediaBrowserRequested;

    [RelayCommand]
    private void OpenMediaBrowser() => MediaBrowserRequested?.Invoke();

    /// <summary>Piges : les heures d'antenne enregistrees sur le serveur, a telecharger (fenetre detachable, Ctrl+G).</summary>
    public event Action? AirchecksRequested;

    [RelayCommand]
    private void OpenAirchecks() => AirchecksRequested?.Invoke();

    /// <summary>Ecran Cartoucheur du nouveau poste (Ctrl+U) ; l'ancien client Windows garde son cartwall dans la fenetre d'antenne.</summary>
    public event Action? CartwallRequested;

    [RelayCommand]
    private void OpenCartwall() => CartwallRequested?.Invoke();

    /// <summary>Prochain identifiant libre pour une ligne creee localement (demonstration).</summary>
    public long NextLocalId() => Playlist.Count == 0 ? 1 : Playlist.Max(p => p.Id) + 1;

    /// <summary>
    /// Index d'une insertion locale (demonstration) juge par la regle partagee, comme le serveur et le studio local : recale apres la ligne qui
    /// part, apres un ecran, apres une heure fixe imminente ; l'avis dit le recalage. Sans contexte connu, l'index demande.
    /// </summary>
    private (int Index, string? Moved) GuardedInsertIndex(int index)
    {
        if (EditContext() is not { } ctx) return (index, null);
        var verdict = Radio.Automation.PlaylistEditRules.EvaluateInsert(EditEntries(), index, ctx);
        return (verdict.Index, verdict.Moved);
    }

    /// <summary>Derniere insertion locale (demonstration) : index de la ligne posee et avis de recalage.</summary>
    private (int? Index, string? Notice) _localInsert;

    /// <summary>Avis de recalage de la derniere insertion (« placé après … »), du tenant de l'antenne ou de la demonstration ; null sinon.</summary>
    public string? LastInsertNotice => Air is { } air ? air.LastNotice : _localInsert.Notice;

    /// <summary>Index de la ligne posee par la derniere insertion, dans la playlist du tenant de l'antenne ; null s'il n'est pas connu.</summary>
    public int? LastInsertIndex => Air is { } air ? air.LastInsertedIndex : _localInsert.Index;

    /// <summary>Insertion locale (demonstration) : en suivant ou en fin, par les gardes du direct ; en mode relie l'insertion passe par le serveur.</summary>
    public void InsertLocal(PlaylistItemViewModel item, bool atEnd)
    {
        int firstQueued = FirstQueuedIndex();
        var (target, moved) = GuardedInsertIndex(atEnd || firstQueued < 0 ? Playlist.Count : firstQueued);
        Playlist.Insert(target, item);
        _localInsert = (target, moved);
        LoadNextIntoFreeDeck();
        RecomputeBacktiming();
        LastInfo = moved is not null ? $"{item.ItemQuoted} ajouté, {moved}" : $"{item.ItemQuoted} ajouté {(atEnd ? "en fin de playlist" : "en suivant")}";
    }

    /// <summary>Insertion locale (demonstration) a une position precise, bornee a la zone en attente et recalee par les gardes du direct.</summary>
    public void InsertLocalAt(PlaylistItemViewModel item, int index)
    {
        int firstQueued = FirstQueuedIndex();
        var (target, moved) = GuardedInsertIndex(firstQueued < 0 ? Playlist.Count : Math.Clamp(index, firstQueued, Playlist.Count));
        Playlist.Insert(target, item);
        _localInsert = (target, moved);
        LoadNextIntoFreeDeck();
        RecomputeBacktiming();
        LastInfo = moved is not null ? $"{item.ItemQuoted} ajouté, {moved}"
            : $"{item.ItemQuoted} inséré en {target - (firstQueued < 0 ? Playlist.Count - 1 : firstQueued) + 1}ᵉ position à venir";
    }

    /// <summary>Depot d'un element de la mediatheque dans la playlist (fourni par la racine de composition : cible playlist avec le magasin de medias).</summary>
    public Func<long, int, Task<string?>>? MediaDropHandler { get; set; }

    /// <summary>Index final d'un element de la mediatheque lache avant la position <paramref name="insertAt"/> ; -1 si le depot est refuse (zone passee, pas de gestionnaire).</summary>
    public int DropIndexForMedia(int insertAt)
    {
        if (MediaDropHandler is null) return -1;
        int firstQueued = FirstQueuedIndex();
        int floor = firstQueued < 0 ? Playlist.Count : firstQueued;
        return insertAt < floor ? -1 : Math.Min(insertAt, Playlist.Count);
    }

    /// <summary>Depose un element de la mediatheque a la position calculee par <see cref="DropIndexForMedia"/>.</summary>
    public Task DropMediaAsync(long mediaItemId, int insertAt) => DropMediaRangeAsync(new[] { mediaItemId }, insertAt);

    /// <summary>
    /// Depose des elements de la mediatheque, dans l'ordre, a la position calculee par <see cref="DropIndexForMedia"/> : le
    /// premier a la position visee, chacun des suivants juste apres la ligne que le precedent a vraiment posee (index rendu par le tenant de
    /// l'antenne, ou par la demonstration) ; un recalage par les gardes du direct ne renverse donc jamais l'ordre. Le recalage se dit dans le
    /// bandeau ; un refus arrete le depot et se dit. Retourne le nombre d'elements poses.
    /// </summary>
    public async Task<int> DropMediaRangeAsync(IReadOnlyList<long> mediaItemIds, int insertAt)
    {
        int target = DropIndexForMedia(insertAt);
        if (target < 0 || MediaDropHandler is not { } drop) return 0;
        int placed = 0;
        string? notice = null;
        foreach (long id in mediaItemIds)
        {
            _localInsert = default;
            try
            {
                if (await drop(id, target) is { } refusal) { LastInfo = refusal; return placed; }
            }
            catch (Exception ex) { LastInfo = "Insertion impossible : " + ex.Message; return placed; }
            placed++;
            notice ??= LastInsertNotice;
            // Juste apres la ligne posee ; index inconnu (ancien controleur) : juste apres la position demandee, comme avant.
            target = (LastInsertIndex ?? target) + 1;
        }
        // Recalee par les gardes du direct (ligne qui part, ecran, heure fixe imminente) : le bandeau dit ou elle est allee, et pourquoi.
        if (notice is not null) LastInfo = placed == 1 ? $"Élément ajouté, {notice}" : $"{placed} éléments ajoutés, à la suite : le premier {notice}";
        return placed;
    }

    /// <summary>
    /// Ouverture de la fenetre de voice tracking : (A, B) entre l'element selectionne et le suivant en attente, (A, null) apres
    /// l'element seul (pas de suivant lance sous la voix), (null, B) avant l'element seul (la prise demarre sans ecoute).
    /// </summary>
    public event Action<PlaylistItemViewModel?, PlaylistItemViewModel?>? VoiceTrackRequested;

    private PlaylistItemViewModel? NextQueuedAfter(PlaylistItemViewModel item)
    {
        int idx = Playlist.IndexOf(item);
        for (int i = idx + 1; i >= 0 && i < Playlist.Count; i++) if (Playlist[i].Status == ItemStatus.Queued) return Playlist[i];
        return null;
    }

    private bool CanOpenVoiceTrack() => SelectedItem is { Status: ItemStatus.Queued };
    private bool CanOpenVoiceTrackBetween() => SelectedItem is { Status: ItemStatus.Queued } s && NextQueuedAfter(s) is not null;

    /// <summary>Ctrl+T : entre l'element selectionne et le suivant en attente ; sans suivant en attente, apres l'element seul.</summary>
    [RelayCommand(CanExecute = nameof(CanOpenVoiceTrack))]
    private void OpenVoiceTrack()
    {
        if (SelectedItem is { } s) VoiceTrackRequested?.Invoke(s, NextQueuedAfter(s));
    }

    /// <summary>Voice track entre l'element selectionne (A) et le suivant en attente (B).</summary>
    [RelayCommand(CanExecute = nameof(CanOpenVoiceTrackBetween))]
    private void OpenVoiceTrackBetween()
    {
        if (SelectedItem is { } s && NextQueuedAfter(s) is { } next) VoiceTrackRequested?.Invoke(s, next);
    }

    /// <summary>Voice track avant l'element selectionne (B) : pas de precedent ecoute, la prise demarre seule, Espace lance B.</summary>
    [RelayCommand(CanExecute = nameof(CanOpenVoiceTrack))]
    private void OpenVoiceTrackBefore()
    {
        if (SelectedItem is { } s) VoiceTrackRequested?.Invoke(null, s);
    }

    /// <summary>Voice track apres l'element selectionne (A) : talk-over sur sa fin, aucun suivant lance, la prise s'arrete au STOP.</summary>
    [RelayCommand(CanExecute = nameof(CanOpenVoiceTrack))]
    private void OpenVoiceTrackAfter()
    {
        if (SelectedItem is { } s) VoiceTrackRequested?.Invoke(s, null);
    }

    /// <summary>
    /// « Voice track pendant… » (complement ADR-0014 du 2026-10-01) : une voix posee par-dessus l'element selectionne, en attente, baisse
    /// sous la voix ; rouvre la voix existante pour la deplacer, la regler ou la retirer.
    /// </summary>
    public event Action<PlaylistItemViewModel>? VoiceOverRequested;

    private bool CanOpenVoiceOver() => SelectedItem is { Status: ItemStatus.Queued, CanHostVoice: true };

    [RelayCommand(CanExecute = nameof(CanOpenVoiceOver))]
    private void OpenVoiceOver()
    {
        if (SelectedItem is { } s) VoiceOverRequested?.Invoke(s);
    }

    /// <summary>
    /// Voix posee (ou retiree : null) sur une ligne de la playlist : envoyee au controleur d'antenne, puis refletee sur la ligne affichee.
    /// <paramref name="localFile"/> : le fichier lisible sur ce poste (studio local). Retourne le refus, null si acceptee.
    /// </summary>
    public async Task<string?> ApplyLineOverlayAsync(long entryId, VoiceOverlayDto? overlay, string? localFile = null)
    {
        if (Air is not null)
        {
            string? refusal;
            try { refusal = await Air.SetOverlayAsync(entryId, overlay, localFile); }
            catch (Exception ex) { refusal = ex.Message; }
            if (refusal is not null) { LastInfo = (overlay is null ? "Voix non retirée : " : "Voix refusée : ") + refusal; return refusal; }
        }
        var item = Playlist.FirstOrDefault(p => p.Id == entryId);
        if (item is not null) item.Overlay = overlay;
        LastInfo = overlay is null ? "Voix retirée" + (item is null ? "" : " de " + item.ItemQuoted) : "Voix posée" + (item is null ? "" : " pendant " + item.ItemQuoted);
        return null;
    }

    /// <summary>
    /// Ancre d'insertion d'un voice track : la ligne apres laquelle il s'insere. A quand il y en a un ; sinon la ligne qui precede B
    /// (quel que soit son statut : elle n'est pas retouchee, le plan n'a pas de PreviousCues) ; 0 quand B est en tete de playlist.
    /// </summary>
    public long VoiceTrackAnchorId(PlaylistItemViewModel? previous, PlaylistItemViewModel? next)
    {
        if (previous is not null) return previous.Id;
        if (next is null) return 0;
        int i = Playlist.IndexOf(next);
        return i > 0 ? Playlist[i - 1].Id : 0;
    }

    /// <summary>Ouverture de l'editeur de mix : transition entre l'element selectionne (en attente ou a l'antenne) et le suivant en attente.</summary>
    public event Action<PlaylistItemViewModel, PlaylistItemViewModel>? MixEditorRequested;

    private bool CanOpenMixEditor() => SelectedItem is { Status: ItemStatus.Queued or ItemStatus.Playing } s && NextQueuedAfter(s) is not null;

    [RelayCommand(CanExecute = nameof(CanOpenMixEditor))]
    private void OpenMixEditor()
    {
        if (SelectedItem is { } s && NextQueuedAfter(s) is { } next) MixEditorRequested?.Invoke(s, next);
    }

    /// <summary>
    /// Marqueurs revises d'une ligne (editeur de mix, editeur de cue de la ligne) : envoyes au controleur d'antenne, puis refletes sur la ligne
    /// affichee. <paramref name="what"/> nomme le geste dans la phrase (« Transition », « Repères »).
    /// </summary>
    public Task<string?> ApplyLineCuesAsync(long entryId, CuePointsDto cues) => ApplyLineCuesAsync(entryId, cues, "Transition");

    public async Task<string?> ApplyLineCuesAsync(long entryId, CuePointsDto cues, string what)
    {
        bool plural = what.EndsWith('s');
        if (Air is not null)
        {
            string? refusal;
            try { refusal = await Air.SetCuesAsync(entryId, cues); }
            catch (Exception ex) { refusal = ex.Message; }
            if (refusal is not null) { LastInfo = $"{what} {(plural ? "refusés" : "refusée")} : {refusal}"; return refusal; }
        }
        var item = Playlist.FirstOrDefault(p => p.Id == entryId);
        if (item is not null)
        {
            item.Cues = cues;
            OnLineCuesChanged(item);
        }
        LastInfo = $"{what} {(plural ? "appliqués" : "appliquée")} à la playlist";
        return null;
    }

    /// <summary>
    /// Insere un voice track valide dans la playlist affichee : juste apres l'ancre <paramref name="anchorEntryId"/> (A, ou la ligne qui
    /// precede B), sinon juste avant <paramref name="nextEntryId"/> (B en tete de playlist). Copie d'affichage : la playlist reelle est
    /// celle du serveur / de la session.
    /// </summary>
    public PlaylistItemViewModel? InsertVoiceTrack(long anchorEntryId, long? nextEntryId, Radio.Automation.VoiceTracking.VoiceTrackPlanResult plan)
    {
        var anchor = Playlist.FirstOrDefault(p => p.Id == anchorEntryId);
        var next = nextEntryId is { } nid ? Playlist.FirstOrDefault(p => p.Id == nid) : null;
        if (anchor is null && next is null) { LastInfo = plan.HasPrevious ? "Voice track validé mais le précédent a quitté la playlist" : "Voice track validé mais le suivant a quitté la playlist"; return null; }
        // Titre seul, comme la fenetre de voice track (« Voice track — après « Houdini » », lot D) : les deux se lisent ensemble.
        string where = anchor is not null && plan.HasPrevious ? "après « " + anchor.Title + " »" : next is not null ? "avant « " + next.Title + " »" : "après « " + anchor!.Title + " »";
        if (Air is not null)
        {
            // Relie a un serveur : le voice track a ete enregistre et insere cote serveur, la playlist arrive par la liaison.
            LastInfo = plan.Warnings.Count > 0 ? "Voice track envoyé au serveur · " + string.Join(" · ", plan.Warnings) : "Voice track envoyé au serveur, inséré " + where;
            return null;
        }
        long id = Playlist.Count == 0 ? 1 : Playlist.Max(p => p.Id) + 1;
        var vt = new PlaylistItemViewModel(id, ItemType.Voicetrack, "Voice track", plan.VoiceTrack.Title, plan.VoiceTrack.FullLength, TimeSpan.Zero, TimeSpan.Zero, "Voicetrack")
        {
            Timing = ItemTiming.Normal,
            Status = ItemStatus.Queued,
        };
        int index = anchor is not null ? Playlist.IndexOf(anchor) + 1 : Playlist.IndexOf(next!);
        // Demonstration : la voix est liee a sa voisine, pas de recalage ; refusee la ou une insertion serait recalee, comme par le serveur
        // (complement ADR-0008 du 2026-11-16). L'exception remonte a la fenetre de voice track, qui le dit et reste ouverte.
        if (EditContext() is { } ctx && Radio.Automation.PlaylistEditRules.BoundInsertRefusal(EditEntries(), index, ctx) is { } refusal)
        {
            LastInfo = "Voice track non posé : " + refusal;
            throw new InvalidOperationException(refusal);
        }
        Playlist.Insert(index, vt);
        LastInfo = plan.Warnings.Count > 0 ? "Voice track inséré · " + string.Join(" · ", plan.Warnings) : "Voice track inséré " + where;
        return vt; // le backtiming est recalcule au prochain tick de l'horloge UI
    }

    /// <summary>Derniere information non bloquante (voice track insere, etc.), affichee en secondaire.</summary>
    [ObservableProperty] private string _lastInfo = "";

    /// <summary>Editeur de cue sur l'element de la ligne (ancien client Windows : marqueurs du media).</summary>
    public event Action<long>? CueEditorRequested;

    /// <summary>
    /// Editeur de cue sur les reperes de la ligne elle-meme : ils s'enregistrent sur la ligne (commande SetCues), la mediatheque
    /// seulement si l'operateur le demande. Branche par le nouveau poste ; sans abonne, <see cref="CueEditorRequested"/> garde l'ancien sens.
    /// </summary>
    public event Action<PlaylistItemViewModel>? LineCueEditorRequested;

    private bool CanOpenCueEditor() => SelectedItem is not null;

    [RelayCommand(CanExecute = nameof(CanOpenCueEditor))]
    private void OpenCueEditor()
    {
        if (SelectedItem is not { } s) return;
        if (LineCueEditorRequested is { } line) { line(s); return; }
        CueEditorRequested?.Invoke(s.MediaItemId ?? s.Id);
    }

    // ------------------------------------------------------------------ ajouter un element (Inser)

    /// <summary>Recherche dans la mediatheque (le serveur cherche, une page arrive) ; posee par la racine de composition.</summary>
    public Func<MediaQueryDto, CancellationToken, Task<MediaPageDto>>? MediaSearcher { get; set; }

    /// <summary>« Ajouter un élément… » : la recherche s'ouvre sur l'ecran Antenne, ancree sur la ligne choisie (null : en fin de playlist).</summary>
    public event Action<PlaylistItemViewModel?>? AddItemRequested;

    private bool CanOpenAddItem() => MayEditPlaylist;

    /// <summary>Inser, menu de la ligne, bouton « + » de la barre : chercher un element de la mediatheque et l'inserer apres la ligne choisie.</summary>
    [RelayCommand(CanExecute = nameof(CanOpenAddItem))]
    private void OpenAddItem()
    {
        if (AddItemRequested is not { } open) { LastInfo = "Ajouter un élément : disponible dans le nouveau poste d'antenne."; return; }
        open(SelectedItem);
    }

    /// <summary>
    /// Index d'insertion « après <paramref name="anchor"/> » :
    /// <list type="bullet">
    /// <item>sans ancre : en fin de playlist ;</item>
    /// <item>ancre retrouvee (meme ligne, ou la ligne de meme identifiant si la liaison a recree la liste) : juste apres elle, et apres tout
    /// l'ecran pub auquel elle appartient (un ecran ne se coupe jamais) ;</item>
    /// <item>ancre deja passee, ou qui a quitte la playlist : en suivant (debut de ce qui reste a venir).</item>
    /// </list>
    /// Jamais dans ce qui est deja passe ou a l'antenne.
    /// </summary>
    public int InsertIndexAfter(PlaylistItemViewModel? anchor)
    {
        int first = FirstQueuedIndex();
        int floor = first < 0 ? Playlist.Count : first;
        if (anchor is null) return Playlist.Count;
        int at = Playlist.IndexOf(anchor);
        if (at < 0) at = Playlist.ToList().FindIndex(p => p.Id == anchor.Id);
        if (at < 0) return floor;
        var line = Playlist[at];
        if (line.Status is not (ItemStatus.Queued or ItemStatus.Playing)) return floor;
        int index = at + 1;
        if (line.Screen is { Length: > 0 } screen)
            while (index < Playlist.Count && Playlist[index].Screen == screen) index++;
        return Math.Clamp(index, Math.Min(floor, Playlist.Count), Playlist.Count);
    }

    /// <summary>Issue d'une insertion : le refus (rien n'est insere), ou l'avis de recalage (« placé après … ») quand l'element n'est pas alle ou demande.</summary>
    public sealed record InsertOutcome(string? Refusal, string? Notice = null);

    /// <summary>
    /// Insere un element de la mediatheque apres <paramref name="anchor"/> (ou en fin) par l'insertion de la playlist. Gardes du direct
    /// (regle partagee) : l'index est recale, jamais refuse — apres la derniere ligne qui part, apres un ecran au lieu de le
    /// couper, apres une heure fixe tiree imminente. Le poste pre-juge sur ce qu'il affiche ; relie, le serveur (ou le studio local) rejuge sous
    /// le verrou et son avis l'emporte.
    /// </summary>
    public async Task<InsertOutcome> InsertMediaAfterAsync(long mediaItemId, PlaylistItemViewModel? anchor)
    {
        if (!MayEditPlaylist) return new(NoRight(Perm.AntennePlaylist));
        if (MediaDropHandler is not { } insert) return new("Insertion indisponible sur ce poste.");
        int index = InsertIndexAfter(anchor);
        string? notice = null;
        if (EditContext() is { } ctx)
        {
            var verdict = Radio.Automation.PlaylistEditRules.EvaluateInsert(EditEntries(), index, ctx);
            index = verdict.Index;
            notice = verdict.Moved;
        }
        try
        {
            if (await insert(mediaItemId, index) is { } refusal) return new(refusal);
            return new(null, Air?.LastNotice ?? notice);
        }
        catch (Exception ex) { return new("Insertion impossible : " + ex.Message); }
    }

    [RelayCommand]
    private void ApplySkin(string skin) => _skins.Apply(skin);

    [RelayCommand]
    private void CycleSkin()
    {
        var list = _skins.Skins;
        int i = list.ToList().IndexOf(_skins.Current);
        _skins.Apply(list[(i + 1) % list.Count]);
    }

    partial void OnSelectedItemChanged(PlaylistItemViewModel? value)
    {
        PlaySelectedNextCommand.NotifyCanExecuteChanged();
        PlaySelectedNowCommand.NotifyCanExecuteChanged();
        RecycleSelectedCommand.NotifyCanExecuteChanged();
        PflSelectedCommand.NotifyCanExecuteChanged();
        RemoveSelectedCommand.NotifyCanExecuteChanged();
        OpenCueEditorCommand.NotifyCanExecuteChanged();
        OpenVoiceTrackCommand.NotifyCanExecuteChanged();
        OpenVoiceTrackBetweenCommand.NotifyCanExecuteChanged();
        OpenVoiceTrackBeforeCommand.NotifyCanExecuteChanged();
        OpenVoiceTrackAfterCommand.NotifyCanExecuteChanged();
        OpenVoiceOverCommand.NotifyCanExecuteChanged();
        OpenMixEditorCommand.NotifyCanExecuteChanged();
        MoveSelectedUpCommand.NotifyCanExecuteChanged();
        MoveSelectedDownCommand.NotifyCanExecuteChanged();
        RefreshEditGuards();
    }

    partial void OnHasControlChanged(bool value)
    {
        PlayNextCommand.NotifyCanExecuteChanged();
        FadeCurrentCommand.NotifyCanExecuteChanged();
        StopAllCommand.NotifyCanExecuteChanged();
        PlayNextKeyCommand.NotifyCanExecuteChanged();
        FadeKeyCommand.NotifyCanExecuteChanged();
        StopKeyCommand.NotifyCanExecuteChanged();
        PlaySelectedNowKeyCommand.NotifyCanExecuteChanged();
        SetModeCommand.NotifyCanExecuteChanged();
        TriggerCartCommand.NotifyCanExecuteChanged();
        TriggerCartKeyCommand.NotifyCanExecuteChanged();
        PlaySelectedNowCommand.NotifyCanExecuteChanged();
        TogglePauseCommand.NotifyCanExecuteChanged();
        RefreshFaders();
        RefreshMic();
    }

    partial void OnCurrentChanged(PlaylistItemViewModel? value) => TogglePauseCommand.NotifyCanExecuteChanged();

    partial void OnPflTitleChanged(string? value)
    {
        PflSelectedCommand.NotifyCanExecuteChanged();
        // Fin de pre-ecoute (arret, fin de fichier, PFL d'une ligne de playlist) : plus aucun bouton PFL de deck n'est allume.
        if (value is null) foreach (var d in Decks) d.IsPflPlaying = false;
    }

    // ------------------------------------------------------------------
    // Messages moteur / alertes
    // ------------------------------------------------------------------

    public void Receive(AlertMessage message)
    {
        if (message.Active) { if (!ActiveAlerts.Contains(message.Label)) ActiveAlerts.Add(message.Label); }
        else ActiveAlerts.Remove(message.Label);
        OnPropertyChanged(nameof(HasAlerts));
    }

    public void Receive(ModeChangeRequest message)
    {
        if (SetModeCommand.CanExecute(message.Mode)) SetMode(message.Mode);
    }

    // ------------------------------------------------------------------
    // Horloge UI unique (25 Hz) : compteurs, backtiming, simulation jalon 1
    // ------------------------------------------------------------------

    private void OnTick(TimeSpan delta, DateTime now)
    {
        _now = now;
        ClockText = Fmt.TimeOfDay(now);
        DateText = now.ToString("dddd dd.MM.yyyy", System.Globalization.CultureInfo.GetCultureInfo("fr-FR"));
        foreach (var d in Decks) d.Now = now; // heure de fin projetee du deck a l'antenne
        if (IsPflPlaying && Pfl is { IsPlaying: false }) { PflTitle = null; OnPropertyChanged(nameof(IsPflPlaying)); }
        TickMic(delta);

        if (Air is not null)
        {
            // Relie a un serveur : l'etat de reference arrive par la liaison ; entre deux etats on lisse seulement les compteurs.
            if (!IsPaused)
            {
                foreach (var deck in Decks)
                {
                    if (deck.IsOnAir && deck.Item is not null && deck.Position < deck.Item.Duration) deck.Position += delta;
                    if (deck.IsOnAir) SyncIntro(deck);
                }
                if (Current is not null && Remaining > TimeSpan.Zero)
                {
                    Remaining = Remaining > delta ? Remaining - delta : TimeSpan.Zero;
                    Current.Remaining = Remaining;
                }
            }
            RecomputeBacktiming();
            return;
        }

        // Demonstration : niveaux synthetiques sur le deck a l'antenne (aucun son reel), plancher en pause.
        double t = now.TimeOfDay.TotalSeconds;
        if (IsPaused)
        {
            SetLevels(DeckViewModel.LevelFloorDb, DeckViewModel.LevelFloorDb, DeckViewModel.LevelFloorDb, DeckViewModel.LevelFloorDb);
            RecomputeBacktiming();
            return;
        }
        double rms = -18 + 5 * Math.Sin(t * 4.7) + 2 * Math.Sin(t * 13.1);
        SetLevels(rms + 8, rms + 7.5, rms, rms - 0.5);

        foreach (var deck in Decks)
        {
            if (!deck.IsOnAir || deck.Item is null) continue;
            deck.Position += delta;
            if (deck.State == DeckState.Fading && deck.Position >= deck.Item.Duration - TimeSpan.FromSeconds(3) + delta * 40)
                FinishDeck(deck);
            else if (deck.Position >= deck.Item.Duration)
                FinishDeck(deck);
        }

        var onAir = Decks.FirstOrDefault(d => d.State == DeckState.Playing) ?? Decks.FirstOrDefault(d => d.IsOnAir);
        if (onAir?.Item is not null)
        {
            Current = onAir.Item;
            Remaining = onAir.Remaining;
            onAir.Item.Remaining = onAir.Remaining;
            SyncIntro(onAir);
            // Segue automatique en AUTO : 3 s avant la fin (point de mix par defaut), le suivant demarre (l'automation n'est jamais verrouillee).
            if (Mode == PlayoutMode.Auto && onAir.State == DeckState.Playing && onAir.Remaining <= TimeSpan.FromSeconds(3) && HasControl)
                StartNext();
        }
        else if (Decks.All(d => !d.IsOnAir))
        {
            if (Current is not null) { Current = null; Remaining = TimeSpan.Zero; }
            // AUTO : jamais de blanc. Si rien n'est a l'antenne et qu'un deck est pret, il demarre.
            if (Mode == PlayoutMode.Auto && HasControl && Decks.FirstOrDefault(d => d.IsReady) is { } ready) StartDeck(ready);
        }

        RecomputeBacktiming();
    }

    /// <summary>Un seul player a l'antenne a la fois (regle de regie) : PLAY sur un deck est refuse tant que l'autre joue.</summary>
    private DeckViewModel? OtherDeckOnAir(DeckViewModel deck) => Decks.FirstOrDefault(d => !ReferenceEquals(d, deck) && d.IsOnAir);

    private void RefreshDeckExclusivity()
    {
        foreach (var d in Decks)
        {
            var other = OtherDeckOnAir(d);
            d.BlockedBy = other?.Name ?? "";
            d.IsBlocked = other is not null;
        }
    }

    // Boutons des decks : verrouilles en AUTO comme ceux de la barre (le deck desactive deja ses commandes ; ce garde couvre un appel direct).
    private void PlayDeck(DeckViewModel deck)
    {
        if (deck.Item is null || RefusedInAuto()) return;
        if (OtherDeckOnAir(deck) is { } other) { LastInfo = $"Deck {other.Name} à l'antenne : arrêtez-le (STOP ou FADE) avant de lancer le deck {deck.Name}"; return; }
        if (Air is not null) { long id = deck.Item.Id; Send(a => a.PlayNowAsync(id)); return; }
        StartDeck(deck);
    }
    // Relie a une antenne (serveur ou studio local) : STOP / FADE portent sur la ligne du deck, l'etat revient par la synchronisation.
    // En demonstration : le deck se libere localement.
    private void StopDeck(DeckViewModel deck)
    {
        if (RefusedInAuto()) return;
        if (Air is not null) { if (deck.Item is { } item) Send(a => a.StopEntryAsync(item.Id)); return; }
        FinishDeck(deck);
    }
    private void FadeDeck(DeckViewModel deck)
    {
        if (RefusedInAuto()) return;
        if (Air is not null) { if (deck.Item is { } item) Send(a => a.FadeEntryAsync(item.Id)); return; }
        if (deck.IsOnAir) deck.State = DeckState.Fading;
    }

    private void StartDeck(DeckViewModel deck)
    {
        if (deck.Item is null) return;
        deck.Position = TimeSpan.Zero;
        deck.State = DeckState.Playing;
        deck.Item.Status = ItemStatus.Playing;
        deck.Item.PlayedAt = _now;
        Offset = _now - deck.Item.ScheduledAt;
        Current = deck.Item;
        Remaining = deck.Item.Duration;
        LoadNextIntoFreeDeck();
    }

    private void FinishDeck(DeckViewModel deck)
    {
        if (deck.Item is not null && deck.Item.Status == ItemStatus.Playing) deck.Item.Status = ItemStatus.Played;
        deck.State = DeckState.Empty;
        deck.Item = null;
        deck.Position = TimeSpan.Zero;
        LoadNextIntoFreeDeck();
    }

    /// <summary>Charge le prochain element de la playlist dans le premier deck libre (pre-chargement).</summary>
    public void LoadNextIntoFreeDeck()
    {
        var loaded = Decks.Where(d => d.Item is not null).Select(d => d.Item!).ToHashSet();
        var next = Playlist.FirstOrDefault(p => p.Status == ItemStatus.Queued && !loaded.Contains(p));
        Next = Playlist.FirstOrDefault(p => p.Status == ItemStatus.Queued && !ReferenceEquals(p, Current) && (Current is null || p.Status != ItemStatus.Playing));
        if (next is null) return;
        var free = Decks.FirstOrDefault(d => d.State == DeckState.Empty);
        if (free is null) return;
        free.Item = next;
        free.Position = TimeSpan.Zero;
        free.State = next.Status == ItemStatus.Missing ? DeckState.Error : DeckState.Ready;
        Next = Decks.Where(d => d.IsReady).Select(d => d.Item).FirstOrDefault() ?? Next;
    }

    private int FirstQueuedIndex()
    {
        for (int i = 0; i < Playlist.Count; i++) if (Playlist[i].Status == ItemStatus.Queued) return i;
        return -1;
    }

    /// <summary>
    /// Backtiming : heure projetee de chaque element a venir, a partir de l'element en cours (reste jusqu'a son segue). Meme regle que le
    /// moteur et le generateur (complement ADR-0011 du 2026-09-29) : chaque ligne compte son temps d'antenne (<see cref="PlaylistItemViewModel.AirLength"/>),
    /// une heure fixe part a son heure (ce qui deborde est coupe), une heure souple jamais avant la sienne (<see cref="Radio.Automation.AirTime.NextStartAt(DateTime, TimeSpan, Radio.Automation.EntryTiming, DateTime?)"/>).
    /// </summary>
    public void RecomputeBacktiming()
    {
        DateTime t = Current is not null ? _now + Remaining : _now;
        int queued = 0;
        PlaylistItemViewModel? nextFixed = null;
        TimeSpan? balance = null;
        // Derniere ligne non passee (a l'antenne ou en attente) : c'est sous elle que s'ecrit la fin de l'heure quand un top la suit.
        PlaylistItemViewModel? last = Current is { Status: ItemStatus.Playing } ? Current : null;
        var summaries = new Dictionary<PlaylistItemViewModel, (string Text, bool Alert)>();
        foreach (var item in Playlist)
        {
            if (item.Status == ItemStatus.Played) { item.EndAt = null; continue; }
            if (item.Status == ItemStatus.Playing) { item.EndAt = ReferenceEquals(item, Current) ? _now + Remaining : null; last = item; continue; }
            queued++;
            var timing = item.Timing switch { ItemTiming.Hard => Radio.Automation.EntryTiming.Hard, ItemTiming.Soft => Radio.Automation.EntryTiming.Soft, _ => Radio.Automation.EntryTiming.Normal };
            DateTime? at = item.Timing == ItemTiming.Hard ? item.FixedAt ?? item.ScheduledAt : item.FixedAt;
            if (item.Timing == ItemTiming.Hard && nextFixed is null)
            {
                nextFixed = item;
                balance = t - at!.Value; // < 0 : trou avant l'heure fixe ; > 0 : l'element precedent sera coupe
            }
            if (IsTop(item) && last is not null) summaries[last] = HourEndSummary(t, item.ScheduledAt, at!.Value, GapFilledOnAir);
            var start = Radio.Automation.AirTime.NextStartAt(t, TimeSpan.Zero, timing, at);
            if (item.Timing != ItemTiming.Hard) item.ScheduledAt = start;
            t = start + item.AirLength;
            item.EndAt = t;
            last = item;
        }
        // Fin de playlist : l'heure suivante n'est pas encore chargee (elle arrive vers H:45) ; le top attendu est la fin de l'heure de log de
        // la derniere ligne (une heure se charge en entier). Rien sans heure de log, ni si la fin tombe a plus de 15 min du top (heure incomplete).
        if (last is not null && !summaries.ContainsKey(last) && !IsTop(last) && last.LogHourUtc is { } h)
        {
            var top = h.AddHours(1).ToLocalTime();
            if (top - t <= TimeSpan.FromMinutes(15)) summaries[last] = HourEndSummary(t, top, top, GapFilledOnAir);
        }
        foreach (var item in Playlist)
        {
            if (summaries.TryGetValue(item, out var s)) { item.HourEndText = s.Text; item.IsHourEndAlert = s.Alert; }
            else if (item.HourEndText is not null) { item.HourEndText = null; item.IsHourEndAlert = false; }
        }
        // Ecrans (contrat 1.5) : chaque suite de lignes d'un meme ecran est groupee sous un en-tete « ÉCRAN PUB H15 · 1:35 ».
        PlaylistItemViewModel.ApplyScreenHeaders(Playlist);
        // Heures de log (contrat 1.17) : un en-tete par heure, d'ou l'on retire l'heure entiere.
        if (PlaylistItemViewModel.ApplyHourHeaders(Playlist, StationTimeZone, _logChangedHours)) { RemoveHourCommand.NotifyCanExecuteChanged(); ReloadHourCommand.NotifyCanExecuteChanged(); }
        WatchLogHours();
        QueuedCount = queued;
        PlaylistEndText = queued == 0 && Current is null ? "—" : Fmt.TimeOfDay(t);
        NextFixedText = nextFixed is null ? "" : Fmt.TimeOfDay(nextFixed.ScheduledAt);
        HourBalance = balance is { } b ? TimeSpan.FromSeconds(Math.Round(b.TotalSeconds)) : null;
    }

    /// <summary>
    /// Le bouche-trou du serveur comble les trous avant un top (AUTO, antenne tenue par le serveur) ; faux en studio local et en
    /// demonstration : la ligne de synthese dit alors « trou avant le top ». Pose par la liaison.
    /// </summary>
    public bool ServerGapFill { get; set; }

    private bool GapFilledOnAir => ServerGapFill && Mode == PlayoutMode.Auto;

    /// <summary>Top horaire : une heure fixe a l'heure ronde (heure nominale, hors avance d'ancre).</summary>
    public static bool IsTop(PlaylistItemViewModel item) => item.Timing == ItemTiming.Hard && item.ScheduledAt.Minute == 0 && item.ScheduledAt.Second == 0;


    /// <summary>
    /// Ligne de synthese de fin d'heure (complement ADR-0011 du 2026-09-30) : « Fin de l'heure 01:59:54 · top 02:00:00 », plus « trou de 0:45
    /// comblé par le bouche-trou » (trou d'au moins 3 s, le seuil du moteur ; « avant le top » sans bouche-trou) ou « déborde de 0:12, coupé
    /// en fondu ». Alerte (ambre) hors de la fenetre du generateur : plus de 5 s de trou ou plus de 10 s de debordement.
    /// <paramref name="end"/> : fin projetee de la derniere ligne ; <paramref name="top"/> : heure nominale du top ; <paramref name="topStart"/> :
    /// son depart reel (avance d'ancre comprise).
    /// </summary>
    public static (string Text, bool Alert) HourEndSummary(DateTime end, DateTime top, DateTime topStart, bool gapFilled)
    {
        var diff = TimeSpan.FromSeconds(Math.Round((end - topStart).TotalSeconds));
        string head = $"Fin de l'heure {Fmt.TimeOfDay(end)} · top {Fmt.TimeOfDay(top)}";
        if (diff >= TimeSpan.FromSeconds(1)) return ($"{head} · déborde de {Fmt.Duration(diff)}, coupé en fondu", diff > TimeSpan.FromSeconds(10));
        if (-diff >= TimeSpan.FromSeconds(3))
            return ($"{head} · trou de {Fmt.Duration(-diff)} {(gapFilled ? "comblé par le bouche-trou" : "avant le top")}", -diff > TimeSpan.FromSeconds(5));
        return (head, false);
    }

    // ------------------------------------------------------------------
    // Mise a jour du poste (ADR-0037)
    // ------------------------------------------------------------------

    /// <summary>Version telechargee pendant la session : puce « MISE A JOUR PRETE » dans la bande d'etat ; appliquee au prochain lancement, jamais pendant l'antenne.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IsUpdateReady), nameof(UpdateReadyTooltip))]
    private string? _readyUpdateVersion;

    public bool IsUpdateReady => ReadyUpdateVersion is not null;
    public string UpdateReadyTooltip => $"Mise à jour {ReadyUpdateVersion} téléchargée : appliquée au prochain lancement du poste (jamais pendant l'antenne)";

    // ------------------------------------------------------------------
    // Console de studio (ADR-0038) : puce d'etat posee par la racine de composition depuis ConsoleService
    // ------------------------------------------------------------------

    /// <summary>Libelle de la puce CONSOLE (« CONSOLE OK », « CONSOLE PERDUE ») ; null = aucune console configuree, la puce n'existe pas.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(HasConsole), nameof(IsTechnicalOk), nameof(ServerChipText), nameof(ShowServerChip), nameof(TechnicalDetail))]
    private string? _consoleLabel;

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IsTechnicalOk), nameof(ServerChipText), nameof(ShowServerChip), nameof(TechnicalDetail))]
    private bool _consoleConnected;
    /// <summary>Infobulle de la puce : etat de la liaison et dernier evenement execute.</summary>
    [ObservableProperty] private string _consoleTooltip = "";

    public bool HasConsole => ConsoleLabel is not null;
}
