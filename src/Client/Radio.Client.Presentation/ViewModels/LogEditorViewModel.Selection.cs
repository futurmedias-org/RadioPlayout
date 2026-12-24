using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Selection de plusieurs lignes et retrait groupe dans Programmation › LOG (contrat 1.32, complement ADR-0011 du 2026-11-17).
/// La ligne choisie (<see cref="LogEditorViewModel.SelectedEntry"/>) reste la ligne courante ; la selection est l'ensemble des lignes marquees,
/// designees par leur numero (les lignes sont reconstruites apres chaque operation). Ctrl+clic ajoute ou enleve une ligne, Maj+clic et Maj+↑/↓
/// etendent depuis l'ancre, Ctrl+A prend toutes les lignes de l'heure choisie ; un clic simple revient a une seule ligne.
/// Le retrait d'une seule ligne ne change pas ; Remplacer, Monter et Descendre ne portent que sur une ligne et sont grises quand plusieurs sont choisies.
/// </summary>
public sealed partial class LogEditorViewModel
{
    private readonly HashSet<long> _marked = new();
    private long? _anchorId;
    private long? _currentId;
    private bool _extending;

    /// <summary>La selection a change (la vue marque les lignes).</summary>
    public event Action? MarksChanged;

    /// <summary>Lignes choisies, dans l'ordre de la journee (une ligne disparue apres une operation n'en fait plus partie).</summary>
    public IReadOnlyList<LogEntryViewModel> MarkedEntries => DayEntries.Where(e => _marked.Contains(e.Id)).ToList();
    public int MarkedCount => DayEntries.Count(e => _marked.Contains(e.Id));
    /// <summary>Plusieurs lignes choisies : « Retirer » les retire toutes, les gestes d'une seule ligne sont grises.</summary>
    public bool HasMultiSelection => MarkedCount > 1;
    public bool IsMarked(LogEntryViewModel entry) => _marked.Contains(entry.Id);

    /// <summary>
    /// Appele quand la ligne choisie change. Un choix ordinaire (clic, fleches) revient a une seule ligne. Pendant une relecture (chargement, synchronisation,
    /// F5, operation : <see cref="LogEditorViewModel.IsBusy"/>), la ligne choisie passe a vide, puis sur la premiere ligne de l'heure (repli de
    /// l'affichage), puis revient : rien de cela ne touche la selection, gardee par numero de ligne. La relecture finie,
    /// <see cref="ReconcileAfterReread"/> remet la ligne courante en accord avec elle.
    /// </summary>
    private void OnSelectionMoved(LogEntryViewModel? value)
    {
        if (_extending) return;
        if (IsBusy) return;
        if (value is not null && value.Id == _currentId) return;
        _currentId = value?.Id;
        _anchorId = value?.Id;
        _marked.Clear();
        if (value is not null) _marked.Add(value.Id);
        RaiseMarks();
    }

    /// <summary>
    /// Fin d'une relecture : les lignes marquees qui n'existent plus sont oubliees. La ligne courante revenue a sa place garde la selection ; si elle
    /// a disparu et que plusieurs lignes choisies restent, la premiere d'entre elles devient courante ; sinon (la relecture est allee ailleurs, ou il ne
    /// reste rien), on revient a la seule ligne que la relecture a choisie.
    /// </summary>
    private void ReconcileAfterReread()
    {
        var alive = DayEntries.Select(e => e.Id).ToHashSet();
        _marked.RemoveWhere(id => !alive.Contains(id));
        if (_anchorId is { } a && !alive.Contains(a)) _anchorId = null;
        if (SelectedEntry is { } current)
        {
            if (_marked.Contains(current.Id)) _currentId = current.Id;
            // La ligne courante a disparu et plusieurs lignes choisies restent : la premiere d'entre elles devient courante. Si elle existe toujours,
            // la relecture a choisi ailleurs (aller a une heure, une ligne) : on suit ce choix, une seule ligne.
            else if (_marked.Count > 1 && _currentId is { } was && !alive.Contains(was) && DayEntries.FirstOrDefault(e => _marked.Contains(e.Id)) is { } first) MoveCurrent(first);
            else { _marked.Clear(); _marked.Add(current.Id); _currentId = current.Id; _anchorId = current.Id; }
        }
        else _currentId = null;
        _anchorId ??= _currentId;
        RaiseMarks();
    }
    /// <summary>Clic simple sur la ligne courante alors que plusieurs lignes sont choisies : la liste ne change rien, on revient a cette seule ligne.</summary>
    public void PlainClick(LogEntryViewModel entry)
    {
        if (HasMultiSelection && ReferenceEquals(entry, SelectedEntry)) ClearMarks();
    }

    private void MoveCurrent(LogEntryViewModel entry)
    {
        _extending = true;
        try { SelectedEntry = entry; _currentId = entry.Id; }
        finally { _extending = false; }
    }

    private void RaiseMarks()
    {
        RemoveSelectedCommand.NotifyCanExecuteChanged();
        ReplaceSelectedCommand.NotifyCanExecuteChanged();
        MoveUpCommand.NotifyCanExecuteChanged();
        MoveDownCommand.NotifyCanExecuteChanged();
        OnPropertyChanged(nameof(MarkedCount));
        OnPropertyChanged(nameof(HasMultiSelection));
        OnPropertyChanged(nameof(RemoveLabel));
        OnPropertyChanged(nameof(RemoveHint));
        MarksChanged?.Invoke();
    }

    /// <summary>Lignes visibles de la journee (blocs deplies), dans l'ordre : une plage ne prend pas les lignes d'une heure repliee.</summary>
    private List<LogEntryViewModel> VisibleLines() => DayEntries.Where(e => e.Hour is null || e.Hour.IsExpanded).ToList();

    /// <summary>Ctrl+clic : la ligne entre dans la selection ou en sort ; elle devient l'ancre.</summary>
    public void ToggleMark(LogEntryViewModel entry)
    {
        if (!DayEntries.Contains(entry)) return;
        if (SelectedEntry is { } current && !_marked.Contains(current.Id)) _marked.Add(current.Id);
        if (_marked.Contains(entry.Id) && _marked.Count > 1)
        {
            _marked.Remove(entry.Id);
            _anchorId = entry.Id;
            if (ReferenceEquals(SelectedEntry, entry) && DayEntries.FirstOrDefault(e => _marked.Contains(e.Id)) is { } other) MoveCurrent(other);
        }
        else
        {
            _marked.Add(entry.Id);
            _anchorId = entry.Id;
            MoveCurrent(entry);
        }
        RaiseMarks();
    }

    /// <summary>Maj+clic : de l'ancre a la ligne visee (lignes visibles), qui devient la ligne courante.</summary>
    public void ExtendTo(LogEntryViewModel entry)
    {
        var lines = VisibleLines();
        int to = lines.IndexOf(entry);
        if (to < 0) return;
        int from = lines.FindIndex(e => e.Id == (_anchorId ?? SelectedEntry?.Id));
        if (from < 0) { from = to; _anchorId = entry.Id; }
        _marked.Clear();
        for (int i = Math.Min(from, to); i <= Math.Max(from, to); i++) _marked.Add(lines[i].Id);
        MoveCurrent(entry);
        RaiseMarks();
    }

    /// <summary>Maj+↑ / Maj+↓ : la ligne courante avance d'une ligne, la selection va de l'ancre jusqu'a elle.</summary>
    [RelayCommand]
    private void ExtendSelection(int delta)
    {
        var lines = VisibleLines();
        if (SelectedEntry is not { } current) return;
        int at = lines.IndexOf(current);
        if (at < 0) return;
        int next = Math.Clamp(at + Math.Sign(delta), 0, lines.Count - 1);
        _anchorId ??= current.Id;
        ExtendTo(lines[next]);
    }

    /// <summary>Ctrl+A : toutes les lignes de l'heure choisie (ecran pub compris : elles seront dites gardees a la confirmation).</summary>
    [RelayCommand]
    private void SelectAllInHour()
    {
        if (SelectedHour is not { Lines.Count: > 0 } hour) return;
        _marked.Clear();
        foreach (var l in hour.Lines) _marked.Add(l.Id);
        _anchorId = hour.Lines[0].Id;
        if (SelectedEntry is null || !ReferenceEquals(SelectedEntry.Hour, hour)) MoveCurrent(hour.Lines[0]);
        RaiseMarks();
    }

    /// <summary>Revient a la seule ligne courante (Échap dans la liste, apres un retrait groupe).</summary>
    public void ClearMarks()
    {
        _marked.Clear();
        if (SelectedEntry is { } e) { _marked.Add(e.Id); _anchorId = e.Id; _currentId = e.Id; }
        RaiseMarks();
    }

    // ------------------------------------------------------------------ retrait groupe

    /// <summary>Raison pour laquelle une ligne choisie ne partira pas (regle partagee avec le serveur), null si elle part.</summary>
    private string? KeepReason(LogEntryViewModel e) => LogBulkRemoval.Refusal(e.Dto, e.Hour?.State ?? (SelectedHour?.State ?? 0), _utcNow());

    private bool CanRemoveMarked() => !IsBusy && _store.SupportsBulkRemoval && MarkedEntries.Any(e => KeepReason(e) is null);

    /// <summary>« Retirer » : une ligne, ou toutes les lignes choisies (Suppr).</summary>
    private bool CanRemoveSelection() => HasMultiSelection ? CanRemoveMarked() : IsScreenSelection ? CanRemoveScreenSelection() : CanEditEntry();

    /// <summary>Libelle du bouton : « Retirer », « Retirer 5 lignes ».</summary>
    public string RemoveLabel => HasMultiSelection ? $"Retirer {MarkedCount} lignes" : SingleRemoveLabel; // un ecran choisi : son geste

    /// <summary>Infobulle du bouton, et raison quand il est grise avec plusieurs lignes choisies.</summary>
    public string RemoveHint
    {
        get
        {
            if (!HasMultiSelection) return SingleRemoveHint; // ligne, ligne d'ecran ou en-tete d'ecran
            if (!_store.SupportsBulkRemoval) return char.ToUpperInvariant(LogBulkRemoval.TooOld[0]) + LogBulkRemoval.TooOld[1..];
            var marked = MarkedEntries;
            if (marked.All(e => KeepReason(e) is not null))
                return "Aucune des lignes choisies ne peut être retirée : " + string.Join(", ", marked.Select(KeepReason).Distinct()) + ".";
            return $"Retirer les {marked.Count} lignes choisies (Suppr, confirmation qui dit lesquelles restent et pourquoi)";
        }
    }

    /// <summary>Nom d'une ligne dans une confirmation : « Artiste — Titre », « Voix à enregistrer · VT après l'ouverture » pour un emplacement vide.</summary>
    private static string LineName(LogEntryViewModel e) => e.IsEmptyVoiceSlot && e.SlotLabel.Length > 0 ? $"Voix à enregistrer · {e.SlotLabel}" : e.Label;

    /// <summary>« 5 lignes choisies · 14:00 et 15:00 » (barre d'actions).</summary>
    public string MarkedText
    {
        get
        {
            var marked = MarkedEntries;
            var hours = marked.Select(e => e.Hour?.Label).OfType<string>().Distinct().ToList();
            return $"{marked.Count} lignes choisies" + (hours.Count > 0 ? " · " + LogBulkRemoval.Hours(hours) : "");
        }
    }

    /// <summary>
    /// Retire toutes les lignes choisies apres une confirmation qui dit combien, lesquelles et dans quelles heures, et ce qui restera et pourquoi.
    /// Seules les lignes annoncees comme retirees sont envoyees ; le serveur tranche (son heure, son etat) et dit ce qu'il a garde. Sans reponse,
    /// le poste relit le log et dit ce qu'il y trouve : jamais « refusé ».
    /// </summary>
    private async Task RemoveMarkedAsync()
    {
        if (!_store.SupportsBulkRemoval) { SetStatus(char.ToUpperInvariant(LogBulkRemoval.TooOld[0]) + LogBulkRemoval.TooOld[1..], true); return; }
        var marked = MarkedEntries;
        var go = marked.Where(e => KeepReason(e) is null).ToList();
        var stay = marked.Where(e => KeepReason(e) is not null).Select(e => (e.Hour?.Label ?? "", LineName(e), KeepReason(e)!)).ToList();
        if (go.Count == 0) { SetStatus(RemoveHint, true); return; }
        var byHour = go.GroupBy(e => e.Hour?.Label ?? "").Select(g => (g.Key, (IReadOnlyList<string>)g.Select(LineName).ToList())).ToList();
        var hourLabels = byHour.Select(h => h.Key).Where(k => k.Length > 0).ToList();
        if (!await _dialogs.ConfirmAsync(LogBulkRemoval.Question(go.Count, hourLabels), LogBulkRemoval.Detail(byHour, stay) + SpotsSentence(go),
                go.Count == 1 ? "Retirer 1 ligne" : $"Retirer {go.Count} lignes", ConfirmSeverity.Destructive, "Garder les lignes"))
            return;
        var ids = go.Select(e => e.Id).ToList();
        var first = go[0];
        int firstPosition = first.Position;
        var firstHour = first.Hour?.HourStartUtc;
        string? title = null, said = null;
        await RunAsync(async () =>
        {
            LogEntriesRemovalDto done;
            try { done = await _store.RemoveEntriesAsync(_stationId, ids); }
            catch (LogRemovalUnknownException)
            {
                // Peut-etre retirees : le log relu le dit, ligne par ligne.
                await LoadAsync(firstHour);
                bool reread = !HasError;
                int left = reread ? ids.Count(id => DayEntries.Any(e => e.Id == id)) : -1;
                ClearMarks();
                if (left != 0) title = "Retrait : pas de réponse du serveur";
                said = !reread ? $"Le serveur ne répond pas : les {ids.Count} lignes sont peut-être retirées. Le log n'a pas pu être relu ; vérifiez-le avant de recommencer."
                    : left == 0 ? $"Le serveur n'a pas répondu à temps, mais le log relu le confirme : les {ids.Count} lignes sont retirées."
                    : left == ids.Count ? $"Le serveur n'a pas répondu à temps. Les {ids.Count} lignes sont toujours dans le log relu : recommencez si elles doivent partir."
                    : $"Le serveur n'a pas répondu à temps. Le log relu montre {ids.Count - left} ligne(s) retirée(s) et {left} toujours là : vérifiez avant de recommencer.";
                SetStatus(said, left != 0);
                return;
            }
            catch (NotSupportedException ex)
            {
                SetStatus(char.ToUpperInvariant(ex.Message[0]) + ex.Message[1..] + " Rien n'a été retiré.", true);
                return;
            }
            foreach (var h in done.Hours) ApplyHour(h);
            // Une heure ecrite que le serveur n'a pas pu relire (panne apres l'ecriture) : le poste relit la journee.
            if (done.Removed.Select(r => r.HourStartUtc).OfType<DateTime>().Distinct().Any(t => done.Hours.All(h => h.HourStartUtc != t))) await LoadAsync(firstHour);
            // La ligne courante : celle qui a pris la place de la premiere ligne retiree.
            if (firstHour is { } fh && Hours.FirstOrDefault(h => h.HourStartUtc == fh) is { Lines.Count: > 0 } hour)
            {
                if (!ReferenceEquals(SelectedHour, hour)) SelectedHour = hour;
                SelectedEntry = hour.Lines[Math.Min(firstPosition, hour.Lines.Count - 1)];
            }
            ClearMarks();
            var hoursDone = done.Removed.Select(r => r.HourStartUtc).OfType<DateTime>().Distinct()
                .Select(t => Hours.FirstOrDefault(h => h.HourStartUtc == t)?.Label).OfType<string>().ToList();
            string removed = done.Removed.Count switch
            {
                0 => "Aucune ligne retirée",
                1 => "1 ligne retirée" + (hoursDone.Count > 0 ? $" ({LogBulkRemoval.Hours(hoursDone)})" : ""),
                var n => $"{n} lignes retirées" + (hoursDone.Count > 0 ? $" ({LogBulkRemoval.Hours(hoursDone)})" : ""),
            };
            if (done.Kept.Count == 0) { SetStatus(removed, false); return; }
            // Le serveur a garde des lignes annoncees comme retirees : il dit pourquoi, et la phrase s'ecrit en entier.
            var kept = done.Kept.Select(k => (Label(k.HourStartUtc), KeptName(k), k.Reason ?? LogBulkRemoval.KeptUnknown)).ToList();
            said = removed + ". " + LogBulkRemoval.KeptSentence(kept, done: true);
            title = removed;
            SetStatus(said, done.Removed.Count == 0);
        });
        if (title is not null) await _dialogs.InfoAsync(title, said!);

        string Label(DateTime? hourUtc) => hourUtc is { } t ? Hours.FirstOrDefault(h => h.HourStartUtc == t)?.Label ?? "" : "";
        string KeptName(LogEntryRemovalLineDto k)
            => (marked.FirstOrDefault(e => e.Id == k.EntryId) is { } m ? LineName(m) : null) ?? (k.Title.Length > 0 ? TimeText.ItemLabel(k.Artist, k.Title) : $"ligne n° {k.EntryId}");
    }

    /// <summary>
    /// Liste d'un ecran pub affichee (selecteur LISTE) : les spots qui partent et leur campagne (« PUB · Nom » ecrit par la generation), et ce que
    /// deviennent les campagnes. Vide dans la liste principale ou sans spot.
    /// </summary>
    private string SpotsSentence(IReadOnlyList<LogEntryViewModel> go)
    {
        if (ListId == LogListDto.MainId) return "";
        var spots = go.Where(e => e.Dto.Kind == ItemKind.Ad).ToList();
        if (spots.Count == 0) return "";
        static string Campaign(LogEntryViewModel e) => e.Source.StartsWith("PUB · ", StringComparison.Ordinal) && e.Source.Length > 6 ? $" (campagne « {e.Source[6..]} »)" : "";
        var named = spots.Take(LogBulkRemoval.Shown).Select(e => $"« {e.Label} »{Campaign(e)}").ToList();
        int more = spots.Count - named.Count;
        string tail = more switch { 0 => "", 1 => " et 1 autre", _ => $" et {more} autres" };
        string what = spots.Count == 1 ? "1 spot quitte" : $"{spots.Count} spots quittent";
        return $" Écran « {ListName} » : {what} l'écran, {string.Join(", ", named)}{tail}. Les campagnes gardent leurs réservations : le relevé comptera un passage de moins.";
    }
}
