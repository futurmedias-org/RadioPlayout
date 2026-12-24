using Radio.Automation.Remote;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Abstractions;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Desktop.Composition;

/// <summary>
/// Ouverture d'une antenne dans le nouveau poste : demonstration (<see cref="DemoStationFactory"/>) ou serveur (portage de
/// App.StartLive de l'ancien client Windows : telecommande ou studio local, liaison HTTP + WebSocket, LiveStationBinder, renouvellement du jeton,
/// cues localises, PFL, carts de la base). Le chemin serveur se verifie contre un vrai serveur (docs/ux/poste-avalonia.md).
/// </summary>
public sealed class StationLauncher
{
    private readonly ClientConfig _config;
    private readonly AudioHost _audio;
    private readonly IUiClock _clock;
    private readonly IUiDispatcher _ui;
    private readonly IDialogService _dialogs;
    private readonly string _dataDir;
    private readonly Action<string> _log;

    public StationLauncher(ClientConfig config, AudioHost audio, IUiClock clock, IUiDispatcher ui, IDialogService dialogs, string dataDir, Action<string> log)
    {
        _config = config;
        _audio = audio;
        _clock = clock;
        _ui = ui;
        _dialogs = dialogs;
        _dataDir = dataDir;
        _log = log;
    }

    public StationSession OpenDemo()
    {
        var files = DemoMedia.Files(_dataDir);
        var session = DemoStationFactory.Create(_clock, _dialogs, _audio.Station, _dataDir, files, DemoMediaStore.DurationReader(_audio.Decoders));
        // Micro reel du poste quand il y en a un : en demonstration aussi, la prise du voice track s'enregistre vraiment.
        session.Studio?.Dispose();
        session.Studio = _audio.Studio(_dataDir);
        _ = session.Cartwall.LoadAsync();
        return session;
    }

    /// <param name="clock">Horloge de cette session (fermee avec elle) ; null = celle du poste.</param>
    public StationSession OpenLive(ConnectionResult r, IUiClock? clock = null)
    {
        var uiClock = clock ?? _clock;
        var api = r.Api;
        var station = r.Station;
        var user = api.User ?? throw new InvalidOperationException("Session sans utilisateur");
        string clientId = ClientIdentity();
        var link = new HttpStationLink(api, station.Code);
        var mapping = r.Config.Mapping;
        Radio.Audio.Mixing.MixBus? air = null;
        IReadOnlyList<Radio.Audio.Mixing.MixBus>? playerBuses = null;
        if (r.StudioLocal)
        {
            air = _audio.AirBus("AIR", _config.Air);
            if (_config.AirB is { } airB) playerBuses = new[] { air, _audio.AirBus("AIR B", airB) };
        }
        string? ffmpegForHooks = Radio.Audio.Decoding.FfmpegDecoderFactory.Locate();
        var automation = new Radio.Automation.AutomationOptions(PlayerCount: playerBuses is null ? 3 : 2,
            HookRenderer: ffmpegForHooks is null ? null : new Radio.Audio.Rendering.FfmpegHookRenderer(ffmpegForHooks, Path.Combine(_dataDir, "hooks")));
        var options = new ClientSessionOptions(clientId, r.Config.ClientName, station.Id, Path.Combine(_dataDir, "cache"), Path.Combine(_dataDir, $"asrun-{station.Code}.jsonl"),
            r.Config.CacheBytes, PathMapping: mapping, Automation: automation);
        var clientSession = r.StudioLocal ? new ClientSession(link, options, _audio.Station.Engine, air!, null, null, playerBuses) : new ClientSession(link, options);

        var cartwall = new CartwallViewModel(_audio.Station.Cartwall, new ApiCartwallStore(api, station.Code, _dataDir), uiClock, _dialogs, station.Id, twoPanes: true);
        var main = new MainViewModel(uiClock, CommunityToolkit.Mvvm.Messaging.WeakReferenceMessenger.Default, _dialogs, new SingleSkinManager(), cartwall) { ServerEncrypted = api.IsEncrypted };
        var remote = new RemoteAirController(link);
        var local = new LocalAirController(clientSession);
        main.Air = new SessionAirController(clientSession, remote, local);
        // Micro a l'antenne : studio local seulement, sur le bus du player A (jamais le PFL). En telecommande, l'antenne est generee par le
        // serveur : le bouton MICRO est grise et dit que le micro passe par la console.
        var microphone = r.StudioLocal ? _audio.LiveMicrophone(air!) : null;
        main.Microphone = microphone;
        var media = new ApiMediaStore(api, station.Code);
        var binder = new LiveStationBinder(main, link, clientSession, station, user, uiClock, _ui.Post);
        remote.StateReturned += binder.OnState;
        var renewer = new TokenRenewer(api, _config, post: _ui.Post);
        renewer.Start();
        api.SessionExpired += () => _log($"Session expirée ({api.User?.Username})");
        api.SessionRestored += () => _log($"Session rouverte ({api.User?.Username})");
        api.CodeDue += () => _log($"Code du téléphone attendu ({api.User?.Username}) : gestes refusés jusqu'au code, l'antenne continue");
        api.CodeAccepted += () => _log($"Code du téléphone accepté ({api.User?.Username})");

        var localizer = new MediaLocalizer(api, mapping, Path.Combine(_dataDir, "cache"));
        var cues = new LocalizingCueStore(new ApiCueStore(api), localizer);
        async Task<string?> Resolve(PlaylistItemViewModel item)
        {
            if (item.MediaItemId is not { } id || string.IsNullOrEmpty(item.FilePath)) return null;
            try { return await localizer.EnsureAsync(id, item.FilePath); }
            catch (Exception ex) { _log($"Fichier {id} indisponible : {ex.Message}"); return null; }
        }
        local.EntryFactory = async id =>
        {
            var d = await media.DetailAsync(id);
            if (d is null || d.IsMissing) return null;
            string path;
            try { path = await localizer.EnsureAsync(id, d.FilePath); } catch (Exception) { return null; }
            return new Radio.Automation.PlaylistEntry { MediaItemId = id, Kind = d.Kind, Title = d.Title, Artist = d.Artist, FilePath = path, DurationMs = d.DurationMs, Cues = d.Cues, FadeOutMs = d.Cues.FadeOutMs ?? 3000, Note = "médiathèque" };
        };
        main.Pfl = new AuditionPflPlayer(_audio.Station.PflAudition, id => cues.GetAsync(id), Resolve);
        main.CueLoader = item => cues.GetAsync(item.MediaItemId ?? item.Id);
        main.ReloadDeckCues();
        // Studio local : une ligne engagee par le moteur du poste porte « PART » et ses gestes sont grises.
        main.CommittedProbe = local.IsCommitted;
        // Telecommande : le poste ne sait pas ce que le serveur a charge ; « PRÊT » seulement quand le studio local tient l'antenne.
        main.HoldsAirProbe = () => clientSession.HoldsAir;
        // En ASSIST, les heures fixes ne sont gardees que si l'automation qui tient l'antenne les tire : le moteur du poste le dit ; le serveur, non
        // (le contrat ne le porte pas) : le poste ne pre-juge alors rien et affiche la raison du serveur.
        main.AssistHardTimesProbe = () => clientSession.HoldsAir ? automation.HardTimesFireInAssist : null;
        var drop = new PlaylistInsertTarget(main, media);
        main.MediaDropHandler = (id, index) => drop.InsertAtAsync(id, index);
        cartwall.MediaResolver = async (id, ct) =>
        {
            var d = await media.DetailAsync(id, ct);
            if (d is null || d.IsMissing) return null;
            string? path = null;
            try { path = await localizer.EnsureAsync(id, d.FilePath); } catch (Exception) { }
            path ??= File.Exists(d.FilePath) ? d.FilePath : null;
            return path is null ? null : new CartMedia(d.Id, d.Title, d.Artist, d.Kind, d.DurationMs, d.Cues, d.FilePath, path);
        };
        // Le cartoucheur se prepare depuis le poste : la recherche passe par le serveur (milliers d'elements) ; son PUT demande le droit cartwall.modifier, pas un mode d'antenne.
        cartwall.MediaSearcher = media.PageAsync;
        // « Ajouter un élément… » de l'Antenne (Inser) : la meme recherche, l'insertion par MediaDropHandler.
        main.MediaSearcher = media.PageAsync;
        cartwall.CanPrepare = user.Access().Can(Perm.CartwallModifier, station.Code);

        var logStore = new ApiLogStore(api, station.Code);
        // « Charger une heure » (contrat 1.16) : les heures du jour lues au serveur, dites dans le fuseau de la station.
        main.LogHoursSource = (from, to, ct) => logStore.GetHoursAsync(station.Id, from, to, ct);
        // LOG modifie d'une heure chargee et « Recharger l'heure » (contrat 1.35) : puce et bouton de l'en-tete d'heure.
        main.ReloadHourSource = (hour, confirmed, token, ct) => logStore.ReloadLoadedHourAsync(station.Id, hour, confirmed, token, ct);
        main.ReloadsHours = () => logStore.EditsLoadedHours;
        if (TimeZoneInfo.TryFindSystemTimeZoneById(station.TimeZone, out var stationTz)) main.StationTimeZone = stationTz;
        var session = new StationSession(main, cartwall, cues, media, logStore, new ApiVoiceTrackStore(api, station.Code, user.Username),
            new ApiAircheckStore(api, station.Code), isDemo: false, station.Id, station.Code, user.Username, user.Access(), api.BaseAddress);
        session.Studio = _audio.Studio(_dataDir);
        session.HoldsAir = () => clientSession.HoldsAir;
        session.ReleaseAir = () => clientSession.ReleaseAirAsync();
        // Session expiree : l'ecran rouvre la session sur ce meme client, jeton neuf en place ; rien de ce qui joue ne se ferme.
        session.Reconnect = () => ConnectViewModel.ForReconnect(r.Config, api, keeper: r.Keeper);
        // Code du telephone redemande (contrat 1.23) : a l'echeance, ou des qu'un geste est refuse pour cette raison ; le meme volet, sans mot de passe. Fin de session sur le serveur.
        // Un serveur anterieur a 1.23 ne redemande jamais le code : ni volet, ni entree dans la palette.
        session.EnterCode = api.ServerHasSessions ? () => ConnectViewModel.ForSessionCode(r.Config, api, r.Keeper) : null;
        session.IsCodeDue = now => api.IsCodeDue || (api.SecondFactorDueUtc is { } due && now >= due);
        session.CodeDueUtc = () => api.SecondFactorDueUtc;
        session.CodeMinutes = () => api.SecondFactorMinutes;
        session.EndServerSession = () => api.LogoutAsync(r.Keeper?.RenewalToken);
        session.ServerInfo = ct => api.VersionAsync(ct);
        session.ServerTrigger = async key =>
        {
            try { await api.PostAsync($"/api/stations/{station.Code}/triggers/Rest/{Uri.EscapeDataString(key)}", null); return null; }
            catch (ApiException ex) { return ex.Message; }
        };
        // Synchronisation (contrat 1.14) : ce qui change ailleurs (administration, autre poste, ligne de commande, generation de la
        // nuit) recharge les ecrans concernes ; messages « sync » du WebSocket, GET S/sync toutes les 30 s tant qu'il est coupe.
        var sync = new StationSyncFeed(link);
        sync.Changed += domains =>
        {
            _ui.Post(() => session.Sync.Notify(domains));
            // LOG modifie ailleurs (autre poste, Programmation) : les en-tetes d'heure de l'Antenne relisent leur etat (puce « LOG MODIFIÉ »).
            if (domains.Contains(Radio.Contracts.SyncDomains.Log)) _ui.Post(() => _ = main.RefreshLogChangedAsync());
            // Station modifiee dans l'administration (activee, desactivee : domaine « settings ») : l'hebergement de l'antenne est relu tout de
            // suite (contrat 1.15) ; le poste se rebranche des qu'elle tourne.
            if (domains.Contains(Radio.Contracts.SyncDomains.Settings)) binder.Hosting.CheckNow();
        };
        session.Own(api);
        session.Own(link);
        session.Own(sync);
        session.Own(clientSession);
        session.Own(renewer);
        session.Own(binder);
        // Droits changes pendant la connexion (contrat 1.21) : les boutons suivent ; le son et la session ne bougent pas.
        binder.AccessChanged += session.UpdateAccess;
        // Code du telephone accepte (contrat 1.23) : la session retrouve tous les droits du compte, que porte la reponse. Le message « access » du WebSocket ne les redit pas si le
        // socket s'est rouvert entre l'echeance et le code (mise en veille, coupure) : sans cela, les boutons restaient gris apres le code.
        api.CodeAccepted += () => { if (api.User is { } account) _ui.Post(() => binder.ApplyAccess(account.Access())); };
        if (microphone is not null) session.Own(microphone);
        _ = cartwall.LoadAsync();
        link.StartWebSocket();
        sync.Start();
        _ = Task.Run(async () =>
        {
            try
            {
                await clientSession.StartAsync();
                if (r.StudioLocal)
                {
                    var result = await clientSession.TakeAirAsync();
                    if (!result.Granted) _ui.Post(() => main.LastInfo = "Studio local refusé : " + (result.Message ?? "antenne indisponible") + " — poste en télécommande.");
                }
            }
            // Antenne absente du serveur (contrat 1.15) : un etat de la station, deja ecrit par la liaison (puce, ecran Antenne), pas une panne.
            catch (ApiException ex) when (ex.IsStationNotHosted) { binder.Hosting.ReportNotHosted(ex.NotHostedReason); }
            catch (ApiException ex) { _log("Session : " + ex.Message); _ui.Post(() => main.LastInfo = "Antenne indisponible : " + ex.Message); }
            catch (Exception ex) { _log("Session : " + ex.Message); _ui.Post(() => main.LastInfo = "Serveur injoignable : " + ex.Message); }
        });
        return session;
    }

    private string ClientIdentity()
    {
        string file = Path.Combine(_dataDir, "client-id.txt");
        try
        {
            if (File.Exists(file)) { string id = File.ReadAllText(file).Trim(); if (id.Length > 0) return id; }
            string fresh = Environment.MachineName + "-" + Guid.NewGuid().ToString("N")[..8];
            File.WriteAllText(file, fresh);
            return fresh;
        }
        catch (Exception) { return Environment.MachineName; }
    }
}
