using System.Globalization;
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
/// profondeur, type, nom, position dans le parent, taille). L'application est celle du poste : son theme, ses polices, ses controles.
/// </summary>
internal static class Program
{
    private static int Main(string[] args)
    {
        CultureInfo.CurrentCulture = CultureInfo.CurrentUICulture = CultureInfo.GetCultureInfo("fr-FR");
        Environment.SetEnvironmentVariable("RADIO_REDUCED_MOTION", "1");
        AppBuilder.Configure<App>().UseSkia().UseHeadless(new AvaloniaHeadlessPlatformOptions { UseHeadlessDrawing = false }).With(Client.Desktop.Program.Fonts()).SetupWithoutStarting();
        string output = args[0];
        Directory.CreateDirectory(output);
        foreach (string file in args.Skip(1))
        {
            var root = AvaloniaRuntimeXamlLoader.Parse<Control>(File.ReadAllText(file), typeof(App).Assembly);
            var window = root as Window ?? new Window { Content = root, SizeToContent = SizeToContent.Manual, Width = 400, Height = 300 };
            window.Show();
            Dispatcher.UIThread.RunJobs();
            string name = Path.Combine(output, Path.GetFileNameWithoutExtension(file));
            window.CaptureRenderedFrame()!.Save(name + ".png");
            var text = new StringBuilder();
            Describe(window, 0, text);
            File.WriteAllText(name + ".layout", text.ToString());
            window.Close();
        }
        return 0;
    }

    private static void Describe(Visual visual, int depth, StringBuilder text)
    {
        var b = visual.Bounds;
        text.Append(CultureInfo.InvariantCulture, $"{depth} {visual.GetType().Name} {(string.IsNullOrEmpty(visual.Name) ? "-" : visual.Name)} {b.X:0.####} {b.Y:0.####} {b.Width:0.####} {b.Height:0.####}\n");
        foreach (var child in visual.GetVisualChildren()) Describe(child, depth + 1, text);
    }
}
