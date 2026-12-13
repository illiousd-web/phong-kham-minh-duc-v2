using System.Globalization;
using System.Text;
using System.Text.Json;

namespace MinhDuc.Core;

// Keep raw text (including intermediate invalid input) until an explicit reload.
// Only a validated snapshot crosses the wire. Absence, unlike JSON null, is valid for K4.
internal static class ExamFields
{
    private static readonly (string Key, decimal Min, decimal Max, bool Fractional)[] Vitals =
    [
        ("pulse", 20, 250, false), ("systolic", 40, 300, false), ("diastolic", 20, 200, false),
        ("temperature_c", 30, 45, true), ("height_cm", 20, 260, true),
        ("weight_kg", 0.1m, 500, true), ("spo2", 1, 100, false)
    ];

    private static readonly string[] TextFields = ["reason", "clinical", "conclusion"];

    public static Dictionary<string, string> Read(Dictionary<string, JsonElement> payload)
    {
        var result = new Dictionary<string, string>();
        foreach (var (key, value) in payload)
        {
            if (key == "secondary" && value.ValueKind == JsonValueKind.Array)
                result[key] = string.Join(", ", value.EnumerateArray().Select(code => code.GetString() ?? throw new JsonException()));
            else if ((key == "primary" || TextFields.Contains(key)) && value.ValueKind == JsonValueKind.String)
                result[key] = value.GetString()!;
            else if (Vitals.Any(v => v.Key == key) && value.ValueKind == JsonValueKind.Number)
                result[key] = value.GetDecimal().ToString("0.#", CultureInfo.InvariantCulture);
            else throw new JsonException();
        }
        return result;
    }

    public static Dictionary<string, object> Snapshot(Dictionary<string, string> input, bool requireIcd,
        Dictionary<string, string> errors)
    {
        var content = new Dictionary<string, object>();
        foreach (var (key, min, max, fractional) in Vitals)
        {
            var s = input.GetValueOrDefault(key, "").Trim().Replace(',', '.');
            if (s.Length == 0) continue;
            var dot = s.IndexOf('.');
            if ((dot >= 0 && (!fractional || dot == 0 || dot != s.Length - 2)) ||
                !decimal.TryParse(s, NumberStyles.AllowDecimalPoint, CultureInfo.InvariantCulture, out var number)
                || number < min || number > max)
            {
                errors[key] = fractional ? $"Nhập {min}–{max}, tối đa một chữ số thập phân."
                    : $"Nhập số nguyên từ {min} đến {max}.";
            }
            else content[key] = number;
        }
        if (content.TryGetValue("systolic", out var sys) && content.TryGetValue("diastolic", out var dia)
            && (decimal)sys <= (decimal)dia)
            errors["diastolic"] = "Tâm trương phải thấp hơn tâm thu.";

        foreach (var key in TextFields)
        {
            if (!input.TryGetValue(key, out var value) || value.Length == 0) continue;
            if (value.Contains('\0') || value.EnumerateRunes().Count() > 4000)
                errors[key] = "Tối đa 4.000 ký tự, không chứa ký tự NUL.";
            else content[key] = value;
        }
        var primary = ClinicRules.Clean(input.GetValueOrDefault("primary", ""));
        if (primary.Length != 0) content["primary"] = primary;
        else if (requireIcd) errors["primary"] = "Cần mã ICD chính để hoàn tất hoặc điều chỉnh.";
        var codes = input.GetValueOrDefault("secondary", "")
            .Split([',', ';', '\r', '\n'], StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        if (codes.Length > 0)
        {
            if (codes.Contains(primary) || codes.Distinct().Count() != codes.Length)
                errors["secondary"] = "Mã phụ không được trùng nhau hoặc trùng mã chính.";
            else content["secondary"] = codes;
        }
        return content;
    }
}
