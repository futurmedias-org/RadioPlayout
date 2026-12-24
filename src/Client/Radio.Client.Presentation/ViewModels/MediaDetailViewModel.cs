using System.Collections.ObjectModel;
using System.Globalization;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Sections de la fiche (refonte 2026-10, lot D) : Identité (General), Antenne (Playback), Diffusion (Scheduling), Fichier (File), Historique (History).</summary>
public enum MediaDetailSection { General, File, Playback, Scheduling, History }

/// <summary>Une section de la fiche et son nom a l'ecran.</summary>
public sealed record MediaDetailSectionItem(MediaDetailSection Section, string Label);

/// <summary>Une nature d'element et son nom en francais (liste « Type » de la fiche : jamais « Music »).</summary>
public sealed record MediaKindOption(ItemKind Kind, string Name);

/// <summary>Un marqueur de la fiche, en lecture : nom du glossaire et valeur ecrite (« Intro · 0:17 »).</summary>
public sealed record MediaMarkerLine(string Label, string Value, string Hint);

/// <summary>Une case du masque de diffusion hebdomadaire (jour × heure locale, ADR-0028) ; IsOn = diffusable.</summary>
public sealed partial class WeekCellViewModel : ObservableObject
{
    public WeekCellViewModel(int dayOfWeek, int hour) { DayOfWeek = dayOfWeek; Hour = hour; }
    public int DayOfWeek { get; }
    public int Hour { get; }
    [ObservableProperty] private bool _isOn = true;
    public string Tooltip => $"{GridEditorViewModel.DayName(DayOfWeek)} {Hour:00}h · {(IsOn ? "diffusable" : "hors diffusion")}";
    partial void OnIsOnChanged(bool value) => OnPropertyChanged(nameof(Tooltip));
}

public sealed class WeekRowViewModel
{
    public WeekRowViewModel(int hour, IReadOnlyList<WeekCellViewModel> cells) { Hour = hour; Cells = cells; }
    public int Hour { get; }
    public string Label => $"{Hour:00}h";
    public IReadOnlyList<WeekCellViewModel> Cells { get; }
}

/// <summary>
/// En-tete d'un jour du masque : bouton « Lun »… qui ouvre ou ferme toute la colonne (ToggleWeekDay). Son nom accessible et son
/// infobulle disent en toutes lettres le jour et l'effet du prochain clic (« Mercredi : fermer les 24 heures »), jamais la couleur seule ;
/// sans le droit de modifier, un simple libelle dont l'infobulle dit pourquoi rien ne change.
/// </summary>
public sealed partial class WeekDayHeaderViewModel : ObservableObject
{
    private readonly IReadOnlyList<WeekCellViewModel> _cells;
    private readonly bool _canEdit;

    public WeekDayHeaderViewModel(int dayOfWeek, IReadOnlyList<WeekCellViewModel> cells, bool canEdit)
    {
        DayOfWeek = dayOfWeek;
        _cells = cells;
        _canEdit = canEdit;
        foreach (var c in cells) c.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(WeekCellViewModel.IsOn)) OnPropertyChanged(nameof(Hint)); };
    }

    public int DayOfWeek { get; }
    public string Name => GridEditorViewModel.DayName(DayOfWeek);
    /// <summary>Libelle court de l'en-tete : « Lun », « Mar »…</summary>
    public string Label => Name[..3];
    /// <summary>Colonne entierement ouverte : le prochain clic la ferme.</summary>
    public bool IsAllOn => _cells.All(c => c.IsOn);
    /// <summary>Faux : l'en-tete n'est qu'un libelle (ni bouton, ni Tab, ni survol), l'infobulle dit pourquoi.</summary>
    public bool CanEdit => _canEdit;
    public string Hint => _canEdit ? $"{Name} : {(IsAllOn ? "fermer" : "ouvrir")} les 24 heures" : $"{Name} : lecture seule, votre compte ne peut pas modifier le masque de diffusion";
}

public sealed class HistoryRowViewModel
{
    public HistoryRowViewModel(MediaHistoryEntryDto d)
    {
        // L'heure de passage n'est jamais coupee de sa date (audit 2026-10 : « dim. 27/09/2026 1… ») : un seul format, TimeText.DayAndTime.
        WhenText = TimeText.DayAndTime(d.StartedAtUtc.ToLocalTime());
        PlayedText = TimeText.Duration(TimeSpan.FromMilliseconds(d.PlayedMs));
        Source = d.Source == "server" ? "serveur" : string.IsNullOrWhiteSpace(d.HolderName) ? "studio" : d.HolderName.StartsWith("studio", StringComparison.OrdinalIgnoreCase) ? d.HolderName : $"studio {d.HolderName}";
        Note = d.Note ?? "";
    }
    public string WhenText { get; }
    public string PlayedText { get; }
    public string Source { get; }
    public string Note { get; }
}

/// <summary>
/// Fiche d'un element (refonte 2026-10, lot D). Une ligne de lecture en tete (nature, categorie, duree, passages, etat), puis cinq
/// sections dans l'ordre du metier : Identité (titre, artiste, annee, categorie, type et tags), Antenne (marqueurs en lecture, sonie,
/// l'editeur de cue pour les modifier), Diffusion (periode au calendrier, gain force, masque 168 h), Fichier, Historique (passages dates
/// en entier). L'edition demande le role Programmer (CanEdit) ; le serveur reverifie. Fermer avec des modifications non enregistrees se
/// confirme (<see cref="IsDirty"/>).
/// </summary>
public sealed partial class MediaDetailViewModel : ObservableObject
{
    private readonly IMediaStore _store;
    private MediaDetailDto? _dto;
    private string _savedSignature = "";
    private static readonly CultureInfo Fr = CultureInfo.GetCultureInfo("fr-FR");

    public MediaDetailViewModel(IMediaStore store, long mediaItemId, bool canEdit)
    {
        _store = store;
        MediaItemId = mediaItemId;
        CanEdit = canEdit;
        for (int h = 0; h < 24; h++) WeekRows.Add(new WeekRowViewModel(h, GridEditorViewModel.DisplayDays.Select(d => new WeekCellViewModel(d, h)).ToList()));
        foreach (var c in AllWeekCells) c.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(WeekCellViewModel.IsOn)) { OnPropertyChanged(nameof(WeekSummary)); OnPropertyChanged(nameof(IsDirty)); } };
        WeekDays = GridEditorViewModel.DisplayDays.Select(d => new WeekDayHeaderViewModel(d, AllWeekCells.Where(c => c.DayOfWeek == d).ToList(), canEdit)).ToList();
        PropertyChanged += (_, e) => { if (e.PropertyName is not (nameof(IsDirty) or nameof(Status) or nameof(HasError) or nameof(IsBusy) or nameof(SelectedSection) or nameof(HasExternalChange))) OnPropertyChanged(nameof(IsDirty)); };
    }

    public long MediaItemId { get; }
    public bool CanEdit { get; }
    public bool IsReadOnly => !CanEdit;
    /// <summary>Confirmations (suppression, fermeture avec des modifications) ; posee par la fenetre (null = sans confirmation, tests).</summary>
    public IDialogService? Dialogs { get; set; }
    /// <summary>Sections dans l'ordre du metier : Identité, Antenne, Diffusion, Fichier, Historique.</summary>
    public IReadOnlyList<MediaDetailSection> Sections { get; } = new[] { MediaDetailSection.General, MediaDetailSection.Playback, MediaDetailSection.Scheduling, MediaDetailSection.File, MediaDetailSection.History };
    /// <summary>Les memes, avec leur nom a l'ecran (casse de phrase).</summary>
    public IReadOnlyList<MediaDetailSectionItem> SectionItems { get; } = new[]
    {
        new MediaDetailSectionItem(MediaDetailSection.General, "Identité"), new MediaDetailSectionItem(MediaDetailSection.Playback, "Antenne"),
        new MediaDetailSectionItem(MediaDetailSection.Scheduling, "Diffusion"), new MediaDetailSectionItem(MediaDetailSection.File, "Fichier"),
        new MediaDetailSectionItem(MediaDetailSection.History, "Historique"),
    };
    public IReadOnlyList<ItemKind> Kinds { get; } = Enum.GetValues<ItemKind>();
    /// <summary>Natures proposees dans la liste « Type », avec leur nom francais (Wording.KindName).</summary>
    public IReadOnlyList<MediaKindOption> KindOptions { get; } = Enum.GetValues<ItemKind>().Select(k => new MediaKindOption(k, Wording.KindName(k))).ToList();
    public ObservableCollection<CategoryDto> Categories { get; } = new();
    /// <summary>Masque de diffusion 168 h : 24 lignes d'heures × 7 jours (lundi en premier).</summary>
    public ObservableCollection<WeekRowViewModel> WeekRows { get; } = new();
    public IEnumerable<WeekCellViewModel> AllWeekCells => WeekRows.SelectMany(r => r.Cells);
    /// <summary>En-tetes des 7 colonnes (lundi en premier) : un clic ouvre ou ferme tout le jour.</summary>
    public IReadOnlyList<WeekDayHeaderViewModel> WeekDays { get; }
    public string WeekSummary { get { int n = AllWeekCells.Count(c => c.IsOn); return n == WeekMasks.Length ? "168/168 : aucune restriction de diffusion" : $"{n}/168 heures diffusables"; } }
    public ObservableCollection<HistoryRowViewModel> History { get; } = new();

    [ObservableProperty] private MediaDetailSection _selectedSection = MediaDetailSection.General;
    [ObservableProperty] private string _windowTitle = "Fiche";
    [ObservableProperty] private string _status = "";
    [ObservableProperty] private bool _hasError;
    [ObservableProperty] private bool _isBusy;
    [ObservableProperty] private bool _isLoaded;

    // General
    [ObservableProperty] private string _title = "";
    [ObservableProperty] private string _artist = "";
    [ObservableProperty] private string _album = "";
    [ObservableProperty] private string _albumArtist = "";
    [ObservableProperty] private string _year = "";
    [ObservableProperty] private string _genre = "";
    [ObservableProperty] private string _label = "";
    [ObservableProperty] private string _publisher = "";
    [ObservableProperty] private string _author = "";
    [ObservableProperty] private string _composer = "";
    [ObservableProperty] private string _isrc = "";
    [ObservableProperty] private string _language = "";
    [ObservableProperty] private string _bpm = "";
    [ObservableProperty] private string _mood = "";
    [ObservableProperty] private string _energy = "";
    [ObservableProperty] private string _comment = "";

    // Programmation
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SummaryText))] private ItemKind _kind = ItemKind.Music;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SummaryText), nameof(CategoriesText))] private CategoryDto? _category;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsDisabled))] private bool _isEnabled = true;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(StartDay))] private string _startDate = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(EndDay))] private string _endDate = "";
    [ObservableProperty] private string _gainOverrideDb = "";

    /// <summary>Debut de validite au calendrier (DatePicker) ; ecrit le champ texte « AAAA-MM-JJ » que lit l'enregistrement.</summary>
    public DateTime? StartDay
    {
        get => DateTime.TryParseExact(StartDate, "yyyy-MM-dd", CultureInfo.InvariantCulture, DateTimeStyles.None, out var d) ? d : null;
        set => StartDate = value?.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture) ?? "";
    }

    /// <summary>Fin de validite au calendrier (DatePicker).</summary>
    public DateTime? EndDay
    {
        get => DateTime.TryParseExact(EndDate, "yyyy-MM-dd", CultureInfo.InvariantCulture, DateTimeStyles.None, out var d) ? d : null;
        set => EndDate = value?.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture) ?? "";
    }

    /// <summary>La fiche est hors diffusion (ancienne corbeille, migration) : ecrit dans l'en-tete.</summary>
    public bool IsDisabled => !IsEnabled;

    /// <summary>Ligne de lecture de l'en-tete (« lecture avant édition ») : « Musique · Nouveautés · 3:05 · 31 passages, dernier dim. 27/09 13:24 ».</summary>
    public string SummaryText
    {
        get
        {
            if (_dto is null) return "";
            var parts = new List<string> { Wording.KindName(Kind) };
            if (Category is { } c) parts.Add(HasSecondaryCategories ? $"{c.Name} (+ {string.Join(", ", SecondaryCategoryNames)})" : c.Name);
            parts.Add(TimeText.Duration(TimeSpan.FromMilliseconds(Math.Max(0, (_dto.Cues.CueOutMs ?? _dto.DurationMs) - _dto.Cues.CueInMs))));
            parts.Add(PlayStatsText);
            return string.Join(" · ", parts);
        }
    }

    /// <summary>Des champs ont change depuis le chargement ou le dernier enregistrement : fermer demande confirmation.</summary>
    public bool IsDirty => IsLoaded && CanEdit && Signature() != _savedSignature;

    private string Signature() => string.Join("\u001f", Title, Artist, Album, AlbumArtist, Year, Genre, Label, Publisher, Author, Composer, Isrc, Language, Bpm, Mood, Energy, Comment,
        Kind, Category?.Id, StartDate, EndDate, GainOverrideDb, string.Concat(AllWeekCells.Select(c => c.IsOn ? '1' : '0')));

    // Lecture seule
    /// <summary>
    /// Categories secondaires (contrat 1.33), dans l'ordre de leur ajout : la fiche les montre en etiquettes qui se retirent et s'ajoutent
    /// sur place (MediaDetailViewModel.Secondary.cs) ; la liste garde « Ajouter aussi à… » et « Retirer de cette catégorie ». Vide face a
    /// un serveur plus ancien. L'enregistrement de la fiche n'y touche jamais.
    /// </summary>
    public IReadOnlyList<string> SecondaryCategoryNames => _dto?.SecondaryCategoryIds is { Count: > 0 } ids
        ? ids.Select(id => Categories.FirstOrDefault(c => c.Id == id)?.Name ?? $"catégorie n° {id}").ToList() : Array.Empty<string>();
    public bool HasSecondaryCategories => SecondaryCategoryNames.Count > 0;
    /// <summary>« Aussi dans : Danse, Classiques 80 » sous la categorie principale.</summary>
    public string SecondaryCategoriesText => HasSecondaryCategories ? "Aussi dans : " + string.Join(", ", SecondaryCategoryNames) : "";
    /// <summary>Toutes les categories du titre : « Courant (principale), Danse, Classiques 80 ».</summary>
    public string CategoriesText => string.Join(", ", new[] { Category is { } c ? (HasSecondaryCategories ? c.Name + " (principale)" : c.Name) : null }.Concat(SecondaryCategoryNames).Where(s => !string.IsNullOrEmpty(s)));

    private void NotifySecondaryCategories()
    {
        OnPropertyChanged(nameof(SecondaryCategoryNames));
        OnPropertyChanged(nameof(HasSecondaryCategories));
        OnPropertyChanged(nameof(SecondaryCategoriesText));
        OnPropertyChanged(nameof(CategoriesText));
        RefreshSecondaryTags();
    }

    public string FilePath => _dto?.FilePath ?? "";
    public string FileInfoText => _dto is null ? "" : $"{_dto.Codec ?? "?"} · {_dto.SampleRate?.ToString("N0", Fr) ?? "?"} Hz · {_dto.Channels?.ToString() ?? "?"} canaux · {_dto.BitrateKbps?.ToString() ?? "?"} kb/s · {(_dto.FileSize / (1024.0 * 1024)).ToString("0.0", Fr)} Mo";
    public string DurationText => _dto is null ? "" : TimeText.Duration(TimeSpan.FromMilliseconds(_dto.DurationMs));
    /// <summary>Sonie (EBU R128, glossaire : jamais « loudness ») : « −11,8 LUFS · plage 6,7 LU · crête vraie −0,8 dBTP · ReplayGain −1,5 dB ».</summary>
    public string LoudnessText => _dto is null ? "" : _dto.LoudnessLufs is { } l
        ? $"{Num(l)} LUFS · plage {(_dto.LoudnessRangeLu is { } r ? Num(r) : "?")} LU · crête vraie {(_dto.TruePeakDbtp is { } p ? Num(p) : "?")} dBTP · ReplayGain {(_dto.ReplayGainDb is { } g ? CueEditorViewModel.Decibels(g) : "?")}"
        : "non analysée";
    public string AnalyzedText => _dto?.AnalyzedAt is { } a ? "analysée le " + TimeText.DayAndTime(a.ToLocalTime()) : "jamais analysée";
    public string MissingText => _dto is { IsMissing: true } ? "FICHIER MANQUANT" : "";
    public bool IsMissing => _dto?.IsMissing == true;
    public string FoldersText => _dto is null || _dto.Folders.Count == 0 ? "aucun dossier" : string.Join(" · ", _dto.Folders);
    /// <summary>Les marqueurs effectifs en une ligne (infobulle, tests) : « début 0:00 · intro 0:17 · outro 2:50 · enchaînement 3:01 · fin 3:05 · fondu de sortie 3 s ».</summary>
    public string CuesText => string.Join(" · ", MarkerLines.Select(m => m.Label.ToLowerInvariant() + " " + m.Value));
    /// <summary>Les marqueurs effectifs, en lecture (section Antenne) : vocabulaire du glossaire, duree du poste, unites ecrites.</summary>
    public IReadOnlyList<MediaMarkerLine> MarkerLines
    {
        get
        {
            if (_dto is null) return Array.Empty<MediaMarkerLine>();
            var c = _dto.Cues;
            string Ms(int? v) => v is { } x ? TimeText.Duration(TimeSpan.FromMilliseconds(x)) : "non posé";
            return new[]
            {
                new MediaMarkerLine("Début", Ms(c.CueInMs), "premier instant audible"),
                new MediaMarkerLine("Intro", Ms(c.IntroEndMs), "fin d'intro : on peut parler jusque-là"),
                new MediaMarkerLine("Outro", Ms(c.OutroStartMs), "début de la partie finale"),
                new MediaMarkerLine("Enchaînement", Ms(c.SegueMs), "le suivant démarre ici"),
                new MediaMarkerLine("Fin", Ms(c.CueOutMs ?? _dto.DurationMs), "dernier instant utile"),
                new MediaMarkerLine("Fondu de sortie", c.FadeOutMs is { } f && f > 0 ? TimeText.Seconds(f) : "aucun", "démarre à l'enchaînement"),
            };
        }
    }
    public string AddedText => _dto is null ? "" : "ajouté le " + _dto.AddedAt.ToLocalTime().ToString("dd/MM/yyyy", Fr) + " · modifié le " + TimeText.DayAndTime(_dto.UpdatedAt.ToLocalTime());
    public string PlayStatsText => _dto is null ? "" : _dto.PlayCount == 0 ? "jamais diffusé"
        : $"{_dto.PlayCount.ToString("N0", Fr)} passage{(_dto.PlayCount > 1 ? "s" : "")}{(_dto.LastPlayedAt is { } l ? ", dernier " + l.ToLocalTime().ToString("ddd dd/MM HH:mm", Fr) : "")}";

    private static string Num(double v) => (v < 0 ? TimeText.Minus : "") + Math.Abs(v).ToString("0.0", Fr);
    [ObservableProperty] private string _historySummary = "";

    /// <summary>La vue ouvre l'editeur de cue sur cet element.</summary>
    public event Action<long>? CueEditorRequested;
    /// <summary>Fiche enregistree : le navigateur relit la ligne.</summary>
    public event Action<long>? Saved;
    /// <summary>Fiche supprimee pour de bon depuis la fiche : le navigateur retire la ligne, l'ecran ferme la fiche.</summary>
    public event Action<long>? Deleted;
    /// <summary>Fiche remise en diffusion (true) ou mise hors diffusion face a un serveur ancien (false) : le navigateur retire ou relit la ligne.</summary>
    public event Action<long, bool>? EnabledChanged;

    /// <summary>Supprimer depuis la fiche : le droit de supprimer, sur un magasin qui le sait.</summary>
    public bool CanDelete => CanEdit && _store.CanDeleteMedia;
    /// <summary>« Supprimer… » (definitif) ; « Mettre hors diffusion… » face a un serveur de moins de 1.24, qui n'a que l'ancienne corbeille.</summary>
    public string DeleteLabel => _store.DeletesForGood ? "Supprimer…" : "Mettre hors diffusion…";
    public string DeleteTooltip => _store.DeletesForGood
        ? "Supprimer la fiche et son fichier du serveur, définitivement (confirmation, irréversible) ; l'historique de diffusion reste"
        : "Ce serveur ne supprime pas encore : la fiche passe hors diffusion, son fichier est gardé (confirmation)";
    /// <summary>« Mettre hors diffusion… » n'a de sens que sur une fiche diffusable ; « Supprimer… », toujours.</summary>
    public bool ShowDelete => CanDelete && (_store.DeletesForGood || IsEnabled);
    /// <summary>Une fiche hors diffusion se remet en diffusion d'un clic.</summary>
    public bool ShowRestore => CanDelete && !IsEnabled;

    partial void OnIsEnabledChanged(bool value) { OnPropertyChanged(nameof(IsDisabled)); OnPropertyChanged(nameof(ShowDelete)); OnPropertyChanged(nameof(ShowRestore)); NotifyCommands(); RefreshSecondaryTags(); }

    private bool CanDeleteItem() => CanDelete && IsLoaded && !IsBusy && (_store.DeletesForGood || IsEnabled);

    /// <summary>
    /// Supprimer la fiche et son fichier, en un seul geste (contrat 1.24) : l'apercu du serveur d'abord (refus nommes, heures a venir), la question en rouge, puis la
    /// suppression confirmee. Face a un serveur plus ancien : mise hors diffusion, fichier garde, et la question le dit.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanDeleteItem))]
    private async Task DeleteItem()
    {
        if (!_store.DeletesForGood)
        {
            if (Dialogs is { } old && !await old.ConfirmAsync($"Mettre {TimeText.ItemQuoted(Artist, Title)} hors diffusion ?",
                    "Ce serveur ne supprime pas encore (contrat 1.24 requis) : la fiche sort des tirages et de l'antenne, son fichier est gardé. « Remettre en diffusion » la remet.",
                    "Mettre hors diffusion", ConfirmSeverity.Normal, "Annuler")) return;
            await RunAsync(async () =>
            {
                if (!await _store.DisableAsync(MediaItemId)) { SetStatus("Déjà hors diffusion (ou fiche introuvable).", true); return; }
                IsEnabled = false;
                if (_dto is not null) _dto = _dto with { IsEnabled = false };
                SetStatus("Fiche mise hors diffusion : fichier gardé, exclue des tirages.", false);
                EnabledChanged?.Invoke(MediaItemId, false);
            });
            return;
        }
        MediaDeleteResultDto? preview = null;
        await RunAsync(async () => preview = await _store.DeleteAsync(new MediaDeleteRequest(new[] { MediaItemId })));
        if (preview is null) return;
        if (preview.Deletable == 0)
        {
            SetStatus(preview.Refused.Count > 0 ? $"Suppression impossible : {TimeText.ItemQuoted(Artist, Title)} {preview.Refused[0].Reason}." : "Fiche introuvable : elle a déjà été supprimée.", true);
            return;
        }
        if (Dialogs is { } dlg && !await dlg.ConfirmAsync(preview.ConfirmQuestion ?? MediaDeleteRules.Question(1, MediaDeleteRules.Label(Artist, Title)),
                preview.ConfirmDetail ?? MediaDeleteRules.Detail(1, preview.FutureLines, preview.Refused, 0), "Supprimer définitivement", ConfirmSeverity.Destructive, "Annuler")) return;
        await RunAsync(async () =>
        {
            var done = await _store.DeleteAsync(new MediaDeleteRequest(new[] { MediaItemId }, Confirmed: true));
            if (done.Deleted.Count == 0)
            {
                SetStatus(done.Refused.Count > 0 ? $"Suppression impossible : {TimeText.ItemQuoted(Artist, Title)} {done.Refused[0].Reason}." : "Fiche introuvable : elle a déjà été supprimée.", true);
                return;
            }
            IsDeleted = true;
            SetStatus(MediaDeleteRules.Summary(done), false);
            Deleted?.Invoke(MediaItemId);
        });
    }

    /// <summary>La fiche n'existe plus sur le serveur : plus rien ne s'enregistre.</summary>
    [ObservableProperty] private bool _isDeleted;

    partial void OnIsDeletedChanged(bool value) { NotifyCommands(); RefreshSecondaryTags(); }

    private bool CanRestoreItem() => CanDelete && IsLoaded && !IsBusy && !IsEnabled;

    /// <summary>Remettre en diffusion une fiche hors diffusion, sans passer par ENREGISTRER (les autres champs modifies restent a enregistrer).</summary>
    [RelayCommand(CanExecute = nameof(CanRestoreItem))]
    private async Task RestoreItem()
    {
        await RunAsync(async () =>
        {
            if (!await _store.RestoreAsync(MediaItemId)) { SetStatus("Déjà diffusable (ou fiche introuvable).", true); return; }
            IsEnabled = true;
            if (_dto is not null) _dto = _dto with { IsEnabled = true };
            SetStatus("Fiche remise en diffusion : de nouveau tirée et diffusable.", false);
            EnabledChanged?.Invoke(MediaItemId, true);
        });
    }

    /// <summary>
    /// Relit la fiche. Tout est lu d'abord (fiche, categories, historique), puis les champs sont ecrits et la signature enregistree d'un seul tenant,
    /// sans attente entre les deux : un choix fait pendant la lecture n'est jamais tenu pour enregistre.
    /// <paramref name="keepEdits"/> : relecture silencieuse (change ailleurs) ; si l'operateur a modifie la fiche pendant la lecture, ses champs
    /// restent et le bandeau « Modifié ailleurs » le dit.
    /// </summary>
    public async Task LoadAsync(bool keepEdits = false)
    {
        await RunAsync(async () =>
        {
            int secondaryBefore = _secondaryVersion;
            var dto = await _store.DetailAsync(MediaItemId) ?? throw new InvalidOperationException($"élément #{MediaItemId} introuvable");
            // Ordre de l'arbre (parents d'abord, tri naturel) : la liste ecrit le chemin « Bruitages › Foule » de chaque categorie.
            IReadOnlyList<CategoryDto> categories = Array.Empty<CategoryDto>();
            try { categories = CategoryOrder.PreOrder(await _store.CategoriesAsync()).ToList(); } catch (Exception) { }
            var history = await _store.HistoryAsync(MediaItemId, 100);
            if (keepEdits && IsDirty) { HasExternalChange = true; return; }
            // Un ajout ou un retrait d'etiquette a abouti pendant la lecture : son resultat est plus recent que la fiche lue.
            if (_secondaryVersion != secondaryBefore && _dto is not null) dto = dto with { SecondaryCategoryIds = _dto.SecondaryCategoryIds };
            _dto = dto;
            Categories.Clear();
            foreach (var c in categories) Categories.Add(c);
            Title = dto.Title; Artist = dto.Artist; Album = dto.Album ?? ""; AlbumArtist = dto.AlbumArtist ?? ""; Year = dto.Year?.ToString() ?? ""; Genre = dto.Genre ?? "";
            Label = dto.Label ?? ""; Publisher = dto.Publisher ?? ""; Author = dto.Author ?? ""; Composer = dto.Composer ?? ""; Isrc = dto.Isrc ?? ""; Language = dto.Language ?? "";
            Bpm = dto.Bpm?.ToString() ?? ""; Mood = dto.Mood ?? ""; Energy = dto.Energy?.ToString() ?? ""; Comment = dto.Comment ?? "";
            Kind = dto.Kind; Category = Categories.FirstOrDefault(c => c.Id == dto.CategoryId); IsEnabled = dto.IsEnabled;
            StartDate = dto.StartDate?.ToLocalTime().ToString("yyyy-MM-dd") ?? ""; EndDate = dto.EndDate?.ToLocalTime().ToString("yyyy-MM-dd") ?? "";
            GainOverrideDb = dto.GainOverrideDb?.ToString("0.0", CultureInfo.InvariantCulture) ?? "";
            string mask = dto.WeekMask ?? WeekMasks.FromLegacy(dto.DaypartHoursMask, dto.DaypartDaysMask);
            foreach (var c in AllWeekCells) c.IsOn = WeekMasks.IsAllowed(mask, (DayOfWeek)c.DayOfWeek, c.Hour);
            WindowTitle = TimeText.ItemLabel(dto.Artist, dto.Title);
            NotifySecondaryCategories();
            History.Clear();
            if (history is not null)
            {
                foreach (var e in history.Entries) History.Add(new HistoryRowViewModel(e));
                HistorySummary = $"{history.PlayCount} passage{(history.PlayCount > 1 ? "s" : "")} au total · {history.Last7Days} sur 7 jours · {history.Last30Days} sur 30 jours";
            }
            _savedSignature = Signature();
            IsLoaded = true;
            HasExternalChange = false;
            foreach (var p in new[] { nameof(FilePath), nameof(FileInfoText), nameof(DurationText), nameof(LoudnessText), nameof(AnalyzedText), nameof(MissingText), nameof(IsMissing), nameof(FoldersText), nameof(CuesText), nameof(MarkerLines), nameof(AddedText), nameof(PlayStatsText), nameof(SummaryText), nameof(IsDirty) })
                OnPropertyChanged(p);
        });
    }

    /// <summary>Requete de mise a jour a partir des champs ; erreurs de saisie retournees (vide = valide).</summary>
    public (MediaUpdateRequest? Request, IReadOnlyList<string> Errors) BuildRequest()
    {
        var errors = new List<string>();
        if (string.IsNullOrWhiteSpace(Title)) errors.Add("Le titre est obligatoire");
        int? year = ParseInt(Year, "Année", 1900, 2100, errors);
        int? bpm = ParseInt(Bpm, "BPM", 20, 400, errors);
        int? energy = ParseInt(Energy, "Énergie", 0, 10, errors);
        DateTime? start = ParseDate(StartDate, "Date de début", errors);
        DateTime? end = ParseDate(EndDate, "Date de fin", errors);
        if (start is { } s && end is { } e && e < s) errors.Add("La date de fin précède la date de début");
        double? gain = null;
        if (!string.IsNullOrWhiteSpace(GainOverrideDb))
        {
            if (double.TryParse(GainOverrideDb.Replace(',', '.'), NumberStyles.Float, CultureInfo.InvariantCulture, out var g) && g is >= -24 and <= 12) gain = g;
            else errors.Add("Gain forcé : nombre entre -24 et +12 dB");
        }
        var chars = new char[WeekMasks.Length];
        foreach (var c in AllWeekCells) chars[WeekMasks.Index((DayOfWeek)c.DayOfWeek, c.Hour)] = c.IsOn ? '1' : '0';
        string? weekMask = WeekMasks.Normalize(new string(chars));
        if (AllWeekCells.All(c => !c.IsOn)) errors.Add("Masque de diffusion : au moins une heure");
        // Anciens masques heures × jours, derives pour les lecteurs qui ne connaissent pas le masque 168 h : heures et jours ou au moins une case est ouverte.
        int hoursMask = 0, daysMask = 0;
        for (int h = 0; h < 24; h++) if (AllWeekCells.Any(c => c.Hour == h && c.IsOn)) hoursMask |= 1 << h;
        for (int d = 0; d < 7; d++) if (AllWeekCells.Any(c => c.DayOfWeek == d && c.IsOn)) daysMask |= 1 << d;
        if (hoursMask == 0xFFFFFF) hoursMask = 0;
        if (daysMask == 0x7F) daysMask = 0;
        if (errors.Count > 0) return (null, errors);
        return (new MediaUpdateRequest(Title.Trim(), Artist.Trim(), N(Album), N(AlbumArtist), year, N(Genre), N(Label), N(Publisher), N(Author), N(Composer), N(Isrc), N(Language), bpm, N(Mood), energy, N(Comment),
            Kind, Category?.Id, IsEnabled, start, end, hoursMask, daysMask, gain, weekMask), errors);
    }

    private static string? N(string s) => string.IsNullOrWhiteSpace(s) ? null : s.Trim();

    private static int? ParseInt(string s, string label, int min, int max, List<string> errors)
    {
        if (string.IsNullOrWhiteSpace(s)) return null;
        if (int.TryParse(s.Trim(), out var v) && v >= min && v <= max) return v;
        errors.Add($"{label} : entier entre {min} et {max}");
        return null;
    }

    private static DateTime? ParseDate(string s, string label, List<string> errors)
    {
        if (string.IsNullOrWhiteSpace(s)) return null;
        if (DateTime.TryParseExact(s.Trim(), new[] { "yyyy-MM-dd", "dd/MM/yyyy" }, CultureInfo.InvariantCulture, DateTimeStyles.AssumeLocal, out var d)) return d.ToUniversalTime();
        errors.Add($"{label} : date illisible (choisissez-la au calendrier)");
        return null;
    }

    private bool CanSave() => CanEdit && IsLoaded && !IsBusy && !IsDeleted;

    [RelayCommand(CanExecute = nameof(CanSave))]
    private async Task Save()
    {
        var (request, errors) = BuildRequest();
        if (request is null) { SetStatus(string.Join(" · ", errors), true); return; }
        // Ce qui part au serveur : un champ change pendant l'enregistrement reste a enregistrer.
        string sent = Signature();
        await RunAsync(async () =>
        {
            var before = SecondaryCategoryNames;
            _dto = await _store.UpdateAsync(MediaItemId, request);
            // La nature a pu changer : le serveur retire les categories secondaires qu'elle n'admet plus ; la fiche le dit.
            var dropped = before.Except(SecondaryCategoryNames).Where(n => n != Category?.Name).ToList();
            NotifySecondaryCategories();
            WindowTitle = TimeText.ItemLabel(_dto.Artist, _dto.Title);
            _savedSignature = sent;
            OnPropertyChanged(nameof(AddedText));
            OnPropertyChanged(nameof(SummaryText));
            OnPropertyChanged(nameof(IsDirty));
            SetStatus($"Fiche enregistrée à {TimeText.TimeOfDay(DateTime.Now)}." + (dropped.Count == 0 ? "" : $" Plus dans : {string.Join(", ", dropped)} (la nature ne va plus avec {(dropped.Count == 1 ? "elle" : "elles")})."), false);
            HasExternalChange = false; // la fiche enregistree est la version du serveur
            Saved?.Invoke(MediaItemId);
        });
    }

    [RelayCommand]
    private Task Reload() => ReloadDroppingChecksAsync();

    /// <summary>
    /// « Recharger » demande par l'operateur : la version du serveur remplace la fiche, cases en attente comprises (elles ne partent pas apres ce
    /// que l'operateur a demande a voir) ; la fiche dit lesquelles ont ete abandonnees. Les relectures silencieuses, elles, les gardent.
    /// </summary>
    private async Task ReloadDroppingChecksAsync()
    {
        string dropped = DropPendingChecks();
        await LoadAsync();
        if (dropped.Length > 0) SetStatus($"Fiche rechargée. Cases non envoyées : {dropped}.", false);
    }

    // ------------------------------------------------------------------ change ailleurs (contrat 1.14)

    /// <summary>La mediatheque a change ailleurs alors que des champs attendent d'etre enregistres : bandeau « Modifié ailleurs · Recharger ».</summary>
    [ObservableProperty] private bool _hasExternalChange;
    public string ExternalChangeText => SyncText.ModifiedElsewhere;

    /// <summary>
    /// La mediatheque (ou ses categories) a change ailleurs : fiche intacte, relue en silence (section courante gardee) ; champs modifies,
    /// rien n'est ecrase et le bandeau le dit.
    /// </summary>
    public async Task OnExternalChangeAsync()
    {
        if (!IsLoaded || IsBusy) return;
        if (IsDirty) { HasExternalChange = true; return; }
        await LoadAsync(keepEdits: true);
    }

    /// <summary>« Recharger » du bandeau : la version du serveur remplace les champs modifies (confirmation, rien n'est perdu sans le dire).</summary>
    [RelayCommand]
    private async Task ReloadExternal()
    {
        if (IsDirty && Dialogs is { } dlg && !await dlg.ConfirmAsync($"Recharger la fiche de {TimeText.ItemQuoted(Artist, Title)} ?",
                "Elle a été modifiée ailleurs ; vos champs non enregistrés seront remplacés par la version du serveur.", "Recharger", ConfirmSeverity.Destructive, "Continuer l'édition"))
            return;
        await ReloadDroppingChecksAsync();
    }

    [RelayCommand]
    private void OpenCueEditor() => CueEditorRequested?.Invoke(MediaItemId);

    [RelayCommand]
    private void ToggleWeekCell(WeekCellViewModel cell) { if (CanEdit) cell.IsOn = !cell.IsOn; }

    /// <summary>En-tete de jour : ouvre toute la colonne, ou la ferme si elle est deja entierement ouverte.</summary>
    [RelayCommand]
    private void ToggleWeekDay(int dayOfWeek)
    {
        if (!CanEdit) return;
        var col = AllWeekCells.Where(c => c.DayOfWeek == dayOfWeek).ToList();
        bool all = col.All(c => c.IsOn);
        foreach (var c in col) c.IsOn = !all;
    }

    /// <summary>Bouton d'heure : ouvre toute la ligne (les 7 jours), ou la ferme si elle est deja entierement ouverte.</summary>
    [RelayCommand]
    private void ToggleWeekHour(int hour)
    {
        if (!CanEdit) return;
        var row = AllWeekCells.Where(c => c.Hour == hour).ToList();
        bool all = row.All(c => c.IsOn);
        foreach (var c in row) c.IsOn = !all;
    }

    [RelayCommand]
    private void AllWeek() { foreach (var c in AllWeekCells) c.IsOn = true; }

    [RelayCommand]
    private void InvertWeek() { foreach (var c in AllWeekCells) c.IsOn = !c.IsOn; }

    partial void OnIsLoadedChanged(bool value) { NotifyCommands(); RefreshSecondaryTags(); }

    private void NotifyCommands() { SaveCommand.NotifyCanExecuteChanged(); DeleteItemCommand.NotifyCanExecuteChanged(); RestoreItemCommand.NotifyCanExecuteChanged(); NotifySecondaryCommands(); }

    private void SetStatus(string text, bool error) { Status = text; HasError = error; }

    private async Task RunAsync(Func<Task> action)
    {
        IsBusy = true;
        SaveCommand.NotifyCanExecuteChanged();
        DeleteItemCommand.NotifyCanExecuteChanged(); RestoreItemCommand.NotifyCanExecuteChanged(); NotifySecondaryCommands();
        try { await action(); }
        catch (Exception ex) { SetStatus(ex.Message, true); }
        finally { IsBusy = false; NotifyCommands(); }
    }
}
