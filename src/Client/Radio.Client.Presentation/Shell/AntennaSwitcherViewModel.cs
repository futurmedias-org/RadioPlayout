using System.Collections.ObjectModel;
using System.Collections.Specialized;
using System.ComponentModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Settings;
using Radio.Contracts;

namespace Radio.Client.Presentation.Shell;

/// <summary>Ce que la racine donne a la coquille d'un poste relie pour changer d'antenne : la liste des stations du compte, et le geste qui rouvre.</summary>
/// <param name="SwitchTo">Rouvre sur cette station et ce mode ; rend le refus, ou null. Le poste reste sur l'antenne actuelle tant que la nouvelle n'est pas prete.</param>
/// <param name="SignOut">« Se déconnecter » (contrat 1.23) : rend l'antenne si ce poste la tient, termine la session sur le serveur, oublie ce que « Rester connecté » gardait et revient a
/// l'ecran de connexion ; null : pas de bouton.</param>
/// <param name="ReadStations">Relit la liste des stations du compte et leur hebergement (GET /api/stations, contrat 1.15) : l'etat des autres stations reste juste dans la barre
/// de titre ; null : la liste de la connexion seulement.</param>
public sealed record AntennaSwitchOptions(ObservableCollection<StationSummaryDto> Stations, Func<StationSummaryDto, bool, Task<string?>> SwitchTo, Func<Task>? SignOut = null,
    Func<CancellationToken, Task<IReadOnlyList<StationSummaryDto>>>? ReadStations = null);

/// <summary>
/// Une station de la barre de titre : un clic y passe, son point dit l'etat de son antenne (et l'infobulle l'ecrit), un glisser ou le menu la range. La meme ligne sert la
/// liste de Paramètres › Connexion au serveur (Monter, Descendre, Mettre en premier).
/// </summary>
public sealed partial class StationChip : ObservableObject
{
    public StationChip(StationSummaryDto station, bool isCurrent, IRelayCommand open)
    {
        _station = station;
        IsCurrent = isCurrent;
        Open = open;
        _indicator = StationIndicator.ForOther(station);
    }

    [ObservableProperty][NotifyPropertyChangedFor(nameof(Code), nameof(Name), nameof(Tip), nameof(AccessibleName))] private StationSummaryDto _station;
    public string Code => Station.Code;
    public string Name => Station.Name;
    public bool IsCurrent { get; }
    public IRelayCommand Open { get; }

    /// <summary>Etat d'antenne de la station (point, infobulle, nom accessible).</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IsOk), nameof(IsInfo), nameof(IsWarning), nameof(IsError), nameof(IsUnknown), nameof(IsHollow), nameof(StateLabel), nameof(Tip), nameof(AccessibleName))]
    private StationIndicator _indicator;

    public bool IsOk => Indicator.Severity == Severity.Ok;
    public bool IsInfo => Indicator.Severity == Severity.Info;
    public bool IsWarning => Indicator.Severity == Severity.Warning;
    public bool IsError => Indicator.Severity == Severity.Error;
    public bool IsUnknown => Indicator.Severity is null;
    public bool IsHollow => Indicator.Hollow;
    public string StateLabel => Indicator.Label;

    /// <summary>Rang dans l'ordre du poste (1 = la premiere) ; Paramètres l'ecrit devant le nom.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(PositionText))] private int _position;
    public string PositionText => Position.ToString(System.Globalization.CultureInfo.InvariantCulture);

    /// <summary>Mettre en premier, decaler d'un rang vers le debut ou vers la fin (gauche / droite dans la barre, monter / descendre dans Paramètres).</summary>
    public IRelayCommand MoveFirst { get; internal set; } = new RelayCommand(() => { }, () => false);
    public IRelayCommand MoveEarlier { get; internal set; } = new RelayCommand(() => { }, () => false);
    public IRelayCommand MoveLater { get; internal set; } = new RelayCommand(() => { }, () => false);
    /// <summary>Paramètres › Connexion au serveur, sur la liste de l'ordre des stations.</summary>
    public IRelayCommand? OpenOrderSettings { get; internal set; }

    public string Tip
    {
        get
        {
            string state = char.ToUpper(Indicator.Words[0], System.Globalization.CultureInfo.CurrentCulture) + Indicator.Words[1..];
            string head = IsCurrent ? $"{Station.Name} ({Station.Code}) : l'antenne ouverte sur ce poste" : $"Passer sur {Station.Name} ({Station.Code})";
            return $"{head}\n{state}\nGlisser pour changer l'ordre · clic droit : Mettre en premier";
        }
    }

    /// <summary>Nom lu par un lecteur d'ecran : la station et son etat (« ROCK, À L'ANTENNE »).</summary>
    public string AccessibleName => $"{Station.Code}, {Indicator.Label}{(IsCurrent ? ", ouverte sur ce poste" : "")}";
}

/// <summary>
/// Changer d'antenne sans repasser par l'ecran de connexion : les stations du compte et le mode du poste, dans la barre de titre. Changer de station en telecommande se fait en un clic :
/// rien ne change a l'antenne, ce poste regarde seulement ailleurs. Tout geste qui touche l'antenne se confirme et dit sa consequence : prendre l'antenne, la rendre, quitter une
/// station dont on tient l'antenne. Changer de station ouvre toujours en telecommande : aucune antenne n'est jamais prise sans l'avoir demande. Micro ouvert : refuse, rien n'est coupe en silence.
/// <para>
/// Ordre des stations (ADR-0022, complement du 2026-11-07) : celui de ce poste (<see cref="ClientConfig.StationOrder"/>), range a la souris dans la barre, par le menu d'une station ou
/// dans Paramètres ; enregistre tout de suite. La barre en montre <see cref="VisibleLimit"/> (la vue le calcule d'apres la place), la station ouverte toujours ; les autres sont
/// derriere « +N ».
/// </para>
/// </summary>
public sealed partial class AntennaSwitcherViewModel : ObservableObject, IDisposable
{
    /// <summary>Stations visibles tant que la vue n'a pas mesure la place ; ensuite, ce qui tient dans la barre.</summary>
    public const int MaxChips = 4;

    /// <summary>Relecture de l'etat des stations du compte (hebergement de leur antenne sur le serveur).</summary>
    public static readonly TimeSpan StationsRefresh = TimeSpan.FromSeconds(30);

    private readonly ShellViewModel _shell;
    private readonly StationSession _session;
    private readonly AntennaSwitchOptions _options;
    private readonly IUiClock _clock;
    private readonly ClientConfig? _config;
    private readonly Dictionary<string, StationChip> _byCode = new(StringComparer.OrdinalIgnoreCase);
    private readonly CancellationTokenSource _cts = new();
    private TimeSpan _sinceRefresh;
    private TimeSpan _sinceStations;
    private bool _reading;
    private bool _syncing;
    private bool _disposed;

    /// <param name="config">Reglages du poste : l'ordre des stations s'y lit et s'y enregistre ; null = l'ordre du serveur, rien d'enregistre.</param>
    public AntennaSwitcherViewModel(ShellViewModel shell, StationSession session, AntennaSwitchOptions options, IUiClock clock, ClientConfig? config = null)
    {
        _shell = shell;
        _session = session;
        _options = options;
        _clock = clock;
        _config = config;
        options.Stations.CollectionChanged += OnStationsChanged;
        clock.Tick += OnTick;
        session.Main.PropertyChanged += OnMainChanged;
        session.Main.ActiveAlerts.CollectionChanged += OnAlertsChanged;
        ApplyOrder();
        Rebuild();
        _isStudioLocal = session.HoldsAir();
    }

    /// <summary>Toutes les stations du compte, dans l'ordre de ce poste.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasChoice))] private IReadOnlyList<StationChip> _all = Array.Empty<StationChip>();
    /// <summary>Celles que la barre montre (la station ouverte toujours).</summary>
    [ObservableProperty] private IReadOnlyList<StationChip> _chips = Array.Empty<StationChip>();
    /// <summary>Celles qui ne tiennent pas dans la barre : derriere « +N ».</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasOverflow), nameof(OverflowLabel), nameof(OverflowTip))] private IReadOnlyList<StationChip> _overflow = Array.Empty<StationChip>();
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsRemote))] private bool _isStudioLocal;
    [ObservableProperty] private bool _isBusy;

    /// <summary>Nombre de stations que la barre peut montrer (au moins une : la station ouverte) ; pose par la vue d'apres la place.</summary>
    [ObservableProperty] private int _visibleLimit = MaxChips;

    partial void OnVisibleLimitChanged(int value) => SplitVisible();

    public bool IsRemote => !IsStudioLocal;
    /// <summary>Plusieurs stations sur ce compte : sinon il n'y a rien a choisir, la barre ne montre que le nom.</summary>
    public bool HasChoice => All.Count > 1;
    public bool HasOverflow => Overflow.Count > 0;
    /// <summary>« +3 » : les stations qui ne tiennent pas dans la barre.</summary>
    public string OverflowLabel => $"+{Overflow.Count}";
    public string OverflowTip => Overflow.Count == 1 ? "Une autre station : " + Overflow[0].Code : $"{Overflow.Count} autres stations : " + string.Join(", ", Overflow.Select(c => c.Code));
    /// <summary>Le studio local demande le droit antenne.studio sur cette station (meme regle que l'ecran de connexion) ; sans lui, le choix n'est pas propose.</summary>
    public bool CanChooseMode => _session.Can(Perm.AntenneStudio);

    public string RemoteTip => "Télécommande : le serveur joue l'antenne, ce poste la pilote";
    public string StudioTip => "Studio local : ce poste joue l'antenne sur sa carte son, le serveur attend en veille";

    private void OnStationsChanged(object? sender, NotifyCollectionChangedEventArgs e) => Rebuild();

    /// <summary>La liste donnee a l'ouverture suit deja l'ordre du poste (ecran de connexion) ; une liste venue d'ailleurs (tests, ancien appelant) y est remise.</summary>
    private void ApplyOrder()
    {
        if (_config is not { StationOrder.Count: > 0 } config) return;
        Sync(StationOrdering.Sort(_options.Stations, s => s.Code, config.StationOrder));
    }

    private void Rebuild()
    {
        if (_syncing) return;
        var list = new List<StationChip>(_options.Stations.Count);
        var present = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var s in _options.Stations)
        {
            if (!present.Add(s.Code)) continue;
            if (_byCode.TryGetValue(s.Code, out var chip)) chip.Station = s;
            else _byCode[s.Code] = chip = Create(s);
            list.Add(chip);
        }
        foreach (var gone in _byCode.Keys.Where(k => !present.Contains(k)).ToList()) _byCode.Remove(gone);
        for (int i = 0; i < list.Count; i++)
        {
            list[i].Position = i + 1;
            list[i].Indicator = list[i].IsCurrent ? StationIndicator.ForOpen(_session.Main) : StationIndicator.ForOther(list[i].Station);
        }
        All = list;
        SplitVisible();
        foreach (var c in list)
        {
            c.MoveFirst.NotifyCanExecuteChanged();
            c.MoveEarlier.NotifyCanExecuteChanged();
            c.MoveLater.NotifyCanExecuteChanged();
        }
    }

    private StationChip Create(StationSummaryDto s)
    {
        var chip = new StationChip(s, string.Equals(s.Code, _session.StationCode, StringComparison.OrdinalIgnoreCase), new AsyncRelayCommand(() => OpenAsync(s.Code)));
        chip.MoveFirst = new RelayCommand(() => MoveTo(chip, 0), () => IndexOf(chip) > 0);
        chip.MoveEarlier = new RelayCommand(() => MoveTo(chip, IndexOf(chip) - 1), () => IndexOf(chip) > 0);
        chip.MoveLater = new RelayCommand(() => MoveTo(chip, IndexOf(chip) + 1), () => IndexOf(chip) is >= 0 and var i && i < All.Count - 1);
        chip.OpenOrderSettings = OpenOrderSettingsCommand;
        return chip;
    }

    /// <summary>Repartit les stations entre la barre et « +N » : les premieres de l'ordre, la station ouverte toujours (a la derniere place visible si elle est plus loin).</summary>
    private void SplitVisible()
    {
        int limit = Math.Max(1, VisibleLimit);
        if (All.Count <= limit)
        {
            Chips = All;
            Overflow = Array.Empty<StationChip>();
            return;
        }
        var shown = All.Take(limit).ToList();
        if (All.FirstOrDefault(c => c.IsCurrent) is { } current && !shown.Contains(current)) shown[^1] = current;
        Chips = shown;
        Overflow = All.Where(c => !shown.Contains(c)).ToList();
    }

    private int IndexOf(StationChip chip)
    {
        for (int i = 0; i < All.Count; i++) if (ReferenceEquals(All[i], chip)) return i;
        return -1;
    }

    // ------------------------------------------------------------------ ordre des stations

    /// <summary>Range une station a ce rang (0 = la premiere) et enregistre l'ordre du poste. Faux si rien ne bouge.</summary>
    public bool MoveTo(StationChip chip, int index)
    {
        int from = IndexOfCode(chip.Code);
        if (from < 0) return false;
        index = Math.Clamp(index, 0, _options.Stations.Count - 1);
        if (index == from) return false;
        _options.Stations.Move(from, index);
        SaveOrder();
        return true;
    }

    /// <summary>Depot d'un glisser : la station tombe avant (ou apres) la station visee.</summary>
    public bool MoveBeside(StationChip chip, StationChip target, bool after)
    {
        if (ReferenceEquals(chip, target)) return false;
        int from = IndexOfCode(chip.Code), to = IndexOfCode(target.Code);
        if (from < 0 || to < 0) return false;
        if (after) to++;
        if (from < to) to--;
        return MoveTo(chip, to);
    }

    /// <summary>Le depot ne changerait rien (avant la station suivante, apres la precedente) : la vue n'affiche pas de repere.</summary>
    public bool WouldMove(StationChip chip, StationChip target, bool after)
    {
        if (ReferenceEquals(chip, target)) return false;
        int from = IndexOfCode(chip.Code), to = IndexOfCode(target.Code);
        if (from < 0 || to < 0) return false;
        if (after) to++;
        if (from < to) to--;
        return to != from;
    }

    private int IndexOfCode(string code)
    {
        for (int i = 0; i < _options.Stations.Count; i++)
            if (string.Equals(_options.Stations[i].Code, code, StringComparison.OrdinalIgnoreCase)) return i;
        return -1;
    }

    /// <summary>L'ordre affiche devient celui du poste (les stations absentes de ce compte gardent leur place) ; client.json est reecrit tout de suite.</summary>
    private void SaveOrder()
    {
        if (_config is not { } config) return;
        config.StationOrder = StationOrdering.Merge(All.Select(c => c.Code), config.StationOrder);
        try { config.Save(); }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            _shell.Toasts.Show("Ordre des stations non enregistré", Severity.Warning, $"Il vaut jusqu'à la fermeture du poste ; le fichier des réglages n'a pas pu être écrit ({ex.Message}).");
        }
    }

    /// <summary>Paramètres › Connexion au serveur : la liste de l'ordre des stations (monter, descendre, glisser).</summary>
    [RelayCommand]
    private void OpenOrderSettings()
    {
        _shell.Navigate("parametres");
        _shell.Settings.SelectedPage = PosteSettingsPage.Connection;
    }

    // ------------------------------------------------------------------ etat des stations

    private void OnMainChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(ViewModels.MainViewModel.IsSessionExpired) or nameof(ViewModels.MainViewModel.ServerConnected) or nameof(ViewModels.MainViewModel.AirHostingState)
            or nameof(ViewModels.MainViewModel.AirHostingReason) or nameof(ViewModels.MainViewModel.IsPaused) or nameof(ViewModels.MainViewModel.Current) or nameof(ViewModels.MainViewModel.Mode))
            RefreshOpen();
    }

    private void OnAlertsChanged(object? sender, NotifyCollectionChangedEventArgs e) => RefreshOpen();

    private void RefreshOpen()
    {
        if (All.FirstOrDefault(c => c.IsCurrent) is { } current) current.Indicator = StationIndicator.ForOpen(_session.Main);
    }

    private void OnTick(TimeSpan delta, DateTime now)
    {
        _sinceRefresh += delta;
        _sinceStations += delta;
        if (_sinceStations >= StationsRefresh)
        {
            _sinceStations = TimeSpan.Zero;
            _ = RefreshStationsAsync();
        }
        if (_sinceRefresh < TimeSpan.FromSeconds(1)) return;
        _sinceRefresh = TimeSpan.Zero;
        IsStudioLocal = _session.HoldsAir();
    }

    /// <summary>
    /// Relit la liste des stations du compte (etat de leur antenne, stations ajoutees ou retirees) et la remet dans l'ordre du poste. Rien sans relecture possible, session
    /// expiree, ou relecture deja en cours ; une erreur laisse la liste telle quelle (la liaison dit deja ce qui ne va pas).
    /// </summary>
    public async Task RefreshStationsAsync()
    {
        if (_reading || _disposed || _options.ReadStations is not { } read || _session.Main.IsSessionExpired) return;
        _reading = true;
        try
        {
            var fresh = await read(_cts.Token);
            if (_disposed || fresh.Count == 0) return;
            Sync(StationOrdering.Sort(fresh, s => s.Code, _config?.StationOrder));
        }
        catch (Exception) { }
        finally { _reading = false; }
    }

    /// <summary>Remet la liste partagee (ecran de connexion, barre) sur <paramref name="ordered"/> : en place quand les stations sont les memes, sinon en entier ; un seul recalcul.</summary>
    private void Sync(IReadOnlyList<StationSummaryDto> ordered)
    {
        var list = _options.Stations;
        _syncing = true;
        try
        {
            if (list.Select(s => s.Code).SequenceEqual(ordered.Select(s => s.Code), StringComparer.OrdinalIgnoreCase))
            {
                for (int i = 0; i < ordered.Count; i++) if (!Equals(list[i], ordered[i])) list[i] = ordered[i];
            }
            else
            {
                list.Clear();
                foreach (var s in ordered) list.Add(s);
            }
        }
        finally { _syncing = false; }
        Rebuild();
    }

    // ------------------------------------------------------------------ changer d'antenne

    /// <summary>Passer sur une autre station, toujours en telecommande.</summary>
    public Task OpenAsync(StationSummaryDto station) => OpenAsync(station.Code);

    private async Task OpenAsync(string code)
    {
        if (IsBusy || string.Equals(code, _session.StationCode, StringComparison.OrdinalIgnoreCase)) return;
        // La liste relue a pu remplacer l'enregistrement : la station telle qu'elle est maintenant.
        var station = _options.Stations.FirstOrDefault(s => string.Equals(s.Code, code, StringComparison.OrdinalIgnoreCase));
        if (station is null) { _shell.Toasts.Show("Cette station n'est plus dans la liste de ce compte", Severity.Warning); return; }
        if (!await MayLeaveAsync()) return;
        if (_session.HoldsAir())
        {
            bool go = await _shell.DialogService.ConfirmAsync($"Quitter l'antenne de {_session.StationCode} ?",
                $"Ce poste tient l'antenne de {_session.StationCode} en studio local. Le serveur la reprend, puis ce poste passe sur {station.Code} en télécommande.",
                $"Rendre l'antenne et passer sur {station.Code}", ConfirmSeverity.Destructive, "Rester à l'antenne");
            if (!go) return;
        }
        await SwitchAsync(station, studioLocal: false);
    }

    [RelayCommand]
    private async Task UseRemote()
    {
        if (IsBusy || !IsStudioLocal) return;
        if (!await MayLeaveAsync()) return;
        bool go = await _shell.DialogService.ConfirmAsync("Rendre l'antenne au serveur ?",
            $"Ce poste arrête de jouer {_session.StationCode} sur sa carte son. Le serveur reprend l'antenne à l'heure courante et ce poste passe en télécommande.",
            "Rendre l'antenne", ConfirmSeverity.Destructive, "Rester en studio local");
        if (go) await SwitchToCurrentAsync(studioLocal: false);
    }

    [RelayCommand]
    private async Task UseStudio()
    {
        if (IsBusy || IsStudioLocal) return;
        if (!CanChooseMode)
        {
            await _shell.DialogService.InfoAsync("Studio local indisponible", "Votre compte n'a pas le droit de prendre l'antenne en studio local : il reste en télécommande.");
            return;
        }
        if (!await MayLeaveAsync()) return;
        bool go = await _shell.DialogService.ConfirmAsync($"Prendre l'antenne de {_session.StationCode} sur ce poste ?",
            "Ce poste joue l'antenne sur sa carte son et le serveur passe en veille : ce qui sort de ce poste part à l'antenne. Vérifiez la sortie audio et le routage de la console.",
            "Passer en studio local", ConfirmSeverity.Normal, "Rester en télécommande");
        if (go) await SwitchToCurrentAsync(studioLocal: true);
    }

    /// <summary>« Se déconnecter » est propose : poste relie a un serveur.</summary>
    public bool CanSignOut => _options.SignOut is not null;

    public string SignOutTip => "Se déconnecter : la session se termine sur le serveur et ce poste revient à l'écran de connexion. Le serveur continue l'antenne";

    /// <summary>
    /// « Se déconnecter » (contrat 1.23, ADR-0016 complement du 2026-11-07). Comme quitter une station : micro ouvert refuse, modification en cours gardee ou abandonnee par son operateur. Ce
    /// poste tient l'antenne en studio local : la confirmation dit que le serveur la reprend, et c'est fait avant la fin de la session. Sinon, une confirmation simple : le serveur continue.
    /// </summary>
    [RelayCommand]
    private async Task SignOut()
    {
        if (IsBusy || _options.SignOut is not { } signOut) return;
        if (!await MayLeaveAsync(signingOut: true)) return;
        bool go = _session.HoldsAir()
            ? await _shell.DialogService.ConfirmAsync($"Rendre l'antenne de {_session.StationCode} et se déconnecter ?",
                $"Ce poste tient l'antenne de {_session.StationCode} en studio local. Le serveur la reprend à l'heure courante, puis la session se termine et ce poste revient à l'écran de connexion.",
                "Rendre l'antenne et se déconnecter", ConfirmSeverity.Destructive, "Rester à l'antenne")
            : await _shell.DialogService.ConfirmAsync("Se déconnecter ?",
                "Le serveur continue l'antenne. La session se termine sur le serveur et ce poste revient à l'écran de connexion : le mot de passe et le code seront redemandés.",
                "Se déconnecter", ConfirmSeverity.Normal, "Annuler");
        if (!go) return;
        IsBusy = true;
        try { await signOut(); }
        catch (Exception ex) { _shell.Toasts.Show("Déconnexion impossible", Severity.Warning, ex.Message); }
        finally { IsBusy = false; }
    }

    private Task SwitchToCurrentAsync(bool studioLocal)
    {
        var current = _options.Stations.FirstOrDefault(s => string.Equals(s.Code, _session.StationCode, StringComparison.OrdinalIgnoreCase));
        if (current is not null) return SwitchAsync(current, studioLocal);
        _shell.Toasts.Show("Cette station n'est plus dans la liste de ce compte", Severity.Warning);
        return Task.CompletedTask;
    }

    private async Task SwitchAsync(StationSummaryDto station, bool studioLocal)
    {
        IsBusy = true;
        try
        {
            string? refused = await _options.SwitchTo(station, studioLocal);
            if (refused is not null) _shell.Toasts.Show("Antenne inchangée", Severity.Warning, refused);
        }
        catch (Exception ex) { _shell.Toasts.Show("Antenne inchangée", Severity.Warning, ex.Message); }
        finally { IsBusy = false; }
    }

    /// <summary>Ce qui empeche de quitter cette session : le micro ouvert se ferme d'abord, une modification en cours se garde ou s'abandonne par son operateur.</summary>
    /// <param name="signingOut">« Se déconnecter » plutot que changer d'antenne : les phrases le disent, et le volet du code redemande n'empeche rien (se deconnecter ne demande pas de code).</param>
    private async Task<bool> MayLeaveAsync(bool signingOut = false)
    {
        string what = signingOut ? "vous déconnecter" : "changer d'antenne";
        // Les codes de secours ne se montrent qu'une fois, et une reconnexion en cours se ferait sur le client de cette session : elle se termine ou se remet d'abord.
        if (_shell.IsReconnecting && !(signingOut && _shell.Reconnection?.Step == ViewModels.ConnectStep.SessionCode))
        {
            _shell.Toasts.Show(signingOut ? "Toujours connecté" : "Antenne inchangée", Severity.Warning, $"Une reconnexion est ouverte : terminez-la ou remettez-la à plus tard avant de {what}.");
            return false;
        }
        if (_session.Main.IsMicOpen)
        {
            await _shell.DialogService.InfoAsync("Micro ouvert", $"Fermez le micro avant de {what} : le geste couperait ce qui part à l'antenne.");
            return false;
        }
        return !_shell.NeedsCloseConfirmation || await _shell.ConfirmCloseAsync();
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _cts.Cancel();
        _cts.Dispose();
        _options.Stations.CollectionChanged -= OnStationsChanged;
        _clock.Tick -= OnTick;
        _session.Main.PropertyChanged -= OnMainChanged;
        _session.Main.ActiveAlerts.CollectionChanged -= OnAlertsChanged;
    }
}
