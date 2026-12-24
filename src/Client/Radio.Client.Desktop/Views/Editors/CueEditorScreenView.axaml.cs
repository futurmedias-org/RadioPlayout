using System.ComponentModel;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Radio.Client.Presentation.Editors;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Editors;

/// <summary>
/// Ecran Éditeur de cue. Code-behind visuel seulement : l'onde prend le focus a l'ouverture (les touches vont a l'editeur), clic sur un
/// marqueur = le choisir (double-clic = y amener le curseur), champs de temps du tableau avance (Entrée valide, Échap remet la valeur, la
/// sortie du champ valide), segment de fondu enfonce selon la valeur. Toute decision est dans CueEditorViewModel.
/// </summary>
public partial class CueEditorScreenView : UserControl
{
    private CueEditorScreenViewModel? _screen;
    private CueEditorViewModel? _editor;

    public CueEditorScreenView() => InitializeComponent();

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        Classes.Set("compact", e.NewSize.Width < 1400);
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_screen is not null) _screen.PropertyChanged -= OnScreenChanged;
        _screen = DataContext as CueEditorScreenViewModel;
        if (_screen is not null) _screen.PropertyChanged += OnScreenChanged;
        Rebind();
    }

    private void OnScreenChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(CueEditorScreenViewModel.Editor)) Rebind();
    }

    private void Rebind()
    {
        if (_editor is not null) _editor.PropertyChanged -= OnEditorChanged;
        _editor = _screen?.Editor;
        if (_editor is null) return;
        _editor.PropertyChanged += OnEditorChanged;
        Dispatcher.UIThread.Post(() => { Wave.Focus(); MarkFade(); }, DispatcherPriority.Loaded);
    }

    private void OnEditorChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(CueEditorViewModel.FadeOutMs)) MarkFade();
    }

    /// <summary>Le segment du fondu de sortie qui correspond a la valeur est enfonce (la valeur hors segments est ecrite a cote).</summary>
    private void MarkFade()
    {
        int fade = _editor?.FadeOutMs ?? 0;
        foreach (var b in FadeChoices.GetVisualDescendants().OfType<Button>())
            if (b.Tag is int ms) b.Classes.Set("selected", ms == fade);
    }

    private void OnMarkerTapped(object? sender, TappedEventArgs e)
    {
        if ((e.Source as Avalonia.Visual)?.FindAncestorOfType<Button>() is not null) return;
        if (sender is Control { DataContext: MarkerRowViewModel row }) row.SelectCommand.Execute(null);
        Wave.Focus();
    }

    private void OnMarkerDoubleTapped(object? sender, TappedEventArgs e)
    {
        if ((e.Source as Avalonia.Visual)?.FindAncestorOfType<Button>() is not null) return;
        if (sender is Control { DataContext: MarkerRowViewModel row }) row.GoToCommand.Execute(null);
    }

    private void OnTimeBoxGotFocus(object? sender, GotFocusEventArgs e)
    {
        if (sender is not TextBox box) return;
        box.SelectAll();
        (box.DataContext as MarkerRowViewModel)?.SelectCommand.Execute(null);
    }

    private void OnTimeBoxLostFocus(object? sender, RoutedEventArgs e)
    {
        if (sender is TextBox { DataContext: MarkerRowViewModel row }) row.CommitEdit();
    }

    private void OnTimeBoxKeyDown(object? sender, KeyEventArgs e)
    {
        if (sender is not TextBox { DataContext: MarkerRowViewModel row }) return;
        if (e.Key == Key.Enter) { row.CommitEdit(); Wave.Focus(); e.Handled = true; }
        else if (e.Key == Key.Escape) { row.CancelEdit(); Wave.Focus(); e.Handled = true; }
    }
}

/// <summary>Un segment du fondu de sortie : sa duree et son libelle (« 0 », « 1 s »…).</summary>
public sealed record FadeChoice(int Ms, string Label);

/// <summary>Pas et choix fixes des boutons de l'editeur de cue.</summary>
public static class CueSteps
{
    public static readonly double GainUp = 0.5;
    public static readonly double GainDown = -0.5;
    public static readonly IReadOnlyList<FadeChoice> FadeChoices = CueEditorViewModel.FadeOutSegments.Select(ms => new FadeChoice(ms, ms == 0 ? "aucun" : $"{ms / 1000} s")).ToList();
}
