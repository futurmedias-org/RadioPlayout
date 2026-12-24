using System.Globalization;
using System.Xml.Linq;
using Radio.Contracts;

namespace Radio.Automation.Actions;

/// <summary>Une action de playout. Immuable ; la serialisation XML et la syntaxe texte sont dans <see cref="ActionList"/>.</summary>
public abstract record PlayoutAction
{
    public abstract string Kind { get; }
}

/// <summary>Insere un element (par identifiant de mediatheque ou par chemin) ; Hard / Soft = heure nominale de l'evenement + OffsetSeconds.</summary>
public sealed record InsertMediaAction(long? MediaItemId, string? FilePath, InsertPosition Position = InsertPosition.Next, EntryTiming Timing = EntryTiming.Normal, int OffsetSeconds = 0) : PlayoutAction
{
    public override string Kind => "InsertMedia";
}

/// <summary>Insere Count elements tires d'une source (categorie / dossier virtuel) selon les regles de rotation.</summary>
public sealed record InsertFromSourceAction(int? CategoryId, int? VirtualFolderId, int Count = 1, InsertPosition Position = InsertPosition.Next, EntryTiming Timing = EntryTiming.Normal, int OffsetSeconds = 0) : PlayoutAction
{
    public override string Kind => "InsertFromSource";
}

/// <summary>
/// Insere une liste de log separee (ecran pub H15, H45…) : les lignes planifiees de la liste pour l'heure nominale de
/// l'evenement. La premiere ligne porte Timing / heure nominale + OffsetSeconds ; les suivantes s'enchainent.
/// </summary>
public sealed record InsertListAction(string List, InsertPosition Position = InsertPosition.Next, EntryTiming Timing = EntryTiming.Normal, int OffsetSeconds = 0) : PlayoutAction
{
    public override string Kind => "InsertList";
}

/// <summary>Insere un element « extraits à venir » : les hooks des Count prochains titres, montes a la volee par l'automation (ADR-0029).</summary>
public sealed record InsertHookAction(int Count = 3, InsertPosition Position = InsertPosition.Next, EntryTiming Timing = EntryTiming.Normal, int OffsetSeconds = 0) : PlayoutAction
{
    public override string Kind => "InsertHook";
}

public sealed record PlayNextAction : PlayoutAction { public override string Kind => "PlayNext"; }

public sealed record FadeAction(double? Seconds = null) : PlayoutAction { public override string Kind => "Fade"; }

public sealed record StopAction(bool Fade = true) : PlayoutAction { public override string Kind => "Stop"; }

public sealed record SkipNextAction : PlayoutAction { public override string Kind => "SkipNext"; }

/// <summary>Reprise a l'heure courante (apres un direct, un silence...).</summary>
public sealed record ResumeAction : PlayoutAction { public override string Kind => "Resume"; }

public sealed record SetModeAction(PlayoutMode Mode) : PlayoutAction { public override string Kind => "SetMode"; }

/// <summary>Declenche une cellule du cartwall (page par nom ou identifiant, cellule 0..n). Cote studio seulement.</summary>
public sealed record TriggerCartAction(string? Page, int Index) : PlayoutAction { public override string Kind => "TriggerCart"; }

public sealed record StopCartsAction(bool Fade = true) : PlayoutAction { public override string Kind => "StopCarts"; }

/// <summary>Ecrit dans le journal / les incidents. Level : Info | Warning | Error.</summary>
public sealed record LogAction(string Level, string Message) : PlayoutAction { public override string Kind => "Log"; }

/// <summary>Execute une liste d'actions nommee (profondeur limitee, boucles refusees).</summary>
public sealed record RunListAction(string Name) : PlayoutAction { public override string Kind => "RunList"; }

/// <summary>
/// Liste ordonnee d'actions. Format XML versionne :
/// &lt;ActionList version="1" name="..."&gt;&lt;InsertMedia mediaItemId="12" position="Next" timing="Hard" offsetSeconds="0"/&gt;&lt;PlayNext/&gt;...&lt;/ActionList&gt;
/// Syntaxe texte equivalente (CLI, REST) : "InsertMedia id=12 position=Next timing=Hard; PlayNext; SetMode mode=Auto".
/// </summary>
public sealed class ActionList
{
    public const int Version = 1;

    public ActionList(string? name = null, IEnumerable<PlayoutAction>? actions = null)
    {
        Name = name;
        Actions = actions?.ToList() ?? new List<PlayoutAction>();
    }

    public string? Name { get; set; }
    public List<PlayoutAction> Actions { get; }

    public static ActionList Empty => new();

    // ------------------------------------------------------------------
    // XML
    // ------------------------------------------------------------------

    public string ToXml() => ToXElement().ToString(SaveOptions.None);

    public XElement ToXElement()
    {
        var root = new XElement("ActionList", new XAttribute("version", Version));
        if (!string.IsNullOrEmpty(Name)) root.Add(new XAttribute("name", Name));
        foreach (var a in Actions) root.Add(ToXElement(a));
        return root;
    }

    public static XElement ToXElement(PlayoutAction a)
    {
        var e = new XElement(a.Kind);
        void Attr(string name, object? value)
        {
            if (value is null) return;
            string s = value switch
            {
                bool b => b ? "true" : "false",
                double d => d.ToString(CultureInfo.InvariantCulture),
                Enum en => en.ToString(),
                _ => Convert.ToString(value, CultureInfo.InvariantCulture) ?? "",
            };
            e.Add(new XAttribute(name, s));
        }
        switch (a)
        {
            case InsertMediaAction m: Attr("mediaItemId", m.MediaItemId); Attr("filePath", m.FilePath); Attr("position", m.Position); Attr("timing", m.Timing); if (m.OffsetSeconds != 0) Attr("offsetSeconds", m.OffsetSeconds); break;
            case InsertFromSourceAction s: Attr("categoryId", s.CategoryId); Attr("virtualFolderId", s.VirtualFolderId); Attr("count", s.Count); Attr("position", s.Position); Attr("timing", s.Timing); if (s.OffsetSeconds != 0) Attr("offsetSeconds", s.OffsetSeconds); break;
            case InsertListAction il: Attr("list", il.List); Attr("position", il.Position); Attr("timing", il.Timing); if (il.OffsetSeconds != 0) Attr("offsetSeconds", il.OffsetSeconds); break;
            case InsertHookAction ih: Attr("count", ih.Count); Attr("position", ih.Position); Attr("timing", ih.Timing); if (ih.OffsetSeconds != 0) Attr("offsetSeconds", ih.OffsetSeconds); break;
            case FadeAction f: Attr("seconds", f.Seconds); break;
            case StopAction st: Attr("fade", st.Fade); break;
            case SetModeAction sm: Attr("mode", sm.Mode); break;
            case TriggerCartAction tc: Attr("page", tc.Page); Attr("index", tc.Index); break;
            case StopCartsAction sc: Attr("fade", sc.Fade); break;
            case LogAction l: Attr("level", l.Level); Attr("message", l.Message); break;
            case RunListAction r: Attr("name", r.Name); break;
        }
        return e;
    }

    public static ActionList FromXml(string xml) => FromXElement(XElement.Parse(xml));

    public static ActionList FromXElement(XElement root)
    {
        if (root.Name.LocalName != "ActionList") throw new FormatException($"Racine attendue : ActionList, trouvé : {root.Name.LocalName}");
        int version = (int?)root.Attribute("version") ?? 1;
        if (version > Version) throw new FormatException($"Version de liste d'actions {version} non prise en charge (max {Version})");
        var list = new ActionList((string?)root.Attribute("name"));
        foreach (var e in root.Elements()) list.Actions.Add(FromXElementAction(e));
        return list;
    }

    public static PlayoutAction FromXElementAction(XElement e)
    {
        string? S(string n) => (string?)e.Attribute(n);
        int? I(string n) => (string?)e.Attribute(n) is { } v ? int.Parse(v, CultureInfo.InvariantCulture) : null;
        long? L(string n) => (string?)e.Attribute(n) is { } v ? long.Parse(v, CultureInfo.InvariantCulture) : null;
        double? D(string n) => (string?)e.Attribute(n) is { } v ? double.Parse(v, CultureInfo.InvariantCulture) : null;
        bool B(string n, bool def) => (string?)e.Attribute(n) is { } v ? v.Equals("true", StringComparison.OrdinalIgnoreCase) || v == "1" : def;
        return Build(e.Name.LocalName, S, I, L, D, B);
    }

    private static PlayoutAction Build(string kind, Func<string, string?> S, Func<string, int?> I, Func<string, long?> L, Func<string, double?> D, Func<string, bool, bool> B)
    {
        // Les enums passent par des lectures de chaine (une seule fabrique pour XML et texte).
        T En<T>(string n, T def) where T : struct, Enum => S(n) is { } v ? (Enum.TryParse<T>(v, true, out var r) ? r : throw new FormatException($"{kind} : valeur {n}={v} invalide")) : def;
        switch (kind.ToLowerInvariant())
        {
            case "insertmedia":
            {
                var a = new InsertMediaAction(L("mediaItemId") ?? L("id"), S("filePath") ?? S("file"), En("position", InsertPosition.Next), En("timing", EntryTiming.Normal), I("offsetSeconds") ?? I("offset") ?? 0);
                if (a.MediaItemId is null && string.IsNullOrEmpty(a.FilePath)) throw new FormatException("InsertMedia : mediaItemId ou filePath obligatoire");
                return a;
            }
            case "insertfromsource":
            {
                var a = new InsertFromSourceAction(I("categoryId") ?? I("category"), I("virtualFolderId") ?? I("folder"), I("count") ?? 1, En("position", InsertPosition.Next), En("timing", EntryTiming.Normal), I("offsetSeconds") ?? I("offset") ?? 0);
                if (a.Count is < 1 or > 50) throw new FormatException("InsertFromSource : count entre 1 et 50");
                return a;
            }
            case "insertlist":
            {
                string list = S("list") ?? S("name") ?? throw new FormatException("InsertList : list obligatoire (code de la liste de log)");
                return new InsertListAction(list, En("position", InsertPosition.Next), En("timing", EntryTiming.Normal), I("offsetSeconds") ?? I("offset") ?? 0);
            }
            case "inserthook":
            {
                var a = new InsertHookAction(I("count") ?? 3, En("position", InsertPosition.Next), En("timing", EntryTiming.Normal), I("offsetSeconds") ?? I("offset") ?? 0);
                if (a.Count is < 1 or > 10) throw new FormatException("InsertHook : count entre 1 et 10");
                return a;
            }
            case "playnext": return new PlayNextAction();
            case "fade": return new FadeAction(D("seconds"));
            case "stop": return new StopAction(B("fade", true));
            case "skipnext": return new SkipNextAction();
            case "resume": return new ResumeAction();
            case "setmode": return new SetModeAction(S("mode") is { } m ? (Enum.TryParse<PlayoutMode>(m, true, out var pm) ? pm : throw new FormatException($"SetMode : mode {m} inconnu")) : throw new FormatException("SetMode : mode obligatoire"));
            case "triggercart": return new TriggerCartAction(S("page"), I("index") ?? throw new FormatException("TriggerCart : index obligatoire"));
            case "stopcarts": return new StopCartsAction(B("fade", true));
            case "log": return new LogAction(S("level") ?? "Info", S("message") ?? "");
            case "runlist": return new RunListAction(S("name") ?? throw new FormatException("RunList : name obligatoire"));
            default: throw new FormatException($"Action inconnue : {kind}");
        }
    }

    // ------------------------------------------------------------------
    // Syntaxe texte : "Kind cle=valeur cle2=\"valeur avec espaces\"; Kind2 ..."
    // ------------------------------------------------------------------

    public static ActionList ParseText(string text, string? name = null)
    {
        var list = new ActionList(name);
        foreach (var raw in SplitStatements(text))
        {
            string stmt = raw.Trim();
            if (stmt.Length == 0) continue;
            var tokens = Tokenize(stmt);
            string kind = tokens[0];
            var attrs = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (var t in tokens.Skip(1))
            {
                int eq = t.IndexOf('=');
                if (eq <= 0) throw new FormatException($"{kind} : paramètre « {t} » attendu sous la forme cle=valeur");
                attrs[t[..eq]] = t[(eq + 1)..];
            }
            string? S(string n) => attrs.GetValueOrDefault(n);
            int? I(string n) => S(n) is { } v ? int.Parse(v, CultureInfo.InvariantCulture) : null;
            long? L(string n) => S(n) is { } v ? long.Parse(v, CultureInfo.InvariantCulture) : null;
            double? D(string n) => S(n) is { } v ? double.Parse(v, CultureInfo.InvariantCulture) : null;
            bool B(string n, bool def) => S(n) is { } v ? v.Equals("true", StringComparison.OrdinalIgnoreCase) || v == "1" : def;
            list.Actions.Add(Build(kind, S, I, L, D, B));
        }
        return list;
    }

    public string ToText() => string.Join("; ", Actions.Select(a =>
    {
        var e = ToXElement(a);
        var parts = new List<string> { e.Name.LocalName };
        foreach (var at in e.Attributes()) parts.Add(at.Value.Contains(' ') ? $"{at.Name.LocalName}=\"{at.Value}\"" : $"{at.Name.LocalName}={at.Value}");
        return string.Join(' ', parts);
    }));

    private static IEnumerable<string> SplitStatements(string text)
    {
        var sb = new System.Text.StringBuilder();
        bool quoted = false;
        foreach (char c in text)
        {
            if (c == '"') quoted = !quoted;
            if ((c == ';' || c == '\n') && !quoted) { yield return sb.ToString(); sb.Clear(); continue; }
            sb.Append(c);
        }
        yield return sb.ToString();
    }

    private static List<string> Tokenize(string stmt)
    {
        var tokens = new List<string>();
        var sb = new System.Text.StringBuilder();
        bool quoted = false;
        foreach (char c in stmt)
        {
            if (c == '"') { quoted = !quoted; continue; }
            if (char.IsWhiteSpace(c) && !quoted) { if (sb.Length > 0) { tokens.Add(sb.ToString()); sb.Clear(); } continue; }
            sb.Append(c);
        }
        if (sb.Length > 0) tokens.Add(sb.ToString());
        if (tokens.Count == 0) throw new FormatException("Action vide");
        return tokens;
    }

    public override string ToString() => $"{Name ?? "(sans nom)"} : {Actions.Count} action(s)";
}
