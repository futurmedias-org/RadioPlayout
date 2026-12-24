using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Session;

/// <summary>
/// Une antenne ouverte dans le poste, quelle qu'en soit la source (demonstration ou serveur) : le ViewModel d'antenne, le cartwall, les
/// magasins (cues, mediatheque, log, voice tracks, piges) et qui est connecte. La coquille et les ecrans ne lisent que cet objet ; la
/// racine de composition le construit (<see cref="DemoStationFactory"/>, ou la liaison serveur) et le libere a la fermeture.
/// </summary>
public sealed class StationSession : IAsyncDisposable
{
    private readonly List<IAsyncDisposable> _owned = new();
    private readonly List<IDisposable> _ownedSync = new();

    public StationSession(MainViewModel main, CartwallViewModel cartwall, ICueStore cues, IMediaStore media, ILogStore log, IVoiceTrackStore voiceTracks, IAircheckStore airchecks,
        bool isDemo, int stationId, string stationCode, string userName, AccountAccess access, Uri? apiBase)
    {
        Main = main;
        Cartwall = cartwall;
        Cues = cues;
        Media = media;
        Log = log;
        VoiceTracks = voiceTracks;
        Airchecks = airchecks;
        IsDemo = isDemo;
        StationId = stationId;
        StationCode = stationCode;
        UserName = userName;
        Access = access;
        ApiBase = apiBase;
    }

    public MainViewModel Main { get; }
    public CartwallViewModel Cartwall { get; }
    /// <summary>Marqueurs des lignes de la playlist (cle : <c>MediaItemId ?? Id</c> de la ligne).</summary>
    public ICueStore Cues { get; }

    private ICueStore? _mediaCues;
    /// <summary>
    /// Marqueurs indexes par identifiant de media (editeur de cue ouvert depuis la mediatheque). Relie a un serveur : le meme magasin que
    /// <see cref="Cues"/> ; en demonstration, un magasin a part (les lignes de la playlist n'y sont pas des medias).
    /// </summary>
    public ICueStore MediaCues { get => _mediaCues ?? Cues; set => _mediaCues = value; }

    private Services.IPflPlayer? _mediaPfl;
    /// <summary>Pre-ecoute des lignes de la mediatheque (fichier du media) ; par defaut celle de la playlist.</summary>
    public Services.IPflPlayer? MediaPfl { get => _mediaPfl ?? Main.Pfl; set => _mediaPfl = value; }

    /// <summary>Outils d'ecoute et de prise des editeurs (cue, mix, voice track) ; null = editeurs sans son (tests de ViewModels).</summary>
    public StationStudio? Studio { get; set; }

    /// <summary>Volumes d'ecoute (cue, mix, PFL) vus des ecrans ; poses par la coquille, qui connait la configuration du poste. Null = ViewModels testes seuls.</summary>
    public ListenVolumesViewModel? Listening { get; set; }
    public IMediaStore Media { get; }
    public ILogStore Log { get; }
    public IVoiceTrackStore VoiceTracks { get; }
    public IAircheckStore Airchecks { get; }

    /// <summary>
    /// Domaines modifies ailleurs (contrat 1.14), sur le fil de l'interface : la racine de composition y relaie le flux de synchronisation du
    /// poste relie ; rien en demonstration.
    /// </summary>
    public Services.StationSync Sync { get; } = new();

    /// <summary>Antenne simulee sur ce poste, sans serveur (« Mode démonstration », toujours ecrit dans la coquille).</summary>
    public bool IsDemo { get; }
    public int StationId { get; }
    public string StationCode { get; }
    public string UserName { get; }

    /// <summary>Droits du compte connecte (contrat 1.21, ADR-0059 du serveur), tenus a jour par le message « access » du WebSocket. Ils reglent les boutons ; le serveur reste seul juge.</summary>
    public AccountAccess Access { get; private set; }

    /// <summary>Les droits du compte viennent de changer (sur le fil de l'interface). Le poste continue, y compris a l'antenne.</summary>
    public event Action? AccessChanged;

    public void UpdateAccess(AccountAccess access)
    {
        if (access.Fingerprint == Access.Fingerprint) return;
        Access = access;
        AccessChanged?.Invoke();
    }

    /// <summary>Le compte a ce droit : sur cette station, ou pour tout le serveur s'il s'agit d'un droit de tout le serveur.</summary>
    public bool Can(string permission) => PermissionCatalog.Find(permission)?.Scope == PermissionScope.Server ? Access.Can(permission) : Access.Can(permission, StationCode);

    /// <summary>Adresse de l'API du serveur (null en demonstration) : Administration ouvre {ApiBase}/admin/.</summary>
    public Uri? ApiBase { get; }

    /// <summary>Ce poste tient l'antenne en studio local (la sortie antenne ne se change pas a chaud) ; faux en demonstration et en telecommande.</summary>
    public Func<bool> HoldsAir { get; set; } = () => false;

    /// <summary>Rend l'antenne au serveur (fondu local, verrou libere) ; null en demonstration. Fermer la session sans cet appel laisserait le bail expirer : plusieurs secondes de blanc.</summary>
    public Func<Task>? ReleaseAir { get; set; }

    /// <summary>Ecran de reconnexion sur le client de cette antenne (session expiree, ADR-0016) : la session et l'audio continuent pendant ce temps ; null en demonstration.</summary>
    public Func<ConnectViewModel>? Reconnect { get; set; }

    /// <summary>Ecran du code du telephone redemande sur cette session (contrat 1.23) : meme volet que la reconnexion, l'antenne continue ; null en demonstration.</summary>
    public Func<ConnectViewModel>? EnterCode { get; set; }

    /// <summary>Le code du telephone est du maintenant (echeance passee, ou geste refuse pour cette raison) ; null en demonstration et face a un serveur sans sessions.</summary>
    public Func<DateTime, bool>? IsCodeDue { get; set; }

    /// <summary>Echeance du code (UTC), pour prevenir un peu avant ; null quand rien n'est redemande.</summary>
    public Func<DateTime?>? CodeDueUtc { get; set; }

    /// <summary>Intervalle du code redemande, en minutes, pour le dire ; null s'il est inconnu.</summary>
    public Func<int?>? CodeMinutes { get; set; }

    /// <summary>« Se déconnecter » : termine la session sur le serveur (contrat 1.23), avant que le client ne soit libere ; null en demonstration.</summary>
    public Func<Task>? EndServerSession { get; set; }

    /// <summary>Version du serveur relie (« À propos ») ; null en demonstration.</summary>
    public Func<CancellationToken, Task<ServerInfoDto>>? ServerInfo { get; set; }

    /// <summary>Declencheur REST d'une regle de console (« fader-3 ») sur le serveur relie ; null en demonstration. Rend null ou le refus.</summary>
    public Func<string, Task<string?>>? ServerTrigger { get; set; }

    /// <summary>Le compte a de quoi faire dans l'administration web : son entree est active.</summary>
    public bool CanOpenAdmin => Perm.OpensAdministration(Access);
    public bool CanEditMedia => Can(Perm.MediathequeModifier);

    /// <summary>Libelle du compte : son nom, et la mention du drapeau s'il l'a.</summary>
    public string UserLabel => Access.IsSuperAdmin ? $"{UserName} · super administrateur" : UserName;

    /// <summary>Ressources liberees avec la session (liaison, session cliente, renouvellement du jeton…), dans l'ordre inverse d'ajout.</summary>
    public void Own(IAsyncDisposable resource) => _owned.Add(resource);
    public void Own(IDisposable resource) => _ownedSync.Add(resource);

    public async ValueTask DisposeAsync()
    {
        try { Studio?.Dispose(); } catch (Exception) { }
        for (int i = _ownedSync.Count - 1; i >= 0; i--) { try { _ownedSync[i].Dispose(); } catch (Exception) { } }
        for (int i = _owned.Count - 1; i >= 0; i--) { try { await _owned[i].DisposeAsync(); } catch (Exception) { } }
        _owned.Clear();
        _ownedSync.Clear();
    }
}
