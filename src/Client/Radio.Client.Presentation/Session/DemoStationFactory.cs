using CommunityToolkit.Mvvm.Messaging;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Session;

/// <summary>
/// Antenne de demonstration, sans serveur : la meme logique que celle de l'ancien client Windows, station neutre « Radio Démo » (produit generique : aucune station reelle a l ecran) (« --demo », bouton « Mode démonstration »). Playlist et
/// encodeurs de <see cref="DesignData"/>, enchainement simule par <see cref="MainViewModel"/> (aucun son a l'antenne : les decks avancent
/// sur l'horloge de l'interface), formes d'onde du <see cref="DemoCueStore"/>, mediatheque <see cref="DemoMediaStore"/>, LOG
/// <see cref="DemoLogStore"/>. Le son reel passe par le moteur audio : pre-ecoute (PFL) et cartwall jouent les fichiers de demonstration
/// (<see cref="DemoMedia"/>).
/// </summary>
public static class DemoStationFactory
{
    public const string StationName = "Radio Démo";
    public const string StationCode = "DEMO";

    /// <param name="audio">Moteur audio du poste (bus PFL et CARTWALL).</param>
    /// <param name="dataDir">Dossier des donnees du poste (disposition du cartwall, voice tracks locaux).</param>
    /// <param name="demoFiles">Fichiers audio de demonstration (voir <see cref="DemoMedia.Files"/>), distribues sur la playlist et les carts.</param>
    /// <param name="role">Role du compte de demonstration (administrateur par defaut) : les tests des droits ouvrent le poste en animateur ou en observateur.</param>
    /// <param name="durationReader">Lecture de la duree d'un fichier ajoute a la mediatheque (decodeur du poste) ; null = en-tete WAV seulement.</param>
    public static StationSession Create(IUiClock clock, IDialogService dialogs, StationAudio audio, string dataDir, IReadOnlyList<string> demoFiles,
        Func<string, int?>? durationReader = null, ISkinManager? skins = null, IMessenger? messenger = null, UserRole? role = null, AccountAccess? access = null)
    {
        Directory.CreateDirectory(dataDir);
        var cartwallStore = new JsonFileCartwallStore(Path.Combine(dataDir, "demo"), _ => SampleCartwall.Layout(demoFiles));
        var cartwall = new CartwallViewModel(audio.Cartwall, cartwallStore, clock, dialogs, stationId: 1, twoPanes: true);
        var main = new MainViewModel(clock, messenger ?? WeakReferenceMessenger.Default, dialogs, skins ?? new SingleSkinManager(), cartwall);
        SampleStation.Populate(main);
        main.ControlDescription = "ANTENNE : CE POSTE (démonstration, sans serveur)";
        // Micro a l'antenne simule (aucun son a l'antenne en demonstration) : MICRO et PAUSE en LIVE se comportent comme en studio local.
        main.Microphone = new SimulatedLiveMicrophone();
        // Etat technique de demonstration : le traitement Stereo Tool integre est en service, la contribution est BLOQUÉE (flux connecte qui
        // n'avance plus) — les puces de la bande d'etat montrent leurs deux visages.
        main.ProcessingState = ProcessingState.Processed;
        main.ProcessingDetail = "Stereo Tool traite le signal des sorties « traité » (démonstration)";

        var cueStore = new DemoCueStore();
        int i = 0;
        foreach (var item in main.Playlist) cueStore.Register(item, demoFiles.Count > 0 ? demoFiles[i++ % demoFiles.Count] : null);
        var media = new DemoMediaStore(demoFiles, durationReader);

        async Task<string?> Resolve(PlaylistItemViewModel item)
        {
            string? path = (await cueStore.GetAsync(item.Id))?.FilePath;
            if (string.IsNullOrEmpty(path) && !string.IsNullOrEmpty(item.FilePath) && File.Exists(item.FilePath)) path = item.FilePath;
            return string.IsNullOrEmpty(path) ? null : path;
        }

        // PFL de la playlist et des decks : bus casque, fichier resolu par le magasin de cues ; formes d'onde et marqueurs des decks.
        main.Pfl = new AuditionPflPlayer(audio.PflAudition, id => cueStore.GetAsync(id), Resolve);
        main.CueLoader = item => cueStore.GetAsync(item.MediaItemId ?? item.Id);
        main.ReloadDeckCues();
        // Glisser-deposer depuis la mediatheque : insertion locale (demonstration) a la position visee.
        var dropTarget = new PlaylistInsertTarget(main, media);
        main.MediaDropHandler = (id, index) => dropTarget.InsertAtAsync(id, index);
        // Carts issus de la mediatheque : fiche et fichier local (en demonstration, le fichier de demonstration de la fiche).
        cartwall.MediaResolver = async (id, ct) =>
        {
            var d = await media.DetailAsync(id, ct);
            if (d is null || d.IsMissing || !File.Exists(d.FilePath)) return null;
            return new CartMedia(d.Id, d.Title, d.Artist, d.Kind, d.DurationMs, d.Cues, d.FilePath, d.FilePath);
        };
        cartwall.MediaSearcher = media.PageAsync;
        // « Ajouter un élément… » de l'Antenne (Inser) : la meme recherche.
        main.MediaSearcher = media.PageAsync;

        var users = new DemoUserAdminStore();
        // LOG de demonstration : un element insere depuis la mediatheque est bien celui choisi (titre, duree, fichier).
        // Voix preparees a l'avance (contrat 1.13) : les voix deja enregistrees de la demonstration s'ecoutent (un son de demonstration), une voix
        // deposee par le magasin local remplit l'emplacement avec son fichier, sa duree et son auteur.
        var voiceTracks = new LocalVoiceTrackStore(dataDir);
        var account = role is { } r ? new UserDto(0, RoleAccount(r), RoleAccount(r), r, true, Array.Empty<string>(), null) : users.CurrentUser;
        var rights = access ?? account.Access();
        cartwall.CanPrepare = rights.CanAnywhere(Perm.CartwallModifier);
        // Gardes de l'edition en direct : la demonstration tire les heures fixes en ASSIST, comme le moteur par defaut.
        main.AssistHardTimesProbe = () => new Radio.Automation.AutomationOptions().HardTimesFireInAssist;
        main.MayPilot = rights.Can(Perm.AntennePiloter, StationCode);
        main.MayEditPlaylist = rights.Can(Perm.AntennePlaylist, StationCode);
        main.MayManageHours = rights.Can(Perm.AntenneHeures, StationCode);
        var log = new DemoLogStore
        {
            MediaLookup = (id, ct) => media.DetailAsync(id, ct),
            VoiceFilePath = demoFiles.FirstOrDefault(f => Path.GetFileName(f).Contains("Tapis", StringComparison.OrdinalIgnoreCase)) ?? demoFiles.FirstOrDefault(),
            CurrentUser = account.Username,
            VoiceLookup = id => voiceTracks.ReadAll().LastOrDefault(e => e.Id == id) is { } j
                ? new VoiceTrackDto(j.Id, j.FilePath, j.DurationMs, j.VoiceTrackCues, j.CommittedAtUtc, account.Username, $"VT du {TimeZoneInfo.ConvertTimeFromUtc(j.CommittedAtUtc, TimeZoneInfo.Local):dd/MM HH:mm}")
                : null,
        };
        var session = new StationSession(main, cartwall, cueStore, media, log, voiceTracks, new DemoAircheckStore(stationCode: StationCode),
            isDemo: true, stationId: 1, stationCode: StationCode, userName: account.Username, access: rights, apiBase: null);
        // Mediatheque de demonstration : marqueurs et pre-ecoute par identifiant de media (les lignes de la playlist n'en sont pas).
        var mediaCues = new DemoMediaCueStore(media);
        session.MediaCues = mediaCues;
        session.MediaPfl = new AuditionPflPlayer(audio.PflAudition, id => mediaCues.GetAsync(id),
            item => Task.FromResult<string?>(!string.IsNullOrEmpty(item.FilePath) && File.Exists(item.FilePath) ? item.FilePath : null));
        // Editeurs : pre-ecoute et ecoute des transitions sur le bus PFL ; prises simulees tant que la racine de composition ne branche pas de micro.
        session.Studio = StationStudio.For(audio, dataDir);
        return session;
    }

    /// <summary>Compte de demonstration d'un ancien role (tests des droits) : ses droits sont ceux de ce role, comme apres la migration.</summary>
    private static string RoleAccount(UserRole role) => role switch { UserRole.Host => "julie", UserRole.Observer => "visiteur", UserRole.Programmer => "marc", _ => "admin" };
}
