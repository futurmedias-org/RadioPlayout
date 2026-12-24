using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Radio.Server.Data;
using Radio.Server.Encoders;

namespace Radio.Server.Core.Secours;

/// <summary>
/// Stations couvertes par le flux de secours, vues du serveur d'antenne (RADIO_SECOURS_STATIONS, posee par le chart quand <c>secours.enabled</c>). Le serveur ne parle jamais au secours : son image
/// a un tag a part et peut etre plus ancienne. Il sait seulement quelles stations sont censees etre couvertes et lit leurs sorties en base : c'est ce qui decide si le secours a une source.
/// </summary>
public sealed class SecoursCoverage
{
    public static readonly SecoursCoverage None = new(false, new HashSet<string>(StringComparer.OrdinalIgnoreCase));

    private readonly bool _all;
    private readonly HashSet<string> _codes;

    private SecoursCoverage(bool all, HashSet<string> codes)
    {
        _all = all;
        _codes = codes;
    }

    /// <summary>« A,B », « * » pour toutes les stations ; vide ou absent : aucune, l'administration et les alertes ne parlent pas du secours.</summary>
    public static SecoursCoverage Parse(string? selection)
    {
        string text = (selection ?? "").Trim();
        if (text.Length == 0) return None;
        if (text == "*") return new SecoursCoverage(true, new HashSet<string>(StringComparer.OrdinalIgnoreCase));
        return new SecoursCoverage(false, new HashSet<string>(text.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries), StringComparer.OrdinalIgnoreCase));
    }

    public bool IsEmpty => !_all && _codes.Count == 0;
    public bool Covers(string stationCode) => _all || _codes.Contains(stationCode);
}

/// <summary>Le secours d'une station couverte peut-il prendre le relais ? <paramref name="FeedId"/> : la sortie qui doit l'alimenter (meme desactivee), <paramref name="Problem"/> : pourquoi il ne peut pas, en phrase d'exploitant, sans adresse.</summary>
public sealed record SecoursReadiness(string StationCode, string Mount, long? FeedId, string? FeedName, string? Problem)
{
    public bool CanTakeOver => Problem is null;
    /// <summary>Cette sortie alimente le secours en ce moment.</summary>
    public bool Feeds(long outputId) => CanTakeOver && FeedId == outputId;

    /// <summary>
    /// Regle du serveur : une sortie active vers /&lt;code en minuscules&gt; sur l'Icecast local, encodee ici (pas un relais), en MP3 ou AAC. C'est le seul montage auquel le chart donne un repli
    /// (values.yaml, secours.stations) : un autre montage local ne protegerait pas les auditeurs, meme si le processus de secours s'y rabat (<see cref="SecoursStation.SelectPrimary"/>).
    /// </summary>
    public static SecoursReadiness Evaluate(string stationCode, IEnumerable<EncoderProfileDto> profiles, IReadOnlyDictionary<long, string> relays, HouseIcecastOptions? house)
    {
        string mount = HouseIcecastOptions.MountFor(stationCode);
        var local = profiles
            .Where(p => p.ServerKind == StreamServerKind.Icecast2 && !relays.ContainsKey(p.Id) && (house is null || house.Targets(p))
                && string.Equals(RelayRules.Normalize(p.Mount), mount, StringComparison.OrdinalIgnoreCase))
            .OrderBy(p => p.Id).ToList();
        if (local.FirstOrDefault(p => p.IsEnabled) is { } active)
        {
            if (active.Codec is StreamCodec.Mp3 or StreamCodec.Aac) return new SecoursReadiness(stationCode, mount, active.Id, active.Name, null);
            return new SecoursReadiness(stationCode, mount, active.Id, active.Name,
                $"La sortie « {active.Name} » vers {mount} est en {active.Codec.ToString().ToUpperInvariant()} : le repli d'Icecast ne prend que MP3 et AAC, le flux de secours ne peut pas prendre le relais.");
        }
        if (local.FirstOrDefault() is { } disabled)
            return new SecoursReadiness(stationCode, mount, disabled.Id, disabled.Name,
                $"La sortie « {disabled.Name} » vers {mount} est désactivée : le flux de secours n'a plus de source et ne peut plus prendre le relais.");
        return new SecoursReadiness(stationCode, mount, null, null, $"Aucune sortie vers {mount} : le flux de secours n'a pas de source et ne peut pas prendre le relais.");
    }
}

/// <summary>Lecture de l'etat du secours pour le serveur : une requete pour toutes les stations demandees, aucune sans station couverte.</summary>
public sealed class SecoursWatch
{
    private readonly Func<RadioDbContext> _db;
    private readonly SecoursCoverage _coverage;
    private readonly HouseIcecastOptions? _house;

    public SecoursWatch(Func<RadioDbContext> db, SecoursCoverage coverage, HouseIcecastOptions? house)
    {
        _db = db;
        _coverage = coverage;
        _house = house;
    }

    public SecoursCoverage Coverage => _coverage;
    public HouseIcecastOptions? House => _house;

    /// <summary>Etat d'une station d'apres ses sorties, deja lues ou telles qu'elles seraient apres un enregistrement ; null si elle n'est pas couverte (ou desactivee : elle est arretee, son secours aussi).</summary>
    public SecoursReadiness? Evaluate(string stationCode, bool stationEnabled, IEnumerable<EncoderProfileDto> profiles, IReadOnlyDictionary<long, string> relays)
        => stationEnabled && _coverage.Covers(stationCode) ? SecoursReadiness.Evaluate(stationCode, profiles, relays, _house) : null;

    /// <summary>
    /// Au demarrage du serveur (complement ADR-0051 du 2026-11-08, relecture) : le secours de cette station a-t-il pu tenir l'antenne pendant l'arret ?
    /// Couverte par le chart, alimentee (<see cref="SecoursReadiness"/>), et le secours tourne : une source tient son montage sur l'Icecast local (son encodeur permanent, du
    /// silence en veille). Le montage est cache, absent de status-json : une requete d'auditeur bornee, sans lire le flux (<see cref="SecoursProbe"/>). Toute incertitude
    /// (base illisible, Icecast muet ou eteint, pas de source) repond non : regle d'avant, jamais « passé pendant l'arrêt » sur une supposition. Aucune requete pour une
    /// station non couverte.
    /// </summary>
    public async Task<(bool Held, string Why)> HeldTheAirAsync(int stationId, string stationCode, TimeSpan probeTimeout, CancellationToken ct = default)
    {
        if (!_coverage.Covers(stationCode)) return (false, "station hors de RADIO_SECOURS_STATIONS");
        EncoderProfileDto? feed;
        try { feed = await FeedAsync(stationId, stationCode, ct); }
        catch (Exception ex) when (!ct.IsCancellationRequested) { return (false, $"sorties non lues : {ex.Message}"); }
        if (feed is null) return (false, $"pas de sortie locale active vers {HouseIcecastOptions.MountFor(stationCode)} pour l'alimenter");
        string mount = SecoursStation.SecoursProfile(feed).Mount;
        return await SecoursProbe.SourceOnAsync(feed.Host, feed.Port, mount, probeTimeout, ct)
            ? (true, $"sa source tient {mount}")
            : (false, $"pas de source sur {mount} (secours arrêté ou en échec, station pas encore reprise par lui, Icecast injoignable)");
    }

    /// <summary>La sortie qui alimente le secours de la station (regle de <see cref="SecoursReadiness.Evaluate"/>), null s'il ne peut pas prendre le relais.</summary>
    private async Task<EncoderProfileDto?> FeedAsync(int stationId, string stationCode, CancellationToken ct)
    {
        using var db = _db();
        var rows = await db.EncoderProfiles.AsNoTracking().Where(r => r.StationId == stationId).ToListAsync(ct);
        var relays = rows.Where(r => r.RelayFromMount is not null).ToDictionary(r => r.Id, r => r.RelayFromMount!);
        var profiles = rows.Select(r => r.ToDto()).ToList();
        var readiness = SecoursReadiness.Evaluate(stationCode, profiles, relays, _house);
        return readiness.CanTakeOver ? profiles.First(p => p.Id == readiness.FeedId) : null;
    }

    /// <summary>Etat par code de station, pour celles qui sont couvertes. Une station desactivee n'en demande pas : elle est arretee, son secours aussi.</summary>
    public async Task<IReadOnlyDictionary<string, SecoursReadiness>> ReadAsync(IEnumerable<(int Id, string Code)> stations, CancellationToken ct = default)
    {
        var covered = stations.Where(s => _coverage.Covers(s.Code)).ToList();
        var result = new Dictionary<string, SecoursReadiness>(StringComparer.OrdinalIgnoreCase);
        if (covered.Count == 0) return result;
        var ids = covered.Select(s => s.Id).ToList();
        using var db = _db();
        var rows = await db.EncoderProfiles.AsNoTracking().Where(r => ids.Contains(r.StationId)).ToListAsync(ct);
        foreach (var (id, code) in covered)
        {
            var own = rows.Where(r => r.StationId == id).ToList();
            var relays = own.Where(r => r.RelayFromMount is not null).ToDictionary(r => r.Id, r => r.RelayFromMount!);
            result[code] = SecoursReadiness.Evaluate(code, own.Select(r => r.ToDto()), relays, _house);
        }
        return result;
    }
}

/// <summary>Une source tient-elle ce montage Icecast ? Requete d'auditeur sans lire le flux : 200 oui ; 404, rien dans la borne, connexion refusee : non.</summary>
public static class SecoursProbe
{
    // Une requete par station au demarrage : pas de pool a garder ; la reponse jamais lue ferme sa connexion a l'abandon.
    private static readonly HttpClient Http = new() { Timeout = Timeout.InfiniteTimeSpan };

    public static async Task<bool> SourceOnAsync(string host, int port, string mount, TimeSpan timeout, CancellationToken ct = default)
    {
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        cts.CancelAfter(timeout);
        try
        {
            using var request = new HttpRequestMessage(HttpMethod.Get, new UriBuilder(Uri.UriSchemeHttp, host, port, mount).Uri);
            using var response = await Http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, cts.Token);
            return response.StatusCode == System.Net.HttpStatusCode.OK;
        }
        catch (Exception ex) when (ex is HttpRequestException or OperationCanceledException or IOException or UriFormatException && !ct.IsCancellationRequested)
        {
            return false;
        }
    }
}
