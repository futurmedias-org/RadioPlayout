using System.ComponentModel;
using CommunityToolkit.Mvvm.ComponentModel;
using Radio.Automation;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Editors;

/// <summary>
/// Ecran « Voice track » (lot 2), dans ses deux modes :
/// <list type="bullet">
/// <item>entre deux elements (<see cref="VoiceTrackViewModel"/>, ADR-0014) : deroule guide a la barre d'espace (DÉPART, PARLER, LANCER, STOP,
/// ÉCOUTER, VALIDER), ligne de temps a trois pistes, vumetre du micro, calage de la voix et du depart de B, reecoute, validation ;</item>
/// <item>pendant un element (<see cref="VoiceOverViewModel"/>, complement ADR-0014 du 2026-10-01) : l'onde de l'element et la piste de la
/// voix, profondeur, descente et remontee de la baisse, gain de la voix, import d'un WAV, retrait d'une voix posee.</item>
/// </list>
/// Les sessions viennent des outils du poste (<see cref="StationStudio"/> : micro reel, ou session de demonstration). Une prise a la fois :
/// une nouvelle demande ramene l'ecran sur la prise en cours. Le rail ecrit « REC » pendant la prise, « ● » quand une prise attend sa validation.
/// </summary>
public sealed partial class VoiceTrackScreenViewModel : EditorScreenViewModel
{
    private readonly StationSession _session;
    private readonly IUiClock _clock;
    private readonly Abstractions.IFilePickerService? _files;

    public VoiceTrackScreenViewModel(StationSession session, IUiClock clock, IDialogService dialogs, Abstractions.IFilePickerService? files = null)
        : base("voicetrack", "Voice track", "Icon.mic", dialogs, ShortcutScope.VoiceTrack)
    {
        _session = session;
        _clock = clock;
        _files = files;
    }

    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsBetween), nameof(KeysOfMode))] private VoiceTrackViewModel? _track;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsOver), nameof(KeysOfMode))] private VoiceOverViewModel? _over;
    [ObservableProperty] private bool _isOpening;
    /// <summary>La session ouverte est simulee (aucun micro utilisable) : l'ecran l'ecrit en permanence.</summary>
    [ObservableProperty] private bool _isSimulated;

    public bool IsBetween => Track is not null;
    public bool IsOver => Over is not null;
    public override bool HasContent => Track is not null || Over is not null;
    /// <summary>Touches du mode ouvert (aide F1) : voice track entre deux elements, ou pendant un element.</summary>
    public IReadOnlyList<KeyUse> KeysOfMode => IsOver ? ShortcutCatalog.UsesIn(ShortcutScope.VoiceOver) : Keys;
    public string SimulatedText => "PRISE SIMULÉE : aucun micro sur ce poste (démonstration) ; le déroulé, la ligne de temps et la validation sont réels.";

    /// <summary>Une prise est en cours ou attend : une nouvelle demande ne l'ecrase pas.</summary>
    public bool IsBusyWithTake => (Track is { IsClosed: false } t && (t.IsRecording || t.IsPreviewing || t.IsDone)) || (Over is { IsClosed: false } o && (o.IsRecording || o.IsPreviewing || (o.IsDone && o.Plan?.Overlay.MediaItemId is null)));

    // ------------------------------------------------------------------ ouverture

    /// <summary>
    /// Voice track entre <paramref name="previous"/> et <paramref name="next"/> (l'un des deux peut manquer : apres A seul, avant B seul).
    /// Faux si une prise est deja en cours (l'ecran la montre) ou si les elements n'ont pas pu etre prepares (la raison est ecrite).
    /// </summary>
    public async Task<bool> OpenBetweenAsync(PlaylistItemViewModel? previous, PlaylistItemViewModel? next, string? returnKey = null, string? returnTitle = null)
    {
        if (previous is null && next is null) return false;
        if (IsBusyWithTake || IsOpening) return false;
        LeaveSlotMode();
        IsOpening = true;
        try
        {
            SetReturn(returnKey, returnTitle);
            var p = previous is null ? default : await ToEntryAsync(previous);
            var n = next is null ? default : await ToEntryAsync(next);
            Release();
            var studio = _session.Studio;
            var vm = new VoiceTrackViewModel((a, b) => studio is null ? new DemoVoiceTrackSession(a, b) : studio.VoiceTrackSession(a, b), _session.VoiceTracks, _clock, Dialogs, _session.StationId);
            vm.Committed += (anchorId, plan) => _session.Main.InsertVoiceTrack(anchorId, vm.NextEntryId, plan);
            vm.CloseRequested += OnCloseRequested;
            vm.PropertyChanged += OnTakeChanged;
            vm.Open(p.Entry, n.Entry, _session.Main.VoiceTrackAnchorId(previous, next), next?.Id, p.Wave, n.Wave);
            IsSimulated = studio?.LastSessionSimulated ?? true;
            Track = vm;
            NotifyContent();
            return true;
        }
        catch (Exception ex)
        {
            _session.Main.LastInfo = "Voice track impossible : " + ex.Message;
            return false;
        }
        finally { IsOpening = false; }
    }

    /// <summary>Voix posee pendant <paramref name="host"/> (ou modification de la voix deja posee).</summary>
    public async Task<bool> OpenOverAsync(PlaylistItemViewModel host, string? returnKey = null, string? returnTitle = null)
    {
        if (IsBusyWithTake || IsOpening) return false;
        LeaveSlotMode();
        IsOpening = true;
        try
        {
            SetReturn(returnKey, returnTitle);
            var h = await ToEntryAsync(host);
            var existing = host.Overlay;
            WaveformDto? voiceWave = null;
            if (existing is not null) (existing, voiceWave) = await LocalizeVoiceAsync(existing);
            Release();
            var studio = _session.Studio;
            var vm = new VoiceOverViewModel(e => studio is null ? new DemoVoiceOverSession(e) : studio.VoiceOverSession(e), _clock, Dialogs);
            var main = _session.Main;
            var store = _session.VoiceTracks;
            int stationId = _session.StationId;
            (string Source, VoiceOverlayDto Committed)? uploaded = null;
            vm.CommitHandler = async plan =>
            {
                var overlay = plan.Overlay;
                string local = overlay.FilePath;
                if (overlay.MediaItemId is null)
                {
                    if (uploaded is not { } up || up.Source != overlay.FilePath) uploaded = up = (overlay.FilePath, await store.CommitOverlayAsync(stationId, overlay));
                    overlay = overlay with { MediaItemId = up.Committed.MediaItemId, FilePath = up.Committed.FilePath };
                }
                if (await main.ApplyLineOverlayAsync(host.Id, overlay, local) is { } refusal) throw new InvalidOperationException(refusal);
                return $"Voix posée pendant {host.ItemQuoted} : {VoiceOverlayText.Badge(overlay)}.";
            };
            if (existing is not null)
                vm.RemoveHandler = async () =>
                {
                    if (await main.ApplyLineOverlayAsync(host.Id, null) is { } refusal) throw new InvalidOperationException(refusal);
                    return $"Voix retirée de {host.ItemQuoted}.";
                };
            vm.CloseRequested += OnCloseRequested;
            vm.PropertyChanged += OnTakeChanged;
            if (_files is { } files) vm.PickWavAsync = () => files.PickFileAsync("Importer un fichier WAV (voix déjà montée)", new[] { "*.wav" });
            vm.Open(h.Entry, h.Wave, existing, voiceWave);
            IsSimulated = studio?.LastSessionSimulated ?? true;
            Over = vm;
            NotifyContent();
            return true;
        }
        catch (Exception ex)
        {
            _session.Main.LastInfo = "Voice track impossible : " + ex.Message;
            return false;
        }
        finally { IsOpening = false; }
    }

    /// <summary>
    /// Voice track dans une heure planifiee (Programmation › LOG, complement ADR-0014 du 2026-10-01) : avant ou apres une ligne (voice track
    /// sur la ligne seule), ou pendant (voix posee). La validation depose le fichier et modifie l'heure par le magasin de log ;
    /// <paramref name="applied"/> recoit l'heure modifiee et la phrase de statut ; <paramref name="failed"/> le motif si rien ne s'ouvre.
    /// Faux si une prise est deja en cours (l'ecran la montre) ou en cas d'echec.
    /// </summary>
    public async Task<bool> OpenLogAsync(LogVoiceTrackRequest request, Action<LogHourDto, string> applied, Action<string>? failed = null,
        string? returnKey = null, string? returnTitle = null)
    {
        if (IsBusyWithTake || IsOpening) return false;
        LeaveSlotMode();
        IsOpening = true;
        try
        {
            var factory = LogFactory();
            if (request.Placement == LogVoicePlacement.Over)
            {
                var over = await factory.CreateVoiceOverAsync(request, applied);
                Release();
                SetReturn(returnKey, returnTitle);
                over.CloseRequested += OnCloseRequested;
                over.PropertyChanged += OnTakeChanged;
                if (_files is { } files) over.PickWavAsync = () => files.PickFileAsync("Importer un fichier WAV (voix déjà montée)", new[] { "*.wav" });
                IsSimulated = _session.Studio?.LastSessionSimulated ?? true;
                Over = over;
            }
            else
            {
                var track = await factory.CreateVoiceTrackAsync(request, applied);
                Release();
                SetReturn(returnKey, returnTitle);
                track.CloseRequested += OnCloseRequested;
                track.PropertyChanged += OnTakeChanged;
                IsSimulated = _session.Studio?.LastSessionSimulated ?? true;
                Track = track;
            }
            NotifyContent();
            return true;
        }
        catch (Exception ex)
        {
            failed?.Invoke(ex.Message);
            return false;
        }
        finally { IsOpening = false; }
    }

    // ------------------------------------------------------------------ emplacements prevus par l'horloge (contrat 1.13) et suite de voix

    /// <summary>Ce que la voix ouverte remplit : « Emplacement de 15:19 · « VT après l'ouverture » · 0:20 prévues » ; vide hors emplacement.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasSlot))] private string _slotText = "";
    public bool HasSlot => SlotText.Length > 0;
    /// <summary>Suite de voix en cours (Programmation › VOICE TRACK, « Enregistrer la suite ») ; null hors suite.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasChain), nameof(ChainText))] private Programming.VoiceTrackChain? _chain;
    public bool HasChain => Chain is not null;
    /// <summary>« Suite : 3 / 12 · 10 voix restantes ».</summary>
    public string ChainText => Chain is { } c ? $"Suite : {c.PositionText} · {c.RemainingText}" : "";

    private Programming.VoiceSlotRecording? _recording;
    private bool _committed;
    private enum CloseIntent { None, Skip, Stop }
    private CloseIntent _intent;

    /// <summary>
    /// Voix d'un emplacement prevu par l'horloge (Programmation › VOICE TRACK ou LOG) : une voix, ou la suite (la premiere voix a faire, puis la
    /// suivante apres chaque validation, avec la barre « 3 / 12 », passer et arreter). A et B viennent du contexte de la liste des voix ;
    /// sur un emplacement deja rempli, c'est reenregistrer. Faux si une prise est deja en cours ou si rien ne s'ouvre (motif a <c>Failed</c>).
    /// </summary>
    public async Task<bool> OpenSlotAsync(Programming.VoiceSlotRecording recording, string? returnKey = null, string? returnTitle = null)
    {
        if (IsBusyWithTake || IsOpening) return false;
        if (recording.Chain is null && recording.Item is null) return false;
        SetReturn(returnKey, returnTitle);
        EndChain(null);
        _recording = recording;
        try
        {
            if (recording.Chain is { } chain)
            {
                Chain = chain;
                chain.PropertyChanged += OnChainChanged;
                if (!await OpenNextInChainAsync())
                {
                    EndChain("Aucune voix à enregistrer dans la suite : elles sont déjà faites, ou leurs heures sont verrouillées.");
                    return false;
                }
            }
            else
            {
                IsOpening = true;
                try { await OpenSlotItemAsync(recording.Item!, recording.HourLabel); }
                finally { IsOpening = false; }
            }
            NotifyContent();
            return true;
        }
        catch (Exception ex)
        {
            recording.Failed?.Invoke(ex.Message);
            EndChain(null);
            _recording = null;
            return false;
        }
    }

    private async Task OpenSlotItemAsync(VoiceTrackScheduleItemDto item, string hourLabel)
    {
        var track = await LogFactory().CreateSlotVoiceTrackAsync(item, hourLabel, (hour, message) =>
        {
            _committed = true;
            _recording?.Applied(hour, message);
        });
        Release();
        track.CloseRequested += OnCloseRequested;
        track.PropertyChanged += OnTakeChanged;
        IsSimulated = _session.Studio?.LastSessionSimulated ?? true;
        Track = track;
        _committed = false;
        _intent = CloseIntent.None;
        SlotText = SlotCaption(item, hourLabel);
        UpdateBadge();
        NotifyContent();
    }

    /// <summary>« Emplacement de 15:19 · « VT après l'ouverture » · 0:20 prévues » (« Reprise de … » sur un emplacement deja rempli).</summary>
    public static string SlotCaption(VoiceTrackScheduleItemDto item, string hourLabel)
    {
        string at = TimeText.HourMinute(TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(item.ScheduledAtUtc, DateTimeKind.Utc), TimeZoneInfo.Local));
        string label = item.Label is { Length: > 0 } l ? $" · « {l} »" : "";
        string planned = item.NominalMs is { } n ? $" · {TimeText.Duration(n)} prévues" : "";
        return (item.State == VoiceTrackScheduleState.Recorded ? "Reprise de l'emplacement de " : "Emplacement de ") + at + label + planned + (hourLabel.Length > 0 ? $" (heure {hourLabel})" : "");
    }

    /// <summary>La prochaine voix de la suite encore a faire (relue au serveur) ; faux en fin de suite. Une voix qui ne s'ouvre pas est passee.</summary>
    private async Task<bool> OpenNextInChainAsync()
    {
        if (Chain is not { } chain) return false;
        IsOpening = true;
        try
        {
            while (await chain.ResolveCurrentAsync() is { } item)
            {
                try
                {
                    await OpenSlotItemAsync(item, HourLabel(item));
                    return true;
                }
                catch (Exception ex)
                {
                    _recording?.Failed?.Invoke($"voix de {SlotCaption(item, "")} passée : {ex.Message}");
                    chain.Skip();
                }
            }
            return false;
        }
        finally { IsOpening = false; }
    }

    private static string HourLabel(VoiceTrackScheduleItemDto item)
        => TimeText.HourMinute(TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(item.HourStartUtc, DateTimeKind.Utc), TimeZoneInfo.Local));

    /// <summary>Apres une validation (ou « Passer ») dans une suite : la voix suivante s'ouvre ; en fin de suite, le bilan et le retour.</summary>
    private async Task ContinueChainAsync()
    {
        Release();
        bool next;
        try { next = await OpenNextInChainAsync(); }
        catch (Exception ex)
        {
            _recording?.Failed?.Invoke(ex.Message);
            next = false;
        }
        if (next) return;
        EndChain(null);
        GoBack();
    }

    private bool CanSkipInChain() => Chain is { IsFinished: false } && !IsOpening;

    /// <summary>« Passer » : la voix proposee reste a enregistrer (confirmation si une prise serait perdue), la suivante s'ouvre.</summary>
    [CommunityToolkit.Mvvm.Input.RelayCommand(CanExecute = nameof(CanSkipInChain))]
    private async Task SkipInChain() => await CloseTakeAsync(CloseIntent.Skip);

    private bool CanStopChain() => Chain is not null;

    /// <summary>« Arrêter la suite » : la prise en cours est abandonnee (confirmation si elle serait perdue), retour a la Programmation.</summary>
    [CommunityToolkit.Mvvm.Input.RelayCommand(CanExecute = nameof(CanStopChain))]
    private async Task StopChain() => await CloseTakeAsync(CloseIntent.Stop);

    /// <summary>Ferme la prise ouverte avec cette intention ; la question de l'abandon n'est posee que si une prise serait perdue.</summary>
    private async Task CloseTakeAsync(CloseIntent intent)
    {
        if (Track is not { IsClosed: false } t)
        {
            if (intent == CloseIntent.Skip && Chain is { } c) { c.Skip(); await ContinueChainAsync(); }
            else { EndChain(null); GoBack(); }
            return;
        }
        _intent = intent;
        if (t.CancelQuestion() is not null)
        {
            await t.AbandonCommand.ExecuteAsync(null);
            if (!t.IsClosed) _intent = CloseIntent.None; // la prise est gardee
            return;
        }
        if (t.CancelCommand.CanExecute(null)) t.CancelCommand.Execute(null); // rien a perdre : fermeture directe
    }

    /// <summary>Fin de la suite (terminee, arretee ou abandonnee) : le bilan part a l'appelant, l'ecran redevient un voice track ordinaire.</summary>
    private void EndChain(string? summary)
    {
        if (Chain is { } chain)
        {
            chain.PropertyChanged -= OnChainChanged;
            summary ??= chain.IsFinished ? $"Suite terminée : {chain.SummaryText}." : $"Suite arrêtée : {chain.SummaryText}.";
            Chain = null;
            _recording?.Finished?.Invoke(summary);
        }
        else if (summary is not null) _recording?.Finished?.Invoke(summary);
        SlotText = "";
        UpdateBadge();
        SkipInChainCommand.NotifyCanExecuteChanged();
        StopChainCommand.NotifyCanExecuteChanged();
    }

    /// <summary>Un autre voice track s'ouvre (antenne, voix libre du LOG) : la suite en cours s'arrete, l'emplacement n'est plus vise.</summary>
    private void LeaveSlotMode()
    {
        EndChain(null);
        _recording = null;
    }

    private void OnChainChanged(object? sender, PropertyChangedEventArgs e)
    {
        OnPropertyChanged(nameof(ChainText));
        UpdateBadge();
        SkipInChainCommand.NotifyCanExecuteChanged();
    }

    /// <summary>Fabrique du voice track dans une heure planifiee : sessions des outils du poste, magasins de la station, lignes rendues lisibles.</summary>
    private Programming.LogVoiceTrackFactory LogFactory()
    {
        var studio = _session.Studio;
        return new Programming.LogVoiceTrackFactory(_session.StationId, _session.Log, _session.VoiceTracks, _clock, Dialogs,
            (a, b) => studio is null ? new DemoVoiceTrackSession(a, b) : studio.VoiceTrackSession(a, b),
            e => studio is null ? new DemoVoiceOverSession(e) : studio.VoiceOverSession(e),
            LogLineToEntryAsync, LocalizeVoiceAsync, contextToEntry: ContextToEntryAsync);
    }

    /// <summary>Ligne d'une heure planifiee : marqueurs de la ligne (ce qui jouera), fichier rendu lisible sur ce poste et onde par le magasin de cues.</summary>
    private async Task<(PlaylistEntry Entry, WaveformDto? Wave)> LogLineToEntryAsync(LogEntryDto line)
    {
        MediaCueDto? cue = null;
        if (line.MediaItemId is { } id) { try { cue = await _session.MediaCues.GetAsync(id); } catch (Exception) { } }
        string file = cue?.FilePath is { Length: > 0 } local ? local : line.FilePath;
        var entry = new PlaylistEntry
        {
            Id = line.Id,
            MediaItemId = line.MediaItemId,
            Kind = line.Kind,
            Title = line.Title,
            Artist = line.Artist,
            FilePath = file,
            DurationMs = line.DurationMs,
            Cues = line.Cues,
            FadeOutMs = line.Cues.FadeOutMs ?? 3000,
        };
        return (entry, cue?.Waveform);
    }

    /// <summary>
    /// Precedent ou suivant d'un emplacement voice track (contrat 1.13) : les marqueurs du contexte (pour le precedent d'un emplacement rempli,
    /// ceux d'avant la prise), le fichier rendu lisible sur ce poste et l'onde par le magasin de cues.
    /// </summary>
    private async Task<(PlaylistEntry Entry, WaveformDto? Wave)> ContextToEntryAsync(VoiceTrackContextDto c)
    {
        MediaCueDto? cue = null;
        if (c.MediaItemId is { } id) { try { cue = await _session.MediaCues.GetAsync(id); } catch (Exception) { } }
        var entry = new PlaylistEntry
        {
            Id = c.LogEntryId,
            MediaItemId = c.MediaItemId,
            Kind = c.Kind,
            Title = c.Title,
            Artist = c.Artist,
            FilePath = cue?.FilePath ?? "",
            DurationMs = c.DurationMs,
            Cues = c.Cues,
            FadeOutMs = c.Cues.FadeOutMs ?? 3000,
        };
        return (entry, cue?.Waveform);
    }

    /// <summary>
    /// Ligne de playlist → element du voice tracking : marqueurs et onde du magasin de cues (jamais d'attente bloquante : en telecommande
    /// le fichier se rapatrie d'abord), fichier lisible sur ce poste, marqueurs de repli tires de la ligne (meme regle que l'ancien client Windows).
    /// </summary>
    private async Task<(PlaylistEntry Entry, WaveformDto? Wave)> ToEntryAsync(PlaylistItemViewModel item)
    {
        long mediaId = item.MediaItemId ?? item.Id;
        MediaCueDto? cue = null;
        try { cue = await _session.Cues.GetAsync(mediaId); } catch (Exception) { }
        string file = cue?.FilePath is { Length: > 0 } c ? c : item.FilePath ?? "";
        int duration = (int)item.Duration.TotalMilliseconds;
        var cuePoints = item.Cues ?? cue?.Effective ?? new CuePointsDto(0, duration, item.Intro > TimeSpan.Zero ? (int)item.Intro.TotalMilliseconds : null,
            item.Outro > TimeSpan.Zero ? duration - (int)item.Outro.TotalMilliseconds : null, duration - 3000, null, null, 0);
        var entry = new PlaylistEntry
        {
            Id = item.Id,
            MediaItemId = item.MediaItemId,
            Kind = KindOf(item.Type),
            Title = item.Title,
            Artist = item.Artist,
            FilePath = file,
            DurationMs = duration,
            Cues = cuePoints,
            FadeOutMs = cuePoints.FadeOutMs ?? 3000,
        };
        return (entry, cue?.Waveform);
    }

    private async Task<(VoiceOverlayDto Overlay, WaveformDto? Wave)> LocalizeVoiceAsync(VoiceOverlayDto overlay)
    {
        if (overlay.MediaItemId is not { } id) return (overlay, null);
        MediaCueDto? cue = null;
        try { cue = await _session.MediaCues.GetAsync(id); } catch (Exception) { }
        return (cue?.FilePath is { Length: > 0 } local ? overlay with { FilePath = local } : overlay, cue?.Waveform);
    }

    private static ItemKind KindOf(ItemType t) => t switch
    {
        ItemType.Jingle => ItemKind.Jingle,
        ItemType.Ad => ItemKind.Ad,
        ItemType.News => ItemKind.News,
        ItemType.Voicetrack => ItemKind.Voicetrack,
        ItemType.Bed => ItemKind.Bed,
        ItemType.Hook => ItemKind.Hook,
        ItemType.Stream => ItemKind.Stream,
        ItemType.Command => ItemKind.Command,
        _ => ItemKind.Music,
    };

    // ------------------------------------------------------------------ etat, fermeture

    private void OnTakeChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is not (nameof(VoiceTrackViewModel.State) or nameof(VoiceTrackViewModel.Plan) or nameof(VoiceTrackViewModel.IsClosed))) return;
        UpdateBadge();
        OnPropertyChanged(nameof(IsBusyWithTake));
    }

    /// <summary>Badge du rail : « REC » pendant la prise, « ● » quand une prise attend sa validation, sinon dans une suite le nombre de voix restantes.</summary>
    private void UpdateBadge()
    {
        bool recording = Track?.IsRecording == true || Over?.IsRecording == true;
        bool waiting = (Track is { IsDone: true, IsClosed: false } t && t.Plan is not null) || (Over is { IsDone: true, IsClosed: false } o && o.Plan?.Overlay.MediaItemId is null);
        Badge = recording ? "REC" : waiting ? "●" : Chain is { Remaining: > 0 } c ? c.Remaining.ToString(System.Globalization.CultureInfo.InvariantCulture) : "";
        BadgeTone = recording ? "onair" : "warning";
    }

    /// <summary>
    /// Le ViewModel a fini (valide, retire ou abandonne) : l'ecran se vide et revient a l'ecran d'origine. Dans une suite, apres une validation
    /// ou « Passer », la voix suivante s'ouvre ; un abandon (Échap) ou « Arrêter la suite » l'arrete.
    /// </summary>
    private void OnCloseRequested()
    {
        if (Chain is { } chain && (_committed || _intent == CloseIntent.Skip))
        {
            if (_committed) chain.MarkRecorded(); else chain.Skip();
            _committed = false;
            _intent = CloseIntent.None;
            _ = ContinueChainAsync();
            return;
        }
        Release();
        EndChain(null);
        _recording = null;
        GoBack();
    }

    private void Release()
    {
        if (Track is { } t) { t.CloseRequested -= OnCloseRequested; t.PropertyChanged -= OnTakeChanged; if (!t.IsClosed && t.CancelCommand.CanExecute(null) && !t.IsRecording && !t.IsDone) t.CancelCommand.Execute(null); }
        if (Over is { } o) { o.CloseRequested -= OnCloseRequested; o.PropertyChanged -= OnTakeChanged; if (!o.IsClosed && o.CancelCommand.CanExecute(null) && !o.IsRecording && !o.IsDone) o.CancelCommand.Execute(null); }
        Track = null;
        Over = null;
        Badge = "";
        IsSimulated = false;
        NotifyContent();
        OnPropertyChanged(nameof(IsBusyWithTake));
    }

    // ------------------------------------------------------------------ clavier (portees VoiceTrack et VoiceOver)

    public override bool HandleKey(KeyChord chord, bool inTextInput)
    {
        if (HandleCommonKey(chord)) return true;
        if (!HasContent)
        {
            if (EditorKeys.Is(chord, "Escape")) { GoBack(); return true; }
            return false;
        }
        if (inTextInput) return false;
        bool Run(System.Windows.Input.ICommand c, object? p = null) { if (c.CanExecute(p)) c.Execute(p); return true; }
        string? g = EditorKeys.Gesture(chord);
        bool f12 = EditorKeys.Is(chord, "F12");
        if (Track is { } t)
        {
            if (EditorKeys.NudgeMs(chord, VoiceTrackViewModel.NudgeStepMs) is { } d) return Run(t.NudgeSelectedCommand, d);
            if (f12) return Run(t.StopCommand);
            switch (g)
            {
                case "Space": return Run(t.AdvanceCommand);
                case "P": return Run(t.StartPreviewCommand);
                case "M": return Run(t.StartRecordingCommand);
                case "Back": return Run(t.RetakeCommand);
                case "Ctrl+S": return Run(t.CommitCommand);
                case "Escape": return Run(t.AbandonCommand);
                case "1": t.SelectHandleCommand.Execute(VoiceTrackHandle.Voice); return true;
                case "2": t.SelectHandleCommand.Execute(VoiceTrackHandle.Next); return true;
            }
            return false;
        }
        if (Over is { } o)
        {
            if (EditorKeys.NudgeMs(chord, VoiceOverViewModel.NudgeStepMs) is { } d) return Run(o.NudgeCommand, d);
            if (f12) return Run(o.StopCommand);
            switch (g)
            {
                case "Space": return Run(o.AdvanceCommand);
                case "P": return Run(o.ListenCommand);
                case "M": return Run(o.TalkCommand);
                case "Back": return Run(o.RetakeCommand);
                case "Ctrl+I": return Run(o.ImportFileCommand);
                case "Ctrl+S": return Run(o.CommitCommand);
                case "Escape": return Run(o.AbandonCommand);
            }
        }
        return false;
    }
}
