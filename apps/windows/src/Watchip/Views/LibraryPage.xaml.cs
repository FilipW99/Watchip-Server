using System.Collections.ObjectModel;
using System.Runtime.InteropServices.WindowsRuntime;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Data;
using Microsoft.UI.Xaml.Navigation;
using Watchip.Controls;
using Watchip.Core;
using Windows.Foundation;

namespace Watchip.Views;

/// <summary>A library's movies or shows, 100 at a time as the grid scrolls.</summary>
public sealed partial class LibraryPage : Page, IRefreshable
{
    /// <summary>The order picked in each library, while the app runs.</summary>
    static readonly Dictionary<long, string> Sorts = [];

    Library? library;
    LibraryItems? items;

    public LibraryPage()
    {
        InitializeComponent();
    }

    protected override void OnNavigatedTo(NavigationEventArgs e)
    {
        var shown = (Library)e.Parameter;
        // The page is kept for Back, and may be reused for another library.
        if (e.NavigationMode == NavigationMode.Back && items != null && library?.Id == shown.Id)
        {
            Refresh();
            return;
        }
        library = shown;
        TitleText.Text = library.Name;
        var sort = Sorts.GetValueOrDefault(library.Id, "title");
        // Selecting the order loads the grid.
        var choice = SortBox.Items.OfType<ComboBoxItem>().FirstOrDefault(i => (string)i.Tag == sort);
        if (ReferenceEquals(SortBox.SelectedItem, choice)) Load(sort);
        else SortBox.SelectedItem = choice;
    }

    string Sort => (SortBox.SelectedItem as ComboBoxItem)?.Tag as string ?? "title";

    void OnSortChanged(object sender, SelectionChangedEventArgs e)
    {
        if (library == null) return;
        Sorts[library.Id] = Sort;
        Load(Sort);
    }

    void Load(string sort)
    {
        if (App.State.Session is not { } session || library == null) return;
        if (items != null) items.Changed -= ShowState;
        items = new LibraryItems(session.Api, library.Id, sort);
        items.Changed += ShowState;
        Items.ItemsSource = items;
        ShowState();
    }

    /// <summary>Coming back from an item: the watched marks may have changed.</summary>
    public void Refresh()
    {
        if (items == null) return;
        _ = items.ReloadLoaded();
    }

    void ShowState()
    {
        if (items == null) return;
        Status.Children.Clear();
        CountText.Text = items.Total switch
        {
            null => "",
            1 => "1 item",
            var n => $"{n} items",
        };
        if (items.Error is { } error)
        {
            Status.Children.Add(Ui.Error(error, () =>
            {
                items.ClearError();
                _ = Items.LoadMoreItemsAsync();
            }));
        }
        else if (items.Total == null)
        {
            Status.Children.Add(Ui.Loading());
        }
        else if (items.Total == 0)
        {
            Status.Children.Add(Ui.MutedText("This library is empty. Items show up here once the server has scanned its folders.", 14));
        }
    }

    void OnItemClick(object sender, ItemClickEventArgs e)
    {
        if (e.ClickedItem is Item item) App.Window.Shell?.Open(item);
    }
}

/// <summary>A library's items, loaded a page at a time as the grid asks for more.</summary>
public sealed partial class LibraryItems(WatchipApi api, long libraryId, string sort) : ObservableCollection<Item>, ISupportIncrementalLoading
{
    const int PageSize = 100;

    public int? Total { get; private set; }
    public string? Error { get; private set; }

    public event Action? Changed;

    public bool HasMoreItems => Error == null && (Total == null || Count < Total);

    public void ClearError()
    {
        Error = null;
        Changed?.Invoke();
    }

    public IAsyncOperation<LoadMoreItemsResult> LoadMoreItemsAsync(uint count) => AsyncInfo.Run(async ct =>
    {
        try
        {
            var page = await api.LibraryItems(libraryId, sort, Count, PageSize, ct);
            foreach (var item in page.Items) Add(item);
            // An empty page ends the list, whatever the total said.
            Total = page.Items.Count == 0 ? Count : page.Total;
            Changed?.Invoke();
            return new LoadMoreItemsResult { Count = (uint)page.Items.Count };
        }
        catch (ApiException e)
        {
            Error = e.Message;
            Changed?.Invoke();
            return new LoadMoreItemsResult { Count = 0 };
        }
    });

    /// <summary>Loads the items shown so far again, in place.</summary>
    public async Task ReloadLoaded()
    {
        if (Count == 0) return;
        try
        {
            for (var offset = 0; offset < Count; offset += PageSize)
            {
                var page = await api.LibraryItems(libraryId, sort, offset, PageSize);
                for (var i = 0; i < page.Items.Count && offset + i < Count; i++)
                {
                    var (old, fresh) = (this[offset + i], page.Items[i]);
                    if (old.Id != fresh.Id || old.Watch != fresh.Watch || old.Episodes != fresh.Episodes) this[offset + i] = fresh;
                }
            }
        }
        catch (ApiException)
        {
            // The marks stay as they were.
        }
    }
}
