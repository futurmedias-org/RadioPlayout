using System.ComponentModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Presentation.Editors;

/// <summary>
/// Ecran « Éditeur de mix » (lot 2) : la transition entre deux lignes consecutives de la playlist (<see cref="MixEditorViewModel"/> partage
/// avec l'ancien client Windows : deux ondes sur un axe commun, cinq poignees, calage fin, resume du chevauchement, ecoute de la transition sur le bus
/// PFL avec arret automatique 15 s apres le depart du suivant, vumetre, application a la playlist ou aux deux titres). Touches du catalogue
/// (portee MixEditor) : Espace ecoute / arrete, P ecoute, 1 a 5 choisissent la poignee, ← → la calent (Maj ×10, Ctrl ÷10), S pose
/// l'enchainement a la tete de lecture, Entrée applique et ferme, Ctrl+S applique, Ctrl+Z revient a l'origine, + − 0 le zoom, Échap ferme.
/// </summary>
public sealed partial class MixEditorScreenViewModel : EditorScreenViewModel
{
    private readonly StationSession _session;
    private readonly IUiClock _clock;

    public MixEditorScreenViewModel(StationSession session, IUiClock clock, IDialogService dialogs)
        : base("mix", "Éditeur de mix", "Icon.blend", dialogs, ShortcutScope.MixEditor)
    {
        _session = session;
        _clock = clock;
    }

    [ObservableProperty] private MixEditorViewModel? _editor;
    public override bool HasContent => Editor is not null;

    /// <summary>Volume de l'ecoute au casque dans cet editeur : ni la transition, ni le gain des titres.</summary>
    public ListenVolumeViewModel? ListenVolume => _session.Listening?.Mix;

    /// <summary>Les cinq poignees, dans l'ordre des touches 1 a 5 (boutons de l'ecran).</summary>
    public IReadOnlyList<MixHandleOption> Handles { get; } = new[]
    {
        new MixHandleOption(MixHandle.Segue, "1"), new MixHandleOption(MixHandle.PrevCueOut, "2"), new MixHandleOption(MixHandle.PrevFadeEnd, "3"),
        new MixHandleOption(MixHandle.NextCueIn, "4"), new MixHandleOption(MixHandle.NextFadeEnd, "5"),
    };

    /// <summary>Ouvre la transition entre <paramref name="previous"/> et <paramref name="next"/> ; faux si l'operateur garde la transition en cours.</summary>
    public async Task<bool> OpenAsync(PlaylistItemViewModel previous, PlaylistItemViewModel next, string? returnKey = null, string? returnTitle = null)
    {
        if (Editor is { } current)
        {
            if (current.PreviousEntryId == previous.Id && current.NextEntryId == next.Id) { SetReturn(returnKey, returnTitle); return true; }
            if (!await ConfirmDiscardAsync(current)) return false;
            Release(current);
        }
        SetReturn(returnKey, returnTitle);
        var vm = new MixEditorViewModel(_session.Cues, _session.Studio?.MixAudition() ?? new NoMixAudition(), _clock, _session.Main.ApplyLineCuesAsync) { Dialogs = Dialogs };
        vm.PropertyChanged += OnEditorChanged;
        vm.CloseRequested += OnCloseRequested;
        Editor = vm;
        foreach (var h in Handles) h.Attach(vm);
        NotifyContent();
        await vm.OpenAsync(previous, next);
        vm.NudgeCommand.NotifyCanExecuteChanged(); // la transition vient d'arriver : les boutons de calage se reveillent
        foreach (var h in Handles) h.Refresh();
        return true;
    }

    private void OnEditorChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (sender is not MixEditorViewModel vm) return;
        if (e.PropertyName is nameof(MixEditorViewModel.Transition) or nameof(MixEditorViewModel.IsDirty))
        {
            Badge = vm.IsDirty ? "●" : "";
            BadgeTone = "warning";
        }
        if (e.PropertyName is nameof(MixEditorViewModel.Transition) or nameof(MixEditorViewModel.SelectedHandle))
            foreach (var h in Handles) h.Refresh();
    }

    private void OnCloseRequested() => _ = CloseAsync();

    /// <summary>Ferme (confirmation si la transition n'est pas appliquee) et revient a l'ecran d'origine. Vrai si ferme.</summary>
    [RelayCommand]
    public async Task<bool> CloseAsync()
    {
        if (Editor is not { } vm) { GoBack(); return true; }
        if (!await ConfirmDiscardAsync(vm)) return false;
        Release(vm);
        GoBack();
        return true;
    }

    private Task<bool> ConfirmDiscardAsync(MixEditorViewModel vm)
    {
        if (!vm.IsDirty) return Task.FromResult(true);
        return Dialogs.ConfirmAsync("Fermer sans appliquer la transition ?",
            $"Les réglages entre {TimeText.ItemQuoted(vm.PreviousArtist, vm.PreviousTitle)} et {TimeText.ItemQuoted(vm.NextArtist, vm.NextTitle)} seront perdus ; la playlist garde la transition d'origine.",
            "Fermer sans appliquer", ConfirmSeverity.Destructive, "Continuer l'édition");
    }

    private void Release(MixEditorViewModel vm)
    {
        vm.PropertyChanged -= OnEditorChanged;
        vm.CloseRequested -= OnCloseRequested;
        // Sans condition : l'ecoute s'arrete meme si l'editeur se croyait a l'arret (le suivant pouvait encore jouer).
        vm.StopAudition();
        vm.Dispose();
        if (ReferenceEquals(Editor, vm)) Editor = null;
        Badge = "";
        NotifyContent();
    }

    public override void OnDeactivated() => Editor?.StopAudition();

    public override bool HandleKey(KeyChord chord, bool inTextInput)
    {
        if (HandleCommonKey(chord)) return true;
        if (Editor is not { } vm)
        {
            if (EditorKeys.Is(chord, "Escape")) { GoBack(); return true; }
            return false;
        }
        if (inTextInput) return false;
        bool Run(System.Windows.Input.ICommand c, object? p = null) { if (c.CanExecute(p)) c.Execute(p); return true; }
        if (EditorKeys.NudgeMs(chord) is { } delta) return Run(vm.NudgeCommand, delta);
        switch (EditorKeys.Gesture(chord))
        {
            case "Space": return Run(vm.TogglePlayCommand);
            case "P": return Run(vm.PlayTransitionCommand);
            case "Shift+P": return Run(vm.PlayFromSegueCommand);
            case "S": return Run(vm.SegueAtPlayheadCommand);
            case "Return": return Run(vm.ApplyAndCloseCommand);
            case "Ctrl+S": return Run(vm.ApplyCommand);
            case "Ctrl+Z": return Run(vm.RevertCommand);
            case "+": return Run(vm.ZoomInCommand);
            case "-": return Run(vm.ZoomOutCommand);
            case "0": return Run(vm.ZoomTransitionCommand);
            case "Escape": _ = CloseAsync(); return true;
            case "1": vm.SelectHandleCommand.Execute(MixHandle.Segue); return true;
            case "2": vm.SelectHandleCommand.Execute(MixHandle.PrevCueOut); return true;
            case "3": vm.SelectHandleCommand.Execute(MixHandle.PrevFadeEnd); return true;
            case "4": vm.SelectHandleCommand.Execute(MixHandle.NextCueIn); return true;
            case "5": vm.SelectHandleCommand.Execute(MixHandle.NextFadeEnd); return true;
        }
        return false;
    }
}

/// <summary>Une poignee de l'editeur de mix sur son bouton : touche, nom, valeur ecrite, choisie ou non.</summary>
public sealed partial class MixHandleOption : ObservableObject
{
    private MixEditorViewModel? _vm;

    public MixHandleOption(MixHandle handle, string key)
    {
        Handle = handle;
        Key = key;
        Label = MixEditorViewModel.HandleName(handle);
    }

    public MixHandle Handle { get; }
    public string Key { get; }
    public string Label { get; }
    [ObservableProperty] private string _valueText = "";
    [ObservableProperty] private bool _isSelected;

    /// <summary>Lui appartient (cinq boutons, un ViewModel) : la valeur se relit a chaque changement de transition.</summary>
    internal void Attach(MixEditorViewModel vm) { _vm = vm; Refresh(); }

    internal void Refresh()
    {
        if (_vm is null) return;
        IsSelected = _vm.SelectedHandle == Handle;
        ValueText = Handle switch
        {
            MixHandle.Segue => _vm.SegueText,
            MixHandle.PrevCueOut => _vm.PrevCueOutText,
            MixHandle.PrevFadeEnd => _vm.PrevFadeText,
            MixHandle.NextCueIn => _vm.NextCueInText,
            _ => _vm.NextFadeText,
        };
    }

    [RelayCommand] private void Select() => _vm?.SelectHandleCommand.Execute(Handle);
}

/// <summary>Ecoute indisponible (poste sans audio) : l'editeur le dit et reste utilisable pour caler.</summary>
internal sealed class NoMixAudition : IMixAudition
{
    public bool IsAvailable => false;
    public bool IsPlaying => false;
    public int? PreviousPositionMs => null;
    public int? NextPositionMs => null;
    public (float Left, float Right) Peak => (0f, 0f);
    public void PlayTransition(MixAuditionRequest request) { }
    public void Stop() { }
}
