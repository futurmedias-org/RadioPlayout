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
/// Ecran « Éditeur de cue » (lot 2) : l'editeur (<see cref="CueEditorViewModel"/> : marqueurs, onde zoomable,
/// curseur puis touche, annulation pas a pas, gain et fondu, pre-ecoute et son vumetre) dans un ecran pleine largeur. Ouvert depuis la
/// playlist (Ctrl+E, magasin des lignes) ou la mediatheque (magasin indexe par media) ; Fermer (Échap) revient a l'ecran d'origine, avec
/// confirmation si des marqueurs ne sont pas enregistres. La pre-ecoute s'arrete quand on quitte l'ecran. Preferences du poste : volet
/// « Avancé », onde normalisee.
/// </summary>
public sealed partial class CueEditorScreenViewModel : EditorScreenViewModel
{
    private readonly StationSession _session;
    private readonly IUiClock _clock;
    private readonly CueEditorSettings _settings;

    public CueEditorScreenViewModel(StationSession session, IUiClock clock, IDialogService dialogs, CueEditorSettings settings)
        : base("cue", "Éditeur de cue", "Icon.audio-waveform", dialogs, ShortcutScope.CueEditor)
    {
        _session = session;
        _clock = clock;
        _settings = settings;
        session.Sync.Changed += OnSync;
    }

    [ObservableProperty] private CueEditorViewModel? _editor;
    public override bool HasContent => Editor is not null;

    /// <summary>Volume de l'ecoute au casque dans cet editeur : ni le gain de l'element, ni ses marqueurs.</summary>
    public ListenVolumeViewModel? ListenVolume => _session.Listening?.Cue;

    /// <summary>Ligne de pied « curseur puis touche » : les lettres qui posent un marqueur au curseur.</summary>
    public string CursorThenKeyText => $"Placez le curseur (clic, ← → 0,1 s · {ShortcutCatalog.ModifierName(KeyModifiers.Shift)} 1 s · {ShortcutCatalog.CommandKeyName} 0,01 s), puis la touche du marqueur";

    /// <summary>
    /// Ouvre un element : <paramref name="store"/> = magasin des lignes de playlist ou des medias, <paramref name="mediaItemId"/> sa cle.
    /// Un autre element ouvert avec des marqueurs non enregistres demande confirmation ; faux si l'operateur garde l'edition en cours.
    /// </summary>
    public async Task<bool> OpenAsync(ICueStore store, long mediaItemId, string? returnKey = null, string? returnTitle = null)
    {
        if (Editor is { } current)
        {
            bool same = current.Item?.MediaItemId == mediaItemId
                && (ReferenceEquals(_store, store) || (_store is PlaylistLineCueStore open && store is PlaylistLineCueStore asked && ReferenceEquals(open.Line, asked.Line)));
            // Meme ligne rouverte (Ctrl+E de nouveau) : l'edition continue, mais la case « aussi dans la mediatheque » repart decochee.
            if (same) { SetReturn(returnKey, returnTitle); AlsoSaveToLibrary = false; return true; }
            if (!await ConfirmDiscardAsync(current)) return false;
            Release(current);
        }
        SetReturn(returnKey, returnTitle);
        _store = store;
        NotifyLine();
        var vm = new CueEditorViewModel(store, _session.Studio?.CueAudition ?? new NoAudition(), _clock)
        {
            ShowAdvanced = _settings.ShowAdvanced,
            WaveNormalized = _settings.WaveNormalized,
        };
        vm.PropertyChanged += OnEditorChanged;
        vm.CloseRequested += OnCloseRequested;
        Editor = vm;
        NotifyContent();
        await vm.LoadAsync(mediaItemId);
        return true;
    }

    private ICueStore? _store;

    // ------------------------------------------------------------------ reperes d'une ligne de la playlist (Ctrl+E depuis l'Antenne)

    private PlaylistLineCueStore? LineStore => _store as PlaylistLineCueStore;

    /// <summary>L'editeur montre les reperes d'une ligne de la playlist (et non la fiche de la mediatheque).</summary>
    public bool IsPlaylistLine => LineStore is not null;

    /// <summary>Bandeau de l'editeur : ce qu'enregistrer change.</summary>
    public string PlaylistLineText => LineStore is { } s
        ? $"Repères de la ligne de {TimeText.TimeOfDay(s.Line.PlayedAt ?? s.Line.ScheduledAt)} dans la playlist : enregistrer change ce que l'antenne jouera pour cette ligne."
        : "";

    /// <summary>La case « Enregistrer aussi dans la médiathèque » existe : la ligne vient d'un element de la mediatheque.</summary>
    public bool CanSaveToLibrary => LineStore?.CanSaveToLibrary == true;

    /// <summary>« Enregistrer aussi dans la médiathèque » : decochee a chaque ouverture ; cochee, la fiche de l'element change aussi.</summary>
    public bool AlsoSaveToLibrary
    {
        get => LineStore?.AlsoSaveToLibrary == true;
        set
        {
            if (LineStore is not { } s || s.AlsoSaveToLibrary == value) return;
            s.AlsoSaveToLibrary = value;
            OnPropertyChanged();
        }
    }

    private void NotifyLine()
    {
        OnPropertyChanged(nameof(IsPlaylistLine));
        OnPropertyChanged(nameof(PlaylistLineText));
        OnPropertyChanged(nameof(CanSaveToLibrary));
        OnPropertyChanged(nameof(AlsoSaveToLibrary));
    }

    private void OnEditorChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (sender is not CueEditorViewModel vm) return;
        switch (e.PropertyName)
        {
            case nameof(CueEditorViewModel.IsDirty):
                Badge = vm.IsDirty ? "●" : "";
                BadgeTone = "warning";
                break;
            case nameof(CueEditorViewModel.ShowAdvanced) when _settings.ShowAdvanced != vm.ShowAdvanced:
                _settings.ShowAdvanced = vm.ShowAdvanced;
                _settings.Save();
                break;
            case nameof(CueEditorViewModel.WaveNormalized) when _settings.WaveNormalized != vm.WaveNormalized:
                _settings.WaveNormalized = vm.WaveNormalized;
                _settings.Save();
                break;
        }
    }

    /// <summary>Échap, Fermer, Entrée apres l'enregistrement : le ViewModel demande la fermeture ; on confirme s'il reste des modifications.</summary>
    private void OnCloseRequested() => _ = CloseAsync();

    /// <summary>Ferme l'editeur (confirmation si des marqueurs ne sont pas enregistres) et revient a l'ecran d'origine. Vrai si ferme.</summary>
    [RelayCommand]
    public async Task<bool> CloseAsync()
    {
        if (Editor is not { } vm) { GoBack(); return true; }
        if (!await ConfirmDiscardAsync(vm)) return false;
        Release(vm);
        GoBack();
        return true;
    }

    private Task<bool> ConfirmDiscardAsync(CueEditorViewModel vm)
    {
        if (!vm.IsDirty) return Task.FromResult(true);
        return Dialogs.ConfirmAsync($"Fermer sans enregistrer les marqueurs de {TimeText.ItemQuoted(vm.Artist, vm.Title)} ?",
            $"Les marqueurs modifiés depuis le dernier enregistrement seront perdus. {ShortcutCatalog.Display("Return")} dans l'éditeur enregistre et ferme.",
            "Fermer sans enregistrer", ConfirmSeverity.Destructive, "Continuer l'édition");
    }

    private void Release(CueEditorViewModel vm)
    {
        vm.PropertyChanged -= OnEditorChanged;
        vm.CloseRequested -= OnCloseRequested;
        vm.StopAudition();
        vm.Dispose();
        if (ReferenceEquals(Editor, vm)) { Editor = null; _store = null; NotifyLine(); }
        Badge = "";
        NotifyContent();
    }

    // ------------------------------------------------------------------ change ailleurs (contrat 1.14)

    private bool _stale;

    /// <summary>
    /// La mediatheque a change ailleurs : les marqueurs de l'element ouvert sont relus (ecran affiche) ou le seront au retour sur l'ecran ;
    /// des marqueurs modifies ici ne sont jamais ecrases (bandeau de l'editeur).
    /// </summary>
    private void OnSync(IReadOnlySet<string> domains)
    {
        if (!domains.Overlaps(StationSync.Cues) || Editor is not { } vm) return;
        if (IsActive) _ = vm.OnExternalChangeAsync(); else _stale = true;
    }

    public override void OnActivated()
    {
        base.OnActivated();
        if (_stale && Editor is { } vm) { _stale = false; _ = vm.OnExternalChangeAsync(); }
    }

    /// <summary>« Recharger » du bandeau : la version du serveur remplace les marqueurs modifies ici, apres confirmation.</summary>
    [RelayCommand]
    private async Task ReloadExternal()
    {
        if (Editor is not { } vm) return;
        if (vm.IsDirty && !await Dialogs.ConfirmAsync($"Recharger les marqueurs de {TimeText.ItemQuoted(vm.Artist, vm.Title)} ?",
                "Ils ont été modifiés ailleurs ; vos marqueurs non enregistrés seront remplacés par la version du serveur.", "Recharger", ConfirmSeverity.Destructive, "Continuer l'édition"))
            return;
        await vm.ReloadFromServerAsync();
    }

    /// <summary>Quitter l'ecran (autre ecran du rail) : la pre-ecoute s'arrete, l'edition reste ouverte (le rail le signale par « ● »).</summary>
    public override void OnDeactivated()
    {
        Editor?.StopAudition();
        // La case « aussi dans la mediatheque » ne survit pas a un depart de l'ecran : decochee a chaque ouverture.
        AlsoSaveToLibrary = false;
    }

    public override bool HandleKey(KeyChord chord, bool inTextInput)
    {
        if (HandleCommonKey(chord)) return true;
        if (Editor is not { } vm)
        {
            if (EditorKeys.Is(chord, "Escape")) { GoBack(); return true; }
            return false;
        }
        // Champs de temps du tableau avance : la saisie garde ses touches (Entrée et Échap y sont traites par la vue).
        if (inTextInput) return false;
        return EditorKeys.Gesture(chord) is { } gesture && vm.HandleKey(gesture);
    }
}
