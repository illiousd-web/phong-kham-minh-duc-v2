using System.Globalization;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed record Allergy(string State, string? Details);
public sealed record Patient(long Id, string Code, string? FullName, string? BirthDate, string? Phone,
                             long? ActiveVisitId, Allergy? Allergy);
public sealed record Visit(long Id, long PatientId, long Version, string ServiceDate, string Status,
                           long? QueueNumber, long? DoctorId, string? Code, string? FullName, bool CarriedOver,
                           DateTimeOffset? RegisteredAt = null);
public sealed record PageResult<T>(T[] Items, JsonElement Next)
{
    public string? Cursor => Next.ValueKind switch
    {
        JsonValueKind.String => Next.GetString(),
        JsonValueKind.Number => Next.GetRawText(),
        _ => null
    };
}
public sealed record DuplicateCandidate(string Code, string FullName, string? BirthDate, string? PhoneMasked,
                                        string[] Reasons);
public sealed record PatientInput(string FullName, string? BirthDate, string? Phone);

public sealed class ApiProblem
{
    public string? Code { get; init; }
    public string? Field { get; init; }
    public string? Message { get; init; }
    public GroupIssue[]? Errors { get; init; }
    public DuplicateCandidate[]? Candidates { get; init; }
    public string? ConfirmationToken { get; init; }
    public Visit? ActiveVisit { get; init; }
    public int? Line { get; init; }
    public string? DrugCode { get; init; }
    public Allergy? Allergy { get; init; }
    public string? ReviewConfirmationToken { get; init; }
    [JsonInclude] internal RxSnapshot[]? ReviewItems { get; init; }
    [JsonInclude] internal RxBlock[]? BlockingLines { get; init; }
}

public sealed class ClinicProblem(int status, ApiProblem? problem)
    : Exception("Yêu cầu không thành công.")
{
    public int Status { get; } = status;
    public ApiProblem? Problem { get; } = problem;
    public string UserMessage => (Status, Problem?.Code) switch
    {
        (401, _) => "Phiên không còn hiệu lực. Đăng xuất rồi đăng nhập lại.",
        (403, "khong_phai_chu_luot") => "Bạn không phải bác sĩ phụ trách lượt này.",
        (403, _) => "Bạn không có quyền thực hiện thao tác này.",
        (400 or 422, "INVALID_FIELD") when Problem?.Field == "paper" => "Khổ giấy không hợp lệ. Chọn A4, A5 hoặc F4.",
        (409, "KSK_FORM03_AGE") => "Mẫu 03 tạm chỉ dành cho người từ đủ 18 tuổi tại ngày khám. Kiểm tra ngày sinh trong hồ sơ.",
        (_, "PRINT_NOT_READY") => "Chứng từ chưa được chốt hoặc đã bị hủy. Hãy tải lại trước khi in.",
        (_, "PRINT_CHANGED") => "Chứng từ, khổ giấy hoặc lượt in đã đổi. Hãy xem trước lại.",
        (_, "PRINT_TOO_LONG") => "Nội dung vượt giới hạn PDF. Hãy kiểm tra chứng từ trước khi in.",
        (413, _) => "Nội dung gửi quá dài. Hãy rút ngắn nội dung trước khi gửi lại.",
        (422, "APPOINTMENT_FIELD") => Problem?.Message ?? "Kiểm tra nội dung hoặc ngày giờ hẹn.",
        (422, _) => "Cần nhập lý do hợp lệ (1–500 ký tự).",
        (409, "STALE_VERSION") => "Lượt đã thay đổi. Kiểm tra lại dữ liệu vừa tải trước khi thao tác.",
        (409, "INVALID_TRANSITION") => "Trạng thái hiện tại không cho phép thao tác này.",
        (_, _) => Problem?.Message ?? $"Máy chủ trả lỗi HTTP {Status}."
    };
}

public sealed partial class ClinicApi(ClinicSession session)
{
    internal static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web)
    {
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull
    };

    internal static string NewKey() => Convert.ToHexString(RandomNumberGenerator.GetBytes(16));
    private static string Number(long x) => x.ToString(CultureInfo.InvariantCulture);
    public Identity User => session.User ?? throw new ClinicProblem(401, null);

    public Task<PageResult<Patient>> SearchAsync(string query, long? after, CancellationToken ct) =>
        session.CallAsync<PageResult<Patient>>(HttpMethod.Post, "patients/search", new { q = query, after }, null, ct);

    public Task<Patient> PatientAsync(long id, CancellationToken ct) =>
        session.CallAsync<Patient>(HttpMethod.Get, "patients?id=" + Number(id), null, null, ct);

    internal Task<Patient> CreateAsync(PatientInput input, string? confirmation, string key, CancellationToken ct) =>
        session.CallAsync<Patient>(HttpMethod.Post, "patients", new { input.FullName, input.BirthDate, input.Phone,
            confirm_duplicates = confirmation }, key, ct);

    internal Task<Visit> RegisterAsync(long patient, string key, CancellationToken ct) =>
        session.CallAsync<Visit>(HttpMethod.Post, "visits", new { patient_id = patient }, key, ct);

    internal Task<Visit> VisitAsync(long id, CancellationToken ct) =>
        session.CallAsync<Visit>(HttpMethod.Get, "visits?id=" + Number(id), null, null, ct);

    internal Task<Visit> EnqueueAsync(Visit visit, string key, CancellationToken ct) =>
        session.CallAsync<Visit>(HttpMethod.Post, "queue", new { visit_id = visit.Id, visit.Version }, key, ct);

    public Task<PageResult<Visit>> QueueAsync(string? after, CancellationToken ct) =>
        session.CallAsync<PageResult<Visit>>(HttpMethod.Get,
            "queue" + (after is null ? "" : "?after=" + Uri.EscapeDataString(after)), null, null, ct);

    public Task<Visit> ChangeAsync(Visit row, QueueAction action, string? reason, long? doctor, CancellationToken ct)
    {
        if (!ClinicRules.Allows(User, row, action)) throw new ClinicProblem(403, null);
        reason = action == QueueAction.Start ? null : ClinicRules.Clean(reason ?? "");
        if (action != QueueAction.Start && !ClinicRules.ValidReason(reason!))
            throw new ClinicProblem(422, null);
        return action switch
        {
            QueueAction.Start => session.CallAsync<Visit>(HttpMethod.Patch, "queue",
                new { visit_id = row.Id, row.Version, status = "in_progress" }, null, ct),
            QueueAction.Cancel => session.CallAsync<Visit>(HttpMethod.Patch, "visits",
                new { visit_id = row.Id, row.Version, status = "cancelled", reason }, null, ct),
            QueueAction.Transfer when doctor is > 0 => session.CallAsync<Visit>(HttpMethod.Post, "visits/transfer",
                new { visit_id = row.Id, row.Version, doctor_id = doctor, reason }, null, ct),
            _ => throw new ArgumentException("Nhập ID bác sĩ nhận lượt.")
        };
    }
}
