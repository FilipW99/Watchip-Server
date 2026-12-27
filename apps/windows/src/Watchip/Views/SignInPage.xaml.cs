using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Navigation;
using Watchip.Core;
using Windows.System;

namespace Watchip.Views;

/// <summary>Which server to sign in to, at the address that answered.</summary>
public sealed record SignInArgs(SavedServer Server, Probe.Found Found);

/// <summary>
/// Signing in to a server: with a password, or with a code approved on
/// another device (docs/connecting.md, section 5).
/// </summary>
public sealed partial class SignInPage : Page
{
    SignInArgs args = null!;
    WatchipApi api = null!;
    bool busy;
    CancellationTokenSource? codeRun;

    public SignInPage()
    {
        InitializeComponent();
    }

    protected override void OnNavigatedTo(NavigationEventArgs e)
    {
        args = (SignInArgs)e.Parameter;
        var address = Addresses.Display(args.Found.Base);
        api = App.State.Api(address, null);
        ServerName.Text = args.Server.Name;
        ServerAddress.Text = address;
        if (args.Found.Info.SetupRequired == true)
        {
            SetupText.Text = $"Finish setting up this server in a browser at {address}, then come back.";
            SetupPanel.Visibility = Visibility.Visible;
            PasswordPanel.Visibility = Visibility.Collapsed;
            return;
        }
        InsecureText.Visibility = Addresses.IsInsecurePublic(args.Found.Base) ? Visibility.Visible : Visibility.Collapsed;
        UsernameBox.Text = args.Server.Username ?? "";
        if (UsernameBox.Text.Length > 0) PasswordInput.Focus(FocusState.Programmatic);
        else UsernameBox.Focus(FocusState.Programmatic);
    }

    protected override void OnNavigatedFrom(NavigationEventArgs e) => codeRun?.Cancel();

    void OnBack(object sender, RoutedEventArgs e)
    {
        if (Frame.CanGoBack) Frame.GoBack();
    }

    // ----- password -----

    bool CanSubmit => !busy && UsernameBox.Text.Trim().Length > 0 && PasswordInput.Password.Length > 0;

    void OnFieldChanged(object sender, TextChangedEventArgs e) => SignInButton.IsEnabled = CanSubmit;

    void OnPasswordChanged(object sender, RoutedEventArgs e) => SignInButton.IsEnabled = CanSubmit;

    void OnFieldKeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key != VirtualKey.Enter) return;
        e.Handled = true;
        if (ReferenceEquals(sender, UsernameBox) && PasswordInput.Password.Length == 0) PasswordInput.Focus(FocusState.Keyboard);
        else OnSignIn(sender, e);
    }

    async void OnSignIn(object sender, RoutedEventArgs e)
    {
        if (!CanSubmit) return;
        busy = true;
        SignInButton.IsEnabled = false;
        SignInButton.Content = "Signing in…";
        PasswordError.Visibility = Visibility.Collapsed;
        try
        {
            var login = await api.Login(UsernameBox.Text.Trim(), PasswordInput.Password, AppState.DeviceName);
            App.State.SignedIn(args.Server, login);
        }
        catch (ApiException ex)
        {
            PasswordError.Text = ex.Message;
            PasswordError.Visibility = Visibility.Visible;
        }
        finally
        {
            busy = false;
            SignInButton.Content = "Sign in";
            SignInButton.IsEnabled = CanSubmit;
        }
    }

    // ----- code -----

    void OnUseCode(object sender, RoutedEventArgs e)
    {
        PasswordPanel.Visibility = Visibility.Collapsed;
        CodePanel.Visibility = Visibility.Visible;
        StartCode();
    }

    void OnUsePassword(object sender, RoutedEventArgs e)
    {
        codeRun?.Cancel();
        CodePanel.Visibility = Visibility.Collapsed;
        PasswordPanel.Visibility = Visibility.Visible;
    }

    void OnCodeRetry(object sender, RoutedEventArgs e) => StartCode();

    void StartCode()
    {
        codeRun?.Cancel();
        codeRun = new CancellationTokenSource();
        _ = RunCode(codeRun.Token);
    }

    void CodeFailed(string message)
    {
        CodeError.Text = message;
        CodeError.Visibility = Visibility.Visible;
        CodeRetry.Visibility = Visibility.Visible;
    }

    /// <summary>Asks for a code, then waits for someone to approve it; a new code when it expires.</summary>
    async Task RunCode(CancellationToken ct)
    {
        CodeError.Visibility = Visibility.Collapsed;
        CodeRetry.Visibility = Visibility.Collapsed;
        CodeText.Text = "…";
        CodeHelp.Text = $"On your phone or computer, open {Addresses.Display(api.Base)}/link and enter this code:";
        try
        {
            while (!ct.IsCancellationRequested)
            {
                CodeResponse started;
                try
                {
                    started = await api.StartCodeSignIn(AppState.DeviceName, ct);
                }
                catch (ApiException ex)
                {
                    if (ex.NotFound)
                    {
                        // A server from before code sign-in.
                        OnUsePassword(this, new RoutedEventArgs());
                        UseCodeButton.Visibility = Visibility.Collapsed;
                    }
                    else
                    {
                        CodeFailed(ex.Message);
                    }
                    return;
                }
                CodeText.Text = Format.Code(started.Code);
                var expired = false;
                while (!expired)
                {
                    await Task.Delay(Math.Clamp(started.Interval, 1, 10) * 1000, ct);
                    CodePollResponse poll;
                    try
                    {
                        poll = await api.PollCodeSignIn(started.Secret, ct);
                    }
                    catch (ApiException ex) when (ex.Unreachable)
                    {
                        continue;
                    }
                    catch (ApiException ex)
                    {
                        CodeFailed(ex.Message);
                        return;
                    }
                    switch (poll.Status)
                    {
                        case "approved" when poll.Token is { } token && poll.User is { } user:
                            App.State.SignedIn(args.Server, new LoginResponse(token, user));
                            return;
                        case "expired":
                            expired = true;
                            break;
                    }
                }
            }
        }
        catch (OperationCanceledException)
        {
        }
    }
}
