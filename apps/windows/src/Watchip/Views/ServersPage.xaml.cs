using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Navigation;
using Watchip.Controls;
using Watchip.Core;
using Windows.System;

namespace Watchip.Views;

/// <summary>
/// Picking a server: saved ones, ones found on the home network, or any
/// address typed in (docs/connecting.md).
/// </summary>
public sealed partial class ServersPage : Page
{
    readonly Dictionary<string, Probe.Found> found = [];
    CancellationTokenSource? discovery;
    /// <summary>What is connecting: a server id, or "typed".</summary>
    string? busy;

    public ServersPage()
    {
        InitializeComponent();
    }

    static AppState State => App.State;

    protected override void OnNavigatedTo(NavigationEventArgs e)
    {
        ShowSaved();
        ShowFound();
        discovery = new CancellationTokenSource();
        var ct = discovery.Token;
        _ = new Discovery(State.Connector).Run(probe =>
        {
            DispatcherQueue.TryEnqueue(() =>
            {
                if (ct.IsCancellationRequested || probe.Info.Id is not { } id) return;
                found[id] = probe;
                ShowFound();
            });
            return Task.CompletedTask;
        }, ct);
        // A server that signed the app out asks for a password again.
        if (State.NeedsSignIn is { } server)
        {
            State.NeedsSignIn = null;
            Open(server);
        }
        else if (State.Servers.Count == 0)
        {
            AddressBox.Focus(FocusState.Programmatic);
        }
    }

    protected override void OnNavigatedFrom(NavigationEventArgs e)
    {
        discovery?.Cancel();
        discovery = null;
    }

    void ShowSaved()
    {
        SavedList.Children.Clear();
        SavedHeader.Visibility = State.Servers.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        foreach (var server in State.Servers)
        {
            var detail = server.Username is { } user ? $"{server.Address} · signed in as {user}" : server.Address;
            SavedList.Children.Add(Row(server.Name, detail, server.Id, () => Open(server), () =>
            {
                State.Forget(server);
                ShowSaved();
                ShowFound();
            }));
        }
    }

    void ShowFound()
    {
        FoundList.Children.Clear();
        var nearby = found.Values.Where(p => State.Servers.All(s => s.Id != p.Info.Id)).OrderBy(p => p.Info.Name).ToList();
        foreach (var probe in nearby)
        {
            var detail = probe.Info.Version is { } version ? $"{Addresses.Display(probe.Base)} · Watchip {version}" : Addresses.Display(probe.Base);
            FoundList.Children.Add(Row(probe.Info.Name, detail, probe.Info.Id!, () => Proceed(probe), null));
        }
        Looking.Visibility = nearby.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    /// <summary>A server in a list: press to open it; saved ones can be forgotten.</summary>
    Grid Row(string name, string detail, string key, Action open, Action? forget)
    {
        var grid = new Grid { ColumnSpacing = 8 };
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

        var texts = new StackPanel();
        texts.Children.Add(new TextBlock { Text = name, Style = (Style)Application.Current.Resources["BodyStrongTextBlockStyle"] });
        texts.Children.Add(Ui.MutedText(detail, 12));
        var content = new Grid();
        content.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        content.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        content.Children.Add(texts);
        if (busy == key)
        {
            var ring = new ProgressRing { IsActive = true, Width = 20, Height = 20 };
            Grid.SetColumn(ring, 1);
            content.Children.Add(ring);
        }
        var button = new Button
        {
            Content = content,
            HorizontalAlignment = HorizontalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            Padding = new Thickness(16, 12, 16, 12),
        };
        AutomationProperties.SetName(button, name);
        button.Click += (_, _) => open();
        grid.Children.Add(button);

        if (forget != null)
        {
            var remove = new Button { Content = Ui.Icon(Ui.Glyph.Delete), VerticalAlignment = VerticalAlignment.Stretch, Padding = new Thickness(14, 0, 14, 0) };
            AutomationProperties.SetName(remove, $"Forget {name}");
            ToolTipService.SetToolTip(remove, $"Forget {name}");
            remove.Click += (_, _) => forget();
            Grid.SetColumn(remove, 1);
            grid.Children.Add(remove);

            var menu = new MenuFlyout();
            var item = new MenuFlyoutItem { Text = "Forget", Icon = new FontIcon { Glyph = Ui.Glyph.Delete } };
            item.Click += (_, _) => forget();
            menu.Items.Add(item);
            button.ContextFlyout = menu;
        }
        return grid;
    }

    void SetBusy(string? key)
    {
        busy = key;
        ConnectButton.Content = busy == "typed" ? "Connecting…" : "Connect";
        ConnectButton.IsEnabled = busy == null && AddressBox.Text.Trim().Length > 0;
        ShowSaved();
        ShowFound();
    }

    void ShowError(string? message)
    {
        ErrorText.Text = message ?? "";
        ErrorText.Visibility = message == null ? Visibility.Collapsed : Visibility.Visible;
    }

    /// <summary>Goes on to sign in, or straight in with a saved token.</summary>
    void Proceed(Probe.Found probe)
    {
        if (probe.TooNew)
        {
            ShowError($"This server runs a newer Watchip ({probe.Info.Version}). Update the app.");
            return;
        }
        if (State.Remember(probe) is not { } server) return;
        if (State.HasToken(server)) State.Open(server);
        else Frame.Navigate(typeof(SignInPage), new SignInArgs(server, probe));
    }

    /// <summary>A saved server: its last good address first, then the others.</summary>
    async void Open(SavedServer server)
    {
        if (busy != null) return;
        ShowError(null);
        SetBusy(server.Id);
        var reached = await State.Connector.ReachAsync(server);
        SetBusy(null);
        if (reached != null) Proceed(reached);
        else ShowError($"Couldn't reach {server.Name}. Check that Watchip is running.");
    }

    async void OnConnect(object sender, RoutedEventArgs e)
    {
        var typed = AddressBox.Text.Trim();
        if (busy != null || typed.Length == 0) return;
        ShowError(null);
        SetBusy("typed");
        var result = await State.Connector.ConnectAsync(typed);
        SetBusy(null);
        switch (result)
        {
            case Connection.Ok ok:
                Proceed(ok.Found);
                break;
            case Connection.Failed failed:
                ShowError(failed.Message);
                break;
        }
    }

    void OnAddressChanged(object sender, TextChangedEventArgs e) =>
        ConnectButton.IsEnabled = busy == null && AddressBox.Text.Trim().Length > 0;

    void OnAddressKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key != VirtualKey.Enter) return;
        e.Handled = true;
        OnConnect(sender, e);
    }
}
