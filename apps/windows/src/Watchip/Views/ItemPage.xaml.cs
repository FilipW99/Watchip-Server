using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Navigation;
using Watchip.Controls;
using Watchip.Core;

namespace Watchip.Views;

/// <summary>
/// A movie, show, season or episode: artwork, what it is, Play or Resume,
/// and its seasons or episodes. An episode's page lists the show's other
/// episodes, starting with its own season.
/// </summary>
public sealed partial class ItemPage : Page, IRefreshable
{
    const double Side = 36;
    const double TextWidth = 900;

    long id;
    ItemDetail? detail;
    int loads;
    Button? primary;

    // An episode's page: the show's seasons and the episodes of the season shown.
    List<Item> seasons = [];
    long? shownSeason;
    List<Item>? seasonEpisodes;
    StackPanel? episodesPanel;

    public ItemPage()
    {
        InitializeComponent();
        Scroller.SizeChanged += (_, _) => FitEpisodeList();
    }

    /// <summary>The list of episode rows on the page, if any (see <see cref="EpisodeList"/>).</summary>
    StackPanel? episodeList;

    static WatchipApi? Api => App.State.Session?.Api;

    protected override void OnNavigatedTo(NavigationEventArgs e)
    {
        id = (long)e.Parameter;
        Refresh();
    }

    /// <summary>Loads the item again, so progress and watched marks are current.</summary>
    public async void Refresh()
    {
        if (Api is not { } api) return;
        var load = ++loads;
        Status.Children.Clear();
        if (detail == null) Status.Children.Add(Ui.Loading());
        try
        {
            var fresh = await api.Item(id);
            if (load != loads) return;
            Status.Children.Clear();
            var first = detail == null;
            detail = fresh;
            Show(fresh);
            if (first && fresh.Item.Kind == "episode") _ = LoadSeasons(fresh.Item);
            else if (fresh.Item.Kind == "episode" && shownSeason != null) _ = LoadSeasonEpisodes(shownSeason.Value);
        }
        catch (ApiException ex)
        {
            if (load != loads) return;
            Status.Children.Clear();
            if (detail == null) Status.Children.Add(Ui.Error(ex.Message, Refresh));
        }
    }

    void Show(ItemDetail detail)
    {
        var item = detail.Item;
        Body.Children.Clear();
        episodesPanel = null;

        var backdrop = Api?.ImageUrl(item.BackdropPath, "w1280") ?? Api?.ImageUrl(item.StillPath, "w780");
        Hero.Visibility = backdrop != null ? Visibility.Visible : Visibility.Collapsed;
        Backdrop.Source = Ui.Image(backdrop, 1280);
        Body.Padding = new Thickness(0, backdrop != null ? 280 : 24, 0, 36);

        var head = new StackPanel { Margin = new Thickness(Side, 0, Side, 0), MaxWidth = TextWidth, HorizontalAlignment = HorizontalAlignment.Left };
        if (item.ShowTitle is { } showTitle && item.Kind != "show" && item.ShowId is { } showId)
        {
            var link = new HyperlinkButton
            {
                Content = showTitle,
                Padding = new Thickness(0),
                FontSize = 18,
                Foreground = Ui.Brush(Ui.Muted),
            };
            link.Click += (_, _) => App.Window.Shell?.Open(showId);
            head.Children.Add(link);
        }
        head.Children.Add(new TextBlock
        {
            Text = item.Kind == "episode" ? Format.EpisodeTitle(item) : Format.CardTitle(item),
            Style = (Style)Application.Current.Resources["TitleLargeTextBlockStyle"],
            TextWrapping = TextWrapping.Wrap,
        });
        var meta = Format.MetaLine(item);
        if (meta.Length > 0) head.Children.Add(new TextBlock { Text = meta, Foreground = Ui.Brush(Ui.Muted), Margin = new Thickness(0, 6, 0, 0), TextWrapping = TextWrapping.Wrap });
        if (!string.IsNullOrWhiteSpace(item.Tagline))
        {
            head.Children.Add(new TextBlock { Text = item.Tagline, FontWeight = FontWeights.SemiBold, Margin = new Thickness(0, 8, 0, 0), TextWrapping = TextWrapping.Wrap });
        }
        head.Children.Add(Buttons(detail));
        if (!string.IsNullOrWhiteSpace(item.Overview))
        {
            head.Children.Add(new TextBlock
            {
                Text = item.Overview,
                TextWrapping = TextWrapping.Wrap,
                FontSize = 15,
                LineHeight = 22,
                Margin = new Thickness(0, 16, 0, 0),
                IsTextSelectionEnabled = true,
            });
        }
        if (detail.Files.FirstOrDefault() is { } file)
        {
            head.Children.Add(new TextBlock { Text = Format.FileLine(file), Foreground = Ui.Brush(Ui.Muted), FontSize = 12, Margin = new Thickness(0, 12, 0, 0) });
        }
        Body.Children.Add(head);

        switch (item.Kind)
        {
            case "show" when detail.Children.Count > 0:
                Body.Children.Add(SectionTitle("Seasons"));
                Body.Children.Add(HomePage.CardRow("Seasons", detail.Children, wide: false, season => App.Window.Shell?.Open(season)));
                break;
            case "season":
                Body.Children.Add(SectionTitle("Episodes"));
                var list = EpisodeList();
                foreach (var episode in detail.Children) list.Children.Add(EpisodeRow(episode, current: false));
                Body.Children.Add(list);
                break;
            case "episode":
                episodesPanel = new StackPanel();
                Body.Children.Add(episodesPanel);
                ShowEpisodes();
                break;
        }
    }

    static TextBlock SectionTitle(string text) => new()
    {
        Text = text,
        Style = (Style)Application.Current.Resources["SectionTitle"],
        Margin = new Thickness(Side, 32, Side, 10),
    };

    /// <summary>Play, or Resume and Play from start (for a show or season, its next episode), and the watched mark.</summary>
    StackPanel Buttons(ItemDetail detail)
    {
        var item = detail.Item;
        var row = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 12, Margin = new Thickness(0, 20, 0, 0) };
        primary = null;
        var target = item.Playable ? item : detail.OnDeck;
        if (target != null)
        {
            var prefix = target.Id != item.Id && Format.EpisodeCode(target) is { } code ? $"{code}  " : "";
            if (target.Watch is { InProgress: true } watch)
            {
                primary = Ui.AccentButton($"{prefix}Resume from {Format.Time(watch.PositionSecs)}", Ui.Glyph.Play);
                primary.Click += (_, _) => App.Window.Play(target.Id, watch.PositionSecs);
                row.Children.Add(primary);
                var fromStart = Ui.PlainButton("Play from start", Ui.Glyph.Previous);
                fromStart.Click += (_, _) => App.Window.Play(target.Id, 0);
                row.Children.Add(fromStart);
            }
            else
            {
                primary = Ui.AccentButton($"{prefix}Play", Ui.Glyph.Play);
                primary.Click += (_, _) => App.Window.Play(target.Id, 0);
                row.Children.Add(primary);
            }
            AutomationProperties.SetAutomationId(primary, "PlayButton");
        }
        var watched = item.IsWatched;
        var mark = Ui.PlainButton(watched ? "Mark as unwatched" : "Mark as watched", watched ? null : Ui.Glyph.Check);
        mark.Click += async (_, _) =>
        {
            mark.IsEnabled = false;
            try
            {
                if (Api is { } api) await api.SetWatched(item.Id, !watched);
            }
            catch (ApiException)
            {
            }
            Refresh();
        };
        row.Children.Add(mark);
        return row;
    }

    // ----- an episode's page: the show's episodes -----

    async Task LoadSeasons(Item episode)
    {
        if (Api is not { } api || episode.ShowId is not { } showId) return;
        try
        {
            var list = await api.Children(showId);
            // Specials go last, as on the show's page.
            seasons = list.Where(s => s.SeasonNumber != 0).Concat(list.Where(s => s.SeasonNumber == 0)).ToList();
        }
        catch (ApiException)
        {
            // The page works without the list.
            return;
        }
        shownSeason = episode.ParentId;
        ShowEpisodes();
        if (shownSeason is { } season) await LoadSeasonEpisodes(season);
    }

    async Task LoadSeasonEpisodes(long season)
    {
        if (Api is not { } api) return;
        List<Item> list;
        try
        {
            list = await api.Children(season);
        }
        catch (ApiException)
        {
            list = [];
        }
        if (shownSeason != season) return;
        seasonEpisodes = list;
        ShowEpisodes();
    }

    void ShowEpisodes()
    {
        if (episodesPanel == null || detail == null || seasons.Count == 0) return;
        episodesPanel.Children.Clear();
        episodesPanel.Children.Add(SectionTitle("Episodes"));
        if (seasons.Count > 1)
        {
            var bar = new SelectorBar { Margin = new Thickness(Side - 12, 0, Side, 8) };
            AutomationProperties.SetName(bar, "Seasons");
            foreach (var season in seasons)
            {
                var entry = new SelectorBarItem { Text = Format.CardTitle(season), Tag = season.Id };
                bar.Items.Add(entry);
                if (season.Id == shownSeason) bar.SelectedItem = entry;
            }
            bar.SelectionChanged += (_, _) =>
            {
                if (bar.SelectedItem?.Tag is not long season || season == shownSeason) return;
                shownSeason = season;
                seasonEpisodes = null;
                ShowEpisodeList();
                _ = LoadSeasonEpisodes(season);
            };
            episodesPanel.Children.Add(bar);
        }
        var list = EpisodeList();
        episodesPanel.Children.Add(list);
        ShowEpisodeList();
    }

    void ShowEpisodeList()
    {
        if (episodesPanel?.Children.LastOrDefault() is not StackPanel list || detail == null) return;
        list.Children.Clear();
        if (seasonEpisodes == null)
        {
            list.Children.Add(Ui.Loading());
            return;
        }
        foreach (var episode in seasonEpisodes) list.Children.Add(EpisodeRow(episode, current: episode.Id == detail.Item.Id));
    }

    /// <summary>The panel episode rows go in: as wide as the page up to a limit, on the left.</summary>
    StackPanel EpisodeList()
    {
        episodeList = new StackPanel { Margin = new Thickness(Side - 8, 0, Side, 0), HorizontalAlignment = HorizontalAlignment.Left };
        FitEpisodeList();
        return episodeList;
    }

    /// <summary>
    /// A stretched panel with a MaxWidth would be centred on a wide window,
    /// so the list gets a width of its own.
    /// </summary>
    void FitEpisodeList()
    {
        if (episodeList == null || Scroller.ActualWidth <= 0) return;
        episodeList.Width = Math.Max(0, Math.Min(TextWidth + 120, Scroller.ActualWidth - (Side - 8) - Side));
    }

    /// <summary>An episode in a list; <paramref name="current"/> marks the one whose page this is.</summary>
    Button EpisodeRow(Item episode, bool current)
    {
        var grid = new Grid { ColumnSpacing = 16 };
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(192) });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });

        var art = new Grid();
        var image = Ui.Image(Api?.ImageUrl(episode.StillPath, "w300") ?? Api?.ImageUrl(episode.BackdropPath, "w300"), 192);
        if (image != null) art.Children.Add(new Image { Source = image, Stretch = Stretch.UniformToFill });
        if (episode.IsWatched) art.Children.Add(Ui.WatchedBadge());
        if (Format.ProgressFraction(episode) is { } fraction) art.Children.Add(Ui.ProgressLine(fraction));
        grid.Children.Add(new Border
        {
            Width = 192,
            Height = 108,
            CornerRadius = new CornerRadius(6),
            Background = Ui.Brush(Ui.Raised),
            VerticalAlignment = VerticalAlignment.Top,
            Child = art,
        });

        var texts = new StackPanel { Spacing = 2 };
        var title = episode.EpisodeNumber is { } n ? $"{n}. {episode.Title}" : episode.Title;
        var titleBlock = new TextBlock
        {
            Text = title,
            Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"],
            FontSize = 16,
            TextWrapping = TextWrapping.Wrap,
            MaxLines = 2,
            TextTrimming = TextTrimming.CharacterEllipsis,
        };
        if (current) titleBlock.Foreground = Ui.Brush(Ui.Accent);
        texts.Children.Add(titleBlock);
        var meta = new List<string>();
        if (episode.RuntimeMinutes is { } minutes && minutes > 0) meta.Add(Format.Runtime(minutes));
        if (episode.Watch is { InProgress: true } watch) meta.Add($"{Format.Time(watch.PositionSecs)} watched");
        if (meta.Count > 0) texts.Children.Add(Ui.MutedText(string.Join(" · ", meta), 12));
        if (!string.IsNullOrWhiteSpace(episode.Overview))
        {
            texts.Children.Add(new TextBlock
            {
                Text = episode.Overview,
                Foreground = Ui.Brush(Ui.Muted),
                TextWrapping = TextWrapping.Wrap,
                MaxLines = 3,
                TextTrimming = TextTrimming.CharacterEllipsis,
                Margin = new Thickness(0, 4, 0, 0),
            });
        }
        Grid.SetColumn(texts, 1);
        grid.Children.Add(texts);

        var button = new Button
        {
            Content = grid,
            HorizontalAlignment = HorizontalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            Padding = new Thickness(8),
            Margin = new Thickness(0, 2, 0, 2),
            BorderThickness = new Thickness(0),
            Background = current ? Ui.Brush(Ui.Raised) : new SolidColorBrush(Microsoft.UI.Colors.Transparent),
        };
        AutomationProperties.SetName(button, Format.EpisodeTitle(episode));
        button.Click += (_, _) =>
        {
            if (episode.Id == detail?.Item.Id)
            {
                Scroller.ChangeView(null, 0, null);
                primary?.Focus(FocusState.Keyboard);
            }
            else if (detail?.Item.Kind == "episode")
            {
                // Takes this page's place, so Back still goes where the first episode was opened from.
                App.Window.Shell?.Replace(episode.Id);
            }
            else
            {
                App.Window.Shell?.Open(episode);
            }
        };
        return button;
    }
}
