using System.Globalization;
using System.Xml.Linq;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;

namespace Radio.Server.Core.Migration;

/// <summary>Ce que la mise en place des creneaux Ecran a fait (ou ferait, en simulation) : une ligne par creneau touche, par horloge.</summary>
public sealed class ScreenSlotReport
{
    public bool DryRun { get; init; }
    public int MainClocks { get; set; }
    public int Converted { get; set; }
    public int Added { get; set; }
    public int ClocksChanged { get; set; }
    public int AlreadyEquipped { get; set; }
    public List<string> Lines { get; } = new();
    public List<string> Warnings { get; } = new();

    public string Summary => $"{MainClocks} horloge{(MainClocks > 1 ? "s" : "")} principale{(MainClocks > 1 ? "s" : "")} · {ClocksChanged} modifiée{(ClocksChanged > 1 ? "s" : "")}"
        + $" · {Converted} écran{(Converted > 1 ? "s" : "")} pub converti{(Converted > 1 ? "s" : "")} en créneau Écran · {Added} créneau{(Added > 1 ? "x" : "")} Écran ajouté{(Added > 1 ? "s" : "")} depuis mAirList"
        + $" · {AlreadyEquipped} déjà dotée{(AlreadyEquipped > 1 ? "s" : "")}{(DryRun ? " (simulation : rien n'est écrit)" : "")}";

    public override string ToString() => string.Join(Environment.NewLine, Lines.Concat(Warnings.Select(w => "  ! " + w)).Append(Summary));
}

/// <summary>
/// Creneaux Ecran dans les horloges principales (complement ADR-0011 du 2026-09-30, ecrans dans l'heure ; ADR-0032) :
/// 1) un creneau « Écran pub » (AdBreak) de la liste principale, sans aucune campagne qui reserve la liste principale, devient un creneau
///    Ecran vers la liste separee dont la minute correspond (liste inseree a H+15, sinon code ECRAN15 ; prefixe reglable par la correspondance),
///    en gardant son heure (OffsetMs) et son timing ;
/// 2) avec la base mAirList d'origine : une horloge importee de mAirList (code = nom du modele d'heure) sans aucun creneau Ecran recoit un
///    creneau Ecran a la place de chacun de ses AllFromSubPlaylist d'origine, apres le creneau issu de l'element qui le precedait (enchaine,
///    comme dans mAirList).
/// Les autres creneaux ne changent pas ; une horloge deja dotee d'un creneau Ecran n'est pas touchee (ni conversion, ni ajout). Tout est
/// ecrit dans le rapport.
/// </summary>
public sealed class ScreenSlotConverter
{
    private readonly Func<RadioDbContext> _db;
    private readonly ILogger _log;

    public ScreenSlotConverter(Func<RadioDbContext> db, ILogger? log = null) { _db = db; _log = log ?? NullLogger.Instance; }

    /// <param name="source">Base mAirList d'origine (null : conversion des AdBreak seulement).</param>
    /// <param name="mapping">Correspondance mAirList (listes d'ecran imposees, prefixe des codes) ; null = regles par nom integrees.</param>
    public async Task<ScreenSlotReport> RunAsync(int stationId, IMairListSource? source, bool dryRun = false, MairListMapping? mapping = null, CancellationToken ct = default)
    {
        mapping ??= new MairListMapping();
        var report = new ScreenSlotReport { DryRun = dryRun };
        var sched = new SchedulingService(_db, _log);
        var lists = (await sched.GetListsAsync(stationId, ct)).Where(l => !l.IsMain).ToList();
        var clocks = (await sched.GetClocksAsync(stationId, ct)).Where(c => c.LogListId == LogListDto.MainId).ToList();
        report.MainClocks = clocks.Count;
        bool mainBookings = await HasMainListBookingsAsync(stationId, ct);
        if (mainBookings) report.Warnings.Add("des campagnes en cours réservent la liste principale : ses créneaux Écran pub (AdBreak) sont gardés tels quels");

        MairListSnapshot? snapshot = source is null ? null : await source.LoadAsync(ct);
        var templates = snapshot?.Templates.GroupBy(t => MairListImporter.Slug(t.Name)).ToDictionary(g => g.Key, g => g.First(), StringComparer.OrdinalIgnoreCase);

        foreach (var clock in clocks)
        {
            var slots = clock.Slots.OrderBy(s => s.Position).ToList();
            var lines = new List<string>();
            int converted = 0, added = 0;

            // Horloge deja dotee d'un creneau Ecran (a la main, ou par un passage precedent) : on n'y touche pas du tout.
            if (slots.Any(x => x.Kind == ClockSlotKind.ListInsert))
            {
                report.AlreadyEquipped++;
                report.Lines.Add($"{clock.Code} « {clock.Name} »");
                report.Lines.Add("  = déjà dotée d'un créneau Écran : inchangée");
                continue;
            }

            // 1) Ecran pub de liste principale sans campagne → creneau Ecran vers la liste de sa minute.
            for (int i = 0; i < slots.Count; i++)
            {
                var s = slots[i];
                if (s.Kind != ClockSlotKind.AdBreak) continue;
                string was = $"créneau {i + 1} « {s.Label ?? "Écran pub"} » (écran pub{(s.Timing != 0 ? $", {TimingText(s.Timing)} {Clock(s.OffsetMs)}" : ", enchaîné")})";
                if (mainBookings) { lines.Add($"  = {was} : gardé, des campagnes réservent la liste principale"); continue; }
                if (s.Timing == 0 && s.OffsetMs == 0) { lines.Add($"  ? {was} : sans heure, liste d'écran indéterminée : gardé tel quel"); continue; }
                int minute = s.OffsetMs / 60_000;
                var list = lists.FirstOrDefault(l => l.InsertOffsetMin == minute) ?? lists.FirstOrDefault(l => l.Code.Equals($"{mapping.ScreenCodePrefix}{minute:00}", StringComparison.OrdinalIgnoreCase));
                if (list is null) { lines.Add($"  ? {was} : aucune liste d'écran à la minute {minute} : gardé tel quel"); continue; }
                if (slots.Any(x => x.Kind == ClockSlotKind.ListInsert && x.LogListId == list.Id)) { lines.Add($"  ? {was} : l'écran « {list.Name} » est déjà placé dans l'horloge : gardé tel quel"); continue; }
                slots[i] = s with { Kind = ClockSlotKind.ListInsert, LogListId = list.Id, Label = string.IsNullOrWhiteSpace(s.Label) || s.Label == "Écran" ? list.Name : s.Label, MaxItems = null, MediaItemId = null, MusicTemplateId = null };
                lines.Add($"  ~ {was} → Écran « {list.Name} » ({list.Code}), {(s.Timing != 0 ? $"{TimingText(s.Timing)} {Clock(s.OffsetMs)}" : "enchaîné")}");
                converted++;
            }

            // 2) Positions des AllFromSubPlaylist d'origine (horloge importee de mAirList, sans creneau Ecran).
            bool equipped = slots.Any(x => x.Kind == ClockSlotKind.ListInsert);
            if (templates is not null && templates.TryGetValue(clock.Code, out var template))
            {
                if (equipped) lines.Add("  = créneaux Écran en place après conversion : positions mAirList non ajoutées");
                else
                {
                    foreach (var p in ScreenPositions(template, snapshot!))
                    {
                        var list = ListForSubplaylist(p.Subplaylist, lists, mapping);
                        if (list is null) { report.Warnings.Add($"{clock.Code} : sous-playlist « {p.Subplaylist.Name} » sans liste d'écran importée, créneau non ajouté"); continue; }
                        int at = FindAnchor(slots, p);
                        if (at < 0) { report.Warnings.Add($"{clock.Code} : position de l'écran « {list.Name} » introuvable (créneaux modifiés depuis l'import), créneau non ajouté"); continue; }
                        var slot = new ClockSlotDto(0, at, ClockSlotKind.ListInsert, p.Subplaylist.Name.Trim(), 0, 0, null, null, new PickSourceDto(null, null, null, null, null, null, null, null), null, null, 1, list.Id);
                        slots.Insert(at, slot);
                        string after = at > 0 ? $"après le créneau {at} « {slots[at - 1].Label ?? slots[at - 1].Kind.ToString()} »" : "en tête d'horloge";
                        lines.Add($"  + Écran « {list.Name} » ({list.Code}) {after}, enchaîné (comme l'AllFromSubPlaylist de mAirList)");
                        added++;
                    }
                }
            }
            else if (templates is not null && !equipped && converted == 0) lines.Add("  = horloge sans modèle mAirList du même nom : inchangée");

            if (converted + added > 0)
            {
                report.ClocksChanged++;
                report.Converted += converted;
                report.Added += added;
                if (!dryRun)
                {
                    var dto = clock with { Slots = slots.Select((s, i) => s with { Position = i }).ToList() };
                    await sched.SaveClockAsync(dto, ct);
                }
            }
            if (lines.Count > 0)
            {
                report.Lines.Add($"{clock.Code} « {clock.Name} »");
                report.Lines.AddRange(lines);
            }
        }
        _log.LogInformation("Créneaux Écran station {Station} : {Summary}", stationId, report.Summary);
        return report;
    }

    private static string TimingText(int timing) => timing == 1 ? "heure fixe" : "heure souple";
    private static string Clock(int ms) => $"{ms / 60_000:00}:{ms / 1000 % 60:00}";

    /// <summary>Une campagne active et pas terminee reserve-t-elle la liste principale (ecran 0) ?</summary>
    private async Task<bool> HasMainListBookingsAsync(int stationId, CancellationToken ct)
    {
        using var db = _db();
        var station = await db.Stations.AsNoTracking().FirstOrDefaultAsync(s => s.Id == stationId, ct) ?? throw new ArgumentException($"Station #{stationId} inconnue");
        var today = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(DateTime.UtcNow, GridResolver.FindTimeZone(station.TimeZone)));
        return await db.AdCampaigns.AsNoTracking().AnyAsync(c => c.StationId == stationId && c.IsActive && c.EndDate >= today && c.Slots.Any(s => s.LogListId == LogListDto.MainId), ct);
    }

    /// <summary>
    /// Liste d'ecran creee par l'import pour une sous-playlist : celle du code donne par la correspondance (imposee, ou prefixe + minute lue
    /// dans le nom : « Ecran pub H15 » → ECRAN15), sinon celle de meme nom, sinon la seule liste inseree a cette minute.
    /// </summary>
    private static LogListDto? ListForSubplaylist(MlSubplaylist sp, IReadOnlyList<LogListDto> lists, MairListMapping mapping)
    {
        var (code, minute, _) = mapping.ScreenFor(sp);
        return lists.FirstOrDefault(l => l.Code.Equals(code, StringComparison.OrdinalIgnoreCase))
            ?? lists.FirstOrDefault(l => l.Name.Trim().Equals(sp.Name.Trim(), StringComparison.OrdinalIgnoreCase))
            ?? (minute is { } mn && lists.Count(l => l.InsertOffsetMin == mn) == 1 ? lists.Single(l => l.InsertOffsetMin == mn) : null);
    }

    /// <summary>Signature d'un creneau issu de l'import mAirList : nature et libelle, tels que l'importateur les ecrit.</summary>
    internal sealed record SlotKey(ClockSlotKind Kind, string? Label);

    /// <summary>Un AllFromSubPlaylist du modele : la sous-playlist et les creneaux importes juste avant et juste apres lui (null en bord).</summary>
    internal sealed record ScreenPosition(MlSubplaylist Subplaylist, SlotKey? Before, int BeforeOccurrence, SlotKey? After, int AfterOccurrence);

    /// <summary>
    /// Rejoue la structure du modele d'heure comme l'importateur (ADR-0032) pour situer chaque AllFromSubPlaylist entre deux creneaux importes,
    /// designes par leur nature, leur libelle et leur rang parmi les creneaux de meme signature.
    /// </summary>
    internal static List<ScreenPosition> ScreenPositions(MlTemplate template, MairListSnapshot s)
    {
        var result = new List<ScreenPosition>();
        XDocument doc;
        try { doc = XDocument.Parse(template.Xml); } catch (Exception) { return result; }
        var folders = s.Folders.ToDictionary(f => f.Idx);
        var items = s.Items.ToDictionary(i => i.Idx);
        var keys = new List<SlotKey>();
        var pending = new List<(MlSubplaylist Sp, int Index)>();
        foreach (var e in doc.Root!.Elements("DBTemplateItem"))
        {
            string cls = (string?)e.Attribute("Class") ?? "";
            int block = int.TryParse((string?)e.Attribute("Block"), out int bb) ? bb : 1;
            double dur = double.TryParse((string?)e.Attribute("Duration"), NumberStyles.Float, CultureInfo.InvariantCulture, out var d) ? d : 0;
            SlotKey? key = cls switch
            {
                "StartOfHour" or "EndOfHour" => new SlotKey(ClockSlotKind.Marker, (string?)e.Attribute("ItemTitle")),
                "Random" => long.TryParse((string?)e.Attribute("Folder"), out var f) && folders.TryGetValue(f, out var folder)
                    ? new SlotKey(dur > 0 ? ClockSlotKind.Fill : ClockSlotKind.Pick, folder.Name.Trim()) : null,
                "Specific" => long.TryParse((string?)e.Attribute("Item"), out var it) && items.TryGetValue(it, out var item) ? new SlotKey(ClockSlotKind.Item, item.Title) : null,
                "MusicBlock" => new SlotKey(ClockSlotKind.Fill, $"Bloc {block}"),
                "MusicFill" => new SlotKey(ClockSlotKind.Fill, $"Bloc {block} (fin d'heure)"),
                "Advertising" => new SlotKey(ClockSlotKind.AdBreak, "Écran"),
                "External" => new SlotKey(ClockSlotKind.AutoHook, null),
                _ => null,
            };
            if (cls is "AllFromSubPlaylist" or "SubPlaylistContainer")
            {
                long sp = long.TryParse((string?)e.Attribute("SubPlaylist"), out var x) ? x : 0;
                if (s.Subplaylists.FirstOrDefault(p => p.Idx == sp) is { } spl) pending.Add((spl, keys.Count));
                continue;
            }
            if (key is not null) keys.Add(key);
        }
        foreach (var (sp, index) in pending)
        {
            SlotKey? before = index > 0 ? keys[index - 1] : null;
            SlotKey? after = index < keys.Count ? keys[index] : null;
            int beforeRank = before is null ? 0 : keys.Take(index - 1).Count(k => Same(k, before));
            int afterRank = after is null ? 0 : keys.Take(index).Count(k => Same(k, after));
            result.Add(new ScreenPosition(sp, before, beforeRank, after, afterRank));
        }
        return result;
    }

    private static bool Same(SlotKey a, SlotKey b) => a.Kind == b.Kind && string.Equals(a.Label?.Trim(), b.Label?.Trim(), StringComparison.OrdinalIgnoreCase);
    private static bool Matches(ClockSlotDto slot, SlotKey key) => slot.Kind == key.Kind && (key.Label is null || string.Equals(slot.Label?.Trim(), key.Label.Trim(), StringComparison.OrdinalIgnoreCase));

    /// <summary>Indice d'insertion : juste apres le creneau importe qui precedait l'ecran, sinon juste avant celui qui le suivait ; -1 si aucun n'est retrouve.</summary>
    internal static int FindAnchor(IReadOnlyList<ClockSlotDto> slots, ScreenPosition p)
    {
        if (p.Before is { } before)
        {
            var hits = slots.Select((s, i) => (s, i)).Where(x => Matches(x.s, before)).Select(x => x.i).ToList();
            if (p.BeforeOccurrence < hits.Count) return hits[p.BeforeOccurrence] + 1;
        }
        if (p.After is { } after)
        {
            var hits = slots.Select((s, i) => (s, i)).Where(x => Matches(x.s, after)).Select(x => x.i).ToList();
            if (p.AfterOccurrence < hits.Count) return hits[p.AfterOccurrence];
        }
        return p.Before is null && p.After is null ? 0 : -1;
    }
}
