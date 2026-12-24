using System.Collections.ObjectModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Services;

namespace Radio.Client.Presentation.Shell;

/// <summary>Gravite d'un bandeau : la couleur suit, l'icone et le texte disent toujours la meme chose (jamais la couleur seule).</summary>
public enum Severity
{
    /// <summary>Rien a signaler (etat technique normal) : neutre, discret.</summary>
    Ok,
    /// <summary>Information (action faite, mode démonstration).</summary>
    Info,
    /// <summary>Attention (ambre) : quelque chose ne va pas mais l'antenne continue.</summary>
    Warning,
    /// <summary>Panne (rouge-rose) : l'antenne ou une sortie est touchee.</summary>
    Error,
}

/// <summary>Bandeaux non bloquants (« toasts ») en bas a gauche : informations d'antenne, refus, confirmations d'action.</summary>
public interface IToastService
{
    void Show(string message, Severity severity = Severity.Info, string? detail = null);
}

/// <summary>Un bandeau : message, detail facultatif, gravite, temps restant avant disparition.</summary>
public sealed partial class ToastViewModel : ObservableObject
{
    public ToastViewModel(string message, string? detail, Severity severity, TimeSpan lifetime, Action<ToastViewModel> dismiss)
    {
        Message = message;
        Detail = detail;
        Severity = severity;
        Lifetime = lifetime;
        Remaining = lifetime;
        _dismiss = dismiss;
    }

    private readonly Action<ToastViewModel> _dismiss;

    public string Message { get; }
    public string? Detail { get; }
    public bool HasDetail => !string.IsNullOrWhiteSpace(Detail);
    public Severity Severity { get; }
    public TimeSpan Lifetime { get; }

    /// <summary>Icone du systeme de design selon la gravite (doublee du texte : jamais la couleur seule).</summary>
    public string IconKey => Severity switch
    {
        Severity.Error => "Icon.octagon-alert",
        Severity.Warning => "Icon.triangle-alert",
        Severity.Ok => "Icon.circle-check",
        _ => "Icon.info",
    };

    /// <summary>Temps restant avant disparition ; le survol de la souris le fige (pose par la vue).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Progress))] private TimeSpan _remaining;

    /// <summary>Survole : le compte a rebours s'arrete, on a le temps de lire.</summary>
    [ObservableProperty] private bool _isHeld;

    /// <summary>Part restante du temps de vie (1 → 0), pour un filet de progression discret.</summary>
    public double Progress => Lifetime <= TimeSpan.Zero ? 0 : Math.Clamp(Remaining / Lifetime, 0, 1);

    [RelayCommand]
    private void Dismiss() => _dismiss(this);
}

/// <summary>
/// Pile des bandeaux, au plus <see cref="MaxVisible"/> a la fois (le plus ancien part), temps de vie selon la gravite. Le temps s'ecoule
/// sur l'horloge unique de l'interface (<see cref="IUiClock"/>) : aucune minuterie par bandeau.
/// </summary>
public sealed class ToastService : IToastService
{
    public const int MaxVisible = 4;

    public ToastService(IUiClock clock) => clock.Tick += OnTick;

    public ObservableCollection<ToastViewModel> Items { get; } = new();

    /// <summary>Temps de vie : 4 s pour une information, 6 s pour une alerte, 9 s pour une panne.</summary>
    public static TimeSpan LifetimeFor(Severity severity) => severity switch
    {
        Severity.Error => TimeSpan.FromSeconds(9),
        Severity.Warning => TimeSpan.FromSeconds(6),
        _ => TimeSpan.FromSeconds(4),
    };

    public void Show(string message, Severity severity = Severity.Info, string? detail = null)
    {
        if (string.IsNullOrWhiteSpace(message)) return;
        // Le meme message deja affiche repart pour un tour au lieu de s'empiler (touche Espace pressee trois fois en AUTO).
        var same = Items.FirstOrDefault(t => t.Message == message && t.Severity == severity);
        if (same is not null) { same.Remaining = same.Lifetime; return; }
        Items.Add(new ToastViewModel(message, detail, severity, LifetimeFor(severity), t => Items.Remove(t)));
        while (Items.Count > MaxVisible) Items.RemoveAt(0);
    }

    private void OnTick(TimeSpan delta, DateTime now)
    {
        for (int i = Items.Count - 1; i >= 0; i--)
        {
            var t = Items[i];
            if (t.IsHeld) continue;
            t.Remaining -= delta;
            if (t.Remaining <= TimeSpan.Zero) Items.RemoveAt(i);
        }
    }
}
