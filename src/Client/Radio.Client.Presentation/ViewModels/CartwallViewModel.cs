using System.Collections.Concurrent;
using System.Collections.ObjectModel;
using System.Net;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Automation;
using Radio.Automation.Cartwall;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shell;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Une cellule vue par l'UI. Le declenchement remonte au cartwall (edition ou lecture selon le mode).</summary>
public sealed partial class CartCellViewModel : ObservableObject
{
    private readonly Action<CartCellViewModel> _pressed;
    private readonly CartwallViewModel? _wall;

    public CartCellViewModel(int index, Action<CartCellViewModel> pressed, string pageId = "", CartwallViewModel? wall = null)
    {
        Index = index;
        PageId = pageId;
        _pressed = pressed;
        _wall = wall;
        Hotkey = CartwallLayout.HotkeyFor(index) ?? "";
    }

    public int Index { get; }
    /// <summary>Page de la cellule (identifiant de la disposition) : la touche, le declenchement et l'edition suivent le volet qui la montre.</summary>
    public string PageId { get; }
    /// <summary>Raccourci historique de la case (F1–F12 puis Maj+F1–F12, ancien client Windows) ; le poste ecrit <see cref="KeyLabel"/>.</summary>
    public string Hotkey { get; }

    /// <summary>
    /// Touche qui joue la case dans le poste, ecrite selon le systeme (« F3 », « Maj+F3 », « ⇧F3 ») ; vide quand aucune touche ne la joue
    /// (F10 et F12 restent FADE et STOP, cases au-dela de la rangee de touches, page qui n'est pas a l'ecran). Posee par le cartwall.
    /// </summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasKey), nameof(ShowsKey), nameof(Place), nameof(TipText))] private string _keyLabel = "";
    public bool HasKey => KeyLabel.Length > 0;
    /// <summary>La touche s'ecrit sur la case : une touche la joue et la case a un son (une case vide n'ajoute pas de bruit).</summary>
    public bool ShowsKey => HasKey && HasContent;

    [ObservableProperty][NotifyPropertyChangedFor(nameof(TipText))] private string _label = "";
    [ObservableProperty] private string _colorHex = "#7A8A99";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsEmpty), nameof(ShowsKey), nameof(ShowsAddHint), nameof(ChooseLabel), nameof(TipText))] private bool _hasContent;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsPlaying), nameof(IsReady), nameof(IsError), nameof(StateLabel))] private CartState _state;
    [ObservableProperty] private string _remainingText = "";
    [ObservableProperty] private bool _isEditing;

    public bool IsEmpty => !HasContent;
    public bool IsPlaying => State == CartState.Playing;
    public bool IsReady => State == CartState.Ready;
    public bool IsError => State == CartState.Error;
    /// <summary>Etat ecrit de la case (la couleur ne le dit jamais seule) : ON AIR, MANQUANT (fichier introuvable, comme dans la playlist), … pendant le chargement.</summary>
    public string StateLabel => State switch { CartState.Playing => "ON AIR", CartState.Error => "MANQUANT", CartState.Loading => "…", _ => "" };

    /// <summary>Un son arrive sur la case (fiche et fichier demandes, enregistrement en cours) : ecrit sur la case, le geste a bien ete pris.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowsAddHint))] private bool _isPlacing;

    /// <summary>La case se nomme par sa touche quand elle en a une (« la case F3 »), sinon par son numero.</summary>
    public string Place => HasKey ? $"la case {KeyLabel}" : $"la case {Index + 1}";
    /// <summary>Case vide d'un cartoucheur qu'on peut preparer : un « + » dit qu'elle se remplit (rien pour un compte en lecture seule).</summary>
    public bool ShowsAddHint => IsEmpty && !IsPlacing && _wall is { DirectEditing: true, CanPrepare: true };
    public string ChooseLabel => HasContent ? "Remplacer le son…" : "Choisir un son…";
    /// <summary>Infobulle : ce que fait le clic sur cette case.</summary>
    public string TipText => HasContent ? Label + " · clic droit : remplacer ou retirer"
        : _wall is { DirectEditing: true } ? "Case vide : cliquez pour choisir un son, ou glissez ici un élément de la médiathèque" : "";

    [RelayCommand]
    private void Trigger() => _pressed(this);

    [RelayCommand]
    private void Choose() => _wall?.OpenPicker(this);

    [RelayCommand]
    private Task Remove() => _wall?.RemoveAsync(this) ?? Task.CompletedTask;
}

public sealed partial class CartPageViewModel : ObservableObject
{
    public CartPageViewModel(CartPage page, Action<CartCellViewModel> pressed, CartwallViewModel? wall = null)
    {
        Id = page.Id;
        Name = page.Name;
        Columns = page.Columns;
        Rows = page.Rows;
        for (int i = 0; i < page.Capacity; i++)
        {
            var cell = new CartCellViewModel(i, pressed, page.Id, wall);
            cell.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(CartCellViewModel.HasContent)) OnPropertyChanged(nameof(IsEmpty)); };
            Cells.Add(cell);
        }
    }

    /// <summary>Aucune cellule remplie : la vue affiche un message plutot qu'une grille de cases vides.</summary>
    public bool IsEmpty => Cells.All(c => c.IsEmpty);

    public string Id { get; }
    [ObservableProperty] private string _name;
    [ObservableProperty] private int _columns;
    [ObservableProperty] private int _rows;
    public ObservableCollection<CartCellViewModel> Cells { get; } = new();
}

/// <summary>
/// Un volet du cartwall dans le poste (complement 2026-11 de l'ecran Antenne) : deux volets cote a cote, chacun avec sa page, choisie a part.
/// Le volet 0 (a gauche) est la page affichee historique (<see cref="CartwallViewModel.SelectedPage"/>) ; le volet 1 (a droite) n'existe
/// que si le cartwall en montre deux et que la station a au moins deux pages. Choisir dans un volet la page de l'autre les echange.
/// </summary>
public sealed partial class CartwallPaneViewModel : ObservableObject
{
    internal CartwallPaneViewModel(CartwallViewModel owner, int index)
    {
        Owner = owner;
        Index = index;
    }

    /// <summary>Le cartwall : SOLO / MIX, tout arreter, latence (communs aux deux volets).</summary>
    public CartwallViewModel Owner { get; }
    /// <summary>0 : volet de gauche (touches F1–F9 et F11) ; 1 : volet de droite (Maj+F1 a Maj+F12).</summary>
    public int Index { get; }
    public ObservableCollection<CartPageViewModel> Pages => Owner.Pages;
    /// <summary>Le premier volet porte les reglages communs du cartwall (SOLO / MIX, tout arreter).</summary>
    public bool IsFirst => Index == 0;
    /// <summary>Le volet est a l'ecran : toujours le premier, le second quand le cartwall en montre deux.</summary>
    public bool IsShown => Index == 0 || Owner.HasTwoPanes;

    /// <summary>Page du volet ; null ignore (une liste d'onglets videe pendant un rechargement remet sa selection a zero).</summary>
    public CartPageViewModel? SelectedPage
    {
        get => Owner.PageOn(Index);
        set { if (value is not null) Owner.ShowPage(Index, value); }
    }

    [RelayCommand]
    private void SelectPage(CartPageViewModel? page) => SelectedPage = page;

    internal void Refresh()
    {
        OnPropertyChanged(nameof(SelectedPage));
        OnPropertyChanged(nameof(IsShown));
    }
}

/// <summary>Media de la base du serveur choisi pour un cart : fiche + fichier rendu lisible depuis ce poste (cache local ou chemin direct).</summary>
public sealed record CartMedia(long Id, string Title, string Artist, ItemKind Kind, int DurationMs, CuePointsDto Cues, string SourcePath, string LocalPath);

/// <summary>
/// Cartwall : pages, grille, solo/mix, edition des cellules, raccourcis F1-F12 / Maj+F1-F12.
/// Le media d'un cart vient de la base du serveur (mediatheque) : la disposition garde le chemin source et l'identifiant,
/// le moteur recoit une copie dont les fichiers sont rendus lisibles depuis ce poste par <see cref="MediaResolver"/>.
/// Sans dependance a un framework d'interface. Les etats viennent du moteur a chaque tick de l'horloge UI (25 Hz).
/// <para>
/// Deux volets (<paramref name="twoPanes"/>, poste Avalonia, complement 2026-11) : deux pages a l'ecran cote a cote, chacune sur son mur du
/// moteur ; par defaut la page 1 a gauche et la page 2 a droite ; une station d'une seule page n'en montre qu'un. Touches (<see cref="TriggerKey"/>) :
/// F1–F9 et F11 jouent le volet de gauche, Maj+F1 a Maj+F12 celui de droite ; avec un seul volet, Maj+F1 a Maj+F12 jouent ses cases 13 a 24.
/// Sans deux volets, rien ne change : une page affichee, <see cref="TriggerCommand"/> joue ses cases.
/// </para>
/// </summary>
public sealed partial class CartwallViewModel : ObservableObject
{
    public static readonly string[] Palette = { "#C9A227", "#D95F8B", "#38B2AC", "#A06BE0", "#7A8A99", "#4A90E2", "#2FB35A", "#E5322D" };

    /// <summary>Touches de la rangee F (une par case, de la case 1 a la case 12) ; F10 et F12 restent FADE et STOP.</summary>
    public static readonly IReadOnlyList<string?> FunctionRow = new[] { "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", null, "F11", null };

    private readonly ICartwallEngine _engine;
    private readonly ICartwallStore _store;
    private readonly IDialogService _dialogs;
    private readonly int _stationId;
    private CartwallLayout _layout = CartwallLayout.Default();
    private CartPageViewModel? _secondPage;

    public CartwallViewModel(ICartwallEngine engine, ICartwallStore store, IUiClock clock, IDialogService dialogs, int stationId, bool twoPanes = false)
    {
        _engine = engine;
        _store = store;
        _dialogs = dialogs;
        _stationId = stationId;
        SupportsTwoPanes = twoPanes;
        Left = new CartwallPaneViewModel(this, 0);
        Right = new CartwallPaneViewModel(this, 1);
        clock.Tick += OnTick;
        _engine.Incident += OnEngineIncident;
    }

    public ObservableCollection<CartPageViewModel> Pages { get; } = new();

    /// <summary>Page affichee : celle du volet de gauche quand il y en a deux.</summary>
    [ObservableProperty] private CartPageViewModel? _selectedPage;

    // ------------------------------------------------------------------
    // Volets (poste Avalonia)
    // ------------------------------------------------------------------

    /// <summary>Le cartwall peut montrer deux volets (poste Avalonia) ; faux pour l'ancien client Windows, qui n'en montre qu'un.</summary>
    public bool SupportsTwoPanes { get; }
    /// <summary>Deux volets a l'ecran : le cartwall en montre deux et la station a au moins deux pages.</summary>
    public bool HasTwoPanes => SupportsTwoPanes && Pages.Count >= 2;
    public CartwallPaneViewModel Left { get; }
    public CartwallPaneViewModel Right { get; }

    /// <summary>Page affichee dans un volet (null : volet absent).</summary>
    public CartPageViewModel? PageOn(int pane) => pane switch
    {
        0 => SelectedPage,
        1 when HasTwoPanes => _secondPage,
        _ => null,
    };

    /// <summary>Volet qui affiche une page (-1 : aucun).</summary>
    public int PaneOf(string pageId)
        => SelectedPage?.Id == pageId ? 0 : HasTwoPanes && _secondPage?.Id == pageId ? 1 : -1;

    /// <summary>Affiche une page dans un volet ; si l'autre volet l'affiche deja, les deux volets echangent leurs pages.</summary>
    public void ShowPage(int pane, CartPageViewModel page)
    {
        if (!Pages.Contains(page)) return;
        if (pane == 0) { SelectedPage = page; return; }
        if (pane != 1 || !HasTwoPanes || ReferenceEquals(page, _secondPage)) return;
        var previous = _secondPage;
        _secondPage = page;
        if (ReferenceEquals(page, SelectedPage)) SelectedPage = previous ?? Pages.FirstOrDefault(p => !ReferenceEquals(p, page));
        PanesChanged();
    }

    /// <summary>Pages des deux volets prises en compte : moteur (un mur par volet), etats, touches ecrites et volets.</summary>
    private void PanesChanged()
    {
        if (HasTwoPanes && _secondPage is not null) _engine.SelectPage(_secondPage.Id, wall: 1);
        RefreshCells();
        RefreshKeys();
        OnPropertyChanged(nameof(HasTwoPanes));
        Left.Refresh();
        Right.Refresh();
    }

    /// <summary>
    /// Touches ecrites sur les cases a l'ecran, selon le systeme (« Maj+F1 », « ⇧F1 ») : deux volets, F1–F9 et F11 a gauche, Maj+F1 a Maj+F12 a
    /// droite ; un volet, F1–F9 et F11 puis Maj+F1 a Maj+F12 pour les cases 13 a 24. Rien sur les cases qu'aucune touche ne joue.
    /// </summary>
    private void RefreshKeys()
    {
        foreach (var page in Pages)
        {
            int pane = PaneOf(page.Id);
            foreach (var cell in page.Cells) cell.KeyLabel = pane < 0 ? "" : KeyGestureFor(pane, cell.Index) is { } g ? Shortcuts.ShortcutCatalog.Display(g) : "";
        }
    }

    /// <summary>Geste (format des reglages, « Shift+F3 ») qui joue la case <paramref name="index"/> (0 = premiere) du volet ; null si aucun.</summary>
    public string? KeyGestureFor(int pane, int index)
    {
        if (index < 0) return null;
        bool split = HasTwoPanes;
        if (pane == 1 && split) return index < 12 ? $"Shift+F{index + 1}" : null;
        if (pane != 0) return null;
        if (index < 12) return FunctionRow[index];
        return !split && index < 24 ? $"Shift+F{index - 11}" : null;
    }

    /// <summary>
    /// Touche n du clavier du poste (1–12 : F1–F12, 13–24 : Maj+F1–F12) : deux volets, la rangee F joue le volet de gauche et Maj la rangee du
    /// volet de droite ; un volet, la case n. Sans deux volets, comme <see cref="TriggerCommand"/>.
    /// </summary>
    public void TriggerKey(int key)
    {
        if (key < 1 || key > 24) return;
        int pane = HasTwoPanes && key > 12 ? 1 : 0;
        int index = HasTwoPanes && key > 12 ? key - 13 : key - 1;
        if (PageOn(pane) is not { } page || index >= page.Cells.Count) return;
        FireCell(pane, index);
    }

    [RelayCommand]
    private void TriggerKeyText(string? keyText)
    {
        if (int.TryParse(keyText, System.Globalization.NumberStyles.Integer, System.Globalization.CultureInfo.InvariantCulture, out int key)) TriggerKey(key);
    }

    // ------------------------------------------------------------------
    // Mode, edition, latence
    // ------------------------------------------------------------------

    [ObservableProperty][NotifyPropertyChangedFor(nameof(ModeLabel), nameof(IsSolo), nameof(IsMix))] private CartwallMode _mode;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(ApplyCellCommand), nameof(ClearCellCommand), nameof(PickMediaCommand))] private bool _isEditMode;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(ApplyCellCommand), nameof(ClearCellCommand), nameof(PickMediaCommand))] private CartCellViewModel? _editingCell;
    [ObservableProperty] private string _editLabel = "";
    [ObservableProperty] private string _editColor = "#C9A227";
    [ObservableProperty] private string _editFilePath = "";
    [ObservableProperty] private long? _editMediaItemId;
    [ObservableProperty] private string _editMediaLabel = "Aucun média";
    private CartMedia? _editMedia;
    private readonly Dictionary<long, string> _localPaths = new();
    private CartInsertTarget? _cartTarget;

    /// <summary>Resout un media de la base (fiche + fichier lisible depuis ce poste) ; null = pas de mediatheque sur ce poste.</summary>
    public Func<long, CancellationToken, Task<CartMedia?>>? MediaResolver { get; set; }
    /// <summary>La vue ouvre la mediatheque avec cette cible quand l'utilisateur choisit le media d'un cart.</summary>
    public event Action<IMediaInsertTarget>? MediaPickRequested;
    /// <summary>Cible d'insertion « cart en edition » pour le navigateur de mediatheque.</summary>
    public IMediaInsertTarget CartTarget => _cartTarget ??= new CartInsertTarget(this);
    [ObservableProperty] private int _editFadeMs = 500;
    [ObservableProperty] private bool _editLoop;
    [ObservableProperty] private string _lastIncident = "";
    /// <summary>Latence du dernier declenchement (« 7,5 ms ») : un signal machine, dans l'infobulle du cartwall ; a l'ecran seulement quand elle devient anormale.</summary>
    [ObservableProperty] private string _latencyText = "";
    /// <summary>Latence anormale (au moins <see cref="HighLatencyMs"/>) : disque ou processeur sature, l'en-tete du cartwall l'ecrit en ambre.</summary>
    [ObservableProperty] private bool _isLatencyHigh;
    /// <summary>Seuil d'une latence de declenchement anormale, en millisecondes.</summary>
    public const double HighLatencyMs = 40;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(SaveCommand))] private bool _isDirty;

    public string ModeLabel => Mode == CartwallMode.Solo ? "SOLO" : "MIX";
    public bool IsSolo => Mode == CartwallMode.Solo;
    public bool IsMix => Mode == CartwallMode.Mix;
    public IReadOnlyList<string> Colors => Palette;

    public async Task LoadAsync(CancellationToken ct = default)
    {
        CartwallLayout layout;
        try { layout = await _store.LoadAsync(_stationId, ct); }
        catch (Exception ex) when (DirectEditing && ex is not OperationCanceledException)
        {
            // Disposition illisible : pas de cases, donc aucun geste qui l'ecraserait ; le bandeau dit pourquoi.
            Say("Cartoucheur illisible : " + ex.Message, Severity.Warning);
            return;
        }
        // Une disposition enregistree sans page laisserait un ecran sans une case a remplir : les pages par defaut, ecrites au premier geste.
        if (layout.Pages.Count == 0) layout.Pages.AddRange(CartwallLayout.Default().Pages);
        _layout = layout;
        // Les cases d'abord, sans attendre le telechargement des sons : un poste neuf relie a un serveur ne montre pas un cartoucheur vide le temps qu'ils arrivent.
        _engine.Load(EngineLayout(blankUnresolved: true));
        Rebuild();
        if (MediaResolver is not null && _layout.Pages.SelectMany(p => p.Cells).Any(c => c.MediaItemId is { } id && !_localPaths.ContainsKey(id))) await ReloadEngineAsync(ct);
        IsDirty = false;
    }

    /// <summary>
    /// Charge le moteur avec la disposition ; les carts issus de la base recoivent le fichier rendu lisible depuis ce poste
    /// (resolu une fois par media, sur une copie : la disposition partagee garde le chemin source).
    /// </summary>
    private async Task ReloadEngineAsync(CancellationToken ct = default)
    {
        var layout = _layout;
        var fromDb = _layout.Pages.SelectMany(p => p.Cells).Where(c => c.MediaItemId is not null).ToList();
        if (fromDb.Count > 0 && MediaResolver is not null)
        {
            foreach (var c in fromDb)
            {
                long id = c.MediaItemId!.Value;
                if (_localPaths.ContainsKey(id)) continue;
                try { if (await MediaResolver(id, ct) is { } m) _localPaths[id] = m.LocalPath; else LastIncident = $"Cart « {c.Label} » : média n°{id} introuvable dans la base"; }
                catch (Exception ex) { LastIncident = $"Cart « {c.Label} » : média n°{id} illisible ({ex.Message})"; }
            }
            layout = EngineLayout(blankUnresolved: false);
        }
        _engine.Load(layout);
        if (SelectedPage is not null) _engine.SelectPage(SelectedPage.Id);
        if (HasTwoPanes && _secondPage is not null) _engine.SelectPage(_secondPage.Id, wall: 1);
    }

    /// <summary>
    /// Copie de la disposition pour le moteur : les fichiers des carts de la base sont ceux rendus lisibles depuis ce poste ; <paramref name="blankUnresolved"/> : ceux qui n'ont pas
    /// encore de fichier local restent vides au lieu de passer pour manquants (le chemin source est celui du serveur).
    /// </summary>
    private CartwallLayout EngineLayout(bool blankUnresolved)
    {
        if (MediaResolver is null) return _layout;
        var layout = CartwallLayout.FromJson(_layout.ToJson());
        foreach (var p in layout.Pages)
            for (int i = 0; i < p.Cells.Count; i++)
                if (p.Cells[i].MediaItemId is { } id)
                {
                    if (_localPaths.TryGetValue(id, out var local)) p.Cells[i] = p.Cells[i] with { FilePath = local };
                    else if (blankUnresolved) p.Cells[i] = p.Cells[i] with { FilePath = null };
                }
        return layout;
    }

    private void Rebuild()
    {
        string? keep = SelectedPage?.Id;
        string? keepSecond = _secondPage?.Id;
        Pages.Clear();
        foreach (var p in _layout.Pages) Pages.Add(new CartPageViewModel(p, CellPressed, this));
        Mode = _layout.Mode;
        var left = Pages.FirstOrDefault(p => p.Id == keep) ?? Pages.FirstOrDefault();
        // Volet de droite : sa page si elle existe encore, sinon la premiere autre page (par defaut la page 2).
        _secondPage = HasTwoPanes ? Pages.FirstOrDefault(p => p.Id == keepSecond && !ReferenceEquals(p, left)) ?? Pages.FirstOrDefault(p => !ReferenceEquals(p, left)) : null;
        SelectedPage = left;
        RefreshCells();
    }

    partial void OnSelectedPageChanged(CartPageViewModel? oldValue, CartPageViewModel? newValue)
    {
        if (newValue is null) return;
        // La page passe a gauche alors qu'elle etait a droite : les deux volets echangent.
        if (HasTwoPanes && ReferenceEquals(newValue, _secondPage))
            _secondPage = oldValue is not null && Pages.Contains(oldValue) ? oldValue : Pages.FirstOrDefault(p => !ReferenceEquals(p, newValue));
        _engine.SelectPage(newValue.Id);
        EditingCell = null;
        PanesChanged();
    }

    partial void OnModeChanged(CartwallMode value)
    {
        // Lu avant le moteur : il peut tenir cette disposition meme (sans cart de la base), et poser le mode dedans.
        bool changed = _layout.Mode != value;
        _engine.Mode = value;
        if (!changed) return;
        _layout.Mode = value;
        IsDirty = true;
        // Poste : le choix SOLO / MIX tient apres un redemarrage, comme le contenu des cases (un compte en lecture seule l'applique a ce poste seulement).
        if (DirectEditing && CanPrepare) _ = SaveModeAsync();
    }

    /// <summary>Pages a l'ecran : celle du volet de gauche, puis celle du volet de droite quand il y en a deux.</summary>
    private IEnumerable<(CartPageViewModel Page, int Pane)> ShownPages()
    {
        if (SelectedPage is not null) yield return (SelectedPage, 0);
        if (HasTwoPanes && _secondPage is not null) yield return (_secondPage, 1);
    }

    private void RefreshCells()
    {
        foreach (var (shown, _) in ShownPages())
        {
            var page = _layout.Pages.FirstOrDefault(p => p.Id == shown.Id);
            if (page is null) continue;
            foreach (var vm in shown.Cells)
            {
                var cell = page.Cell(vm.Index);
                vm.Label = cell.Label;
                vm.ColorHex = cell.Color;
                vm.HasContent = cell.HasContent;
            }
        }
    }

    // ------------------------------------------------------------------
    // Lecture
    // ------------------------------------------------------------------

    private void CellPressed(CartCellViewModel cell)
    {
        if (IsEditMode) { BeginEdit(cell); return; }
        // Poste : une case vide se remplit au clic, elle n'a rien a jouer.
        if (DirectEditing && cell.IsEmpty) { OpenPicker(cell); return; }
        int pane = PaneOf(cell.PageId);
        if (pane >= 0) FireCell(pane, cell.Index);
    }

    /// <summary>
    /// Point d'entree unique du declenchement d'une case : clic, touches du clavier, console de studio (et demain tout autre pupitre) passent ici. Joue la case <paramref name="index"/>
    /// (0 = premiere) de la page du volet <paramref name="pane"/> sur le moteur de cartwall de CE poste, ou la coupe en fondu si elle joue. Rend null, ou le refus, deja dit par un
    /// bandeau : case vide, fichier manquant, son encore en chemin. Le droit de jouer (<see cref="MainViewModel.HasControl"/>) reste verifie par chaque geste qui l'exige.
    /// </summary>
    public string? FireCell(int pane, int index)
    {
        if (DirectEditing && WhyNotPlayable(pane, index) is { } refusal)
        {
            Say(refusal, Severity.Info);
            return refusal;
        }
        _engine.Trigger(index, wall: pane);
        return null;
    }

    private string? WhyNotPlayable(int pane, int index)
    {
        if (PageOn(pane) is not { } page || index < 0 || index >= page.Cells.Count) return $"Aucune case {index + 1} sur cette page du cartoucheur.";
        var cell = page.Cells[index];
        return _engine.Status(index, pane).State switch
        {
            CartState.Error => $"« {cell.Label} » ne peut pas jouer : fichier manquant ou illisible sur ce poste.",
            CartState.Empty when cell.IsEmpty => $"Rien à jouer sur {cell.Place} : la case est vide. Elle se remplit dans le Cartoucheur.",
            CartState.Empty => $"« {cell.Label} » arrive sur ce poste : réessayez dans un instant.",
            _ => null,
        };
    }

    /// <summary>Declenchement par index 1..n (raccourcis clavier, GPIO, API). En mode edition, les raccourcis restent actifs.</summary>
    [RelayCommand]
    private void Trigger(string? indexText)
    {
        if (int.TryParse(indexText, out int oneBased) && oneBased >= 1) FireCell(0, oneBased - 1);
    }

    /// <summary>Console de studio en mode suivi (ADR-0038) : demarre la case si elle ne joue pas deja. Retourne null, ou la phrase de refus.</summary>
    public string? StartCart(int oneBased)
    {
        int index = oneBased - 1;
        if (index < 0 || SelectedPage is null || index >= SelectedPage.Cells.Count) return $"case {oneBased} hors de la page affichée";
        var status = _engine.Status(index);
        if (status.State == CartState.Playing) return null;
        if (status.State is CartState.Empty) return $"case {oneBased} vide";
        return FireCell(0, index);
    }

    /// <summary>Console de studio en mode suivi : arrete (fondu) la case si elle joue ; rien sinon.</summary>
    public string? StopCart(int oneBased)
    {
        int index = oneBased - 1;
        if (index < 0 || SelectedPage is null || index >= SelectedPage.Cells.Count) return $"case {oneBased} hors de la page affichée";
        if (_engine.Status(index).State == CartState.Playing) _engine.Stop(index, fade: true);
        return null;
    }

    [RelayCommand] private void StopAll() => _engine.StopAll(fade: true);
    [RelayCommand] private void ToggleMode() => Mode = Mode == CartwallMode.Solo ? CartwallMode.Mix : CartwallMode.Solo;

    /// <summary>Choix explicite SOLO ou MIX (deux boutons ecrits : on voit le mode et l'autre choix, comme les modes d'antenne).</summary>
    [RelayCommand] private void SetSolo() => Mode = CartwallMode.Solo;
    [RelayCommand] private void SetMix() => Mode = CartwallMode.Mix;
    [RelayCommand] private void SelectPage(CartPageViewModel page) => SelectedPage = page;

    [RelayCommand]
    private void SelectPageByNumber(string? n)
    {
        if (int.TryParse(n, out int i) && i >= 1 && i <= Pages.Count) SelectedPage = Pages[i - 1];
    }

    private void OnTick(TimeSpan delta, DateTime now)
    {
        // Sur le fil de l'interface : le moteur leve ses incidents sur son propre fil.
        while (_notices.TryDequeue(out var notice)) Notify?.Invoke(notice.Message, notice.Severity, notice.Detail);
        if (SelectedPage is null) return;
        CartCellViewModel? playing = null;
        int playingCount = 0;
        foreach (var (page, pane) in ShownPages())
            foreach (var vm in page.Cells)
            {
                var s = _engine.Status(vm.Index, wall: pane);
                vm.State = s.State;
                vm.RemainingText = s.State == CartState.Playing ? TimeText.Duration(TimeSpan.FromMilliseconds(s.RemainingMs)) : vm.HasContent && s.DurationMs > 0 ? TimeText.Duration(TimeSpan.FromMilliseconds(s.DurationMs)) : "";
                if (s.State == CartState.Playing) { playing ??= vm; playingCount++; }
            }
        PlayingSummary = playing is null ? "" : playingCount == 1 ? $"CART {playing.Label} {playing.RemainingText}" : $"{playingCount} CARTS · {playing.Label} {playing.RemainingText}";
        double lat = _engine.LastTriggerLatencyMs;
        LatencyText = lat > 0 ? lat.ToString("0.0", System.Globalization.CultureInfo.GetCultureInfo("fr-FR")) + " ms" : "";
        IsLatencyHigh = lat >= HighLatencyMs;
    }

    // ------------------------------------------------------------------
    // Gestes directs du poste : remplir, remplacer, retirer une case
    // ------------------------------------------------------------------

    private readonly SemaphoreSlim _saveGate = new(1, 1);
    private readonly ConcurrentQueue<(string Message, Severity Severity, string? Detail)> _notices = new();
    private readonly ConcurrentDictionary<string, bool> _incidentsSaid = new();

    /// <summary>Recherche dans la mediatheque pour remplir une case au clic (poste Avalonia) ; null : ancien client Windows, ou l'edition passe par le mode Éditer.</summary>
    public Func<MediaQueryDto, CancellationToken, Task<MediaPageDto>>? MediaSearcher { get; set; }
    /// <summary>Le poste edite directement : clic sur une case vide, depot, clic droit ; chaque changement s'enregistre tout de suite.</summary>
    public bool DirectEditing => MediaSearcher is not null;
    /// <summary>Le compte peut preparer le cartoucheur (animateur et plus, regle du serveur : <c>PUT S/cartwall</c>). Le mode AUTO n'y change rien : le serveur ne le regarde pas.</summary>
    public bool CanPrepare { get; set; } = true;
    /// <summary>Bandeau du poste (message, gravite, detail), toujours appele sur le fil de l'interface ; pose par la coquille.</summary>
    public Action<string, Severity, string?>? Notify { get; set; }

    /// <summary>Le cart qui joue, ecrit partout tant qu'il joue : sur l'Antenne, le cartoucheur n'est plus sous les yeux (« CART Rires 0:03 », « 2 CARTS · Rires 0:03 »).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasPlaying))] private string _playingSummary = "";
    public bool HasPlaying => PlayingSummary.Length > 0;

    /// <summary>Choix d'un son pour une case, ouvert (null : ferme).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsPickerOpen))] private Antenne.CartPickerViewModel? _picker;
    public bool IsPickerOpen => Picker is not null;

    private void Say(string message, Severity severity, string? detail = null) => _notices.Enqueue((message, severity, detail));

    private void OnEngineIncident(AutomationIncident incident)
    {
        LastIncident = incident.Message;
        // Un fichier manquant revient a chaque rechargement du moteur : dit une fois par session. La case le montre deja (MANQUANT).
        if (DirectEditing && _incidentsSaid.TryAdd(incident.Message, true)) Say(incident.Message.Replace("Cartwall", "Cart", StringComparison.Ordinal), Severity.Warning);
    }

    /// <summary>Ce qui interdit de changer une case : un compte en lecture seule, un cart a l'antenne (son libelle et son son ne se separent pas). Null : le geste passe.</summary>
    private string? WhyNotEditable(CartCellViewModel cell)
    {
        if (!CanPrepare) return "Ce compte est en lecture seule : préparer le cartoucheur demande le droit « Modifier le cartwall ».";
        int pane = PaneOf(cell.PageId);
        if (pane >= 0 && _engine.Status(cell.Index, pane).State == CartState.Playing) return $"« {cell.Label} » est à l'antenne : arrêtez-le avant de changer {cell.Place}.";
        return null;
    }

    /// <summary>Clic sur une case vide, clic droit « Choisir un son… » ou « Remplacer le son… » : recherche dans la mediatheque, ou le refus ecrit.</summary>
    public void OpenPicker(CartCellViewModel cell)
    {
        if (WhyNotEditable(cell) is { } refusal) { Say(refusal, Severity.Warning); return; }
        if (MediaSearcher is { } search) Picker = new Antenne.CartPickerViewModel(this, cell, search);
    }

    public void ClosePicker() => Picker = null;

    /// <summary>
    /// Place un element de la mediatheque sur une case et l'enregistre tout de suite (serveur, ou fichier de la demonstration). Rend null, ou le refus : la case n'a alors pas change.
    /// La disposition garde le chemin de la base ; le moteur recoit le fichier rendu lisible depuis ce poste.
    /// </summary>
    public async Task<string?> PlaceMediaAsync(CartCellViewModel cell, long mediaItemId, CancellationToken ct = default)
    {
        if (WhyNotEditable(cell) is { } refusal) return refusal;
        if (MediaResolver is null) return "Médiathèque indisponible sur ce poste.";
        if (_layout.Pages.FirstOrDefault(p => p.Id == cell.PageId) is not { } page) return "Cette page du cartoucheur n'existe plus.";
        cell.IsPlacing = true;
        try
        {
            CartMedia? media;
            try { media = await MediaResolver(mediaItemId, ct); }
            catch (Exception ex) when (ex is not OperationCanceledException) { return "Élément illisible depuis ce poste : " + ex.Message; }
            if (media is null) return "Élément introuvable dans la base, ou fichier manquant.";
            // Le fichier a pu mettre du temps a arriver : le cart peut etre parti entre-temps.
            if (WhyNotEditable(cell) is { } late) return late;
            _localPaths[media.Id] = media.LocalPath;
            var before = page.Cell(cell.Index);
            page.Set(before with
            {
                Label = media.Title,
                Color = before.HasContent ? before.Color : ColorOf(media.Kind),
                MediaItemId = media.Id,
                MediaTitle = MediaLabel(media.Title, media.Artist),
                FilePath = media.SourcePath,
                Kind = media.Kind,
                DurationMs = media.DurationMs,
                Cues = media.Cues,
            });
            return await CommitAsync(page, before);
        }
        finally { cell.IsPlacing = false; }
    }

    /// <summary>
    /// Depot de lignes de la mediatheque : la premiere sur la case visee (remplacer se confirme, ce qui y etait est perdu), les suivantes sur les cases vides d'apres, sur la meme page.
    /// Le resultat et les refus s'ecrivent dans un bandeau.
    /// </summary>
    public async Task DropMediaAsync(CartCellViewModel cell, IReadOnlyList<long> mediaItemIds)
    {
        if (mediaItemIds.Count == 0) return;
        if (WhyNotEditable(cell) is { } refusal) { Say(refusal, Severity.Warning); return; }
        if (cell.HasContent && !await _dialogs.ConfirmAsync($"Remplacer « {cell.Label} » ?", $"Le son déposé prend la place du son de {cell.Place}. Le fichier reste dans la médiathèque.", "Remplacer", ConfirmSeverity.Destructive)) return;
        var targets = new List<CartCellViewModel> { cell };
        if (Pages.FirstOrDefault(p => p.Id == cell.PageId) is { } page) targets.AddRange(page.Cells.Where(c => c.Index > cell.Index && c.IsEmpty));
        int placed = 0;
        foreach (var (id, target) in mediaItemIds.Zip(targets))
        {
            if (await PlaceMediaAsync(target, id) is { } failure) { Say(failure, Severity.Warning); if (placed == 0) return; break; }
            placed++;
        }
        if (mediaItemIds.Count == 1) Say($"« {cell.Label} » placé sur {cell.Place}", Severity.Ok);
        else if (placed == mediaItemIds.Count) Say($"{placed} sons placés à partir de {cell.Place}", Severity.Ok);
        else Say($"{placed} sons placés sur {mediaItemIds.Count} : plus de case vide après {cell.Place} sur cette page.", Severity.Warning);
    }

    /// <summary>Un refus dit par un bandeau sans passer par une case (depot d'autre chose qu'un element de la mediatheque).</summary>
    public void Refuse(string message, string? detail = null) => Say(message, Severity.Warning, detail);

    /// <summary>Retire le son d'une case (confirme : ce qui y etait est perdu ; le fichier reste dans la mediatheque).</summary>
    public async Task RemoveAsync(CartCellViewModel cell)
    {
        if (cell.IsEmpty) return;
        if (WhyNotEditable(cell) is { } refusal) { Say(refusal, Severity.Warning); return; }
        if (_layout.Pages.FirstOrDefault(p => p.Id == cell.PageId) is not { } page) return;
        string label = cell.Label;
        if (!await _dialogs.ConfirmAsync($"Retirer « {label} » de {cell.Place} ?", "La case redevient vide. Le fichier reste dans la médiathèque.", "Retirer", ConfirmSeverity.Destructive)) return;
        var before = page.Cell(cell.Index);
        page.Clear(cell.Index);
        if (await CommitAsync(page, before) is { } failure) Say(failure, Severity.Warning);
        else Say($"« {label} » retiré de {cell.Place}", Severity.Ok);
    }

    /// <summary>Enregistre d'abord : une ecriture refusee laisse la case comme elle etait, le moteur et l'ecran ne la voient jamais. Rend null, ou la phrase du refus.</summary>
    private async Task<string?> CommitAsync(CartPage page, CartCell before)
    {
        IsDirty = true;
        string? failure = await SaveLayoutAsync();
        if (failure is not null)
        {
            page.Clear(before.Index);
            if (before.HasContent || before.Label.Length > 0) page.Set(before);
        }
        await ReloadEngineAsync();
        RefreshCells();
        return failure;
    }

    /// <summary>Une ecriture a la fois, dans l'ordre des gestes : le serveur recoit la disposition entiere, une ancienne ne doit pas passer apres une recente.</summary>
    private async Task<string?> SaveLayoutAsync()
    {
        await _saveGate.WaitAsync();
        try
        {
            await _store.SaveAsync(_stationId, _layout);
            IsDirty = false;
            return null;
        }
        catch (ApiException ex) when (ex.Status == HttpStatusCode.Forbidden) { return "Le serveur refuse : ce compte n'a pas le droit « Modifier le cartwall ». Rien n'a changé."; }
        catch (Exception ex) when (ex is not OperationCanceledException) { return "Non enregistré, la case n'a pas changé : " + ex.Message; }
        finally { _saveGate.Release(); }
    }

    private async Task SaveModeAsync()
    {
        if (await SaveLayoutAsync() is { } failure) Say("SOLO / MIX vaut sur ce poste, sans être enregistré : " + failure, Severity.Warning);
    }

    /// <summary>Couleur d'une case neuve : celle de sa nature, pour qu'une page se lise d'un coup d'oeil.</summary>
    private static string ColorOf(ItemKind kind) => kind switch
    {
        ItemKind.Jingle or ItemKind.Id or ItemKind.Sweeper => "#C9A227",
        ItemKind.Ad => "#D95F8B",
        ItemKind.Bed => "#38B2AC",
        ItemKind.Music => "#4A90E2",
        ItemKind.News => "#A06BE0",
        _ => "#7A8A99",
    };

    // ------------------------------------------------------------------
    // Edition
    // ------------------------------------------------------------------

    [RelayCommand]
    private void ToggleEditMode()
    {
        IsEditMode = !IsEditMode;
        if (!IsEditMode) EditingCell = null;
    }

    private void BeginEdit(CartCellViewModel cell)
    {
        if (EditingCell is not null) EditingCell.IsEditing = false;
        EditingCell = cell;
        cell.IsEditing = true;
        var c = EditedPage().Cell(cell.Index);
        EditLabel = c.Label; EditColor = c.Color; EditFilePath = c.FilePath ?? ""; EditFadeMs = c.FadeOutMs; EditLoop = c.Loop;
        _editMedia = null;
        EditMediaItemId = c.MediaItemId;
        EditMediaLabel = c.MediaTitle ?? (c.MediaItemId is { } id ? $"Média n°{id}" : c.HasContent ? System.IO.Path.GetFileName(c.FilePath!) : "Aucun média");
    }

    private bool CanEditCell() => IsEditMode && EditingCell is not null;

    /// <summary>Page de la disposition qui contient la case en edition (elle peut etre dans l'un ou l'autre volet).</summary>
    private CartPage EditedPage() => _layout.Pages.First(p => p.Id == (EditingCell is { PageId.Length: > 0 } c ? c.PageId : SelectedPage!.Id));

    /// <summary>Ouvre la mediatheque (base du serveur) ciblee sur le cart en edition.</summary>
    [RelayCommand(CanExecute = nameof(CanEditCell))]
    private void PickMedia() => MediaPickRequested?.Invoke(CartTarget);

    /// <summary>Place un media de la base sur le cart en edition et l'applique tout de suite. Retourne null, ou le message a afficher.</summary>
    public async Task<string?> AssignMediaAsync(long mediaItemId, CancellationToken ct = default)
    {
        if (!CanEditCell()) return "Passez en mode Éditer et choisissez une case du cartwall.";
        if (MediaResolver is null) return "Médiathèque indisponible sur ce poste.";
        CartMedia? media;
        try { media = await MediaResolver(mediaItemId, ct); }
        catch (Exception ex) { return "Média illisible depuis ce poste : " + ex.Message; }
        if (media is null) return "Média introuvable dans la base, ou fichier manquant.";
        _editMedia = media;
        _localPaths[media.Id] = media.LocalPath;
        EditMediaItemId = media.Id;
        EditFilePath = media.SourcePath;
        EditMediaLabel = MediaLabel(media.Title, media.Artist);
        if (string.IsNullOrWhiteSpace(EditLabel)) EditLabel = media.Title;
        await ApplyCellAsync();
        return null;
    }

    /// <summary>Nom du media, comme partout (regle T7) : « Artiste — Titre », le titre seul sans artiste.</summary>
    private static string MediaLabel(string title, string artist) => TimeText.ItemLabel(artist, title);

    [RelayCommand]
    private void PickColor(string hex) => EditColor = hex;

    [RelayCommand(CanExecute = nameof(CanEditCell))]
    private async Task ApplyCellAsync()
    {
        var page = EditedPage();
        var old = page.Cell(EditingCell!.Index);
        // Le media ne change que par la mediatheque ; libelle, couleur, fondu et boucle se modifient a part.
        var cell = _editMedia is { } m && m.Id != old.MediaItemId
            ? old with { MediaItemId = m.Id, MediaTitle = MediaLabel(m.Title, m.Artist), FilePath = m.SourcePath, Kind = m.Kind, DurationMs = m.DurationMs, Cues = m.Cues }
            : old;
        page.Set(cell with { Label = EditLabel.Trim(), Color = EditColor, FadeOutMs = Math.Clamp(EditFadeMs, 0, 30_000), Loop = EditLoop });
        IsDirty = true;
        await ReloadEngineAsync();
        RefreshCells();
    }

    [RelayCommand(CanExecute = nameof(CanEditCell))]
    private async Task ClearCellAsync()
    {
        var page = EditedPage();
        page.Clear(EditingCell!.Index);
        EditLabel = ""; EditFilePath = ""; EditMediaItemId = null; EditMediaLabel = "Aucun média"; _editMedia = null;
        IsDirty = true;
        await ReloadEngineAsync();
        RefreshCells();
    }

    [RelayCommand]
    private async Task SetGridAsync(string spec)
    {
        // "4x3", "6x4"...
        var parts = spec.Split('x');
        if (parts.Length != 2 || !int.TryParse(parts[0], out int cols) || !int.TryParse(parts[1], out int rows) || SelectedPage is null) return;
        var page = _layout.Pages.First(p => p.Id == SelectedPage.Id);
        page.Columns = Math.Clamp(cols, 1, 12); page.Rows = Math.Clamp(rows, 1, 12);
        page.Cells.RemoveAll(c => c.Index >= page.Capacity);
        IsDirty = true;
        await ReloadEngineAsync();
        Rebuild();
    }

    [RelayCommand]
    private void AddPage()
    {
        _layout.Pages.Add(new CartPage { Name = $"PAGE {_layout.Pages.Count + 1}" });
        IsDirty = true;
        Rebuild();
        SelectedPage = Pages.Last();
    }

    [RelayCommand]
    private void RenamePage(string name)
    {
        if (SelectedPage is null || string.IsNullOrWhiteSpace(name)) return;
        _layout.Pages.First(p => p.Id == SelectedPage.Id).Name = name.Trim().ToUpperInvariant();
        SelectedPage.Name = name.Trim().ToUpperInvariant();
        IsDirty = true;
    }

    private bool CanSave() => IsDirty;

    [RelayCommand(CanExecute = nameof(CanSave))]
    private async Task SaveAsync()
    {
        await _store.SaveAsync(_stationId, _layout);
        IsDirty = false;
    }

    /// <summary>Cible « cart en edition » du navigateur de mediatheque : un seul bouton, PLACER SUR LE CART, applique tout de suite.</summary>
    private sealed class CartInsertTarget : IMediaInsertTarget
    {
        private readonly CartwallViewModel _vm;
        public CartInsertTarget(CartwallViewModel vm) => _vm = vm;
        public string Label => _vm.EditingCell is { } c ? c.HasKey ? $"cart {c.KeyLabel}" : $"case {c.Index + 1}" : "cart";
        public string NextLabel => "PLACER SUR LE CART";
        public bool SupportsEnd => false;
        public bool CanInsert => _vm.CanEditCell();
        public string Confirmation(string title, bool atEnd) => $"« {title} » placé sur le {Label}";
        public Task<string?> InsertAsync(long mediaItemId, bool atEnd, CancellationToken ct = default) => _vm.AssignMediaAsync(mediaItemId, ct);
    }
}
