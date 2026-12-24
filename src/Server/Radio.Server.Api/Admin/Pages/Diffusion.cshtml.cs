using Microsoft.AspNetCore.Mvc;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Secours;
using Radio.Server.Encoders;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Diffusion (administrateur) : sorties Icecast / SHOUTcast d'une station (profils d'encodeurs en base, les memes que <c>GET S/outputs</c> et
/// <c>radio-server encoder</c>), avec l'etat du flux quand ce serveur tient la station. Activer / desactiver s'applique tout de suite en ne
/// redemarrant que la sortie concernee ; sur une station tenue ailleurs, son serveur le reprend a sa prochaine relecture (60 s).
/// </summary>
[Need(Perm.DiffusionSorties)]
public sealed class DiffusionModel : StationPageModel
{
    public override string Title => "Diffusion";
    public override string Nav => "diffusion";

    public List<BroadcastOutputDto> Outputs { get; private set; } = new();
    /// <summary>Sorties relayees par le flux de secours (ADR-0051) : identifiant, montage local recopie. Leur etat n'est pas ici : ce serveur ne les encode pas.</summary>
    public Dictionary<long, string> Relays { get; private set; } = new();
    /// <summary>Flux de secours de la station quand elle est couverte (ADR-0051) ; null sinon.</summary>
    public SecoursReadiness? Secours { get; private set; }
    private List<EncoderProfileDto> _profiles = new();

    [BindProperty] public long OutputId { get; set; }
    [BindProperty] public bool Enable { get; set; }

    /// <summary>Natures proposees dans le titrage, dans l'ordre de l'ecran (« Commande » ne prend jamais l'antenne : elle n'a rien a titrer).</summary>
    public static readonly IReadOnlyList<ItemKind> TitleKinds = new[]
    {
        ItemKind.Music, ItemKind.Jingle, ItemKind.Id, ItemKind.Sweeper, ItemKind.Ad, ItemKind.News,
        ItemKind.Voicetrack, ItemKind.Bed, ItemKind.Hook, ItemKind.Stream, ItemKind.Other,
    };

    /// <summary>Titrage de la station : la ligne en base, ou les valeurs par defaut quand elle n'existe pas.</summary>
    public NowPlayingOptions NowPlaying { get; private set; } = new();
    /// <summary>Texte par defaut tel qu'enregistre (vide = code de la station).</summary>
    public string? NowPlayingDefault { get; private set; }
    /// <summary>Aucune ligne en base : la station garde les valeurs par defaut (musique seule).</summary>
    public bool NowPlayingIsDefault { get; private set; }
    /// <summary>Ce compte peut modifier le titrage (droit de l'API <c>PUT S/nowplaying</c>).</summary>
    public bool CanEditTitles => Station is not null && Can(Perm.DiffusionEncodeurs, Station.Code);
    /// <summary>L'element a l'antenne et le titre que les reglages enregistres lui donnent (null : rien a l'antenne, ou station tenue ailleurs).</summary>
    public TitlePreview? Preview { get; private set; }

    public sealed record TitlePreview(ItemKind Kind, string Artist, string Title, string? Display);

    [BindProperty] public TitleInput TitleSettings { get; set; } = new();

    public sealed class TitleInput
    {
        public string? Format { get; set; }
        public string? DefaultDisplay { get; set; }
        public List<ItemKind> Kinds { get; set; } = new();
        public bool ResetOnOtherKinds { get; set; }
        /// <summary>Raccourci de l'ecran : « all » (tous les elements) ou « music » (musique seule) remplace les cases cochees.</summary>
        public string? Preset { get; set; }
    }

    public async Task<IActionResult> OnGetAsync()
    {
        if (await LoadStationAsync() is { } err) return err;
        if (Station is null) return Page();
        var statuses = HostedRuntime?.Encoders?.Statuses ?? Array.Empty<EncoderStatusDto>();
        _profiles = await new EncoderProfileService(Api.Db).GetAsync(Station.Id, HttpContext.RequestAborted);
        Outputs = _profiles.Select(p => EncoderProfileService.ToOutput(p, statuses.FirstOrDefault(x => x.Name == p.Name))).OrderBy(o => o.Name).ToList();
        Relays = await new EncoderProfileService(Api.Db).GetRelaysAsync(Station.Id, HttpContext.RequestAborted);
        Secours = Api.Secours.Evaluate(Station.Code, Station.IsEnabled, _profiles, Relays);
        var row = await new EncoderProfileService(Api.Db).GetNowPlayingRowAsync(Station.Id, HttpContext.RequestAborted);
        NowPlayingIsDefault = row is null;
        NowPlaying = row is null ? new NowPlayingOptions(DefaultDisplay: Station.Code) : EncoderProfileService.ToOptions(row, Station.Code);
        NowPlayingDefault = row?.DefaultDisplay;
        if (HostedRuntime?.Service is { State: ServerAirState.OnAir, Engine.Current: { } onAir })
            Preview = new TitlePreview(onAir.Kind, onAir.Artist, onAir.Title,
                NowPlayingFormatter.Display(NowPlaying, Station.Code, onAir.Kind, onAir.Artist, onAir.Title, (int)onAir.AirLength.TotalMilliseconds, onAir.StartedAtUtc ?? DateTime.UtcNow));
        return Page();
    }

    /// <summary>
    /// Titrage : meme droit et meme service que <c>PUT S/nowplaying</c>, fichiers et webhook gardes. Les encodeurs de la station
    /// le reprennent tout de suite quand ce serveur la tient, sinon a la relecture de son serveur (60 s) ; le flux de secours le relit aussi.
    /// Le formulaire est sur cette page : il faut la voir (droit de la page) et, en plus, le droit de l'API.
    /// </summary>
    public async Task<IActionResult> OnPostTitlesAsync()
    {
        if (await LoadStationAsync() is { } err) return err;
        if (Station is null) return NotFound();
        if (!CanEditTitles) return PageAccessFilter.Refuse(new[] { Perm.DiffusionEncodeurs });
        var kinds = TitleSettings.Preset switch
        {
            "all" => TitleKinds.ToList(),
            "music" => new List<ItemKind> { ItemKind.Music },
            _ => (TitleSettings.Kinds ?? new()).Where(TitleKinds.Contains).Distinct().ToList(),
        };
        NowPlayingOptions saved;
        try
        {
            saved = await new EncoderProfileService(Api.Db).SaveNowPlayingDisplayAsync(Station.Id, Station.Code, TitleSettings.Format ?? "", TitleSettings.DefaultDisplay, kinds, TitleSettings.ResetOnOtherKinds, HttpContext.RequestAborted);
        }
        catch (ArgumentException ex)
        {
            return Fail(ex.Message, Here + "#titrage");
        }
        string summary = KindsSummary(saved.KindsValue);
        await AuditAsync("nowplaying.save", Station.Id, $"format « {saved.TitleFormat} », titrés : {summary}, autres : {(saved.ResetOnOtherKinds ? "texte par défaut" : "titre précédent gardé")}, texte par défaut « {saved.DefaultDisplay} »");
        if (HostedRuntime is { Encoders: { } runner }) await runner.ReloadAsync();
        return Done($"Titrage enregistré ({summary}){(HostedRuntime is null ? ", pris en compte par le serveur de la station sous 60 s" : "")}. Il s'applique à partir du prochain élément.", Here + "#titrage");
    }

    /// <summary>« tous les elements », « musique seule » ou la liste des natures cochees (journal, message).</summary>
    public static string KindsSummary(IEnumerable<ItemKind> kinds)
    {
        var set = kinds.Where(TitleKinds.Contains).ToHashSet();
        if (set.Count == 0) return "aucun élément";
        if (TitleKinds.All(set.Contains)) return "tous les éléments";
        if (set.SetEquals(new[] { ItemKind.Music })) return "musique seule";
        return string.Join(", ", TitleKinds.Where(set.Contains).Select(Ui.KindLabel)).ToLowerInvariant();
    }

    /// <summary>Puce de la carte : courte, pour tenir sur un telephone (au-dela de trois natures, leur nombre).</summary>
    public static string KindsBadge(IEnumerable<ItemKind> kinds)
    {
        var set = kinds.Where(TitleKinds.Contains).ToHashSet();
        return set.Count > 3 && set.Count < TitleKinds.Count ? $"{set.Count} natures sur {TitleKinds.Count}".ToUpperInvariant() : KindsSummary(set).ToUpperInvariant();
    }

    /// <summary>La desactiver laisserait la station sans flux de secours : le bouton de la liste laisse la place a un second geste, sur la fiche de la sortie.</summary>
    public bool DisablingLosesSecours(long outputId) => LosesSecours(_profiles, Relays, outputId);

    private bool LosesSecours(IEnumerable<EncoderProfileDto> profiles, IReadOnlyDictionary<long, string> relays, long outputId)
    {
        var all = profiles.ToList();
        return Api.Secours.Evaluate(Station!.Code, Station.IsEnabled, all, relays) is { CanTakeOver: true }
            && Api.Secours.Evaluate(Station.Code, Station.IsEnabled, all.Select(p => p.Id == outputId ? p with { IsEnabled = false } : p), relays) is { CanTakeOver: false };
    }

    public async Task<IActionResult> OnPostToggleAsync()
    {
        if (await LoadStationAsync() is { } err) return err;
        if (Station is null) return NotFound();
        var encoders = new EncoderProfileService(Api.Db);
        var p = await encoders.GetByIdAsync(Station.Id, OutputId, HttpContext.RequestAborted);
        if (p is null) return Fail("Sortie introuvable : actualisez la page.", Here);
        // Second geste : une page ouverte avant le changement, ou un formulaire forge, ne desactive pas la source du secours d'un clic.
        var before = await encoders.GetAsync(Station.Id, HttpContext.RequestAborted);
        var relays = await encoders.GetRelaysAsync(Station.Id, HttpContext.RequestAborted);
        if (!Enable && LosesSecours(before, relays, p.Id))
            return Fail($"La sortie « {p.Name} » alimente le flux de secours : confirmez ici pour la désactiver.", $"/admin/diffusion/sortie?station={Uri.EscapeDataString(Station.Code)}&id={p.Id}#desactiver");
        bool regained = Enable && Api.Secours.Evaluate(Station.Code, Station.IsEnabled, before, relays) is { CanTakeOver: false }
            && Api.Secours.Evaluate(Station.Code, Station.IsEnabled, before.Select(x => x.Id == p.Id ? x with { IsEnabled = true } : x), relays) is { CanTakeOver: true };
        await encoders.SetEnabledAsync(Station.Id, p.Name, Enable, HttpContext.RequestAborted);
        await AuditAsync("output.save", Station.Id, $"{p.Name} : {(Enable ? "activée" : "désactivée")}");
        if (HostedRuntime is { Encoders: { } runner }) await runner.ReloadAsync();
        return Done($"Sortie « {p.Name} » {(Enable ? "activée" : "désactivée")}{(HostedRuntime is null ? " (prise en compte par le serveur de la station sous 60 s)" : "")}.{(regained ? " Le flux de secours retrouve sa source." : "")}", Here);
    }

    public static string Format(BroadcastOutputDto o) => o.Codec == StreamCodec.Flac ? "FLAC (sans perte)" : $"{o.Codec.ToString().ToUpperInvariant()} {o.BitrateKbps} kb/s";

    public static string Titles(BroadcastOutputDto o) => o.MetadataMode switch
    {
        MetadataMode.Off => "non envoyés",
        MetadataMode.Immediate => "tout de suite",
        _ => $"après {o.MetadataDelaySeconds} s",
    };

    /// <summary>Sortie vers l'Icecast de ce serveur : l'adresse a donner aux auditeurs, pas le nom interne que l'encodeur utilise. Null pour une autre cible, ou sans adresse publique connue.</summary>
    public string? ListenUrl(BroadcastOutputDto o) => _profiles.FirstOrDefault(p => p.Id == o.Id) is { } p ? Api.Icecast?.ListenUrl(p) : null;

    public static string Target(BroadcastOutputDto o) => $"{o.Host}:{o.Port}{(o.ServerKind == StreamServerKind.Icecast2 ? o.Mount : "")}";
}
