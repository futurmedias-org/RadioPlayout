using System.Diagnostics;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Platform.Storage;
using Avalonia.Threading;
using Radio.Client.Presentation.Abstractions;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shell;

namespace Radio.Client.Desktop.Platform;

/// <summary>Fenetre principale de l'application (presse-papiers, selecteurs de fichiers) ; null tant qu'elle n'existe pas (tests).</summary>
internal static class MainTopLevel
{
    public static TopLevel? Current => Application.Current?.ApplicationLifetime is IClassicDesktopStyleApplicationLifetime { MainWindow: { } w } ? w : null;
}

/// <summary>Thread d'interface Avalonia.</summary>
public sealed class AvaloniaUiDispatcher : IUiDispatcher
{
    public bool CheckAccess() => Dispatcher.UIThread.CheckAccess();
    public void Post(Action action) => Dispatcher.UIThread.Post(action);
}

/// <summary>
/// Horloge unique de l'interface (25 Hz, priorite rendu) : tous les compteurs d'antenne la suivent, aucun minuteur par controle (meme
/// regle que DispatcherUiClock de l'ancien client Windows).
/// </summary>
public sealed class AvaloniaUiClock : IUiClock, IDisposable
{
    private readonly DispatcherTimer _timer;
    private long _last;

    public AvaloniaUiClock(int hz = 25)
    {
        _timer = new DispatcherTimer(TimeSpan.FromMilliseconds(1000.0 / Math.Clamp(hz, 10, 30)), DispatcherPriority.Render, (_, _) =>
        {
            long now = Stopwatch.GetTimestamp();
            var delta = _last == 0 ? TimeSpan.Zero : Stopwatch.GetElapsedTime(_last, now);
            _last = now;
            Tick?.Invoke(delta, DateTime.Now);
        });
    }

    public event Action<TimeSpan, DateTime>? Tick;
    public void Start() => _timer.Start();
    public void Stop() => _timer.Stop();
    public void Dispose() => _timer.Stop();
}

/// <summary>Minuteries d'interface (DispatcherTimer).</summary>
public sealed class DispatcherTimerFactory : IUiTimerFactory
{
    public IDisposable Start(TimeSpan interval, Action tick, bool once = false)
    {
        DispatcherTimer? timer = null;
        timer = new DispatcherTimer(interval, DispatcherPriority.Normal, (_, _) =>
        {
            if (once) timer?.Stop();
            tick();
        });
        timer.Start();
        return new Stopper(timer);
    }

    private sealed class Stopper(DispatcherTimer timer) : IDisposable
    {
        public void Dispose() => timer.Stop();
    }
}

/// <summary>Presse-papiers de la fenetre principale.</summary>
public sealed class AvaloniaClipboardService : IClipboardService
{
    public async Task SetTextAsync(string text)
    {
        if (MainTopLevel.Current?.Clipboard is { } clipboard) await clipboard.SetTextAsync(text);
        else throw new InvalidOperationException("presse-papiers indisponible");
    }
}

/// <summary>Navigateur par defaut du systeme (Administration : {API}/admin/).</summary>
public sealed class ShellBrowserLauncher : IBrowserLauncher
{
    public bool Open(Uri uri)
    {
        if (uri.Scheme is not ("http" or "https")) return false;
        try
        {
            Process.Start(new ProcessStartInfo(uri.ToString()) { UseShellExecute = true });
            return true;
        }
        catch (Exception) { return false; }
    }
}

/// <summary>Selecteurs de fichiers Avalonia (StorageProvider de la fenetre principale).</summary>
public sealed class AvaloniaFilePickerService : IFilePickerService
{
    private static IStorageProvider? Storage => MainTopLevel.Current?.StorageProvider;

    private static List<FilePickerFileType>? Types(IReadOnlyList<string> patterns)
        => patterns.Count == 0 ? null : new List<FilePickerFileType> { new("Fichiers") { Patterns = patterns.ToList() } };

    public async Task<string?> PickFileAsync(string title, IReadOnlyList<string> patterns, string? initialDirectory = null)
    {
        if (Storage is not { } s) return null;
        var start = initialDirectory is null ? null : await s.TryGetFolderFromPathAsync(initialDirectory);
        var files = await s.OpenFilePickerAsync(new FilePickerOpenOptions { Title = title, AllowMultiple = false, FileTypeFilter = Types(patterns), SuggestedStartLocation = start });
        return files.Count > 0 ? files[0].TryGetLocalPath() : null;
    }

    public async Task<IReadOnlyList<string>?> PickFilesAsync(string title, IReadOnlyList<string> patterns)
    {
        if (Storage is not { } s) return null;
        var files = await s.OpenFilePickerAsync(new FilePickerOpenOptions { Title = title, AllowMultiple = true, FileTypeFilter = Types(patterns) });
        var paths = files.Select(f => f.TryGetLocalPath()).OfType<string>().ToList();
        return paths.Count > 0 ? paths : null;
    }

    public async Task<string?> SaveFileAsync(string title, string suggestedName, IReadOnlyList<string> patterns)
    {
        if (Storage is not { } s) return null;
        var file = await s.SaveFilePickerAsync(new FilePickerSaveOptions { Title = title, SuggestedFileName = suggestedName, FileTypeChoices = Types(patterns), ShowOverwritePrompt = true });
        return file?.TryGetLocalPath();
    }

    public async Task<string?> PickFolderAsync(string title, string? initialDirectory = null)
    {
        if (Storage is not { } s) return null;
        var start = initialDirectory is null ? null : await s.TryGetFolderFromPathAsync(initialDirectory);
        var folders = await s.OpenFolderPickerAsync(new FolderPickerOpenOptions { Title = title, AllowMultiple = false, SuggestedStartLocation = start });
        return folders.Count > 0 ? folders[0].TryGetLocalPath() : null;
    }
}

/// <summary>
/// Dialogues du client Avalonia : affiches dans la fenetre par <see cref="DialogHostViewModel"/> (l'antenne continue derriere). Les variantes
/// asynchrones sont natives ; les variantes synchrones de <see cref="IDialogService"/> (ViewModels historiques partages avec l'ancien client Windows)
/// attendent la reponse dans une boucle de messages imbriquee (Dispatcher.PushFrame) : l'interface reste vivante, l'appelant recoit la
/// reponse comme avec une fenetre modale WPF. Les nouveaux ecrans utilisent ConfirmAsync.
/// </summary>
public sealed class AvaloniaDialogService : IDialogService
{
    private readonly DialogHostViewModel _host;
    private readonly IFilePickerService _files;

    public AvaloniaDialogService(DialogHostViewModel host, IFilePickerService files)
    {
        _host = host;
        _files = files;
    }

    /// <summary>Attente synchrone d'une tache sur le thread d'interface sans le bloquer (boucle imbriquee jusqu'a la fin de la tache).</summary>
    public static T Wait<T>(Task<T> task)
    {
        if (task.IsCompleted) return task.GetAwaiter().GetResult();
        if (!Dispatcher.UIThread.CheckAccess()) return task.GetAwaiter().GetResult();
        var frame = new DispatcherFrame();
        task.ContinueWith(_ => Dispatcher.UIThread.Post(() => frame.Continue = false), TaskScheduler.Default);
        Dispatcher.UIThread.PushFrame(frame);
        return task.GetAwaiter().GetResult();
    }

    public bool Confirm(string title, string message) => Wait(_host.ConfirmAsync(new ConfirmRequest(title, message, "Confirmer", ConfirmSeverity.Destructive)));

    public bool Confirm(string question, string detail, string verb, ConfirmSeverity severity, string safeChoice = ConfirmRequest.DefaultSafeChoice)
        => Wait(_host.ConfirmAsync(new ConfirmRequest(question, detail, verb, severity, safeChoice)));

    public Task<bool> ConfirmAsync(string question, string detail, string verb, ConfirmSeverity severity, string safeChoice = ConfirmRequest.DefaultSafeChoice)
        => _host.ConfirmAsync(new ConfirmRequest(question, detail, verb, severity, safeChoice));

    public void Info(string title, string message) => _ = _host.InfoAsync(title, message);

    public Task InfoAsync(string title, string message) => _host.InfoAsync(title, message);

    /// <summary>Filtre au format WPF (« Audio|*.wav;*.mp3|Tous|*.* ») ramene a une liste de motifs.</summary>
    public static IReadOnlyList<string> Patterns(string filter)
    {
        var parts = filter.Split('|');
        var patterns = new List<string>();
        for (int i = 1; i < parts.Length; i += 2) patterns.AddRange(parts[i].Split(';', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries));
        return patterns.Contains("*.*") ? Array.Empty<string>() : patterns;
    }

    public Task<string?> PickFileAsync(string filter, string? initialDirectory = null) => _files.PickFileAsync("Choisir un fichier", Patterns(filter), initialDirectory);
    public Task<string?> SaveFileAsync(string filter, string suggestedName) => _files.SaveFileAsync("Enregistrer", suggestedName, Patterns(filter));
    public string? PickFile(string filter, string? initialDirectory = null) => Wait(_files.PickFileAsync("Choisir un fichier", Patterns(filter), initialDirectory));
    public string? SaveFile(string filter, string suggestedName) => Wait(_files.SaveFileAsync("Enregistrer", suggestedName, Patterns(filter)));
    public string? PickFolder(string title, string? initialDirectory = null) => Wait(_files.PickFolderAsync(title, initialDirectory));
    public Task<string?> PickFolderAsync(string title, string? initialDirectory = null) => _files.PickFolderAsync(title, initialDirectory);
}

/// <summary>
/// Ouverture d'un dossier dans le gestionnaire de fichiers du systeme (Explorateur, Finder) par le lanceur d'Avalonia : aucun appel propre a
/// Windows (pas d'explorer.exe), meme code sous macOS.
/// </summary>
public sealed class AvaloniaFolderLauncher : IFolderLauncher
{
    public bool OpenFolder(string path)
    {
        try
        {
            if (!Directory.Exists(path)) return false;
            if (MainTopLevel.Current?.Launcher is { } launcher)
            {
                _ = launcher.LaunchDirectoryInfoAsync(new DirectoryInfo(path));
                return true;
            }
            Process.Start(new ProcessStartInfo(path) { UseShellExecute = true });
            return true;
        }
        catch (Exception) { return false; }
    }
}
