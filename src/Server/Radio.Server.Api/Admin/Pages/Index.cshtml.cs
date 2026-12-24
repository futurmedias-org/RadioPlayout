using Microsoft.AspNetCore.Mvc;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Administration;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Tableau de bord : ce qui est a l'antenne et ce qui ne va pas, station par station, en une phrase puis une ligne par station ; en dessous la fiche de la station choisie
/// (<c>?station=CODE</c>, la premiere tenue ici par defaut) : etat d'antenne, sante (base, sorties, logger de piges, Stereo Tool), sorties, alertes recentes (incidents en base) ;
/// version et contrat du serveur en bas. Lecture seule, rafraichi toutes les 30 s sans JavaScript : la station choisie tient dans l'adresse, elle survit au rafraichissement.
/// </summary>
[SignedInPage("tableau de bord : seulement les stations où ce compte a un droit")]
public sealed class IndexModel : StationPageModel
{
    public override string Title => AttentionCount > 0 ? $"{AttentionCount} à regarder · Tableau de bord" : "Tableau de bord";
    public override string Nav => "dashboard";
    public override int? RefreshSeconds => 30;
    public override string? Heading => StatusSentence;

    public sealed record IncidentView(DateTime AtUtc, string Kind, string Message);

    public sealed record StationView(StationSignal Signal, StationStateDto? State, PlaylistEntryDto? Current, IReadOnlyList<EncoderStatusDto> Outputs, AudioLoggerStatusDto? Logger,
        StereoToolStatusDto? StereoTool, IReadOnlyList<IncidentView> Incidents)
    {
        public StationInfo Info => Signal.Station;
        public bool Hosted => Signal.Hosted;
        public HealthReportDto? Health => Signal.Health;
    }

    public List<StationView> StationViews { get; } = new();
    public StationView? Selected => StationViews.FirstOrDefault(v => v.Info.Id == Station?.Id);
    public DateTime StartedUtc => Api.StartedUtc;
    public DateTime ReadAtUtc { get; } = DateTime.UtcNow;
    /// <summary>Stations a l'antenne ici que ce compte peut voir (« RADIO », ou « RADIO, AUTRE » avec plusieurs stations).</summary>
    public string? HostedCode => HostedCodes.Where(CanAccess).ToList() is { Count: > 0 } codes ? string.Join(", ", codes) : null;
    public int TotalStations { get; private set; }
    /// <summary>Le nombre de stations du serveur ne regarde pas un compte limite : il lit le nombre des siennes.</summary>
    public string StationsNote => Stations.Count < TotalStations ? $"{Stations.Count} station(s) autorisée(s) pour ce compte" : $"{TotalStations} station(s) déclarée(s) sur ce serveur";

    public int AttentionCount => StationViews.Count(v => v.Signal.Attention != StationAttention.None);

    /// <summary>Niveau le plus haut parmi les stations visibles : il colore la phrase du haut.</summary>
    public StationAttention WorstAttention => StationViews.Count == 0 ? StationAttention.None : StationViews.Max(v => v.Signal.Attention);

    /// <summary>La reponse a « tout va bien ? », en une phrase : le titre de la page.</summary>
    public string StatusSentence
    {
        get
        {
            int total = StationViews.Count;
            if (total == 0) return "Aucune station visible pour ce compte.";
            var concerned = StationViews.Where(v => v.Signal.Attention != StationAttention.None).ToList();
            if (concerned.Count == 1) return $"{concerned[0].Info.Name} demande votre attention.";
            if (concerned.Count > 1) return $"{concerned.Count} stations demandent votre attention.";
            int running = StationViews.Count(v => v.Hosted);
            if (running == 0) return "Aucune antenne ne tourne sur ce serveur.";
            if (total == 1) return $"{StationViews[0].Info.Name} tourne, rien à signaler.";
            if (running == total) return $"Les {total} stations tournent, rien à signaler.";
            return running == 1 ? $"Une station sur {total} tourne ici, rien à signaler." : $"{running} stations sur {total} tournent ici, rien à signaler.";
        }
    }

    /// <summary>Le compte des etats, dans l'ordre de ce qui compte : « 3 à l'antenne, 1 en attente, 1 désactivée ».</summary>
    public string StateSummary
    {
        get
        {
            var parts = new List<string>();
            void Add(int n, string text) { if (n > 0) parts.Add($"{n} {text}"); }
            Add(StationViews.Count(v => v.Signal.ShortLabel == "ON AIR"), "à l'antenne");
            Add(StationViews.Count(v => v.Signal.ShortLabel == "AU STUDIO"), "au studio");
            Add(StationViews.Count(v => v.Signal.Tone == "error"), "en panne");
            Add(StationViews.Count(v => v.Signal.Tone == "warning"), "en attente");
            Add(StationViews.Count(v => v.Signal.Tone == "info"), "en transition");
            Add(StationViews.Count(v => v.Signal.ShortLabel == "DÉSACTIVÉE"), "désactivée(s)");
            Add(StationViews.Count(v => v.Signal.ShortLabel == "ARRÊTÉE" && v.Signal.Tone == "neutral"), "arrêtée(s)");
            Add(StationViews.Count(v => v.Signal.ShortLabel == "AILLEURS"), "tenue(s) ailleurs");
            return string.Join(", ", parts);
        }
    }

    public async Task<IActionResult> OnGetAsync()
    {
        if (await LoadStationAsync() is { } err) return err;
        TotalStations = (await new StationAdminService(Api.Db).ListAsync(HttpContext.RequestAborted)).Count;
        var since = DateTime.UtcNow.AddDays(-2);
        var signals = await StationSignalsAsync();
        // Les stations tenues d'abord, puis les autres par code : une ligne ne change pas de place d'un rafraichissement a l'autre.
        foreach (var signal in signals.OrderBy(s => s.Hosted ? 0 : 1).ThenBy(s => s.Station.Code))
        {
            var st = signal.Station;
            List<IncidentView> incidents;
            using (var db = Api.Db())
            {
                incidents = await db.Incidents.AsNoTracking().Where(i => i.StationId == st.Id && i.AtUtc >= since).OrderByDescending(i => i.AtUtc).Take(8)
                    .Select(i => new IncidentView(i.AtUtc, i.Kind, i.Message)).ToListAsync(HttpContext.RequestAborted);
            }
            if (Hosting.Get(st.Code) is { } r)
            {
                var state = r.Service.GetState();
                var current = state.CurrentEntryId is { } id ? state.Playlist.FirstOrDefault(e => e.Id == id) : null;
                StationViews.Add(new StationView(signal, state, current, r.Encoders?.Statuses ?? Array.Empty<EncoderStatusDto>(), r.AudioLoggerStatus?.Invoke(), r.StereoTool?.Status, incidents));
            }
            else StationViews.Add(new StationView(signal, null, null, Array.Empty<EncoderStatusDto>(), null, null, incidents));
        }
        return Page();
    }

    /// <summary>« Artiste – Titre », ou le titre seul.</summary>
    public static string NowLabel(PlaylistEntryDto entry) => string.IsNullOrWhiteSpace(entry.Artist) ? entry.Title : entry.Artist + " – " + entry.Title;

    public static string KindTone(string kind) => kind is "silence" or "reprise" or "logger" or "traitement" ? "warning" : "neutral";
}
