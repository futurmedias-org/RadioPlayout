using System.Collections.ObjectModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Un creneau d'une sequence musicale : une categorie (ou, pour les sequences importees, une source decrite par son libelle).</summary>
public sealed class SequenceSlotViewModel
{
    public SequenceSlotViewModel(SequenceBlockViewModel block, CategoryDto? category, MusicTemplateSlotDto? dto = null)
    {
        Block = block;
        Category = category;
        Id = dto?.Id ?? 0;
        Source = dto?.Source ?? new PickSourceDto(category?.Id, null, null, null, null, null, null, null);
        Label = category?.Code ?? dto?.Label ?? "?";
        Name = category?.Name ?? dto?.Label ?? "source inconnue";
    }

    /// <summary>Copie du creneau dans un autre bloc (glisser-deposer entre blocs) : meme categorie, meme identifiant.</summary>
    public SequenceSlotViewModel MovedTo(SequenceBlockViewModel block) => new(block, Category, new MusicTemplateSlotDto(Id, 0, Label, Source, block.Number));

    public SequenceBlockViewModel Block { get; }
    public int Id { get; }
    public CategoryDto? Category { get; }
    public PickSourceDto Source { get; }
    /// <summary>Code de la categorie (ce qui s'ecrit dans la case et dans le resume du bloc).</summary>
    public string Label { get; }
    public string Name { get; }
    public string? Color => Category?.Color;
    public MusicTemplateSlotDto ToDto(int position) => new(Id, position, Label, Source, Block.Number);
}

/// <summary>Un bloc d'une sequence : la suite ordonnee des categories que la generation boucle dans les creneaux de l'horloge portant ce numero.</summary>
public sealed partial class SequenceBlockViewModel : ObservableObject
{
    /// <param name="categories">Categories proposees par la liste deroulante du bloc (celles de l'editeur) ; vide si rien n'est donne.</param>
    public SequenceBlockViewModel(int number, IReadOnlyList<CategoryDto>? categories = null)
    {
        Number = number;
        Categories = categories ?? Array.Empty<CategoryDto>();
        Slots.CollectionChanged += (_, _) => { OnPropertyChanged(nameof(Summary)); OnPropertyChanged(nameof(CountText)); OnPropertyChanged(nameof(IsEmpty)); };
    }

    public int Number { get; }
    public string Title => $"Bloc {Number}";
    public ObservableCollection<SequenceSlotViewModel> Slots { get; } = new();
    /// <summary>
    /// Categories de la liste deroulante du bloc : lues sur le bloc, comme son choix, jamais sur un ancetre de la vue (qui se vide le premier
    /// quand la vue se detache).
    /// </summary>
    public IReadOnlyList<CategoryDto> Categories { get; }
    /// <summary>Categorie choisie dans la liste deroulante du bloc, ajoutee par « + ».</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CategoryToAddChoice))] private CategoryDto? _categoryToAdd;
    /// <summary>Choix de la liste deroulante (poste Avalonia) : elle n'a pas d'entree « aucune », un null qui en vient (liste relue, vue detachee) est ignore.</summary>
    public CategoryDto? CategoryToAddChoice { get => CategoryToAdd; set { if (value is not null) CategoryToAdd = value; } }
    /// <summary>Qui joue ce bloc : « joué par STD, MATIN », « aucune horloge ne joue ce bloc », vide quand la sequence n'est pas dans la grille.</summary>
    [ObservableProperty] private string _usageText = "";
    /// <summary>Aucune horloge de la grille ne joue ce bloc (ecrit en ambre).</summary>
    [ObservableProperty] private bool _isUnused;
    public string Summary => Slots.Count == 0 ? "bloc vide : ajouter une catégorie" : string.Join(" › ", Slots.Select(s => s.Label));
    public string CountText => Slots.Count switch { 0 => "aucune catégorie", 1 => "1 catégorie", var n => $"{n} catégories" };
    public bool IsEmpty => Slots.Count == 0;
}

/// <summary>
/// Onglet SÉQUENCES de la fenetre Programmation (refonte 2026-10, audit § 6) : liste des sequences musicales de la station, une
/// colonne etroite par bloc (categories empilees, glisser-deposer d'un bloc a l'autre), qui utilise la sequence (« Utilisée par STD (blocs 1
/// et 2) · 112 cases de la grille ») et quel bloc n'est joue par aucune horloge, creation, duplication, enregistrement, suppression d'une
/// sequence qui ne sert plus (contrat 1.28). La grille (onglet GRILLE) affecte une sequence par case. Sans framework d'interface : tout est testable.
/// </summary>
public sealed partial class SequenceEditorViewModel : ObservableObject
{
    private readonly ILogStore _store;
    private readonly IDialogService _dialogs;
    private readonly int _stationId;
    private bool _loadingSelection;
    private IReadOnlyList<ClockDto> _clocks = Array.Empty<ClockDto>();
    private IReadOnlyList<GridAssignmentDto> _grid = Array.Empty<GridAssignmentDto>();
    private IReadOnlyList<GridExceptionDto> _exceptions = Array.Empty<GridExceptionDto>();

    public SequenceEditorViewModel(ILogStore store, IDialogService dialogs, int stationId)
    {
        _store = store;
        _dialogs = dialogs;
        _stationId = stationId;
        AddPicker.Picked += OnAddPicked;
        AddPicker.Cancelled += () => AddTarget = null;
        CategoryPanel.Picked += OnPanelPicked;
    }

    // ------------------------------------------------------------------ categories par dossier

    /// <summary>
    /// Volet des categories, rangees comme dans la mediatheque (categorie parente, nature) : on en glisse une dans un bloc, a la place voulue, ou
    /// dans « Ajouter un bloc » ; double-clic ou Entrée l'ajoutent apres la categorie choisie dans un bloc (a defaut en fin du dernier bloc).
    /// </summary>
    public CategoryTreePickerViewModel CategoryPanel { get; } = new();

    /// <summary>Fenetre d'ajout d'un bloc (« Ajouter une catégorie… », Inser) : le meme arbre, avec recherche ; Entrée ou double-clic ajoute.</summary>
    public CategoryTreePickerViewModel AddPicker { get; } = new();

    /// <summary>Bloc qui recoit la categorie de la fenetre d'ajout (null : fenetre fermee).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(AddTitle), nameof(AddWhereText), nameof(AddButtonText))] private SequenceBlockViewModel? _addTarget;
    private int _addIndex;

    /// <summary>Titre de la fenetre d'ajout : « Ajouter une catégorie au bloc 2 ».</summary>
    public string AddTitle => AddTarget is { } b ? $"Ajouter une catégorie au bloc {b.Number}" : "Ajouter une catégorie";
    /// <summary>Ou la categorie ira : « en fin de bloc, en 5e position » ou « après HIT, en 3e position ».</summary>
    public string AddWhereText => AddTarget is not { } b ? ""
        : _addIndex >= b.Slots.Count ? $"En fin de bloc, en {Rank(_addIndex + 1)} position."
        : _addIndex == 0 ? "En tête du bloc." : $"Après {b.Slots[_addIndex - 1].Label}, en {Rank(_addIndex + 1)} position.";
    public string AddButtonText => AddTarget is { } b ? $"Ajouter au bloc {b.Number}" : "Ajouter";

    /// <summary>Categorie choisie dans un bloc (posee par l'ecran, comme pour Ctrl+↑/↓ et Suppr) : Inser et le volet ajoutent apres elle.</summary>
    public SequenceSlotViewModel? CurrentSlot { get; set; }

    /// <summary>Une categorie vient d'etre ajoutee par le volet, la fenetre d'ajout ou un depot : la vue la choisit et lui donne le clavier.</summary>
    public event Action<SequenceSlotViewModel>? SlotAdded;

    /// <summary>« 1re », « 2e », « 3e »…</summary>
    public static string Rank(int position) => position == 1 ? "1re" : $"{position}e";

    /// <summary>« Ajouter une catégorie… » d'un bloc : la fenetre d'ajout, la categorie ira en fin de bloc.</summary>
    [RelayCommand]
    private void OpenAdd(SequenceBlockViewModel? block) => OpenAddAt(block, block?.Slots.Count ?? 0);

    /// <summary>Inser sur une categorie d'un bloc : la fenetre d'ajout, la categorie ira juste apres elle.</summary>
    [RelayCommand]
    private void OpenAddAfter(SequenceSlotViewModel? slot)
    {
        if (slot is null || slot.Block.Slots.IndexOf(slot) is not (>= 0 and var i)) return;
        OpenAddAt(slot.Block, i + 1);
    }

    /// <summary>Ouvre la fenetre d'ajout pour le bloc <paramref name="block"/>, la categorie choisie ira a la place <paramref name="index"/>.</summary>
    public void OpenAddAt(SequenceBlockViewModel? block, int index)
    {
        if (block is null || !Blocks.Contains(block) || !IsEditable) return;
        _addIndex = Math.Clamp(index, 0, block.Slots.Count);
        AddTarget = null; // la place change meme si le bloc reste le meme : les textes se relisent
        AddTarget = block;
        AddPicker.Open();
    }

    [RelayCommand]
    private void CloseAdd() => AddPicker.Close();

    private void OnAddPicked(CategoryDto category)
    {
        var block = AddTarget;
        AddTarget = null;
        if (block is null || !Blocks.Contains(block)) return;
        var slot = InsertCategory(block, _addIndex, category);
        if (slot is not null) SlotAdded?.Invoke(slot);
    }

    /// <summary>Double-clic ou Entrée dans le volet : apres la categorie choisie dans un bloc, a defaut en fin du dernier bloc.</summary>
    private void OnPanelPicked(CategoryDto category)
    {
        SequenceSlotViewModel? slot;
        if (CurrentSlot is { } current && Blocks.Contains(current.Block) && current.Block.Slots.IndexOf(current) is >= 0 and var i)
            slot = InsertCategory(current.Block, i + 1, category);
        else if (Blocks.Count > 0)
            slot = InsertCategory(Blocks[^1], Blocks[^1].Slots.Count, category);
        else
            slot = AddBlockWith(category);
        if (slot is not null) SlotAdded?.Invoke(slot);
    }

    /// <summary>
    /// Pose la categorie a la place <paramref name="index"/> du bloc (depot du volet, fenetre d'ajout). Rend la nouvelle case (null : bloc inconnu
    /// ou edition impossible pendant une suppression).
    /// </summary>
    public SequenceSlotViewModel? InsertCategory(SequenceBlockViewModel block, int index, CategoryDto category)
    {
        if (!Blocks.Contains(block) || !IsEditable) return null;
        int at = Math.Clamp(index, 0, block.Slots.Count);
        var slot = new SequenceSlotViewModel(block, Categories.FirstOrDefault(c => c.Id == category.Id) ?? category);
        block.Slots.Insert(at, slot);
        OnPropertyChanged(nameof(SlotCount));
        Touch();
        SetStatus($"{slot.Label} ajouté au bloc {block.Number}, en {Rank(at + 1)} position", false);
        return slot;
    }

    /// <summary>Depot d'une categorie sur « Ajouter un bloc » : un bloc de plus, qui commence par elle.</summary>
    public SequenceSlotViewModel? AddBlockWith(CategoryDto category)
    {
        if (!IsEditable) return null;
        AddBlock();
        var block = Blocks[^1];
        var slot = InsertCategory(block, 0, category);
        if (slot is not null) SetStatus($"Bloc {block.Number} ajouté avec {slot.Label}", false);
        return slot;
    }

    /// <summary>Une sequence vient d'etre enregistree (la grille recharge sa liste).</summary>
    public event Action<MusicTemplateDto>? Saved;
    /// <summary>Une sequence vient d'etre supprimee (la grille et les horloges rechargent leurs listes de choix).</summary>
    public event Action<int>? Deleted;

    public ObservableCollection<MusicTemplateDto> Sequences { get; } = new();
    public ObservableCollection<CategoryDto> Categories { get; } = new();
    public ObservableCollection<SequenceBlockViewModel> Blocks { get; } = new();

    [ObservableProperty][NotifyPropertyChangedFor(nameof(DeleteBlockers), nameof(DeleteReason), nameof(HasDeleteReason), nameof(DeleteReasonLine), nameof(DeleteHint))][NotifyCanExecuteChangedFor(nameof(DeleteCommand))] private MusicTemplateDto? _selected;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Title))] private string _code = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Title))] private string _name = "";
    [ObservableProperty] private string _notes = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Title), nameof(DeleteReason), nameof(HasDeleteReason), nameof(DeleteReasonLine), nameof(DeleteHint))][NotifyCanExecuteChangedFor(nameof(DuplicateCommand), nameof(DeleteCommand))] private bool _isNew;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(SaveCommand), nameof(RevertCommand))][NotifyPropertyChangedFor(nameof(DirtyText))] private bool _isDirty;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(SaveCommand), nameof(RevertCommand), nameof(NewCommand), nameof(DuplicateCommand), nameof(DeleteCommand))] private bool _isBusy;
    /// <summary>
    /// Une suppression est en cours, jusqu'a la reponse du serveur (ou son delai) : la liste et le formulaire sont inactifs, une relecture venue de la
    /// synchronisation attend la fin (relecture : rien ne doit etre modifie pendant ce temps puis perdu en silence).
    /// </summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsEditable))] private bool _isDeleting;
    [ObservableProperty] private string _status = "";
    [ObservableProperty] private bool _hasError;
    [ObservableProperty] private bool _loaded;
    /// <summary>Qui utilise la sequence : « Utilisée par STD (blocs 1 et 2) · 112 cases de la grille », ou ce qu'il faut faire pour qu'elle serve.</summary>
    [ObservableProperty] private string _usageText = "";
    /// <summary>La sequence n'est affectee a aucune case ni exception (ecrit en ambre : elle ne sert a rien pour l'instant).</summary>
    [ObservableProperty] private bool _isUnused;

    public string Title => IsNew ? "Nouvelle séquence" : string.IsNullOrWhiteSpace(Code) ? "Séquence" : $"Séquence {Code.ToUpperInvariant()}";
    public string DirtyText => IsDirty ? "NON ENREGISTRÉE" : "";
    public int SlotCount => Blocks.Sum(b => b.Slots.Count);
    /// <summary>La liste et le formulaire acceptent la saisie (faux pendant une suppression).</summary>
    public bool IsEditable => !IsDeleting;

    /// <summary>Numero de la sequence en cours de modification (0 : nouvelle) ; reste celui-la si la liste relue ne la contient plus.</summary>
    private int _editingId;
    /// <summary>La sequence en cours de modification a ete supprimee par un autre poste (formulaire garde, Dupliquer ou Annuler).</summary>
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(DuplicateCommand))] private bool _editedGone;

    private int _busyCount;
    /// <summary>Lecture, enregistrement, suppression : occupe tant qu'il en reste une en cours (une relecture finie ne libere pas une suppression en vol).</summary>
    private void EnterBusy() { _busyCount++; IsBusy = true; }
    private void LeaveBusy() { _busyCount = Math.Max(0, _busyCount - 1); IsBusy = _busyCount > 0; }
    /// <summary>Numero de la derniere relecture lancee : une relecture plus ancienne qui finit apres elle n'ecrit rien.</summary>
    private int _readVersion;
    /// <summary>Une relecture demandee pendant une suppression, faite apres elle.</summary>
    private bool _reloadAfterDelete;

    partial void OnCodeChanged(string value) => Touch();
    partial void OnNameChanged(string value) => Touch();
    partial void OnNotesChanged(string value) => Touch();
    private void Touch() { if (!_loadingSelection) IsDirty = true; }

    /// <summary>Abandonner les modifications en cours ? (changement de sequence, nouvelle sequence) ; vrai si rien n'est en cours.</summary>
    private Task<bool> ConfirmDiscardAsync() => !IsDirty ? Task.FromResult(true) : _dialogs.ConfirmAsync(
        IsNew ? "Abandonner la nouvelle séquence ?" : $"Abandonner les modifications de la séquence {Code.ToUpperInvariant()} ?",
        "Elles ne sont pas enregistrées.", "Abandonner les modifications", ConfirmSeverity.Destructive, "Continuer l'édition");

    /// <summary>Changement de sequence en attente d'une reponse (client Avalonia) ; les tests l'attendent.</summary>
    public Task PendingSelection { get; private set; } = Task.CompletedTask;

    partial void OnSelectedChanged(MusicTemplateDto? oldValue, MusicTemplateDto? newValue)
    {
        if (_loadingSelection || newValue is null) return;
        // Refus : on reste sur la sequence en cours (la liste revient sur l'ancienne selection)
        var stayOn = IsNew ? null : oldValue;
        PendingSelection = SelectionGuard.Apply(ConfirmDiscardAsync(),
            () => { if (Sequences.Contains(newValue)) { IsDirty = false; Edit(newValue, asNew: false); } },
            () => { _loadingSelection = true; try { Selected = stayOn; } finally { _loadingSelection = false; } });
    }

    // ------------------------------------------------------------------ chargement

    /// <summary>
    /// Lit (ou relit, changement venu d'ailleurs) categories, sequences et qui s'en sert, et affiche la sequence choisie. Une modification commencee
    /// pendant la lecture reste a l'ecran : la sequence affichee n'est alors pas rechargee. De deux relectures, la plus recente l'emporte ; pendant
    /// une suppression, la relecture attend sa fin.
    /// </summary>
    public Task LoadAsync() => LoadCoreAsync(announce: true);

    /// <summary>« Recharger » du bandeau « modifié ailleurs » : l'operateur a accepte de perdre ses modifications, la relecture qui suit les remplace.</summary>
    public void DiscardEdits() => IsDirty = false;

    private async Task LoadCoreAsync(bool announce)
    {
        if (IsDeleting) { _reloadAfterDelete = true; return; }
        int version = ++_readVersion;
        EnterBusy();
        try
        {
            var categories = (await _store.GetCategoriesAsync(_stationId)).OrderBy(c => c.Kind == ItemKind.Music ? 0 : 1).ThenBy(c => c.Code).ToList();
            var templates = (await _store.GetTemplatesAsync(_stationId)).OrderBy(t => t.Code).ToList();
            await LoadUsageAsync();
            if (version != _readVersion) return; // une relecture plus recente est passee : la sienne fait foi
            // Categories relues sans vider la liste si rien n'a change : les listes deroulantes des blocs gardent leur choix.
            if (!categories.SequenceEqual(Categories))
            {
                Categories.Clear();
                foreach (var c in categories) Categories.Add(c);
                // Volet et fenetre d'ajout : le meme arbre (dossiers deplies, recherche et filtre gardes).
                CategoryPanel.SetCategories(categories);
                AddPicker.SetCategories(categories);
            }
            // La liste est remplacee d'un bloc, sans attente entre la vider et la remplir : deux relectures ne se melent pas.
            bool editing = IsDirty;
            int? keep = Selected?.Id;
            _loadingSelection = true;
            try
            {
                Sequences.Clear();
                foreach (var t in templates) Sequences.Add(t);
                if (editing) Selected = keep is { } id ? Sequences.FirstOrDefault(t => t.Id == id) : null;
            }
            finally { _loadingSelection = false; }
            if (editing) { UpdateUsage(); NoticeEditedGone(); } // l'operateur modifie la sequence affichee : elle reste telle quelle
            else
            {
                var pick = Sequences.FirstOrDefault(t => t.Id == keep) ?? Sequences.FirstOrDefault();
                if (pick is not null) Edit(pick, asNew: false); else StartNew();
            }
            Loaded = true;
            if (announce && !EditedGone) SetStatus($"{Plural(Sequences.Count, "séquence")} · {Plural(Categories.Count, "catégorie")}", false);
        }
        catch (Exception ex) { if (version == _readVersion) SetStatus("Séquences indisponibles : " + ex.Message, true); }
        finally { LeaveBusy(); }
    }

    private static string Plural(int n, string word) => n == 1 ? $"1 {word}" : $"{n} {word}s";

    /// <summary>Horloges, grille et exceptions de la liste principale : de quoi dire qui utilise chaque sequence (une erreur ici n'empeche pas d'editer).</summary>
    private async Task LoadUsageAsync()
    {
        try
        {
            _clocks = await _store.GetClocksAsync(_stationId);
            _grid = await _store.GetGridAsync(_stationId, LogListDto.MainId);
            _exceptions = await _store.GetExceptionsAsync(_stationId, LogListDto.MainId);
        }
        catch (Exception)
        {
            _clocks = Array.Empty<ClockDto>(); _grid = Array.Empty<GridAssignmentDto>(); _exceptions = Array.Empty<GridExceptionDto>();
        }
    }

    /// <summary>
    /// Une horloge, la grille ou une exception vient d'etre ecrite sur ce poste : relit qui se sert de chaque sequence et ce qui la retient
    /// (<see cref="MusicTemplateDto.DeleteBlockers"/>), sans toucher a ce qui est en cours d'edition. Sans reponse du serveur, l'affichage reste tel quel.
    /// </summary>
    public async Task RefreshUsageAsync()
    {
        // Pendant un chargement, un enregistrement ou une suppression, la liste est deja en train d'etre relue : deux relectures ne se melent pas.
        if (!Loaded || IsBusy) return;
        int? shown = IsNew ? null : Selected?.Id;
        int index = Selected is { } s ? Sequences.IndexOf(s) : 0;
        if (!await RereadAsync()) return;
        // La sequence affichee a disparu ailleurs : la voisine la remplace, sauf si des modifications sont en cours (elles restent a l'ecran).
        if (shown is not null && Selected is null && !IsDirty) ShowNeighbour(index);
    }

    /// <summary>Affiche la sequence qui occupe la place <paramref name="index"/> de la liste (la derniere si la liste est plus courte) ; liste vide : une nouvelle sequence.</summary>
    private void ShowNeighbour(int index)
    {
        IsDirty = false;
        var next = Sequences.ElementAtOrDefault(Math.Clamp(index, 0, Math.Max(0, Sequences.Count - 1)));
        if (next is not null) Edit(next, asNew: false); else StartNew();
    }

    /// <summary>
    /// Relit la liste des sequences (avec ce qui retient chacune) et qui s'en sert, sans toucher a l'edition en cours : la sequence affichee reste
    /// choisie, avec ses modifications, si elle existe encore. Rend faux si le serveur n'a pas repondu (la liste reste telle quelle).
    /// </summary>
    private async Task<bool> RereadAsync()
    {
        int version = ++_readVersion;
        List<MusicTemplateDto> fresh;
        try { fresh = (await _store.GetTemplatesAsync(_stationId)).OrderBy(t => t.Code).ToList(); }
        catch (Exception) { return false; }
        await LoadUsageAsync();
        if (version != _readVersion) return true; // une relecture plus recente est passee : la sienne fait foi
        int? keep = IsNew ? null : Selected?.Id;
        _loadingSelection = true;
        try
        {
            Sequences.Clear();
            foreach (var t in fresh) Sequences.Add(t);
            // La liste videe a efface le choix : il revient sur la meme sequence (relue), sans recharger ce qui est en cours d'edition.
            Selected = keep is { } id ? Sequences.FirstOrDefault(t => t.Id == id) : null;
        }
        finally { _loadingSelection = false; }
        UpdateUsage();
        NoticeEditedGone();
        return true;
    }

    /// <summary>
    /// La sequence en cours de modification n'est plus dans la liste relue : un autre poste l'a supprimee.
    /// Le formulaire et son numero restent (jamais de recreation silencieuse sous un autre numero : le serveur refuserait « n'existe plus ») ; le
    /// poste le dit tout de suite, avec les deux issues : Dupliquer la garde comme nouvelle sequence, Annuler abandonne.
    /// </summary>
    private void NoticeEditedGone()
    {
        if (IsNew || _editingId == 0 || Sequences.Any(t => t.Id == _editingId)) return;
        EditedGone = true;
        UsageText = EditedGoneText(Code);
        IsUnused = false;
        SetStatus(EditedGoneText(Code), true);
    }

    public static string EditedGoneText(string code)
        => $"La séquence {code.Trim().ToUpperInvariant()} vient d'être supprimée par un autre poste : « Dupliquer » la garde comme nouvelle séquence avec vos modifications, « Annuler » les abandonne.";

    /// <summary>Blocs de sequence qu'une horloge joue : creneaux « Bloc de séquence » et remplissages sans source propre (ils tirent dans la sequence de la case).</summary>
    public static IReadOnlyList<int> BlocksPlayedBy(ClockDto clock, int? sequenceId = null)
        => clock.Slots.Where(s => s.Kind == ClockSlotKind.Template && (s.MusicTemplateId is null || s.MusicTemplateId == sequenceId)
                               || s.Kind == ClockSlotKind.Fill && s.Source.CategoryId is null && s.Source.VirtualFolderId is null && s.MediaItemId is null)
            .Select(s => s.Block).Distinct().OrderBy(b => b).ToList();

    private void UpdateUsage()
    {
        if (IsNew || Selected is not { } seq)
        {
            UsageText = "Pas encore enregistrée : une fois enregistrée, affectez-la aux cases dans l'onglet GRILLE.";
            IsUnused = false;
            foreach (var b in Blocks) { b.UsageText = ""; b.IsUnused = false; }
            return;
        }
        var cells = _grid.Where(g => g.MusicTemplateId == seq.Id).ToList();
        int cases = cells.Select(g => (g.DayOfWeek, g.Hour)).Distinct().Count();
        int exceptions = _exceptions.Count(x => x.MusicTemplateId == seq.Id);
        // Horloges qui jouent la sequence : celles des cases et exceptions qui l'affectent, et celles qui la nomment dans un creneau.
        var clockIds = cells.Select(c => c.ClockId).Concat(_exceptions.Where(x => x.MusicTemplateId == seq.Id).Select(x => x.ClockId)).ToHashSet();
        var clocks = _clocks.Where(c => clockIds.Contains(c.Id) || c.Slots.Any(s => s.MusicTemplateId == seq.Id)).OrderBy(c => c.Code, StringComparer.OrdinalIgnoreCase).ToList();
        var played = clocks.ToDictionary(c => c, c => BlocksPlayedBy(c, seq.Id));

        if (cases == 0 && exceptions == 0 && clocks.Count == 0 && seq.DeleteBlockers is { Count: > 0 })
        {
            // Rien dans la liste principale lue ici, mais le serveur compte toutes les listes (ecrans) : pas « inutilisée ».
            UsageText = "Pas dans la grille de la liste principale, mais elle sert ailleurs : voir la raison ci-dessous.";
            IsUnused = false;
        }
        else if (cases == 0 && exceptions == 0 && clocks.Count == 0 && LocalBlockers(seq.Id).Count > 0)
        {
            // Rien d'enregistre ne la cite, mais une horloge ou une grille modifiee sur ce poste si : pas « inutilisée ».
            UsageText = "Pas encore utilisée par ce qui est enregistré, mais ce poste la cite dans une modification en cours : voir ci-dessous.";
            IsUnused = false;
        }
        else if (cases == 0 && exceptions == 0 && clocks.Count == 0)
        {
            UsageText = "Utilisée par aucune case de la grille : affectez-la dans l'onglet GRILLE (champ Séquence).";
            IsUnused = true;
        }
        else
        {
            var parts = new List<string>();
            if (clocks.Count > 0) parts.Add("Utilisée par " + string.Join(", ", clocks.Select(c => $"{c.Code} ({BlocksText(played[c])})")));
            parts.Add(cases == 1 ? "1 case de la grille" : $"{cases} cases de la grille");
            if (exceptions > 0) parts.Add(exceptions == 1 ? "1 exception de date" : $"{exceptions} exceptions de date");
            UsageText = string.Join(" · ", parts);
            IsUnused = false;
        }
        foreach (var b in Blocks)
        {
            var by = played.Where(kv => kv.Value.Contains(b.Number)).Select(kv => kv.Key.Code).ToList();
            b.UsageText = clocks.Count == 0 ? "" : by.Count > 0 ? "joué par " + string.Join(", ", by) : "aucune horloge ne joue ce bloc";
            b.IsUnused = clocks.Count > 0 && by.Count == 0;
        }
    }

    /// <summary>« bloc 1 », « blocs 1 et 2 », « blocs 1, 2 et 3 », « aucun bloc ».</summary>
    public static string BlocksText(IReadOnlyList<int> blocks) => blocks.Count switch
    {
        0 => "aucun bloc",
        1 => $"bloc {blocks[0]}",
        _ => "blocs " + string.Join(", ", blocks.Take(blocks.Count - 1)) + " et " + blocks[^1],
    };

    private void Edit(MusicTemplateDto dto, bool asNew)
    {
        _loadingSelection = true;
        try
        {
            Selected = asNew ? null : dto;
            IsNew = asNew;
            _editingId = asNew ? 0 : dto.Id;
            EditedGone = false;
            Code = asNew ? "" : dto.Code;
            Name = asNew && dto.Id != 0 ? dto.Name + " (copie)" : dto.Name;
            Notes = dto.Notes ?? "";
            // Une autre sequence s'affiche : la fenetre d'ajout visait un bloc qui n'est plus a l'ecran.
            AddPicker.Close();
            CurrentSlot = null;
            Blocks.Clear();
            foreach (var g in dto.Slots.GroupBy(s => s.Block).OrderBy(g => g.Key))
            {
                var block = new SequenceBlockViewModel(g.Key, Categories);
                foreach (var s in g.OrderBy(s => s.Position)) block.Slots.Add(new SequenceSlotViewModel(block, Categories.FirstOrDefault(c => c.Id == s.Source.CategoryId), asNew ? s with { Id = 0 } : s));
                block.CategoryToAdd = Categories.FirstOrDefault();
                Blocks.Add(block);
            }
            if (Blocks.Count == 0) AddBlock();
            IsDirty = false;
            UpdateUsage();
        }
        finally { _loadingSelection = false; }
    }

    // ------------------------------------------------------------------ edition

    private bool CanEdit() => !IsBusy;

    /// <summary>Sequence vide : un bloc 1 sans creneau.</summary>
    [RelayCommand(CanExecute = nameof(CanEdit))]
    private async Task New()
    {
        if (!await ConfirmDiscardAsync()) return;
        StartNew();
    }

    private void StartNew()
    {
        Edit(new MusicTemplateDto(0, _stationId, "", "", null, Array.Empty<MusicTemplateSlotDto>()), asNew: true);
        SetStatus("Nouvelle séquence : un code, un nom, puis les catégories de chaque bloc", false);
    }

    private bool CanDuplicate() => !IsBusy && !IsNew && (Selected is not null || EditedGone);

    /// <summary>
    /// Copie de la sequence affichee (nouveau code a saisir). Si elle vient d'etre supprimee par un autre poste : le formulaire devient une nouvelle
    /// sequence, modifications et code compris (le code est libre), a enregistrer.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanDuplicate))]
    private void Duplicate()
    {
        if (EditedGone && Selected is null)
        {
            IsNew = true;
            _editingId = 0;
            EditedGone = false;
            IsDirty = true;
            UpdateUsage();
            SetStatus($"Nouvelle séquence reprise de {Code.Trim().ToUpperInvariant()}, supprimée par un autre poste : enregistrez-la pour la garder", false);
            return;
        }
        if (Selected is not { } src) return;
        Edit(src, asNew: true);
        SetStatus($"Copie de {src.Code} : choisissez un nouveau code", false);
    }

    // ------------------------------------------------------------------ suppression (contrat 1.28)

    /// <summary>Serveur qui annonce le contrat 1.28 sans dire ce qui retient ses sequences (champ absent) : meme prudence que face a un serveur plus ancien.</summary>
    public const string DeleteNotToldHint = "Ce serveur ne dit pas ce qui retient cette séquence : la suppression est indisponible. Mettez-le à jour.";
    public const string DeleteNewHint = "Cette séquence n'est pas encore enregistrée : il n'y a rien à supprimer (« Annuler » abandonne la saisie).";
    public const string DeleteNoneHint = "Choisissez d'abord une séquence dans la liste.";

    /// <summary>
    /// Ce que ce poste fait de la sequence sans l'avoir encore enregistre : une horloge ou des cases de grille modifiees
    /// dans leurs onglets, qui la citent. Le serveur ne le sait pas encore : « Supprimer… » reste grise avec ces raisons. Pose par l'ecran de
    /// programmation ; rien par defaut.
    /// </summary>
    public Func<int, IReadOnlyList<string>>? UnsavedUses { get; set; }

    /// <summary>Raison de ce poste : l'horloge affichee dans HORLOGES, modifiee sans etre enregistree, cite la sequence.</summary>
    public static string UnsavedClockCites(string? clockCode) => string.IsNullOrWhiteSpace(clockCode)
        ? "La nouvelle horloge, pas encore enregistrée, la cite : enregistrez-la ou abandonnez-la d'abord (onglet HORLOGES)."
        : $"L'horloge {clockCode.Trim().ToUpperInvariant()}, non enregistrée, la cite : enregistrez-la ou annulez ses modifications d'abord (onglet HORLOGES).";

    /// <summary>Raison de ce poste : la grille, modifiee sans etre enregistree, la pose sur des cases.</summary>
    public static string UnsavedGridCites(int cells)
        => $"La grille, non enregistrée, la pose sur {cells} case(s) : enregistrez-la ou annulez ses modifications d'abord (onglet GRILLE).";

    private IReadOnlyList<string> LocalBlockers(int sequenceId) => UnsavedUses?.Invoke(sequenceId) ?? Array.Empty<string>();

    /// <summary>
    /// Ce qui empeche de supprimer la sequence affichee : les raisons du serveur (<see cref="MusicTemplateDto.DeleteBlockers"/> : horloges qui la
    /// citent, cases de grille, exceptions de date), puis celles de ce poste (<see cref="UnsavedUses"/>) ; vide : elle peut partir ; null : le
    /// serveur ne sait pas le faire (moins de 1.28) ou ne le dit pas.
    /// </summary>
    public IReadOnlyList<string>? DeleteBlockers
        => _store.DeletesTemplates && Selected is { DeleteBlockers: { } server } seq ? server.Concat(LocalBlockers(seq.Id)).ToList() : null;

    /// <summary>
    /// Pourquoi « Supprimer » est grise pour la sequence affichee, une raison par ligne (infobulle du bouton) : le serveur trop ancien, ou ce qui la
    /// retient, dans les mots du serveur et de ce poste ; vide quand elle peut partir, et quand aucune sequence enregistree n'est affichee.
    /// </summary>
    public string DeleteReason
    {
        get
        {
            if (IsNew || Selected is null) return "";
            if (!_store.DeletesTemplates) return SequenceDeletion.TooOld;
            return DeleteBlockers switch
            {
                null => DeleteNotToldHint,
                { Count: > 0 } reasons => string.Join(Environment.NewLine, reasons),
                _ => "",
            };
        }
    }

    /// <summary>Un autre onglet de ce poste vient de changer (horloge ou grille modifiee, enregistree, abandonnee) : le bouton et ses raisons se relisent.</summary>
    public void RefreshDeleteState()
    {
        // « INUTILISÉE » suit aussi ce que ce poste n'a pas encore enregistre (sauf sequence supprimee ailleurs, qui le dit deja).
        if (Loaded && !EditedGone) UpdateUsage();
        OnPropertyChanged(nameof(DeleteBlockers));
        OnPropertyChanged(nameof(DeleteReason));
        OnPropertyChanged(nameof(HasDeleteReason));
        OnPropertyChanged(nameof(DeleteReasonLine));
        OnPropertyChanged(nameof(DeleteHint));
        DeleteCommand.NotifyCanExecuteChanged();
    }

    public bool HasDeleteReason => DeleteReason.Length > 0;

    /// <summary>La meme raison ecrite sous le titre de la sequence, sur une ligne : « Ne peut pas être supprimée. La séquence JOURNEE est affectée à 112 case(s) de grille… ».</summary>
    public string DeleteReasonLine => HasDeleteReason ? "Ne peut pas être supprimée. " + DeleteReason.Replace(Environment.NewLine, " ") : "";

    /// <summary>Infobulle de « Supprimer » : pourquoi c'est grise, ou ce que le geste fera.</summary>
    public string DeleteHint => IsNew ? DeleteNewHint : Selected is not { } seq ? DeleteNoneHint : HasDeleteReason ? DeleteReason
        : $"Supprimer la séquence {seq.Code} : plus rien ne s'en sert (confirmation). Les heures déjà générées ne changent pas.";

    /// <summary>
    /// Comme la suppression d'une horloge : une sequence enregistree, meme modifiee ; jamais une sequence pas encore enregistree. Et seulement si rien
    /// ne la retient, ni sur le serveur ni dans ce qui n'est pas encore enregistre sur ce poste.
    /// </summary>
    private bool CanDelete() => !IsBusy && !IsNew && _store.DeletesTemplates && Selected is { DeleteBlockers.Count: 0 } seq && LocalBlockers(seq.Id).Count == 0;

    /// <summary>
    /// Supprime la sequence affichee apres confirmation. La liste est relue et la sequence voisine affichee. Le serveur reverifie : s'il refuse (posee
    /// sur la grille par un autre poste depuis la liste lue), sa raison s'ecrit telle quelle et la liste relue grise le geste. Sans reponse (delai,
    /// coupure), rien n'est conclu avant d'avoir relu la liste : jamais « refusée » a tort. Jusqu'a la reponse, l'onglet reste occupe et sa saisie
    /// inactive ; une relecture venue de la synchronisation attend ; si une autre sequence est affichee a la fin, elle reste (avec ses modifications).
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanDelete))]
    private async Task Delete()
    {
        // Le geste grise ne fait rien, meme appele sans passer par le bouton : jamais de demande a un serveur qui ne sait pas, ni pour une sequence retenue.
        if (!CanDelete() || Selected is not { } seq) return;
        string code = seq.Code;
        string detail = $"« {seq.Name} » disparaît de la station : aucune horloge, case de grille ni exception de date enregistrée ne s'en sert. "
            + "Les heures déjà générées ne changent pas : elles gardent leurs titres et le nom de la séquence."
            + (IsDirty ? " Ses modifications non enregistrées sont perdues avec elle." : "") + " C'est définitif.";
        if (!await _dialogs.ConfirmAsync($"Supprimer la séquence {code} ?", detail, "Supprimer la séquence", ConfirmSeverity.Destructive, "Garder la séquence")) return;
        // Pendant la confirmation, ce poste a pu se mettre a la citer (onglet HORLOGES ou GRILLE) : rien n'est demande au serveur.
        if (Selected?.Id == seq.Id && LocalBlockers(seq.Id) is { Count: > 0 } local)
        {
            SetStatus($"Séquence {code} non supprimée : {local[0]}", true);
            return;
        }
        string? title = null, said = null;
        EnterBusy();
        IsDeleting = true;
        SetStatus($"Suppression de la séquence {code}…", false);
        try
        {
            // Par son numero, pas par sa reference : la liste a pu etre relue (changement venu d'ailleurs) pendant que la confirmation etait ouverte.
            int index = Math.Max(0, Sequences.Select(t => t.Id).ToList().IndexOf(seq.Id));
            bool deleted = false, unanswered = false;
            string? refusal = null;
            try { await _store.DeleteTemplateAsync(_stationId, seq.Id); deleted = true; }
            catch (SequenceDeleteUnknownException) { unanswered = true; }
            catch (Exception ex) { refusal = MediaBrowserViewModel.ServerReason(ex); }

            // Dans tous les cas la liste se relit : c'est elle qui dit si la sequence est partie, et ce qui la retient sinon.
            bool reread = await RereadAsync();
            if (deleted && Sequences.FirstOrDefault(t => t.Id == seq.Id) is { } stale)
            {
                // Supprimee, mais la relecture n'a pas abouti : la liste de ce poste la retire d'elle-meme.
                _loadingSelection = true;
                try { Sequences.Remove(stale); if (Selected?.Id == seq.Id) Selected = null; } finally { _loadingSelection = false; }
            }
            bool gone = deleted || (reread && Sequences.All(t => t.Id != seq.Id));
            if (gone)
            {
                // La voisine ne remplace que la sequence supprimee : une autre sequence ouverte entre-temps reste a l'ecran, modifications comprises.
                if (!IsNew && (Selected is null || Selected.Id == seq.Id)) ShowNeighbour(index);
                SetStatus(deleted ? $"Séquence {code} supprimée · les heures déjà générées ne changent pas"
                    : unanswered ? $"Séquence {code} supprimée (la réponse du serveur s'était perdue, la liste relue le confirme)"
                    : $"Séquence {code} : déjà supprimée par ailleurs, la liste est relue", false);
                Deleted?.Invoke(seq.Id);
            }
            else
            {
                // Elle est toujours la, ou le poste ne sait pas : la phrase du serveur telle quelle, sinon ce que le poste sait vraiment.
                title = unanswered ? $"Séquence {code} : pas de réponse du serveur" : $"Séquence {code} non supprimée";
                said = !unanswered ? refusal!
                    : reread ? $"Le serveur n'a pas répondu à temps. La séquence {code} est toujours dans la liste relue : recommencez si elle doit partir."
                    : $"Le serveur ne répond pas : la séquence {code} est peut-être supprimée. La liste n'a pas pu être relue ; vérifiez-la avant de recommencer.";
                SetStatus(unanswered ? said : $"Séquence {code} non supprimée : {refusal}", true);
            }
        }
        finally
        {
            IsDeleting = false;
            LeaveBusy();
        }
        // Une relecture demandee pendant la suppression (synchronisation) se fait maintenant, sans effacer ce que la barre d'etat vient de dire.
        if (_reloadAfterDelete)
        {
            _reloadAfterDelete = false;
            await LoadCoreAsync(announce: false);
        }
        // La phrase du serveur est souvent longue, la barre d'etat etroite : elle s'ecrit aussi en entier, en reponse a la confirmation qui precede.
        if (title is not null) await _dialogs.InfoAsync(title, said!);
    }

    [RelayCommand]
    private void AddBlock()
    {
        var block = new SequenceBlockViewModel((Blocks.Count == 0 ? 0 : Blocks.Max(b => b.Number)) + 1, Categories) { CategoryToAdd = Categories.FirstOrDefault() };
        Blocks.Add(block);
        OnPropertyChanged(nameof(SlotCount));
        Touch();
        if (!_loadingSelection) UpdateUsage();
    }

    [RelayCommand]
    private async Task RemoveBlock(SequenceBlockViewModel? block)
    {
        if (block is null || Blocks.Count <= 1) { SetStatus("Une séquence garde au moins un bloc", true); return; }
        if (block.Slots.Count > 0 && !await _dialogs.ConfirmAsync(block.Slots.Count == 1 ? $"Supprimer le bloc {block.Number} et sa catégorie ?" : $"Supprimer le bloc {block.Number} et ses {block.CountText} ?",
                "La séquence garde ses autres blocs ; rien n'est écrit avant « Enregistrer ».", "Supprimer le bloc", ConfirmSeverity.Destructive)) return;
        if (ReferenceEquals(AddTarget, block)) AddPicker.Close();
        Blocks.Remove(block);
        OnPropertyChanged(nameof(SlotCount));
        Touch();
    }

    /// <summary>Ajoute la categorie choisie a la fin du bloc.</summary>
    [RelayCommand]
    private void AddSlot(SequenceBlockViewModel? block)
    {
        if (block is null) return;
        if (block.CategoryToAdd is not { } cat) { SetStatus("Choisissez une catégorie à ajouter", true); return; }
        block.Slots.Add(new SequenceSlotViewModel(block, cat));
        OnPropertyChanged(nameof(SlotCount));
        Touch();
        SetStatus($"{cat.Code} ajouté au bloc {block.Number}", false);
    }

    [RelayCommand]
    private void RemoveSlot(SequenceSlotViewModel? slot)
    {
        if (slot is null) return;
        slot.Block.Slots.Remove(slot);
        OnPropertyChanged(nameof(SlotCount));
        Touch();
    }

    [RelayCommand]
    private void MoveSlotUp(SequenceSlotViewModel? slot) => MoveSlot(slot, -1);

    [RelayCommand]
    private void MoveSlotDown(SequenceSlotViewModel? slot) => MoveSlot(slot, +1);

    private void MoveSlot(SequenceSlotViewModel? slot, int delta)
    {
        if (slot is null) return;
        var slots = slot.Block.Slots;
        int i = slots.IndexOf(slot), j = i + delta;
        if (i < 0 || j < 0 || j >= slots.Count) return;
        slots.Move(i, j);
        Touch();
    }

    /// <summary>
    /// Glisser-deposer : la categorie va a la place <paramref name="index"/> du bloc <paramref name="target"/> (dans le meme bloc : un
    /// deplacement ; dans un autre : retiree de son bloc, inseree dans l'autre). Rend le creneau a sa nouvelle place (null si rien n'a bouge).
    /// </summary>
    public SequenceSlotViewModel? MoveSlotTo(SequenceSlotViewModel slot, SequenceBlockViewModel target, int index)
    {
        if (!Blocks.Contains(target) || !slot.Block.Slots.Contains(slot)) return null;
        if (ReferenceEquals(slot.Block, target))
        {
            var slots = target.Slots;
            int from = slots.IndexOf(slot);
            int to = Math.Clamp(index > from ? index - 1 : index, 0, slots.Count - 1);
            if (from == to) return null;
            slots.Move(from, to);
            Touch();
            return slot;
        }
        slot.Block.Slots.Remove(slot);
        var moved = slot.MovedTo(target);
        target.Slots.Insert(Math.Clamp(index, 0, target.Slots.Count), moved);
        OnPropertyChanged(nameof(SlotCount));
        Touch();
        SetStatus($"{moved.Label} déplacé dans le bloc {target.Number}", false);
        return moved;
    }

    private bool CanSave() => IsDirty && !IsBusy;

    /// <summary>Construit le DTO (positions renumerotees, bloc par bloc) et l'enregistre ; la liste est rechargee et la sequence reste selectionnee.</summary>
    [RelayCommand(CanExecute = nameof(CanSave))]
    private async Task Save()
    {
        string code = Code.Trim().ToUpperInvariant();
        if (code.Length == 0) { SetStatus("Le code de la séquence est obligatoire (ex. JOURNEE)", true); return; }
        if (Name.Trim().Length == 0) { SetStatus("Le nom de la séquence est obligatoire", true); return; }
        var slots = new List<MusicTemplateSlotDto>();
        foreach (var block in Blocks.OrderBy(b => b.Number))
            foreach (var slot in block.Slots) slots.Add(slot.ToDto(slots.Count));
        if (slots.Count == 0) { SetStatus("Ajoutez au moins une catégorie dans un bloc", true); return; }
        var empty = Blocks.Where(b => b.Slots.Count == 0).ToList();
        if (empty.Count > 0)
        {
            string which = empty.Count == 1 ? $"le bloc {empty[0].Number}" : "les blocs " + BlocksText(empty.Select(b => b.Number).ToList())["blocs ".Length..];
            if (!await _dialogs.ConfirmAsync($"Enregistrer sans {which} ?", $"{(empty.Count == 1 ? "Ce bloc n'a" : "Ces blocs n'ont")} aucune catégorie : {(empty.Count == 1 ? "il ne sera pas enregistré" : "ils ne seront pas enregistrés")}.",
                    "Enregistrer quand même", ConfirmSeverity.Normal, "Continuer l'édition")) return;
        }
        // Le numero de la sequence editee, meme si la liste relue ne la contient plus (supprimee ailleurs) : le serveur le dit, rien n'est recree.
        var dto = new MusicTemplateDto(IsNew ? 0 : _editingId, _stationId, code, Name.Trim(), string.IsNullOrWhiteSpace(Notes) ? null : Notes.Trim(), slots);
        EnterBusy();
        try
        {
            var saved = await _store.SaveTemplateAsync(dto);
            _loadingSelection = true;
            try
            {
                var old = Sequences.FirstOrDefault(t => t.Id == saved.Id || t.Code.Equals(saved.Code, StringComparison.OrdinalIgnoreCase));
                if (old is not null) Sequences.Remove(old);
                int idx = Sequences.TakeWhile(t => string.CompareOrdinal(t.Code, saved.Code) < 0).Count();
                Sequences.Insert(idx, saved);
            }
            finally { _loadingSelection = false; }
            Edit(saved, asNew: false);
            SetStatus($"Séquence {saved.Code} enregistrée : {Plural(Blocks.Count, "bloc")}, {Plural(slots.Count, "catégorie")}", false);
            Saved?.Invoke(saved);
        }
        catch (Exception ex) { SetStatus("Enregistrement refusé : " + ex.Message, true); }
        finally { LeaveBusy(); }
    }

    [RelayCommand(CanExecute = nameof(CanSave))]
    private void Revert()
    {
        if (Selected is { } s) Edit(s, asNew: false); else { IsDirty = false; StartNew(); }
        IsDirty = false;
        SetStatus("Modifications abandonnées", false);
    }

    private void SetStatus(string text, bool error) { Status = text; HasError = error; }
}
