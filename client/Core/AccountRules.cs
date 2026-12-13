using System.Text;

namespace MinhDuc.Core;

public sealed class AccountError(string message, string field = "", bool expired = false, bool saved = false)
    : Exception(message)
{
    public string Field { get; } = field;
    public bool Expired { get; } = expired;
    public bool Saved { get; } = saved;
}

public static class AccountRules
{
    // K1 has a fixed vocabulary (migrations 002, 011, 019 and 020), not a role discovery endpoint.
    public static IReadOnlyDictionary<string, string> Roles { get; } = new Dictionary<string, string>
    {
        ["reception"] = "Lễ tân", ["doctor"] = "Bác sĩ", ["nurse"] = "Điều dưỡng",
        ["lab"] = "Xét nghiệm (chỉ tra danh mục)", ["lab_tech"] = "Kỹ thuật viên xét nghiệm",
        ["imaging_tech"] = "Kỹ thuật viên chẩn đoán hình ảnh",
        ["pharmacy"] = "Dược/nhà thuốc",
        ["cashier"] = "Thu ngân", ["manager"] = "Quản lý", ["admin"] = "Quản trị",
        ["ksk"] = "Nhân viên khám đoàn", ["stockkeeper"] = "Thủ kho"
    }.AsReadOnly();

    internal static bool ValidUsername(string value) => value is { Length: >= 1 and <= 64 } &&
        value.All(c => c is >= 'a' and <= 'z' or >= '0' and <= '9' or '.' or '_' or '-');

    internal static bool ValidRoles(string[] values) => values is { Length: > 0 } &&
        values.All(r => r is not null && Roles.ContainsKey(r)) && values.Distinct().Count() == values.Length;

    public static void ValidateRoles(string[] roles)
    {
        if (!ValidRoles(roles))
            throw new AccountError("Chọn ít nhất một vai trò hợp lệ, không trùng nhau.", "roles");
    }

    public static void ValidateCreate(string username, string displayName, string[] roles, string password, string repeat)
    {
        if (!ValidUsername(username))
            throw new AccountError("Dùng 1–64 ký tự a–z, 0–9, dấu chấm, gạch ngang hoặc gạch dưới.", "username");
        if (string.IsNullOrWhiteSpace(displayName) || displayName.Contains('\0') ||
            displayName.Trim(' ').EnumerateRunes().Count() > 120)
            throw new AccountError("Nhập tên hiển thị từ 1 đến 120 ký tự.", "display_name");
        ValidateRoles(roles);
        ValidatePassword(password, repeat);
    }

    public static void ValidatePassword(string password, string repeat)
    {
        // Rust checks Unicode scalar count, not UTF-16 length. Never trim a credential.
        if (string.IsNullOrWhiteSpace(password) || password.EnumerateRunes().Count() < 12 ||
            Encoding.UTF8.GetByteCount(password) > 256)
            throw new AccountError("Cần ít nhất 12 ký tự, tối đa 256 byte UTF-8, không chỉ khoảng trắng.", "password");
        if (password != repeat)
            throw new AccountError("Mật khẩu nhập lại không khớp.", "repeat");
    }

    public static void ValidateChange(string current, string password, string repeat)
    {
        if (string.IsNullOrEmpty(current))
            throw new AccountError("Nhập mật khẩu hiện tại.", "current_password");
        ValidatePassword(password, repeat);
    }
}
