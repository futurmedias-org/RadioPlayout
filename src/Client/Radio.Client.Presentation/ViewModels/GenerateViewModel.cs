using System.Collections.ObjectModel;
using System.Globalization;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Une heure de l'apercu : ce qui existe, ce que la grille donnerait, ce que la generation fera avec les options choisies.</summary>
public sealed class GeneratePreviewRowViewModel
{
    public GeneratePreviewRowViewModel(GenerationPreviewHourDto dto, TimeZoneInfo tz, bool overwrite, bool keepManual, bool showDay = true)
    {
        Dto = dto;
        var local = TimeZoneInfo.ConvertTimeFromUtc(dto.HourStartUtc, tz);
        // Une periode d'un jour : l'heure seule (« 13:00 ») ; plusieurs jours : « jeu. 01/10 13:00 ».
        HourText = showDay ? $"{TimeText.Day(local)} {TimeText.HourMinute(local)}" : TimeText.HourMinute(local);
        ClockName = dto.ClockName ?? "Aucune horloge dans la grille";
        HasNoClock = dto.ClockId is null;
        StatusText = !dto.Exists ? "non générée" : dto.State == 1 ? "chargée dans la playlist" : dto.IsManuallyEdited ? "planifiée, modifiée à la main" : dto.State == 2 ? "intégrée à l'heure principale" : "planifiée";
        Action = !dto.Exists ? GenerateAction.Generate
               : dto.State == 1 ? GenerateAction.Locked
               : !overwrite ? GenerateAction.Keep
               : keepManual && dto.IsManuallyEdited ? GenerateAction.Keep
               : GenerateAction.Overwrite;
        ActionText = ActionName(Action);
        ExceptionNote = dto.ExceptionNote ?? "";
    }

    public GenerationPreviewHourDto Dto { get; }
    public string HourText { get; }
    public string ClockName { get; }
    public bool HasNoClock { get; }
    public string StatusText { get; }
    public GenerateAction Action { get; }
    /// <summary>Ce que la generation fera de l'heure : « à générer », « à régénérer », « conservée », « déjà dans la playlist ».</summary>
    public string ActionText { get; }
    public bool IsOverwrite => Action == GenerateAction.Overwrite;
    public bool IsLocked => Action == GenerateAction.Locked;
    public string ExceptionNote { get; }
    /// <summary>Infobulle de la ligne : la note d'exception de date, null sans exception (pas d'infobulle vide).</summary>
    public string? ExceptionTip => ExceptionNote.Length > 0 ? ExceptionNote : null;

    public static string ActionName(GenerateAction action) => action switch
    {
        GenerateAction.Generate => "à générer",
        GenerateAction.Overwrite => "à régénérer",
        GenerateAction.Keep => "conservée",
        _ => "déjà dans la playlist",
    };
}

/// <summary>Generate : l'heure n'existe pas ; Overwrite : elle sera retiree ; Keep : elle reste telle quelle ; Locked : chargee dans la playlist, intouchable.</summary>
public enum GenerateAction { Generate, Overwrite, Keep, Locked }

/// <summary>
/// Les heures de l'apercu regroupees par ce que la generation en fera (« 13 heures à régénérer », « 11 heures déjà dans la playlist :
/// intouchables ») : on lit d'abord ce qui sera ecrit ; les heures conservees et intouchables restent repliees.
/// </summary>
public sealed partial class GeneratePreviewGroupViewModel : ObservableObject
{
    public GeneratePreviewGroupViewModel(GenerateAction action, IReadOnlyList<GeneratePreviewRowViewModel> rows)
    {
        Action = action;
        Rows = rows;
        int n = rows.Count;
        string heures = n > 1 ? "heures" : "heure";
        Title = action switch
        {
            GenerateAction.Generate => $"{n} {heures} à générer",
            GenerateAction.Overwrite => $"{n} {heures} à régénérer",
            GenerateAction.Keep => $"{n} {heures} conservée{(n > 1 ? "s" : "")}",
            _ => $"{n} {heures} déjà dans la playlist",
        };
        Detail = action switch
        {
            GenerateAction.Generate => n > 1 ? "elles n'existent pas encore" : "elle n'existe pas encore",
            GenerateAction.Overwrite => n > 1 ? "leurs lignes actuelles seront remplacées" : "ses lignes actuelles seront remplacées",
            GenerateAction.Keep => rows.All(r => r.Dto.IsManuallyEdited) ? "modifiées à la main : gardées telles quelles" : "déjà planifiées : cochez « Écraser les heures planifiées » pour les régénérer",
            _ => "intouchables : elles se modifient dans la playlist d'antenne",
        };
        _isExpanded = action is GenerateAction.Generate or GenerateAction.Overwrite;
    }

    public GenerateAction Action { get; }
    public IReadOnlyList<GeneratePreviewRowViewModel> Rows { get; }
    public int Count => Rows.Count;
    public string Title { get; }
    public string Detail { get; }
    public bool IsOverwrite => Action == GenerateAction.Overwrite;
    public bool IsWritten => Action is GenerateAction.Generate or GenerateAction.Overwrite;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ToggleGlyph))] private bool _isExpanded;
    public string ToggleGlyph => IsExpanded ? "▾" : "▸";
}

/// <summary>Un conflit du rapport de generation : la ligne commune (libelle, phrase, conseil, detail) plus l'heure locale concernee.</summary>
public sealed class GenerateConflictRowViewModel : ConflictRowViewModel
{
    public GenerateConflictRowViewModel(ScheduleConflictDto dto, TimeZoneInfo tz) : base(dto)
    {
        var local = TimeZoneInfo.ConvertTimeFromUtc(dto.HourStartUtc, tz);
        HourText = $"{TimeText.Day(local)} {TimeText.HourMinute(local)}";
    }

    /// <summary>« lun. 21/09 04:00 ».</summary>
    public string HourText { get; }
}

/// <summary>
/// Les conflits d'un rapport regroupes par libelle (« Rotation assouplie ×14 ») : un rapport de 150 lignes se lit en quelques
/// groupes, les groupes a corriger d'abord ; chaque groupe se deplie sur ses lignes (heure, phrase, conseil).
/// </summary>
public sealed partial class GenerateConflictGroupViewModel : ObservableObject
{
    public GenerateConflictGroupViewModel(ScheduleConflictKind kind, ConflictSeverity severity, IReadOnlyList<GenerateConflictRowViewModel> rows, bool expanded)
    {
        Kind = kind;
        Severity = severity;
        Rows = rows;
        Label = ScheduleConflictText.Label(kind, severity);
        SeverityLabel = ScheduleConflictText.SeverityLabel(severity);
        Explanation = ScheduleConflictText.Explanation(kind, severity);
        var hours = rows.Select(r => r.HourText).Distinct().ToList();
        ScopeText = hours.Count <= 3 ? string.Join(" · ", hours) : $"{hours.Count} heures";
        _isExpanded = expanded;
    }

    public ScheduleConflictKind Kind { get; }
    public ConflictSeverity Severity { get; }
    public IReadOnlyList<GenerateConflictRowViewModel> Rows { get; }
    public int Count => Rows.Count;
    public string Label { get; }
    public string SeverityLabel { get; }
    /// <summary>« Rotation assouplie ×14 ».</summary>
    public string HeaderText => $"{Label} ×{Count}";
    /// <summary>Les heures touchees quand elles sont peu nombreuses (« lun. 21/09 04:00 · lun. 21/09 05:00 »), sinon leur nombre.</summary>
    public string ScopeText { get; }
    /// <summary>Ce que ce conflit veut dire (infobulle de l'en-tete de groupe).</summary>
    public string Explanation { get; }
    public bool IsError => Severity == ConflictSeverity.Error;
    public bool IsWarning => Severity == ConflictSeverity.Warning;

    [ObservableProperty][NotifyPropertyChangedFor(nameof(ToggleGlyph))] private bool _isExpanded;
    public string ToggleGlyph => IsExpanded ? "▾" : "▸";
}

/// <summary>Une heure proposee dans les listes « De » / « À » : « 06:00 ».</summary>
public sealed record HourChoice(int Hour, string Label);

/// <summary>
/// Dialogue « Régénérer » (Mini Scheduler de mAirList ; refonte 2026-10, audit § 10) : periode jour → jour, plage d'heures
/// appliquee a chaque jour, liste, options (écraser les heures planifiées — decoche par defaut —, garder les heures modifiées à la main,
/// numéro de tirage sous « Avancé »), apercu groupe par effet avant d'ecrire (ce qui sera genere, regenere, conserve, intouchable), bouton
/// nomme par son effet (« Régénérer 13 heures »), puis rapport (conflits regroupes par libelle, a corriger d'abord). Sans framework d'interface.
/// La generation automatique du serveur prepare deja les jours a venir : ce dialogue sert apres une modification de grille ou d'horloge.
/// </summary>
public sealed partial class GenerateViewModel : ObservableObject
{
    private readonly ILogStore _store;
    private readonly int _stationId;
    private readonly TimeZoneInfo _tz;

    public GenerateViewModel(ILogStore store, int stationId, TimeZoneInfo tz, IReadOnlyList<LogListDto> lists, int selectedListId, DateOnly fromDate)
    {
        _store = store;
        _stationId = stationId;
        _tz = tz;
        // Toutes les listes (complement ADR-0020 du 2026-09-30) : les ecrans d'abord, puis la principale qui reserve leur place. Choix par
        // defaut depuis la liste principale ; « Liste principale » seule reste possible.
        if (lists.Any(l => !l.IsMain)) Lists.Add(AllListsEntry(stationId));
        foreach (var l in lists) Lists.Add(l);
        _selectedList = (selectedListId == LogListDto.MainId ? Lists.FirstOrDefault(l => l.Id == AllListsId) : null)
            ?? Lists.FirstOrDefault(l => l.Id == selectedListId) ?? Lists.FirstOrDefault() ?? LogListDto.Main(stationId);
        _fromDate = fromDate;
        _toDate = fromDate;
        HourChoices = Enumerable.Range(0, 24).Select(h => new HourChoice(h, HourLabel(h))).ToList();
    }

    /// <summary>Identifiant de l'entree « Toutes les listes » (jamais une vraie liste : la principale vaut 0, les ecrans sont positifs).</summary>
    public const int AllListsId = -1;

    public static LogListDto AllListsEntry(int stationId) => new(AllListsId, stationId, "ALL", "Toutes les listes (écrans puis principale)", null, -2);

    /// <summary>« 06:00 » pour une heure de la journee (0 a 23), « minuit » pour 24.</summary>
    public static string HourLabel(int hour) => hour >= 24 ? "minuit" : TimeText.HourMinute(DateTime.MinValue.AddHours(hour));

    public ObservableCollection<LogListDto> Lists { get; } = new();
    /// <summary>Heures proposees dans « De » et « À » (00:00 a 23:00 ; « À » est incluse).</summary>
    public IReadOnlyList<HourChoice> HourChoices { get; }
    /// <summary>Vrai quand « Toutes les listes » est choisi : l'apercu montre la liste principale, la generation fait les ecrans d'abord.</summary>
    public bool IsAllLists => SelectedList.Id == AllListsId;
    private int ListIdForServer => IsAllLists ? LogListDto.MainId : SelectedList.Id;
    /// <summary>Apercu, une ligne par heure, dans l'ordre (liste plate pour les tests et le resume).</summary>
    public ObservableCollection<GeneratePreviewRowViewModel> Preview { get; } = new();
    /// <summary>Le meme apercu groupe par effet : a générer, à régénérer, conservées, déjà dans la playlist.</summary>
    public ObservableCollection<GeneratePreviewGroupViewModel> PreviewGroups { get; } = new();
    /// <summary>Tous les conflits du rapport, a corriger d'abord puis par heure (liste plate, pour l'export et les tests).</summary>
    public ObservableCollection<GenerateConflictRowViewModel> Conflicts { get; } = new();
    /// <summary>Les memes conflits regroupes par libelle, les groupes a corriger d'abord puis les plus nombreux.</summary>
    public ObservableCollection<GenerateConflictGroupViewModel> Groups { get; } = new();

    [ObservableProperty][NotifyPropertyChangedFor(nameof(PeriodText))] private DateOnly _fromDate;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(PeriodText))] private DateOnly _toDate;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(PeriodText))] private int _hourFrom;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(PeriodText))] private int _hourTo = 23;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsAllLists))] private LogListDto _selectedList;
    /// <summary>Écraser les heures déjà planifiées (decoche par defaut : seules les heures manquantes sont generees).</summary>
    [ObservableProperty] private bool _overwrite;
    [ObservableProperty] private bool _keepManual = true;
    /// <summary>Numéro de tirage (sous « Avancé ») : le meme numero redonne le meme tirage ; vide = au hasard.</summary>
    [ObservableProperty] private string _seedText = "";
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(PreviewCommand), nameof(RunCommand))] private bool _isBusy;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(RunCommand))][NotifyPropertyChangedFor(nameof(RunText), nameof(PreviewStateText))] private bool _hasPreview;
    [ObservableProperty] private string _summary = "";
    [ObservableProperty] private string _status = "";
    [ObservableProperty] private bool _hasError;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasReport), nameof(HasConflicts), nameof(HasNoConflicts), nameof(PreviewStateText))] private GenerationReportDto? _report;
    [ObservableProperty] private string _reportText = "";
    [ObservableProperty] private string _toggleAllText = "Tout déplier";
    /// <summary>« Avancé » deplie : le numero de tirage est visible.</summary>
    [ObservableProperty] private bool _showAdvanced;

    public bool HasReport => Report is not null;
    public bool HasConflicts => Report is { Conflicts.Count: > 0 };
    /// <summary>Rapport sans aucun conflit : la vue l'ecrit en toutes lettres.</summary>
    public bool HasNoConflicts => Report is { Conflicts.Count: 0 };
    public string PeriodText
    {
        get
        {
            var fr = CultureInfo.GetCultureInfo("fr-FR");
            string days = FromDate == ToDate ? FromDate.ToString("dddd d MMMM yyyy", fr) : $"du {FromDate.ToString("ddd d MMM", fr)} au {ToDate.ToString("ddd d MMM yyyy", fr)}";
            string hours = HourFrom == 0 && HourTo == 23 ? "toute la journée" : $"de {HourLabel(HourFrom)} à {HourLabel(HourTo + 1)}";
            return $"{days} · {hours} · {DayCount} jour{(DayCount > 1 ? "s" : "")}, {HourCount} heure{(HourCount > 1 ? "s" : "")}";
        }
    }
    public int DayCount => Math.Max(0, ToDate.DayNumber - FromDate.DayNumber + 1);
    public int HourCount => DayCount * Math.Max(0, HourTo - HourFrom + 1);
    /// <summary>Plus de 62 jours : le serveur refuserait (400) ; l'aperçu et la génération restent grisés, la phrase le dit.</summary>
    public bool IsTooLong => DayCount > TrackedGeneration.MaxDays;

    /// <summary>Heures que la generation ecrira, par effet.</summary>
    public int ToGenerate => Preview.Count(p => p.Action == GenerateAction.Generate);
    public int ToOverwrite => Preview.Count(p => p.Action == GenerateAction.Overwrite);

    /// <summary>Le bouton dit ce qu'il fait : « Régénérer 13 heures », « Générer 24 heures », « Générer 3 heures, en régénérer 13 », « Rien à générer ».</summary>
    public string RunText
    {
        get
        {
            if (!HasPreview) return "Générer";
            int gen = ToGenerate, over = ToOverwrite;
            static string Heures(int n) => n > 1 ? $"{n} heures" : $"{n} heure";
            return (gen, over) switch
            {
                (0, 0) => "Rien à générer",
                (0, _) => $"Régénérer {Heures(over)}",
                (_, 0) => $"Générer {Heures(gen)}",
                _ => $"Générer {Heures(gen)}, en régénérer {over}",
            };
        }
    }

    /// <summary>Phrase au-dessus de l'apercu quand il n'y en a pas (pas encore calcule, ou perime apres un changement d'option).</summary>
    public string PreviewStateText => HasPreview ? "" : IsTooLong ? TrackedGeneration.TooLong
        : HasReport ? "Heures écrites : le rapport est à droite. Recalculez l'aperçu (F5) pour une autre période." : "Aperçu à calculer (F5) : rien n'est écrit avant.";

    /// <summary>Se ferme apres une generation reussie (la fenetre s'abonne) ; l'editeur recharge la journee.</summary>
    public event Action? Completed;

    partial void OnOverwriteChanged(bool value) => Reclassify();
    partial void OnKeepManualChanged(bool value) => Reclassify();
    partial void OnFromDateChanged(DateOnly value) { if (ToDate < value) ToDate = value; InvalidatePreview(); }
    partial void OnToDateChanged(DateOnly value) { if (value < FromDate) FromDate = value; InvalidatePreview(); }
    partial void OnHourFromChanged(int value) { if (HourTo < value) HourTo = value; InvalidatePreview(); }
    partial void OnHourToChanged(int value) { if (value < HourFrom) HourFrom = value; InvalidatePreview(); }
    partial void OnSelectedListChanged(LogListDto value) => InvalidatePreview();

    private void InvalidatePreview()
    {
        HasPreview = false; Preview.Clear(); PreviewGroups.Clear(); Summary = "";
        OnPropertyChanged(nameof(RunText));
        OnPropertyChanged(nameof(PreviewStateText));
        PreviewCommand.NotifyCanExecuteChanged();
    }

    /// <summary>Plages UTC [from, to[ : une par jour quand la plage d'heures n'est pas la journee entiere, sinon une seule.</summary>
    public IReadOnlyList<(DateTime FromUtc, DateTime ToUtc)> Ranges()
    {
        var list = new List<(DateTime, DateTime)>();
        if (HourFrom == 0 && HourTo == 23)
        {
            list.Add((LocalHourToUtc(FromDate, 0), LocalHourToUtc(ToDate.AddDays(1), 0)));
            return list;
        }
        for (var d = FromDate; d <= ToDate; d = d.AddDays(1))
            list.Add((LocalHourToUtc(d, HourFrom), HourTo == 23 ? LocalHourToUtc(d.AddDays(1), 0) : LocalHourToUtc(d, HourTo + 1)));
        return list;
    }

    private DateTime LocalHourToUtc(DateOnly date, int hour)
    {
        var local = new DateTime(date.Year, date.Month, date.Day, hour, 0, 0, DateTimeKind.Unspecified);
        if (_tz.IsInvalidTime(local)) local = local.AddHours(1);
        if (_tz.IsAmbiguousTime(local)) return DateTime.SpecifyKind(local - _tz.GetAmbiguousTimeOffsets(local).Max(), DateTimeKind.Utc);
        return TimeZoneInfo.ConvertTimeToUtc(local, _tz);
    }

    private int? Seed => int.TryParse(SeedText, NumberStyles.Integer, CultureInfo.InvariantCulture, out var s) ? s : null;
    private bool CanPreview() => !IsBusy && HourCount > 0 && !IsTooLong;

    [RelayCommand(CanExecute = nameof(CanPreview))]
    private async Task PreviewAsync()
    {
        IsBusy = true;
        try
        {
            await LoadPreviewAsync();
            IsUncertain = false;
            SetStatus("Aperçu calculé : rien n'est encore écrit", false);
        }
        catch (Exception ex) { IsUncertain = false; SetStatus("Aperçu impossible : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    private async Task LoadPreviewAsync()
    {
        var rows = new List<GenerationPreviewHourDto>();
        foreach (var (from, to) in Ranges())
            rows.AddRange((await _store.PreviewGenerationAsync(_stationId, from, to, ListIdForServer)).Hours);
        Preview.Clear();
        foreach (var r in rows.OrderBy(r => r.HourStartUtc)) Preview.Add(new GeneratePreviewRowViewModel(r, _tz, Overwrite, KeepManual, DayCount > 1));
        HasPreview = true;
        Reclassify();
    }

    /// <summary>Avant une generation (lancee ou suivie) : plus de rapport precedent, le message de cette generation reste visible.</summary>
    private void ClearReport()
    {
        Report = null;
        ReportText = "";
        Conflicts.Clear();
        Groups.Clear();
        IsUncertain = false;
    }

    private void Reclassify()
    {
        if (Preview.Count == 0) { OnPropertyChanged(nameof(RunText)); return; }
        var rows = Preview.Select(p => new GeneratePreviewRowViewModel(p.Dto, _tz, Overwrite, KeepManual, DayCount > 1)).ToList();
        Preview.Clear();
        foreach (var r in rows) Preview.Add(r);
        PreviewGroups.Clear();
        foreach (var action in new[] { GenerateAction.Generate, GenerateAction.Overwrite, GenerateAction.Keep, GenerateAction.Locked })
            if (rows.Where(r => r.Action == action).ToList() is { Count: > 0 } group) PreviewGroups.Add(new GeneratePreviewGroupViewModel(action, group));
        int gen = rows.Count(r => r.Action == GenerateAction.Generate), over = rows.Count(r => r.Action == GenerateAction.Overwrite);
        int keep = rows.Count(r => r.Action == GenerateAction.Keep), locked = rows.Count(r => r.Action == GenerateAction.Locked), holes = rows.Count(r => r.HasNoClock && r.Action is GenerateAction.Generate or GenerateAction.Overwrite);
        Summary = $"{rows.Count} heures : {gen} à générer, {over} à régénérer, {keep} conservée{(keep > 1 ? "s" : "")}, {locked} déjà dans la playlist" + (holes > 0 ? $" · {holes} sans horloge dans la grille" : "")
            + (IsAllLists ? " · liste principale : les écrans sont générés d'abord, leur place est réservée" : "");
        OnPropertyChanged(nameof(RunText));
        RunCommand.NotifyCanExecuteChanged();
    }

    private bool CanRun() => !IsBusy && HasPreview && !IsTooLong && Preview.Any(p => p.Action is GenerateAction.Generate or GenerateAction.Overwrite);

    /// <summary>
    /// Ecrit les heures (complement ADR-0011 du 2026-11-09) : chaque plage est une generation que le serveur fait en tache de fond (contrat
    /// 1.27) et que le poste suit heure par heure jusqu'au rapport, sans limite de duree ; la fenetre peut se fermer, la generation continue et se retrouve
    /// a la reouverture. Face a un serveur plus ancien : une requete avec un delai long, avancement indetermine. Le poste ne dit « refusée » que pour un
    /// vrai refus du serveur (rien n'a ete lance) ; quand il ne sait pas, il le dit et relit les heures.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanRun))]
    private async Task RunAsync()
    {
        IsBusy = true;
        ClearReport();
        LastRunText = "";
        _stopAfterCurrentDay = false;
        // Serveur 1.27 : une seule generation pour toute la demande, plage d'heures comprise (relecture du 2026-11-09 : une generation par jour se
        // poursuivait sans trace la fenetre fermee). Serveur plus ancien : il ne connait pas la plage, une requete par jour.
        bool oneRequest = _store.TracksGenerations;
        bool wholeDay = HourFrom == 0 && HourTo == 23;
        IReadOnlyList<(DateTime FromUtc, DateTime ToUtc)> ranges = oneRequest ? new[] { (LocalHourToUtc(FromDate, 0), LocalHourToUtc(ToDate.AddDays(1), 0)) } : Ranges();
        var parts = new List<GenerationReportDto>();
        try
        {
            int written = Preview.Count(p => p.Action is GenerateAction.Generate or GenerateAction.Overwrite);
            ProgressTotal = ranges.Count;
            ProgressDone = 0;
            JobFraction = 0;
            IsTracked = oneRequest;
            ProgressText = ranges.Count > 1 ? $"Génération : jour 1 sur {ranges.Count}…" : $"Génération de {written} heure{(written > 1 ? "s" : "")}…";
            SetStatus(IsTracked ? "Génération en cours sur le serveur : vous pouvez fermer cette fenêtre, elle continue et se retrouve ici." : "", false);
            foreach (var (from, to) in ranges)
            {
                // Fenetre fermee pendant une generation jour par jour (serveur ancien) : le jour en cours va au bout, les suivants ne partent pas.
                if (_stopAfterCurrentDay && ProgressDone > 0) break;
                if (ProgressDone > 0) ProgressText = $"Génération : jour {ProgressDone + 1} sur {ranges.Count}…";
                var request = new GenerationRequestDto(from, to, Overwrite, KeepManual, Seed, ListIdForServer, AllLists: IsAllLists,
                    HourFrom: oneRequest && !wholeDay ? HourFrom : null, HourTo: oneRequest && !wholeDay ? HourTo : null);
                parts.Add(await _store.RunGenerationAsync(_stationId, request, Tracker(ranges.Count, null)));
                ProgressDone++;
                JobFraction = 0;
            }
            ShowReport(Combine(parts), parts.Count < ranges.Count
                ? $"Génération arrêtée après le jour {parts.Count} sur {ranges.Count} (fenêtre fermée ; les jours suivants n'ont pas été lancés)" : null);
        }
        catch (GenerationInProgressException busy) when (busy.Running is { } running)
        {
            // Une autre generation suivie tient la station : la demande de l'utilisateur n'est pas lancee. Le poste suit l'autre jusqu'a sa fin (ce qu'elle
            // ecrit change l'apercu), puis le dit : rien ici n'est son rapport, et l'apercu recalcule montre ce qui reste a faire.
            SetStatus(busy.Message, false);
            try
            {
                var (title, final) = await FollowJobAsync(running);
                string outcome = final.State == GenerationJobState.Succeeded && final.Report is { } r ? "terminée : " + LogEditorViewModel.Describe(r) : "interrompue : " + (final.Error ?? "raison inconnue");
                SetStatus($"{NotLaunched} {title}, {outcome}", false);
                Reread();
            }
            catch (Exception ex) { Fail(ex, 0, 1); }
        }
        catch (Exception ex) { Fail(ex, parts.Count, ranges.Count); }
        finally { EndProgress(); }
    }

    /// <summary>Debut du message quand une autre generation tenait la station : la demande de l'utilisateur n'a jamais ete lancee.</summary>
    public const string NotLaunched = "Votre génération n'a pas été lancée (une autre était en cours) : relancez-la si besoin.";

    private bool _stopAfterCurrentDay;

    /// <summary>
    /// Fermeture du dialogue pendant une generation : rien ne s'arrete sur le serveur. Une generation suivie continue (le dialogue reste en memoire, la
    /// reouverture le retrouve). Une generation jour par jour (serveur ancien) va au bout du jour en cours et ne lance pas les suivants. Rend la phrase
    /// a ecrire dans la barre du LOG.
    /// </summary>
    public string Detach()
    {
        if (IsTracked || ProgressTotal <= 1)
            return "Génération en cours sur le serveur : elle continue. Rouvrez « Régénérer… » pour la suivre ; le LOG sera relu à la fin.";
        _stopAfterCurrentDay = true;
        return $"Génération : jour {ProgressDone + 1} sur {ProgressTotal} en cours sur le serveur (il va au bout) ; les jours suivants ne seront pas lancés, la fenêtre est fermée. "
            + "Rouvrez « Régénérer… » pour les relancer.";
    }

    /// <summary>
    /// Ouverture du dialogue : une generation suivie en cours pour la station (lancee ici avant une coupure ou une fermeture, ou par un autre poste) est
    /// suivie jusqu'a son rapport ; sinon l'apercu se calcule, et la derniere generation (moins d'une heure) est rappelee. Un dialogue deja occupe (rouvert
    /// pendant sa generation) ne relance rien.
    /// </summary>
    public async Task OpenAsync()
    {
        if (IsBusy) return;
        GenerationJobDto? current = null;
        if (_store.TracksGenerations)
        {
            try { current = await _store.CurrentGenerationAsync(_stationId); }
            catch (Exception) { current = null; } // l'etat se relira a la prochaine ouverture ; l'apercu, lui, dit si le serveur repond
        }
        if (current is { State: GenerationJobState.Running } running && !IsBusy)
        {
            IsBusy = true;
            ClearReport();
            try
            {
                SetStatus($"Génération en cours sur le serveur, lancée par {TrackedGeneration.Who(running)} {TrackedGeneration.When(running.StartedUtc, _tz, DateTime.UtcNow)} : ce poste la suit.", false);
                await FollowAsync(running);
            }
            catch (Exception ex) { Fail(ex, 0, 1); }
            finally { EndProgress(); }
            return;
        }
        if (current is { FinishedUtc: { } end })
            LastRunText = $"Dernière génération, lancée par {TrackedGeneration.Who(current)} {TrackedGeneration.When(current.StartedUtc, _tz, DateTime.UtcNow)}, "
                + (current.State == GenerationJobState.Succeeded && current.Report is { } r
                    ? $"terminée {TrackedGeneration.When(end, _tz, DateTime.UtcNow)} : {LogEditorViewModel.Describe(r)}"
                    : $"interrompue {TrackedGeneration.When(end, _tz, DateTime.UtcNow)} : {current.Error}");
        if (PreviewCommand.CanExecute(null)) await PreviewCommand.ExecuteAsync(null);
    }

    /// <summary>
    /// Suit jusqu'a son rapport la generation en cours trouvee a l'ouverture (celle de ce poste avant une fermeture ou une coupure, ou celle d'un autre) :
    /// son rapport est celui de ce qui a ete ecrit (titre : qui l'a lancee, et quand).
    /// </summary>
    private async Task FollowAsync(GenerationJobDto job)
    {
        var (title, final) = await FollowJobAsync(job);
        if (final.State == GenerationJobState.Succeeded && final.Report is { } report) ShowReport(report, title + ", terminée");
        else throw new GenerationInterruptedException(final);
    }

    /// <summary>Suit une generation que ce dialogue n'a pas lancee jusqu'a sa fin ; rend son titre (qui, quand) et son dernier etat.</summary>
    private async Task<(string Title, GenerationJobDto Final)> FollowJobAsync(GenerationJobDto job)
    {
        string title = $"Génération lancée par {TrackedGeneration.Who(job)} {TrackedGeneration.When(job.StartedUtc, _tz, DateTime.UtcNow)}";
        ProgressTotal = 1;
        ProgressDone = 0;
        JobFraction = TrackedGeneration.Fraction(job);
        IsTracked = true;
        ProgressText = title + " · " + TrackedGeneration.Progress(job, _tz);
        var final = await _store.FollowGenerationAsync(_stationId, job, Tracker(1, title));
        ProgressDone = 1;
        return (title, final);
    }

    /// <summary>Avancement d'une generation suivie, rapporte sur le fil de l'interface (la boucle d'interrogation y tourne deja).</summary>
    private IProgress<GenerationProgress> Tracker(int ranges, string? title) => new Reporter<GenerationProgress>(p =>
    {
        if (p.Job.HoursTotal > 0) JobFraction = TrackedGeneration.Fraction(p.Job);
        string text = p.Job.HoursTotal > 0 ? TrackedGeneration.Progress(p.Job, _tz) : "Lancement de la génération…";
        if (title is not null) text = title + " · " + text;
        if (ranges > 1) text = $"Jour {ProgressDone + 1} sur {ranges} · " + text;
        ProgressText = p.Reconnecting ? TrackedGeneration.Reconnecting + " " + text : text;
    });

    private static GenerationReportDto Combine(IReadOnlyList<GenerationReportDto> parts)
    {
        var lists = parts.SelectMany(r => r.Lists ?? Array.Empty<GenerationListReportDto>()).GroupBy(l => l.LogListId)
            .Select(g => new GenerationListReportDto(g.Key, g.First().Code, g.First().Name, g.Sum(l => l.HoursGenerated), g.Sum(l => l.HoursSkipped), g.Sum(l => l.Entries))).ToList();
        return new GenerationReportDto(parts.FirstOrDefault()?.StationId ?? 0, parts.FirstOrDefault()?.FromUtc ?? DateTime.UtcNow, parts.LastOrDefault()?.ToUtc ?? DateTime.UtcNow,
            parts.Sum(r => r.HoursGenerated), parts.Sum(r => r.HoursSkipped), parts.Sum(r => r.Entries), parts.SelectMany(r => r.Conflicts).ToList(), parts.Sum(r => r.ElapsedSeconds),
            lists.Count == 0 ? null : lists);
    }

    /// <summary>Le vrai resultat : heures generees, conflits regroupes ; puis l'editeur relit les heures (<see cref="Completed"/>).</summary>
    private void ShowReport(GenerationReportDto report, string? title)
    {
        Report = report;
        ReportText = (title is null ? "" : title + " : ") + LogEditorViewModel.Describe(report);
        ShowConflicts(report.Conflicts);
        SetStatus(ReportText, report.Errors > 0);
        HasPreview = false;
        Completed?.Invoke();
    }

    /// <summary>
    /// Ce qui n'a pas abouti, dit tel quel : un refus du serveur (rien n'a ete lance) est « refusée » ; une generation arretee en route dit ce qui est ecrit ;
    /// quand le poste ne sait pas, jamais « refusée » : l'etat est relu (heures de l'editeur, apercu) et le message dit de verifier avant de relancer.
    /// </summary>
    private void Fail(Exception ex, int done, int total)
    {
        string days = done > 0 && total > 1 ? $" (jour{(done > 1 ? "s" : "")} 1{(done > 1 ? $" à {done}" : "")} sur {total} déjà écrit{(done > 1 ? "s" : "")})" : "";
        switch (ex)
        {
            case GenerationInProgressException busy:
                SetStatus("Génération refusée : " + busy.Message + days, true);
                break;
            case GenerationInterruptedException stopped:
                SetStatus("Génération interrompue sur le serveur : " + (stopped.Job.Error ?? "raison inconnue") + days, true);
                Reread();
                break;
            case GenerationOutcomeUnknownException unknown:
                SetStatus(unknown.Message + days, false);
                IsUncertain = true;
                Reread();
                break;
            case ApiException refused:
                SetStatus("Génération refusée : " + refused.Message + days, true);
                break;
            default:
                // Ni un refus du serveur, ni une reponse : le poste ne sait pas ce qui s'est passe de l'autre cote.
                SetStatus($"Génération : le poste n'a pas pu suivre ({ex.Message}). Le serveur l'a peut-être faite : les heures sont relues, vérifiez-les avant de relancer.{days}", false);
                IsUncertain = true;
                Reread();
                break;
        }
    }

    /// <summary>Relecture de l'etat apres une issue incertaine ou une interruption : l'editeur relit ses heures, l'apercu se recalcule sans toucher au message.</summary>
    private void Reread()
    {
        HasPreview = false;
        Completed?.Invoke();
        _ = LoadPreviewQuietlyAsync();
    }

    private async Task LoadPreviewQuietlyAsync()
    {
        try { await LoadPreviewAsync(); }
        catch (Exception) { } // le message en place dit deja de verifier les heures
    }

    private void EndProgress()
    {
        ProgressText = "";
        IsBusy = false;
    }

    // ------------------------------------------------------------------ avancement (poste Avalonia : barre dans le dialogue)

    /// <summary>Plages ecrites / plages a ecrire (une par jour quand la plage d'heures n'est pas la journee entiere, sinon une seule).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ProgressFraction), nameof(IsProgressIndeterminate))] private int _progressDone;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ProgressFraction), nameof(IsProgressIndeterminate))] private int _progressTotal;
    /// <summary>Part faite de la plage en cours, lue au serveur (generation suivie, contrat 1.27) ; 0 sans suivi.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ProgressFraction))] private double _jobFraction;
    /// <summary>Le serveur rend l'avancement heure par heure (contrat 1.27) : la barre est mesuree.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsProgressIndeterminate))] private bool _isTracked;
    /// <summary>« Liste principale (3/3) : 412 heures sur 1545 · jeu. 19/11 14:00 », « Génération de 24 heures… » ; vide hors generation.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsRunning))] private string _progressText = "";
    public bool IsRunning => ProgressText.Length > 0;
    public double ProgressFraction => ProgressTotal <= 0 ? 0 : Math.Clamp((ProgressDone + JobFraction) / ProgressTotal, 0, 1);
    /// <summary>Sans suivi du serveur et une seule plage : l'avancement n'est pas mesurable (barre animee, le texte dit combien d'heures).</summary>
    public bool IsProgressIndeterminate => !IsTracked && ProgressTotal <= 1;
    /// <summary>Le poste ne sait pas ce qu'est devenue la generation (pas de reponse, liaison perdue, serveur redemarre) : message en orange, jamais « refusée ».</summary>
    [ObservableProperty] private bool _isUncertain;
    /// <summary>La derniere generation suivie de la station (moins d'une heure), rappelee a l'ouverture ; vide sinon.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasLastRun))] private string _lastRunText = "";
    public bool HasLastRun => LastRunText.Length > 0;

    /// <summary>
    /// Horizon (poste Avalonia) : la periode couvre <paramref name="days"/> jours a partir du jour de debut (« 1 jour », « 7 jours »…).
    /// </summary>
    [RelayCommand]
    private void SetHorizon(int days) => ToDate = FromDate.AddDays(Math.Clamp(days, 1, 62) - 1);

    /// <summary>Horizon courant en jours (choix enfonce dans le dialogue).</summary>
    public int HorizonDays => DayCount;
    partial void OnToDateChanged(DateOnly oldValue, DateOnly newValue) => OnPropertyChanged(nameof(HorizonDays));
    partial void OnFromDateChanged(DateOnly oldValue, DateOnly newValue) => OnPropertyChanged(nameof(HorizonDays));

    /// <summary>
    /// Liste plate (a corriger d'abord, puis par heure) et groupes par libelle : un groupe a corriger ou court (3 lignes au plus) est
    /// deplie d'office, un long groupe a verifier (« Rotation assouplie ×14 ») reste replie pour que le rapport tienne a l'ecran.
    /// </summary>
    public void ShowConflicts(IReadOnlyList<ScheduleConflictDto> conflicts)
    {
        Conflicts.Clear();
        foreach (var c in conflicts.OrderByDescending(c => c.Severity).ThenBy(c => c.HourStartUtc).ThenBy(c => c.Position ?? int.MaxValue)) Conflicts.Add(new GenerateConflictRowViewModel(c, _tz));
        Groups.Clear();
        var groups = Conflicts
            .GroupBy(r => (r.Dto.Kind, r.Dto.Severity))
            .Select(g => new GenerateConflictGroupViewModel(g.Key.Kind, g.Key.Severity, g.ToList(), expanded: g.Key.Severity == ConflictSeverity.Error || g.Count() <= 3))
            .OrderByDescending(g => g.Severity).ThenByDescending(g => g.Count).ThenBy(g => g.Label, StringComparer.CurrentCultureIgnoreCase);
        foreach (var g in groups) Groups.Add(g);
        UpdateToggleAllText();
    }

    /// <summary>Deplie tous les groupes, ou les replie tous s'ils le sont deja.</summary>
    [RelayCommand]
    private void ToggleAll()
    {
        bool expand = Groups.Any(g => !g.IsExpanded);
        foreach (var g in Groups) g.IsExpanded = expand;
        UpdateToggleAllText();
    }

    private void UpdateToggleAllText() => ToggleAllText = Groups.Count > 0 && Groups.All(g => g.IsExpanded) ? "Tout replier" : "Tout déplier";

    private void SetStatus(string text, bool error) { Status = text; HasError = error; }
}
