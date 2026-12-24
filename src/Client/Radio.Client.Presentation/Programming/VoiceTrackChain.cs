using CommunityToolkit.Mvvm.ComponentModel;
using Radio.Contracts;

namespace Radio.Client.Presentation.Programming;

/// <summary>
/// Suite de voix a enregistrer (Programmation › VOICE TRACK, « Enregistrer la suite », Ctrl+Entrée) : les emplacements encore vides et
/// modifiables de la periode, dans l'ordre de passage. L'ecran Voice track les propose l'un apres l'autre ; chaque voix est relue au serveur
/// juste avant sa prise (le precedent d'un emplacement peut avoir change : deux emplacements qui se suivent se calent l'un sur l'autre), et
/// une voix deja enregistree ailleurs, ou une heure chargee entre-temps, est passee d'elle-meme.
/// </summary>
public sealed partial class VoiceTrackChain : ObservableObject
{
    private readonly IReadOnlyList<(long Id, DateOnly Day)> _items;
    private readonly Func<long, DateOnly, Task<VoiceTrackScheduleItemDto?>> _resolve;

    /// <param name="items">Emplacements a enregistrer (ligne de log, jour local de la station), dans l'ordre de passage.</param>
    /// <param name="resolve">Relecture d'un emplacement au serveur juste avant sa prise ; null = plus a enregistrer (rempli, heure verrouillee).</param>
    public VoiceTrackChain(IReadOnlyList<(long Id, DateOnly Day)> items, Func<long, DateOnly, Task<VoiceTrackScheduleItemDto?>> resolve)
    {
        _items = items;
        _resolve = resolve;
    }

    public int Count => _items.Count;
    /// <summary>Rang de la voix proposee (0 = la premiere).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(PositionText), nameof(Remaining), nameof(RemainingText), nameof(IsFinished))] private int _index;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SummaryText))] private int _recorded;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SummaryText))] private int _skipped;
    /// <summary>La voix proposee, telle que relue au serveur.</summary>
    [ObservableProperty] private VoiceTrackScheduleItemDto? _current;

    /// <summary>« 3 / 12 ».</summary>
    public string PositionText => $"{Math.Min(Index + 1, Count)} / {Count}";
    /// <summary>Voix encore a faire, celle proposee comprise.</summary>
    public int Remaining => Math.Max(0, Count - Index);
    public string RemainingText => Remaining <= 1 ? (Remaining == 1 ? "dernière voix de la suite" : "suite terminée") : $"{Remaining} voix restantes";
    public bool IsFinished => Index >= Count;
    /// <summary>« 11 voix enregistrées, 1 passée ».</summary>
    public string SummaryText => (Recorded == 1 ? "1 voix enregistrée" : $"{Recorded} voix enregistrées") + (Skipped > 0 ? (Skipped == 1 ? ", 1 passée" : $", {Skipped} passées") : "");

    /// <summary>
    /// La prochaine voix encore a enregistrer, a partir du rang courant (celles qui ne le sont plus sont passees d'elles-memes) ; null en fin de
    /// suite. Une erreur de lecture remonte a l'appelant.
    /// </summary>
    public async Task<VoiceTrackScheduleItemDto?> ResolveCurrentAsync()
    {
        while (Index < Count)
        {
            var (id, day) = _items[Index];
            var item = await _resolve(id, day);
            if (item is { Kind: VoiceTrackScheduleKind.Slot, State: VoiceTrackScheduleState.ToRecord, Editable: true })
            {
                Current = item;
                return item;
            }
            Index++;
        }
        Current = null;
        return null;
    }

    /// <summary>La voix proposee vient d'etre enregistree : la suite passe a la suivante.</summary>
    public void MarkRecorded()
    {
        Recorded++;
        Index++;
    }

    /// <summary>« Passer » : la voix proposee reste a enregistrer, la suite passe a la suivante.</summary>
    public void Skip()
    {
        Skipped++;
        Index++;
    }
}
