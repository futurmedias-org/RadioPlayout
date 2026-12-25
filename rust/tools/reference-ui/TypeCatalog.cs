using System.Collections;
using System.Globalization;
using System.Reflection;
using System.Text;
using Avalonia;
using Avalonia.Data;
using Avalonia.Media;
using Avalonia.Metadata;

namespace Radio.ReferenceUi;

/// <summary>
/// Catalogue des types et des proprietes d'Avalonia et de l'application, lu par radio-ui a la place de listes ecrites a la main. Une ligne par fait :
/// <code>
/// enum Nom Valeur=0,Autre=1
/// property numero Proprietaire Nom genre drapeaux(1 = herite, 2 = liee dans les deux sens) defaut
/// type EspaceDeNoms Nom Base CleDeStyle ProprieteDeContenu Nom=numero,...
/// default Type numero|Proprietaire.Nom defaut
/// twoway Type numero (liee dans les deux sens pour ce type seulement : TextBox.Text)
/// events Type Nom,...
/// </code>
/// </summary>
internal static class TypeCatalog
{
    /// <summary>Types internes, mais presents dans l'arbre visuel : l'interieur d'un <c>Viewbox</c>, et la couche du dessus des editeurs d'onde.</summary>
    private static readonly string[] Internals = ["ViewboxContainer", "Overlay", "Layer", "LayerControl"];
    private const BindingFlags Declared = BindingFlags.Public | BindingFlags.DeclaredOnly;

    public static string Describe(params Assembly[] assemblies)
    {
        var types = assemblies.SelectMany(a => a.GetTypes().Where(t => t.IsVisible || Internals.Contains(t.Name))).Where(t => (typeof(AvaloniaObject).IsAssignableFrom(t) || HoldsAttached(t)) && !t.ContainsGenericParameters)
            .OrderBy(Depth).ThenBy(t => t.FullName, StringComparer.Ordinal).ToList();
        var enums = new SortedDictionary<string, Type>(StringComparer.Ordinal);
        var numbers = new Dictionary<object, int>();
        var properties = new StringBuilder();
        var text = new StringBuilder();

        int Number(object key, string owner, string name, Type type, bool inherits, bool twoWay, string defaultValue)
        {
            if (numbers.TryGetValue(key, out int known)) return known;
            int number = numbers[key] = numbers.Count;
            properties.Append(CultureInfo.InvariantCulture, $"property {number} {owner} {name} {Kind(type, enums)} {(inherits ? 1 : 0) + (twoWay ? 2 : 0)} {defaultValue}\n");
            return number;
        }

        foreach (var type in types)
        {
            var members = new List<string>();
            var own = new HashSet<string>();
            foreach (var field in type.GetFields(Declared | BindingFlags.Static).Where(f => typeof(AvaloniaProperty).IsAssignableFrom(f.FieldType)))
            {
                if (field.GetValue(null) is not AvaloniaProperty property) continue;
                string name = field.Name.EndsWith("Property", StringComparison.Ordinal) ? field.Name[..^8] : field.Name;
                own.Add(name);
                members.Add($"{name}={Number(property, property.OwnerType.Name, property.Name, property.PropertyType, property.Inherits, TwoWay(property, property.OwnerType), Default(property, property.OwnerType))}");
            }
            foreach (var property in type.GetProperties(Declared | BindingFlags.Instance).Where(p => p.GetIndexParameters().Length == 0 && !own.Contains(p.Name)))
            {
                bool list = typeof(IEnumerable).IsAssignableFrom(property.PropertyType) && property.PropertyType != typeof(string);
                if (property.SetMethod is not { IsPublic: true } && !list || Inherited(type.BaseType, property.Name)) continue;
                members.Add($"{property.Name}={Number(property, type.Name, property.Name, property.PropertyType, false, false, "?")}");
            }
            string content = type.GetProperties(BindingFlags.Public | BindingFlags.Instance).FirstOrDefault(p => p.GetCustomAttribute<ContentAttribute>(true) is not null)?.Name ?? "-";
            text.Append(CultureInfo.InvariantCulture, $"type {type.Namespace} {type.Name} {type.BaseType!.Name} {StyleKey(type)} {content} {(members.Count == 0 ? "-" : string.Join(',', members))}\n");
            var events = type.GetEvents(Declared | BindingFlags.Instance).Select(e => e.Name).ToList();
            if (events.Count > 0) text.Append(CultureInfo.InvariantCulture, $"events {type.Name} {string.Join(',', events)}\n");
            if (type.BaseType == typeof(AvaloniaObject) || type.BaseType == typeof(object)) continue;
            foreach (var property in AvaloniaPropertyRegistry.Instance.GetRegistered(type).Concat(AvaloniaPropertyRegistry.Instance.GetRegisteredAttached(type)).Distinct())
            {
                if (property.IsDirect) continue;
                // Une propriete d'Avalonia, vue du catalogue de l'application, n'a pas de numero ici : elle est citee par son nom.
                string number = numbers.TryGetValue(property, out int known) ? known.ToString(CultureInfo.InvariantCulture) : $"{property.OwnerType.Name}.{property.Name}";
                string value = Default(property, type);
                if (numbers.ContainsKey(property) && TwoWay(property, type) && !TwoWay(property, property.OwnerType) && !TwoWay(property, type.BaseType)) text.Append(CultureInfo.InvariantCulture, $"twoway {type.Name} {number}\n");
                if (value != Default(property, type.BaseType)) text.Append(CultureInfo.InvariantCulture, $"default {type.Name} {number} {value}\n");
            }
        }

        var header = new StringBuilder();
        foreach (var (name, type) in enums) header.Append(CultureInfo.InvariantCulture, $"enum {name} {string.Join(',', Enum.GetNames(type).Select(n => $"{n}={Convert.ToInt64(Enum.Parse(type, n), CultureInfo.InvariantCulture)}"))}\n");
        return header.Append(properties).Append(text).ToString();
    }

    /// <summary>Classe statique qui ne sert qu'a porter des proprietes attachees (<c>AutomationProperties</c>, <c>KeyboardNavigation</c>).</summary>
    private static bool HoldsAttached(Type type)
        => type is { IsAbstract: true, IsSealed: true } && type.GetFields(Declared | BindingFlags.Static).Any(f => typeof(AvaloniaProperty).IsAssignableFrom(f.FieldType));

    private static bool TwoWay(AvaloniaProperty property, Type? type) => type is not null && property.GetMetadata(type).DefaultBindingMode == BindingMode.TwoWay;

    private static int Depth(Type? type) => type is null ? 0 : 1 + Depth(type.BaseType);

    /// <summary>Vrai si un type parent a deja cette propriete, sous forme de propriete Avalonia ou ordinaire.</summary>
    private static bool Inherited(Type? type, string name)
        => type is not null && (type.GetProperty(name, BindingFlags.Public | BindingFlags.Instance) is not null || type.GetField(name + "Property", BindingFlags.Public | BindingFlags.Static | BindingFlags.FlattenHierarchy) is not null);

    private static string StyleKey(Type type)
    {
        if (!typeof(StyledElement).IsAssignableFrom(type) || type.IsAbstract || type.GetConstructor(Type.EmptyTypes) is null) return type.Name;
        try
        {
            return ((StyledElement)Activator.CreateInstance(type)!).StyleKey.Name;
        }
        catch (Exception e) when (e is TargetInvocationException or InvalidOperationException)
        {
            return type.Name;
        }
    }

    private static string Kind(Type type, SortedDictionary<string, Type> enums)
    {
        type = Nullable.GetUnderlyingType(type) ?? type;
        if (type.IsEnum)
        {
            enums[type.Name] = type;
            return "enum:" + type.Name;
        }
        return type.IsGenericType ? type.Name[..type.Name.IndexOf('`')] + "<" + string.Join('+', type.GetGenericArguments().Select(a => a.Name)) + ">" : type.Name;
    }

    /// <summary>Valeur par defaut en texte : « null », « ? » si elle n'a pas de forme courte.</summary>
    private static string Default(AvaloniaProperty property, Type type)
    {
        if (property.IsDirect) return "?";
        object? value;
        try
        {
            var metadata = property.GetMetadata(type);
            value = metadata.GetType().GetProperty("DefaultValue")?.GetValue(metadata);
        }
        catch (Exception e) when (e is TargetInvocationException or InvalidOperationException)
        {
            return "?";
        }
        return value switch
        {
            null => "null",
            bool b => b ? "True" : "False",
            Enum e => Convert.ToInt64(e, CultureInfo.InvariantCulture).ToString(CultureInfo.InvariantCulture),
            string s => s.Length == 0 ? "\"\"" : s.Contains(' ') || s.Contains('\n') ? "?" : s,
            Thickness t => $"{t.Left.ToString(CultureInfo.InvariantCulture)},{t.Top.ToString(CultureInfo.InvariantCulture)},{t.Right.ToString(CultureInfo.InvariantCulture)},{t.Bottom.ToString(CultureInfo.InvariantCulture)}",
            CornerRadius r => $"{r.TopLeft.ToString(CultureInfo.InvariantCulture)},{r.TopRight.ToString(CultureInfo.InvariantCulture)},{r.BottomRight.ToString(CultureInfo.InvariantCulture)},{r.BottomLeft.ToString(CultureInfo.InvariantCulture)}",
            ISolidColorBrush b => b.Color.ToUInt32().ToString("x8", CultureInfo.InvariantCulture).Insert(0, "#"),
            FontFamily f => f.Name,
            RelativePoint p => p.Unit == RelativeUnit.Relative ? $"{(p.Point.X * 100).ToString(CultureInfo.InvariantCulture)}%,{(p.Point.Y * 100).ToString(CultureInfo.InvariantCulture)}%" : $"{p.Point.X.ToString(CultureInfo.InvariantCulture)},{p.Point.Y.ToString(CultureInfo.InvariantCulture)}",
            TimeSpan t => t.ToString("c", CultureInfo.InvariantCulture),
            IFormattable f when value is double or float or int or uint or long or decimal => f.ToString(null, CultureInfo.InvariantCulture),
            _ => "?",
        };
    }
}
