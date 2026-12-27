using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media.Animation;
using Microsoft.UI.Xaml.Navigation;
using Watchip.Core;

namespace Watchip.Views;

/// <summary>A page that loads again when the user comes back to it (from the player, say).</summary>
public interface IRefreshable
{
    void Refresh();
}

/// <summary>
/// The signed-in server's pages: a pane with Home, the libraries and
/// Settings, beside the page shown. Kept while the player covers it.
/// </summary>
public sealed partial class ShellPage : Page
{
    readonly List<NavigationViewItem> libraryItems = [];
    Session? session;

    public ShellPage()
    {
        InitializeComponent();
    }

    protected override void OnNavigatedTo(NavigationEventArgs e)
    {
        if (session != App.State.Session)
        {
            // A new sign-in (or another server): start over at Home.
            session = App.State.Session;
            ContentFrame.Navigate(typeof(HomePage), null, new SuppressNavigationTransitionInfo());
            ContentFrame.BackStack.Clear();
            _ = LoadLibraries();
        }
        else if (ContentFrame.Content is IRefreshable page)
        {
            page.Refresh();
        }
        App.Window.UpdateTitleBar();
    }

    public bool CanGoBack => ContentFrame.CanGoBack;

    public bool GoBack()
    {
        if (!ContentFrame.CanGoBack) return false;
        ContentFrame.GoBack();
        return true;
    }

    public void TogglePane() => Nav.IsPaneOpen = !Nav.IsPaneOpen;

    async Task LoadLibraries()
    {
        if (session == null) return;
        List<Library> libraries;
        try
        {
            libraries = await session.Api.Libraries();
        }
        catch (ApiException e)
        {
            // Away from home: try the server's other addresses (which opens this page again).
            if (e.Unreachable) await App.State.Failover();
            return;
        }
        foreach (var old in libraryItems) Nav.MenuItems.Remove(old);
        libraryItems.Clear();
        foreach (var library in libraries)
        {
            var item = new NavigationViewItem
            {
                Content = library.Name,
                Tag = library,
                Icon = new FontIcon { Glyph = library.Kind == "shows" ? Controls.Ui.Glyph.Tv : Controls.Ui.Glyph.Video },
            };
            libraryItems.Add(item);
            Nav.MenuItems.Add(item);
        }
        LibrariesHeader.Visibility = libraries.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        SyncSelection();
    }

    void OnItemInvoked(NavigationView sender, NavigationViewItemInvokedEventArgs args)
    {
        if (args.IsSettingsInvoked)
        {
            Go(typeof(SettingsPage), null);
        }
        else if (args.InvokedItemContainer?.Tag is Library library)
        {
            Go(typeof(LibraryPage), library);
        }
        else if (args.InvokedItemContainer?.Tag as string == "home")
        {
            Go(typeof(HomePage), null);
        }
    }

    void Go(Type page, object? parameter)
    {
        if (ContentFrame.Content?.GetType() == page && Equals(CurrentParameter, parameter)) return;
        ContentFrame.Navigate(page, parameter, new EntranceNavigationTransitionInfo());
    }

    object? CurrentParameter => ContentFrame.Content is FrameworkElement { Tag: var tag } ? tag : null;

    /// <summary>Opens an item's page.</summary>
    public void Open(Item item) => Open(item.Id);

    public void Open(long id) => ContentFrame.Navigate(typeof(ItemPage), id, new DrillInNavigationTransitionInfo());

    /// <summary>Opens <paramref name="id"/> in place of the page shown, so Back goes where that one was opened from.</summary>
    public void Replace(long id)
    {
        ContentFrame.Navigate(typeof(ItemPage), id, new SuppressNavigationTransitionInfo());
        if (ContentFrame.BackStack.Count > 0) ContentFrame.BackStack.RemoveAt(ContentFrame.BackStack.Count - 1);
        App.Window.UpdateTitleBar();
    }

    public void Search(string query)
    {
        if (ContentFrame.Content is SearchPage page) page.Run(query);
        else ContentFrame.Navigate(typeof(SearchPage), query, new EntranceNavigationTransitionInfo());
    }

    void OnContentNavigated(object sender, NavigationEventArgs e)
    {
        // Pages keep their parameter in Tag, so the pane can tell which library is shown.
        if (e.Content is FrameworkElement page) page.Tag = e.Parameter;
        SyncSelection();
        App.Window.UpdateTitleBar();
    }

    /// <summary>The pane marks the page shown; an item's page keeps what it was opened from.</summary>
    void SyncSelection()
    {
        switch (ContentFrame.Content)
        {
            case HomePage:
                Nav.SelectedItem = HomeItem;
                break;
            case SettingsPage:
                Nav.SelectedItem = Nav.SettingsItem;
                break;
            case LibraryPage { Tag: Library library }:
                Nav.SelectedItem = libraryItems.FirstOrDefault(i => i.Tag is Library l && l.Id == library.Id);
                break;
            case SearchPage:
                Nav.SelectedItem = null;
                break;
        }
    }
}
