using Watchip.Core;
using Windows.Media.Core;

namespace Watchip;

/// <summary>
/// What this PC plays without the server converting it: the decoders
/// Windows has. H.264, AAC and MP3 are always there; HEVC, AV1, VP9 and
/// Dolby sound depend on the PC and the extensions installed from the
/// Microsoft Store (HEVC Video Extensions, AV1 Video Extension, Web Media
/// Extensions). Found once, when the app starts.
/// </summary>
public static class DeviceCapabilities
{
    static Capabilities? cached;

    public static Capabilities Current => cached ?? CapabilityRules.Build(new[] { "h264" }, new[] { "aac", "mp3" });

    /// <summary>Asks Windows which decoders it has.</summary>
    public static async Task Detect()
    {
        if (cached != null) return;
        try
        {
            var query = new CodecQuery();
            var video = await query.FindAllAsync(CodecKind.Video, CodecCategory.Decoder, "");
            var audio = await query.FindAllAsync(CodecKind.Audio, CodecCategory.Decoder, "");
            var videoNames = CapabilityRules.Names(video.SelectMany(c => c.Subtypes), CapabilityRules.VideoSubtypes).ToList();
            var audioNames = CapabilityRules.Names(audio.SelectMany(c => c.Subtypes), CapabilityRules.AudioSubtypes).ToList();
            // Always there on Windows 10 and 11, even if a query misses them.
            if (!videoNames.Contains("h264")) videoNames.Insert(0, "h264");
            foreach (var name in new[] { "aac", "mp3" })
            {
                if (!audioNames.Contains(name)) audioNames.Add(name);
            }
            cached = CapabilityRules.Build(videoNames, audioNames);
            Log.Info($"Decoders: video {string.Join(",", cached.VideoCodecs)}; audio {string.Join(",", cached.AudioCodecs)}");
        }
        catch (Exception e)
        {
            Log.Error("Couldn't list the decoders", e);
        }
    }
}
