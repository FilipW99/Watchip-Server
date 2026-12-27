using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Watchip.Core;

namespace Watchip.Controls;

/// <summary>
/// An item's artwork with its titles below. Used as the template of the
/// grids and rows (its data context is the <see cref="Item"/>), so nothing
/// needs data binding.
/// </summary>
public abstract partial class Card : UserControl
{
    readonly Border art;
    readonly Grid artLayers;
    readonly TextBlock title;
    readonly TextBlock subtitle;

    protected Card(double width, double artHeight)
    {
        Width = width;
        artLayers = new Grid();
        art = new Border
        {
            Height = artHeight,
            CornerRadius = new CornerRadius(8),
            Background = Ui.Brush(Ui.Raised),
            Child = artLayers,
        };
        title = new TextBlock { Margin = new Thickness(0, 8, 0, 0), TextTrimming = TextTrimming.CharacterEllipsis, MaxLines = 1 };
        subtitle = Ui.MutedText("", 12);
        var panel = new StackPanel();
        panel.Children.Add(art);
        panel.Children.Add(title);
        panel.Children.Add(subtitle);
        Content = panel;
        DataContextChanged += (_, e) =>
        {
            if (e.NewValue is Item item) Show(item);
        };
    }

    /// <summary>Shows <paramref name="item"/>; also called directly when the card isn't in a list.</summary>
    public void Show(Item item)
    {
        artLayers.Children.Clear();
        var api = App.State.Session?.Api;
        var image = api == null ? null : Picture(api, item);
        var (top, bottom) = Titles(item);
        if (image != null)
        {
            artLayers.Children.Add(new Image { Source = image, Stretch = Stretch.UniformToFill });
        }
        else
        {
            artLayers.Children.Add(new TextBlock
            {
                Text = top,
                TextWrapping = TextWrapping.Wrap,
                TextAlignment = TextAlignment.Center,
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center,
                Margin = new Thickness(12),
            });
        }
        if (item.IsWatched) artLayers.Children.Add(Ui.WatchedBadge());
        if (Format.ProgressFraction(item) is { } fraction) artLayers.Children.Add(Ui.ProgressLine(fraction));
        title.Text = top;
        subtitle.Text = bottom ?? "";
        subtitle.Visibility = bottom == null ? Visibility.Collapsed : Visibility.Visible;
        AutomationProperties.SetName(this, bottom == null ? top : $"{top}, {bottom}");
    }

    protected abstract ImageSource? Picture(WatchipApi api, Item item);

    protected abstract (string Top, string? Bottom) Titles(Item item);
}

/// <summary>A poster (2:3): movies, shows and seasons.</summary>
public sealed partial class PosterCard : Card
{
    public PosterCard() : base(160, 240) { }

    protected override ImageSource? Picture(WatchipApi api, Item item) => Ui.Image(api.ImageUrl(item.PosterPath, "w342"), 160);

    protected override (string, string?) Titles(Item item) => (Format.CardTitle(item), Format.CardSubtitle(item));
}

/// <summary>A 16:9 picture: episodes and Continue watching.</summary>
public sealed partial class WideCard : Card
{
    public WideCard() : base(288, 162) { }

    protected override ImageSource? Picture(WatchipApi api, Item item) =>
        Ui.Image(api.ImageUrl(item.StillPath, "w500") ?? api.ImageUrl(item.BackdropPath, "w780"), 288);

    protected override (string, string?) Titles(Item item) => item.Kind == "episode"
        ? (item.ShowTitle ?? item.Title, Format.EpisodeTitle(item))
        : (item.Title, item.Year?.ToString(System.Globalization.CultureInfo.InvariantCulture));
}
