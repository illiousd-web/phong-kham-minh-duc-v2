using System.Text;
using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed record Appointment(
    long Id, long PatientId, string PatientName, string PatientCode, long? VisitId,
    string? VisitDate, [property: JsonRequired] DateTimeOffset ScheduledAt, string Reason, string? Preparation,
    string Status, [property: JsonRequired] long Version, string? CancelReason = null)
{
    public override string ToString() => nameof(Appointment);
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
    public static DateTimeOffset InVietnam(DateTimeOffset value) => value.ToOffset(VietnamOffset);
    public static DateOnly LocalDate(DateTimeOffset value) => DateOnly.FromDateTime(InVietnam(value).DateTime);

    public static string DateText(DateOnly value) => value.ToString("dd/MM/yyyy", CultureInfo.InvariantCulture);
    public static string TimeText(TimeOnly value) => value.ToString("HH:mm", CultureInfo.InvariantCulture);
    internal static string WireDate(DateOnly value) => value.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture);

    public static bool TryDate(string text, out DateOnly value) =>
        DateOnly.TryParseExact(text.Trim(), "dd/MM/yyyy", CultureInfo.InvariantCulture, DateTimeStyles.None, out value);

    public static bool TryTime(string text, out TimeOnly value) =>
        TimeOnly.TryParseExact(text.Trim(), "HH:mm", CultureInfo.InvariantCulture, DateTimeStyles.None, out value);

    // Deliberately ignores the device zone. Appointment dates use Vietnam civil
    // time and written date/time is presented exactly as entered (+07:00).
    public static DateTimeOffset At(DateOnly date, TimeOnly time) =>
        new(date.ToDateTime(time), VietnamOffset);

    public static string WhenText(DateTimeOffset value) =>
        InVietnam(value).ToString("dd/MM/yyyy HH:mm", CultureInfo.InvariantCulture) + " (giờ Việt Nam)";

    public static DateOnly QuickDate(DateOnly? visitDate, DateTimeOffset now, int days) =>
        days is 7 or 14 or 30 ? (visitDate ?? LocalDate(now)).AddDays(days)
            : throw new ArgumentOutOfRangeException(nameof(days));

    public static bool ValidRange(DateOnly from, DateOnly to) =>
        to.DayNumber - from.DayNumber is >= 0 and <= 30;

    public static bool ValidQuery(string query) => query.EnumerateRunes().Count() <= 120 && !query.Any(char.IsControl);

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

    public static bool ValidPreparation(string value) =>
        !value.Contains('\0') && ClinicRules.Clean(value).EnumerateRunes().Count() <= 1000;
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
            value.ScheduledAt == default)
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
        if (patientId <= 0 || visitId is <= 0 || scheduledAt <= DateTimeOffset.UtcNow ||
            !ClinicRules.ValidReason(reason) || !AppointmentRules.ValidPreparation(preparation))
            throw new ArgumentException("Nội dung hoặc ngày giờ hẹn không hợp lệ.");
        var prep = ClinicRules.Clean(preparation);
        var result = await session.CallAsync<Appointment>(HttpMethod.Post, "appointments", new
        {
            patient_id = patientId, visit_id = visitId, scheduled_at = scheduledAt,
            reason = ClinicRules.Clean(reason), preparation = prep.Length == 0 ? null : prep
        }, NewKey(), ct);
        return VerifyAppointment(result, patientId: patientId);
    }

    private async Task<Appointment> ChangeAppointmentAsync(Appointment row, string action, object body, CancellationToken ct)
    {
        RequireAppointmentRole();
        if (row.Id <= 0 || row.Version <= 0) throw new ArgumentException("Chọn lịch hẹn.");
        var result = VerifyAppointment(await session.CallAsync<Appointment>(HttpMethod.Post,
            $"appointments/{Number(row.Id)}/{action}", body, NewKey(), ct), row.Id, row.PatientId);
        if (result.Version <= row.Version) throw new JsonException();
        return result;
    }

    public Task<Appointment> RescheduleAppointmentAsync(Appointment row, DateTimeOffset scheduledAt, CancellationToken ct)
    {
        if (!AppointmentRules.CanReschedule(row.Status) || scheduledAt <= DateTimeOffset.UtcNow || scheduledAt == row.ScheduledAt)
            throw new ArgumentException("Chọn giờ hẹn mới hợp lệ.");
        return ChangeAppointmentAsync(row, "reschedule", new { row.Version, scheduled_at = scheduledAt }, ct);
    }

    public Task<Appointment> CancelAppointmentAsync(Appointment row, string reason, CancellationToken ct)
    {
        if (!AppointmentRules.CanCancel(row.Status) || !ClinicRules.ValidReason(reason))
            throw new ArgumentException("Cần lý do hủy hợp lệ.");
        return ChangeAppointmentAsync(row, "cancel", new { row.Version, reason = ClinicRules.Clean(reason) }, ct);
    }

    public Task<Appointment> ChangeAppointmentStatusAsync(Appointment row, string status, CancellationToken ct)
    {
        if (!AppointmentRules.NextStatuses(row.Status).Contains(status))
            throw new ArgumentException("Trạng thái chuyển đến không hợp lệ.");
        return ChangeAppointmentAsync(row, "status", new { row.Version, status }, ct);
    }
}
