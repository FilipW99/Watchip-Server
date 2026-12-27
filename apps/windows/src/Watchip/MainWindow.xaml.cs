using System.Runtime.InteropServices;
using Microsoft.UI;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Navigation;
using Watchip.Core;
using Watchip.Views;
using Windows.Graphics;
using Windows.System;

namespace Watchip;

/// <summary>
/// The app's window: a title bar with Back, the pane button and search,
/// over one frame that shows the server list, sign-in, the server's pages
/// (<see cref="ShellPage"/>) or the player. Also switches between a normal
/// window, full screen and the small always-on-top player.
/// </summary>
public sealed partial class MainWindow : Window
{
    CancellationTokenSource? suggest;
    bool playerMode;
    bool closingAfterPlayer;

    public MainWindow()
    {
        InitializeComponent();
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(AppTitleBar);
        AppWindow.SetIcon(Path.Combine(AppContext.BaseDirectory, "Assets", "Watchip.ico"));
        AppWindow.TitleBar.PreferredHeightOption = TitleBarHeightOption.Tall;
        AppWindow.TitleBar.ButtonBackgroundColor = Colors.Transparent;
        AppWindow.TitleBar.ButtonInactiveBackgroundColor = Colors.Transparent;
        AppWindow.TitleBar.ButtonForegroundColor = Colors.White;
        var scale = GetDpiForWindow(WinRT.Interop.WindowNative.GetWindowHandle(this)) / 96.0;
        AppWindow.Resize(new SizeInt32((int)(1280 * scale), (int)(800 * scale)));
        if (AppWindow.Presenter is OverlappedPresenter overlapped)
        {
            overlapped.PreferredMinimumWidth = (int)(720 * scale);
            overlapped.PreferredMinimumHeight = (int)(480 * scale);
        }
        App.State.SessionChanged += ShowSessionPage;

        // Closing during a video: the server gets where it stopped first.
        AppWindow.Closing += async (_, e) =>
        {
            if (closingAfterPlayer || RootFrame.Content is not PlayerPage player) return;
            e.Cancel = true;
            closingAfterPlayer = true;
            await Task.WhenAny(player.Shutdown(), Task.Delay(2000));
            Close();
        };

        // Back: Alt+Left and the mouse's back button. Without Hidden, WinUI
        // shows "Alt+Left" as a tooltip wherever the pointer rests.
        var altLeft = new KeyboardAccelerator { Key = VirtualKey.Left, Modifiers = VirtualKeyModifiers.Menu };
        altLeft.Invoked += (_, e) => e.Handled = Back();
        Root.KeyboardAccelerators.Add(altLeft);
        Root.KeyboardAcceleratorPlacementMode = KeyboardAcceleratorPlacementMode.Hidden;
        Root.PointerPressed += (_, e) =>
        {
            if (e.GetCurrentPoint(Root).Properties.IsXButton1Pressed) e.Handled = Back();
        };
    }

    [LibraryImport("user32.dll")]
    private static partial uint GetDpiForWindow(nint hwnd);

    /// <summary>The frame's page, for the pages that need each other.</summary>
    public Frame Frame => RootFrame;

    public ShellPage? Shell => RootFrame.Content as ShellPage;

    /// <summary>Opens the server's pages when signed in, otherwise the server list.</summary>
    public void Start() => ShowSessionPage();

    void ShowSessionPage()
    {
        if (App.State.Session != null)
        {
            RootFrame.Navigate(typeof(ShellPage));
            RootFrame.BackStack.Clear();
        }
        else
        {
            RootFrame.Navigate(typeof(ServersPage));
            RootFrame.BackStack.Clear();
        }
    }

    /// <summary>Plays an item in the player, which covers the whole window.</summary>
    public void Play(long itemId, double? start) => RootFrame.Navigate(typeof(PlayerPage), new PlayArgs(itemId, start));

    void OnRootNavigated(object sender, NavigationEventArgs e) => UpdateTitleBar();

    /// <summary>Back, the pane button and search follow the page shown.</summary>
    public void UpdateTitleBar()
    {
        var shell = Shell;
        AppTitleBar.IsBackButtonVisible = shell?.CanGoBack ?? RootFrame.CanGoBack;
        AppTitleBar.IsPaneToggleButtonVisible = shell != null;
        SearchBox.Visibility = shell != null ? Visibility.Visible : Visibility.Collapsed;
        // The server's name, unless it is the default one, which would read "Watchip Watchip".
        var serverName = shell != null ? App.State.Session?.Server.Name ?? "" : "";
        AppTitleBar.Subtitle = string.Equals(serverName, AppTitleBar.Title, StringComparison.OrdinalIgnoreCase) ? "" : serverName;
    }

    void OnBackRequested(TitleBar sender, object args) => Back();

    /// <summary>Goes back a page; false when there's nowhere to go.</summary>
    public bool Back()
    {
        if (RootFrame.Content is PlayerPage player)
        {
            player.Close();
            return true;
        }
        if (Shell is { } shell) return shell.GoBack();
        if (!RootFrame.CanGoBack) return false;
        RootFrame.GoBack();
        return true;
    }

    void OnPaneToggleRequested(TitleBar sender, object args) => Shell?.TogglePane();

    // ----- search -----

    async void OnSearchTextChanged(AutoSuggestBox box, AutoSuggestBoxTextChangedEventArgs e)
    {
        if (e.Reason != AutoSuggestionBoxTextChangeReason.UserInput) return;
        suggest?.Cancel();
        var query = box.Text.Trim();
        if (query.Length < 2 || App.State.Session is not { } session)
        {
            box.ItemsSource = null;
            return;
        }
        suggest = new CancellationTokenSource();
        var ct = suggest.Token;
        try
        {
            await Task.Delay(250, ct);
            var results = await session.Api.Search(query, ct);
            if (ct.IsCancellationRequested) return;
            box.ItemsSource = results.Take(8).Select(i => new Suggestion(i)).ToList();
        }
        catch (Exception ex) when (ex is OperationCanceledException or ApiException)
        {
        }
    }

    void OnSuggestionChosen(AutoSuggestBox box, AutoSuggestBoxSuggestionChosenEventArgs e)
    {
        if (e.SelectedItem is Suggestion s) box.Text = s.Item.Title;
    }

    void OnSearchSubmitted(AutoSuggestBox box, AutoSuggestBoxQuerySubmittedEventArgs e)
    {
        suggest?.Cancel();
        box.ItemsSource = null;
        if (e.ChosenSuggestion is Suggestion s)
        {
            Shell?.Open(s.Item);
        }
        else if (e.QueryText.Trim() is { Length: > 0 } query)
        {
            Shell?.Search(query);
        }
    }

    /// <summary>A search suggestion, shown as its title and what it is.</summary>
    sealed record Suggestion(Item Item)
    {
        public override string ToString() => Item.Kind switch
        {
            "episode" => $"{Item.ShowTitle} · {Format.EpisodeTitle(Item)}",
            "season" => $"{Item.ShowTitle} · {Format.CardTitle(Item)}",
            _ => Item.Year is { } year ? $"{Item.Title} ({year})" : Item.Title,
        };
    }

    // ----- the player's window modes -----

    /// <summary>The player covers the title bar; its own top bar drags the window.</summary>
    public void EnterPlayerMode(UIElement dragRegion)
    {
        playerMode = true;
        AppTitleBar.Visibility = Visibility.Collapsed;
        Grid.SetRow(RootFrame, 0);
        Grid.SetRowSpan(RootFrame, 2);
        SetTitleBar(dragRegion);
    }

    public void LeavePlayerMode()
    {
        if (!playerMode) return;
        playerMode = false;
        Restore();
        AppTitleBar.Visibility = Visibility.Visible;
        Grid.SetRow(RootFrame, 1);
        Grid.SetRowSpan(RootFrame, 1);
        SetTitleBar(AppTitleBar);
        UpdateTitleBar();
    }

    public bool IsFullScreen => AppWindow.Presenter.Kind == AppWindowPresenterKind.FullScreen;

    public bool IsMiniPlayer => AppWindow.Presenter.Kind == AppWindowPresenterKind.CompactOverlay;

    public void ToggleFullScreen() =>
        AppWindow.SetPresenter(IsFullScreen ? AppWindowPresenterKind.Overlapped : AppWindowPresenterKind.FullScreen);

    /// <summary>A small window on top of the others, for watching while doing something else.</summary>
    public void ToggleMiniPlayer() =>
        AppWindow.SetPresenter(IsMiniPlayer ? AppWindowPresenterKind.Overlapped : AppWindowPresenterKind.CompactOverlay);

    public void Restore()
    {
        if (AppWindow.Presenter.Kind != AppWindowPresenterKind.Overlapped) AppWindow.SetPresenter(AppWindowPresenterKind.Overlapped);
    }
}

/// <summary>What the player is asked to play: an item from a position, or where the user left off (null).</summary>
public sealed record PlayArgs(long ItemId, double? Start);
