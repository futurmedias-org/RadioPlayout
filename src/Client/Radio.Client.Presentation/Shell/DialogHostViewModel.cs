using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Services;

namespace Radio.Client.Presentation.Shell;

/// <summary>
/// Une demande de dialogue affichee dans la fenetre (regle T7) : la question en titre, la consequence dessous, le verbe sur le bouton
/// (rouge seulement si destructif), le choix sur avec son propre verbe et le focus quand l'action detruit quelque chose.
/// </summary>
public sealed partial class DialogRequestViewModel : ObservableObject
{
    private readonly TaskCompletionSource<bool> _answer = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private readonly Action<DialogRequestViewModel> _closed;

    internal DialogRequestViewModel(ConfirmRequest request, bool isInfo, Action<DialogRequestViewModel> closed)
    {
        Request = request;
        IsInfo = isInfo;
        _closed = closed;
    }

    public ConfirmRequest Request { get; }
    public string Question => Request.Question;
    public string Detail => Request.Detail;
    public bool HasDetail => !string.IsNullOrWhiteSpace(Request.Detail);
    public string Verb => Request.Verb;
    public string SafeChoice => Request.SafeChoice;
    /// <summary>Information seule : un bouton « Fermer », pas de choix sur.</summary>
    public bool IsInfo { get; }
    public bool IsConfirm => !IsInfo;
    public bool IsDestructive => Request.Severity == ConfirmSeverity.Destructive;
    public bool IsNormal => !IsDestructive;
    /// <summary>Icone : danger pour une action destructive, question sinon, information pour un message.</summary>
    public string IconKey => IsInfo ? "Icon.info" : IsDestructive ? "Icon.triangle-alert" : "Icon.circle-check";

    public Task<bool> Answer => _answer.Task;
    public bool IsAnswered => _answer.Task.IsCompleted;

    [RelayCommand]
    private void Confirm() => Close(true);

    [RelayCommand]
    private void Cancel() => Close(false);

    private void Close(bool value)
    {
        if (_answer.TrySetResult(value)) _closed(this);
    }
}

/// <summary>
/// Hote des dialogues de la coquille : un dialogue a la fois, les suivants attendent leur tour. La vue affiche <see cref="Current"/> par-
/// dessus l'ecran (l'antenne reste visible et continue derriere). Asynchrone par nature ; le client Avalonia en tire aussi la variante
/// synchrone de <see cref="IDialogService"/> pour les ViewModels historiques (voir AvaloniaDialogService).
/// </summary>
public sealed partial class DialogHostViewModel : ObservableObject
{
    private readonly Queue<DialogRequestViewModel> _pending = new();

    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsOpen))] private DialogRequestViewModel? _current;

    public bool IsOpen => Current is not null;

    public Task<bool> ConfirmAsync(ConfirmRequest request) => Enqueue(request, isInfo: false);

    public Task InfoAsync(string title, string message) => Enqueue(new ConfirmRequest(title, message, "Fermer", ConfirmSeverity.Normal), isInfo: true);

    private Task<bool> Enqueue(ConfirmRequest request, bool isInfo)
    {
        var d = new DialogRequestViewModel(request, isInfo, OnClosed);
        if (Current is null) Current = d;
        else _pending.Enqueue(d);
        return d.Answer;
    }

    private void OnClosed(DialogRequestViewModel d)
    {
        if (!ReferenceEquals(Current, d)) return;
        Current = _pending.Count > 0 ? _pending.Dequeue() : null;
    }
}
