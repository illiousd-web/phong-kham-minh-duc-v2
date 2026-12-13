using System.Globalization;
using System.Text;

namespace MinhDuc.Core;

public enum QueueAction { Start, Cancel, Transfer }

public static class ClinicRules
{
    public static bool CanReadAllergy(Identity user) => user.Roles.Contains("doctor") || user.Roles.Contains("nurse");

    // Hints for displaying buttons only. Never authoritative.
    public static bool Allows(Identity user, Visit row, QueueAction action)
    {
        var doctor = user.Roles.Contains("doctor");
        var owns = doctor && row.DoctorId == user.Id;
        var manager = user.Roles.Contains("manager");
        return action switch
        {
            QueueAction.Start => row.Status == "waiting" && doctor && (row.DoctorId is null || owns),
            QueueAction.Cancel => row.Status switch
            {
                "waiting" => owns || manager || user.Roles.Contains("reception"),
                "in_progress" => owns || manager,
                _ => false
            },
            QueueAction.Transfer => row.Status is "waiting" or "in_progress" && (owns || manager),
            _ => false
        };
    }

    public static (string Text, string Palette) AllergyLabel(string state) => state switch
    {
        "present" => ("Có dị ứng", "Present"),
        "none" => ("Không ghi nhận", "None"),
        "unknown" => ("Chưa xác minh", "Unknown"),
        _ => throw new System.Text.Json.JsonException()
    };

    internal static string Clean(string value) => string.Join(' ',
        new string(value.Where(c => c is not ('\u200b' or '\u200c' or '\u200d' or '\ufeff' or '\u00ad')).ToArray())
        .Normalize().Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries));

    public static bool ValidReason(string value)
    {
        var clean = Clean(value);
        return !clean.Contains('\0') && clean.EnumerateRunes().Count() is >= 1 and <= 500;
    }

    public static string? Validate(PatientInput input, DateOnly today)
    {
        var name = Clean(input.FullName);
        if (name.Contains('\0') || name.EnumerateRunes().Count() is < 1 or > 120)
            return "Họ tên phải có từ 1 đến 120 ký tự.";
        if (input.BirthDate is string birth && (!DateOnly.TryParseExact(birth, "yyyy-MM-dd",
                CultureInfo.InvariantCulture, DateTimeStyles.None, out var parsed) || parsed > today))
            return "Ngày sinh phải theo YYYY-MM-DD và không được sau hôm nay.";
        if (input.Phone is string phone)
        {
            var compact = new string(phone.Where(c => !char.IsWhiteSpace(c) && !"- .()/".Contains(c)).ToArray());
            var digits = compact.StartsWith('+') ? compact[1..] : compact;
            if (digits.Length is < 7 or > 15 || !digits.All(char.IsAsciiDigit))
                return "Điện thoại phải có từ 7 đến 15 chữ số, có thể thêm dấu + ở đầu.";
        }
        return null;
    }
}
