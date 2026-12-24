using System.Text.Json;
using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>
/// File d'as-run durable cote client (JSON Lines). En studio local sans serveur, les passages sont journalises
/// ici et pousses au retour du lien. Idempotent grace a ClientKey (deduplique cote serveur).
/// </summary>
public sealed class OfflineAsRunQueue
{
    private readonly string _file;
    private readonly object _gate = new();

    public OfflineAsRunQueue(string file)
    {
        _file = file;
        Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(file))!);
    }

    public void Enqueue(AsRunDto item)
    {
        lock (_gate) File.AppendAllText(_file, JsonSerializer.Serialize(item, ClientJournalJson.Default.AsRunDto) + "\n");
    }

    public IReadOnlyList<AsRunDto> Pending()
    {
        lock (_gate)
        {
            if (!File.Exists(_file)) return Array.Empty<AsRunDto>();
            var list = new List<AsRunDto>();
            foreach (var line in File.ReadAllLines(_file))
            {
                if (string.IsNullOrWhiteSpace(line)) continue;
                try { var d = JsonSerializer.Deserialize(line, ClientJournalJson.Default.AsRunDto); if (d is not null) list.Add(d); }
                catch (JsonException) { /* ligne tronquee (coupure pendant l'ecriture) : ignoree */ }
            }
            return list;
        }
    }

    public int Count => Pending().Count;

    /// <summary>Retire les entrees acquittees par le serveur.</summary>
    public void Ack(IEnumerable<string> clientKeys)
    {
        var acked = clientKeys.ToHashSet(StringComparer.Ordinal);
        lock (_gate)
        {
            var remaining = Pending().Where(p => !acked.Contains(p.ClientKey)).ToList();
            string tmp = _file + ".tmp";
            File.WriteAllLines(tmp, remaining.Select(r => JsonSerializer.Serialize(r, ClientJournalJson.Default.AsRunDto)));
            File.Move(tmp, _file, overwrite: true);
        }
    }
}
