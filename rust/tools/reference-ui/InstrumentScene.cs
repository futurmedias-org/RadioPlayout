using System.Collections;
using System.Globalization;
using System.Reflection;
using System.Windows.Input;
using Avalonia.Controls;
using Avalonia.LogicalTree;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Desktop.Controls;
using Radio.Client.Presentation.ViewModels;

namespace Radio.ReferenceUi;

/// <summary>
/// Tient lieu de ViewModel aux instruments d'une scene, reconnus a <c>Tag="instrument"</c>. Un geste <c>set Wave.CueInMs 5000</c> pose une propriete de l'element « Wave »
/// (ou de son modele, pour une ligne de temps du voice track) ; ses commandes changent ce qu'elles designent, et le TextBlock « Journal » en garde la trace, avec le curseur.
/// </summary>
internal sealed class InstrumentScene
{
    private readonly Control _root;
    private readonly TextBlock? _journal;
    private readonly List<string> _lines = new();

    public InstrumentScene(Control root)
    {
        (_root, _journal) = (root, root.FindControl<TextBlock>("Journal"));
        foreach (var instrument in root.GetLogicalDescendants().OfType<Control>().Where(c => c.Tag as string == "instrument"))
        {
            if (instrument is VoiceTrackTimeline track && instrument.Name != "Vide") track.Model = new VoiceTrackTimelineModel();
            if (instrument is VoiceOverTimeline over && instrument.Name != "Vide") over.Model = new VoiceOverTimelineModel();
            foreach (var command in instrument.GetType().GetProperties().Where(p => p.PropertyType == typeof(ICommand)))
                command.SetValue(instrument, new RelayCommand<object?>(parameter => Execute(instrument, command.Name[..^"Command".Length], parameter)));
        }
    }

    /// <summary><c>Wave.CueInMs 5000</c> : <c>null</c> n'est rien, <c>onde 3000 7</c> des pics, <c>segments ...</c> et <c>lignes ...</c> des listes.</summary>
    public void Set(string text)
    {
        string[] parts = text.Split(' ', 2);
        string[] path = parts[0].Split('.');
        var target = _root.FindControl<Control>(path[0])!;
        Assign(target, path[1], property => Parse(property.PropertyType, parts[1]));
        Write(target);
    }

    private static void Assign(Control target, string name, Func<PropertyInfo, object?> value)
    {
        object holder = Model(target) ?? target;
        var property = holder.GetType().GetProperty(name)!;
        property.SetValue(holder, value(property));
    }

    private static object? Model(Control target) => target.GetType().GetProperty("Model")?.GetValue(target);

    private static int Read(Control target, string name)
    {
        object holder = Model(target) ?? target;
        return holder.GetType().GetProperty(name)!.GetValue(holder) as int? ?? 0;
    }

    private static object? Parse(Type type, string text)
    {
        type = Nullable.GetUnderlyingType(type) ?? type;
        string[] words = text.Split(' ');
        if (text == "null") return null;
        if (words[0] == "onde") return Enumerable.Range(0, int.Parse(words[1])).Select(i => Peak(i, int.Parse(words[2]))).ToArray();
        if (words[0] == "silences") return Enumerable.Range(0, int.Parse(words[1])).Select(i => (byte)(i / int.Parse(words[2]) % 2)).ToArray();
        if (words[0] == "lignes") return words[1..];
        if (words[0] == "segments") return text[9..].Split(';').Select(Segment).ToArray();
        return type.IsEnum ? Enum.Parse(type, text) : Convert.ChangeType(text, type, CultureInfo.InvariantCulture);
    }

    /// <summary>Onde de demonstration : des coups reguliers sous un relief lent, sans calcul a virgule.</summary>
    private static byte Peak(int index, int seed) => (byte)((index * 7919 % 97 + 20) * (30 + index / 40 * seed % 11 * 17) / 110);

    /// <summary><c>Slot,0,0,600000,#3FA7D6,Brush.Cue,False</c> : genre, creneau, debut, fin, couleur, jeton et duree estimee.</summary>
    private static ClockPlanner.Segment Segment(string text)
    {
        string[] f = text.Split(',');
        return new ClockPlanner.Segment(Enum.Parse<ClockPlanner.SegmentType>(f[0]), int.Parse(f[1]), default, int.Parse(f[2]), int.Parse(f[3]), "", f[4].Length > 0 ? f[4] : null, f[5], bool.Parse(f[6]), 0);
    }

    private void Execute(Control target, string command, object? parameter)
    {
        _lines.Add(parameter is double number ? $"{command} {number:0}" : $"{command} {parameter}");
        void Put(string name, object value) => Assign(target, name, property => value);
        void Move(int start) => Put("ViewStartMs", start);
        switch (parameter)
        {
            case CueMarker marker: Put("SelectedMarker", marker); break;
            case MixHandle handle: Put("SelectedHandle", handle); break;
            case VoiceTrackHandle handle: Put("SelectedHandle", handle); break;
            case MarkerMove move: Put(move.Marker + "Ms", move.Ms); break;
            case MixHandleMove { Handle: MixHandle.NextCueIn } move: Put("NextCueInMs", Read(target, "NextCueInMs") - (move.TimelineMs - Read(target, "SegueMs"))); break;
            case MixHandleMove move: Put(move.Handle + "Ms", move.TimelineMs); break;
            case VoiceTrackHandleMove move: Put(move.Handle == VoiceTrackHandle.Voice ? "VoiceStartMs" : "NextStartMs", move.AxisMs); break;
            case ZoomRequest zoom:
                Move(zoom.AnchorMs - (int)((zoom.AnchorMs - Read(target, "ViewStartMs")) / zoom.Factor));
                Put("ViewLengthMs", (int)(Read(target, "ViewLengthMs") / zoom.Factor));
                break;
            case int ms when command == "Scroll": Move(Read(target, "ViewStartMs") + ms); break;
            case int ms when command == "CenterView": Move(ms - Read(target, "ViewLengthMs") / 2); break;
            case int ms when command is "Seek" or "Scrub": Put("PlayheadMs", ms); break;
            case double ms: Put("PositionMs", ms); break;
            case int ms when command == "MoveVoice": Put("VoiceStartMs", ms - Read(target, "VoiceTrimInMs")); break;
            case int index when command == "Select": Put("SelectedIndex", index); break;
        }
        Write(target);
    }

    /// <summary>Les quatre dernieres commandes, et le curseur de l'instrument touche.</summary>
    private void Write(Control target)
    {
        if (_journal is not null) _journal.Text = string.Join('\n', _lines.TakeLast(4)) + $"\ncurseur {target.Cursor}";
    }

    /// <summary>Le curseur change sans commande : on le relit avant chaque releve.</summary>
    public void Refresh()
    {
        if (_root.GetLogicalDescendants().OfType<Control>().FirstOrDefault(c => c.Tag as string == "instrument") is { } first) Write(first);
    }
}
