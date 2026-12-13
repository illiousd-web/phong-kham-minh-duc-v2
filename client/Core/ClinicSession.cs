using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;

namespace MinhDuc.Core;

public sealed record Identity(long Id, string DisplayName, IReadOnlyCollection<string> Roles);

public sealed class LoginRejectedException : Exception;

public static class ClinicEndpoint
{
    public static Uri Validate(string address)
    {
        if (!Uri.TryCreate(address.Trim(), UriKind.Absolute, out var uri) ||
            !string.Equals(uri.Scheme, Uri.UriSchemeHttps, StringComparison.OrdinalIgnoreCase) ||
            string.IsNullOrEmpty(uri.Host) || uri.UserInfo.Length != 0 ||
            uri.PathAndQuery != "/" || uri.Fragment.Length != 0)
            throw new ArgumentException("Nhập địa chỉ gốc HTTPS, không kèm đường dẫn hay thông tin đăng nhập.");
        return uri;
    }

    // Keep platform TLS certificate/host verification. Never resend credentials via a redirect.
    internal static HttpClientHandler Transport() => new() { AllowAutoRedirect = false, UseCookies = false };
}

/// <summary>One in-memory session owned by the UI thread. No credential persistence.</summary>
public sealed class ClinicSession : IDisposable
{
    private readonly HttpClient client;
    private byte[]? bearer;
    private bool disposed;
    public Identity? User { get; private set; }

    public ClinicSession(string address) : this(ClinicEndpoint.Validate(address), ClinicEndpoint.Transport()) { }

    internal ClinicSession(Uri endpoint, HttpMessageHandler transport) =>
        client = new HttpClient(transport) { BaseAddress = endpoint, Timeout = TimeSpan.FromSeconds(10) };

    public async Task SignInAsync(string username, string password, CancellationToken cancellation)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        Clear();
        byte[]? candidate = null;
        try
        {
            using (var payload = JsonContent.Create(new { username, password }))
            using (var response = await client.PostAsync("/api/v2/login", payload, cancellation))
            {
                if (response.StatusCode is HttpStatusCode.Unauthorized or HttpStatusCode.Forbidden)
                    throw new LoginRejectedException();
                response.EnsureSuccessStatusCode();
                using var json = await JsonDocument.ParseAsync(await response.Content.ReadAsStreamAsync(cancellation),
                    cancellationToken: cancellation);
                var value = json.RootElement.GetProperty("token").GetString();
                if (value is null || value.Length != 64 || !value.All(Uri.IsHexDigit)) throw new JsonException();
                candidate = Encoding.ASCII.GetBytes(value);
            }
            using var request = Authorized(HttpMethod.Get, "/api/v2/session", candidate);
            using var session = await client.SendAsync(request, cancellation);
            session.EnsureSuccessStatusCode();
            using var identity = await JsonDocument.ParseAsync(await session.Content.ReadAsStreamAsync(cancellation),
                cancellationToken: cancellation);
            var root = identity.RootElement;
            if (root.GetProperty("locked").GetBoolean()) throw new LoginRejectedException();
            var id = root.GetProperty("id").GetInt64();
            var name = root.GetProperty("display_name").GetString();
            var roles = root.GetProperty("roles").EnumerateArray()
                .Select(item => item.GetString() ?? throw new JsonException()).ToArray();
            if (id <= 0 || string.IsNullOrWhiteSpace(name) || roles.Length == 0) throw new JsonException();
            cancellation.ThrowIfCancellationRequested();
            ObjectDisposedException.ThrowIf(disposed, this);
            User = new Identity(id, name, Array.AsReadOnly(roles));
            bearer = candidate;
            candidate = null;
        }
        finally
        {
            if (candidate is not null) CryptographicOperations.ZeroMemory(candidate);
        }
    }

    public async Task SignOutAsync(CancellationToken cancellation)
    {
        using var request = bearer is null ? null : Authorized(HttpMethod.Post, "/api/v2/logout", bearer);
        Clear(); // Local sign-out must never depend on the network.
        if (request is null) return;
        using var response = await client.SendAsync(request, cancellation);
        if (response.StatusCode != HttpStatusCode.Unauthorized) response.EnsureSuccessStatusCode();
    }

    internal async Task<T> CallAsync<T>(HttpMethod method, string path, object? body,
        string? key, CancellationToken cancellation)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        var token = bearer ?? throw new ClinicProblem(401, new ApiProblem { Code = "INVALID_SESSION" });
        using var request = Authorized(method, "/api/v2/" + path, token);
        if (body is not null) request.Content = JsonContent.Create(body, options: ClinicApi.Json);
        if (key is not null) request.Headers.Add("Idempotency-Key", key);
        using var response = await client.SendAsync(request, cancellation);
        if (!response.IsSuccessStatusCode)
        {
            ApiProblem? problem;
            try { problem = await response.Content.ReadFromJsonAsync<ApiProblem>(ClinicApi.Json, cancellation); }
            catch (JsonException) { problem = null; }
            catch (NotSupportedException) { problem = null; }
            throw new ClinicProblem((int)response.StatusCode, problem);
        }
        return await response.Content.ReadFromJsonAsync<T>(ClinicApi.Json, cancellation)
            ?? throw new JsonException();
    }

    private static HttpRequestMessage Authorized(HttpMethod method, string path, byte[] token)
    {
        var request = new HttpRequestMessage(method, path);
        request.Headers.Authorization = new("Bearer", Encoding.ASCII.GetString(token));
        return request;
    }

    private void Clear()
    {
        if (bearer is not null) CryptographicOperations.ZeroMemory(bearer);
        bearer = null;
        User = null;
    }

    public void Dispose()
    {
        disposed = true;
        Clear();
        client.Dispose();
    }
}
