using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed partial class ClinicApi
{
    internal Task<T> LabGetAsync<T>(string path, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Get, "lab/" + path, null, null, ct);

    internal Task<LabAck> LabPostAsync(string path, object body, CancellationToken ct) =>
        session.CallAsync<LabAck>(HttpMethod.Post, "lab/" + path, body, NewKey(), ct);
}

internal sealed record LabAck(long Id);
internal sealed record LabQueue(LabOrder[] Items, long? Next);

public sealed record LabOrder(long Id, long VisitId, string PatientName, string ServiceCode, string ServiceName,
    [property: JsonRequired] int PendingCount, string[] PendingFlags)
{
    public string Summary => $"#{Id} · Lượt #{VisitId} · {PatientName}\n{ServiceCode} · {ServiceName}";
    public override string ToString() => nameof(LabOrder);
}

public sealed record LabDetail(long Id, long VisitId, string PatientName, string ServiceCode, string ServiceName,
    LabIndicator[] Indicators)
{
    public string Summary => $"#{Id} · Lượt #{VisitId} · {PatientName}\n{ServiceCode} · {ServiceName}";
    public override string ToString() => nameof(LabDetail);
}

public sealed record LabIndicator(string Code, string Name, string Unit, string ValueType, int? Decimals,
    [property: JsonRequired] bool Active, LabVersion? Official, LabVersion? Pending, LabVersion[] History)
{
    public string Description => $"{Code} · {Name} ({Unit})";
    public override string ToString() => nameof(LabIndicator);

    internal string Input(string raw)
    {
        var value = raw.Trim();
        if (value.Length == 0 || value.EnumerateRunes().Count() > 2000)
            throw new LabError("Nhập kết quả từ 1 đến 2.000 ký tự.");
        if (ValueType == "text") return value;
        // Do not convert to floating point, round, or interpret a thousands separator.
        value = value.Replace(',', '.');
        var parts = (value.StartsWith('-') ? value[1..] : value).Split('.');
        if (parts.Length > 2 || parts[0].Length > 18 || parts.Any(p => p.Length == 0 || !p.All(char.IsAsciiDigit)) ||
            (parts.Length == 2 && parts[1].Length > Decimals))
            throw new LabError($"Nhập số có tối đa {Decimals} chữ số thập phân, không tách hàng nghìn.");
        return value;
    }
}

public sealed record LabReference(string Low, string High, string? CriticalLow, string? CriticalHigh)
{
    public string Label => $"Tham chiếu: {Low} – {High}" +
        (CriticalLow is null ? "" : $" · Nguy kịch dưới: {CriticalLow}") +
        (CriticalHigh is null ? "" : $" · Nguy kịch trên: {CriticalHigh}");
    public override string ToString() => nameof(LabReference);
}

public sealed record LabVersion(long Id, string Name, string Value, string Unit, string Flag, string? Reason,
    long EnteredBy, long EnteredAt, long? ApprovedBy, long? ApprovedAt, LabReference? Reference)
{
    public static string FlagLabel(string flag) => flag switch
    {
        "normal" => "Bình thường", "low" => "Thấp", "high" => "Cao",
        "critical" => "NGUY KỊCH · Cờ đỏ", "reference_missing" => "Chưa có khoảng tham chiếu",
        _ => throw new JsonException()
    };

    private static string Time(long seconds) =>
        DateTimeOffset.FromUnixTimeSeconds(seconds).ToOffset(TimeSpan.FromHours(7)).ToString("dd/MM/yyyy HH:mm:ss");

    public string Description => $"Bản #{Id} · {Name}: {Value} {Unit}\n{FlagLabel(Flag)}" +
        (Reference is null ? "" : $"\n{Reference.Label}") +
        $"\nNgười nhập #{EnteredBy} · {Time(EnteredAt)}" +
        (Reason is null ? "" : $"\nLý do điều chỉnh: {Reason}") +
        (ApprovedBy is null ? "" : $"\nNgười duyệt #{ApprovedBy} · {Time(ApprovedAt!.Value)}");
    public override string ToString() => nameof(LabVersion);

    internal void Validate()
    {
        _ = FlagLabel(Flag);
        if (Id <= 0 || EnteredBy <= 0 || EnteredAt <= 0 || string.IsNullOrWhiteSpace(Name) ||
            string.IsNullOrWhiteSpace(Value) || string.IsNullOrWhiteSpace(Unit) ||
            ApprovedBy.HasValue != ApprovedAt.HasValue || ApprovedBy is <= 0 || ApprovedBy == EnteredBy ||
            (Reference is null) != (Flag == "reference_missing") ||
            Reference is { } r && (string.IsNullOrWhiteSpace(r.Low) || string.IsNullOrWhiteSpace(r.High)))
            throw new JsonException();
        _ = Time(EnteredAt);
        if (ApprovedAt is long approved) _ = Time(approved);
    }
}

public sealed class LabError(string message) : Exception(message)
{
    public static string Explain(Exception e) => e switch
    {
        LabError input => input.Message,
        ClinicProblem { Problem.Code: "LAB_SELF_APPROVAL" } => "Bạn đã nhập hoặc sửa chỉ số này. Cần một bác sĩ khác duyệt.",
        ClinicProblem { Problem.Code: "LAB_NOT_PERFORMED" } => "Chỉ ghi nhận kết quả khi chỉ định đã được thực hiện.",
        ClinicProblem { Status: 401 or 403 } denied => denied.UserMessage,
        ClinicProblem { Status: 409 } => "Phiên bản hoặc trạng thái đã đổi. Tải lại để kiểm tra trước khi thao tác.",
        ClinicProblem { Status: 400 or 422 } => "Kiểm tra lại chỉ số, kiểu kết quả, đơn vị, số thập phân và lý do điều chỉnh.",
        ClinicProblem { Status: 404 } => "Không tìm thấy chỉ định đã thực hiện. Tải lại danh sách.",
        ClinicProblem server => $"Máy chủ từ chối yêu cầu (HTTP {server.Status}). Kiểm tra lại trạng thái.",
        JsonException => "Không thể xác minh dữ liệu xét nghiệm. Tải lại để đối chiếu.",
        _ => "Chưa có phản hồi xác nhận. Kiểm tra kết nối và tải lại trước khi thao tác."
    };
}

public sealed class LabDesk(ClinicApi api, Func<string, string, string, Task<bool>> confirm)
{
    private int busy;
    public bool Doctor => api.User.Roles.Contains("doctor");
    private bool MayEnter => Doctor || api.User.Roles.Contains("lab_tech");
    public IReadOnlyList<LabOrder> Orders { get; private set; } = [];
    public LabDetail? Selected { get; private set; }
    public long? Next { get; private set; }
    public bool NeedsReload { get; private set; } = true;

    public async Task LoadAsync(bool review, long? after, CancellationToken ct)
    {
        Begin();
        try
        {
            Selected = null;
            Next = null;
            Orders = [];
            NeedsReload = true;
            if (!MayEnter || review && !Doctor || after is <= 0) throw Denied();
            var path = "orders?queue=" + (review ? "review" : "entry") + "&limit=30" +
                (after is null ? "" : FormattableString.Invariant($"&after={after}"));
            var page = await api.LabGetAsync<LabQueue>(path, ct);
            if (page.Items is null || page.Next.HasValue && (page.Items.Length == 0 || page.Next != page.Items[^1]?.Id))
                throw new JsonException();
            foreach (var row in page.Items)
            {
                if (row is null || row.Id <= 0 || row.VisitId <= 0 || string.IsNullOrWhiteSpace(row.PatientName) ||
                    string.IsNullOrWhiteSpace(row.ServiceCode) || string.IsNullOrWhiteSpace(row.ServiceName) ||
                    row.PendingCount < 0 || row.PendingFlags is null || row.PendingCount > 0 && row.PendingFlags.Length == 0)
                    throw new JsonException();
                foreach (var flag in row.PendingFlags) _ = LabVersion.FlagLabel(flag);
            }
            Orders = Array.AsReadOnly(page.Items);
            Next = page.Next;
            NeedsReload = false;
        }
        finally { Volatile.Write(ref busy, 0); }
    }

    public async Task OpenAsync(LabOrder row, CancellationToken ct)
    {
        Begin();
        try
        {
            if (!MayEnter || !Orders.Any(x => ReferenceEquals(row, x))) throw Denied();
            Selected = null;
            NeedsReload = true;
            var detail = await api.LabGetAsync<LabDetail>(FormattableString.Invariant($"order?order_id={row.Id}"), ct);
            if (detail.Id != row.Id || detail.VisitId != row.VisitId || detail.ServiceCode != row.ServiceCode ||
                string.IsNullOrWhiteSpace(detail.PatientName) || string.IsNullOrWhiteSpace(detail.ServiceName) ||
                detail.Indicators is null) throw new JsonException();
            var codes = new HashSet<string>();
            foreach (var item in detail.Indicators)
            {
                if (item is null || string.IsNullOrWhiteSpace(item.Code) || !codes.Add(item.Code) ||
                    string.IsNullOrWhiteSpace(item.Name) || string.IsNullOrWhiteSpace(item.Unit) ||
                    item.ValueType is not ("number" or "text") ||
                    item.ValueType == "number" && item.Decimals is not (>= 0 and <= 9) || item.History is null ||
                    item.Pending?.ApprovedBy is not null || item.Official is { ApprovedBy: null }) throw new JsonException();
                item.Pending?.Validate();
                item.Official?.Validate();
                foreach (var version in item.History) (version ?? throw new JsonException()).Validate();
            }
            Selected = detail;
            NeedsReload = false;
        }
        finally { Volatile.Write(ref busy, 0); }
    }

    private bool Current(LabIndicator item) => !NeedsReload &&
        Selected?.Indicators.Any(x => ReferenceEquals(x, item)) == true;
    public bool CanEnter(LabIndicator item) => MayEnter && Current(item) &&
        (item.Active || item.Official is not null || item.Pending is not null);
    public bool CanApprove(LabIndicator item) => Doctor && Current(item) &&
        item.Pending is { } pending && pending.EnteredBy != api.User.Id &&
        !item.History.Any(v => v.Id > (item.Official?.Id ?? 0) && v.EnteredBy == api.User.Id);

    public Task<long?> EnterAsync(LabIndicator item, string raw, string why, CancellationToken ct)
    {
        if (!CanEnter(item)) throw Denied();
        var value = item.Input(raw);
        var reason = item.Official is null || item.Pending is not null ? null : why.Trim();
        if (reason is not null && (reason.Length == 0 || reason.EnumerateRunes().Count() > 500))
            throw new LabError("Nhập lý do điều chỉnh từ 1 đến 500 ký tự.");
        var expected = item.Pending ?? item.Official;
        return SubmitAsync("Gửi kết quả chờ duyệt?", $"{Selected!.Summary}\n{item.Description}" +
            (expected is null ? "" : $"\nBản trước #{expected.Id}: {expected.Value} {expected.Unit}") +
            $"\nKết quả mới: {value} {item.Unit}" +
            (reason is null ? "" : $"\nLý do: {reason}\nBản chính thức giữ nguyên cho tới khi duyệt lại."),
            "Gửi chờ duyệt", "results", new
            {
                order_id = Selected.Id, item.Code, value, item.Unit, expected_version_id = expected?.Id,
                expected_official_id = item.Official?.Id, reason
            }, ct);
    }

    public Task<long?> ApproveAsync(LabIndicator item, CancellationToken ct)
    {
        if (!CanApprove(item)) throw Denied();
        var version = item.Pending!;
        return SubmitAsync("Duyệt kết quả xét nghiệm?", $"{Selected!.Summary}\n{item.Code} · {version.Description}\n" +
            "Sau khi duyệt, bản này trở thành kết quả chính thức.", "Xác nhận duyệt", "approve",
            new { order_id = Selected.Id, item.Code, version_id = version.Id }, ct);
    }

    private async Task<long?> SubmitAsync(string title, string details, string action, string path,
        object payload, CancellationToken ct)
    {
        Begin();
        try
        {
            if (!await confirm(title, details, action)) return null;
            ct.ThrowIfCancellationRequested();
            // Never retry an uncertain POST. Require a fresh read before sending another mutation.
            NeedsReload = true;
            try
            {
                var receipt = await api.LabPostAsync(path, payload, ct);
                if (receipt.Id <= 0) throw new JsonException();
                return receipt.Id;
            }
            catch (ClinicProblem e) when (e.Status is 400 or 422) { NeedsReload = false; throw; }
        }
        finally { Volatile.Write(ref busy, 0); }
    }

    private void Begin()
    {
        if (Interlocked.CompareExchange(ref busy, 1, 0) != 0)
            throw new LabError("Đang xử lý yêu cầu. Không gửi lại.");
    }
    private static LabError Denied() => new("Vai trò hoặc phiên bản hiện tại không cho phép thao tác này.");
}
