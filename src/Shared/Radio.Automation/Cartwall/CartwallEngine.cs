using System.Diagnostics;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Audio.Events;
using Radio.Audio.Fades;
using Radio.Audio.Mixing;
using Radio.Audio.Players;

namespace Radio.Automation.Cartwall;

public enum CartState { Empty = 0, Loading = 1, Ready = 2, Playing = 3, Error = 4 }

public readonly record struct CartStatus(CartState State, int PositionMs, int RemainingMs, int DurationMs);

/// <summary>
/// Contrat du moteur de cartwall (le ViewModel n'en connait pas plus). Un cartwall a un ou plusieurs <b>murs</b> : chaque mur affiche une page
/// et a ses propres players, tous precharges ; le poste Avalonia en montre deux cote a cote (complement 2026-11). Le mur 0 est le premier
/// (le seul de l'ancien client Windows) : les appels sans numero de mur s'y appliquent.
/// </summary>
public interface ICartwallEngine
{
    CartwallLayout Layout { get; }
    /// <summary>Page affichee sur le mur 0.</summary>
    CartPage? ActivePage { get; }
    CartwallMode Mode { get; set; }
    void Load(CartwallLayout layout);
    /// <summary>Affiche une page sur un mur : ses cellules sont prechargees ; ce qui jouait sur ce mur va jusqu'au bout.</summary>
    void SelectPage(string pageId, int wall = 0);
    /// <summary>Page affichee sur un mur (null : aucune, ou mur inconnu).</summary>
    CartPage? PageOn(int wall);
    /// <summary>
    /// Declenche la cellule d'un mur : demarre si prete, arrete (avec fondu) si elle joue, ou qu'elle ait ete lancee. En SOLO, tout ce qui joue
    /// ailleurs, autres murs compris, est fondu.
    /// </summary>
    void Trigger(int index, int wall = 0);
    void Stop(int index, bool fade = true, int wall = 0);
    /// <summary>Arrete tout ce qui joue, sur tous les murs.</summary>
    void StopAll(bool fade = true);
    CartStatus Status(int index, int wall = 0);
    /// <summary>Latence commande -> premiere frame rendue du dernier declenchement (ms).</summary>
    double LastTriggerLatencyMs { get; }
    /// <summary>Etat d'une cellule du mur 0.</summary>
    event Action<int, CartState>? CellChanged;
    event Action<AutomationIncident>? Incident;
}

/// <summary>
/// Cartwall : un player dedie par cellule de la page de chaque mur, tous precharges (Ready) pour un depart immediat.
/// Le declenchement n'attend rien : le player est deja pret, la commande part au thread audio, le son sort au bloc suivant.
/// Solo : les autres cellules qui jouent (tous murs confondus) sont fondues. Mix : superposition. Apres lecture, la cellule est rechargee.
/// Un cart qui joue reste celui de sa page et de sa case : quand son mur change de page, il continue jusqu'au bout sur un player a part, la
/// case de la nouvelle page est prechargee a cote, et la case d'origine le montre de nouveau (et l'arrete) si sa page revient a l'ecran.
/// </summary>
public sealed class CartwallEngine : ICartwallEngine, IDisposable
{
    /// <summary>Nombre de murs au plus (le poste en montre deux) : une demande au-dela est ignoree.</summary>
    public const int MaxWalls = 4;

    private sealed class Slot
    {
        public required Player Player;
        public CartCell? Cell;
        /// <summary>Page et case de l'element charge : un cart qui joue garde son identite quand son mur change de page.</summary>
        public string? PageId;
        public int Index;
        public CartState State;
        /// <summary>Arret demande (STOP, fondu, SOLO) : une case en boucle ne repart pas a la fin du fondu.</summary>
        public bool StopRequested;
        public long TriggerTicks;
    }

    /// <summary>Un mur : la page qu'il affiche et ses players (autant que de cellules dans la plus grande page qu'il a montree).</summary>
    private sealed class Wall
    {
        public required int Number;
        public CartPage? Page;
        public readonly List<Slot> Slots = new();
    }

    private readonly AudioEngine _audio;
    private readonly AudioEventSubscription _audioEvents;
    private readonly MixBus _bus;
    private readonly ILogger _log;
    private readonly List<Wall> _walls = new();
    /// <summary>Carts lances sur une page qui n'est plus affichee sur leur mur : ils jouent jusqu'au bout, puis leur player redevient libre.</summary>
    private readonly List<Slot> _detached = new();
    private readonly Stack<Slot> _spare = new();
    private readonly Dictionary<int, Slot> _byPlayer = new();
    private readonly object _gate = new();
    private readonly Thread _loop;
    private volatile bool _running = true;
    private CartwallLayout _layout = CartwallLayout.Default();
    private double _lastLatency;

    public CartwallEngine(AudioEngine audio, MixBus bus, ILogger? log = null)
    {
        _audio = audio;
        _audioEvents = audio.SubscribeEvents();
        _bus = bus;
        _log = log ?? NullLogger.Instance;
        _walls.Add(new Wall { Number = 0 });
        _loop = new Thread(Loop) { IsBackground = true, Name = "Cartwall", Priority = ThreadPriority.AboveNormal };
        _loop.Start();
    }

    public CartwallLayout Layout => _layout;
    public CartPage? ActivePage => _walls[0].Page;
    public CartwallMode Mode { get => _layout.Mode; set => _layout.Mode = value; }
    public double LastTriggerLatencyMs => Volatile.Read(ref _lastLatency);
    public event Action<int, CartState>? CellChanged;
    public event Action<AutomationIncident>? Incident;

    /// <summary>
    /// Nouvelle disposition : le mur 0 revient a la premiere page ; les autres murs gardent leur page si elle existe encore (meme identifiant),
    /// sinon ils n'affichent plus rien jusqu'au prochain <see cref="SelectPage"/>.
    /// </summary>
    public void Load(CartwallLayout layout)
    {
        lock (_gate)
        {
            _layout = layout;
            foreach (var wall in _walls)
            {
                var page = wall.Number == 0 ? layout.Pages.FirstOrDefault() : layout.Pages.FirstOrDefault(p => p.Id == wall.Page?.Id);
                ActivatePage(wall, page);
            }
        }
    }

    public void SelectPage(string pageId, int wall = 0)
    {
        lock (_gate)
        {
            if (WallFor(wall, create: true) is not { } w) return;
            var page = _layout.Pages.FirstOrDefault(p => p.Id == pageId);
            if (page is null || ReferenceEquals(page, w.Page)) return;
            ActivatePage(w, page);
        }
    }

    public CartPage? PageOn(int wall)
    {
        lock (_gate) return WallFor(wall, create: false)?.Page;
    }

    /// <summary>Recharge la page de chaque mur (apres edition d'une cellule).</summary>
    public void Refresh()
    {
        lock (_gate)
            foreach (var wall in _walls) ActivatePage(wall, wall.Page);
    }

    private Wall? WallFor(int number, bool create)
    {
        if (number < 0 || number >= MaxWalls) return null;
        if (number < _walls.Count) return _walls[number];
        if (!create) return null;
        while (_walls.Count <= number) _walls.Add(new Wall { Number = _walls.Count });
        return _walls[number];
    }

    private Slot TakeSlot()
    {
        if (_spare.Count > 0) return _spare.Pop();
        var p = _audio.CreatePlayer(_bus);
        var s = new Slot { Player = p };
        _byPlayer[p.Id] = s;
        return s;
    }

    private void ActivatePage(Wall wall, CartPage? page)
    {
        // Un jingle lance ne s'arrete pas parce qu'on change d'onglet : s'il appartient a une autre page, il continue sur son player, mis a
        // part, et la case de la nouvelle page recoit un autre player ; les autres slots sont recharges avec la nouvelle page.
        wall.Page = page;
        int capacity = page?.Capacity ?? 0;
        while (wall.Slots.Count < capacity) wall.Slots.Add(TakeSlot());
        for (int i = 0; i < wall.Slots.Count; i++)
        {
            var slot = wall.Slots[i];
            var cell = page is not null && i < capacity ? page.Cell(i) : null;
            if (slot.State == CartState.Playing)
            {
                if (page is not null && i < capacity && slot.PageId == page.Id) { slot.Cell = cell; continue; } // meme page (edition) : le son continue
                _detached.Add(slot);
                slot = wall.Slots[i] = TakeSlot();
            }
            LoadCell(wall, slot, cell, i, page?.Id);
        }
    }

    private void LoadCell(Wall? wall, Slot slot, CartCell? cell, int index, string? pageId)
    {
        slot.Cell = cell;
        slot.StopRequested = false;
        slot.PageId = pageId;
        slot.Index = index;
        if (cell is null || !cell.HasContent)
        {
            slot.Player.Stop();
            SetState(wall, slot, index, CartState.Empty);
            return;
        }
        if (!File.Exists(cell.FilePath))
        {
            SetState(wall, slot, index, CartState.Error);
            RaiseIncident("fichier", $"Cartwall « {cell.Label} » : fichier manquant {cell.FilePath}", null);
            return;
        }
        var c = cell.Cues;
        slot.Player.Load(new PlayerItem(cell.FilePath!, TimeSpan.FromMilliseconds(c.CueInMs),
            c.CueOutMs is { } co ? TimeSpan.FromMilliseconds(co) : null, null, TimeSpan.Zero, c.GainDb, index));
        SetState(wall, slot, index, CartState.Loading);
    }

    /// <summary>Le player qui joue la case <paramref name="index"/> de la page <paramref name="pageId"/>, sur n'importe quel mur ou mis a part.</summary>
    private Slot? PlayingFor(string? pageId, int index)
        => pageId is null ? null : AllSlots().FirstOrDefault(s => s.State == CartState.Playing && s.PageId == pageId && s.Index == index);

    private IEnumerable<Slot> AllSlots() => _walls.SelectMany(w => w.Slots).Concat(_detached);

    public void Trigger(int index, int wall = 0)
    {
        lock (_gate)
        {
            if (WallFor(wall, create: false) is not { } w || index < 0 || index >= w.Slots.Count) return;
            if (PlayingFor(w.Page?.Id, index) is { } playing)
            {
                FadeSlot(playing);
                return;
            }
            var slot = w.Slots[index];
            switch (slot.State)
            {
                case CartState.Ready:
                case CartState.Loading: // Play() attend Ready dans le player : pas de blocage ici
                    if (_layout.Mode == CartwallMode.Solo)
                        foreach (var other in AllSlots())
                            if (!ReferenceEquals(other, slot) && other.State == CartState.Playing) FadeSlot(other);
                    slot.TriggerTicks = Stopwatch.GetTimestamp();
                    slot.Player.Play();
                    SetState(w, slot, index, CartState.Playing);
                    return;
                default:
                    return;
            }
        }
    }

    public void Stop(int index, bool fade = true, int wall = 0)
    {
        lock (_gate)
        {
            if (WallFor(wall, create: false) is not { } w || PlayingFor(w.Page?.Id, index) is not { } slot) return;
            if (fade) FadeSlot(slot); else { slot.StopRequested = true; slot.Player.Stop(); }
        }
    }

    public void StopAll(bool fade = true)
    {
        lock (_gate)
            foreach (var slot in AllSlots())
                if (slot.State == CartState.Playing) { if (fade) FadeSlot(slot); else { slot.StopRequested = true; slot.Player.Stop(); } }
    }

    private void FadeSlot(Slot slot)
    {
        slot.StopRequested = true;
        int ms = slot.Cell?.FadeOutMs ?? _layout.DefaultFadeOutMs;
        if (ms <= 0) slot.Player.Stop();
        else slot.Player.FadeOut(TimeSpan.FromMilliseconds(ms), FadeCurve.Logarithmic);
    }

    public CartStatus Status(int index, int wall = 0)
    {
        lock (_gate)
        {
            if (WallFor(wall, create: false) is not { } w || index < 0 || index >= w.Slots.Count) return new CartStatus(CartState.Empty, 0, 0, 0);
            var slot = PlayingFor(w.Page?.Id, index) ?? w.Slots[index];
            int duration = slot.Cell is { } c ? Math.Max(0, (c.Cues.CueOutMs ?? c.DurationMs) - c.Cues.CueInMs) : 0;
            if (duration == 0 && slot.Player.TotalFrames > 0)
                duration = (int)(slot.Player.TotalFrames * 1000 / slot.Player.Format.SampleRate); // duree inconnue de la disposition : celle du fichier charge
            int pos = slot.State == CartState.Playing ? (int)slot.Player.Position.TotalMilliseconds : 0;
            return new CartStatus(slot.State, pos, Math.Max(0, duration - pos), duration);
        }
    }

    private void SetState(Wall? wall, Slot slot, int index, CartState state)
    {
        if (slot.State == state) return;
        slot.State = state;
        if (wall?.Number == 0) CellChanged?.Invoke(index, state);
    }

    private void Loop()
    {
        var events = _audioEvents.Reader;
        while (_running)
        {
            try
            {
                lock (_gate)
                {
                    foreach (var wall in _walls)
                        for (int i = 0; i < wall.Slots.Count; i++)
                            Watch(wall, wall.Slots[i], i);
                    // Carts mis a part : ils vont au bout (ou bouclent), puis leur player redevient libre.
                    for (int k = _detached.Count - 1; k >= 0; k--)
                    {
                        var slot = _detached[k];
                        var ps = slot.Player.State;
                        if (slot.State == CartState.Playing && !(ps is PlayerState.Ended or PlayerState.Error)) continue;
                        if (slot.State == CartState.Playing && slot.Cell is { Loop: true } && ps == PlayerState.Ended && !slot.StopRequested)
                        {
                            LoadCell(null, slot, slot.Cell, slot.Index, slot.PageId);
                            slot.Player.Play();
                            SetState(null, slot, slot.Index, CartState.Playing);
                            continue;
                        }
                        _detached.RemoveAt(k);
                        slot.State = CartState.Empty;
                        slot.Cell = null;
                        slot.PageId = null;
                        _spare.Push(slot);
                    }
                }
                // Latence : on observe les evenements PlayerStarted de nos players, sur notre propre file.
                while (events.TryRead(out var evt))
                {
                    if (evt.Kind == AudioEventKind.PlayerStarted && _byPlayer.TryGetValue(evt.PlayerId, out var s) && s.TriggerTicks != 0)
                        Volatile.Write(ref _lastLatency, (evt.TimestampTicks - s.TriggerTicks) * 1000.0 / Stopwatch.Frequency);
                }
            }
            catch (Exception ex) { _log.LogError(ex, "Cartwall"); }
            Thread.Sleep(10);
        }
    }

    private void Watch(Wall wall, Slot slot, int i)
    {
        var ps = slot.Player.State;
        switch (slot.State)
        {
            case CartState.Loading when ps == PlayerState.Ready:
                SetState(wall, slot, i, CartState.Ready);
                break;
            case CartState.Loading or CartState.Ready when ps == PlayerState.Error:
                SetState(wall, slot, i, CartState.Error);
                RaiseIncident("fichier", $"Cartwall « {slot.Cell?.Label} » : fichier illisible", null);
                break;
            case CartState.Playing when ps is PlayerState.Ended or PlayerState.Error:
                // Termine ou coupe : on recharge pour le prochain appui (ou on boucle).
                if (slot.Cell is { Loop: true } && ps == PlayerState.Ended && !slot.StopRequested) { LoadCell(wall, slot, slot.Cell, i, slot.PageId); slot.Player.Play(); SetState(wall, slot, i, CartState.Playing); }
                else LoadCell(wall, slot, slot.Cell, i, slot.PageId);
                break;
        }
    }

    private void RaiseIncident(string kind, string message, long? entryId)
    {
        _log.LogWarning("Incident {Kind} : {Message}", kind, message);
        Incident?.Invoke(new AutomationIncident(DateTime.UtcNow, kind, message, entryId));
    }

    public void Dispose()
    {
        _running = false;
        _loop.Join(TimeSpan.FromSeconds(1));
        _audioEvents.Dispose();
        foreach (var s in AllSlots().Concat(_spare)) s.Player.Stop();
    }
}
