using System.Text.Json;
using System.Text.Json.Serialization;
using Radio.Contracts;

namespace Radio.Automation.Cartwall;

public enum CartwallMode { Solo = 0, Mix = 1 }

/// <summary>Une cellule de cartwall : quoi jouer, comment l'afficher, comment l'arreter.</summary>
public sealed record CartCell(
    int Index,
    string Label,
    string Color,
    string? FilePath,
    long? MediaItemId,
    int DurationMs,
    CuePointsDto Cues,
    int FadeOutMs = 500,
    bool Loop = false,
    ItemKind Kind = ItemKind.Jingle,
    string? MediaTitle = null)
{
    public bool HasContent => !string.IsNullOrEmpty(FilePath);
    public static CartCell Empty(int index) => new(index, "", "#7A8A99", null, null, 0, new CuePointsDto(0, null, null, null, null, null, null, 0));
}

public sealed class CartPage
{
    public string Id { get; set; } = Guid.NewGuid().ToString("N");
    public string Name { get; set; } = "PAGE";
    public int Columns { get; set; } = 4;
    public int Rows { get; set; } = 3;
    public List<CartCell> Cells { get; set; } = new();

    public int Capacity => Columns * Rows;

    public CartCell Cell(int index) => Cells.FirstOrDefault(c => c.Index == index) ?? CartCell.Empty(index);

    public void Set(CartCell cell)
    {
        Cells.RemoveAll(c => c.Index == cell.Index);
        if (cell.HasContent || !string.IsNullOrEmpty(cell.Label)) Cells.Add(cell);
        Cells.Sort((a, b) => a.Index.CompareTo(b.Index));
    }

    public void Clear(int index) => Cells.RemoveAll(c => c.Index == index);
}

/// <summary>Disposition complete d'un cartwall (par station). JSON versionne.</summary>
public sealed class CartwallLayout
{

    public int Version { get; set; } = 1;
    public CartwallMode Mode { get; set; } = CartwallMode.Solo;
    public int DefaultFadeOutMs { get; set; } = 500;
    public List<CartPage> Pages { get; set; } = new();

    public static CartwallLayout Default(int pages = 2, int columns = 4, int rows = 3)
    {
        var l = new CartwallLayout();
        for (int i = 0; i < pages; i++) l.Pages.Add(new CartPage { Name = i == 0 ? "JINGLES" : $"PAGE {i + 1}", Columns = columns, Rows = rows });
        return l;
    }

    public string ToJson() => JsonSerializer.Serialize(this, AutomationFileJson.Default.CartwallLayout);

    public static CartwallLayout FromJson(string json)
    {
        var l = JsonSerializer.Deserialize(json, AutomationFileJson.Default.CartwallLayout) ?? throw new InvalidDataException("cartwall : JSON vide");
        if (l.Version != 1) throw new InvalidDataException($"cartwall : version {l.Version} non supportee");
        foreach (var p in l.Pages)
        {
            p.Columns = Math.Clamp(p.Columns, 1, 12);
            p.Rows = Math.Clamp(p.Rows, 1, 12);
            p.Cells.RemoveAll(c => c.Index < 0 || c.Index >= p.Capacity);
        }
        return l;
    }

    /// <summary>Raccourci standard d'une cellule : F1-F12 puis Maj+F1-F12 (24 cellules visibles au clavier).</summary>
    public static string? HotkeyFor(int index) => index switch
    {
        < 12 => $"F{index + 1}",
        < 24 => $"Maj+F{index - 11}",
        _ => null,
    };
}
