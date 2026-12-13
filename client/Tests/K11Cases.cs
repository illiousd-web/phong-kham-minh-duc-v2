using System.Net;
using System.Reflection;
using System.Text.Json;
using MinhDuc.Core;

internal static class K11Cases
{
    public static IEnumerable<(string Name, Func<Task> Run)> All()
    {
        yield return ("K11: K1 account fields, ten exact roles, Unicode and UTF-8 limits", Validation);
        yield return ("K11: list, create and refresh only after server confirmation", Create);
        yield return ("K11: duplicate username is a field error; no reflected secret or retry", Duplicate);
        yield return ("K11: replace roles, lock, unlock, admin reset; refresh each time", Manage);
        yield return ("K11: last active admin and self-targeting blocked before any write", LastAdmin);
        yield return ("K14: last active stockkeeper and self-removal warnings", LastStockkeeper);
        yield return ("K11: personal password for non-admin, wrong current, revocation after success", Own);
        yield return ("K11: stale authorization, session expiry and malformed list fail closed", Denied);
        yield return ("K11: timeout, invalid acknowledgement and network failure never replay writes", Uncertain);
        yield return ("K11: single in-flight write; saved but failed refresh needs explicit GET", Pending);
    }

    private static readonly string NewValue = new('a', 16);
    private static readonly string OldValue = new('b', 16);
    private static readonly Account Admin = new(1, "owner", "Quản trị thử", ["admin"], false);
    private static readonly Account Other = new(2, "demo.2", "Thử nghiệm", ["doctor"], false);

    private static void Check(bool value, string message)
    {
        if (!value) throw new Exception(message);
    }

    private static async Task<AccountError> Reject(Func<Task> work, string field = "")
    {
        try { await work(); }
        catch (AccountError error)
        {
            Check(error.Field == field, "expected error at " + field);
            Check(!error.Message.Contains(NewValue) && !error.Message.Contains(OldValue), "secret in error");
            return error;
        }
        throw new Exception("unexpected success");
    }

    private static async Task Validation()
    {
        using var server = new Server();
        var m = await server.Open();
        Check(AccountRules.Roles.Keys.ToHashSet().SetEquals(
            ["reception", "doctor", "nurse", "lab", "lab_tech", "imaging_tech", "pharmacy", "cashier", "manager", "admin", "ksk", "stockkeeper"]), "roles");
        var min = string.Concat(Enumerable.Repeat("😀", 12));
        var max = string.Concat(Enumerable.Repeat("😀", 64));
        AccountRules.ValidateCreate(new string('a', 64), new string('đ', 120), ["admin", "doctor"], min, min);
        AccountRules.ValidatePassword(max, max);
        foreach (var name in new[] { "", "abc 123", "B", "điều", "abc\n", new string('a', 65) })
            await Reject(() => m.CreateAsync(name, "Tên", ["doctor"], min, min, default), "username");
        foreach (var display in new[] { " ", "a\0", new string('đ', 121) })
            await Reject(() => m.CreateAsync("a", display, ["doctor"], min, min, default), "display_name");
        foreach (string[] roles in new string[][] { [], ["Doctor"], ["doctor", "doctor"] })
            await Reject(() => m.RolesAsync(2, roles, default), "roles");
        foreach (var secret in new[] { min[..^2], max + "a", new string(' ', 12) })
            await Reject(() => m.ResetAsync(2, secret, secret, default), "password");
        await Reject(() => m.ChangePasswordAsync("", min, min, default), "current_password");
        await Reject(() => m.ChangePasswordAsync(OldValue, min, max, default), "repeat");
        await Reject(() => m.ResetAsync(2, min, max, default), "repeat");
        await Reject(() => m.CreateAsync("a", "Tên", ["admin"], min, max, default), "repeat");
        Check(server.Writes == 0, "invalid fields must not send");
    }

    private static async Task Create()
    {
        using var server = new Server();
        var m = await server.Open();
        Check(m.Loaded && m.Accounts.Count == 2 && m.Accounts[1].Username == Other.Username, "list data");
        server.Write = (path, json) =>
        {
            Check(path == "users" && server.Reads == 1, "correct create route and order");
            Fields(json, "username", "display_name", "roles", "password");
            Check(json.GetProperty("username").GetString() == "new.name" &&
                  json.GetProperty("display_name").GetString() == "Mẫu mới" &&
                  json.GetProperty("roles").Deserialize<string[]>()!.SequenceEqual(["doctor", "admin"]) &&
                  json.GetProperty("password").GetString() == NewValue, "exact creation payload");
            server.Rows = [Admin, Other, new(3, "new.name", "Tên trả về", ["doctor", "admin"], false)];
            return Response(new { id = 3 });
        };
        await m.CreateAsync("new.name", "Mẫu mới", ["doctor", "admin"], NewValue, NewValue, default);
        Check(server.Reads == 2 && server.Writes == 1 && m.Accounts[2].DisplayName == "Tên trả về", "server refresh");
    }

    private static async Task Duplicate()
    {
        using var server = new Server { Write = (_, _) => Problem(409, "CONFLICT") };
        var m = await server.Open();
        await Reject(() => m.CreateAsync("owner", "Mẫu", ["admin"], NewValue, NewValue, default), "username");
        Check(server.Writes == 1 && server.Reads == 1 && m.Loaded && !m.Busy, "no retry/no unnecessary refresh");
    }

    private static async Task Manage()
    {
        using var server = new Server();
        var m = await server.Open();
        server.Write = (path, data) =>
        {
            Check(data.GetProperty("id").GetInt64() == 2 && server.Reads == server.Writes, "correct target and GETs");
            Check(path == new[] { "users/roles", "users/lock", "users/unlock", "users/reset-password" }[server.Writes - 1],
                "endpoint order");
            if (path == "users/roles")
            {
                Fields(data, "id", "roles");
                var roles = data.GetProperty("roles").Deserialize<string[]>()!;
                Check(roles.SequenceEqual(["pharmacy", "admin"]), "replace, not append");
                server.Rows[1] = Other with { Roles = roles };
            }
            else if (path == "users/reset-password")
            {
                Fields(data, "id", "new_password");
                Check(data.GetProperty("new_password").GetString() == NewValue, "reset body");
            }
            else
            {
                Fields(data, "id");
                server.Rows[1] = server.Rows[1] with { Locked = path == "users/lock" };
            }
            return Response(new { ok = true });
        };
        await m.RolesAsync(2, ["pharmacy", "admin"], default);
        Check(m.Accounts[1].Roles.SequenceEqual(["pharmacy", "admin"]), "updated roles");
        await m.LockAsync(2, true, default);
        Check(m.Accounts[1].Locked, "lock");
        await m.LockAsync(2, false, default);
        Check(!m.Accounts[1].Locked, "unlock");
        await m.ResetAsync(2, NewValue, NewValue, default);
        Check(server.Writes == 4 && server.Reads == 5 && server.Session.User is not null, "reset does not revoke actor");
    }

    private static async Task LastAdmin()
    {
        using var server = new Server { Rows = [Admin, Other with { Locked = true, Roles = ["admin"] }] };
        var m = await server.Open();
        var last = await Reject(() => m.LockAsync(1, true, default));
        Check(last.Message.Contains("cuối cùng") && last.Message.Contains("mất quyền quản trị"), "last active admin");
        Check((await Reject(() => m.RolesAsync(1, [], default))).Message.Contains("cuối cùng"), "last before validation");
        server.Rows[1] = Other with { Roles = ["admin"] };
        await m.ReloadAsync(default);
        Check((await Reject(() => m.LockAsync(1, true, default))).Message.Contains("tự khóa"), "self lock");
        Check((await Reject(() => m.RolesAsync(1, ["nurse"], default))).Message.Contains("tự gỡ"), "self demotion");
        await Reject(() => m.RolesAsync(1, ["admin", "doctor"], default));
        await Reject(() => m.ResetAsync(1, NewValue, NewValue, default));
        await Reject(() => m.LockAsync(1, false, default));
        Check(server.Writes == 0, "no bypass of self policy");
    }

    private static async Task LastStockkeeper()
    {
        using var server = new Server { Rows = [Admin, Other with { Roles = ["stockkeeper"] }] };
        var m = await server.Open();
        Check(m.StockWarning(2, true).Contains("thủ kho cuối"), "last keeper lock");
        Check(m.StockWarning(2, false, ["pharmacy"]).Contains("thủ kho cuối"), "last keeper role");
        server.Rows[0] = Admin with { Roles = ["admin", "stockkeeper"] };
        server.Rows[1] = Other with { Roles = ["admin", "stockkeeper"] };
        await m.ReloadAsync(default);
        Check((await Reject(() => m.LockAsync(1, true, default))).Message.Contains("thủ kho"), "self lock");
        Check((await Reject(() => m.RolesAsync(1, ["admin"], default))).Message.Contains("thủ kho"), "self demotion");
        Check(server.Writes == 0 && m.StockWarning(2, true) == "", "another keeper remains");
    }

    private static async Task Own()
    {
        using var server = new Server { Actor = Other };
        var m = await server.Open(load: false);
        await Reject(() => m.ReloadAsync(default));
        Check(server.Reads == 0, "non-admin has no directory");
        var bytes = (byte[])typeof(ClinicSession).GetField("bearer", BindingFlags.Instance | BindingFlags.NonPublic)!
            .GetValue(server.Session)!;
        server.Write = (path, json) =>
        {
            Check(path == "password", "never use admin reset on self");
            Fields(json, "current_password", "new_password");
            Check(json.GetProperty("current_password").GetString() == OldValue &&
                  json.GetProperty("new_password").GetString() == NewValue, "own body");
            return server.Writes == 1 ? Problem(403, "FORBIDDEN") : Response(new { ok = true });
        };
        var denied = await Reject(() => m.ChangePasswordAsync(OldValue, NewValue, NewValue, default), "current_password");
        Check(!denied.Expired && server.Session.User is not null && server.Writes == 1, "wrong current, no logout");
        await m.ChangePasswordAsync(OldValue, NewValue, NewValue, default);
        Check(server.Session.User is null && bytes.All(b => b == 0) && server.Writes == 2 && server.Reads == 0,
            "only successful change forgets revoked credentials, no logout replay");
    }

    private static async Task Denied()
    {
        using var server = new Server { Write = (_, _) => Problem(403, "FORBIDDEN") };
        var m = await server.Open();
        var denied = await Reject(() => m.LockAsync(2, true, default));
        Check(!denied.Saved && denied.Message.Contains("403") && !m.Accounts[1].Locked, "no optimistic lock");
        server.Write = (_, _) => Problem(401, "INVALID_SESSION");
        Check((await Reject(() => m.LockAsync(2, true, default))).Expired && !m.Loaded, "expired session");
        server.Read = () => Response(new[] { new { id = 1, username = "a", display_name = "Test", roles = new[] { "admin" } } });
        await Reject(() => m.ReloadAsync(default));
        Check(!m.Loaded && m.Accounts.Count == 0 && server.Writes == 2, "missing locked cannot imply unlocked");
    }

    private static async Task Uncertain()
    {
        foreach (var kind in new[] { "network", "timeout", "malformed", "503" })
        {
            using var server = new Server
            {
                Write = (_, _) => kind switch
                {
                    "network" => throw new HttpRequestException(NewValue),
                    "timeout" => throw new TaskCanceledException(OldValue),
                    "malformed" => Response(new { ok = false }),
                    _ => Problem(503, "UNAVAILABLE")
                }
            };
            var m = await server.Open();
            var error = await Reject(() => m.ResetAsync(2, NewValue, NewValue, default));
            Check(!error.Saved && server.Writes == 1 && server.Reads == 1 && !m.Busy, "no retry on " + kind);
        }
    }

    private static async Task Pending()
    {
        using var server = new Server();
        var m = await server.Open();
        server.Pause = new(TaskCreationOptions.RunContinuationsAsynchronously);
        server.Write = (_, _) => Response(new { ok = true });
        server.Read = () => throw new HttpRequestException();
        var first = m.LockAsync(2, true, default);
        Check(m.Busy, "posting");
        await Reject(() => m.LockAsync(2, true, default));
        await Reject(() => m.ReloadAsync(default));
        server.Pause.SetResult();
        var error = await Reject(() => first);
        Check(error.Saved && !m.Loaded && !m.Busy && server.Writes == 1 && server.Reads == 2, "failed follow-up");
        await Reject(() => m.LockAsync(2, true, default));
        server.Read = null;
        await m.ReloadAsync(default);
        Check(m.Loaded && server.Reads == 3 && server.Writes == 1, "manual GET only");
    }

    private static HttpResponseMessage Response(object body, int status = 200) => new((HttpStatusCode)status)
    {
        Content = new StringContent(JsonSerializer.Serialize(body, ClinicApi.Json))
    };
    private static HttpResponseMessage Problem(int status, string code) =>
        Response(new { code, status, message = NewValue }, status);

    private static void Fields(JsonElement body, params string[] names) =>
        Check(body.EnumerateObject().Select(p => p.Name).Order().SequenceEqual(names.Order()), "only expected fields");

    private sealed class Server : HttpMessageHandler
    {
        private readonly string token = new('d', 64);
        public Account Actor = Admin;
        public Account[] Rows = [Admin, Other];
        public int Reads, Writes;
        public Func<string, JsonElement, HttpResponseMessage>? Write;
        public Func<HttpResponseMessage>? Read;
        public TaskCompletionSource? Pause;
        public ClinicSession Session { get; private set; } = null!;

        public async Task<AccountManager> Open(bool load = true)
        {
            Session = new ClinicSession(new Uri("https://clinic.internal"), this);
            await Session.SignInAsync(Actor.Username, OldValue, default);
            var manager = new AccountManager(new ClinicApi(Session));
            if (load) await manager.ReloadAsync(default);
            return manager;
        }

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            var uri = request.RequestUri!;
            Check(uri.Scheme == "https" && uri.Query == "" && uri.AbsolutePath.StartsWith("/api/v2/"), "HTTPS path");
            var path = uri.AbsolutePath["/api/v2/".Length..];
            if (path == "login" && request.Method == HttpMethod.Post) return Response(new { token });
            Check(request.Headers.Authorization?.Scheme == "Bearer" &&
                  request.Headers.Authorization.Parameter == token, "bearer");
            if (request.Method == HttpMethod.Get && path == "session") return Response(Actor);
            if (request.Method == HttpMethod.Get && path == "users")
            {
                Reads++;
                return Read?.Invoke() ?? Response(Rows);
            }
            Check(request.Method == HttpMethod.Post && request.Content is not null, "expected K1 mutation");
            Writes++;
            var data = await request.Content!.ReadAsByteArrayAsync(ct);
            using var body = JsonDocument.Parse(data);
            if (Pause is not null) await Pause.Task.WaitAsync(ct);
            return Write?.Invoke(path, body.RootElement) ?? throw new Exception("unexpected write");
        }
    }
}
