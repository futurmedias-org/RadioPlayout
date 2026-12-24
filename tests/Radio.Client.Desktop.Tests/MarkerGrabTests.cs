using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using CommunityToolkit.Mvvm.Input;
using FluentAssertions;
using Radio.Client.Desktop.Controls;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Saisir un marqueur a la souris plus facilement. La prise autour d'un drapeau (editeur de cue) ou d'une poignee (editeur de mix)
/// fait 24 px de large (12 px de chaque cote, la cible minimale du WCAG 2.5.8) ; entre deux marqueurs voisins, le plus proche est pris, et
/// a egalite le marqueur deja choisi. Onde de 1000 px pour 100 s : 1 px = 100 ms.
/// </summary>
public sealed class MarkerGrabTests
{
    private const double WaveY = 150; // dans l'onde, sous la bande des etiquettes

    private sealed class Recorder
    {
        public readonly List<CueMarker> Selected = new();
        public readonly List<int> Seeks = new();
        public readonly List<MarkerMove> Moves = new();
    }

    private static (Window Window, WaveformEditor Editor, Recorder Rec) Cue(CueMarker selected = CueMarker.CueIn)
    {
        var rec = new Recorder();
        var editor = new WaveformEditor
        {
            DurationMs = 100_000,
            ViewStartMs = 0,
            ViewLengthMs = 100_000,
            CueInMs = 10_000,
            SegueMs = 50_000,
            IntroEndMs = 51_600,
            CueOutMs = 90_000,
            SelectedMarker = selected,
            SelectMarkerCommand = new RelayCommand<CueMarker>(m => rec.Selected.Add(m)),
            SeekCommand = new RelayCommand<int>(ms => rec.Seeks.Add(ms)),
            MarkerMovedCommand = new RelayCommand<MarkerMove>(m => rec.Moves.Add(m!)),
        };
        var window = new Window { Width = 1000, Height = 300, Content = editor };
        window.Show();
        Dispatch();
        editor.Bounds.Width.Should().Be(1000);
        return (window, editor, rec);
    }

    private static void Dispatch() => Avalonia.Threading.Dispatcher.UIThread.RunJobs();

    private static void Click(Window w, double x, double y = WaveY)
    {
        w.MouseDown(new Point(x, y), MouseButton.Left);
        w.MouseUp(new Point(x, y), MouseButton.Left);
        Dispatch();
    }

    [AvaloniaFact]
    public void A_press_eleven_pixels_beside_a_flag_grabs_the_marker_instead_of_moving_the_cursor()
    {
        var (w, _, rec) = Cue();
        Click(w, 111); // debut a x = 100
        rec.Selected.Should().Equal(new[] { CueMarker.CueIn }, "la prise fait 12 px de chaque cote du drapeau");
        rec.Seeks.Should().BeEmpty();

        Click(w, 89 - 0.5);
        rec.Selected.Should().HaveCount(2, "a gauche aussi");
        w.Close();
    }

    [AvaloniaFact]
    public void Beyond_the_grab_zone_a_press_still_moves_the_cursor()
    {
        var (w, _, rec) = Cue();
        Click(w, 114);
        rec.Selected.Should().BeEmpty();
        rec.Seeks.Should().Equal(11_400);
        w.Close();
    }

    [AvaloniaFact]
    public void Between_two_close_markers_the_nearest_is_taken_and_a_tie_goes_to_the_chosen_one()
    {
        // enchainement a x = 500, fin d'intro a x = 516
        var (w, _, rec) = Cue(selected: CueMarker.Segue);
        Click(w, 506);
        rec.Selected[^1].Should().Be(CueMarker.Segue, "6 px de l'enchainement, 10 px de la fin d'intro");
        Click(w, 511);
        rec.Selected[^1].Should().Be(CueMarker.IntroEnd, "5 px de la fin d'intro");
        w.Close();

        var (w2, _, rec2) = Cue(selected: CueMarker.Segue);
        Click(w2, 508);
        rec2.Selected[^1].Should().Be(CueMarker.Segue, "a egalite, le marqueur deja choisi reste sous la main");
        w2.Close();

        var (w3, _, rec3) = Cue(selected: CueMarker.IntroEnd);
        Click(w3, 508);
        rec3.Selected[^1].Should().Be(CueMarker.IntroEnd);
        w3.Close();
    }

    [AvaloniaFact]
    public void Dragging_from_the_edge_of_the_grab_zone_moves_the_marker_and_the_hover_shows_the_grip()
    {
        var (w, editor, rec) = Cue();
        w.MouseMove(new Point(111, WaveY));
        Dispatch();
        editor.HoverMarker.Should().Be(CueMarker.CueIn, "la prise s'allume au survol, avant le clic");

        w.MouseDown(new Point(111, WaveY), MouseButton.Left);
        w.MouseMove(new Point(150, WaveY), RawInputModifiers.LeftMouseButton);
        w.MouseUp(new Point(150, WaveY), MouseButton.Left);
        Dispatch();
        rec.Moves.Should().ContainSingle().Which.Should().Be(new MarkerMove(CueMarker.CueIn, 15_000, Continuing: true));
        w.Close();
    }

    // ------------------------------------------------------------------ editeur de mix

    [AvaloniaFact]
    public void Mix_handles_have_the_same_grab_width()
    {
        var selected = new List<MixHandle>();
        var timeline = new MixTimeline
        {
            ViewStartMs = 0,
            ViewLengthMs = 100_000,
            PrevCueInMs = 0,
            PrevCueOutMs = 70_000,
            SegueMs = 50_000,
            PrevFadeEndMs = 60_000,
            NextCueInMs = 0,
            NextFadeEndMs = 50_000,
            SelectHandleCommand = new RelayCommand<MixHandle>(h => selected.Add(h)),
        };
        var w = new Window { Width = 1000, Height = 300, Content = timeline };
        w.Show();
        Dispatch();
        // fin du precedent a x = 700, languette en haut de la piste du precedent
        w.MouseDown(new Point(711, 20), MouseButton.Left);
        w.MouseUp(new Point(711, 20), MouseButton.Left);
        Dispatch();
        selected.Should().Equal(new[] { MixHandle.PrevCueOut }, "12 px de chaque cote, comme dans l'editeur de cue");
        w.Close();
    }
}
