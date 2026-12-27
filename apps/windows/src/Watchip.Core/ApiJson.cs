using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;

namespace Watchip.Core;

/// <summary>
/// JSON as the server speaks it: snake_case names, unknown fields ignored,
/// nulls left out of requests (a field left out means "unchanged" to the
/// server). Generated at build time, so it works trimmed.
/// </summary>
[JsonSourceGenerationOptions(
    PropertyNamingPolicy = JsonKnownNamingPolicy.SnakeCaseLower,
    DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
    IgnoreReadOnlyProperties = true,
    NumberHandling = JsonNumberHandling.AllowReadingFromString)]
[JsonSerializable(typeof(ServerInfo))]
[JsonSerializable(typeof(LoginRequest))]
[JsonSerializable(typeof(LoginResponse))]
[JsonSerializable(typeof(CodeRequest))]
[JsonSerializable(typeof(CodeResponse))]
[JsonSerializable(typeof(CodePoll))]
[JsonSerializable(typeof(CodePollResponse))]
[JsonSerializable(typeof(CodeApprove))]
[JsonSerializable(typeof(CodeApproved))]
[JsonSerializable(typeof(User))]
[JsonSerializable(typeof(Preferences))]
[JsonSerializable(typeof(AutoplayUpdate))]
[JsonSerializable(typeof(Home))]
[JsonSerializable(typeof(List<Library>))]
[JsonSerializable(typeof(ItemsPage))]
[JsonSerializable(typeof(Item))]
[JsonSerializable(typeof(ItemExtras))]
[JsonSerializable(typeof(List<Item>))]
[JsonSerializable(typeof(WatchedUpdate))]
[JsonSerializable(typeof(ProgressReport))]
[JsonSerializable(typeof(PlayRequest))]
[JsonSerializable(typeof(PlayResponse))]
[JsonSerializable(typeof(SubtitleSyncRequest))]
[JsonSerializable(typeof(SubtitleSyncResult))]
[JsonSerializable(typeof(SubtitleTimingUpdate))]
[JsonSerializable(typeof(SubtitleTiming))]
[JsonSerializable(typeof(OnlineSubtitleSearch))]
[JsonSerializable(typeof(SubtitleDownload))]
[JsonSerializable(typeof(ErrorBody))]
[JsonSerializable(typeof(JsonObject))]
[JsonSerializable(typeof(SavedServers))]
public partial class ApiJson : JsonSerializerContext;
