using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed record Account(long Id, string Username, string DisplayName, string[] Roles,
                             [property: JsonRequired] bool Locked);

public sealed partial class ClinicApi
{
    internal Task<Account[]> UsersAsync(CancellationToken ct) =>
        session.CallAsync<Account[]>(HttpMethod.Get, "users", null, null, ct);

    internal Task<JsonElement> UpdateUserAsync(string path, object body, CancellationToken ct) =>
        session.CallAsync<JsonElement>(HttpMethod.Post, path, body, null, ct);

    // K1 has already revoked every session. No second POST /logout.
    internal void EndRevokedSession(Identity actor)
    {
        if (ReferenceEquals(session.User, actor)) session.Dispose();
    }
}

/// <summary>One instance per screen. Holds server profiles, never a password or a pending write.</summary>
public sealed class AccountManager(ClinicApi api)
{
    private int running;
    public bool Busy => Volatile.Read(ref running) != 0;
    public IReadOnlyList<Account> Accounts { get; private set; } = [];
    public bool Loaded { get; private set; }

    public Task ReloadAsync(CancellationToken ct) => RunAsync(null, null, ct);

    public Task CreateAsync(string username, string displayName, string[] roles, string password,
        string repeat, CancellationToken ct)
    {
        AccountRules.ValidateCreate(username, displayName, roles, password, repeat);
        return RunAsync("users", new { username, display_name = displayName, roles = roles.ToArray(), password }, ct);
    }

    public Task LockAsync(long id, bool locked, CancellationToken ct)
    {
        CheckTarget(id, locked);
        return RunAsync(locked ? "users/lock" : "users/unlock", new { id }, ct);
    }

    public Task RolesAsync(long id, string[] roles, CancellationToken ct)
    {
        CheckTarget(id, false, roles);
        AccountRules.ValidateRoles(roles);
        return RunAsync("users/roles", new { id, roles = roles.ToArray() }, ct);
    }

    public Task ResetAsync(long id, string password, string repeat, CancellationToken ct)
    {
        CheckTarget(id, false);
        AccountRules.ValidatePassword(password, repeat);
        return RunAsync("users/reset-password", new { id, new_password = password }, ct);
    }

    public Task ChangePasswordAsync(string current, string password, string repeat, CancellationToken ct)
    {
        AccountRules.ValidateChange(current, password, repeat);
        return RunAsync("password", new { current_password = current, new_password = password }, ct);
    }

    // Snapshot warning only. The server reauthorizes every request and forbids self-targeting.
    // K1 exposes the administrative lock, not temporary login throttling.
    private bool IsLast(long id, string role) => Loaded &&
        Accounts.Any(x => x.Id == id && !x.Locked && x.Roles.Contains(role)) &&
        !Accounts.Any(x => x.Id != id && !x.Locked && x.Roles.Contains(role));

    public bool IsLastAdmin(long id) => IsLast(id, "admin");
    public bool IsLastStockkeeper(long id) => IsLast(id, "stockkeeper");

    public string StockWarning(long id, bool lockAccount, string[]? newRoles = null)
    {
        if (!Loaded || !Accounts.Any(x => x.Id == id && x.Roles.Contains("stockkeeper")) ||
            !lockAccount && (newRoles is null || newRoles.Contains("stockkeeper"))) return "";
        return IsLastStockkeeper(id)
            ? "Đây là thủ kho cuối cùng đang mở. Nếu tiếp tục, không còn người nhập hoặc xuất kho. Hãy bố trí người thay thế trước."
            : id == api.User.Id ? "Bạn không thể tự khóa hoặc tự gỡ quyền thủ kho của mình." : "";
    }

    public string? Warning(long id, bool lockAccount, string[]? newRoles = null)
    {
        var target = Accounts.FirstOrDefault(x => x.Id == id);
        if (!Loaded || target is null) return "Tải lại danh sách trước khi thay đổi tài khoản.";
        var self = id == api.User.Id;
        var removesAdmin = newRoles is not null && !newRoles.Contains("admin");
        var stockWarning = StockWarning(id, lockAccount, newRoles);
        if ((lockAccount || removesAdmin) && IsLastAdmin(id))
            return "Đây là quản trị viên cuối cùng chưa bị khóa. " +
                (self ? "Bạn không thể tự khóa hoặc tự gỡ quyền của mình. " : "") +
                "Hệ thống sẽ mất quyền quản trị. Hãy bố trí một quản trị viên khác trước." +
                (stockWarning.Length > 0 ? " " + stockWarning : "");
        if (!self) return null;
        if (stockWarning.Length > 0) return stockWarning;
        if (lockAccount) return "Bạn không thể tự khóa tài khoản đang dùng. Máy chủ không cho phép thao tác này.";
        if (removesAdmin) return "Bạn không thể tự gỡ quyền quản trị của mình. Hãy nhờ quản trị viên khác.";
        if (newRoles is not null) return "Bạn không thể tự đổi vai trò của mình. Hãy nhờ quản trị viên khác.";
        return "Không thể tự mở khóa hoặc đặt lại mật khẩu qua quản trị. Hãy dùng Đổi mật khẩu cá nhân.";
    }

    private void CheckTarget(long id, bool locked, string[]? roles = null)
    {
        if (Warning(id, locked, roles) is string warning) throw new AccountError(warning);
    }

    private void ForgetList()
    {
        Loaded = false;
        Accounts = [];
    }

    private async Task RunAsync(string? path, object? body, CancellationToken ct)
    {
        if (Interlocked.CompareExchange(ref running, 1, 0) != 0)
            throw new AccountError("Đang xử lý. Không gửi thêm yêu cầu.");
        var saved = false;
        try
        {
            var actor = api.User;
            if (path != "password" && !actor.Roles.Contains("admin"))
                throw new AccountError("Chỉ quản trị viên được quản lý tài khoản.");
            if (path is not null)
            {
                if (path != "password" && !Loaded)
                    throw new AccountError("Tải lại danh sách trước khi thay đổi tài khoản.");
                var sending = api.UpdateUserAsync(path, body!, ct);
                body = null; // Do not retain a password through the follow-up GET.
                var reply = await sending;
                if (reply.ValueKind != JsonValueKind.Object || (path == "users"
                        ? !reply.TryGetProperty("id", out var id) || id.ValueKind != JsonValueKind.Number ||
                          !id.TryGetInt64(out var value) || value <= 0
                        : !reply.TryGetProperty("ok", out var ok) || ok.ValueKind != JsonValueKind.True))
                    throw new JsonException();
                saved = true;
                if (path == "password")
                {
                    ForgetList();
                    api.EndRevokedSession(actor);
                    return;
                }
            }

            ForgetList();
            var users = await api.UsersAsync(ct);
            if (users.Any(u => u is null || u.Id <= 0 || !AccountRules.ValidUsername(u.Username) ||
                               string.IsNullOrEmpty(u.DisplayName) || !AccountRules.ValidRoles(u.Roles)) ||
                users.Select(u => u.Id).Distinct().Count() != users.Length ||
                users.Select(u => u.Username).Distinct().Count() != users.Length ||
                !users.Any(u => u.Id == actor.Id && !u.Locked && u.Roles.Contains("admin")))
                throw new JsonException();
            Accounts = Array.AsReadOnly(users);
            Loaded = true;
        }
        catch (ClinicProblem problem)
        {
            // Do not render arbitrary server response text (it might reflect credentials).
            var failure = Error(saved ? null : path, problem);
            if (failure.Expired) ForgetList();
            if (!saved) throw failure;
            throw new AccountError("Đã lưu nhưng chưa tải lại được danh sách. " + failure.Message,
                expired: failure.Expired, saved: true);
        }
        catch (Exception error) when (error is HttpRequestException or IOException or JsonException
                                      or OperationCanceledException or ObjectDisposedException)
        {
            if (saved)
                throw new AccountError("Đã lưu nhưng không tải lại được danh sách. Chọn Tải lại, không gửi lại thao tác.", saved: true);
            if (path is null) throw new AccountError("Không tải được danh sách. Kiểm tra kết nối và phản hồi máy chủ.");
            throw new AccountError("Không xác nhận được kết quả. Kiểm tra lại trước khi thực hiện tiếp. Không tự gửi lại.");
        }
        finally { Volatile.Write(ref running, 0); }
    }

    private static AccountError Error(string? path, ClinicProblem problem) =>
        (path, problem.Status, problem.Problem?.Code) switch
        {
            ("users", 409, "CONFLICT") => new("Tên đăng nhập đã tồn tại. Chọn tên khác.", "username"),
            ("password", 403, "FORBIDDEN") => new("Mật khẩu hiện tại không đúng.", "current_password"),
            (_, 401, _) => new("Phiên đăng nhập không còn hiệu lực. Hãy đăng nhập lại.", expired: true),
            (_, 403, _) => new("Máy chủ từ chối thao tác: không có quyền (403)."),
            (_, 404, "USER_NOT_FOUND") => new("Máy chủ không tìm thấy tài khoản. Hãy tải lại danh sách."),
            ("password" or "users/reset-password", 400, "INVALID_INPUT") =>
                new("Máy chủ từ chối mật khẩu mới. Kiểm tra yêu cầu về độ dài và ký tự.", "new_password"),
            (_, 400, _) => new("Máy chủ từ chối dữ liệu không hợp lệ (400). Kiểm tra lại các trường."),
            (_, 503, _) => new("Dịch vụ chưa sẵn sàng (503). Kiểm tra kết quả trước khi thao tác lại."),
            _ => new($"Máy chủ trả lỗi HTTP {problem.Status}. Kiểm tra kết quả trước khi thao tác lại.")
        };
}
