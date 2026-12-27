using Microsoft.UI;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.UI;

namespace Watchip.Controls;

/// <summary>Small helpers for building the app's pieces in code.</summary>
public static class Ui
{
    public static readonly Color Background = Color.FromArgb(255, 0x0E, 0x10, 0x14);
    public static readonly Color Raised = Color.FromArgb(255, 0x17, 0x1A, 0x21);
    public static readonly Color Accent = Color.FromArgb(255, 0x2E, 0xD3, 0xB7);
    public static readonly Color AccentInk = Color.FromArgb(255, 0x06, 0x2A, 0x24);
    public static readonly Color Muted = Color.FromArgb(255, 0x9A, 0xA1, 0xAD);
    public static readonly Color Danger = Color.FromArgb(255, 0xFF, 0x6B, 0x6B);

    public static SolidColorBrush Brush(Color color) => new(color);

    /// <summary>Segoe Fluent Icons on Windows 11, Segoe MDL2 Assets on Windows 10: both have these code points.</summary>
    public static readonly FontFamily IconFont = new("Segoe Fluent Icons,Segoe MDL2 Assets");

    public static class Glyph
    {
        public const string Play = "\uE768";
        public const string Pause = "\uE769";
        public const string Previous = "\uE892";
        public const string Next = "\uE893";
        public const string Back = "\uE72B";
        public const string Undo = "\uE7A7";
        public const string Redo = "\uE7A6";
        public const string Volume = "\uE767";
        public const string Mute = "\uE74F";
        public const string Subtitles = "\uE7F0";
        public const string Audio = "\uE8D6";
        public const string FullScreen = "\uE740";
        public const string BackToWindow = "\uE73F";
        public const string MiniPlayer = "\uE93A";
        public const string Search = "\uE721";
        public const string Settings = "\uE713";
        public const string Home = "\uE80F";
        public const string Video = "\uE714";
        public const string Library = "\uE8F1";
        public const string Delete = "\uE74D";
        public const string Check = "\uE73E";
        public const string Refresh = "\uE72C";
        public const string Sync = "\uE895";
        public const string Clock = "\uE917";
        public const string Tv = "\uE7F4";
        public const string Link = "\uE71B";
        public const string Contact = "\uE77B";
        public const string SwitchUser = "\uE748";
        public const string Forward = "\uE72A";
        public const string Globe = "\uE774";
    }

    public static FontIcon Icon(string glyph, double size = 16) => new() { Glyph = glyph, FontFamily = IconFont, FontSize = size };

    public static TextBlock Text(string text, string? style = null, double? size = null)
    {
        var block = new TextBlock { Text = text, TextTrimming = TextTrimming.CharacterEllipsis };
        if (style != null && Application.Current.Resources.TryGetValue(style, out var found) && found is Style s) block.Style = s;
        if (size is { } fontSize) block.FontSize = fontSize;
        return block;
    }

    public static TextBlock MutedText(string text, double size = 13) => new()
    {
        Text = text,
        Foreground = Brush(Muted),
        FontSize = size,
        TextTrimming = TextTrimming.CharacterEllipsis,
    };

    /// <summary>Artwork from the server, decoded at the size it's shown (so a library of posters stays light).</summary>
    public static BitmapImage? Image(string? url, int decodeWidth)
    {
        if (url == null || !Uri.TryCreate(url, UriKind.Absolute, out var uri)) return null;
        return new BitmapImage { UriSource = uri, DecodePixelWidth = decodeWidth, DecodePixelType = DecodePixelType.Logical };
    }

    /// <summary>The round teal check on watched items.</summary>
    public static Border WatchedBadge() => new()
    {
        Width = 22,
        Height = 22,
        CornerRadius = new CornerRadius(11),
        Background = Brush(Accent),
        HorizontalAlignment = HorizontalAlignment.Right,
        VerticalAlignment = VerticalAlignment.Top,
        Margin = new Thickness(6),
        Child = new FontIcon
        {
            Glyph = Glyph.Check,
            FontFamily = IconFont,
            FontSize = 12,
            FontWeight = FontWeights.Bold,
            Foreground = Brush(AccentInk),
        },
    };

    /// <summary>How far into an item the user is, along the bottom of its artwork.</summary>
    public static Grid ProgressLine(double fraction)
    {
        var grid = new Grid { Height = 4, VerticalAlignment = VerticalAlignment.Bottom, Background = new SolidColorBrush(Color.FromArgb(0x99, 0, 0, 0)) };
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(Math.Max(fraction, 0.02), GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(Math.Max(1 - fraction, 0), GridUnitType.Star) });
        grid.Children.Add(new Border { Background = Brush(Accent) });
        return grid;
    }

    public static Button AccentButton(string text, string? glyph = null)
    {
        var button = PlainButton(text, glyph);
        if (Application.Current.Resources.TryGetValue("AccentButtonStyle", out var style) && style is Style s) button.Style = s;
        return button;
    }

    public static Button PlainButton(string text, string? glyph = null)
    {
        object content = text;
        if (glyph != null)
        {
            var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            row.Children.Add(Icon(glyph, 14));
            row.Children.Add(new TextBlock { Text = text });
            content = row;
        }
        return new Button { Content = content, Padding = new Thickness(16, 8, 16, 8) };
    }

    /// <summary>A spinner with a line of text, while something loads.</summary>
    public static StackPanel Loading(string text = "Loading…")
    {
        var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 12, Margin = new Thickness(0, 24, 0, 0) };
        row.Children.Add(new ProgressRing { IsActive = true, Width = 20, Height = 20 });
        row.Children.Add(MutedText(text, 14));
        return row;
    }

    /// <summary>What went wrong, with a button to try again.</summary>
    public static StackPanel Error(string message, Action retry)
    {
        var panel = new StackPanel { Spacing = 12, Margin = new Thickness(0, 24, 0, 0), MaxWidth = 560, HorizontalAlignment = HorizontalAlignment.Left };
        panel.Children.Add(new TextBlock { Text = message, Foreground = Brush(Danger), TextWrapping = TextWrapping.Wrap });
        var button = PlainButton("Try again", Glyph.Refresh);
        button.Click += (_, _) => retry();
        panel.Children.Add(button);
        return panel;
    }
}
