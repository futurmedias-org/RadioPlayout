using System.Globalization;
using System.Reflection;
using System.Text;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Markup.Xaml;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Radio.Client.Desktop;

namespace Radio.ReferenceUi;

/// <summary>
/// reference-ui &lt;dossier de sortie&gt; &lt;fichier.axaml&gt;... : pour chaque fichier, « nom.png » (l'image) et « nom.layout » (un element par ligne :
/// profondeur, type, nom, position dans le parent, taille ; « cache » et rien de son contenu pour un element cache). L'application est celle du poste : son theme, ses polices, ses controles.
/// reference-ui --screens &lt;dossier&gt; [largeur hauteur [echelle en pour cent]] : la meme chose pour chaque vue du poste, sans ViewModel.
/// reference-ui --session &lt;dossier&gt; largeur hauteur &lt;ecran&gt;... : le poste avec sa session de demonstration, et les donnees qu'il montre (<see cref="Session"/>).
/// reference-ui --input &lt;dossier&gt; &lt;fichier.axaml&gt;... : la meme chose apres chaque geste du fichier « .input » voisin (<see cref="InputPlayer"/>).
/// reference-ui --types &lt;dossier&gt; : catalogue des types et proprietes lu par radio-ui (<see cref="TypeCatalog"/>).
/// </summary>
internal static class Program
{
    private static int Main(string[] args)
    {
        CultureInfo.CurrentCulture = CultureInfo.CurrentUICulture = CultureInfo.GetCultureInfo("fr-FR");
        Environment.SetEnvironmentVariable("RADIO_REDUCED_MOTION", "1");
        AppBuilder.Configure<App>().UseSkia().UseHeadless(new AvaloniaHeadlessPlatformOptions { UseHeadlessDrawing = false }).With(Client.Desktop.Program.Fonts()).SetupWithoutStarting();
        if (args is ["--types", var folder])
        {
            var avalonia = new[] { typeof(AvaloniaObject), typeof(Control), typeof(DataGrid), typeof(Avalonia.Themes.Fluent.FluentTheme) }.Select(t => t.Assembly).ToArray();
            File.WriteAllText(Path.Combine(folder, "avalonia.txt"), TypeCatalog.Describe(avalonia));
            File.WriteAllText(Path.Combine(folder, "application.txt"), TypeCatalog.Describe(typeof(App).Assembly));
            return 0;
        }
        if (args is ["--screens", var screens, .. var size])
        {
            Directory.CreateDirectory(screens);
            (double width, double height) = size is [var w, var h, ..] ? (int.Parse(w), int.Parse(h)) : (1280, 720);
            double scale = size is [_, _, var percent] ? int.Parse(percent) / 100.0 : 1;
            foreach (var view in typeof(App).Assembly.GetTypes().Where(t => t.IsSubclassOf(typeof(UserControl)) && t.Namespace?.Contains(".Views.") == true).OrderBy(t => t.Name))
                Capture(new Window { Content = Activator.CreateInstance(view), Width = width, Height = height }, Path.Combine(screens, view.Name), scale);
            return 0;
        }
        if (args is ["--session", var session, var sessionWidth, var sessionHeight, .. var names])
        {
            Session.Capture(session, names, int.Parse(sessionWidth), int.Parse(sessionHeight));
            return 0;
        }
        if (args is ["--input", var inputs, .. var scripts])
        {
            PopupWindows.Install();
            foreach (string script in scripts) InputPlayer.Play(script, inputs);
            return 0;
        }
        string output = args[0];
        Directory.CreateDirectory(output);
        foreach (string file in args.Skip(1))
        {
            var root = AvaloniaRuntimeXamlLoader.Parse<Control>(File.ReadAllText(file), typeof(App).Assembly);
            var window = root as Window ?? new Window { Content = root, SizeToContent = SizeToContent.Manual, Width = 400, Height = 300 };
            Capture(window, Path.Combine(output, Path.GetFileNameWithoutExtension(file)));
        }
        return 0;
    }

    private static void Capture(Window window, string name, double scale = 1)
    {
        if (scale != 1) SetScale(window, scale);
        window.Show();
        Settle(window);
        Write(window, name);
        window.Close();
    }

    /// <summary>Attend une image stable : sans curseur, transitions finies.</summary>
    public static void Settle(Window window)
    {
        Dispatcher.UIThread.RunJobs();
        // Une vue peut prendre le clavier a son ouverture ; le curseur clignote, l'image dependrait du moment.
        window.FocusManager?.ClearFocus();
        // Les transitions du theme durent jusqu'a deux dixiemes de seconde : l'image montre leur fin, pas l'instant ou on l'a prise.
        Wait(360);
    }

    /// <summary>Laisse passer le temps, avec ses minuteries et ses images.</summary>
    public static void Wait(int milliseconds)
    {
        var watch = System.Diagnostics.Stopwatch.StartNew();
        while (true)
        {
            Dispatcher.UIThread.RunJobs();
            AvaloniaHeadlessPlatform.ForceRenderTimerTick();
            Dispatcher.UIThread.RunJobs();
            int left = milliseconds - (int)watch.ElapsedMilliseconds;
            if (left <= 0) return;
            // `RunJobs` ne fait pas avancer les minuteries : une boucle de messages, si.
            using var step = new CancellationTokenSource(Math.Min(10, left));
            Dispatcher.UIThread.MainLoop(step.Token);
        }
    }

    public static void Write(Window window, string name)
    {
        // Avalonia ne redessine que ce qui a change, et une decoupe change l'arrondi des bords lisses : l'image vient d'un dessin complet.
        Refresh(window);
        window.CaptureRenderedFrame()!.Save(name + ".png");
        var text = new StringBuilder();
        Describe(window, 0, text);
        File.WriteAllText(name + ".layout", text.ToString());
    }

    public static void Refresh(TopLevel window)
    {
        foreach (var visual in window.GetVisualDescendants()) visual.InvalidateVisual();
        Dispatcher.UIThread.RunJobs();
        AvaloniaHeadlessPlatform.ForceRenderTimerTick();
        // Le survol se refait une fois l'image dessinee.
        Dispatcher.UIThread.RunJobs();
    }

    /// <summary>Echelle de l'ecran : la fenetre sans ecran d'Avalonia n'en a qu'une, que rien de public ne change.</summary>
    private static void SetScale(Window window, double scale)
    {
        object platform = window.PlatformImpl!;
        platform.GetType().GetField("<RenderScaling>k__BackingField", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(platform, scale);
        ((Action<double>?)platform.GetType().GetProperty("ScalingChanged")!.GetValue(platform))?.Invoke(scale);
    }

    public static void Describe(Visual visual, int depth, StringBuilder text, bool withState = false)
    {
        var b = visual.Bounds;
        text.Append(CultureInfo.InvariantCulture, $"{depth} {visual.GetType().Name} {(string.IsNullOrEmpty(visual.Name) ? "-" : visual.Name)} ");
        // Un element cache garde la place qu'il avait avant de l'etre : elle depend de l'ordre des mises en page, pas du fichier.
        // Une ligne de grille qui a eu la souris est cachee par un decoupage vide.
        if (!visual.IsVisible || visual is DataGridRow { Clip: Avalonia.Media.RectangleGeometry { Rect: { Width: 0, Height: 0 } } })
        {
            text.Append("cache\n");
            return;
        }
        text.Append(CultureInfo.InvariantCulture, $"{b.X:0.####} {b.Y:0.####} {b.Width:0.####} {b.Height:0.####}");
        if (withState) foreach (string state in visual.Classes.Where(c => c.StartsWith(':')).Order(StringComparer.Ordinal)) text.Append(' ').Append(state);
        text.Append('\n');
        // Les poignees de selection et le cadre du focus n'existent que si un controle a eu le clavier.
        foreach (var child in visual.GetVisualChildren().Where(child => child is not (Avalonia.Controls.Primitives.TextSelectorLayer or Avalonia.Controls.Primitives.AdornerLayer { Children.Count: 0 }))) Describe(child, depth + 1, text, withState);
    }
}
