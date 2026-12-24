using System.IO;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Automation;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Poignees de l'editeur de mix. Les positions se donnent en ms du fichier precedent (axe de temps de la transition).</summary>
public enum MixHandle { Segue, PrevCueOut, PrevFadeEnd, NextCueIn, NextFadeEnd }

public sealed record MixHandleMove(MixHandle Handle, int TimelineMs);

/// <summary>
/// Éditeur de mix : la transition entre deux lignes consecutives de la playlist. Deux formes d'onde alignees sur le depart
/// du suivant, poignees (enchainement = depart du suivant, fin et fin de fondu du precedent, debut et fin de fondu d'entree du suivant),
/// ecoute de la transition seule sur le bus PFL, application a cette transition (les deux lignes, par defaut) ou enregistrement dans les
/// deux titres (toutes les diffusions futures, confirme). Sans framework d'interface. Refonte 2026-10 (lot D) : vocabulaire du glossaire (enchainement,
/// debut, fin), temps au format unique du cue et du mix (<see cref="CueTime"/>), unites ecrites. Vumetre de l'ecoute (<see cref="Meter"/>).
/// Jetable : la fenetre le libere a sa fermeture (ecoute arretee sans condition, horloge lachee).
/// </summary>
public sealed partial class MixEditorViewModel : ObservableObject, IDisposable
{
    private readonly ICueStore _store;
    private readonly IMixAudition _audition;
    private readonly IUiClock _clock;
    private readonly Func<long, CuePointsDto, Task<string?>> _applyLine;
    private bool _disposed;
    private const int PreviewLeadMs = 10_000;
    private const int DefaultWindowMs = 30_000;

    private MediaCueDto? _prevDto, _nextDto;
    private CuePointsDto _prevCues = new(0, null, null, null, null, null, null, 0);
    private CuePointsDto _nextCues = new(0, null, null, null, null, null, null, 0);
    private MixTransition? _original, _auto;

    public MixEditorViewModel(ICueStore store, IMixAudition audition, IUiClock clock, Func<long, CuePointsDto, Task<string?>> applyLine)
    {
        _store = store;
        _audition = audition;
        _clock = clock;
        _applyLine = applyLine;
        clock.Tick += OnTick;
    }

    /// <summary>Confirmation de l'enregistrement dans les titres ; posee par la fenetre quand la racine de composition ne l'a pas fournie (null = sans confirmation, tests).</summary>
    public IDialogService? Dialogs { get; set; }
    /// <summary>La fenetre doit se fermer (Entrée : appliquer et fermer).</summary>
    public event Action? CloseRequested;

    // ------------------------------------------------------------------ elements

    public long PreviousEntryId { get; private set; }
    public long NextEntryId { get; private set; }
    [ObservableProperty] private string _previousTitle = "";
    [ObservableProperty] private string _previousArtist = "";
    [ObservableProperty] private string _nextTitle = "";
    [ObservableProperty] private string _nextArtist = "";
    [ObservableProperty] private string _previousPath = "";
    [ObservableProperty] private string _nextPath = "";
    [ObservableProperty] private byte[]? _prevPeaks;
    [ObservableProperty] private int _prevMsPerColumn = 20;
    [ObservableProperty] private byte[]? _nextPeaks;
    [ObservableProperty] private int _nextMsPerColumn = 20;
    [ObservableProperty] private bool _isBusy;
    [ObservableProperty] private bool _isLoaded;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(FooterText))] private string _status = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(FooterIsError))] private bool _hasError;
    /// <summary>Le precedent est deja a l'antenne : seuls le segue et le fondu de sortie s'appliqueront a chaud.</summary>
    [ObservableProperty] private bool _previousIsOnAir;

    public bool CanAudition => _audition.IsAvailable && File.Exists(PreviousPath) && File.Exists(NextPath);

    // ------------------------------------------------------------------ transition

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(SegueMs), nameof(PrevCueInMs), nameof(PrevCueOutMs), nameof(PrevFadeOutMs), nameof(PrevFadeEndMs), nameof(PrevDurationMs),
        nameof(NextCueInMs), nameof(NextCueOutMs), nameof(NextFadeInMs), nameof(NextFadeEndMs), nameof(NextDurationMs),
        nameof(SegueText), nameof(SegueDetailText), nameof(PrevCueOutText), nameof(PrevFadeText), nameof(NextCueInText), nameof(NextFadeText), nameof(OverlapText), nameof(DescribeText),
        nameof(IsDirty), nameof(HasErrors), nameof(ErrorsText), nameof(SelectedHandleText), nameof(FooterText), nameof(FooterIsError))]
    [NotifyCanExecuteChangedFor(nameof(ApplyCommand), nameof(ApplyToMediaCommand), nameof(RevertCommand), nameof(ResetCommand), nameof(ApplyAndCloseCommand))]
    private MixTransition? _transition;

    public int SegueMs => Transition?.PrevSegueMs ?? 0;
    public int PrevCueInMs => Transition?.PrevCueInMs ?? 0;
    public int PrevCueOutMs => Transition?.PrevCueOutMs ?? 0;
    public int PrevFadeOutMs => Transition?.PrevFadeOutMs ?? 0;
    /// <summary>Fin du fondu de sortie sur l'axe (position fichier du precedent).</summary>
    public int PrevFadeEndMs => SegueMs + PrevFadeOutMs;
    public int PrevDurationMs => Transition?.PrevDurationMs ?? 0;
    public int NextCueInMs => Transition?.NextCueInMs ?? 0;
    public int? NextCueOutMs => Transition?.NextCueOutMs;
    public int NextFadeInMs => Transition?.NextFadeInMs ?? 0;
    /// <summary>Fin du fondu d'entree sur l'axe (le suivant demarre au segue).</summary>
    public int NextFadeEndMs => SegueMs + NextFadeInMs;
    public int NextDurationMs => Transition?.NextDurationMs ?? 0;

    /// <summary>Position de l'enchainement dans le precedent : « 3:02.00 » (le reste du precedent est dans <see cref="SegueDetailText"/>).</summary>
    public string SegueText => Fmt(SegueMs);
    /// <summary>« le précédent joue encore 2,7 s » : ce qui reste du precedent apres le depart du suivant.</summary>
    public string SegueDetailText => Transition is { } t ? $"le précédent joue encore {TimeText.Seconds(Math.Max(0, t.PrevCueOutMs - t.PrevSegueMs))}" : "";
    public string PrevCueOutText => Fmt(PrevCueOutMs);
    public string PrevFadeText => PrevFadeOutMs > 0 ? TimeText.Seconds(PrevFadeOutMs) : "aucun";
    public string NextCueInText => Fmt(NextCueInMs);
    public string NextFadeText => NextFadeInMs > 0 ? TimeText.Seconds(NextFadeInMs) : "aucun";
    /// <summary>Le resume, une fois : « Chevauchement 2,8 s » ou « Enchaînement sec ».</summary>
    public string OverlapText => Transition is { } t ? (t.OverlapMs > 0 ? $"Chevauchement {TimeText.Seconds(t.OverlapMs)}" : "Enchaînement sec") : "";
    /// <summary>Les fondus, sous le resume (sans le repeter) : « fondu de sortie 3 s · entrée sèche ».</summary>
    public string DescribeText => Transition is { } t
        ? (t.PrevFadeOutMs > 0 ? $"fondu de sortie {TimeText.Seconds(t.PrevFadeOutMs)}" : "sans fondu de sortie") + " · " + (t.NextFadeInMs > 0 ? $"fondu d'entrée {TimeText.Seconds(t.NextFadeInMs)}" : "entrée sèche")
        : "";
    public bool IsDirty => Transition is not null && _original is not null && Transition != _original;
    /// <summary>Messages bruts de <see cref="MixTransition.Validate"/> ; l'ecran lit <see cref="ErrorsText"/>, dans le vocabulaire du poste.</summary>
    public IReadOnlyList<string> Errors => Transition?.Validate() ?? Array.Empty<string>();
    public bool HasErrors => Errors.Count > 0;
    public string ErrorsText => string.Join(" ", Errors.Select(Say));

    /// <summary>Un message de <see cref="MixTransition.Validate"/> (contrat partage) dans le vocabulaire du poste : debut / fin plutot que cue-in / cue-out.</summary>
    public static string Say(string error) => error switch
    {
        "Le départ du suivant doit être entre le cue-in et le cue-out du précédent." => "L'enchaînement doit être entre le début et la fin du précédent.",
        "Le cue-out du précédent dépasse le fichier." => "La fin du précédent dépasse la fin de son fichier.",
        "Le cue-in du suivant doit précéder son cue-out." => "Le début du suivant doit précéder sa fin.",
        "Les fondus doivent être entre 0 et 30 s." => "Les fondus doivent durer de 0 à 30 s.",
        _ => error,
    };

    /// <summary>Statut du pied : les erreurs de la transition (badge ambre) tant qu'il y en a, sinon la derniere information.</summary>
    public string FooterText => HasErrors ? ErrorsText : Status;
    public bool FooterIsError => HasErrors || HasError;

    [ObservableProperty][NotifyPropertyChangedFor(nameof(SelectedHandleText))][NotifyCanExecuteChangedFor(nameof(NudgeCommand))] private MixHandle _selectedHandle = MixHandle.Segue;
    public string SelectedHandleText => HandleName(SelectedHandle);

    /// <summary>Nom d'une poignee, le meme que sur son bouton : « Enchaînement », « Fin du précédent », « Fondu de sortie »…</summary>
    public static string HandleName(MixHandle handle) => handle switch
    {
        MixHandle.Segue => "Enchaînement",
        MixHandle.PrevCueOut => "Fin du précédent",
        MixHandle.PrevFadeEnd => "Fondu de sortie",
        MixHandle.NextCueIn => "Début du suivant",
        _ => "Fondu d'entrée",
    };

    // Fenetre visible sur l'axe (ms du fichier precedent) et tetes de lecture
    [ObservableProperty] private int _viewStartMs;
    [ObservableProperty] private int _viewLengthMs = 2 * DefaultWindowMs;
    [ObservableProperty] private int? _prevPlayheadMs;
    [ObservableProperty] private int? _nextPlayheadMs;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(PlayTransitionCommand), nameof(StopCommand))] private bool _isPlaying;

    /// <summary>Leve apres une application reussie (la fenetre peut se fermer ou rester ouverte).</summary>
    public event Action? Applied;

    /// <summary>Vumetre de l'ecoute : les deux players additionnes, tels qu'au casque.</summary>
    public AuditionMeterViewModel Meter { get; } = new();

    // ------------------------------------------------------------------ chargement

    /// <summary>Charge la transition entre deux lignes : marqueurs de ligne s'ils sont connus, sinon marqueurs effectifs du media.</summary>
    public async Task OpenAsync(PlaylistItemViewModel previous, PlaylistItemViewModel next)
    {
        IsBusy = true;
        try
        {
            PreviousEntryId = previous.Id; NextEntryId = next.Id;
            PreviousTitle = previous.Title; PreviousArtist = previous.Artist;
            NextTitle = next.Title; NextArtist = next.Artist;
            PreviousIsOnAir = previous.Status == ItemStatus.Playing;
            _prevDto = await SafeGet(previous.MediaItemId ?? previous.Id);
            _nextDto = await SafeGet(next.MediaItemId ?? next.Id);
            int prevDur = _prevDto?.DurationMs ?? (int)previous.Duration.TotalMilliseconds;
            int nextDur = _nextDto?.DurationMs ?? (int)next.Duration.TotalMilliseconds;
            _prevCues = previous.Cues ?? _prevDto?.Effective ?? Fallback(prevDur, previous);
            _nextCues = next.Cues ?? _nextDto?.Effective ?? Fallback(nextDur, next);
            PreviousPath = _prevDto?.FilePath ?? previous.FilePath;
            NextPath = _nextDto?.FilePath ?? next.FilePath;
            PrevPeaks = _prevDto?.Waveform?.Peaks; PrevMsPerColumn = _prevDto?.Waveform?.MsPerColumn ?? 20;
            NextPeaks = _nextDto?.Waveform?.Peaks; NextMsPerColumn = _nextDto?.Waveform?.MsPerColumn ?? 20;
            _original = MixTransition.From(_prevCues, prevDur, _prevCues.FadeOutMs ?? 3000, _nextCues, nextDur);
            _auto = _prevDto is not null && _nextDto is not null
                ? MixTransition.From(_prevDto.Effective, prevDur, _prevDto.Effective.FadeOutMs ?? 3000, _nextDto.Effective, nextDur)
                : _original;
            Transition = _original;
            ZoomTransition();
            IsLoaded = true;
            SetStatus(CanAudition ? "" : "Écoute impossible : fichiers absents ici", false);
            OnPropertyChanged(nameof(CanAudition));
        }
        finally { IsBusy = false; }
    }

    private async Task<MediaCueDto?> SafeGet(long mediaId)
    {
        try { return await _store.GetAsync(mediaId); }
        catch (Exception ex) { SetStatus("Marqueurs indisponibles : " + ex.Message, true); return null; }
    }

    private static CuePointsDto Fallback(int durationMs, PlaylistItemViewModel item)
        => new(0, durationMs, item.Intro > TimeSpan.Zero ? (int)item.Intro.TotalMilliseconds : null, null, Math.Max(0, durationMs - 3000), null, 3000, 0);

    // ------------------------------------------------------------------ edition

    [RelayCommand] private void SelectHandle(MixHandle handle) => SelectedHandle = handle;

    /// <summary>Position actuelle de la poignee sur l'axe (ms du fichier precedent).</summary>
    public int HandleTimelineMs(MixHandle handle) => handle switch
    {
        MixHandle.Segue => SegueMs,
        MixHandle.PrevCueOut => PrevCueOutMs,
        MixHandle.PrevFadeEnd => PrevFadeEndMs,
        MixHandle.NextCueIn => SegueMs,
        _ => NextFadeEndMs,
    };

    /// <summary>Deplace une poignee a une position de l'axe. Le cue-in du suivant se regle en ms de son propre fichier (voir NudgeNextCueIn).</summary>
    public void MoveHandle(MixHandle handle, int timelineMs)
    {
        if (Transition is not { } t) return;
        Transition = handle switch
        {
            MixHandle.Segue => t.WithSegue(timelineMs),
            MixHandle.PrevCueOut => t.WithPrevCueOut(timelineMs),
            MixHandle.PrevFadeEnd => t.WithPrevFadeEnd(timelineMs),
            MixHandle.NextCueIn => t.WithNextCueIn(t.NextCueInMs + (t.PrevSegueMs - timelineMs)), // tirer la forme d'onde vers la gauche = cue-in plus tard
            _ => t.WithNextFadeEnd(t.NextCueInMs + (timelineMs - t.PrevSegueMs)),
        };
        SelectedHandle = handle;
    }

    [RelayCommand] private void MoveHandleTo(MixHandleMove m) => MoveHandle(m.Handle, m.TimelineMs);

    private bool CanNudge() => Transition is not null;

    /// <summary>±10 / ±100 / ±1000 ms sur la poignee selectionnee (fleches ; Ctrl fin ; Maj large).</summary>
    [RelayCommand(CanExecute = nameof(CanNudge))]
    private void Nudge(int deltaMs)
    {
        if (Transition is not { } t) return;
        Transition = SelectedHandle switch
        {
            MixHandle.Segue => t.Shift(deltaMs),
            MixHandle.PrevCueOut => t.WithPrevCueOut(t.PrevCueOutMs + deltaMs),
            MixHandle.PrevFadeEnd => t.WithPrevFadeOut(t.PrevFadeOutMs + deltaMs),
            MixHandle.NextCueIn => t.WithNextCueIn(t.NextCueInMs + deltaMs),
            _ => t.WithNextFadeIn(t.NextFadeInMs + deltaMs),
        };
    }

    /// <summary>Le suivant demarre a la tete de lecture du precedent (pendant l'ecoute : « c'est ici que je veux le départ »).</summary>
    [RelayCommand]
    private void SegueAtPlayhead() { if (PrevPlayheadMs is { } p && Transition is { } t) Transition = t.WithSegue(p); }

    private bool CanReset() => Transition is not null && _auto is not null && Transition != _auto;
    /// <summary>Retour aux valeurs des deux titres (analyse et marqueurs manuels des medias).</summary>
    [RelayCommand(CanExecute = nameof(CanReset))]
    private void Reset() { if (_auto is not null) { Transition = _auto; SetStatus("Valeurs enregistrées dans les deux titres", false); } }

    private bool CanRevert() => IsDirty;
    [RelayCommand(CanExecute = nameof(CanRevert))]
    private void Revert() { if (_original is not null) Transition = _original; }

    // ------------------------------------------------------------------ ecoute

    private bool CanPlay() => !IsPlaying && Transition is not null;

    /// <summary>Ecoute la transition : 10 s avant le depart du suivant, puis 15 s du suivant, enchaines comme a l'antenne.</summary>
    [RelayCommand(CanExecute = nameof(CanPlay))]
    private void PlayTransition() => Audition(PreviewLeadMs);

    /// <summary>
    /// « ▶ Depuis l'enchaînement » (Maj+P) : l'ecoute part exactement du point de mix. Le precedent reprend a l'enchainement avec
    /// son fondu de sortie et le suivant demarre aussitot, comme a l'antenne a cet instant ; une ecoute en cours repart de ce point.
    /// </summary>
    [RelayCommand]
    private void PlayFromSegue()
    {
        if (IsPlaying) StopAudition();
        Audition(0);
    }

    private void Audition(int leadMs)
    {
        if (Transition is not { } t) return;
        if (!CanAudition) { SetStatus("Écoute impossible : fichiers absents ici", true); return; }
        _audition.PlayTransition(new MixAuditionRequest(PreviousPath, t.PreviewStartMs(leadMs), t.PrevCueOutMs, t.PrevSegueMs, t.PrevFadeOutMs, _prevCues.GainDb,
            NextPath, t.NextCueInMs, t.NextCueOutMs, t.NextFadeInMs, _nextCues.GainDb));
        IsPlaying = true;
        SetStatus("", false);
    }

    private bool CanStop() => IsPlaying;
    [RelayCommand(CanExecute = nameof(CanStop))]
    private void Stop() => StopAudition();

    /// <summary>
    /// Arrete l'ecoute sans condition, que l'editeur la croie en cours ou non : bouton, Espace, et toutes les fermetures (Échap, Fermer,
    /// Entrée, croix, sortie du poste). La commande Stop n'est executable qu'en lecture : la fermeture passait par elle et ne coupait donc
    /// rien des que l'editeur s'etait cru a l'arret, alors que le suivant jouait encore. L'auditionneur est idempotent.
    /// </summary>
    public void StopAudition()
    {
        _audition.Stop();
        IsPlaying = false;
        PrevPlayheadMs = null;
        NextPlayheadMs = null;
    }

    [RelayCommand] private void TogglePlay() { if (IsPlaying) StopAudition(); else PlayTransition(); }

    private void OnTick(TimeSpan delta, DateTime now)
    {
        if (_disposed) return;
        // Fin constatee (limite apres le depart du suivant, fin du suivant) : l'auditionneur est arrete lui aussi, l'ecran ne montre
        // jamais « arrete » pendant que quelque chose sonne encore.
        if (IsPlaying && !_audition.IsPlaying) StopAudition();
        if (!IsPlaying)
        {
            if (!Meter.IsSilent) Meter.Update((0f, 0f), delta); // les barres retombent
            return;
        }
        Meter.Update(_audition.Peak, delta);
        PrevPlayheadMs = _audition.PreviousPositionMs;
        int? next = _audition.NextPositionMs;
        NextPlayheadMs = next is { } n && Transition is { } t ? t.PrevSegueMs + (n - t.NextCueInMs) : null;
        int? head = NextPlayheadMs ?? PrevPlayheadMs;
        if (head is { } h && h > ViewStartMs + ViewLengthMs) ViewStartMs = h - ViewLengthMs / 4;
    }

    // ------------------------------------------------------------------ application

    private bool CanApply() => Transition is not null && !HasErrors && IsDirty && !IsBusy;

    /// <summary>Applique la transition aux deux lignes de playlist (pas aux titres).</summary>
    [RelayCommand(CanExecute = nameof(CanApply))]
    private async Task Apply()
    {
        if (Transition is not { } t) return;
        IsBusy = true;
        try
        {
            string? err = await _applyLine(PreviousEntryId, t.ApplyToPrevious(_prevCues));
            err ??= await _applyLine(NextEntryId, t.ApplyToNext(_nextCues));
            if (err is not null) { SetStatus("Refusé : " + err, true); return; }
            _prevCues = t.ApplyToPrevious(_prevCues); _nextCues = t.ApplyToNext(_nextCues);
            _original = t;
            OnPropertyChanged(nameof(IsDirty));
            RevertCommand.NotifyCanExecuteChanged(); ApplyCommand.NotifyCanExecuteChanged();
            SetStatus(PreviousIsOnAir ? "Transition appliquée à chaud (enchaînement et fondu du précédent)" : "Transition appliquée aux deux lignes de la playlist", false);
            Applied?.Invoke();
        }
        finally { IsBusy = false; }
    }

    private bool CanApplyAndClose() => Transition is not null && !HasErrors && !IsBusy;

    /// <summary>Entrée : applique la transition s'il y a quelque chose a appliquer, puis ferme ; reste ouvert si l'application est refusee.</summary>
    [RelayCommand(CanExecute = nameof(CanApplyAndClose))]
    private async Task ApplyAndClose()
    {
        if (IsDirty)
        {
            await Apply();
            if (IsDirty) return;
        }
        StopAudition();
        CloseRequested?.Invoke();
    }

    private bool CanApplyToMedia() => Transition is not null && !HasErrors && _prevDto is not null && _nextDto is not null && !IsBusy;

    /// <summary>
    /// « Enregistrer dans les deux titres… » : ecrit aussi les marqueurs manuels des deux titres (precedent : fin, enchainement, fondu de
    /// sortie ; suivant : debut, fondu d'entree), donc pour toutes les diffusions futures ; confirme d'abord.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanApplyToMedia))]
    private async Task ApplyToMedia()
    {
        if (Transition is not { } t || _prevDto is null || _nextDto is null) return;
        if (Dialogs is { } dlg && !await dlg.ConfirmAsync($"Enregistrer cette transition dans {TimeText.ItemQuoted(PreviousArtist, PreviousTitle)} et {TimeText.ItemQuoted(NextArtist, NextTitle)} ?",
                "Les marqueurs des deux titres changent pour toutes leurs prochaines diffusions (heures générées ensuite comprises), pas seulement pour ces deux lignes de la playlist.",
                "Enregistrer dans les deux titres", ConfirmSeverity.Normal, "Annuler")) return;
        IsBusy = true;
        try
        {
            var prevManual = _prevDto.Manual with { CueOutMs = t.PrevCueOutMs, SegueMs = t.PrevSegueMs, FadeOutMs = t.PrevFadeOutMs };
            var nextManual = _nextDto.Manual with { CueInMs = t.NextCueInMs, FadeInMs = t.NextFadeInMs > 0 ? t.NextFadeInMs : null };
            _prevDto = await _store.SaveAsync(_prevDto.MediaItemId, prevManual);
            _nextDto = await _store.SaveAsync(_nextDto.MediaItemId, nextManual);
            string? err = await _applyLine(PreviousEntryId, t.ApplyToPrevious(_prevCues));
            err ??= await _applyLine(NextEntryId, t.ApplyToNext(_nextCues));
            _prevCues = t.ApplyToPrevious(_prevCues); _nextCues = t.ApplyToNext(_nextCues);
            _original = t;
            _auto = MixTransition.From(_prevDto.Effective, t.PrevDurationMs, _prevDto.Effective.FadeOutMs ?? 3000, _nextDto.Effective, t.NextDurationMs);
            OnPropertyChanged(nameof(IsDirty));
            RevertCommand.NotifyCanExecuteChanged(); ApplyCommand.NotifyCanExecuteChanged(); ResetCommand.NotifyCanExecuteChanged();
            SetStatus(err is null ? "Marqueurs enregistrés dans les deux titres et appliqués aux deux lignes" : "Titres enregistrés ; lignes de la playlist : " + err, err is not null);
            Applied?.Invoke();
        }
        catch (Exception ex) { SetStatus("Échec : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    // ------------------------------------------------------------------ zoom

    public void Zoom(double factor, int anchorMs)
    {
        int newLength = (int)Math.Clamp(ViewLengthMs / factor, 4000, 600_000);
        double rel = ViewLengthMs == 0 ? 0.5 : Math.Clamp((anchorMs - ViewStartMs) / (double)ViewLengthMs, 0, 1);
        ViewLengthMs = newLength;
        ViewStartMs = (int)(anchorMs - rel * newLength);
    }

    public void Scroll(int deltaMs) => ViewStartMs += deltaMs;

    [RelayCommand] private void ZoomIn() => Zoom(2, SegueMs);
    [RelayCommand] private void ZoomOut() => Zoom(0.5, SegueMs);
    /// <summary>Fenetre par defaut : 30 s de chaque cote du depart du suivant.</summary>
    [RelayCommand] private void ZoomTransition() { ViewLengthMs = 2 * DefaultWindowMs; ViewStartMs = SegueMs - DefaultWindowMs; }
    [RelayCommand] private void ZoomAt(ZoomRequest z) => Zoom(z.Factor, z.AnchorMs);
    [RelayCommand] private void ScrollBy(int ms) => Scroll(ms);

    private void SetStatus(string text, bool error) { Status = text; HasError = error; }

    /// <summary>Fermeture de la fenetre : ecoute arretee sans condition, horloge lachee (plus aucun tic sur un editeur ferme). Idempotent.</summary>
    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _clock.Tick -= OnTick;
        StopAudition();
    }

    /// <summary>Le format unique du cue et du mix (<see cref="CueTime.Format"/>) : « 3:02.00 ».</summary>
    public static string Fmt(int ms) => CueTime.Format(ms);
}
