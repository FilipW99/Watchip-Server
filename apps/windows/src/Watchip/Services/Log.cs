namespace Watchip;

/// <summary>
/// A small log in the app's data folder (%LOCALAPPDATA%\Watchip\watchip.log),
/// for finding out what went wrong on someone's PC. Kept under 1 MB.
/// </summary>
public static class Log
{
    static readonly object Gate = new();
    static readonly string File = Path.Combine(AppPaths.Data, "watchip.log");

    public static void Info(string message) => Write("info", message);

    public static void Error(string message, Exception? e = null) => Write("error", e == null ? message : $"{message}: {e}");

    static void Write(string level, string message)
    {
        try
        {
            lock (Gate)
            {
                Directory.CreateDirectory(AppPaths.Data);
                var info = new FileInfo(File);
                if (info.Exists && info.Length > 1_000_000) info.Delete();
                System.IO.File.AppendAllText(File, $"{DateTime.Now:yyyy-MM-dd HH:mm:ss} {level} {message}{Environment.NewLine}");
            }
        }
        catch (IOException)
        {
        }
        catch (UnauthorizedAccessException)
        {
        }
        System.Diagnostics.Debug.WriteLine($"{level} {message}");
    }
}

public static class AppPaths
{
    /// <summary>Saved servers, settings and the log. WATCHIP_APP_DATA moves it (for tests).</summary>
    public static readonly string Data = Environment.GetEnvironmentVariable("WATCHIP_APP_DATA") is { Length: > 0 } custom
        ? custom
        : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Watchip");
}
