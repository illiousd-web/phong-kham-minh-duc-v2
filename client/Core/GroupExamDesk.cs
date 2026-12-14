using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed class GroupError(string message, string field = "") : Exception(message)
{
    public string Field { get; } = field;

    // K25 validation is not necessarily a missing reason (the legacy 422 hint).
    public static string MessageFor(ClinicProblem problem) => problem switch
    {
        { Problem.Code: "GROUP_PATIENT_MATCH_REQUIRED" } =>
            "Đã có hồ sơ bệnh nhân gần trùng. Chọn Đối chiếu lại hồ sơ K3 trước khi tiếp nhận.",
        { Status: 400 or 409 or 422, Problem.Message: { Length: > 0 } text } => text,
        { Status: 422 } => "Kiểm tra dữ liệu khám đoàn trước khi gửi.",
        _ => problem.UserMessage
    };
}

public sealed record GroupScope(long? CompanyId = null, long? ContractId = null, long? BatchId = null);
public sealed record GroupFilter(string Query = "", string? Status = null, string? From = null, string? To = null);
public sealed record GroupPage<T>(T[] Items, long? Next);
public sealed record GroupCompany(long Id, long Version, string Code, string Name, bool Active,
    string? TaxCode, string? Address, string? Contact, string? Phone, string? Email);
public sealed record GroupPackage(long Id, long Version, string Code, string Name, bool Active,
    [property: JsonRequired] Money Amount, ServicePrice[] Items);
public sealed record GroupContract(long Id, long Version, long CompanyId, string CompanyName, string Number,
    string SignedOn, string ValidFrom, string ValidTo, string Status, string? Terms, Money? Value,
    long PackageId, long PackageVersion, string PackageName, Money? Amount, ServicePrice[]? Items);
public sealed record GroupBatch(long Id, long ContractId, string Name, string ExamDate,
    string CompanyName, string ContractNumber, Money? Amount);
public sealed record GroupMember(long Id, string MemberCode, string? PatientCode, string FullName, string? BirthDate,
    string Status, long? PatientId, long? VisitId, long BatchId)
{
    public override string ToString() => nameof(GroupMember);
}
public sealed record GroupPerson(string MemberCode, string? PatientCode, string FullName, string? BirthDate)
{
    public override string ToString() => nameof(GroupPerson);
}
public sealed record GroupCandidate(long PatientId, string PatientCode, string FullName, string? BirthDate,
    string? PhoneMasked, [property: JsonRequired] bool Linkable)
{
    public override string ToString() => nameof(GroupCandidate);
    public string Label => $"{PatientCode} · {FullName}\nNgày sinh: {GroupRules.Display(BirthDate)} · Điện thoại: " +
        (string.IsNullOrWhiteSpace(PhoneMasked) ? "—" : PhoneMasked);
}
public sealed record GroupCandidates(GroupCandidate[] Items, bool Truncated);
public sealed record GroupIssue(long Row, string Column, string Message);
public sealed record GroupPreview(long Total, GroupPerson[] Items, GroupIssue[] Errors)
{
    public bool Valid => Errors.Length == 0 && Total is >= 1 and <= 500 && Items.Length == Total;
}
public sealed record GroupResult([property: JsonRequired] long Id, long? Count, long? VisitId, long? PatientId,
    long? BatchId, string? Kind, Money? Amount, Money? Remaining, string? PatientCode = null)
{
    public override string ToString() => nameof(GroupResult);
}
public sealed record GroupPosting(long Id, long BatchId, string Kind, long? OriginalId, string? Method,
    [property: JsonRequired] Money Amount, string? TransactionCode, string? Note, long ActorId,
    string ActorName, DateTimeOffset CreatedAt, [property: JsonRequired] Money Refundable);
public sealed record GroupBalance([property: JsonRequired] Money Due, [property: JsonRequired] Money Paid,
    [property: JsonRequired] Money Remaining, [property: JsonRequired] Money Collected,
    [property: JsonRequired] Money Refunded, [property: JsonRequired] Money Cancelled,
    [property: JsonRequired] long Version, long AdmittedCount, GroupPosting[] Items, long? Next);

public static class GroupRules
{
    public const string Form03Notice = "[CẦN ĐỐI CHIẾU] — bản tạm, chưa phải mẫu pháp lý đã duyệt";
    public const int MaxBytes = 256 * 1024;
    public static bool Operations(IReadOnlyCollection<string> roles) => roles.Any(r => r is "ksk" or "manager");
    public static bool Finance(IReadOnlyCollection<string> roles) =>
        !roles.Contains("reception") && roles.Any(r => r is "manager" or "cashier");

    public static string DecodeCsv(byte[] bytes)
    {
        if (bytes.Length is 0 or > MaxBytes)
            throw new GroupError("Chọn tệp CSV không rỗng, tối đa 256 KiB.");
        try
        {
            var text = new UTF8Encoding(false, true).GetString(bytes);
            if (string.IsNullOrWhiteSpace(text.TrimStart('\uFEFF'))) throw new GroupError("Tệp danh sách trống.");
            return text;
        }
        catch (DecoderFallbackException) { throw new GroupError("Lưu danh sách dưới dạng CSV mã hóa UTF-8."); }
    }

    public static string Date(string? text, string field)
    {
        if (!AppointmentRules.TryDate(text, out var date) || date.Year < 1900)
            throw new GroupError("Nhập ngày hợp lệ theo dd/MM/yyyy từ năm 1900.", field);
        return AppointmentRules.WireDate(date);
    }

    public static string Display(string? iso) => AppointmentRules.TryVisitDate(iso, out var date)
        ? AppointmentRules.DateText(date) : "—";

    public static string Text(string? input, string field, int max)
    {
        var text = input?.Trim() ?? "";
        if (text.Length > max * 2 || !BillingRules.Visible(text, max))
            throw new GroupError($"Nhập từ 1 đến {max} ký tự trên một dòng.", field);
        return text;
    }

    public static string? Optional(string? text, string field, int max) =>
        string.IsNullOrWhiteSpace(text) ? null : Text(text, field, max);

    public static string Code(string input, string field)
    {
        var code = Text(input, field, 32);
        if (code.Any(c => !char.IsAsciiLetterOrDigit(c) && c is not ('_' or '-')))
            throw new GroupError("Mã chỉ gồm chữ không dấu, số, gạch ngang, gạch dưới.", field);
        return code.ToUpperInvariant();
    }

    public static Money Amount(string text, string field)
    {
        try
        {
            if (text.Length <= 40 && Money.Parse(text) is { Dong: > 0 } amount) return amount;
        }
        catch (BillingError) { }
        throw new GroupError("Nhập số tiền dương, nguyên đồng, không vượt giới hạn.", field);
    }

    public static string Status(string? status) => status switch
    {
        "active" => "Đang hiệu lực", "inactive" => "Ngừng dùng", "draft" => "Bản nháp",
        "closed" => "Đã đóng", "cancelled" => "Đã hủy", "pending" => "Chưa tiếp nhận",
        "admitted" => "Đã tiếp nhận", "pay" => "Thu tiền", "refund" => "Hoàn tiền",
        "cancel" => "Hủy thu", _ => "Tất cả"
    };
}

public sealed partial class ClinicApi
{
    internal Task<T> GroupQueryAsync<T>(object request, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Post, "group-exam/query", request, null, ct);
    internal Task<T> GroupWriteAsync<T>(object request, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Post, "group-exam/command", request, NewKey(), ct);
}

// Selection, confirmation and the exact previewed bytes live only in this workspace.
// The server revalidates every command (including CSV) at commit time.
public sealed partial class GroupExamDesk(ClinicApi api, Func<string, string, string, Task<bool>> confirm)
{
    public bool Operations => GroupRules.Operations(api.User.Roles);
    public bool Finance => GroupRules.Finance(api.User.Roles);
    public bool Adjust => Finance && api.User.Roles.Contains("manager");
    private int writing;
    private (long Batch, string Csv, GroupPreview Preview)? staged;
    private (long Batch, GroupBalance Balance)? account;

    private (GroupMember Member, GroupCandidates Matches)? patients;

    public void Clear() { staged = null; account = null; patients = null; settlement = null; }

    private static void Require(bool allowed)
    {
        if (!allowed) throw new GroupError("Bạn không có quyền hoặc cần chọn lại đối tượng.");
    }

    private Task<GroupResult?> SendAsync(string title, string summary, string action, object request, CancellationToken ct) =>
        SendAsync<GroupResult>(title, summary, action, request, ct);

    private async Task<T?> SendAsync<T>(string title, string summary, string action, object request,
        CancellationToken ct) where T : class
    {
        if (Interlocked.Exchange(ref writing, 1) != 0) throw new GroupError("Đang gửi yêu cầu.");
        try
        {
            if (!await confirm(title, summary, action)) return null;
            ct.ThrowIfCancellationRequested();
            Clear();
            var reply = await api.GroupWriteAsync<T>(request, ct);
            if (reply is GroupResult { Id: <= 0 }) throw new JsonException();
            return reply;
        }
        finally { Interlocked.Exchange(ref writing, 0); }
    }

    public async Task<GroupPage<T>> SearchAsync<T>(GroupScope scope, GroupFilter filter, long offset, CancellationToken ct)
    {
        var action = typeof(T) switch
        {
            Type t when t == typeof(GroupCompany) => "companies", Type t when t == typeof(GroupContract) => "contracts",
            Type t when t == typeof(GroupBatch) => "batches", Type t when t == typeof(GroupPackage) => "packages",
            Type t when t == typeof(GroupMember) => "members", _ => throw new ArgumentException()
        };
        Require(Operations || (Finance && action is "companies" or "contracts" or "batches"));
        var q = GroupRules.Optional(filter.Query, "q", 120);
        var from = string.IsNullOrWhiteSpace(filter.From) ? null : GroupRules.Date(filter.From, "from");
        var to = string.IsNullOrWhiteSpace(filter.To) ? null : GroupRules.Date(filter.To, "to");
        if (from is not null && to is not null && string.CompareOrdinal(from, to) > 0)
            throw new GroupError("Ngày kết thúc không được trước ngày bắt đầu.", "to");
        var result = await api.GroupQueryAsync<GroupPage<T>>(new
        {
            action, scope.CompanyId, scope.ContractId, scope.BatchId,
            q, filter.Status, from, to, offset, limit = 25
        }, ct);
        if (result.Items is null || result.Items.Length > 25 || result.Items.Any(x => x switch
        {
            GroupCompany c => c.Id <= 0 || c.Version <= 0 || string.IsNullOrWhiteSpace(c.Code),
            GroupPackage p => p.Id <= 0 || p.Version <= 0 || p.Items is not { Length: >= 1 and <= 100 } ||
                p.Items.Any(i => i is null || i.Price.Dong == 0) ||
                p.Items.Aggregate(new Money(0), (sum, item) => sum.Plus(item.Price)) != p.Amount,
            GroupContract c => c.Id <= 0 || c.Version <= 0 || scope.CompanyId.HasValue && c.CompanyId != scope.CompanyId,
            GroupBatch b => b.Id <= 0 || scope.ContractId.HasValue && b.ContractId != scope.ContractId,
            GroupMember m => m.Id <= 0 || scope.BatchId.HasValue && m.BatchId != scope.BatchId ||
                m.Status is not ("admitted" or "pending") ||
                m.Status == "admitted" && (m.VisitId is not > 0 || m.PatientId is not > 0),
            _ => true
        }) ||
            result.Next is long next && next <= offset) throw new JsonException();
        return result;
    }

    public Task<GroupResult?> CompanyAsync(GroupCompany company, CancellationToken ct)
    {
        Require(Operations);
        var name = GroupRules.Text(company.Name, "name", 180);
        var code = GroupRules.Code(company.Code, "code");
        return SendAsync("Lưu doanh nghiệp?", $"{code} · {name}\n{(company.Active ? "Đang dùng" : "Ngừng dùng")}", "Lưu",
            new { action = "company", id = company.Id > 0 ? company.Id : (long?)null,
                version = company.Id > 0 ? company.Version : (long?)null, code, name, company.Active,
                tax_code = GroupRules.Optional(company.TaxCode, "tax_code", 14),
                address = GroupRules.Optional(company.Address, "address", 300),
                contact = GroupRules.Optional(company.Contact, "contact", 120),
                phone = GroupRules.Optional(company.Phone, "phone", 40), email = GroupRules.Optional(company.Email, "email", 254) }, ct);
    }

    public Task<GroupResult?> PackageAsync(GroupPackage? previous, string code, string name, bool active,
        ServicePrice[] items, CancellationToken ct)
    {
        Require(Operations);
        code = GroupRules.Code(code, "code");
        name = GroupRules.Text(name, "name", 180);
        if (items.Length is 0 or > 100) throw new GroupError("Gói cần từ 1 đến 100 dịch vụ.");
        var total = new Money(0);
        var keys = new HashSet<string>();
        var clean = new List<ServicePrice>();
        foreach (var row in items)
        {
            var id = GroupRules.Code(row.Code, "items");
            if (!keys.Add(id) || row.Price.Dong <= 0)
                throw new GroupError($"Dịch vụ {id}: mã trùng hoặc đơn giá không dương.", "items");
            clean.Add(new(id, GroupRules.Text(row.Name, "items", 120), row.Price));
            total = total.Plus(row.Price);
        }
        return SendAsync("Lưu gói khám?", $"{code} · {name}\n{items.Length} dịch vụ · {total}/người\n" +
            "Hợp đồng cũ vẫn giữ nguyên hạng mục và giá đã chốt.", "Lưu gói",
            new { action = "package", id = previous?.Id, version = previous?.Version, code, name, active, items = clean }, ct);
    }

    public Task<GroupResult?> ContractAsync(GroupCompany company, GroupPackage package, string number,
        string signed, string start, string end, string value, string terms, CancellationToken ct)
    {
        Require(Operations && company.Active && package.Active);
        var signedOn = GroupRules.Date(signed, "signed_on");
        var validFrom = GroupRules.Date(start, "valid_from");
        var validTo = GroupRules.Date(end, "valid_to");
        if (string.CompareOrdinal(signedOn, validFrom) > 0 || string.CompareOrdinal(validFrom, validTo) > 0)
            throw new GroupError("Kiểm tra thứ tự ngày ký, bắt đầu và kết thúc.", "valid_from");
        var nominal = GroupRules.Amount(value, "value");
        number = GroupRules.Text(number, "number", 64);
        return SendAsync("Chốt gói vào hợp đồng?", $"{company.Name} · {number}\n{package.Name} · phiên bản {package.Version}" +
            $" · {package.Amount}/người\nGiá trị hợp đồng: {nominal}\nBắt đầu ở trạng thái nháp.", "Lập hợp đồng",
            new { action = "contract", company_id = company.Id, package_id = package.Id, package_version = package.Version,
                number, signed_on = signedOn, valid_from = validFrom, valid_to = validTo, value = nominal,
                terms = GroupRules.Optional(terms, "terms", 500) ?? "" }, ct);
    }

    public Task<GroupResult?> TransitionAsync(GroupContract contract, string status, CancellationToken ct)
    {
        Require(Operations && (contract.Status, status) is ("draft", "active" or "cancelled") or ("active", "closed"));
        return SendAsync("Chuyển trạng thái hợp đồng?", $"{contract.CompanyName} · {contract.Number}\n" +
            $"{GroupRules.Status(contract.Status)} → {GroupRules.Status(status)}", "Xác nhận",
            new { action = "transition", contract.Id, contract.Version, status }, ct);
    }

    public Task<GroupResult?> BatchAsync(GroupContract contract, string name, string day, CancellationToken ct)
    {
        Require(Operations && contract.Status == "active");
        var date = GroupRules.Date(day, "exam_date");
        name = GroupRules.Text(name, "name", 180);
        return SendAsync("Mở đợt khám?", $"{contract.CompanyName} · {contract.Number}\n{name} · {day}\n{contract.Amount}/người", "Mở đợt",
            new { action = "batch", contract_id = contract.Id, name, exam_date = date }, ct);
    }

    public async Task<GroupPreview> PreviewAsync(long batch, byte[] bytes, CancellationToken ct)
    {
        Require(Operations && batch > 0);
        staged = null;
        var csv = GroupRules.DecodeCsv(bytes);
        var preview = await api.GroupQueryAsync<GroupPreview>(new { action = "preview", batch_id = batch, csv }, ct);
        if (preview.Errors is null || preview.Items is null || preview.Items.Any(x => x is null) ||
            preview.Errors.Any(x => x is null)) throw new JsonException();
        if (preview.Valid) staged = (batch, csv, preview);
        return preview;
    }

    public async Task<GroupResult?> ImportAsync(GroupBatch batch, GroupPreview preview, CancellationToken ct)
    {
        if (!Operations || staged is not { } p || batch.Id != p.Batch || !ReferenceEquals(preview, p.Preview) || !preview.Valid)
            throw new GroupError("Cần xem trước lại danh sách hợp lệ của đúng đợt.");
        var saved = await SendAsync("Nhập toàn bộ danh sách?", $"{batch.CompanyName} · {batch.Name}\n{preview.Total} thành viên", "Nhập danh sách",
            new { action = "import", batch_id = batch.Id, csv = p.Csv }, ct);
        if (saved is not null && (saved.Id != batch.Id || saved.Count != preview.Total)) throw new JsonException();
        return saved;
    }

    private static bool Unlinked(GroupMember m) => m.Id > 0 && m.BatchId > 0 && m.Status == "pending" &&
        m.VisitId is null && m.PatientId is null && string.IsNullOrEmpty(m.PatientCode);

    public async Task<GroupCandidates> CandidatesAsync(GroupMember member, CancellationToken ct)
    {
        Require(Operations && Unlinked(member));
        patients = null;
        var matches = await api.GroupQueryAsync<GroupCandidates>(
            new { action = "patient_candidates", member_id = member.Id }, ct);
        ct.ThrowIfCancellationRequested();
        if (matches.Items is null || matches.Items.Length > 50 ||
            matches.Items.Any(p => p is null || p.PatientId <= 0 || string.IsNullOrWhiteSpace(p.PatientCode) ||
                string.IsNullOrWhiteSpace(p.FullName)) ||
            matches.Items.Select(p => p.PatientId).Distinct().Count() != matches.Items.Length)
            throw new JsonException();
        patients = (member, matches with { Items = matches.Items.ToArray() });
        return matches;
    }

    public async Task<GroupResult?> LinkPatientAsync(GroupMember member, GroupCandidate? candidate, CancellationToken ct)
    {
        Require(Operations && Unlinked(member));
        if (candidate is not { Linkable: true } || patients is not { } p ||
            !ReferenceEquals(member, p.Member) || !p.Matches.Items.Any(c => ReferenceEquals(c, candidate)))
            throw new GroupError("Chọn hồ sơ hợp lệ từ danh sách đối chiếu của đúng thành viên.");
        var saved = await SendAsync("Gắn hồ sơ bệnh nhân có sẵn?",
            $"Thành viên {member.MemberCode} · {member.FullName} · {GroupRules.Display(member.BirthDate)}\n" +
            $"Hồ sơ K3: {candidate.Label}\nChỉ gắn khi đã xác minh đúng người. Bước này chưa tạo lượt khám.",
            "Xác nhận gắn hồ sơ", new { action = "link_patient", member_id = member.Id,
                patient_id = candidate.PatientId, confirmed = true }, ct);
        if (saved is not null && (saved.Id != member.Id || saved.BatchId != member.BatchId ||
            saved.PatientId != candidate.PatientId || saved.PatientCode != candidate.PatientCode || saved.VisitId is not null))
            throw new JsonException();
        return saved;
    }

    public async Task<GroupResult?> AdmitAsync(GroupMember member, CancellationToken ct)
    {
        Require(Operations && member.Id > 0 && member.Status == "pending" && member.VisitId is null);
        if (member.PatientId is null)
        {
            if (!Unlinked(member) || patients is not { } p || !ReferenceEquals(member, p.Member) ||
                p.Matches.Truncated || p.Matches.Items.Length != 0)
                throw new GroupError("Đối chiếu hồ sơ K3 trước khi tiếp nhận.");
        }
        else Require(member.PatientId > 0 && !string.IsNullOrWhiteSpace(member.PatientCode));
        var saved = await SendAsync("Tiếp nhận thành viên?", $"{member.MemberCode} · {member.FullName} · {GroupRules.Display(member.BirthDate)}\n" +
            (string.IsNullOrEmpty(member.PatientCode) ? "Tạo hồ sơ bệnh nhân mới." : $"Mã bệnh nhân: {member.PatientCode}"),
            "Tạo lượt khám", new { action = "admit", member_id = member.Id }, ct);
        if (saved is not null && (saved.Id != member.Id || saved.BatchId != member.BatchId ||
            saved.VisitId is not > 0 || saved.PatientId is not > 0 ||
            member.PatientId.HasValue && member.PatientId != saved.PatientId)) throw new JsonException();
        return saved;
    }

    public async Task<GroupMember> RecordAsync(GroupMember member, CancellationToken ct)
    {
        Require(Operations && member.Status == "admitted" && member.BatchId > 0 &&
            member.Id > 0 && member.PatientId > 0 && member.VisitId > 0);
        var row = await api.GroupQueryAsync<GroupMember>(new { action = "record", member_id = member.Id, member.VisitId }, ct);
        if (row.Id != member.Id || row.VisitId != member.VisitId || row.PatientId != member.PatientId ||
            row.BatchId != member.BatchId || row.Status != "admitted")
            throw new JsonException();
        return row;
    }

    public async Task<GroupBalance> BalanceAsync(GroupScope scope, long? after, CancellationToken ct)
    {
        Require(Finance && (scope.CompanyId > 0 || scope.ContractId > 0 || scope.BatchId > 0));
        account = null;
        var result = await api.GroupQueryAsync<GroupBalance>(new
        {
            action = "balance", scope.CompanyId, scope.ContractId, scope.BatchId, after, limit = 25
        }, ct);
        if (result.Version < 0 || result.AdmittedCount < 0 || result.Items is null ||
            result.Due != result.Paid.Plus(result.Remaining) ||
            result.Collected != result.Paid.Plus(result.Refunded).Plus(result.Cancelled) ||
            result.Items.Any(p => p is null || p.Id < 1 || p.BatchId < 1 || scope.BatchId.HasValue && p.BatchId != scope.BatchId ||
                p.Kind is not ("pay" or "cancel" or "refund") || p.Amount.Dong == 0 ||
                p.Refundable.Dong > p.Amount.Dong || AppointmentRules.InVietnam(p.CreatedAt) is null ||
                (p.Kind != "cancel" && p.Method is not ("cash" or "transfer"))))
            throw new GroupError("Cần kiểm tra · Số dư CHƯA XÁC ĐỊNH. Liên hệ quản lý để đối soát.");
        if (scope.BatchId is long id) account = (id, result);
        return result;
    }

    public async Task<GroupResult?> PostAsync(GroupBatch batch, GroupBalance balance, GroupPosting? original,
        string kind, string input, string method, string code, string note, CancellationToken ct)
    {
        Require(Finance);
        if (account is not { } a || a.Batch != batch.Id || !ReferenceEquals(a.Balance, balance))
            throw new GroupError("Quay lại đối soát và tải số dư mới nhất trước khi thao tác.");
        var amount = GroupRules.Amount(input, "amount");
        string? transaction = null;
        if (kind != "cancel") transaction = BillingRules.Transaction(method, code);
        object request;
        if (original is null)
        {
            Require(kind == "pay");
            if (amount.Dong > balance.Remaining.Dong) throw new GroupError("Khoản thu vượt số còn phải thu.", "amount");
            request = new { action = "pay", batch_id = batch.Id, balance.Version, amount, method,
                transaction_code = transaction, note = GroupRules.Optional(note, "note", 500) };
        }
        else
        {
            Require(Adjust && original.Kind == "pay" && balance.Items.Any(p => ReferenceEquals(p, original)) &&
                kind is "refund" or "cancel");
            if (amount.Dong > original.Refundable.Dong || kind == "cancel" && amount != original.Amount)
                throw new GroupError("Hủy toàn bộ phiếu chưa hoàn; số hoàn không được vượt số còn có thể hoàn.", "amount");
            request = new { action = "adjust", batch_id = batch.Id, balance.Version, original_id = original.Id, kind, amount,
                reason = GroupRules.Text(note, "reason", 500), method = kind == "cancel" ? null : method,
                transaction_code = transaction };
        }
        var summary = $"{batch.CompanyName} · HĐ {batch.ContractNumber}\n{batch.Name} · {GroupRules.Display(batch.ExamDate)}" +
            $"\nĐã thu ròng: {balance.Paid} · Còn phải thu: {balance.Remaining}\n" +
            (original is not null ? $"Phiếu gốc #{original.Id} · {original.Amount}\n" : "") +
            $"{GroupRules.Status(kind)}: {amount}" + (kind != "cancel" ? $" · {BillingRules.Method(method)}" : "") +
            (transaction is null ? "" : $"\nMã giao dịch: {transaction}") +
            (string.IsNullOrWhiteSpace(note) ? "" : $"\n{note}");
        var result = await SendAsync("Xác nhận " + GroupRules.Status(kind).ToLowerInvariant() + "?", summary,
            GroupRules.Status(kind), request, ct);
        if (result is not null && (result.BatchId != batch.Id || result.Amount != amount ||
            result.Kind != kind || result.Remaining is null)) throw new JsonException();
        return result;
    }
}
