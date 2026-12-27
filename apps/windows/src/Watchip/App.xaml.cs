using Microsoft.UI.Xaml;

namespace Watchip;

public partial class App : Application
{
    /// <summary>The app's one window.</summary>
    public static MainWindow Window { get; private set; } = null!;

    /// <summary>Saved servers and the signed-in session.</summary>
    public static AppState State { get; private set; } = null!;

    public App()
    {
        InitializeComponent();
        UnhandledException += (_, e) => Log.Error("Unhandled", e.Exception);
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        State = new AppState(Microsoft.UI.Dispatching.DispatcherQueue.GetForCurrentThread());
        _ = DeviceCapabilities.Detect();
        Window = new MainWindow();
        Window.Activate();
        Window.Start();
    }
}
