using Microsoft.AspNetCore.Mvc;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Secours;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Une sortie de diffusion (administrateur) : creation, modification, test de connexion, suppression. Memes operations que
/// <c>PUT / DELETE S/outputs</c> et <c>POST S/outputs/test</c> (<see cref="EncoderProfileService"/>, <see cref="AdminOperations"/>).
/// Mot de passe en ecriture seule : jamais renvoye dans la page, champ vide = inchange ; le texte saisi n'est jamais reaffiche, meme apres
/// une erreur ou un test.
/// </summary>
[Need(Perm.DiffusionSorties)]
public sealed class SortieModel : StationPageModel
{
    public override string Title => Existing is null ? "Nouvelle sortie" : $"Sortie « {Existing.Name} »";
    public override string Nav => "diffusion";
    public override (string Url, string Label)? BackLink => Station is null ? null : (BackToList, $"Sorties de {Station.Name}");
    /// <summary>Une sortie appartient a sa station : une touche du pont ouvre la liste des sorties de l'autre station.</summary>
    protected override string StationSwitchPath => "/admin/diffusion";

    /// <summary>Champs du formulaire (le mot de passe n'est jamais prerempli). Case decochee = champ absent : « active » d'une nouvelle sortie est pose par OnGet, jamais par defaut ici.</summary>
    public sealed class OutputInput
    {
        public string Name { get; set; } = "";
        public bool IsEnabled { get; set; }
        public StreamServerKind ServerKind { get; set; } = StreamServerKind.Icecast2;
        public string Host { get; set; } = "";
        public int Port { get; set; } = 8000;
        public string Mount { get; set; } = "/live";
        public string User { get; set; } = "source";
        public string? Password { get; set; }
        public StreamCodec Codec { get; set; } = StreamCodec.Mp3;
        public int BitrateKbps { get; set; } = 128;
        public int SampleRate { get; set; } = 48000;
        public int Channels { get; set; } = 2;
        public string? StreamName { get; set; }
        public string? Description { get; set; }
        public string? Genre { get; set; }
        public string? Url { get; set; }
        public bool IsPublic { get; set; }
        public MetadataMode MetadataMode { get; set; } = MetadataMode.Delayed;
        public int MetadataDelaySeconds { get; set; } = 8;
        public string? MetadataMount { get; set; }
        public EncoderSignalSource SignalSource { get; set; } = EncoderSignalSource.Processed;
        /// <summary>Relais du flux de secours (ADR-0051) : montage local recopie vers cette sortie ; vide : le serveur l'encode.</summary>
        public string? RelayFromMount { get; set; }
    }

    [BindProperty(SupportsGet = true)] public long Id { get; set; }
    [BindProperty] public OutputInput Input { get; set; } = new();
    [BindProperty] public bool ConfirmDelete { get; set; }
    /// <summary>Second geste quand une action laisserait la station sans flux de secours.</summary>
    [BindProperty] public bool ConfirmSecours { get; set; }

    public BroadcastOutputDto? Existing { get; private set; }
    public OutputTestResultDto? TestResult { get; private set; }
    /// <summary>Flux de secours de la station quand elle est couverte (ADR-0051) ; null sinon.</summary>
    public SecoursReadiness? Secours { get; private set; }
    /// <summary>Un enregistrement vient d'etre refuse faute de ce second geste : la case s'affiche a cote des boutons.</summary>
    public bool NeedsSecoursConfirm { get; private set; }
    private List<EncoderProfileDto> _profiles = new();
    private Dictionary<long, string> _relays = new();
    /// <summary>Ce que coute de perdre cette sortie, ecrit sur la page.</summary>
    public const string SecoursConsequence = "la station n'a plus de secours : si le serveur s'arrête, rien ne prend le relais et les auditeurs n'entendent plus rien";

    public static readonly int[] Bitrates = { 32, 48, 64, 96, 112, 128, 160, 192, 256, 320 };

    private string BackToList => "/admin/diffusion?station=" + Uri.EscapeDataString(Station!.Code);
    private string BackToForm(long id) => "/admin/diffusion/sortie?station=" + Uri.EscapeDataString(Station!.Code) + "&id=" + id;

    private EncoderProfileService Encoders => new(Api.Db);

    private async Task<IActionResult?> LoadAsync()
    {
        if (await LoadStationAsync() is { } err) return err;
        if (Station is null) return NotFound();
        if (Id > 0)
        {
            var p = await Encoders.GetByIdAsync(Station.Id, Id, HttpContext.RequestAborted);
            if (p is null) return NotFound();
            Existing = EncoderProfileService.ToOutput(p, HostedRuntime?.Encoders?.Statuses.FirstOrDefault(x => x.Name == p.Name));
        }
        _profiles = await Encoders.GetAsync(Station.Id, HttpContext.RequestAborted);
        _relays = await Encoders.GetRelaysAsync(Station.Id, HttpContext.RequestAborted);
        Secours = Api.Secours.Evaluate(Station.Code, Station.IsEnabled, _profiles, _relays);
        return null;
    }

    /// <summary>Cette sortie alimente le secours en ce moment : la perdre, c'est le perdre.</summary>
    public bool FeedsSecours => Existing is { } e && Secours?.Feeds(e.Id) == true;

    /// <summary>Le secours a une source aujourd'hui et n'en aurait plus avec cette version de la sortie.</summary>
    private bool LosesSecours(Func<EncoderProfileDto, EncoderProfileDto> change, IReadOnlyDictionary<long, string>? relays = null)
        => Existing is { } e && Secours is { CanTakeOver: true }
            && Api.Secours.Evaluate(Station!.Code, Station.IsEnabled, _profiles.Select(p => p.Id == e.Id ? change(p) : p), relays ?? _relays) is { CanTakeOver: false };

    /// <summary>Sans ce second geste, seule la fiche de la sortie sait la desactiver : la case dit la consequence.</summary>
    public bool DisablingLosesSecours => Existing is { IsEnabled: true } && LosesSecours(p => p with { IsEnabled = false });

    /// <summary>Sorties relayees depuis le montage de celle-ci (ADR-0051) : sans elle, leur relais n'a plus de source et elles s'arretent aussi.</summary>
    public string RelayConsequence
    {
        get
        {
            if (Existing is not { } e || RelayRules.Normalize(e.Mount) is not { } mount) return "";
            var names = _profiles.Where(p => p.Id != e.Id && _relays.TryGetValue(p.Id, out var from) && string.Equals(RelayRules.Normalize(from), mount, StringComparison.Ordinal)).Select(p => $"« {p.Name} »").ToList();
            return names.Count switch
            {
                0 => "",
                1 => $" La sortie {names[0]}, relayée depuis ce montage, n'aura plus de source et s'arrêtera aussi.",
                _ => $" Les sorties {string.Join(", ", names)}, relayées depuis ce montage, n'auront plus de source et s'arrêteront aussi.",
            };
        }
    }

    public bool DeletingLosesSecours => Existing is { } e && Secours is { CanTakeOver: true } && Api.Secours.Evaluate(Station!.Code, Station.IsEnabled, _profiles.Where(p => p.Id != e.Id), _relays) is { CanTakeOver: false };

    public async Task<IActionResult> OnGetAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Existing is { } o)
            Input = new OutputInput
            {
                Name = o.Name,
                IsEnabled = o.IsEnabled,
                ServerKind = o.ServerKind,
                Host = o.Host,
                Port = o.Port,
                Mount = o.Mount,
                User = o.User,
                Codec = o.Codec,
                BitrateKbps = o.BitrateKbps,
                SampleRate = o.SampleRate,
                Channels = o.Channels,
                StreamName = o.StreamName,
                Description = o.Description,
                Genre = o.Genre,
                Url = o.Url,
                IsPublic = o.IsPublic,
                MetadataMode = o.MetadataMode,
                MetadataDelaySeconds = o.MetadataDelaySeconds,
                MetadataMount = o.MetadataMount,
                SignalSource = o.SignalSource,
                RelayFromMount = (await Encoders.GetRelaysAsync(Station!.Id, HttpContext.RequestAborted)).GetValueOrDefault(o.Id),
            };
        else
        {
            Input.IsEnabled = true;
            Input.StreamName = Station!.Name;
        }
        return Page();
    }

    private BroadcastOutputUpsertDto ToDto() => new(Id, (Input.Name ?? "").Trim(), Input.IsEnabled, Input.ServerKind, (Input.Host ?? "").Trim(), Input.Port, Input.Mount ?? "", Input.User ?? "",
        string.IsNullOrEmpty(Input.Password) ? null : Input.Password, Input.Codec, Input.BitrateKbps, Input.SampleRate, Input.Channels, Input.StreamName, Input.Description, Input.Genre,
        Input.Url, Input.IsPublic, Input.MetadataMode, Input.MetadataDelaySeconds, Input.MetadataMount, Input.SignalSource);

    public async Task<IActionResult> OnPostSaveAsync()
    {
        if (await LoadAsync() is { } err) return err;
        var dto = ToDto();
        Input.Password = null; // jamais reaffiche
        var relaysAfter = new Dictionary<long, string>(_relays);
        if (RelayRules.Normalize(Input.RelayFromMount) is { } wantedRelay) relaysAfter[Id] = wantedRelay;
        else relaysAfter.Remove(Id);
        bool losesSecours = LosesSecours(p => p with { IsEnabled = dto.IsEnabled, ServerKind = dto.ServerKind, Host = dto.Host, Port = dto.Port, Mount = dto.Mount, Codec = dto.Codec }, relaysAfter);
        if (losesSecours && !ConfirmSecours)
        {
            NeedsSecoursConfirm = true;
            Error = "Rien n'est enregistré : ainsi modifiée, cette sortie n'alimenterait plus le flux de secours. Cochez la case à côté du bouton Enregistrer si c'est voulu.";
            return Page();
        }
        try
        {
            // Relais retire d'abord : le changement de format qui l'accompagne ne doit pas etre refuse a cause de lui. Pose ensuite : il se verifie sur la sortie enregistree (ADR-0051).
            string? relay = RelayRules.Normalize(Input.RelayFromMount);
            var ct = HttpContext.RequestAborted;
            if (relay is null && Existing is not null) await Encoders.SetRelayAsync(Station!.Id, Existing.Name, null, ct);
            var saved = await Encoders.SaveOutputAsync(Station!.Id, dto, ct);
            if (relay is not null) await Encoders.SetRelayAsync(Station.Id, saved.Name, relay, ct);
            await AuditAsync("output.save", Station.Id, AdminOperations.OutputAuditText(dto, Existing is null) + (relay is null ? "" : " · relais depuis " + relay) + (losesSecours ? " · flux de secours sans source (confirmé)" : ""));
            if (HostedRuntime is { Encoders: { } runner }) await runner.ReloadAsync();
            string applied = relay is not null ? " Le serveur ne l'encode plus : le flux de secours la relaie (il doit tourner, sinon elle ne diffuse rien)."
                : HostedRuntime is null ? " Le serveur de la station la prend en compte sous 60 s." : saved.IsEnabled ? " Elle redémarre seule, l'antenne n'est pas touchée." : "";
            return Done($"Sortie « {saved.Name} » enregistrée.{applied}", BackToForm(saved.Id));
        }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException)
        {
            await AuditAsync("output.save", Station!.Id, AdminOperations.OutputAuditText(dto, Existing is null) + " : " + ex.Message, success: false);
            Error = ex.Message;
            return Page();
        }
    }

    /// <summary>Le second geste : desactiver la source du flux de secours, la case cochee. Rien d'autre ne change.</summary>
    public async Task<IActionResult> OnPostDisableAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Existing is null) return NotFound();
        if (!ConfirmSecours) return Fail("Cochez la case de confirmation pour désactiver la sortie.", BackToForm(Existing.Id) + "#desactiver");
        await Encoders.SetEnabledAsync(Station!.Id, Existing.Name, false, HttpContext.RequestAborted);
        await AuditAsync("output.save", Station.Id, $"{Existing.Name} : désactivée · flux de secours sans source (confirmé)");
        if (HostedRuntime is { Encoders: { } runner }) await runner.ReloadAsync();
        return Done($"Sortie « {Existing.Name} » désactivée : la station n'a plus de flux de secours tant qu'elle n'est pas réactivée.", BackToForm(Existing.Id));
    }

    public async Task<IActionResult> OnPostTestAsync()
    {
        if (await LoadAsync() is { } err) return err;
        var dto = ToDto();
        Input.Password = null; // jamais reaffiche
        var statuses = HostedRuntime?.Encoders?.Statuses ?? Array.Empty<EncoderStatusDto>();
        var (result, details) = await AdminOperations.TestOutputAsync(Encoders, Station!.Id, dto, statuses, HttpContext.RequestAborted);
        await AuditAsync("output.test", Station.Id, details, result.Success);
        TestResult = result;
        return Page();
    }

    public async Task<IActionResult> OnPostDeleteAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Existing is null) return NotFound();
        if (!ConfirmDelete) return Fail("Cochez la case de confirmation pour supprimer la sortie.", BackToForm(Existing.Id));
        bool lost = DeletingLosesSecours;
        var removed = await Encoders.DeleteByIdAsync(Station!.Id, Existing.Id, HttpContext.RequestAborted);
        await AuditAsync("output.delete", Station.Id, removed is null ? $"#{Existing.Id} inconnue" : $"{removed.Name} ({removed.Host}:{removed.Port}{removed.Mount}){(lost ? " · flux de secours sans source (confirmé)" : "")}", removed is not null);
        if (removed is null) return Fail("Sortie introuvable : actualisez la page.", BackToList);
        if (HostedRuntime is { Encoders: { } runner }) await runner.ReloadAsync();
        return Done($"Sortie « {removed.Name} » supprimée.{(lost ? " La station n'a plus de flux de secours." : "")}", BackToList);
    }

    public static string TestTone(OutputTestResultDto r) => r.Success ? "ok" : r.Outcome is OutputTestOutcome.Timeout or OutputTestOutcome.DnsFailure ? "warning" : "error";
}
