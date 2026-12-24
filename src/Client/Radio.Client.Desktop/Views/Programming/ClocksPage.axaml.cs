using Avalonia;
using Avalonia.Controls;
using Avalonia.Data;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Radio.Client.Desktop.Views.Shell;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Programming;

/// <summary>
/// Programmation › HORLOGES. Code-behind visuel seulement : menu « Ajouter un créneau » (une entree par nature, son aide en infobulle),
/// glisser un creneau par sa poignee pour le deplacer (ListRowDrag, comme le LOG et la playlist : moitie haute de la ligne visee = trait
/// au-dessus, moitie basse = trait en dessous ; le creneau tombe sur le trait, ClockEditorViewModel.MoveSlotBeside), F2 / Renommer deplie les
/// proprietes et met le focus sur le nom, Entrée dans la liste donne le focus au volet du creneau, Échap y revient, largeurs selon la place.
/// </summary>
public partial class ClocksPage : UserControl
{
    private ClockEditorViewModel? _vm;
    private ProgrammingScreenViewModel? _screen;

    public ClocksPage()
    {
        InitializeComponent();
        BuildAddMenu();
        ((MenuFlyout)AddSlotButton.Flyout!).Opening += (_, _) => BuildAddMenu();
        // Le trait d'insertion n'apparait que la ou le creneau bougerait ; le depot le pose sur le trait.
        SlotDrag = new ListRowDrag(SlotList,
            item => _vm is not null && item is ClockSlotViewModel,
            (item, target, after) => _vm is not null && item is ClockSlotViewModel s && target is ClockSlotViewModel t && _vm.DropIndexFor(s, t, after) >= 0,
            (item, target, after) => { if (_vm is not null && item is ClockSlotViewModel s && target is ClockSlotViewModel t) _vm.MoveSlotBeside(s, t, after); },
            grip: IsGrip);
        SlotEditor.AddHandler(KeyDownEvent, OnEditorKeyDown, RoutingStrategies.Tunnel);
        SlotEditor.AddHandler(LostFocusEvent, (_, e) => { if (e.Source is TextBox box && box.Classes.Contains("commit")) { if (Commit(box) is { } refused) _vm?.ReportInputRefusal(refused); UpdatePending(); } }, RoutingStrategies.Bubble);
        // Chaque frappe dans un champ a saisie appliquee : l'editeur sait qu'une saisie attend (Enregistrer possible, relecture differee).
        SlotEditor.AddHandler(TextBox.TextChangedEvent, (_, e) => { if (e.Source is TextBox box && box.Classes.Contains("commit")) UpdatePending(); }, RoutingStrategies.Bubble);
    }

    /// <summary>
    /// Champ a saisie appliquee (classe commit, liaison Explicit : heures, « au plus », bloc, duree d'un voice track) : la saisie s'applique a la sortie
    /// du champ ou a Entree, jamais a chaque frappe ; puis le champ relit la valeur du view model, qui a pu refuser la saisie ou la reecrire
    /// (« 6:30 » → « 06:30 ») : il montre exactement ce qui sera enregistre. Rend la raison d'un refus, null sinon.
    /// </summary>
    internal static string? Commit(TextBox box)
    {
        if (BindingOperations.GetBindingExpressionBase(box, TextBox.TextProperty) is not { } binding) return null;
        if (box.Text == Shown(box)) return null; // rien de tape : rien a appliquer (et aucun message efface)
        binding.UpdateSource();
        // La liaison ne republie pas une valeur qu'elle croit deja montree (saisie refusee : la valeur du view model n'a pas change) : le champ relit
        // la propriete nommee dans son Tag et prend exactement ce texte.
        if (Shown(box) is { } shown && box.Text != shown) box.SetCurrentValue(TextBox.TextProperty, shown);
        return box.DataContext switch
        {
            ClockBranchViewModel { HasInputProblem: true } b => b.InputProblem,
            ClockSlotViewModel { HasInputProblem: true } s when !s.InputProblem.Contains("dépasse la cible", StringComparison.Ordinal) && !s.InputProblem.StartsWith("Durée ramenée", StringComparison.Ordinal) => s.InputProblem,
            _ => null,
        };
    }

    /// <summary>Texte que le view model donne a ce champ (propriete nommee dans le Tag), sans reflexion.</summary>
    private static string? Shown(TextBox box) => (box.DataContext, box.Tag) switch
    {
        (ClockBranchViewModel b, "FromText") => b.FromText,
        (ClockBranchViewModel b, "ToText") => b.ToText,
        (ClockSlotViewModel s, "OffsetText") => s.OffsetText,
        (ClockSlotViewModel s, "FillUntilText") => s.FillUntilText,
        (ClockSlotViewModel s, "MaxItemsText") => s.MaxItemsText,
        (ClockSlotViewModel s, "BlockText") => s.BlockText,
        (ClockSlotViewModel s, "DurationText") => s.DurationText,
        _ => null,
    };

    /// <summary>Champs a saisie appliquee du volet dont le texte differe de la valeur du view model : une saisie pas encore appliquee.</summary>
    /// <summary>
    /// Le texte du champ se lit comme la valeur deja en place (« 7:00 » pour 07:00, « 15 » pour 15:00) : une reformulation, pas une saisie en attente
    /// (Enregistrer ne s'allume pas pour elle ; la sortie du champ la remet en forme).
    /// </summary>
    private static bool SameValue(TextBox box)
    {
        string text = box.Text ?? "";
        bool blank = string.IsNullOrWhiteSpace(text);
        return (box.DataContext, box.Tag) switch
        {
            (ClockBranchViewModel b, "FromText") => ClockBranchViewModel.TryParseTime(text, out int m) && m == b.FromMinute,
            (ClockBranchViewModel b, "ToText") => ClockBranchViewModel.TryParseTime(text, out int m) && (m == 0 ? Radio.Contracts.ClockConditions.DayMinutes : m) == b.ToMinute,
            (ClockSlotViewModel s, "OffsetText") => ClockPlanner.TryParseClock(text, out int ms) && ms == s.OffsetMs,
            (ClockSlotViewModel s, "FillUntilText") => blank ? s.FillUntilMs is null : ClockPlanner.TryParseClock(text, out int ms) && ms == s.FillUntilMs,
            (ClockSlotViewModel s, "MaxItemsText") => blank ? s.MaxItems is null : int.TryParse(text.Trim(), out int n) && n == s.MaxItems,
            (ClockSlotViewModel s, "BlockText") => int.TryParse(text.Trim(), out int n) && n == s.Block,
            _ => false,
        };
    }

    private IEnumerable<TextBox> PendingBoxes()
        => SlotEditor.GetVisualDescendants().OfType<TextBox>().Where(b => b.Classes.Contains("commit") && Shown(b) is { } shown && b.Text != shown && !SameValue(b));

    /// <summary>Applique toutes les saisies en cours du volet (avant d'enregistrer, de changer de creneau ou d'horloge) ; rend la premiere raison d'un refus.</summary>
    private string? CommitPending()
    {
        string? refusal = null;
        foreach (var box in PendingBoxes().ToList()) { var r = Commit(box); refusal ??= r; }
        UpdatePending();
        return refusal;
    }

    private void UpdatePending() { if (_vm is not null) _vm.HasPendingInput = PendingBoxes().Any(); }


    /// <summary>
    /// Menu « Ajouter un créneau » : une entree par nature proposee par l'editeur (les neuf, puis « Condition », apres un trait), refait a chaque
    /// ouverture. Une nature grisee (« Condition » face a un serveur de moins de 1.30) dit pourquoi dans son infobulle, meme grisee.
    /// </summary>
    internal void BuildAddMenu()
    {
        if (AddSlotButton?.Flyout is not MenuFlyout flyout) return;
        flyout.Items.Clear();
        foreach (var kind in _vm?.Choices.Kinds ?? (IEnumerable<ClockKindInfo>)ClockPlanner.Kinds)
        {
            if (kind.Kind == Radio.Contracts.ClockSlotKind.Condition) flyout.Items.Add(new Separator());
            var item = new MenuItem { Header = kind.Label, CommandParameter = kind, IsEnabled = kind.IsAvailable, Name = "Add" + kind.Kind };
            ToolTip.SetTip(item, kind.Tip);
            ToolTip.SetShowOnDisabled(item, true);
            item.Click += (_, _) => { if (kind.IsAvailable && _vm?.AddSlotCommand.CanExecute(kind) == true) _vm.AddSlotCommand.Execute(kind); };
            flyout.Items.Add(item);
        }
    }

    /// <summary>Glisser un creneau par sa poignee pour le deplacer.</summary>
    internal ListRowDrag SlotDrag { get; }

    /// <summary>Le pointeur est sur la poignee ⋮⋮ d'une ligne (elle seule fait partir le creneau : un clic ailleurs choisit la ligne).</summary>
    private static bool IsGrip(Visual source)
    {
        for (Visual? v = source; v is not null and not ListBoxItem; v = v.GetVisualParent())
            if (v is Border b && b.Classes.Contains("grip")) return true;
        return false;
    }

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        bool compact = e.NewSize.Width < 1300;
        Classes.Set("compact", compact);
        Body.ColumnDefinitions[0].Width = new GridLength(compact ? 200 : 240);
        Body.ColumnDefinitions[2].Width = new GridLength(compact ? 320 : 360);
        WheelHost.Height = compact ? 230 : 280;
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null) { _vm.RenameRequested -= OnRename; _vm.PendingInputCommitter = null; }
        _vm = DataContext as ClockEditorViewModel;
        if (_vm is not null) { _vm.RenameRequested += OnRename; _vm.PendingInputCommitter = CommitPending; }
        BuildAddMenu();
    }

    protected override void OnAttachedToVisualTree(VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        if (_screen is not null) _screen.FocusSlotEditorRequested -= FocusSlotEditor;
        _screen = this.FindAncestorOfType<ProgrammingScreenView>()?.DataContext as ProgrammingScreenViewModel;
        if (_screen is not null) _screen.FocusSlotEditorRequested += FocusSlotEditor;
    }

    protected override void OnDetachedFromVisualTree(VisualTreeAttachmentEventArgs e)
    {
        if (_screen is not null) _screen.FocusSlotEditorRequested -= FocusSlotEditor;
        _screen = null;
        base.OnDetachedFromVisualTree(e);
    }

    /// <summary>Donne le clavier a la liste des creneaux (arrivee sur l'onglet HORLOGES).</summary>
    public void FocusSlots()
    {
        if (!SlotList.IsEffectivelyVisible) return;
        if (SlotList.SelectedItem is { } item && SlotList.ContainerFromItem(item) is { } c) c.Focus(NavigationMethod.Tab);
        else SlotList.Focus(NavigationMethod.Tab);
    }

    private void OnRename()
    {
        Props.IsExpanded = true;
        Dispatcher.UIThread.Post(() => { NameBox.Focus(); NameBox.SelectAll(); }, DispatcherPriority.Loaded);
    }

    private void FocusSlotEditor() => Dispatcher.UIThread.Post(() => KindBox.Focus(NavigationMethod.Tab), DispatcherPriority.Loaded);

    /// <summary>
    /// Clavier de la recherche d'element en ligne (creneau fixe, ou cas « Élément fixe » d'une condition) : fleche bas dans le
    /// champ descend sur le premier resultat (puis la liste se parcourt aux fleches) ; Entree prend le resultat actif, a defaut le premier, comme
    /// le promet la ligne d'etat (« Entrée ou clic = prendre »). Une recherche pas encore revenue ne prend rien : ses resultats sont ceux d'avant.
    /// </summary>
    private bool OnPickerKey(KeyEventArgs e)
    {
        if (e.KeyModifiers != KeyModifiers.None || e.Key is not (Key.Enter or Key.Down) || e.Source is not Visual source) return false;
        StackPanel? panel = null;
        for (Visual? v = source; v is not null && panel is null; v = v.GetVisualParent())
            if (v is StackPanel p && p.Classes.Contains("itempicker")) panel = p;
        if (panel?.GetVisualDescendants().OfType<ListBox>().FirstOrDefault(l => l.Classes.Contains("itemresults")) is not { } list) return false;
        bool inList = source.FindAncestorOfType<ListBox>(includeSelf: true) == list;
        if (e.Key == Key.Down)
        {
            if (inList || list.ItemCount == 0) return false; // dans la liste, la fleche la parcourt
            int i = Math.Max(0, list.SelectedIndex);
            list.SelectedIndex = i;
            list.ScrollIntoView(i);
            (list.ContainerFromIndex(i) ?? (Control)list).Focus(NavigationMethod.Directional);
            return true;
        }
        if (!inList && SearchOf(panel.DataContext) is { IsCompleted: false }) return true; // la recherche tapee n'est pas revenue
        var item = (inList ? source.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext as Radio.Contracts.MediaItemDto : null)
            ?? list.SelectedItem as Radio.Contracts.MediaItemDto
            ?? list.Items.OfType<Radio.Contracts.MediaItemDto>().FirstOrDefault();
        if (item is null) return false;
        var choose = panel.GetVisualParent()?.GetVisualDescendants().OfType<Button>().FirstOrDefault(b => b.Classes.Contains("choose"));
        switch (panel.DataContext)
        {
            case ClockBranchViewModel b: b.Picker.PickCommand.Execute(item); break;
            case ClockSlotViewModel s: s.PickItemCommand.Execute(item); break;
            default: return false;
        }
        // La recherche se referme : le clavier revient au bouton « Choisir… » de la zone, pas dans le vide.
        if (choose is not null) Dispatcher.UIThread.Post(() => choose.Focus(NavigationMethod.Tab), DispatcherPriority.Loaded);
        return true;
    }

    private static Task? SearchOf(object? context) => context switch
    {
        ClockBranchViewModel b => b.Picker.SearchTask,
        ClockSlotViewModel s => s.SearchTask,
        _ => null,
    };

    private void OnEditorKeyDown(object? sender, KeyEventArgs e)
    {
        // L'arbre des categories (source, cas « Titre tiré ») garde ses touches : Entrée prend, Échap efface la recherche puis le referme.
        if (e.Source is Visual inTree && inTree.FindAncestorOfType<CategoryTreePicker>(includeSelf: true) is not null) return;
        // Entrée dans un champ d'heure (classe commit) : la saisie s'applique tout de suite, comme a la sortie du champ (jamais a chaque frappe).
        if (e.Key == Key.Enter && e.KeyModifiers == KeyModifiers.None && e.Source is Visual source && source.FindAncestorOfType<TextBox>(includeSelf: true) is { } box && box.Classes.Contains("commit"))
        {
            if (Commit(box) is { } refused) _vm?.ReportInputRefusal(refused);
            UpdatePending();
            box.SelectAll();
            e.Handled = true;
            return;
        }
        if (OnPickerKey(e)) { e.Handled = true; return; }
        // Échap dans le volet : ferme d'abord la recherche d'element (celle du creneau, ou celle d'un cas d'une condition), sinon revient a la liste.
        if (e.Key != Key.Escape || e.KeyModifiers != KeyModifiers.None || _vm?.SelectedSlot is not { } slot) return;
        // Échap dans un champ a saisie appliquee qui contient une saisie : elle est abandonnee, le champ reprend la valeur d'avant, rien ne change.
        // Un second Échap revient a la liste, comme ailleurs dans le volet.
        if (e.Source is Visual typedIn && typedIn.FindAncestorOfType<TextBox>(includeSelf: true) is { } field && field.Classes.Contains("commit")
            && Shown(field) is { } kept && field.Text != kept)
        {
            field.SetCurrentValue(TextBox.TextProperty, kept);
            field.SelectAll();
            UpdatePending();
            e.Handled = true;
            return;
        }
        var openCases = slot.Branches.Where(b => b.Picker.IsOpen).ToList();
        if (slot.IsPickingItem) slot.CloseItemPickerCommand.Execute(null);
        else if (openCases.Count > 0) foreach (var b in openCases) b.Picker.Close();
        else FocusSlots();
        e.Handled = true;
    }
}
