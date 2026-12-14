using System.Text;
using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed record Appointment(
    long Id, long PatientId, string PatientName, string PatientCode, long? VisitId,
    string? VisitDate, [property: JsonConverter(typeof(AppointmentTimeConverter))] DateTimeOffset? ScheduledAt,
    string Reason, string? Preparation,
    string Status, [property: JsonRequired] long Version, string? CancelReason = null)
{
    public override string ToString() => nameof(Appointment);
}

// Keep a malformed legacy date local to its row instead of losing the entire
// list. In particular 0001-01-01T00:00:00+07:00 has no representable UTC instant.
internal sealed class AppointmentTimeConverter : JsonConverter<DateTimeOffset?>
{
    public override DateTimeOffset? Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options)
    {
        if (reader.TokenType != JsonTokenType.String) throw new JsonException();
        var text = reader.GetString();
        return text is { Length: >= 20 } && (text.EndsWith('Z') || text[^6] is '+' or '-') &&
            reader.TryGetDateTimeOffset(out var instant) ? instant : null;
    }

    public override void Write(Utf8JsonWriter writer, DateTimeOffset? value, JsonSerializerOptions options)
    {
        if (value is DateTimeOffset instant) writer.WriteStringValue(instant);
        else writer.WriteNullValue();
    }
}

public sealed record AppointmentPatient(long Id, string Code, string FullName)
{
    public override string ToString() => nameof(AppointmentPatient);
}

public sealed record AppointmentPageResult([property: JsonRequired] Appointment[] Items, long? Next);
public sealed record AppointmentPatientPage([property: JsonRequired] AppointmentPatient[] Items, long? Next);
public sealed record AppointmentContext(AppointmentPatient Patient, long? VisitId = null, DateOnly? VisitDate = null);

public static class AppointmentRules
{
    private static readonly TimeSpan VietnamOffset = TimeSpan.FromHours(7);
    public const string DateHint = "Nhập ngày hợp lệ từ 01/01/1601 đến 31/12/9999 theo dd/MM/yyyy.";
    public const string InvalidDate = "Ngày giờ hẹn không hợp lệ";
    public static bool ValidDate(DateOnly? date) => date is { Year: >= 1601 };

    // Validate the civil day in Vietnam, not the date in UTC or the device zone.
    // ToOffset itself throws for late UTC instants on 9999-12-31.
    public static DateTimeOffset? InVietnam(DateTimeOffset? value)
    {
        if (value is not DateTimeOffset instant || instant.UtcTicks > DateTime.MaxValue.Ticks - VietnamOffset.Ticks)
            return null;
        var local = instant.ToOffset(VietnamOffset);
        return local.Year >= 1601 ? local : null;
    }

    public static DateOnly? LocalDate(DateTimeOffset? value) =>
        InVietnam(value) is DateTimeOffset local ? DateOnly.FromDateTime(local.DateTime) : null;

    public static string DateText(DateOnly? value) => ValidDate(value)
        ? value.GetValueOrDefault().ToString("dd/MM/yyyy", CultureInfo.InvariantCulture) : "";
    public static string TimeText(TimeOnly value) => value.ToString("HH:mm", CultureInfo.InvariantCulture);
    internal static string WireDate(DateOnly value) => value.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture);

    public static bool TryDate(string? text, out DateOnly value) =>
        DateOnly.TryParseExact(text?.Trim(), "dd/MM/yyyy", CultureInfo.InvariantCulture, DateTimeStyles.None, out value)
        && ValidDate(value);

    public static bool TryVisitDate(string? text, out DateOnly value) =>
        DateOnly.TryParseExact(text, "yyyy-MM-dd", CultureInfo.InvariantCulture, DateTimeStyles.None, out value)
        && ValidDate(value);

    public static bool TryTime(string? text, out TimeOnly value) =>
        TimeOnly.TryParseExact(text?.Trim(), "HH:mm", CultureInfo.InvariantCulture, DateTimeStyles.None, out value);

    public static DateTimeOffset? At(DateOnly? date, TimeOnly time) =>
        date is DateOnly day && ValidDate(day) ? new DateTimeOffset(day.ToDateTime(time), VietnamOffset) : null;

    public static string WhenText(DateTimeOffset? value) => InVietnam(value) is DateTimeOffset local
        ? local.ToString("dd/MM/yyyy HH:mm", CultureInfo.InvariantCulture) + " (giờ Việt Nam)" : InvalidDate;

    public static string? DateProblem(Appointment row)
    {
        if (InVietnam(row.ScheduledAt) is null) return InvalidDate;
        if (row.VisitId.HasValue && !TryVisitDate(row.VisitDate, out _)) return "Ngày lượt khám nguồn không hợp lệ";
        return null;
    }

    public static DateOnly? QuickDate(DateOnly? visitDate, DateTimeOffset? now, int days)
    {
        var anchor = visitDate ?? LocalDate(now);
        if (days is not (7 or 14 or 30) || anchor is not DateOnly day || !ValidDate(day) ||
            day.DayNumber > DateOnly.MaxValue.DayNumber - days) return null;
        return day.AddDays(days);
    }

    public static bool ValidRange(DateOnly from, DateOnly to) =>
        ValidDate(from) && ValidDate(to) && to.DayNumber - from.DayNumber is >= 0 and <= 30;

    // Rust counts Unicode scalars before cleaning, not UTF-16 units, UTF-8 bytes
    // or grapheme clusters. Reject broken surrogate pairs rather than replace them.
    private static bool ValidText(string? text, int max)
    {
        if (text is null || text.Length > 2 * max) return false;
        var rest = text.AsSpan();
        while (!rest.IsEmpty)
        {
            if (--max < 0 || Rune.DecodeFromUtf16(rest, out var rune, out int width) != System.Buffers.OperationStatus.Done ||
                Rune.IsControl(rune)) return false;
            rest = rest[width..];
        }
        return true;
    }

    public static bool ValidQuery(string query) => ValidText(query, 120);
    public static bool ValidReason(string reason) => ValidText(reason, 500) && ClinicRules.Clean(reason).Length != 0;
    public static bool ValidPreparation(string value) => ValidText(value, 1000);

    public static bool KnownStatus(string? status) => status is
        "scheduled" or "arrived" or "completed" or "no_show" or "cancelled";

    public static string StatusText(string status) => status switch
    {
        "scheduled" => "Đã hẹn", "arrived" => "Đã đến", "completed" => "Hoàn thành",
        "no_show" => "Không đến", "cancelled" => "Đã hủy",
        _ => throw new ArgumentException("Trạng thái lịch hẹn không hợp lệ.")
    };

    public static string[] NextStatuses(string status) => status switch
    {
        "scheduled" => ["arrived", "no_show"], "arrived" => ["completed"], _ => []
    };

    public static bool CanReschedule(string status) => status == "scheduled";
    public static bool CanCancel(string status) => status == "scheduled";
}

public sealed partial class ClinicApi
{
    private void RequireAppointmentRole()
    {
        if (!NavigationPolicy.Allows(Screen.Appointments, User.Roles)) throw new ClinicProblem(403, null);
    }

    private static Appointment VerifyAppointment(Appointment value, long? id = null, long? patientId = null)
    {
        if (value.Id < 1 || value.PatientId < 1 || value.Version <= 0 ||
            (id.HasValue && value.Id != id.Value) || (patientId.HasValue && value.PatientId != patientId.Value) ||
            string.IsNullOrWhiteSpace(value.PatientName) || string.IsNullOrWhiteSpace(value.PatientCode) ||
            string.IsNullOrWhiteSpace(value.Reason) || !AppointmentRules.KnownStatus(value.Status) ||
            (patientId.HasValue && AppointmentRules.DateProblem(value) is not null))
            throw new JsonException();
        return value;
    }

    public async Task<AppointmentPageResult> SearchAppointmentsAsync(DateOnly from, DateOnly to, string query,
        string? status, long offset, CancellationToken ct)
    {
        RequireAppointmentRole();
        if (!AppointmentRules.ValidRange(from, to) || !AppointmentRules.ValidQuery(query) ||
            (status is not null && !AppointmentRules.KnownStatus(status)) || offset is < 0 or > 100_000)
            throw new ArgumentException("Bộ lọc lịch hẹn không hợp lệ.");
        var result = await session.CallAsync<AppointmentPageResult>(HttpMethod.Post, "appointments/search",
            new { from = AppointmentRules.WireDate(from), to = AppointmentRules.WireDate(to), q = query.Trim(),
                status, offset, limit = 25 }, null, ct);
        if (result.Items is null || result.Items.Length > 25 || result.Items.Any(x => x is null) ||
            (result.Next is long next && (next <= offset || result.Items.Length != 25)))
            throw new JsonException();
        foreach (var item in result.Items) VerifyAppointment(item);
        return result;
    }

    public async Task<AppointmentPatientPage> SearchAppointmentPatientsAsync(string query, long? after, CancellationToken ct)
    {
        RequireAppointmentRole();
        if (!AppointmentRules.ValidQuery(query) || string.IsNullOrWhiteSpace(query) || after is <= 0)
            throw new ArgumentException("Tìm theo tên hoặc mã hồ sơ.");
        var result = await session.CallAsync<AppointmentPatientPage>(HttpMethod.Post, "appointments/patients",
            new { q = query.Trim(), after, limit = 20 }, null, ct);
        if (result.Items is null || result.Items.Length > 20 ||
            result.Items.Any(x => x is null || x.Id <= 0 || string.IsNullOrWhiteSpace(x.Code) || string.IsNullOrWhiteSpace(x.FullName)) ||
            (result.Next is long next && (next <= (after ?? 0) || result.Items.Length != 20)))
            throw new JsonException();
        return result;
    }

    public async Task<Appointment> AppointmentAsync(long id, CancellationToken ct)
    {
        RequireAppointmentRole();
        if (id <= 0) throw new ArgumentException("Chọn lịch hẹn.");
        return VerifyAppointment(await session.CallAsync<Appointment>(HttpMethod.Get,
            "appointments/" + Number(id), null, null, ct), id);
    }

    public async Task<Appointment> CreateAppointmentAsync(long patientId, long? visitId, DateTimeOffset scheduledAt,
        string reason, string preparation, CancellationToken ct)
    {
        RequireAppointmentRole();
        if (patientId <= 0 || visitId is <= 0 || AppointmentRules.InVietnam(scheduledAt) is null ||
            scheduledAt <= DateTimeOffset.UtcNow ||
            !AppointmentRules.ValidReason(reason) || !AppointmentRules.ValidPreparation(preparation))
            throw new ArgumentException("Nội dung hoặc ngày giờ hẹn không hợp lệ.");
        var prep = preparation.Trim();
        var result = await session.CallAsync<Appointment>(HttpMethod.Post, "appointments", new
        {
            patient_id = patientId, visit_id = visitId, scheduled_at = scheduledAt,
            reason = reason.Trim(), preparation = prep.Length == 0 ? null : prep
        }, NewKey(), ct);
        return VerifyAppointment(result, patientId: patientId);
    }

    private async Task<Appointment> ChangeAppointmentAsync(Appointment row, string action, object body, CancellationToken ct)
    {
        RequireAppointmentRole();
        if (AppointmentRules.DateProblem(row) is string error) throw new ArgumentException(error);
        if (row.Id <= 0 || row.Version <= 0) throw new ArgumentException("Chọn lịch hẹn.");
        var result = VerifyAppointment(await session.CallAsync<Appointment>(HttpMethod.Post,
            $"appointments/{Number(row.Id)}/{action}", body, NewKey(), ct), row.Id, row.PatientId);
        if (result.Version <= row.Version) throw new JsonException();
        return result;
    }

    public Task<Appointment> RescheduleAppointmentAsync(Appointment row, DateTimeOffset scheduledAt, CancellationToken ct)
    {
        if (!AppointmentRules.CanReschedule(row.Status) || AppointmentRules.InVietnam(scheduledAt) is null ||
            scheduledAt <= DateTimeOffset.UtcNow || scheduledAt == row.ScheduledAt)
            throw new ArgumentException("Chọn giờ hẹn mới hợp lệ.");
        return ChangeAppointmentAsync(row, "reschedule", new { row.Version, scheduled_at = scheduledAt }, ct);
    }

    public Task<Appointment> CancelAppointmentAsync(Appointment row, string reason, CancellationToken ct)
    {
        if (!AppointmentRules.CanCancel(row.Status) || !AppointmentRules.ValidReason(reason))
            throw new ArgumentException("Cần lý do hủy hợp lệ.");
        return ChangeAppointmentAsync(row, "cancel", new { row.Version, reason = reason.Trim() }, ct);
    }

    public Task<Appointment> ChangeAppointmentStatusAsync(Appointment row, string status, CancellationToken ct)
    {
        if (!AppointmentRules.NextStatuses(row.Status).Contains(status))
            throw new ArgumentException("Trạng thái chuyển đến không hợp lệ.");
        return ChangeAppointmentAsync(row, "status", new { row.Version, status }, ct);
    }
}
