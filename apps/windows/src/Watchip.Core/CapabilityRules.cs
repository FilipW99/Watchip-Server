namespace Watchip.Core;

/// <summary>
/// What a Windows PC plays without the server converting it, from the
/// decoders Windows has (Media Foundation, plus the HEVC, AV1 and Web Media
/// extensions where installed), in the server's (ffprobe's) codec names.
/// The app finds the decoders; this decides what to tell the server.
/// </summary>
public static class CapabilityRules
{
    /// <summary>Containers Windows' media player reads from a web address.</summary>
    public static readonly IReadOnlyList<string> Containers = ["mp4", "mov", "mkv", "webm", "ts"];

    /// <summary>Codecs the server may copy into HLS for this app: H.264 in MPEG-TS and HEVC in fMP4; AAC and MP3 sound.</summary>
    static readonly string[] HlsVideo = ["h264", "hevc"];
    static readonly string[] HlsAudio = ["aac", "mp3"];

    /// <summary>The capabilities for the decoders found, in the order the server expects.</summary>
    public static Capabilities Build(IEnumerable<string> video, IEnumerable<string> audio)
    {
        var videoCodecs = video.Distinct().ToList();
        var audioCodecs = audio.Distinct().ToList();
        // MKV and WebM need nothing extra, but WebM is only worth playing directly with VP9 or AV1.
        var containers = Containers.Where(c => c != "webm" || videoCodecs.Contains("vp9") || videoCodecs.Contains("av1")).ToList();
        return new Capabilities
        {
            Containers = containers,
            VideoCodecs = videoCodecs,
            AudioCodecs = audioCodecs,
            // Windows' H.264 decoder plays 8-bit only.
            H264TenBit = false,
            HlsVideoCodecs = HlsVideo.Where(videoCodecs.Contains).ToList(),
            HlsAudioCodecs = HlsAudio.Where(audioCodecs.Contains).ToList(),
        };
    }

    /// <summary>Media Foundation's decoder subtypes (GUIDs) and the server's names for them.</summary>
    public static readonly IReadOnlyDictionary<string, string> VideoSubtypes = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase)
    {
        ["{34363248-0000-0010-8000-00AA00389B71}"] = "h264", // MFVideoFormat_H264
        ["{43564548-0000-0010-8000-00AA00389B71}"] = "hevc", // MFVideoFormat_HEVC
        ["{30395056-0000-0010-8000-00AA00389B71}"] = "vp9", // MFVideoFormat_VP90
        ["{30385056-0000-0010-8000-00AA00389B71}"] = "vp8", // MFVideoFormat_VP80
        ["{31305641-0000-0010-8000-00AA00389B71}"] = "av1", // MFVideoFormat_AV1
        ["{E06D8026-DB46-11CF-B4D1-00805F6CBBEA}"] = "mpeg2video", // MFVideoFormat_MPEG2
        ["{5634504D-0000-0010-8000-00AA00389B71}"] = "mpeg4", // MFVideoFormat_MP4V
        ["{31435657-0000-0010-8000-00AA00389B71}"] = "vc1", // MFVideoFormat_WVC1
    };

    public static readonly IReadOnlyDictionary<string, string> AudioSubtypes = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase)
    {
        ["{00001610-0000-0010-8000-00AA00389B71}"] = "aac", // MFAudioFormat_AAC
        ["{00001600-0000-0010-8000-00AA00389B71}"] = "aac", // MFAudioFormat_ADTS
        ["{00000055-0000-0010-8000-00AA00389B71}"] = "mp3", // MFAudioFormat_MP3
        ["{00000092-0000-0010-8000-00AA00389B71}"] = "ac3", // MFAudioFormat_Dolby_AC3_SPDIF
        ["{E06D802C-DB46-11CF-B4D1-00805F6CBBEA}"] = "ac3", // MFAudioFormat_Dolby_AC3 (MPEG-2 subtype)
        ["{A7FB87AF-2D02-42FB-A4D4-05CD93843BDD}"] = "eac3", // MFAudioFormat_Dolby_DDPlus
        ["{0000F1AC-0000-0010-8000-00AA00389B71}"] = "flac", // MFAudioFormat_FLAC
        ["{0000704F-0000-0010-8000-00AA00389B71}"] = "opus", // MFAudioFormat_Opus
        ["{8D2FD10B-5841-4A6B-8905-588FEC1ADED9}"] = "vorbis", // MFAudioFormat_Vorbis
        ["{00006C61-0000-0010-8000-00AA00389B71}"] = "alac", // MFAudioFormat_ALAC
        ["{00000008-0000-0010-8000-00AA00389B71}"] = "dts", // MFAudioFormat_DTS
    };

    /// <summary>The server's names for a list of decoder subtypes.</summary>
    public static IEnumerable<string> Names(IEnumerable<string> subtypes, IReadOnlyDictionary<string, string> table) =>
        subtypes.Select(s => table.GetValueOrDefault(s.Trim())).OfType<string>().Distinct();
}
