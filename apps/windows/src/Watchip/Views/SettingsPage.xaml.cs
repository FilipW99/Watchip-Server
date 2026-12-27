using System.Reflection;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Navigation;
using Watchip.Controls;
using Watchip.Core;
using Windows.System;

namespace Watchip.Views;

/// <summary>The server, playback, signing in a TV, and what's in the app.</summary>
public sealed partial class SettingsPage : Page
{
    /// <summary>Software shipped in the app's folder (see the project files).</summary>
    static readonly (string Name, string Licence)[] Software =
    [
        (".NET runtime and libraries", "MIT License"),
        ("Windows App SDK, including WinUI 3", "Microsoft Software License Terms (redistributable)"),
        ("C#/WinRT and the Windows SDK projection", "MIT License"),
        ("WebView2 loader (part of WinUI)", "BSD 3-Clause License"),
    ];

    bool loadingPreferences;

    public SettingsPage()
    {
        InitializeComponent();
        AppVersion.Text = $"Watchip for Windows {Version}";
        Licences.Text = string.Join("\n", Software.Select(s => $"{s.Name}: {s.Licence}"));
    }

    /// <summary>The app's version, as set in Directory.Build.props.</summary>
    public static string Version
    {
        get
        {
            var version = typeof(App).Assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion ?? "";
            var plus = version.IndexOf('+');
            return plus >= 0 ? version[..plus] : version;
        }
    }

    protected override async void OnNavigatedTo(NavigationEventArgs e)
    {
        if (App.State.Session is not { } session) return;
        var server = session.Server;
        ServerName.Text = server.Name;
        ShowServerDetail(server.Version);
        SignedInAs.Text = server.Username is { } user ? $"Signed in as {user}" : "";
        SignedInAs.Visibility = server.Username == null ? Visibility.Collapsed : Visibility.Visible;
        try
        {
            var info = await session.Api.Server();
            ServerName.Text = info.Name;
            ShowServerDetail(info.Version);
        }
        catch (ApiException)
        {
        }
        try
        {
            var preferences = await session.Api.Preferences();
            loadingPreferences = true;
            AutoplaySwitch.IsOn = preferences.AutoplayNext;
            AutoplaySwitch.IsEnabled = true;
            loadingPreferences = false;
        }
        catch (ApiException)
        {
        }
    }

    void ShowServerDetail(string? version)
    {
        var address = App.State.Session?.Api.Base.ToString().TrimEnd('/') ?? "";
        ServerDetail.Text = version != null ? $"{address} · Watchip {version}" : address;
    }

    void OnSwitchServer(object sender, RoutedEventArgs e) => App.State.LeaveServer();

    async void OnSignOut(object sender, RoutedEventArgs e) => await App.State.SignOut();

    async void OnAutoplayToggled(object sender, RoutedEventArgs e)
    {
        if (loadingPreferences || App.State.Session is not { } session) return;
        var on = AutoplaySwitch.IsOn;
        try
        {
            await session.Api.SetAutoplay(on);
        }
        catch (ApiException)
        {
            loadingPreferences = true;
            AutoplaySwitch.IsOn = !on;
            loadingPreferences = false;
        }
    }

    // ----- approving a TV's code -----

    void OnCodeChanged(object sender, TextChangedEventArgs e) => ApproveButton.IsEnabled = CodeBox.Text.Trim().Length > 0;

    void OnCodeKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key != VirtualKey.Enter) return;
        e.Handled = true;
        OnApprove(sender, e);
    }

    async void OnApprove(object sender, RoutedEventArgs e)
    {
        var code = CodeBox.Text.Trim();
        if (code.Length == 0 || App.State.Session is not { } session || !ApproveButton.IsEnabled) return;
        ApproveButton.IsEnabled = false;
        ApproveButton.Content = "Signing in…";
        string message;
        var failed = false;
        try
        {
            var approved = await session.Api.ApproveCode(code);
            CodeBox.Text = "";
            message = $"Signed in {approved.DeviceName ?? "the device"}.";
        }
        catch (ApiException ex)
        {
            failed = true;
            message = ex.NotFound ? "This server doesn't support signing in with a code yet. Update Watchip." : ex.Message;
        }
        ApproveButton.Content = "Sign in the TV";
        ApproveButton.IsEnabled = CodeBox.Text.Trim().Length > 0;
        CodeMessage.Text = message;
        CodeMessage.Foreground = failed ? Ui.Brush(Ui.Danger) : Ui.Brush(Ui.Accent);
        CodeMessage.Visibility = Visibility.Visible;
    }

    async void OnOpenLogs(object sender, RoutedEventArgs e) => await Launcher.LaunchFolderPathAsync(AppPaths.Data);

    /// <summary>The licence files copied next to the app (see Watchip.csproj).</summary>
    async void OnOpenLicences(object sender, RoutedEventArgs e) => await Launcher.LaunchFolderPathAsync(AppContext.BaseDirectory);
}
