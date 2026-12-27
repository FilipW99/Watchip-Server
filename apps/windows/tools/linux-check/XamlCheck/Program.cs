// Checks WinUI XAML against the WinUI projection's metadata: element types,
// attributes (properties, events, attached properties), enum values, Setter
// properties, event handlers in the code-behind, and StaticResource keys.
using System.Reflection;
using System.Xml.Linq;

var appDir = args[0];          // project dir with .xaml files
var appDll = args[1];          // compiled app (stub build) for handler checks
var refDirs = args.Skip(2).ToArray();

var paths = new List<string>();
foreach (var d in refDirs) paths.AddRange(Directory.GetFiles(d, "*.dll"));
paths.AddRange(Directory.GetFiles(System.Runtime.InteropServices.RuntimeEnvironment.GetRuntimeDirectory(), "*.dll"));
paths.Add(appDll);
var byName = new Dictionary<string, string>();
foreach (var p in paths) byName.TryAdd(Path.GetFileName(p), p);
var mlc = new MetadataLoadContext(new PathAssemblyResolver(byName.Values), "System.Private.CoreLib");
var asms = byName.Values.Select(p => { try { return mlc.LoadFromAssemblyPath(p); } catch { return null; } }).Where(a => a != null).ToList();
var app = mlc.LoadFromAssemblyPath(appDll);

var types = new Dictionary<string, Type>();
foreach (var a in asms)
{
    Type[] ts;
    try { ts = a!.GetTypes(); } catch (ReflectionTypeLoadException e) { ts = e.Types.Where(t => t != null).ToArray()!; }
    foreach (var t in ts) if (t.FullName != null) types.TryAdd(t.FullName, t);
}
string[] xamlNs = ["Microsoft.UI.Xaml", "Microsoft.UI.Xaml.Controls", "Microsoft.UI.Xaml.Controls.Primitives", "Microsoft.UI.Xaml.Media",
    "Microsoft.UI.Xaml.Media.Animation", "Microsoft.UI.Xaml.Media.Imaging", "Microsoft.UI.Xaml.Shapes", "Microsoft.UI.Xaml.Documents",
    "Microsoft.UI.Xaml.Input", "Microsoft.UI.Xaml.Data", "Microsoft.UI.Xaml.Automation", "Microsoft.UI.Xaml.Media.Media3D", "Windows.UI"];
XNamespace X = "http://schemas.microsoft.com/winfx/2006/xaml";
const string Default = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";

// Theme resource keys from WinUI's generic.xaml.
var themeKeys = new HashSet<string>();
var generic = Directory.GetFiles(refDirs[0], "generic.xaml", SearchOption.AllDirectories).FirstOrDefault()
    ?? Directory.GetFiles(Path.GetDirectoryName(refDirs[0])!, "generic.xaml", SearchOption.AllDirectories).FirstOrDefault();
if (generic != null)
    foreach (var el in XDocument.Load(generic).Descendants())
        if (el.Attribute(X + "Key") is { } k) themeKeys.Add(k.Value);
Console.WriteLine($"theme keys: {themeKeys.Count}");

var appKeys = new HashSet<string>();
var files = Directory.GetFiles(appDir, "*.xaml", SearchOption.AllDirectories).Where(f => !f.Contains("/obj/") && !f.Contains("/bin/")).ToList();
foreach (var f in files)
    foreach (var el in XDocument.Load(f).Descendants())
        if (el.Attribute(X + "Key") is { } k) appKeys.Add(k.Value);

int problems = 0;
void Report(string file, XObject o, string msg)
{
    var line = (o as System.Xml.IXmlLineInfo)?.LineNumber ?? 0;
    Console.WriteLine($"{Path.GetFileName(file)}:{line}: {msg}");
    problems++;
}

Type? Resolve(XName name, Dictionary<string, string> usings)
{
    if (name.NamespaceName == Default)
    {
        foreach (var ns in xamlNs) if (types.TryGetValue(ns + "." + name.LocalName, out var t)) return t;
        return null;
    }
    if (usings.TryGetValue(name.NamespaceName, out var clr)) return types.GetValueOrDefault(clr + "." + name.LocalName);
    return null;
}

IEnumerable<Type> Chain(Type t) { for (var c = t; c != null; c = c.BaseType) yield return c; }
PropertyInfo? Prop(Type t, string n) => Chain(t).Select(c => c.GetProperty(n, BindingFlags.Public | BindingFlags.Instance | BindingFlags.DeclaredOnly)).FirstOrDefault(p => p != null);
EventInfo? Event(Type t, string n) => Chain(t).Select(c => c.GetEvent(n, BindingFlags.Public | BindingFlags.Instance | BindingFlags.DeclaredOnly)).FirstOrDefault(p => p != null);
bool Attached(Type owner, string n) => Chain(owner).Any(c => c.GetProperty(n + "Property", BindingFlags.Public | BindingFlags.Static | BindingFlags.DeclaredOnly) != null
    || c.GetMethod("Set" + n, BindingFlags.Public | BindingFlags.Static | BindingFlags.DeclaredOnly) != null);

void CheckValue(string file, XObject o, Type? propType, string value)
{
    if (propType == null || value.StartsWith("{")) return;
    if (propType.IsEnum)
    {
        var names = propType.GetEnumNames();
        foreach (var part in value.Split(',', StringSplitOptions.TrimEntries))
            if (!names.Contains(part)) Report(file, o, $"'{value}' isn't a {propType.Name} ({string.Join(", ", names)})");
    }
    if (propType.FullName == "System.Boolean" && value != "True" && value != "False" && value != "true" && value != "false")
        Report(file, o, $"'{value}' isn't a bool");
}

foreach (var file in files)
{
    var doc = XDocument.Load(file, LoadOptions.SetLineInfo);
    var usings = new Dictionary<string, string>();
    foreach (var a in doc.Root!.DescendantsAndSelf().SelectMany(e => e.Attributes()).Where(a => a.IsNamespaceDeclaration && a.Value.StartsWith("using:")))
        usings[a.Value] = a.Value["using:".Length..];
    var clsName = doc.Root.Attribute(X + "Class")?.Value;
    var cls = clsName == null ? null : app.GetType(clsName);
    if (clsName != null && cls == null) Report(file, doc.Root, $"x:Class {clsName} not in the app");

    foreach (var el in doc.Root.DescendantsAndSelf())
    {
        var local = el.Name.LocalName;
        if (el.Name.Namespace == X) continue;
        if (local.Contains('.'))
        {
            // Property element: Owner.Property
            var parts = local.Split('.');
            var owner = Resolve(XName.Get(parts[0], el.Name.NamespaceName), usings);
            if (owner == null) { Report(file, el, $"unknown type {parts[0]}"); continue; }
            if (Prop(owner, parts[1]) == null && !Attached(owner, parts[1])) Report(file, el, $"{owner.Name} has no property {parts[1]}");
            continue;
        }
        var type = Resolve(el.Name, usings);
        if (type == null) { Report(file, el, $"unknown element {el.Name}"); continue; }
        if (type.IsAbstract && !type.IsSealed && el != doc.Root && type.GetConstructors().Length == 0) Report(file, el, $"{type.Name} can't be created");

        // Direct children need a content property (or a collection, as in a ResourceDictionary).
        var directChildren = el.Elements().Where(c => !c.Name.LocalName.Contains('.') && c.Name.Namespace != X).ToList();
        if (directChildren.Count > 0 && el != doc.Root || (el == doc.Root && directChildren.Count > 0 && type.Name is not ("Application")))
        {
            var content = Chain(type).SelectMany(c => c.GetCustomAttributesData())
                .FirstOrDefault(a => a.AttributeType.Name == "ContentPropertyAttribute");
            var isCollection = Chain(type).Any(c => c.GetInterfaces().Any(i => i.Name.StartsWith("IList") || i.Name.StartsWith("IDictionary")));
            if (content == null && !isCollection) Report(file, el, $"{type.Name} takes no content ({directChildren.Count} children)");
            else if (content != null)
            {
                var propName = content.NamedArguments.FirstOrDefault(n => n.MemberName == "Name").TypedValue.Value as string;
                var cp = propName == null ? null : Prop(type, propName);
                var many = cp != null && cp.PropertyType.GetInterfaces().Concat([cp.PropertyType]).Any(i => i.Name.StartsWith("IList") || i.Name.StartsWith("ICollection"));
                if (directChildren.Count > 1 && !many) Report(file, el, $"{type.Name}.{propName} takes one child, has {directChildren.Count}");
            }
        }

        foreach (var attr in el.Attributes())
        {
            if (attr.IsNamespaceDeclaration || attr.Name.Namespace == X || attr.Name.NamespaceName.StartsWith("http://schemas.openxmlformats.org")) continue;
            var name = attr.Name.LocalName;
            if (name.Contains('.'))
            {
                var parts = name.Split('.');
                var owner = Resolve(XName.Get(parts[0], Default), usings);
                if (owner == null) { Report(file, attr, $"unknown owner {parts[0]}"); continue; }
                if (!Attached(owner, parts[1]) && Prop(owner, parts[1]) == null) Report(file, attr, $"{owner.Name}.{parts[1]} isn't an attached property");
                else
                {
                    var getter = Chain(owner).Select(c => c.GetMethod("Get" + parts[1], BindingFlags.Public | BindingFlags.Static | BindingFlags.DeclaredOnly)).FirstOrDefault(m => m != null);
                    CheckValue(file, attr, getter?.ReturnType, attr.Value);
                }
                continue;
            }
            var prop = Prop(type, name);
            if (prop != null) { CheckValue(file, attr, prop.PropertyType, attr.Value); continue; }
            var ev = Event(type, name);
            if (ev != null)
            {
                if (cls != null && !Chain(cls).Any(c => c.GetMethods(BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public | BindingFlags.DeclaredOnly).Any(m => m.Name == attr.Value)))
                    Report(file, attr, $"handler {attr.Value} not found in {cls.Name}");
                continue;
            }
            Report(file, attr, $"{type.Name} has no property or event {name}");
        }
        // Setter Property against the Style's TargetType.
        if (local == "Setter" && el.Attribute("Property") is { } sp)
        {
            var style = el.Ancestors().FirstOrDefault(a => a.Name.LocalName == "Style");
            var target = style?.Attribute("TargetType")?.Value;
            var tt = target == null ? null : Resolve(XName.Get(target, Default), usings);
            if (tt == null) Report(file, el, $"Style TargetType {target} unknown");
            else if (sp.Value.Contains('.'))
            {
                var parts = sp.Value.Split('.');
                var owner = Resolve(XName.Get(parts[0], Default), usings);
                if (owner == null || !Attached(owner, parts[1])) Report(file, el, $"setter {sp.Value} isn't attached");
            }
            else if (Prop(tt, sp.Value) is not { } p) Report(file, el, $"{tt.Name} has no property {sp.Value}");
            else if (el.Attribute("Value") is { } v) CheckValue(file, el, p.PropertyType, v.Value);
        }
        if (el.Attribute("TargetType") is { } ttAttr && Resolve(XName.Get(ttAttr.Value, Default), usings) == null)
            Report(file, el, $"TargetType {ttAttr.Value} unknown");
    }
    // StaticResource / ThemeResource keys.
    foreach (var attr in doc.Descendants().SelectMany(e => e.Attributes()))
    {
        var m = System.Text.RegularExpressions.Regex.Match(attr.Value, @"^\{(StaticResource|ThemeResource) (\w+)\}$");
        if (m.Success && !appKeys.Contains(m.Groups[2].Value) && !themeKeys.Contains(m.Groups[2].Value))
            Report(file, attr, $"resource {m.Groups[2].Value} not found");
    }
}
Console.WriteLine(problems == 0 ? "XAML OK" : $"{problems} problems");
return problems == 0 ? 0 : 1;
