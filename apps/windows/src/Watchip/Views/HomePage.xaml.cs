using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Navigation;
using Watchip.Controls;
using Watchip.Core;

namespace Watchip.Views;

/// <summary>Continue watching, then what was recently added to each library.</summary>
public sealed partial class HomePage : Page, IRefreshable
{
    Home? home;
    int loads;

    public HomePage()
    {
        InitializeComponent();
    }

    protected override void OnNavigatedTo(NavigationEventArgs e) => Refresh();

    public async void Refresh()
    {
        if (App.State.Session is not { } session) return;
        var load = ++loads;
        Status.Children.Clear();
        if (home == null) Status.Children.Add(Ui.Loading());
        try
        {
            var fresh = await session.Api.Home();
            if (load != loads) return;
            home = fresh;
            Status.Children.Clear();
            Show(fresh);
        }
        catch (ApiException ex)
        {
            if (load != loads) return;
            Status.Children.Clear();
            // Away from home: try the server's other addresses before giving up.
            if (ex.Unreachable && await App.State.Failover()) return;
            if (home == null) Status.Children.Add(Ui.Error(ex.Message, Refresh));
        }
    }

    void Show(Home home)
    {
        Rows.Children.Clear();
        if (home.ContinueWatching.Count > 0) AddRow("Continue watching", home.ContinueWatching, wide: true);
        foreach (var row in home.Libraries.Where(r => r.RecentlyAdded.Count > 0))
        {
            AddRow($"Recently added in {row.Library.Name}", row.RecentlyAdded, wide: false);
        }
        if (home.ContinueWatching.Count == 0 && home.Libraries.All(r => r.RecentlyAdded.Count == 0))
        {
            Status.Children.Add(new TextBlock
            {
                Text = "Nothing here yet. Add a library in the server's settings (in a browser), and it shows up here once it's scanned.",
                TextWrapping = TextWrapping.Wrap,
                Foreground = Ui.Brush(Ui.Muted),
                Margin = new Thickness(0, 24, 0, 0),
                MaxWidth = 560,
                HorizontalAlignment = HorizontalAlignment.Left,
            });
        }
    }

    void AddRow(string title, List<Item> items, bool wide)
    {
        Rows.Children.Add(new TextBlock
        {
            Text = title,
            Style = (Style)Application.Current.Resources["SectionTitle"],
            Margin = new Thickness(36, 24, 36, 10),
        });
        Rows.Children.Add(CardRow(title, items, wide, item => App.Window.Shell?.Open(item)));
    }

    /// <summary>A row of cards that scrolls sideways.</summary>
    public static GridView CardRow(string name, IEnumerable<Item> items, bool wide, Action<Item> open)
    {
        var row = new GridView
        {
            Style = (Style)Application.Current.Resources["CardRow"],
            ItemTemplate = (DataTemplate)Application.Current.Resources[wide ? "WideTemplate" : "PosterTemplate"],
            ItemsSource = items.ToList(),
        };
        Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(row, name);
        row.ItemClick += (_, e) =>
        {
            if (e.ClickedItem is Item item) open(item);
        };
        return row;
    }
}
