// What this iPhone, iPad or Apple TV plays without the server converting
// it, sent with every play request.

import Foundation
#if canImport(VideoToolbox)
import VideoToolbox
#endif

public enum DeviceCapabilities {
    /// What AVPlayer plays on a device with the given hardware decoders.
    /// `limitTo1080p` is for the Apple TV HD, which can't decode 4K.
    public static func make(hevc: Bool, av1: Bool, limitTo1080p: Bool) -> Capabilities {
        var video = ["h264"]
        if hevc { video.append("hevc") }
        if av1 { video.append("av1") }
        // AVPlayer doesn't open Matroska, WebM or plain MPEG-TS files; the
        // server copies their video into HLS instead, which costs it little.
        return Capabilities(
            containers: ["mp4", "mov"],
            videoCodecs: video,
            audioCodecs: ["aac", "mp3", "ac3", "eac3", "alac", "flac"],
            maxWidth: limitTo1080p ? 1920 : nil,
            maxHeight: limitTo1080p ? 1080 : nil,
            // H.264 comes in MPEG-TS segments and HEVC in fragmented MP4,
            // both of which Apple's HLS player takes, with Dolby audio too.
            hlsVideoCodecs: hevc ? ["h264", "hevc"] : ["h264"],
            hlsAudioCodecs: ["aac", "ac3", "eac3"]
        )
    }

    /// This device's capabilities.
    public static let current: Capabilities = {
        #if canImport(VideoToolbox)
        let hevc = VTIsHardwareDecodeSupported(kCMVideoCodecType_HEVC)
        let av1 = VTIsHardwareDecodeSupported(CMVideoCodecType(0x6176_3031)) // 'av01'
        #else
        let hevc = false
        let av1 = false
        #endif
        #if os(tvOS)
        // Every Apple TV that decodes HEVC in hardware (the 4K models)
        // plays 4K; the Apple TV HD stops at 1080p.
        let limit = !hevc
        #else
        let limit = false
        #endif
        return make(hevc: hevc, av1: av1, limitTo1080p: limit)
    }()
}
