using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Navigation;
using Watchip.Controls;
using Watchip.Core;

namespace Watchip.Views;

/// <summary>What the search box in the title bar found: titles first, then episodes.</summary>
public sealed partial class SearchPage : Page
{
    int runs;

    public SearchPage()
    {
        InitializeComponent();
    }

    protected override void OnNavigatedTo(NavigationEventArgs e) => Run((string)e.Parameter);

    public async void Run(string query)
    {
        Tag = query;
        if (App.State.Session is not { } session) return;
        var run = ++runs;
        TitleText.Text = $"Results for “{query}”";
        Results.Children.Clear();
        Status.Children.Clear();
        Status.Children.Add(Ui.Loading("Searching…"));
        List<Item> found;
        try
        {
            found = await session.Api.Search(query);
        }
        catch (ApiException ex)
        {
            if (run != runs) return;
            Status.Children.Clear();
            Status.Children.Add(Ui.Error(ex.Message, () => Run(query)));
            return;
        }
        if (run != runs) return;
        Status.Children.Clear();
        if (found.Count == 0)
        {
            Status.Children.Add(Ui.MutedText("Nothing found. Try part of a title.", 14));
            return;
        }
        var titles = found.Where(i => i.Kind != "episode").ToList();
        var episodes = found.Where(i => i.Kind == "episode").ToList();
        if (titles.Count > 0) AddSection(episodes.Count > 0 ? "Movies and shows" : null, titles, wide: false);
        if (episodes.Count > 0) AddSection(titles.Count > 0 ? "Episodes" : null, episodes, wide: true);
    }

    void AddSection(string? title, List<Item> items, bool wide)
    {
        if (title != null)
        {
            Results.Children.Add(new TextBlock
            {
                Text = title,
                Style = (Style)Application.Current.Resources["SectionTitle"],
                Margin = new Thickness(36, 16, 36, 10),
            });
        }
        var grid = new GridView
        {
            ItemsSource = items,
            ItemTemplate = (DataTemplate)Application.Current.Resources[wide ? "WideTemplate" : "PosterTemplate"],
            ItemContainerStyle = (Style)Application.Current.Resources["CardItem"],
            SelectionMode = ListViewSelectionMode.None,
            IsItemClickEnabled = true,
            Padding = new Thickness(36, 0, 20, 0),
        };
        ScrollViewer.SetVerticalScrollMode(grid, ScrollMode.Disabled);
        ScrollViewer.SetVerticalScrollBarVisibility(grid, ScrollBarVisibility.Disabled);
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(grid, title ?? "Results");
        grid.ItemClick += (_, e) =>
        {
            if (e.ClickedItem is Item item) App.Window.Shell?.Open(item);
        };
        Results.Children.Add(grid);
    }
}
