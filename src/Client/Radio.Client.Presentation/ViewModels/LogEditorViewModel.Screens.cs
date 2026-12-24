using CommunityToolkit.Mvvm.ComponentModel;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shortcuts;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Ecrans pub dans une heure du LOG (contrat 1.34, complement ADR-0026 du 2026-11-17). Un ecran integre est un bloc (lignes
/// consecutives du meme ecran, habillage compris, <see cref="ScreenBlocks"/>), choisi par son en-tete ou par une de ses lignes :
/// <list type="bullet">
/// <item>Suppr / « Retirer » : en-tete → l'ecran entier de cette heure (contrat 1.29) ; ligne → la ligne, de l'ecran, pour cette heure (1.34). Le
/// dernier spot propose de retirer l'ecran entier (Q2).</item>
/// <item>Ctrl+↑ / ↓, glisser : l'ecran entier bouge d'un cran (une ligne ordinaire ou un autre ecran entier) ; son heure fixe reste au meme instant
/// (1.34). Une ligne ordinaire saute un ecran entier (marche aussi face a un serveur 1.30 : la position envoyee est deja au bord de l'ecran).</item>
/// <item>Un depot ou un geste refuse le dit (phrase, jamais une couleur seule) ; grise face a un serveur trop ancien, avec la raison.</item>
/// </list>
/// Code isole ici : l'editeur n'appelle que quelques points d'entree (selection, Suppr, Monter / Descendre, glisser, libelles).
/// </summary>
public sealed partial class LogEditorViewModel
{
    /// <summary>En-tete d'ecran choisi : la premiere ligne de son bloc ; null quand une ligne (ou une heure) est choisie.</summary>
    [ObservableProperty] private LogEntryViewModel? _selectedScreen;

    partial void OnSelectedScreenChanged(LogEntryViewModel? value)
    {
        NotifyEntryCommands();
        OnPropertyChanged(nameof(SelectedScreenHint));
    }

    /// <summary>Le serveur sait retirer une ligne d'un ecran et deplacer un ecran depuis l'heure (contrat 1.34), liste principale affichee.</summary>
    public bool ShowScreenEditsInHour => _store.SupportsScreenEditsInHour && ListId == LogListDto.MainId;

    /// <summary>Premiere ligne de l'ecran vise par la selection (en-tete choisi, ou ligne d'ecran choisie) ; null hors ecran ou dans la liste d'un ecran.</summary>
    private LogEntryViewModel? ScreenOfSelection
        => ListId != LogListDto.MainId ? null : SelectedScreen ?? (SelectedEntry is { IsInScreen: true } e ? FirstOfScreen(e) : null);

    private bool IsScreenSelection => ScreenOfSelection is not null;

    private static IReadOnlyList<LogEntryViewModel> LinesOf(LogEntryViewModel e) => e.Hour?.Lines ?? (IReadOnlyList<LogEntryViewModel>)Array.Empty<LogEntryViewModel>();

    private static int IndexIn(IReadOnlyList<LogEntryViewModel> lines, LogEntryViewModel e)
    {
        for (int i = 0; i < lines.Count; i++) if (ReferenceEquals(lines[i], e)) return i;
        for (int i = 0; i < lines.Count; i++) if (lines[i].Id == e.Id) return i;
        return -1;
    }

    private static int? ScreenKey(LogEntryViewModel l) => l.Dto.ScreenListId;

    /// <summary>Bornes [Start, End[ du bloc de l'ecran de <paramref name="e"/> dans son heure (une ligne ordinaire : elle seule).</summary>
    private static (int Start, int End) BlockOf(LogEntryViewModel e) => ScreenBlocks.Range(LinesOf(e), IndexIn(LinesOf(e), e), ScreenKey);

    private static LogEntryViewModel FirstOfScreen(LogEntryViewModel e)
    {
        var lines = LinesOf(e);
        int s = BlockOf(e).Start;
        return s >= 0 && s < lines.Count ? lines[s] : e;
    }

    /// <summary>
    /// Pourquoi un geste sur l'ecran de <paramref name="first"/> est impossible depuis l'heure (null : possible). <paramref name="needsScreenEdits"/> :
    /// retirer une ligne ou deplacer l'ecran (contrat 1.34) ; sinon retirer l'ecran entier (1.29).
    /// </summary>
    public string? ScreenGestureRefusal(LogEntryViewModel? first, bool needsScreenEdits)
    {
        if (first is not { Hour: { } h }) return "Choisissez un écran.";
        if (h.IsLoaded) return "Heure déjà chargée dans la playlist d'antenne : l'écran s'y modifie (écran Antenne).";
        if (!h.IsGenerated || h.State != 0) return "Heure non planifiée : rien à modifier ici.";
        if (!HourNotPast(h)) return "Heure passée.";
        if (!_store.SupportsFreeHours) return Capitalize(FreeHourRules.TooOld);
        if (needsScreenEdits && !_store.SupportsScreenEditsInHour) return ScreenInHourRules.TooOld;
        return null;
    }

    /// <summary>Infobulle de « Retirer de l'heure… » sur l'en-tete d'un ecran : ce qu'il fera, ou pourquoi il est grise.</summary>
    public string ScreenRemoveHint(LogEntryViewModel first)
        => ShortcutCatalog.DisplayText(ScreenGestureRefusal(first, false) ?? "Retirer l'écran de cette heure (Suppr sur l'en-tête) : il est vidé pour cette heure dans sa liste, son événement n'insère plus rien (confirmation).");

    /// <summary>« Retirer… » d'une seule selection (RemoveLabel, LogEditorViewModel.Selection.cs, sans plusieurs lignes choisies) : ce que fera Suppr.</summary>
    private string SingleRemoveLabel => SelectedScreen is not null ? "Retirer l'écran de cette heure…" : IsScreenSelection ? "Retirer de l'écran (cette heure)…" : "Retirer";
    public string MoveUpLabel => IsScreenSelection ? "Monter l'écran" : "Monter la ligne";
    public string MoveDownLabel => IsScreenSelection ? "Descendre l'écran" : "Descendre la ligne";

    /// <summary>Infobulle de « Retirer » : le geste et sa touche, ou la raison du gris quand la selection est un ecran.</summary>
    private string SingleRemoveHint => ShortcutCatalog.DisplayText(ScreenOfSelection is { } f && ScreenGestureRefusal(f, SelectedScreen is null) is { } why ? why
        : SelectedScreen is not null ? "Retirer l'écran de cette heure (Suppr, confirmation)"
        : IsScreenSelection ? "Retirer la ligne de l'écran, pour cette heure seulement (Suppr, confirmation)" : "Retirer la ligne de l'heure (Suppr, confirmation)");

    /// <summary>Infobulle de Monter / Descendre : le geste, ou la raison du gris quand la selection est un ecran.</summary>
    public string MoveHint => ShortcutCatalog.DisplayText(ScreenOfSelection is { } f && ScreenGestureRefusal(f, true) is { } why ? why
        : IsScreenSelection ? $"Monter ou descendre l'écran entier, habillage compris ({MoveKeys}) ; son heure fixe reste au même instant" : $"Monter ou descendre la ligne ({MoveKeys}) ; un écran se saute en entier");

    /// <summary>« Ctrl+↑ / Ctrl+↓ » sous Windows, « ⌘↑ / ⌘↓ » sous macOS.</summary>
    private static string MoveKeys => ShortcutCatalog.Display("Ctrl+Up") + " / " + ShortcutCatalog.Display("Ctrl+Down");

    private void NotifyScreenGestures()
    {
        OnPropertyChanged(nameof(RemoveLabel));
        OnPropertyChanged(nameof(MoveUpLabel));
        OnPropertyChanged(nameof(MoveDownLabel));
        OnPropertyChanged(nameof(RemoveHint));
        OnPropertyChanged(nameof(MoveHint));
        OnPropertyChanged(nameof(ShowScreenEditsInHour));
    }

    /// <summary>Rappel sous la barre quand la selection est un ecran : ce que font les gestes ici, ou pourquoi ils sont grises.</summary>
    private string ScreenSelectionHint() => ShortcutCatalog.DisplayText(ScreenSelectionText());

    private string ScreenSelectionText()
    {
        if (ListId != LogListDto.MainId || ScreenOfSelection is not { } first || SelectedHour is not { IsEditable: true }) return "";
        string name = first.ScreenName ?? "écran";
        // Serveur de moins de 1.29 : aucun geste d'ecran ici (masques), seulement ou modifier la ligne.
        if (!_store.SupportsFreeHours)
            return SelectedScreen is not null ? $"Écran « {name} » : ses lignes se modifient dans la liste de l'écran (sélecteur Liste en haut), l'heure suit."
                : $"Ligne de l'écran « {name} » : elle se modifie dans la liste de l'écran (sélecteur Liste en haut), l'heure suit.";
        if (ScreenGestureRefusal(first, true) is { } why)
            return SelectedScreen is not null
                ? $"Écran « {name} »" + (ScreenGestureRefusal(first, false) is null ? " : Suppr le retire de cette heure. " : " : ") + why
                : $"Ligne de l'écran « {name} » : elle se modifie dans la liste de l'écran (sélecteur Liste en haut), l'heure suit. " + why;
        return SelectedScreen is not null
            ? $"Écran « {name} » : Suppr le retire de cette heure, {MoveKeys} (ou glisser) le déplace en entier ; son heure fixe reste au même instant."
            : $"Ligne de l'écran « {name} » : Suppr la retire de l'écran pour cette heure ; {MoveKeys} déplace l'écran entier. Remplacer se fait dans la liste de l'écran (sélecteur Liste en haut).";
    }

    // ------------------------------------------------------------------ Suppr

    private bool CanRemoveScreenSelection()
        => !IsBusy && ScreenOfSelection is { } first && ScreenGestureRefusal(first, SelectedScreen is null) is null;

    /// <summary>Suppr sur un ecran : l'en-tete retire l'ecran de l'heure (confirmation), une ligne la retire de l'ecran (confirmation, Q2 pour le dernier spot).</summary>
    private Task RemoveScreenSelectionAsync()
    {
        if (ScreenOfSelection is not { Dto.ScreenListId: { } listId, Hour: { } hour } first) return Task.CompletedTask;
        if (SelectedScreen is not null)
            return RemoveScreenAsync(hour, listId, first.ScreenName ?? "écran", hour.Lines.Where(l => l.Dto.ScreenListId == listId).Select(l => l.Label).ToList());
        return SelectedEntry is { IsInScreen: true } line ? RemoveScreenLineAsync(line) : Task.CompletedTask;
    }

    private static bool IsDressing(ItemKind kind) => kind is ItemKind.Jingle or ItemKind.Id or ItemKind.Sweeper or ItemKind.Bed or ItemKind.Command;

    /// <summary>Campagne d'une ligne placee par une reservation (« PUB · campagne »), sinon null.</summary>
    internal static string? CampaignOf(string? source) => source is { } s && s.StartsWith("PUB · ", StringComparison.Ordinal) && s.Length > 6 ? s[6..] : null;

    /// <summary>
    /// Retire une ligne d'un ecran, depuis l'heure, pour cette heure seulement. Si c'est le dernier spot de l'ecran (Q2), le poste propose d'abord de
    /// retirer l'ecran entier (choix par defaut), puis le spot seul.
    /// </summary>
    private async Task RemoveScreenLineAsync(LogEntryViewModel line)
    {
        if (line is not { Dto.ScreenListId: { } listId, Hour: { } hour }) return;
        if (!_store.SupportsScreenEditsInHour) { SetStatus(ScreenInHourRules.TooOld, true); return; }
        string name = line.ScreenName ?? "écran";
        var block = hour.Lines.Where(l => l.Dto.ScreenListId == listId).ToList();
        string? campaign = CampaignOf(line.Dto.SourceLabel);
        string booking = campaign is null ? "" : $" La campagne « {campaign} » garde sa réservation : son relevé comptera un passage de moins.";
        // Dernier element qui n'est pas de l'habillage (jingle, ID, virgule, tapis, commande) : sans lui, l'ecran ne passerait plus que son habillage (Q2).
        bool lastSpot = !IsDressing(line.Dto.Kind) && block.Count(l => !IsDressing(l.Dto.Kind)) == 1;
        if (lastSpot)
        {
            var dressing = block.Where(l => !ReferenceEquals(l, line)).Select(l => $"« {l.Label} »").ToList();
            if (await _dialogs.ConfirmAsync($"Retirer l'écran « {name} » entier de l'heure {hour.Label} ?",
                    $"{TimeText.ItemQuoted(line.Artist, line.Title)} est le dernier élément de l'écran hors habillage : sans lui, l'écran ne passerait plus que "
                    + (dressing.Count == 0 ? "rien." : $"son habillage ({string.Join(", ", dressing)}).") + " Retirer l'écran entier rend sa place à l'heure ; "
                    + "les autres heures de l'écran ne changent pas." + booking,
                    "Retirer l'écran entier", ConfirmSeverity.Destructive, "Autre choix…"))
            {
                await RemoveScreenAsync(hour, listId, name, block.Select(l => l.Label).ToList(), confirmed: true);
                return;
            }
            if (!await _dialogs.ConfirmAsync($"Retirer seulement {TimeText.ItemQuoted(line.Artist, line.Title)} de l'écran « {name} » ?",
                    $"L'écran passera à {hour.Label} sans spot, avec son habillage seulement." + booking,
                    "Retirer le spot seul", ConfirmSeverity.Destructive, "Ne rien retirer"))
                return;
        }
        else if (!await _dialogs.ConfirmAsync($"Retirer {TimeText.ItemQuoted(line.Artist, line.Title)} de l'écran « {name} » à {hour.Label} ?",
                     $"La ligne ne passera pas à {hour.Label} ; l'écran garde ses autres lignes, et les autres heures de l'écran ne changent pas." + booking,
                     "Retirer de l'écran", ConfirmSeverity.Destructive, "Garder la ligne"))
            return;

        int position = line.Position;
        var at = hour.HourStartUtc;
        await RunAsync(async () =>
        {
            LogHourDto dto;
            try { dto = await _store.RemoveScreenLineFromHourAsync(_stationId, at, listId, line.Id); }
            catch (LogEditOutcomeUnknownException unknown) { await LoadAsync(at); SetStatus(unknown.Message, false); return; }
            // Copies recreees par le serveur (nouveaux identifiants) : la selection se fait par position.
            var next = dto.Entries.OrderBy(e => e.Position).FirstOrDefault(e => e.Position == Math.Min(position, Math.Max(0, dto.Entries.Count - 1)));
            ApplyHour(dto, next?.Id);
            bool gone = !dto.Entries.Any(e => e.ScreenListId == listId);
            SetStatus($"{TimeText.ItemQuoted(line.Artist, line.Title)} retiré de l'écran « {name} » de {hour.Label}"
                + (gone ? " : l'écran est vide, il a quitté l'heure" : "") + (campaign is null ? "" : $" (la campagne « {campaign} » garde sa réservation)"), false);
        });
    }

    // ------------------------------------------------------------------ Ctrl+↑ / Ctrl+↓

    /// <summary>
    /// Position (dans les lignes sans l'ecran) ou l'ecran de <paramref name="first"/> va d'un cran : au-dessus de l'unite qui le precede (ligne, ou ecran
    /// entier) ou au-dessous de celle qui le suit ; null au bord de l'heure.
    /// </summary>
    private static int? ScreenStep(LogEntryViewModel first, int delta)
    {
        var lines = LinesOf(first);
        var (s, e) = BlockOf(first);
        if (s < 0) return null;
        if (delta < 0) return s == 0 ? null : ScreenBlocks.Range(lines, s - 1, ScreenKey).Start;
        return e >= lines.Count ? null : ScreenBlocks.Range(lines, e, ScreenKey).End - (e - s);
    }

    private bool CanMoveScreen(int delta) => !IsBusy && ScreenOfSelection is { } f && ScreenGestureRefusal(f, true) is null && ScreenStep(f, delta) is not null;

    private Task MoveScreenAsync(int delta) => ScreenOfSelection is { } f && ScreenStep(f, delta) is { } p ? MoveScreenToAsync(f, p) : Task.CompletedTask;

    /// <summary>
    /// Position d'une ligne ordinaire deplacee d'un cran (Monter / Descendre) : un ecran se saute en entier (avant lui en montant, apres lui en
    /// descendant). Compte dans les lignes sans elle, comme le serveur ; deja au bord de l'ecran, un serveur 1.30 la place la ou elle est demandee.
    /// </summary>
    private static int LineStep(LogEntryViewModel e, int delta)
    {
        var lines = LinesOf(e);
        int at = IndexIn(lines, e);
        var rest = lines.Where((_, i) => i != at).ToList();
        return ScreenBlocks.Snap(rest, at + delta, ScreenKey, before: delta < 0);
    }

    /// <summary>Deplace l'ecran entier (glisser ou Ctrl+↑ / ↓) ; le statut dit ou il commence et ce que devient son heure fixe.</summary>
    public async Task MoveScreenToAsync(LogEntryViewModel first, int position)
    {
        if (first is not { Dto.ScreenListId: { } listId, Hour: { Dto: { } dto } hour } || ScreenGestureRefusal(first, true) is not null) return;
        string name = first.ScreenName ?? "écran";
        var before = first.Dto;
        bool header = SelectedScreen is not null;
        var at = hour.HourStartUtc;
        // Heure fixe gardee au meme instant : si elle couperait la ligne d'avant, le serveur le dit (apercu) et l'operateur choisit ; par defaut, l'heure
        // devient souple, rien n'est coupe. Sans heure fixe, ou sans coupure, rien n'est demande.
        var timing = ScreenMoveTiming.Ask;
        if (before.Timing == 1)
        {
            ScreenMovePreviewDto preview;
            try { preview = await _store.PreviewScreenMoveAsync(_stationId, at, listId, position); }
            catch (Exception ex) { SetStatus(ex.Message, true); return; }
            if (preview.CutMs > 0 && preview.FixedTimeUtc is { } f)
            {
                string when = TimeText.TimeOfDay(TimeZoneInfo.ConvertTimeFromUtc(f, _tz));
                string cut = TimeText.Duration(preview.CutMs);
                bool keep = await _dialogs.ConfirmAsync($"Déplacer l'écran « {name} » : que faire de son heure fixe de {when} ?",
                    $"Elle reste au même instant sur « {preview.Heir} ». En heure fixe, elle couperait « {preview.CutTitle} » de {cut}. "
                    + "En heure souple, elle attend la fin de ce titre : rien n'est coupé, la suite de l'heure part un peu plus tard.",
                    $"Garder l'heure fixe {when} (coupe « {preview.CutTitle} » de {cut})", ConfirmSeverity.Destructive, "Rendre l'heure souple (pas de coupure)");
                timing = keep ? ScreenMoveTiming.KeepFixed : ScreenMoveTiming.MakeSoft;
            }
        }
        await RunAsync(async () =>
        {
            LogHourDto moved;
            try { moved = await _store.MoveScreenInHourAsync(_stationId, at, listId, position, dto.Version, timing); }
            catch (LogEditOutcomeUnknownException unknown) { await LoadAsync(at); SetStatus(unknown.Message, false); return; }
            var newFirst = moved.Entries.OrderBy(e => e.Position).FirstOrDefault(e => e.ScreenListId == listId);
            ApplyHour(moved, newFirst?.Id);
            if (header && SelectedEntry is { } sel && sel.Id == newFirst?.Id) SelectedScreen = sel;
            SetStatus(ScreenMovedText(name, before, moved, listId), false);
        });
    }

    /// <summary>« Écran « X » déplacé : il commence à 13:40:12 ; l'heure fixe de 13:15:00 passe à « C » ».</summary>
    private string ScreenMovedText(string name, LogEntryDto before, LogHourDto moved, int listId)
    {
        var first = moved.Entries.OrderBy(e => e.Position).FirstOrDefault(e => e.ScreenListId == listId);
        string text = $"Écran « {name} » déplacé" + (first is null ? "" : $" : il commence à {TimeText.TimeOfDay(TimeZoneInfo.ConvertTimeFromUtc(first.ScheduledAtUtc, _tz))}");
        if (before.Timing == 0 || before.FixedTimeUtc is not { } fixedAt || first?.Timing == before.Timing) return text;
        string kind = before.Timing == 1 ? "fixe" : "souple";
        string when = TimeText.TimeOfDay(TimeZoneInfo.ConvertTimeFromUtc(fixedAt, _tz));
        var heir = moved.Entries.FirstOrDefault(e => e.ScreenListId != listId && e.Timing != 0 && e.FixedTimeUtc == fixedAt);
        return text + (heir is not null
            ? heir.Timing == before.Timing ? $" ; l'heure {kind} de {when} reste au même instant : elle passe à {TimeText.ItemQuoted(heir.Artist, heir.Title)}"
                : $" ; l'heure de {when} passe à {TimeText.ItemQuoted(heir.Artist, heir.Title)}, en heure souple : rien n'est coupé"
            : $" ; son heure {kind} de {when} est retirée : aucune ligne ordinaire ne pouvait la reprendre");
    }

    // ------------------------------------------------------------------ glisser-deposer

    /// <summary>Une rangee (ligne, ou en-tete d'ecran : <paramref name="header"/>) peut-elle partir a la souris ? Une ligne d'ecran emmene l'ecran entier.</summary>
    public bool CanDragRow(LogEntryViewModel? entry, bool header)
    {
        if (entry is null || IsBusy) return false;
        if (header || entry.IsInScreen) return ListId == LogListDto.MainId && ScreenGestureRefusal(FirstOfScreen(entry), true) is null;
        return CanDragEntry(entry);
    }

    /// <summary>Pourquoi la rangee attrapee ne part pas (dit quand on essaie de la glisser) ; null : elle part, ou rien a dire.</summary>
    public string? DragRefusal(LogEntryViewModel? entry, bool header)
    {
        if (entry?.Hour is not { } h || IsBusy || CanDragRow(entry, header)) return null;
        if (h.IsLoaded) return "Heure déjà chargée dans la playlist d'antenne : déplacez la ligne dans la playlist (écran Antenne).";
        if (header || entry.IsInScreen) return ScreenGestureRefusal(FirstOfScreen(entry), true);
        return null;
    }

    /// <summary>Pourquoi un depot est refuse (phrase d'operateur, ecrite sur la ligne visee et dite au lacher) ; null : permis ou sans effet.</summary>
    public string? DropRefusal(LogEntryViewModel? entry, bool header, LogEntryViewModel? target, bool targetHeader, bool after)
    {
        if (entry?.Hour is not { } h || target is null || IsBusy) return null;
        if (h.IsLoaded) return "Heure déjà chargée dans la playlist d'antenne : déplacez la ligne dans la playlist (écran Antenne).";
        if (!ReferenceEquals(target.Hour, h))
            return header || entry.IsInScreen
                ? "Un écran ne change pas d'heure en le glissant : retirez-le de cette heure (Suppr sur son en-tête)."
                : $"Une ligne ne change pas d'heure en la glissant : retirez-la ici, puis ajoutez-la à l'heure voulue depuis le volet Médiathèque ({ShortcutCatalog.Display("Ctrl+M")}).";
        if (!HourNotPast(h)) return "Heure passée.";
        if (header || entry.IsInScreen) return ScreenGestureRefusal(FirstOfScreen(entry), true);
        return null;
    }

    /// <summary>
    /// Ou tombe ce qui part (la ligne, ou l'ecran entier d'une ligne d'ecran ou d'un en-tete) lache avant ou apres <paramref name="target"/> : indice
    /// dans les lignes sans ce qui part ; -1 si refuse ou sans effet. Un ecran vise compte comme un seul bloc : sa moitie haute (en-tete compris) =
    /// avant lui, sa moitie basse = apres lui.
    /// </summary>
    public int DropPositionFor(LogEntryViewModel? entry, bool header, LogEntryViewModel? target, bool targetHeader, bool after)
    {
        if (entry is null || target is null || !CanDragRow(entry, header) || DropRefusal(entry, header, target, targetHeader, after) is not null) return -1;
        var lines = LinesOf(entry);
        int at = IndexIn(lines, entry), ti = IndexIn(lines, target);
        if (at < 0 || ti < 0) return -1;
        var (ms, me) = header || entry.IsInScreen ? BlockOf(entry) : (at, at + 1);
        int insertAt = DropEdge(target, targetHeader, after) is { } edge ? IndexIn(lines, edge.Line) + (edge.After ? 1 : 0) : -1;
        if (insertAt < 0 || (insertAt >= ms && insertAt <= me)) return -1;
        return insertAt > ms ? insertAt - (me - ms) : insertAt;
    }

    /// <summary>Ligne au bord de laquelle le trait de depot se pose : la cible, ou le bord de son ecran (premiere ligne avant, derniere apres).</summary>
    public (LogEntryViewModel Line, bool After)? DropEdge(LogEntryViewModel? target, bool targetHeader, bool after)
    {
        if (target is null) return null;
        if (!target.IsInScreen) return (target, after);
        var lines = LinesOf(target);
        var (s, e) = BlockOf(target);
        if (s < 0) return null;
        int n = e - s, p = IndexIn(lines, target) - s;
        bool before = targetHeader || (p + (after ? 1 : 0)) * 2 <= n;
        return before ? (lines[s], false) : (lines[e - 1], true);
    }

    /// <summary>Depot accepte : la ligne, ou l'ecran entier.</summary>
    public Task DropAsync(LogEntryViewModel entry, bool header, int position)
        => header || entry.IsInScreen ? MoveScreenToAsync(FirstOfScreen(entry), position) : MoveEntryToAsync(entry, position);

    /// <summary>Un geste refuse (glisser) : la raison dans le statut du LOG.</summary>
    public void ShowRefusal(string why) => SetStatus(why, true);
}
