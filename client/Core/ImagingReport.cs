using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed record ImagingOrder(long Id, long VisitId, string PatientName, string ServiceCode, string ServiceName,
    [property: JsonRequired] bool Pending)
{
    public string Modality { get; init; } = "imaging";
    public string Summary => $"#{Id} · Lượt #{VisitId} · {PatientName}\n{ServiceCode} · {ServiceName}";
    public override string ToString() => nameof(ImagingOrder);
}

public sealed record ImagingSection(string Key, string Label, [property: JsonRequired] bool Required)
{
    public bool Mandatory => Required || Key == "conclusion";
}

public sealed record ImagingTemplate(string Code, string Name, ImagingSection[] Sections, long? ImportId = null)
{
    internal void Validate()
    {
        if (ImportId is <= 0 || string.IsNullOrWhiteSpace(Code) || string.IsNullOrWhiteSpace(Name) ||
            Sections is not { Length: > 0 and <= 32 } ||
            Sections.Any(x => x is null || string.IsNullOrWhiteSpace(x.Key) || string.IsNullOrWhiteSpace(x.Label)) ||
            !Sections.Any(x => x.Key == "conclusion") || Sections.DistinctBy(x => x.Key).Count() != Sections.Length)
            throw new JsonException();
    }
    public override string ToString() => nameof(ImagingTemplate);
}

public sealed record ImagingImage(string Id, string Mime, int Width, int Height, string Sha256)
{
    internal static bool ValidId(string? id) => id is { Length: 32 } && id.All(char.IsAsciiHexDigitLower);

    internal void Validate()
    {
        if (!ValidId(Id) || Mime is not ("image/jpeg" or "image/png") || Width <= 0 || Height <= 0 ||
            Sha256 is not { Length: 64 } || !Sha256.All(Uri.IsHexDigit)) throw new JsonException();
    }
    public string Label => $"{(Mime == "image/png" ? "PNG" : "JPEG")} · {Width} × {Height} · {Id[..8]}";
    public override string ToString() => nameof(ImagingImage);
}

public sealed record ImagingPatient(string Code, string FullName)
{
    public override string ToString() => nameof(ImagingPatient);
}
public sealed record ImagingService(long Id, long VisitId, string ServiceCode, string ServiceName);
public sealed record ImagingSnapshot(ImagingPatient Patient, ImagingService Order, ImagingImage[] Images)
{
    public EcgFile[] EcgFiles { get; init; } = [];
    public bool SelfApproved { get; init; }
    public bool UltrasoundSelfApprovalEnabled { get; init; }
    public string? Modality { get; init; }
    public string Label => $"#{Order.Id} · Lượt #{Order.VisitId} · {Patient.Code} · {Patient.FullName}\n" +
        $"{Order.ServiceCode} · {Order.ServiceName}";
    public override string ToString() => nameof(ImagingSnapshot);
}

public sealed record ImagingVersion(long Id, ImagingTemplate Template, Dictionary<string, string> Fields,
    string[] ImageIds, string Status, string? Reason, long EnteredBy, long EnteredAt, long? ApprovedBy,
    long? ApprovedAt, ImagingSnapshot? Snapshot)
{
    public string State => Status switch
    {
        "draft" => "Nháp", "submitted" => "Chờ duyệt", "approved" => Snapshot?.SelfApproved == true ? "TỰ DUYỆT" : "Đã duyệt", _ => throw new JsonException()
    };

    private static string Time(long seconds) =>
        DateTimeOffset.FromUnixTimeSeconds(seconds).ToOffset(TimeSpan.FromHours(7)).ToString("dd/MM/yyyy HH:mm:ss");

    public string Audit => $"Bản #{Id} · {State} · Mẫu {Template.Code} · {Template.Name}\n" +
        $"Người nhập #{EnteredBy} · {Time(EnteredAt)}" +
        (Reason is null ? "" : $"\nLý do: {Reason}") +
        (ApprovedBy is null ? "" : $"\nBác sĩ duyệt #{ApprovedBy} · {Time(ApprovedAt!.Value)}");

    public override string ToString() => nameof(ImagingVersion);

    internal void Validate(ImagingDetail detail)
    {
        _ = State;
        if (Id <= 0 || EnteredBy <= 0 || EnteredAt <= 0 || Template is null || Fields is null ||
            ImageIds is null || ImageIds.Distinct().Count() != ImageIds.Length ||
            ImageIds.Any(id => !detail.Images.Any(i => i.Id == id)) ||
            (ApprovedAt.HasValue != ApprovedBy.HasValue) || (Status == "approved") != ApprovedBy.HasValue ||
            ApprovedBy is <= 0 || (Status == "approved") != (Snapshot is not null) ||
            (ApprovedBy == EnteredBy) != (Snapshot?.SelfApproved == true) ||
            Snapshot is { SelfApproved: true } && (detail.Modality != "ultrasound" ||
                Snapshot.Modality != "ultrasound" || !Snapshot.UltrasoundSelfApprovalEnabled))
            throw new JsonException();
        Template.Validate();
        if (Fields.Any(p => p.Value is null || !Template.Sections.Any(s => s.Key == p.Key)) ||
            Status != "draft" && (ImageIds.Length == 0 && detail.EcgFiles.Length == 0 ||
                Template.Sections.Any(s => s.Mandatory && string.IsNullOrWhiteSpace(Fields.GetValueOrDefault(s.Key)))))
            throw new JsonException();
        _ = Time(EnteredAt);
        if (ApprovedAt is long time) _ = Time(time);
        if (Snapshot is { } snap && (snap.Patient is null || snap.Order is null || snap.Order.Id != detail.Id ||
            snap.Order.VisitId != detail.VisitId || snap.Images is null ||
            snap.EcgFiles is null || !snap.EcgFiles.SequenceEqual(detail.EcgFiles) ||
            !snap.Images.SequenceEqual(ImageIds.Select(detail.Image))))
            throw new JsonException();
    }
}

public sealed record ImagingDetail(long Id, long VisitId, string PatientName, string ServiceCode, string ServiceName,
    ImagingTemplate[] Templates, ImagingImage[] Images, ImagingVersion? Official, ImagingVersion? Pending,
    ImagingVersion[] History)
{
    public string Modality { get; init; } = "imaging";
    public string Summary => $"#{Id} · Lượt #{VisitId} · {PatientName}\n{ServiceCode} · {ServiceName}";
    public bool UltrasoundSelfApprovalEnabled { get; init; }
    public EcgFile[] EcgFiles { get; init; } = [];
    public bool CanAddEcg => Modality == "ecg" && EcgFiles.Length < 3 && Official is null &&
        !History.Any(v => v.Status == "submitted");
    public ImagingImage Image(string id) => Images.Single(i => i.Id == id);
    public ImagingVersion? Latest => Pending ?? Official;
    public override string ToString() => nameof(ImagingDetail);

    internal void Validate(ImagingOrder row)
    {
        if (Id != row.Id || VisitId != row.VisitId || ServiceCode != row.ServiceCode ||
            string.IsNullOrWhiteSpace(PatientName) || string.IsNullOrWhiteSpace(ServiceName) ||
            Templates is null || Images is null || History is null || Pending?.Status == "approved" ||
            Official is not null && Official.Status != "approved") throw new JsonException();
        if (EcgFiles is null || EcgFiles.Length > 3 || (EcgFiles.Length > 0 && Modality != "ecg"))
            throw new JsonException();
        foreach (var file in EcgFiles) (file ?? throw new JsonException()).Validate(Id);
        if (EcgFiles.DistinctBy(file => file.Id).Count() != EcgFiles.Length) throw new JsonException();
        foreach (var template in Templates) (template ?? throw new JsonException()).Validate();
        foreach (var image in Images) (image ?? throw new JsonException()).Validate();
        if (Images.DistinctBy(i => i.Id).Count() != Images.Length) throw new JsonException();
        foreach (var version in History) (version ?? throw new JsonException()).Validate(this);
        Pending?.Validate(this);
        Official?.Validate(this);
    }
}

// The first draft pins its template. Subsequent edits use the original section keys, never a later catalogue.
public sealed class ImagingDraft
{
    internal ImagingDetail Source { get; }
    public ImagingTemplate Template { get; }
    public Dictionary<string, string> Fields { get; }
    public List<string> ImageIds { get; }
    public string Reason { get; set; } = "";
    public bool RequiresReason => Source.Official is not null && Source.Pending is null;

    internal ImagingDraft(ImagingDetail source, ImagingTemplate template)
    {
        Source = source;
        Template = template;
        Fields = source.Latest is null ? [] : new(source.Latest.Fields);
        ImageIds = source.Latest is null ? [] : [.. source.Latest.ImageIds];
    }

    internal void Validate(bool submit)
    {
        if (RequiresReason && (string.IsNullOrWhiteSpace(Reason) || Reason.Trim().EnumerateRunes().Count() > 500))
            throw new ImagingError("Nhập lý do điều chỉnh từ 1 đến 500 ký tự.");
        if (ImageIds.Any(id => !Source.Images.Any(i => i.Id == id)) || ImageIds.Distinct().Count() != ImageIds.Count)
            throw new ImagingError("Kiểm tra lại ảnh đã gắn. Chỉ dùng ảnh của chỉ định này, mỗi ảnh một lần.");
        if (Fields.Keys.Any(k => !Template.Sections.Any(s => s.Key == k))) throw new ImagingError("Sai mục của mẫu.");
        foreach (var section in Template.Sections)
        {
            var value = Fields.GetValueOrDefault(section.Key, "");
            if (submit && section.Mandatory && string.IsNullOrWhiteSpace(value))
                throw new ImagingError($"Cần nhập mục “{section.Label}” trước khi gửi duyệt.");
            if (value.EnumerateRunes().Count() > 2000)
                throw new ImagingError($"Mục “{section.Label}” vượt 2.000 ký tự.");
        }
        if (submit && ImageIds.Count == 0 && Source.EcgFiles.Length == 0)
            throw new ImagingError(Source.Modality == "ecg" ? "Gắn PDF điện tim hoặc ảnh trước khi gửi duyệt."
                : "Gắn ít nhất một ảnh trước khi gửi duyệt.");
    }
}
