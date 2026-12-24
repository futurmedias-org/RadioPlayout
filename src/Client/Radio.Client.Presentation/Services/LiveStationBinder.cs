using System.Text.Json;
using Radio.Automation;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Messaging;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using PlayoutMode = Radio.Client.Presentation.ViewModels.PlayoutMode;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Relie une session serveur a la fenetre d'antenne : chaque etat recu (WebSocket, reponse de commande, moteur local
/// en studio local) est projete sur MainViewModel sur le thread UI. Les lignes de playlist sont reconciliees par
/// identifiant (jamais recreees quand elles existent), l'element en cours et le suivant occupent les decks, les
/// evenements serveur (silence, incidents, encodeurs, sante) alimentent alertes et barre d'etat.
/// Sans dependance a un framework d'interface : le marshaling est injecte (<paramref name="post"/>), donc testable.
/// Session expiree (ADR-0016, complement du 2026-09-26) : des que l'ApiClient la declare, le sondage des encodeurs et de la sante s'arrete,
/// la session suspend son heartbeat (le WebSocket s'arrete de lui-meme), la bande d'etat ecrit SESSION EXPIREE et le bandeau propose
/// « Se reconnecter » ; tout repart a la reconnexion.
/// Antenne absente du serveur (contrat 1.15, ADR-0049 du serveur) : le suivi de l'hebergement (<see cref="Hosting"/>) pose l'etat sur la
/// fenetre (<see cref="MainViewModel.AirHostingState"/> : « ANTENNE ARRÊTÉE », jamais « SERVEUR PERDU » ni « BASE PERDUE »), vide la playlist et
/// les decks, arrete le sondage de l'antenne, puis rebranche tout des que l'antenne tourne.
/// </summary>
public sealed class LiveStationBinder : IDisposable
{
    private readonly MainViewModel _vm;
    private readonly HttpStationLink _link;
    private readonly ApiClient _api;
    private readonly ClientSession _session;
    private readonly StationSummaryDto _station;
    private AccountAccess _access;
    private string StationCode => _station.Code;

    /// <summary>Le serveur vient de dire que les droits du compte ont change (message « access », contrat 1.21).</summary>
    public event Action<AccountAccess>? AccessChanged;
    private readonly Action<Action> _post;
    private readonly Timer _poll;
    private readonly TimeSpan _pollInterval;
    private StationStateDto? _last;
    private DateTime _lastLocalApplyUtc;
    private volatile bool _disposed;
    /// <summary>L'antenne ne tourne pas sur le serveur (dernier etat publie par le suivi, thread UI).</summary>
    private bool _airNotHosted;
    private bool _hostingShown;
    private readonly bool _ownsHosting;

    /// <param name="pollInterval">Periode du sondage encodeurs + sante (5 s par defaut ; plus courte dans les tests).</param>
    /// <param name="hosting">Suivi de l'hebergement impose (tests : periodes courtes) ; sinon un suivi aux periodes du poste (5 s / 30 s), libere avec la liaison.</param>
    public LiveStationBinder(MainViewModel vm, HttpStationLink link, ClientSession session, StationSummaryDto station, UserDto user, IUiClock clock, Action<Action> post, TimeSpan? pollInterval = null,
        StationHostingMonitor? hosting = null)
    {
        _vm = vm;
        _link = link;
        _api = link.Api;
        _session = session;
        _station = station;
        _access = user.Access();
        _post = post;
        _pollInterval = pollInterval ?? TimeSpan.FromSeconds(5);
        vm.StationName = station.Name.ToUpperInvariant();
        vm.HasControl = false;
        vm.ControlDescription = "ANTENNE : connexion…";

        link.StateReceived += OnState;
        link.EventReceived += OnEvent;
        link.WebSocketChanged += _ => _post(RefreshLink);
        session.LinkChanged += _ => _post(RefreshLink);
        session.AirModeChanged += _ => _post(() => { RefreshControl(); if (_last is not null) Apply(_last); });
        session.Notice += n => _post(() => vm.LastInfo = n);
        _api.SessionExpired += OnSessionExpired;
        _api.SessionRestored += OnSessionRestored;
        clock.Tick += OnTick;
        _ownsHosting = hosting is null;
        Hosting = hosting ?? new StationHostingMonitor(_api, station.Code, link, session, station);
        Hosting.Changed += OnHostingChanged;
        Hosting.ReachabilityChanged += OnHostingReachability;
        _poll = new Timer(_ => _ = PollAsync(), null, _api.IsSessionExpired ? Timeout.InfiniteTimeSpan : TimeSpan.Zero, _pollInterval);
        // Etat de depart connu (liste des stations a la connexion) : publie tout de suite, avant le premier etat d'antenne.
        Hosting.Start();
    }

    /// <summary>
    /// Suivi de l'hebergement de l'antenne (contrat 1.15) : la racine de composition lui relaie la synchronisation « settings »
    /// (<see cref="StationHostingMonitor.CheckNow"/>).
    /// </summary>
    public StationHostingMonitor Hosting { get; }

    private void OnHostingChanged(StationHostingStatus status) => _post(() => ApplyHosting(status));

    private void OnHostingReachability(bool reachable) => _post(RefreshLink);

    /// <summary>
    /// Etat d'hebergement publie par le suivi (thread UI) : hors antenne, la fenetre le dit (puce, etat vide de l'ecran Antenne), plus rien ne
    /// joue a l'ecran et le sondage de l'antenne s'arrete ; de retour a l'antenne, le sondage repart tout de suite (le WebSocket et le
    /// heartbeat sont relances par le suivi).
    /// </summary>
    public void ApplyHosting(StationHostingStatus status)
    {
        if (_disposed) return;
        bool notHosted = !status.IsOnAir;
        bool was = _airNotHosted;
        bool first = !_hostingShown;
        _hostingShown = true;
        _airNotHosted = notHosted;
        _vm.AirHostingReason = notHosted ? status.Reason : null;
        _vm.AirHostingState = notHosted ? status.State : null;
        string station = _station.Code;
        if (notHosted)
        {
            // Rien ne tourne : playlist, decks et technique de l'antenne n'existent pas sur le serveur (ce n'est pas une panne).
            Apply(new StationStateDto(_station.Id, station, DateTime.UtcNow, _last?.Lock ?? AirLockDto.Free(_station.Id), _last?.Mode ?? 0, false,
                Array.Empty<PlaylistEntryDto>(), null, 0, 0, 0, Array.Empty<string>()));
            _vm.Encoders.Clear();
            _vm.SetAlert(AlertKind.EncoderDown, "ENCODEUR COUPÉ", false);
            _vm.SetAlert(AlertKind.Silence, "SILENCE", false);
            _vm.SetAlert(AlertKind.DatabaseLost, "BASE PERDUE", false);
            _vm.DatabaseConnected = true;
            _vm.LoggerAlert = null;
            ApplyProcessing(null);
            _vm.SetLevels(-200, -200, -200, -200);
            if (!was && !first)
                _vm.LastInfo = $"Antenne de {station} {StationHostingText.Words(status.State)} sur le serveur" + (string.IsNullOrWhiteSpace(status.Reason) ? "" : " : " + status.Reason);
        }
        else if (was)
        {
            try { _poll.Change(TimeSpan.Zero, _pollInterval); } catch (ObjectDisposedException) { }
            _vm.LastInfo = $"L'antenne de {station} tourne sur le serveur : ce poste s'y est branché.";
        }
        RefreshControl();
        RefreshLink();
    }

    /// <summary>
    /// Session expiree (thread de l'appel refuse) : on coupe tout de suite ce qui tourne en boucle (sondage, heartbeat), puis la fenetre
    /// l'ecrit sur son thread. En studio local, le poste continue de jouer et le bandeau le dit.
    /// </summary>
    private void OnSessionExpired()
    {
        if (_disposed) return;
        try { _poll.Change(Timeout.Infinite, Timeout.Infinite); } catch (ObjectDisposedException) { }
        _session.SuspendServerLink();
        _post(() =>
        {
            _vm.SessionExpiredWhileOnAir = _session.HoldsAir;
            _vm.IsSessionExpired = true;
            RefreshControl();
            _vm.LastInfo = _session.HoldsAir
                ? "Session expirée : ce poste continue de jouer l'antenne ; reconnectez-vous pour la rendre ou la reprendre au serveur."
                : "Session expirée : télécommande arrêtée, reconnectez-vous.";
        });
    }

    /// <summary>Reconnexion reussie : heartbeat et sondage repartent, la bande d'etat redevient normale.</summary>
    private void OnSessionRestored()
    {
        if (_disposed) return;
        _session.ResumeServerLink();
        try { _poll.Change(TimeSpan.Zero, _pollInterval); } catch (ObjectDisposedException) { }
        _post(() =>
        {
            _vm.IsSessionExpired = false;
            _vm.SessionExpiredWhileOnAir = false;
            RefreshControl();
            RefreshLink();
            _vm.LastInfo = "Session rouverte : télécommande reprise.";
        });
    }

    /// <summary>Applique un etat serveur (WebSocket ou reponse de commande) : toujours sur le thread UI.</summary>
    public void OnState(StationStateDto state) => _post(() => { if (!_session.HoldsAir) { _localSlots = null; Apply(state); } else _last = state; });

    /// <summary>Occupation des slots du moteur local (id de ligne par slot) ; null en telecommande : les decks se placent alors par role.</summary>
    private IReadOnlyList<long?>? _localSlots;

    private void OnTick(TimeSpan delta, DateTime now)
    {
        if (_session.HoldsAir && _session.LocalEngine is { } engine)
        {
            // Studio local : l'etat vient du moteur du poste, 4 fois par seconde (les compteurs restent lisses entre deux).
            if (now.ToUniversalTime() - _lastLocalApplyUtc >= TimeSpan.FromMilliseconds(250))
            {
                _lastLocalApplyUtc = now.ToUniversalTime();
                var snap = engine.Snapshot();
                _localSlots = snap.SlotEntries; // slot i = player i = deck i (carte son par player, ADR-0023)
                Apply(FromLocal(snap));
            }
            ApplyLocalLevels(now.ToUniversalTime());
        }
    }

    private StationStateDto FromLocal(AutomationSnapshot s)
    {
        var lockDto = _last?.Lock ?? AirLockDto.Free(_last?.StationId ?? 0);
        return new StationStateDto(_last?.StationId ?? 0, _link.StationCode, DateTime.UtcNow, lockDto, (int)s.Mode, false,
            s.Entries.Select(PlaylistDtoMapping.ToDto).ToList(), s.Current?.Id, (int)s.CurrentRemaining.TotalMilliseconds, (int)s.CurrentPosition.TotalMilliseconds,
            (int)s.OffsetFromSchedule.TotalMilliseconds, s.Conflicts.Select(c => c.Message).ToList(), _session.LocalEngine?.IsPaused ?? false);
    }

    /// <summary>Niveaux du bus antenne local (studio local), fournis par la racine de composition ; null en telecommande.</summary>
    public Func<Radio.Audio.Mixing.LevelSnapshot>? LocalLevels { get; set; }

    private DateTime _lastLocalLevelsUtc;

    private void ApplyLocalLevels(DateTime nowUtc)
    {
        if (LocalLevels is null || nowUtc - _lastLocalLevelsUtc < TimeSpan.FromMilliseconds(80)) return;
        _lastLocalLevelsUtc = nowUtc;
        var s = LocalLevels();
        _vm.SetLevels(s.PeakLeftDbfs, s.PeakRightDbfs, s.RmsLeftDbfs, s.RmsRightDbfs);
        _vm.RefreshFaders();
    }

    // ------------------------------------------------------------------ projection

    public void Apply(StationStateDto state)
    {
        _last = state;
        var vm = _vm;
        vm.Mode = (PlayoutMode)state.Mode;
        vm.Offset = TimeSpan.FromMilliseconds(state.OffsetMs);
        vm.ServerConnected = true;
        if (vm.IsPaused != state.IsPaused) vm.IsPaused = state.IsPaused;

        // Reconciliation des lignes par identifiant.
        var existing = vm.Playlist.ToDictionary(p => p.Id);
        var desired = new List<PlaylistItemViewModel>(state.Playlist.Count);
        foreach (var d in state.Playlist)
        {
            if (!existing.TryGetValue(d.Id, out var item) || !SameIdentity(item, d)) item = Create(d);
            if (Update(item, d)) _vm.OnLineCuesChanged(item);
            desired.Add(item);
        }
        Sync(vm.Playlist, desired);

        var current = state.CurrentEntryId is { } cid ? desired.FirstOrDefault(p => p.Id == cid) : null;
        if (current is not null && current.Status != ItemStatus.Playing) current.Status = ItemStatus.Playing;
        var next = NextAfter(desired, current);
        var remaining = TimeSpan.FromMilliseconds(Math.Max(0, state.CurrentRemainingMs));
        var position = TimeSpan.FromMilliseconds(Math.Max(0, state.CurrentPositionMs));

        vm.Current = current;
        vm.Remaining = current is null ? TimeSpan.Zero : remaining;
        if (current is not null) current.Remaining = remaining;
        vm.Next = next;
        PlaceDecks(current, next, position);

        if (vm.SelectedItem is not null && !desired.Contains(vm.SelectedItem)) vm.SelectedItem = null;
        RefreshControl();
        // Le bouche-trou avant un top n'existe que sur le serveur (en studio local, un trou reste un silence) : la ligne de fin d'heure le dit.
        vm.ServerGapFill = !(_session.AirMode == ClientAirMode.StudioLocal && _session.HoldsAir);
        vm.RecomputeBacktiming();
    }

    private void PlaceDecks(PlaylistItemViewModel? current, PlaylistItemViewModel? next, TimeSpan position)
    {
        var decks = _vm.Decks;
        // Studio local : le deck suit le slot du moteur (le player A sort sur sa carte, le player B sur la sienne).
        DeckViewModel? BySlot(PlaylistItemViewModel? item)
        {
            if (item is null || _localSlots is null) return null;
            int i = _localSlots.ToList().IndexOf(item.Id);
            return i >= 0 && i < decks.Count ? decks[i] : null;
        }
        var deckCurrent = current is null ? null : BySlot(current) ?? decks.FirstOrDefault(d => ReferenceEquals(d.Item, current)) ?? decks.FirstOrDefault(d => !ReferenceEquals(d.Item, next)) ?? decks[0];
        var deckNext = next is null ? null : BySlot(next) is { } bn && !ReferenceEquals(bn, deckCurrent) ? bn : decks.FirstOrDefault(d => ReferenceEquals(d.Item, next) && !ReferenceEquals(d, deckCurrent)) ?? decks.FirstOrDefault(d => !ReferenceEquals(d, deckCurrent)) ?? decks[1];
        foreach (var d in decks)
        {
            if (ReferenceEquals(d, deckCurrent) && current is not null) { d.Item = current; d.Position = position; d.State = DeckState.Playing; }
            else if (ReferenceEquals(d, deckNext) && next is not null) { d.Item = next; d.Position = TimeSpan.Zero; d.State = next.IsMissing ? DeckState.Error : DeckState.Ready; }
            else { d.Item = null; d.Position = TimeSpan.Zero; d.State = DeckState.Empty; }
        }
    }

    private static PlaylistItemViewModel? NextAfter(List<PlaylistItemViewModel> list, PlaylistItemViewModel? current)
    {
        int start = current is null ? 0 : list.IndexOf(current) + 1;
        for (int i = start; i < list.Count; i++) if (list[i].Status == ItemStatus.Queued) return list[i];
        return null;
    }

    private static bool SameIdentity(PlaylistItemViewModel item, PlaylistEntryDto d)
        => item.Title == d.Title && item.Artist == d.Artist && item.Type == ToType(d.Kind) && item.Duration == Duration(d);

    private static TimeSpan Duration(PlaylistEntryDto d)
    {
        int ms = d.Cues.CueOutMs is { } o && o > d.Cues.CueInMs ? o - d.Cues.CueInMs : d.DurationMs;
        return TimeSpan.FromMilliseconds(Math.Max(0, ms));
    }

    private static PlaylistItemViewModel Create(PlaylistEntryDto d)
    {
        var duration = Duration(d);
        var intro = d.Cues.IntroEndMs is { } i && i > d.Cues.CueInMs ? TimeSpan.FromMilliseconds(i - d.Cues.CueInMs) : TimeSpan.Zero;
        var outro = d.Cues.OutroStartMs is { } os ? duration - TimeSpan.FromMilliseconds(Math.Max(0, os - d.Cues.CueInMs)) : TimeSpan.Zero;
        if (outro < TimeSpan.Zero) outro = TimeSpan.Zero;
        return new PlaylistItemViewModel(d.Id, ToType(d.Kind), d.Artist, d.Title, duration, intro, outro, d.Note ?? "") { MediaItemId = d.MediaItemId, FilePath = d.FilePath, Cues = d.Cues, AirLength = AirLength(d), Overlay = d.Overlay };
    }

    /// <summary>Temps d'antenne de la ligne : la mesure du moteur et du generateur (AirTime), jamais un point de mix par defaut.</summary>
    public static TimeSpan AirLength(PlaylistEntryDto d) => TimeSpan.FromMilliseconds(AirTime.LineMs(d.Kind, d.FilePath, d.Cues, d.DurationMs));

    /// <summary>Heure de depart imposee (heure locale) : heure fixe moins l'avance d'ancre, heure souple telle quelle ; null = enchainee.</summary>
    public static DateTime? FixedAt(PlaylistEntryDto d) => (EntryTiming)d.Timing switch
    {
        EntryTiming.Hard when d.FixedTimeUtc is { } f => (f - TimeSpan.FromMilliseconds(CueRules.AnchorOffsetMs(d.Cues))).ToLocalTime(),
        EntryTiming.Soft when d.FixedTimeUtc is { } f => f.ToLocalTime(),
        _ => null,
    };

    /// <summary>Met la ligne a jour ; vrai quand ses reperes ont change (le deck qui la tient les relit : retouche d'un autre poste, voix posee).</summary>
    private static bool Update(PlaylistItemViewModel item, PlaylistEntryDto d)
    {
        var status = (EntryStatus)d.Status switch
        {
            EntryStatus.Playing => ItemStatus.Playing,
            EntryStatus.Played or EntryStatus.Skipped => ItemStatus.Played,
            EntryStatus.Error => ItemStatus.Missing,
            _ => ItemStatus.Queued,
        };
        if (item.Status != status) item.Status = status;
        var timing = (EntryTiming)d.Timing switch { EntryTiming.Hard => ItemTiming.Hard, EntryTiming.Soft => ItemTiming.Soft, _ => ItemTiming.Normal };
        if (item.Timing != timing) item.Timing = timing;
        bool cuesChanged = item.Cues is { } before && before != d.Cues;
        item.Cues = d.Cues;                // editeur de mix : le segue peut bouger sur une ligne deja affichee
        item.AirLength = AirLength(d);
        item.FixedAt = FixedAt(d);
        item.LogHourUtc = d.LogHourUtc; // heure de log d'origine : fin de l'heure sous sa derniere ligne
        if (item.Screen != d.Screen) item.Screen = d.Screen; // ecran (contrat 1.5) : lignes groupees sous un en-tete ; absent = pas de groupe
        if (item.Overlay != d.Overlay) item.Overlay = d.Overlay; // voix posee pendant la ligne (contrat 1.6) ; absent = pas de voix
        var played = d.StartedAtUtc?.ToLocalTime();
        if (item.PlayedAt != played) item.PlayedAt = played;
        var scheduled = (d.FixedTimeUtc ?? d.ScheduledAtUtc)?.ToLocalTime();
        if (scheduled is { } s && (timing == ItemTiming.Hard || item.Status != ItemStatus.Queued) && item.ScheduledAt != s) item.ScheduledAt = s;
        return cuesChanged;
    }

    /// <summary>Aligne la collection observable sur la liste voulue avec le minimum de mouvements (la selection et le defilement survivent).</summary>
    public static void Sync(System.Collections.ObjectModel.ObservableCollection<PlaylistItemViewModel> target, List<PlaylistItemViewModel> desired)
    {
        var wanted = new HashSet<PlaylistItemViewModel>(desired);
        for (int i = target.Count - 1; i >= 0; i--) if (!wanted.Contains(target[i])) target.RemoveAt(i);
        for (int i = 0; i < desired.Count; i++)
        {
            if (i < target.Count && ReferenceEquals(target[i], desired[i])) continue;
            int j = -1;
            for (int k = i + 1; k < target.Count; k++) if (ReferenceEquals(target[k], desired[i])) { j = k; break; }
            if (j >= 0) target.Move(j, i); else target.Insert(i, desired[i]);
        }
        while (target.Count > desired.Count) target.RemoveAt(target.Count - 1);
    }

    private static ItemType ToType(ItemKind k) => k switch
    {
        ItemKind.Jingle => ItemType.Jingle,
        ItemKind.Ad => ItemType.Ad,
        ItemKind.News => ItemType.News,
        ItemKind.Voicetrack => ItemType.Voicetrack,
        ItemKind.Bed => ItemType.Bed,
        ItemKind.Hook => ItemType.Hook,
        ItemKind.Stream => ItemType.Stream,
        ItemKind.Command => ItemType.Command,
        _ => ItemType.Music,
    };

    // ------------------------------------------------------------------ droits et lien

    /// <summary>Qui pilote : studio local = ce poste s'il tient le verrou ; sans aucun droit de conduite, lecture seule ; sinon telecommande du serveur, sauf si un autre studio tient l'antenne.</summary>
    public void RefreshControl()
    {
        var vm = _vm;
        bool pilot = _access.Can(Perm.AntennePiloter, StationCode), playlist = _access.Can(Perm.AntennePlaylist, StationCode), hours = _access.Can(Perm.AntenneHeures, StationCode);
        vm.MayPilot = pilot;
        vm.MayEditPlaylist = playlist;
        vm.MayManageHours = hours;
        bool host = pilot || playlist || hours;
        var lk = _last?.Lock;
        bool otherStudio = lk is not null && lk.HolderKind == LockHolderKind.Client && lk.IsHeldAt(DateTime.UtcNow) && lk.HolderId != _session.ClientId;
        if (_session.AirMode == ClientAirMode.StudioLocal && _session.HoldsAir)
        {
            vm.HasControl = true;
            vm.ControlDescription = "ANTENNE : CE POSTE (studio local)";
        }
        else if (_api.IsSessionExpired)
        {
            // Plus aucune commande ne peut partir : lecture seule jusqu'a la reconnexion.
            vm.HasControl = false;
            vm.ControlDescription = "ANTENNE : SERVEUR (session expirée, lecture seule)";
        }
        else if (_airNotHosted)
        {
            // Antenne absente du serveur : aucune commande n'a de destinataire.
            vm.HasControl = false;
            vm.ControlDescription = "ANTENNE : " + StationHostingText.Words(vm.AirHostingState).ToUpperInvariant() + " SUR LE SERVEUR";
        }
        else if (!host)
        {
            vm.HasControl = false;
            vm.ControlDescription = "ANTENNE : SERVEUR (lecture seule)";
        }
        else if (otherStudio)
        {
            vm.HasControl = false;
            vm.ControlDescription = $"ANTENNE : STUDIO « {lk!.HolderName} » (lecture seule)";
        }
        else
        {
            vm.HasControl = true;
            vm.ControlDescription = "ANTENNE : SERVEUR (télécommande)";
        }
        _vm.SetAlert(AlertKind.ControlLost, "ANTENNE PERDUE", _session.AirMode == ClientAirMode.StudioLocal && !_session.HoldsAir);
    }

    /// <summary>
    /// Droits de la session, sur le thread UI : message « access » du WebSocket, ou code du telephone accepte (contrat 1.23 : la reponse porte tous les droits du compte, que le WebSocket
    /// ne redit pas s'il s'est rouvert entre-temps). Les boutons suivent ; le son et la session ne bougent pas.
    /// </summary>
    public void ApplyAccess(AccountAccess access)
    {
        if (_disposed) return;
        _access = access;
        RefreshControl();
        AccessChanged?.Invoke(_access);
    }

    private void RefreshLink()
    {
        // Antenne absente du serveur : la session ne l'interroge plus ; c'est le suivi de l'hebergement qui sait si le serveur repond.
        bool up = _airNotHosted ? Hosting.IsReachable : _session.Link == LinkState.Connected || _link.IsWebSocketConnected;
        _vm.ServerConnected = up;
        // Session expiree : le serveur n'est pas perdu, on ne l'interroge plus ; la base garde son dernier etat connu.
        if (!up && !_api.IsSessionExpired) _vm.DatabaseConnected = false;
        // Serveur qui repond sans antenne : il a lu sa base pour le dire.
        else if (up && _airNotHosted) _vm.DatabaseConnected = true;
    }

    // ------------------------------------------------------------------ evenements serveur

    private void OnEvent(string type, JsonElement data) => _post(() =>
    {
        if (type == "access")
        {
            // Un poste a l'antenne continue : seuls les boutons changent, et le serveur refuse deja les commandes.
            if (data.Deserialize(PresentationEventsJson.Default.AccessChangedDto) is { } changed) ApplyAccess(new AccountAccess(changed.IsEnabled, changed.IsSuperAdmin, changed.Rules));
            return;
        }
        try
        {
            switch (type)
            {
                case "silence":
                    bool started = data.ValueKind == JsonValueKind.Object && data.TryGetProperty("started", out var s) && s.GetBoolean();
                    _vm.SetAlert(AlertKind.Silence, "SILENCE", started);
                    break;
                case "levels":
                    if (_session.HoldsAir) break; // en studio local les niveaux viennent du moteur du poste
                    var lv = data.Deserialize(PresentationEventsJson.Default.LevelsDto);
                    if (lv is not null)
                    {
                        // Le deck a l'antenne affiche la crete du player courant et le RMS du bus antenne.
                        _vm.SetLevels(lv.CurrentLeft, lv.CurrentRight, lv.RmsLeft, lv.RmsRight);
                        if (_vm.IsPaused != lv.IsPaused) _vm.IsPaused = lv.IsPaused;
                    }
                    break;
                case "incident":
                    var inc = data.Deserialize(PresentationEventsJson.Default.IncidentDto);
                    if (inc is not null)
                    {
                        _vm.LastInfo = $"{inc.AtUtc.ToLocalTime():HH:mm:ss} {inc.Kind} : {inc.Message}";
                        if (inc.Kind.Contains("fichier", StringComparison.OrdinalIgnoreCase) || inc.Kind.Contains("missing", StringComparison.OrdinalIgnoreCase)) _vm.SetAlert(AlertKind.MissingFile, "FICHIER MANQUANT", true);
                    }
                    break;
                case "encoder":
                    var enc = data.Deserialize(PresentationEventsJson.Default.EncoderStatusDto);
                    if (enc is not null) ApplyEncoders(new[] { enc }, merge: true);
                    break;
                case "health":
                    var health = data.Deserialize(PresentationEventsJson.Default.HealthReportDto);
                    if (health is not null) ApplyHealth(health);
                    break;
                case "stereotool":
                    var processing = data.Deserialize(PresentationEventsJson.Default.StereoToolStatusDto);
                    if (processing is not null) ApplyProcessing(processing);
                    break;
            }
        }
        catch (Exception ex) { _vm.LastInfo = "Événement serveur illisible : " + ex.Message; }
    });

    private async Task PollAsync()
    {
        // Antenne absente du serveur : ni encodeurs ni sante a lire (404) ; le sondage repart quand elle tourne.
        if (_disposed || _api.IsSessionExpired || !Hosting.IsHosted) return;
        try
        {
            var encoders = await _link.EncoderStatusAsync();
            var health = await _link.HealthAsync();
            _post(() => { ApplyEncoders(encoders, merge: false); ApplyHealth(health); });
        }
        catch (ApiException ex) when (ex.IsStationNotHosted) { Hosting.ReportNotHosted(ex.NotHostedReason); return; }
        catch (Exception) { _post(RefreshLink); return; }
        // Traitement Stereo Tool integre (contrat 1.7) : un serveur plus ancien n'a pas la route, on n'affiche alors rien.
        try
        {
            var processing = await _link.StereoToolStatusAsync();
            _post(() => ApplyProcessing(processing));
        }
        catch (ApiException ex) when (ex.Status == System.Net.HttpStatusCode.NotFound) { _post(() => ApplyProcessing(null)); }
        catch (Exception) { }
    }

    /// <summary>Etat du traitement : BYPASS, SECOURS BRUT et DÉMARRAGE passent la technique en ambre ; null ou desactive = rien.</summary>
    private void ApplyProcessing(StereoToolStatusDto? status)
    {
        _vm.ProcessingState = status?.State ?? ProcessingState.Off;
        _vm.ProcessingDetail = status is null ? null : status.Detail;
    }

    private void ApplyEncoders(IReadOnlyList<EncoderStatusDto> list, bool merge)
    {
        var vm = _vm;
        if (!merge)
        {
            for (int i = vm.Encoders.Count - 1; i >= 0; i--) if (list.All(e => e.Name != vm.Encoders[i].Name)) vm.Encoders.RemoveAt(i);
        }
        foreach (var e in list)
        {
            var row = vm.Encoders.FirstOrDefault(x => x.Name == e.Name);
            if (row is null) { row = new EncoderStatusViewModel(e.Name, e.Format); vm.Encoders.Add(row); }
            // Contrat 1.8 : un flux connecte mais BLOQUÉ (le serveur ne voit plus aucun octet partir) n'est pas un flux qui va bien.
            row.IsStalled = e.StalledSeconds is not null;
            row.IsConnected = e.State == EncoderState.Streaming && e.StalledSeconds is null;
        }
        vm.SetAlert(AlertKind.EncoderDown, "ENCODEUR COUPÉ", vm.Encoders.Any(x => !x.IsConnected));
    }

    private void ApplyHealth(HealthReportDto report)
    {
        var db = report.Checks.FirstOrDefault(c => c.Name.Contains("base", StringComparison.OrdinalIgnoreCase) || c.Name.Contains("database", StringComparison.OrdinalIgnoreCase) || c.Name.Contains("db", StringComparison.OrdinalIgnoreCase));
        _vm.DatabaseConnected = db is null ? report.Status != HealthStatus.Failed : db.Status != HealthStatus.Failed;
        _vm.SetAlert(AlertKind.DatabaseLost, "BASE PERDUE", !_vm.DatabaseConnected);
        // Logger d'antenne (complement ADR-0013 du 2026-10-08) : bloque ou arrete, il est ecrit dans la bande d'etat (LOGGER COUPÉ).
        var logger = report.Checks.FirstOrDefault(c => string.Equals(c.Name, "logger", StringComparison.OrdinalIgnoreCase));
        _vm.LoggerAlert = logger is { Status: not HealthStatus.Ok } ? logger.Message : null;
    }

    public void Dispose()
    {
        _disposed = true;
        Hosting.Changed -= OnHostingChanged;
        Hosting.ReachabilityChanged -= OnHostingReachability;
        if (_ownsHosting) Hosting.Dispose();
        _poll.Dispose();
        _link.StateReceived -= OnState;
        _link.EventReceived -= OnEvent;
        _api.SessionExpired -= OnSessionExpired;
        _api.SessionRestored -= OnSessionRestored;
    }
}
