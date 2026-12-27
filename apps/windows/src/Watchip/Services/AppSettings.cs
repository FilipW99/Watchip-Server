using System.Text.Json;
using System.Text.Json.Serialization;

namespace Watchip;

/// <summary>This PC's own settings (the server keeps the rest per user).</summary>
public sealed class AppSettings
{
    static readonly string File = Path.Combine(AppPaths.Data, "settings.json");

    /// <summary>The player's volume, 0 to 1.</summary>
    public double Volume { get; set; } = 1;
    public bool Muted { get; set; }

    public static AppSettings Load()
    {
        try
        {
            if (System.IO.File.Exists(File))
                return JsonSerializer.Deserialize(System.IO.File.ReadAllText(File), SettingsJson.Default.AppSettings) ?? new AppSettings();
        }
        catch (Exception e) when (e is IOException or JsonException or UnauthorizedAccessException)
        {
            Log.Error("Settings couldn't be read", e);
        }
        return new AppSettings();
    }

    public void Save()
    {
        try
        {
            Directory.CreateDirectory(AppPaths.Data);
            System.IO.File.WriteAllText(File, JsonSerializer.Serialize(this, SettingsJson.Default.AppSettings));
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            Log.Error("Settings couldn't be saved", e);
        }
    }
}

[JsonSerializable(typeof(AppSettings))]
internal partial class SettingsJson : JsonSerializerContext;
