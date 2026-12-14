using System.Security.Cryptography;
using System.Text.Json;

namespace MinhDuc.Core;

public sealed partial class ClinicApi
{
    internal Task<T> ImagingGetAsync<T>(string path, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Get, "imaging/" + path, null, null, ct);

    internal Task<T> ImagingPostAsync<T>(string path, object body, CancellationToken ct) =>
        session.CallAsync<T>(HttpMethod.Post, "imaging/" + path, body, NewKey(), ct);
}

public sealed class ImagingError(string message) : Exception(message)
{
    public static string Explain(Exception e) => e switch
    {
        ImagingError input => input.Message,
        ClinicProblem { Problem: { Code: string code, Message: string message } }
            when code.StartsWith("ECG_", StringComparison.Ordinal) => message,
        ClinicProblem { Problem.Code: "IMAGING_SELF_APPROVAL" } => "Cần một bác sĩ không tham gia soạn bản này duyệt.",
        ClinicProblem { Problem.Code: "IMAGING_NOT_ELIGIBLE" } => "Chỉ nhận chỉ định chẩn đoán hình ảnh đã thực hiện.",
        ClinicProblem { Problem.Code: "IMAGING_TEMPLATE_CHANGED" } =>
            "Mẫu CĐHA đã thay đổi. Nội dung đang soạn chưa được lưu. Sao chép nội dung cần giữ trước khi tải lại chỉ định.",
        ClinicProblem { Problem.Code: "IMAGING_TEMPLATE_MISSING" } => "Chưa có mẫu phù hợp. Liên hệ người quản lý danh mục.",
        ClinicProblem { Problem.Code: "IMAGING_INVALID_IMAGE" } => "Ảnh không hợp lệ. Chọn tệp JPEG hoặc PNG nguyên vẹn, đúng đuôi.",
        ClinicProblem { Problem.Code: "IMAGING_IMAGE_LIMIT" } or ClinicProblem { Status: 413 } =>
            "Ảnh hoặc số lượng ảnh vượt giới hạn máy chủ. Kiểm tra kích thước và danh sách ảnh.",
        ClinicProblem { Problem.Code: "IMAGING_INTEGRITY" } => "Không xác minh được SHA-256. Dừng sử dụng ảnh và báo quản trị.",
        ClinicProblem { Problem.Code: "IMAGING_INCOMPLETE" } => "Cần đủ mục bắt buộc, kết luận và ít nhất một ảnh hợp lệ.",
        ClinicProblem { Status: 401 or 403 } denied => denied.UserMessage,
        ClinicProblem { Status: 409 } => "Có thay đổi hoặc dữ liệu trùng. Tải lại để kiểm tra, không gửi lại bản cũ.",
        ClinicProblem { Status: 400 or 422 } => "Kiểm tra lại mẫu, nội dung, ảnh đã chọn và lý do điều chỉnh.",
        ClinicProblem server => $"Máy chủ từ chối yêu cầu (HTTP {server.Status}). Kiểm tra lại trạng thái.",
        JsonException => "Không xác minh được dữ liệu chẩn đoán hình ảnh. Tải lại để đối chiếu.",
        _ => "Chưa có xác nhận của máy chủ. Kiểm tra kết nối và tải lại trước khi thao tác."
    };
}

public sealed partial class ImagingDesk(ClinicApi api, Func<string, string, string, Task<bool>> confirm)
{
    private sealed record Queue(ImagingOrder[] Items, long? Next);
    private sealed record Upload(string Id);
    private sealed record Receipt(long Id);
    private sealed record Preview(string Integrity, ImagingImage? Image, byte[]? DataBase64);

    public const int MaxUpload = 8 * 1024 * 1024;
    private int busy;
    private readonly Dictionary<string, bool> verified = [];
    public bool Doctor => api.User.Roles.Contains("doctor");
    private bool MayEnter => Doctor || api.User.Roles.Contains("imaging_tech");
    public IReadOnlyList<ImagingOrder> Orders { get; private set; } = [];
    public long? Next { get; private set; }
    public ImagingDetail? Selected { get; private set; }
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
            verified.Clear();
            if (!MayEnter || review && !Doctor || after is <= 0) throw Denied();
            var path = "orders?queue=" + (review ? "review" : "entry") + "&limit=30" +
                (after is null ? "" : FormattableString.Invariant($"&after={after}"));
            var page = await api.ImagingGetAsync<Queue>(path, ct);
            if (page.Items is null || page.Next.HasValue && (page.Items.Length == 0 || page.Next != page.Items[^1]?.Id) ||
                page.Items.Any(row => row is null || row.Id <= 0 || row.VisitId <= 0 ||
                    string.IsNullOrWhiteSpace(row.PatientName) || string.IsNullOrWhiteSpace(row.ServiceName) ||
                    string.IsNullOrWhiteSpace(row.ServiceCode) || review && !row.Pending))
                throw new JsonException();
            Orders = Array.AsReadOnly(page.Items);
            Next = page.Next;
            NeedsReload = false;
        }
        finally { End(); }
    }

    public async Task OpenAsync(ImagingOrder row, CancellationToken ct)
    {
        Begin();
        try
        {
            if (!MayEnter || !Orders.Any(x => ReferenceEquals(row, x))) throw Denied();
            Selected = null;
            NeedsReload = true;
            verified.Clear();
            var detail = await api.ImagingGetAsync<ImagingDetail>(FormattableString.Invariant($"order?order_id={row.Id}"), ct);
            detail.Validate(row);
            Selected = detail;
            NeedsReload = false;
        }
        finally { End(); }
    }

    public ImagingDraft Edit(ImagingTemplate template)
    {
        var detail = Current();
        if (detail.Latest is { } latest ? !ReferenceEquals(template, latest.Template) :
            !detail.Templates.Any(x => ReferenceEquals(x, template))) throw Denied();
        return new ImagingDraft(detail, template);
    }

    public async Task<string?> UploadAsync(byte[] bytes, string extension, CancellationToken ct)
    {
        var detail = Current();
        var mime = extension.ToLowerInvariant() switch
        {
            ".jpg" or ".jpeg" => "image/jpeg",
            ".png" => "image/png",
            _ => throw new ImagingError("Chọn ảnh JPEG hoặc PNG.")
        };
        if (bytes.Length is 0 or > MaxUpload) throw new ImagingError("Chọn ảnh không rỗng, tối đa 8 MiB.");
        var result = await SendAsync<Upload>("Tải ảnh lên chỉ định?", $"{detail.Summary}\n{bytes.Length:N0} byte · " +
            "Máy chủ kiểm tra và loại bỏ siêu dữ liệu trước khi lưu.", "Tải ảnh lên", "images",
            new { order_id = detail.Id, data_base64 = bytes, declared_mime = mime }, ct);
        if (result is not null && !ImagingImage.ValidId(result.Id)) throw new JsonException();
        return result?.Id;
    }

    public bool? Integrity(string id) => verified.TryGetValue(id, out var ok) ? ok : null;

    // No cache: every view goes through server authorization, server integrity checks and its audit trail.
    public async Task<byte[]> ViewAsync(ImagingImage image, CancellationToken ct)
    {
        Begin();
        try
        {
            if (!Current().Images.Any(i => ReferenceEquals(i, image))) throw Denied();
            verified.Remove(image.Id);
            var result = await api.ImagingGetAsync<Preview>($"image?image_id={image.Id}&purpose=view", ct);
            var bytes = result.DataBase64;
            if (result.Integrity != "verified" || result.Image != image || bytes is not { Length: > 0 } ||
                !Convert.ToHexString(SHA256.HashData(bytes)).Equals(image.Sha256, StringComparison.OrdinalIgnoreCase))
            {
                if (bytes is not null) CryptographicOperations.ZeroMemory(bytes);
                verified[image.Id] = false;
                throw new ImagingError("Ảnh bị thiếu hoặc SHA-256 không khớp. Không hiển thị ảnh. Báo quản trị.");
            }
            verified[image.Id] = true;
            return bytes;
        }
        finally { End(); }
    }

    public async Task<long?> SaveAsync(ImagingDraft draft, bool submit, CancellationToken ct)
    {
        var detail = Current();
        if (!ReferenceEquals(detail, draft.Source)) throw Denied();
        draft.Validate(submit);
        if (submit && (draft.ImageIds.Any(id => Integrity(id) == false) || detail.EcgFiles.Any(f => Integrity(f.Id) == false)))
            throw new ImagingError("Không thể gửi duyệt khi có tệp lỗi SHA-256.");
        var reason = draft.RequiresReason ? draft.Reason.Trim() : null;
        var body = new
        {
            order_id = detail.Id, template_code = draft.Template.Code,
            expected_template_id = detail.Latest is null ? draft.Template.ImportId : null,
            fields = new Dictionary<string, string>(draft.Fields), image_ids = draft.ImageIds.ToArray(),
            expected_version_id = detail.Latest?.Id, expected_official_id = detail.Official?.Id, reason, submit
        };
        var action = submit ? "Gửi duyệt" : "Lưu nháp";
        var response = await SendAsync<Receipt>(action + "?", $"{detail.Summary}\nMẫu: {draft.Template.Name} · " +
            $"{body.image_ids.Length} ảnh{EcgCount(detail)}\nKết luận: {body.fields.GetValueOrDefault("conclusion")}" +
            (reason is null ? "" : $"\nLý do: {reason}") +
            (detail.Official is null ? "" : "\nBản chính thức hiện tại vẫn có hiệu lực đến khi duyệt lại."),
            action, "reports", body, ct);
        if (response?.Id is <= 0) throw new JsonException();
        return response?.Id;
    }

    private static string EcgCount(ImagingDetail detail) => detail.Modality == "ecg" ? $" · {detail.EcgFiles.Length} PDF điện tim" : "";

    public bool IsSelfApproval => Doctor && !NeedsReload &&
        Selected is { Modality: "ultrasound", UltrasoundSelfApprovalEnabled: true,
            Pending: { Status: "submitted" } version } && version.EnteredBy == api.User.Id;

    public bool CanApprove => Doctor && !NeedsReload && Selected is { Pending: { Status: "submitted" } pending } detail &&
        (IsSelfApproval || pending.EnteredBy != api.User.Id && !detail.History.Any(x =>
            x.Id > (detail.Official?.Id ?? 0) && x.EnteredBy == api.User.Id)) &&
        !pending.ImageIds.Any(id => Integrity(id) == false) && !detail.EcgFiles.Any(f => Integrity(f.Id) == false);

    public async Task<long?> ApproveAsync(CancellationToken ct)
    {
        if (!CanApprove) throw Denied();
        var detail = Current();
        var version = detail.Pending!;
        var title = IsSelfApproval ? "Tự duyệt kết quả siêu âm của bạn?" : "Duyệt phiếu chẩn đoán hình ảnh?";
        var action = IsSelfApproval ? "Xác nhận tự duyệt" : "Xác nhận duyệt";
        var response = await SendAsync<Receipt>(title,
            $"{detail.Summary}\n{version.Audit}\n{version.ImageIds.Length} ảnh{EcgCount(detail)}\nKết luận: {version.Fields["conclusion"]}\n" +
            "Bản này sẽ trở thành phiếu chính thức." +
            (IsSelfApproval ? " Phiếu và bản in sẽ ghi TỰ DUYỆT." : ""), action, "approve",
            new { order_id = detail.Id, version_id = version.Id }, ct);
        if (response?.Id is <= 0) throw new JsonException();
        return response?.Id;
    }

    private async Task<T?> SendAsync<T>(string title, string details, string action, string path, object body,
        CancellationToken ct) where T : class
    {
        Begin();
        try
        {
            if (!await confirm(title, details, action)) return null;
            ct.ThrowIfCancellationRequested();
            NeedsReload = true; // Never retry or allow a second write until a fresh read after uncertainty.
            try { return await api.ImagingPostAsync<T>(path, body, ct); }
            catch (ClinicProblem e) when (e.Status is 400 or 413 or 422) { NeedsReload = false; throw; }
        }
        finally { End(); }
    }

    private ImagingDetail Current() => MayEnter && !NeedsReload && Selected is { } detail ? detail : throw Denied();
    private static ImagingError Denied() => new("Vai trò hoặc phiên bản không cho phép thao tác. Tải lại để kiểm tra.");
    private void Begin()
    {
        if (Interlocked.CompareExchange(ref busy, 1, 0) != 0)
            throw new ImagingError("Đang xử lý. Không gửi lại.");
    }
    private void End() => Volatile.Write(ref busy, 0);
}
