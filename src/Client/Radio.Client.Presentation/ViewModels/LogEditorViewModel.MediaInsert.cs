using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Ou des elements de la mediatheque iront dans une heure : position (rang dans l'heure) et, si elle a ete recalee au bord d'un ecran, la phrase qui le dit.</summary>
public sealed record LogMediaPlace(LogHourViewModel Hour, int Position, string? Notice);

/// <summary>Resultat d'une insertion de plusieurs elements : combien sont entres, et le refus du premier qui n'est pas entre (null : tous).</summary>
public sealed record LogMediaInsertOutcome(int Inserted, string? Refusal);

/// <summary>
/// Composer une heure depuis la mediatheque : la fenetre « Ajouter des éléments » (Inser) et le glisser-deposer de titres dans la
/// liste du jour. Regles propres a ces gestes, dans des methodes a part : l'heure doit etre l'heure choisie, planifiee et pas encore passee ; un
/// element n'est jamais pose au milieu d'un ecran pub integre (il va au bord le plus proche) ; plusieurs elements gardent leur ordre.
/// </summary>
public sealed partial class LogEditorViewModel
{
    /// <summary>
    /// Pourquoi rien ne peut entrer dans <paramref name="hour"/> par la mediatheque (null : l'insertion est possible). Ecrit tel quel apres
    /// « Dépôt refusé : » ou « Insertion refusée : ».
    /// </summary>
    public string? MediaInsertRefusal(LogHourViewModel? hour)
    {
        if (hour is null) return "choisissez d'abord une heure";
        if (!hour.IsGenerated) return $"heure {hour.Label} non générée : régénérez-la d'abord";
        if (!HourNotPast(hour)) return $"heure {hour.Label} passée";
        // Heure chargee : son LOG se modifie face a un serveur 1.35 ; la playlist d'antenne ne suit qu'a « Recharger l'heure ».
        if (hour.IsLoaded && !hour.LoadedEditable) return $"heure {hour.Label} chargée dans la playlist : elle se modifie à l'antenne";
        if (!hour.IsLogEditable) return $"heure {hour.Label} non modifiable";
        if (!ReferenceEquals(hour, SelectedHour)) return $"autre heure : cliquez d'abord dans l'heure {hour.Label}";
        if (IsBusy) return "modification en cours, réessayez dans un instant";
        return null;
    }

    /// <summary>
    /// Place d'une insertion avant la ligne de rang <paramref name="index"/> de l'heure (<paramref name="index"/> = nombre de lignes : en fin d'heure).
    /// Au milieu d'un ecran pub integre, la place va au bord le plus proche de l'ecran (avant lui a egalite) et la phrase le dit : l'ecran ne se
    /// coupe pas. La regle des ecrans elle-meme reste celle du serveur.
    /// </summary>
    public static LogMediaPlace PlaceIn(LogHourViewModel hour, int index)
    {
        var lines = hour.Lines;
        index = Math.Clamp(index, 0, lines.Count);
        string? notice = null;
        if (index > 0 && index < lines.Count && lines[index - 1].Dto.ScreenListId is { } screen && lines[index].Dto.ScreenListId == screen)
        {
            int start = index - 1, end = index;
            while (start > 0 && lines[start - 1].Dto.ScreenListId == screen) start--;
            while (end + 1 < lines.Count && lines[end + 1].Dto.ScreenListId == screen) end++;
            string name = lines[start].ScreenName is { Length: > 0 } n ? n : "écran pub";
            if (index - start <= end + 1 - index) { index = start; notice = $"placé avant l'écran « {name} », pour ne pas le couper"; }
            else { index = end + 1; notice = $"placé après l'écran « {name} », pour ne pas le couper"; }
        }
        return new LogMediaPlace(hour, PositionAt(hour, index), notice);
    }

    /// <summary>
    /// Place d'une insertion apres la ligne <paramref name="anchor"/> (null : en fin d'heure). Une ligne d'ecran pub choisie : apres tout l'ecran
    /// (« après la ligne » ne coupe pas l'ecran).
    /// </summary>
    public static LogMediaPlace PlaceAfter(LogHourViewModel hour, LogEntryViewModel? anchor)
    {
        int index = anchor is null ? hour.Lines.Count : IndexOf(hour, anchor) + 1;
        if (index <= 0) index = hour.Lines.Count;
        if (anchor?.Dto.ScreenListId is { } screen)
            while (index < hour.Lines.Count && hour.Lines[index].Dto.ScreenListId == screen) index++;
        return PlaceIn(hour, index);
    }

    /// <summary>« après « Titre » », « avant « Titre » » ou « en fin d'heure » : ou une place se trouve, en mots.</summary>
    public static string WhereText(LogMediaPlace place)
    {
        var lines = place.Hour.Lines;
        int index = lines.TakeWhile(l => l.Position < place.Position).Count();
        if (index >= lines.Count) return "en fin d'heure";
        if (index == 0) return "en début d'heure";
        var previous = lines[index - 1];
        if (previous.IsInScreen) return $"après l'écran « {(previous.ScreenName is { Length: > 0 } n ? n : "écran pub")} »";
        return "après " + TimeText.ItemQuoted(previous.Artist, previous.Title);
    }

    /// <summary>Place d'un depot avant (<paramref name="after"/> faux) ou apres la ligne <paramref name="entry"/> de la liste du jour ; null hors heure.</summary>
    public static LogMediaPlace? PlaceAt(LogEntryViewModel entry, bool after)
        => entry.Hour is { } hour && IndexOf(hour, entry) is >= 0 and var i ? PlaceIn(hour, i + (after ? 1 : 0)) : null;

    /// <summary>Un depot refuse le dit dans la ligne d'etat du LOG.</summary>
    public void SayDropRefusal(string reason) => SetStatus("Dépôt refusé : " + reason, true);

    private static int IndexOf(LogHourViewModel hour, LogEntryViewModel entry)
    {
        for (int i = 0; i < hour.Lines.Count; i++) if (hour.Lines[i].Id == entry.Id) return i;
        return -1;
    }

    /// <summary>Rang serveur de la place d'index <paramref name="index"/> (les rangs suivent l'ordre des lignes ; en fin : apres la derniere).</summary>
    private static int PositionAt(LogHourViewModel hour, int index)
        => index < hour.Lines.Count ? hour.Lines[index].Position : hour.Lines.Count == 0 ? 0 : hour.Lines[^1].Position + 1;

    /// <summary>
    /// Insere <paramref name="mediaIds"/> a la place donnee, dans cet ordre (chacun juste apres le precedent) ; le dernier insere devient la ligne
    /// choisie (une insertion suivante se pose apres lui). Un refus du serveur arrete la suite : ce qui est entre reste, et la phrase dit combien.
    /// </summary>
    public async Task<LogMediaInsertOutcome> InsertMediaRangeAsync(LogMediaPlace place, IReadOnlyList<long> mediaIds, IReadOnlyList<string>? labels = null)
    {
        if (mediaIds.Count == 0) return new LogMediaInsertOutcome(0, null);
        if (MediaInsertRefusal(place.Hour) is { } refused) { SetStatus("Insertion refusée : " + refused, true); return new LogMediaInsertOutcome(0, refused); }
        var hour = place.Hour;
        string where = WhereText(place);
        int inserted = 0;
        string? refusal = null;
        await RunAsync(async () =>
        {
            for (int i = 0; i < mediaIds.Count; i++)
            {
                int position = place.Position + i;
                LogHourDto dto;
                try { dto = await _store.InsertEntryAsync(_stationId, hour.HourStartUtc, position, mediaIds[i], ListId); }
                catch (Exception ex) { refusal = ex.Message; break; }
                var line = dto.Entries.FirstOrDefault(e => e.Position == Math.Min(position, dto.Entries.Count - 1));
                ApplyHour(dto, line?.Id);
                inserted++;
            }
        });
        string what = inserted > 1 ? $"{inserted} éléments ajoutés" : labels is { Count: > 0 } ? $"« {labels[0]} » ajouté" : "1 élément ajouté";
        if (refusal is not null)
            SetStatus(inserted == 0 ? "Insertion refusée : " + refusal : $"{inserted} sur {mediaIds.Count} ajoutés à l'heure {hour.Label} ; la suite est refusée : {refusal}", true);
        else
            SetStatus($"{what} à l'heure {hour.Label}, {where}" + (place.Notice is { } n ? $" ({n})" : ""), false);
        return new LogMediaInsertOutcome(inserted, refusal);
    }
}
