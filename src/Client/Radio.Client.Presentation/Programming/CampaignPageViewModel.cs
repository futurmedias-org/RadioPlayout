using System.Collections.ObjectModel;
using System.ComponentModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Programming;

/// <summary>Ou en est une campagne aujourd'hui.</summary>
public enum CampaignStatus { Running, Upcoming, Ended, Suspended }

/// <summary>Une campagne de la liste : nom, annonceur, periode, passages, etat ecrit (EN COURS, À VENIR, TERMINÉE, SUSPENDUE).</summary>
public sealed class CampaignListItem : INotifyPropertyChanged
{
    public CampaignListItem(AdCampaignDto dto, DateOnly today)
    {
        Dto = dto;
        Status = !dto.IsActive ? CampaignStatus.Suspended : dto.EndDate < today ? CampaignStatus.Ended : dto.StartDate > today ? CampaignStatus.Upcoming : CampaignStatus.Running;
        int days = Status switch
        {
            CampaignStatus.Running => dto.EndDate.DayNumber - today.DayNumber,
            CampaignStatus.Upcoming => dto.StartDate.DayNumber - today.DayNumber,
            _ => 0,
        };
        WhenText = Status switch
        {
            CampaignStatus.Running => days == 0 ? "se termine ce soir" : days == 1 ? "se termine demain" : $"encore {days} jours",
            CampaignStatus.Upcoming => days == 1 ? "commence demain" : $"commence dans {days} jours",
            CampaignStatus.Ended => $"terminée le {dto.EndDate:dd/MM}",
            _ => "suspendue : aucun passage",
        };
    }

    public AdCampaignDto Dto { get; }
    public string Name => Dto.Name;
    public string Advertiser => Dto.Advertiser ?? "";
    public bool HasAdvertiser => Advertiser.Length > 0;
    public CampaignStatus Status { get; }
    public string StatusLabel => Status switch { CampaignStatus.Running => "EN COURS", CampaignStatus.Upcoming => "À VENIR", CampaignStatus.Ended => "TERMINÉE", _ => "SUSPENDUE" };
    /// <summary>Ton de la puce d'etat (l'etat est toujours ecrit dessus).</summary>
    public string StatusTone => Status switch { CampaignStatus.Running => "ready", CampaignStatus.Upcoming => "cue", CampaignStatus.Ended => "neutral", _ => "warning" };
    public string PeriodText => $"du {Dto.StartDate:dd/MM} au {Dto.EndDate:dd/MM/yyyy}";
    public string WhenText { get; }
    public string BookingsText => Dto.WeeklyBookings == 0 ? "aucun passage" : $"{Dto.WeeklyBookings} passage{(Dto.WeeklyBookings > 1 ? "s" : "")}/sem.";
    /// <summary>Premiere campagne de son groupe : l'en-tete du groupe s'ecrit au-dessus.</summary>
    public bool IsGroupStart { get; set; }
    public string GroupTitle { get; set; } = "";

    private bool _isSelected;
    public bool IsSelected { get => _isSelected; set { if (_isSelected == value) return; _isSelected = value; PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(IsSelected))); } }
    public event PropertyChangedEventHandler? PropertyChanged;
}

/// <summary>
/// Programmation › CAMPAGNES du poste Avalonia (lot 3) : compose <see cref="CampaignEditorViewModel"/> (fiche, grille hebdomadaire des passages
/// par ecran, rapport, duplication, suppression confirmee) et range la liste par etat : en cours, a venir, terminees (montrees a la demande),
/// suspendues.
/// </summary>
public sealed partial class CampaignPageViewModel : ObservableObject
{
    private readonly Func<DateOnly> _today;
    private bool _syncing;

    public CampaignPageViewModel(CampaignEditorViewModel campaign, Func<DateOnly>? today = null)
    {
        Campaign = campaign;
        _today = today ?? (() => DateOnly.FromDateTime(DateTime.Today));
        campaign.Campaigns.CollectionChanged += (_, _) => RebuildList();
        campaign.PropertyChanged += OnCampaignChanged;
        RebuildList();
    }

    public CampaignEditorViewModel Campaign { get; }
    public ObservableCollection<CampaignListItem> Items { get; } = new();
    [ObservableProperty] private CampaignListItem? _selectedItem;
    public bool HasCampaigns => Items.Count > 0;
    public string CountText => Items.Count switch
    {
        0 => "aucune campagne",
        _ => string.Join(" · ", new[] { (CampaignStatus.Running, "en cours"), (CampaignStatus.Upcoming, "à venir"), (CampaignStatus.Ended, "terminée"), (CampaignStatus.Suspended, "suspendue") }
            .Select(s => (Count: Items.Count(i => i.Status == s.Item1), s.Item2)).Where(s => s.Count > 0)
            .Select(s => $"{s.Count} {s.Item2}{(s.Count > 1 && !s.Item2.StartsWith('à') ? "s" : "")}")),
    };

    /// <summary>Le rapport de diffusion est affiche (volet a droite).</summary>
    [ObservableProperty] private bool _showReport;

    private void OnCampaignChanged(object? sender, PropertyChangedEventArgs e)
    {
        switch (e.PropertyName)
        {
            case nameof(CampaignEditorViewModel.Selected):
            case nameof(CampaignEditorViewModel.IsNew):
                SyncSelection();
                break;
            case nameof(CampaignEditorViewModel.ReportText):
                ShowReport = Campaign.ReportText.Length > 0;
                break;
        }
    }

    private static int Rank(CampaignStatus s) => s switch { CampaignStatus.Running => 0, CampaignStatus.Upcoming => 1, CampaignStatus.Suspended => 2, _ => 3 };

    private void RebuildList()
    {
        var today = _today();
        var items = Campaign.Campaigns.Select(c => new CampaignListItem(c, today))
            .OrderBy(i => Rank(i.Status)).ThenBy(i => i.Status == CampaignStatus.Ended ? -i.Dto.EndDate.DayNumber : i.Dto.EndDate.DayNumber).ThenBy(i => i.Name, StringComparer.CurrentCultureIgnoreCase).ToList();
        CampaignStatus? previous = null;
        foreach (var i in items)
        {
            i.IsGroupStart = i.Status != previous;
            int n = items.Count(x => x.Status == i.Status);
            i.GroupTitle = i.Status switch
            {
                CampaignStatus.Running => $"EN COURS · {n}",
                CampaignStatus.Upcoming => $"À VENIR · {n}",
                CampaignStatus.Ended => $"TERMINÉES · {n}",
                _ => $"SUSPENDUES · {n}",
            };
            previous = i.Status;
        }
        _syncing = true;
        try
        {
            Items.Clear();
            foreach (var i in items) Items.Add(i);
        }
        finally { _syncing = false; }
        SyncSelection();
        OnPropertyChanged(nameof(HasCampaigns));
        OnPropertyChanged(nameof(CountText));
    }

    private void SyncSelection()
    {
        var target = Campaign.IsNew || Campaign.Selected is not { } s ? null : Items.FirstOrDefault(i => i.Dto.Id == s.Id);
        foreach (var i in Items) i.IsSelected = ReferenceEquals(i, target);
        _syncing = true;
        try { SelectedItem = target; } finally { _syncing = false; }
    }

    partial void OnSelectedItemChanged(CampaignListItem? value)
    {
        if (_syncing || value is null) return;
        // L'editeur garde la main : modifications en cours → confirmation qui les nomme ; refus → la liste revient sur la campagne en cours.
        // (la reponse differee repasse par Selected : la liste suit).
        Campaign.Selected = value.Dto;
        SyncSelection();
    }

    [RelayCommand] private void CloseReport() => ShowReport = false;
}
