using System.Collections.Specialized;
using System.ComponentModel;
using Avalonia;
using Avalonia.Input;
using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Radio.Client.Presentation.Library;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Library;

/// <summary>
/// Fiche complete. Code-behind visuel seulement : l'onglet choisi est mis en evidence, le titre prend le focus a l'ouverture, et le champ
/// « + Ajouter une catégorie » dit au view model quand il a le focus (la liste des propositions s'ouvre ; un clic sur une proposition ne la ferme pas).
/// Quand l'arbre a cocher se reconstruit (une ligne apparait ou disparait), le focus clavier revient sur la meme case, ou sur la plus proche.
/// </summary>
public partial class MediaSheetView : UserControl
{
    private MediaDetailViewModel? _sheet;

    public MediaSheetView()
    {
        InitializeComponent();
        CategoryChoices.WritePaths(CategoryBox);
        SecondaryAddBox.GotFocus += (_, _) => { if (_sheet is not null) _sheet.IsSecondaryFieldFocused = true; };
        SecondaryAddBox.LostFocus += (_, _) => Dispatcher.UIThread.Post(() =>
        {
            // Un clic sur une proposition (bouton sans focus) ne doit pas fermer la liste avant d'etre recu.
            if (_sheet is not null && !SecondaryAddBox.IsFocused && !SuggestionPanel.IsPointerOver) _sheet.IsSecondaryFieldFocused = false;
        });
        SuggestionPanel.AddHandler(Button.ClickEvent, (_, _) => Dispatcher.UIThread.Post(() => SecondaryAddBox.Focus(), DispatcherPriority.Input), RoutingStrategies.Bubble, handledEventsToo: true);
        // Derniere case qui a eu le focus : retrouvee apres une reconstruction de l'arbre.
        AddHandler(GotFocusEvent, (_, e) =>
        {
            _checkHadFocus = e.Source is Visual v && (ReferenceEquals(v, CategoryCheckList) || v.GetVisualAncestors().Contains(CategoryCheckList));
            if (_checkHadFocus && e.Source is CheckBox { DataContext: SecondaryCategoryCheck row } && _sheet is { } sheet)
            {
                _focusedCheckId = row.Id;
                _focusedCheckIndex = sheet.CategoryChecks.IndexOf(row);
            }
        }, RoutingStrategies.Bubble, handledEventsToo: true);
        DataContextChanged += (_, _) =>
        {
            if (DataContext is MediaLibraryScreenViewModel vm) vm.PropertyChanged += OnScreenChanged;
            Rebind();
        };
    }

    private void OnScreenChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(MediaLibraryScreenViewModel.Sheet)) Rebind();
    }

    private void Rebind()
    {
        if (_sheet is not null) { _sheet.PropertyChanged -= OnSheetChanged; _sheet.CategoryChecks.CollectionChanged -= OnChecksChanged; }
        _sheet = (DataContext as MediaLibraryScreenViewModel)?.Sheet;
        _checkHadFocus = false;
        if (_sheet is not null)
        {
            _sheet.PropertyChanged += OnSheetChanged;
            _sheet.CategoryChecks.CollectionChanged += OnChecksChanged;
            _sheet.IsSecondaryFieldFocused = SecondaryAddBox.IsFocused;
            Dispatcher.UIThread.Post(() => { MarkSection(); if (_sheet?.CanEdit == true) TitleBox.Focus(); }, DispatcherPriority.Loaded);
        }
    }

    private bool _checkHadFocus;
    private int _focusedCheckId;
    private int _focusedCheckIndex;
    private bool _restorePosted;

    /// <summary>
    /// L'arbre a cocher se reconstruit (vidage puis ajouts) : si une case avait le focus et qu'il s'est perdu avec elle, il revient sur la case de
    /// la meme categorie, sinon sur la case la plus proche de l'ancienne place.
    /// </summary>
    private void OnChecksChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        if (e.Action != NotifyCollectionChangedAction.Reset || !_checkHadFocus || _restorePosted) return;
        _restorePosted = true;
        Dispatcher.UIThread.Post(() =>
        {
            _restorePosted = false;
            var focused = TopLevel.GetTopLevel(this)?.FocusManager?.GetFocusedElement();
            bool lost = focused is null or TopLevel || focused is Visual dv && dv.GetVisualRoot() is null
                || focused is Visual fv && fv.GetVisualAncestors().Contains(CategoryCheckList);
            if (!lost || _sheet is not { } sheet) return;
            var boxes = CategoryCheckList.GetVisualDescendants().OfType<CheckBox>().Where(b => b.IsEffectivelyVisible && b.DataContext is SecondaryCategoryCheck).ToList();
            var target = boxes.FirstOrDefault(b => ((SecondaryCategoryCheck)b.DataContext!).Id == _focusedCheckId)
                ?? boxes.OrderBy(b => Math.Abs(sheet.CategoryChecks.IndexOf((SecondaryCategoryCheck)b.DataContext!) - _focusedCheckIndex)).FirstOrDefault();
            if (target is not null && !target.IsFocused) target.Focus(NavigationMethod.Tab);
        }, DispatcherPriority.Loaded);
    }

    private void OnSheetChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(MediaDetailViewModel.SelectedSection)) MarkSection();
    }

    private void MarkSection()
    {
        if (_sheet is null) return;
        foreach (var b in this.GetVisualDescendants().OfType<Button>())
            if (b.Tag is MediaDetailSection s) b.Classes.Set("selected", s == _sheet.SelectedSection);
    }
}
