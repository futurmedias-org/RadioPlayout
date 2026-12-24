using Microsoft.EntityFrameworkCore;
using Radio.Server.Data;

namespace Radio.Server.Core.Alerts;

/// <summary>Un webhook tel que l'administration le voit : jamais l'adresse en clair, seulement sa forme masquee.</summary>
public sealed record AlertWebhookView(int Id, string Name, string MaskedUrl, bool UrlValid, bool IsEnabled, IReadOnlyList<string> Stations, IReadOnlyList<string> Events,
    AlertSeverity MinSeverity, int GroupSeconds, DateTime UpdatedAtUtc);

/// <summary>Saisie de l'administration. <paramref name="Url"/> nulle ou vide : garder l'adresse enregistree. <paramref name="Stations"/> vide : toutes.</summary>
public sealed record AlertWebhookInput(string Name, string? Url, bool IsEnabled, IReadOnlyList<string> Stations, IReadOnlyList<string> Events, AlertSeverity MinSeverity, int GroupSeconds);

/// <summary>
/// Webhooks d'alerte en base (ADR-0053) : lecture sans le secret, enregistrement valide. Erreurs : <see cref="ArgumentException"/> (saisie), dont le message
/// ne recopie jamais l'adresse saisie.
/// </summary>
public sealed class AlertWebhookService
{
    public const int MinGroupSeconds = 30;
    public const int MaxGroupSeconds = 3600;
    public const int DefaultGroupSeconds = 300;
    public const string InvalidUrlMessage = "Adresse refusée : il faut l'adresse complète d'un webhook Discord (https://discord.com/api/webhooks/…), copiée depuis les réglages du salon.";
    public const string AddressInNameMessage = "Le nom ne doit pas contenir d'adresse : collez-la dans le champ Adresse.";

    private readonly Func<RadioDbContext> _db;

    /// <summary>Le nom passe au journal et a l'audit : l'adresse collee au mauvais endroit n'y entre pas.</summary>
    public static bool LooksLikeAddress(string? name)
        => name is not null && (name.Contains("://", StringComparison.Ordinal) || name.Contains("/webhooks/", StringComparison.OrdinalIgnoreCase));

    public AlertWebhookService(Func<RadioDbContext> db) => _db = db;

    public async Task<List<AlertWebhookView>> ListAsync(CancellationToken ct = default)
    {
        using var db = _db();
        return (await db.AlertWebhooks.AsNoTracking().OrderBy(w => w.Name).ToListAsync(ct)).Select(ToView).ToList();
    }

    public async Task<AlertWebhookView?> GetAsync(int id, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.AlertWebhooks.AsNoTracking().FirstOrDefaultAsync(w => w.Id == id, ct);
        return row is null ? null : ToView(row);
    }

    /// <summary>Adresse enregistree d'un webhook, validee a nouveau ; null si inconnu ou non valide. A ne donner qu'au client HTTP.</summary>
    public async Task<DiscordWebhookUrl?> ResolveUrlAsync(int id, CancellationToken ct = default)
    {
        using var db = _db();
        string? stored = await db.AlertWebhooks.AsNoTracking().Where(w => w.Id == id).Select(w => w.Url).FirstOrDefaultAsync(ct);
        return DiscordWebhookUrl.TryParse(stored, out var url) ? url : null;
    }

    /// <summary>Cree (id 0) ou modifie un webhook. Rend la vue et le fait que l'adresse a change.</summary>
    public async Task<(AlertWebhookView View, bool UrlChanged)> SaveAsync(int id, AlertWebhookInput input, CancellationToken ct = default)
    {
        string name = (input.Name ?? "").Trim();
        if (name.Length == 0) throw new ArgumentException("Donnez un nom au webhook (le salon, par exemple).");
        if (name.Length > 128) throw new ArgumentException("Nom de 128 caractères au plus.");
        if (LooksLikeAddress(name)) throw new ArgumentException(AddressInNameMessage);
        DiscordWebhookUrl? url = null;
        if (!string.IsNullOrWhiteSpace(input.Url) && !DiscordWebhookUrl.TryParse(input.Url, out url)) throw new ArgumentException(InvalidUrlMessage);
        if (input.GroupSeconds is < MinGroupSeconds or > MaxGroupSeconds) throw new ArgumentException($"Délai de regroupement de {MinGroupSeconds} à {MaxGroupSeconds} secondes.");
        if (!Enum.IsDefined(input.MinSeverity)) throw new ArgumentException("Gravité inconnue.");
        var events = AlertEvents.All.Where(e => input.Events.Contains(e.Key)).Select(e => e.Key).ToList();
        if (events.Count == 0) throw new ArgumentException("Choisissez au moins un événement.");
        string stations = string.Join(',', input.Stations.Select(c => c.Trim()).Where(c => c.Length > 0).Distinct(StringComparer.OrdinalIgnoreCase));
        if (stations.Length > 2048) throw new ArgumentException("Trop de stations : choisissez « Toutes les stations ».");

        using var db = _db();
        if (await db.AlertWebhooks.AnyAsync(w => w.Id != id && w.Name == name, ct)) throw new ArgumentException($"Un webhook s'appelle déjà « {name} ».");
        AlertWebhookRow? row;
        if (id > 0)
        {
            row = await db.AlertWebhooks.FirstOrDefaultAsync(w => w.Id == id, ct) ?? throw new ArgumentException("Webhook introuvable : actualisez la page.");
        }
        else
        {
            if (url is null) throw new ArgumentException(InvalidUrlMessage);
            row = new AlertWebhookRow();
            db.AlertWebhooks.Add(row);
        }
        bool urlChanged = url is not null && url.Secret != row.Url;
        if (url is not null) row.Url = url.Secret;
        row.Name = name;
        row.IsEnabled = input.IsEnabled;
        row.Stations = stations;
        row.Events = AlertEvents.ToStored(events);
        row.MinSeverity = input.MinSeverity;
        row.GroupSeconds = input.GroupSeconds;
        row.UpdatedAtUtc = DateTime.UtcNow;
        await db.SaveChangesAsync(ct);
        return (ToView(row), urlChanged);
    }

    public async Task<AlertWebhookView?> DeleteAsync(int id, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.AlertWebhooks.FirstOrDefaultAsync(w => w.Id == id, ct);
        if (row is null) return null;
        db.AlertWebhooks.Remove(row);
        await db.SaveChangesAsync(ct);
        return ToView(row);
    }

    /// <summary>Texte d'audit : ce qui est regle et le fait que l'adresse change, jamais l'adresse.</summary>
    public static string AuditText(AlertWebhookView w, bool urlChanged, bool created)
        => $"{w.Name} : {(w.IsEnabled ? "actif" : "désactivé")}, stations {(w.Stations.Count == 0 ? "toutes" : string.Join(",", w.Stations))}, événements {string.Join(",", w.Events)}, "
            + $"gravité minimale {AlertEvents.SeverityLabel(w.MinSeverity)}, regroupement {w.GroupSeconds} s{(urlChanged ? " · adresse modifiée" : "")}{(created ? " (création)" : "")}";

    private static AlertWebhookView ToView(AlertWebhookRow r) => new(r.Id, r.Name, DiscordWebhookUrl.Mask(r.Url), DiscordWebhookUrl.TryParse(r.Url, out _), r.IsEnabled,
        AlertRule.SplitList(r.Stations).ToList(), AlertEvents.ChosenBy(r.Events).ToList(), r.MinSeverity, r.GroupSeconds, r.UpdatedAtUtc);
}
