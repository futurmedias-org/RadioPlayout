using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Programming;

/// <summary>
/// Selecteur de categorie en arbre : code visuel seulement. Clavier : ↓ dans la recherche descend sur la ligne active (a defaut la
/// premiere), ↑ ↓ parcourent l'arbre, → deplie, ← replie ou remonte au parent, Entrée prend la ligne active (a defaut le premier resultat),
/// Échap efface la recherche puis ferme. Double-clic : prend la categorie (sur un dossier d'une autre nature : le deplie). La racine porte la classe
/// keepskeys : la coquille laisse ces touches a l'arbre (Suppr ou Entrée n'agissent pas sur la liste de l'ecran derriere).
/// </summary>
public partial class CategoryTreePicker : UserControl
{
    /// <summary>Texte du bouton du bas (« Ajouter au bloc 2 », « Choisir ») ; vide : pas de bouton.</summary>
    public static readonly StyledProperty<string?> AcceptTextProperty = AvaloniaProperty.Register<CategoryTreePicker, string?>(nameof(AcceptText));
    /// <summary>Phrase d'aide sous l'arbre (« Glissez une catégorie dans un bloc… ») ; vide : pas de phrase.</summary>
    public static readonly StyledProperty<string?> HintTextProperty = AvaloniaProperty.Register<CategoryTreePicker, string?>(nameof(HintText));

    private CategoryTreePickerViewModel? _vm;

    public CategoryTreePicker()
    {
        InitializeComponent();
        AddHandler(KeyDownEvent, OnKeyDownTunnel, RoutingStrategies.Tunnel);
        List.DoubleTapped += OnListDoubleTapped;
        UpdateFooter();
    }

    public string? AcceptText { get => GetValue(AcceptTextProperty); set => SetValue(AcceptTextProperty, value); }
    public string? HintText { get => GetValue(HintTextProperty); set => SetValue(HintTextProperty, value); }

    /// <summary>La liste de l'arbre (le volet de l'onglet SÉQUENCES y accroche le glisser).</summary>
    public ListBox TreeList => List;

    protected override void OnPropertyChanged(AvaloniaPropertyChangedEventArgs change)
    {
        base.OnPropertyChanged(change);
        if (change.Property == AcceptTextProperty || change.Property == HintTextProperty) UpdateFooter();
    }

    private void UpdateFooter()
    {
        if (Footer is null) return;
        AcceptLabel.Text = AcceptText ?? "";
        AcceptButton.IsVisible = !string.IsNullOrEmpty(AcceptText);
        HintLine.Text = HintText ?? "";
        HintLine.IsVisible = !string.IsNullOrEmpty(HintText);
        Footer.IsVisible = AcceptButton.IsVisible || HintLine.IsVisible;
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null) _vm.PropertyChanged -= OnChanged;
        _vm = DataContext as CategoryTreePickerViewModel;
        if (_vm is not null) _vm.PropertyChanged += OnChanged;
    }

    private void OnChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(CategoryTreePickerViewModel.Selected) && _vm?.Selected is { } row) List.ScrollIntoView(row);
        if (e.PropertyName != nameof(CategoryTreePickerViewModel.IsOpen) || _vm is null) return;
        var focus = TopLevel.GetTopLevel(this)?.FocusManager;
        if (_vm.IsOpen)
        {
            // Ouvert (fenetre d'ajout, choix d'un creneau) : le clavier va a la recherche ; il reviendra d'ou il venait a la fermeture.
            _returnFocus = focus?.GetFocusedElement() as Control;
            Dispatcher.UIThread.Post(FocusSearch, DispatcherPriority.Loaded);
        }
        else
        {
            var back = _returnFocus;
            _returnFocus = null;
            var focused = focus?.GetFocusedElement() as Visual;
            if (back is null || (focused is not null && !this.IsVisualAncestorOf(focused) && !ReferenceEquals(focused, this))) return;
            Dispatcher.UIThread.Post(() => { if (back.IsEffectivelyVisible && TopLevel.GetTopLevel(back) is not null) back.Focus(NavigationMethod.Tab); }, DispatcherPriority.Loaded);
        }
    }

    /// <summary>Ce qui avait le clavier a l'ouverture (bouton « Choisir… », case d'un bloc) : il le retrouve a la fermeture.</summary>
    private Control? _returnFocus;

    /// <summary>Donne le clavier a la recherche (texte selectionne).</summary>
    public void FocusSearch()
    {
        if (!SearchBox.IsEffectivelyVisible) return;
        SearchBox.Focus(NavigationMethod.Tab);
        SearchBox.SelectAll();
    }

    /// <summary>Donne le clavier a la ligne active de l'arbre (a defaut a la liste).</summary>
    public void FocusActiveRow()
    {
        if (_vm?.Selected is { } row)
        {
            List.ScrollIntoView(row);
            if (List.ContainerFromItem(row) is { } container) { container.Focus(NavigationMethod.Directional); return; }
        }
        List.Focus(NavigationMethod.Directional);
    }

    private void OnKeyDownTunnel(object? sender, KeyEventArgs e)
    {
        if (_vm is null || e.KeyModifiers != KeyModifiers.None || e.Source is not Visual source) return;
        bool inSearch = source.FindAncestorOfType<TextBox>(includeSelf: true) == SearchBox;
        bool inList = source.FindAncestorOfType<ListBox>(includeSelf: true) == List;
        switch (e.Key)
        {
            case Key.Down when inSearch:
                // ↓ depuis la recherche : sur la ligne active (le premier resultat d'une recherche), a defaut la premiere ligne.
                if (_vm.Rows.Count == 0) return;
                if (_vm.Selected is null) _vm.MoveSelection(+1);
                FocusActiveRow();
                e.Handled = true;
                break;
            case Key.Up when inList && _vm.Selected is { } first && _vm.Rows.IndexOf(first) == 0:
                // ↑ sur la premiere ligne : retour a la recherche.
                FocusSearch();
                e.Handled = true;
                break;
            case Key.Right when inList:
                if (_vm.Right()) { FocusActiveRow(); e.Handled = true; }
                break;
            case Key.Left when inList:
                if (_vm.Left()) { FocusActiveRow(); e.Handled = true; }
                break;
            case Key.Enter when inSearch || inList:
                // La ligne qui a le clavier est la ligne active (un clic l'a choisie, ou les fleches).
                if (inList && source.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext is CategoryTreeRow focused) _vm.Selected = focused;
                _vm.Accept();
                e.Handled = true;
                break;
            case Key.Escape:
                if (_vm.Search.Length > 0) { _vm.Search = ""; FocusSearch(); }
                else if (_vm.IsOpen) _vm.Close();
                else return;
                e.Handled = true;
                break;
        }
    }

    private void OnListDoubleTapped(object? sender, TappedEventArgs e)
    {
        if (_vm is null || e.Source is not Visual source) return;
        if (source.FindAncestorOfType<Button>(includeSelf: true) is not null) return; // le chevron deplie, il ne prend pas
        if (source.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext is not CategoryTreeRow row) return;
        if (row.IsPickable) _vm.Pick(row);
        else _vm.SetExpanded(row, !row.IsExpanded);
        e.Handled = true;
    }
}
