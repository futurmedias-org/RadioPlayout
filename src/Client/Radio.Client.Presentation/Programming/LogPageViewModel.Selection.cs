using System.ComponentModel;

namespace Radio.Client.Presentation.Programming;

// Selection de plusieurs lignes du LOG : chaque rangee dit si elle fait partie de la selection.
public sealed partial class LogLineRow
{
    private bool _isMarked;
    /// <summary>Ligne de la selection quand plusieurs lignes sont choisies (Ctrl+clic, Maj+clic, Maj+↑/↓, Ctrl+A) : fond marque et coche ecrite.</summary>
    public bool IsMarked { get => _isMarked; set { if (_isMarked == value) return; _isMarked = value; PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(IsMarked))); } }
}

public sealed partial class LogPageViewModel
{
    /// <summary>Marque les rangees des lignes choisies (seulement quand il y en a plusieurs : une ligne seule garde la selection ordinaire).</summary>
    private void SyncMarks()
    {
        bool multi = Log.HasMultiSelection;
        foreach (var row in Rows.OfType<LogLineRow>()) row.IsMarked = multi && Log.IsMarked(row.Entry);
        OnPropertyChanged(nameof(SelectedLineText));
    }
}
