using System.Net;
using System.Net.Http.Headers;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization.Metadata;

namespace Watchip.Core;

/// <summary>A request that failed: status 0 when the server couldn't be reached.</summary>
public sealed class ApiException(int status, string message) : Exception(message)
{
    public int Status { get; } = status;
    public bool Unauthorized => Status == 401;
    public bool NotFound => Status == 404;
    public bool Unreachable => Status == 0;
}

/// <summary>
/// The API of one Watchip server, reached at <see cref="Base"/> (which may
/// include a path, behind a reverse proxy). Signed in when <see cref="Token"/> is set.
/// </summary>
public sealed class WatchipApi(HttpClient http, Uri baseUrl, string? token, Action? onUnauthorized = null)
{
    static readonly MediaTypeHeaderValue JsonType = new("application/json") { CharSet = "utf-8" };

    public Uri Base { get; } = baseUrl;
    public string? Token { get; } = token;

    /// <summary>The absolute URL of a server path such as `/api/play/...`.</summary>
    public Uri Url(string path) => Resolve(Base, path);

    /// <summary>[path] (`/api/...`, with any query) under [base], keeping base's own path.</summary>
    public static Uri Resolve(Uri baseUrl, string path) => new(baseUrl.ToString().TrimEnd('/') + path);

    /// <summary>Artwork from the server's TMDB cache; <paramref name="size"/> is a TMDB size such as w342.</summary>
    public string? ImageUrl(string? path, string size) =>
        string.IsNullOrEmpty(path) ? null : Url($"/api/images/{size}{path}").ToString();

    public Task<ServerInfo> Server(CancellationToken ct = default) => Get(ApiJson.Default.ServerInfo, "/api/server", ct);

    public Task<LoginResponse> Login(string username, string password, string device, CancellationToken ct = default) =>
        Send(ApiJson.Default.LoginResponse, "POST", "/api/auth/login",
            Encode(new LoginRequest(username, password, device), ApiJson.Default.LoginRequest), ct);

    public async Task Logout(CancellationToken ct = default) => await Text("POST", "/api/auth/logout", null, ct);

    public Task<CodeResponse> StartCodeSignIn(string device, CancellationToken ct = default) =>
        Send(ApiJson.Default.CodeResponse, "POST", "/api/auth/code", Encode(new CodeRequest(device), ApiJson.Default.CodeRequest), ct);

    public Task<CodePollResponse> PollCodeSignIn(string secret, CancellationToken ct = default) =>
        Send(ApiJson.Default.CodePollResponse, "POST", "/api/auth/code/poll", Encode(new CodePoll(secret), ApiJson.Default.CodePoll), ct);

    public Task<CodeApproved> ApproveCode(string code, CancellationToken ct = default) =>
        Send(ApiJson.Default.CodeApproved, "POST", "/api/auth/code/approve", Encode(new CodeApprove(code), ApiJson.Default.CodeApprove), ct);

    public Task<User> Me(CancellationToken ct = default) => Get(ApiJson.Default.User, "/api/auth/me", ct);

    public Task<Preferences> Preferences(CancellationToken ct = default) =>
        Get(ApiJson.Default.Preferences, "/api/auth/me/preferences", ct);

    public Task<Preferences> SetAutoplay(bool on, CancellationToken ct = default) =>
        Send(ApiJson.Default.Preferences, "PUT", "/api/auth/me/preferences", Encode(new AutoplayUpdate(on), ApiJson.Default.AutoplayUpdate), ct);

    /// <summary>The subtitle language to start videos with: a code, "und", or null for none.</summary>
    public async Task SetSubtitleLanguage(string? language, CancellationToken ct = default)
    {
        // Null has to be sent: a field left out means "unchanged".
        var body = new JsonObject { ["subtitle_language"] = language };
        await Text("PUT", "/api/auth/me/preferences", body.ToJsonString(), ct);
    }

    public Task<Home> Home(CancellationToken ct = default) => Get(ApiJson.Default.Home, "/api/home", ct);

    public Task<List<Library>> Libraries(CancellationToken ct = default) =>
        Get(ApiJson.Default.ListLibrary, "/api/libraries", ct);

    public Task<ItemsPage> LibraryItems(long id, string sort, int offset, int limit, CancellationToken ct = default) =>
        Get(ApiJson.Default.ItemsPage, $"/api/libraries/{id}/items?sort={Uri.EscapeDataString(sort)}&offset={offset}&limit={limit}", ct);

    public async Task<ItemDetail> Item(long id, CancellationToken ct = default)
    {
        var text = await Text("GET", $"/api/items/{id}", null, ct);
        var item = Decode(text, ApiJson.Default.Item);
        var extras = Decode(text, ApiJson.Default.ItemExtras);
        return new ItemDetail(item, extras);
    }

    public Task<List<Item>> Children(long id, CancellationToken ct = default) =>
        Get(ApiJson.Default.ListItem, $"/api/items/{id}/children", ct);

    public Task<List<Item>> Search(string query, CancellationToken ct = default) =>
        Get(ApiJson.Default.ListItem, "/api/search?q=" + Uri.EscapeDataString(query), ct);

    public Task<Item> SetWatched(long id, bool watched, CancellationToken ct = default) =>
        Send(ApiJson.Default.Item, "PUT", $"/api/items/{id}/watched", Encode(new WatchedUpdate(watched), ApiJson.Default.WatchedUpdate), ct);

    public async Task Progress(long id, double position, double? duration, CancellationToken ct = default) =>
        await Text("POST", $"/api/items/{id}/progress", Encode(new ProgressReport(position, duration), ApiJson.Default.ProgressReport), ct);

    public Task<PlayResponse> Play(long id, PlayRequest request, CancellationToken ct = default) =>
        Send(ApiJson.Default.PlayResponse, "POST", $"/api/items/{id}/play", Encode(request, ApiJson.Default.PlayRequest), ct);

    public async Task StopPlayback(string sessionId, CancellationToken ct = default) =>
        await Text("DELETE", $"/api/play/{sessionId}", null, ct);

    public Task<SubtitleSyncResult> SyncSubtitles(long itemId, SubtitleSyncRequest request, CancellationToken ct = default) =>
        Send(ApiJson.Default.SubtitleSyncResult, "POST", $"/api/items/{itemId}/subtitles/sync",
            Encode(request, ApiJson.Default.SubtitleSyncRequest), ct);

    /// <summary>Moves a text track's subtitles; kept on the server for everyone who plays the file.</summary>
    public Task<SubtitleTiming> SetSubtitleTiming(long itemId, SubtitleTimingUpdate update, CancellationToken ct = default) =>
        Send(ApiJson.Default.SubtitleTiming, "PUT", $"/api/items/{itemId}/subtitles/timing",
            Encode(update, ApiJson.Default.SubtitleTimingUpdate), ct);

    /// <summary>Searches the subtitle sites the server is set up with; <paramref name="language"/> null for its first suggestion.</summary>
    public Task<OnlineSubtitleSearch> SearchSubtitles(long itemId, string? language, long? fileId, CancellationToken ct = default)
    {
        var query = new List<string>();
        if (language != null) query.Add("language=" + Uri.EscapeDataString(language));
        if (fileId != null) query.Add("file_id=" + fileId);
        var path = $"/api/items/{itemId}/subtitles/online" + (query.Count == 0 ? "" : "?" + string.Join("&", query));
        return Get(ApiJson.Default.OnlineSubtitleSearch, path, ct);
    }

    /// <summary>Downloads a search result next to the video and adds it to the playback session.</summary>
    public Task<SubtitleDownload> DownloadSubtitle(long itemId, OnlineSubtitle candidate, long? fileId, string? sessionId, CancellationToken ct = default)
    {
        var body = new JsonObject { ["candidate"] = candidate.Json.DeepClone() };
        if (fileId != null) body["file_id"] = fileId;
        if (sessionId != null) body["session_id"] = sessionId;
        return Send(ApiJson.Default.SubtitleDownload, "POST", $"/api/items/{itemId}/subtitles/online", body.ToJsonString(), ct);
    }

    /// <summary>A text subtitle track as WebVTT, and whether the server is still reading it (202).</summary>
    public async Task<(string Text, bool Partial)> SubtitleText(Uri url, CancellationToken ct = default)
    {
        using var request = Request(HttpMethod.Get, url, null);
        HttpResponseMessage response;
        try
        {
            response = await http.SendAsync(request, ct);
        }
        catch (HttpRequestException)
        {
            throw new ApiException(0, "Can't reach the Watchip server.");
        }
        catch (TaskCanceledException) when (!ct.IsCancellationRequested)
        {
            throw new ApiException(0, "The Watchip server didn't answer.");
        }
        using (response)
        {
            if (!response.IsSuccessStatusCode)
                throw new ApiException((int)response.StatusCode, $"Subtitles couldn't be loaded ({(int)response.StatusCode})");
            return (await response.Content.ReadAsStringAsync(ct), response.StatusCode == HttpStatusCode.Accepted);
        }
    }

    Task<T> Get<T>(JsonTypeInfo<T> type, string path, CancellationToken ct) => Send(type, "GET", path, null, ct);

    async Task<T> Send<T>(JsonTypeInfo<T> type, string method, string path, string? json, CancellationToken ct)
    {
        var text = await Text(method, path, json, ct);
        return Decode(string.IsNullOrWhiteSpace(text) ? "{}" : text, type);
    }

    static T Decode<T>(string text, JsonTypeInfo<T> type)
    {
        try
        {
            return JsonSerializer.Deserialize(text, type) ?? throw new ApiException(0, "The server sent an empty answer.");
        }
        catch (JsonException)
        {
            throw new ApiException(0, "The server's answer couldn't be read.");
        }
    }

    static string Encode<T>(T body, JsonTypeInfo<T> type) => JsonSerializer.Serialize(body, type);

    async Task<string> Text(string method, string path, string? json, CancellationToken ct)
    {
        if (json == null && method is "POST" or "PUT") json = "{}";
        using var request = Request(new HttpMethod(method), Url(path), json);
        HttpResponseMessage response;
        try
        {
            response = await http.SendAsync(request, ct);
        }
        catch (HttpRequestException)
        {
            throw new ApiException(0, "Can't reach the Watchip server.");
        }
        catch (TaskCanceledException) when (!ct.IsCancellationRequested)
        {
            throw new ApiException(0, "The Watchip server didn't answer.");
        }
        using (response)
        {
            var text = await response.Content.ReadAsStringAsync(ct);
            if (!response.IsSuccessStatusCode)
            {
                var status = (int)response.StatusCode;
                if (status == 401 && Token != null) onUnauthorized?.Invoke();
                string? message = null;
                try
                {
                    message = JsonSerializer.Deserialize(text, ApiJson.Default.ErrorBody)?.Error;
                }
                catch (JsonException)
                {
                }
                throw new ApiException(status, message ?? $"Request failed ({status})");
            }
            return text;
        }
    }

    HttpRequestMessage Request(HttpMethod method, Uri url, string? json)
    {
        var request = new HttpRequestMessage(method, url);
        if (Token != null) request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", Token);
        if (json != null)
        {
            request.Content = new StringContent(json, Encoding.UTF8);
            request.Content.Headers.ContentType = JsonType;
        }
        return request;
    }
}
