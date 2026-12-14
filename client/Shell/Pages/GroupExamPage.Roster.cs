using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using MinhDuc.Core;
using Windows.Storage.Pickers;
using Windows.Storage.Streams;
using WinRT.Interop;

namespace MinhDuc.Shell.Pages;

internal sealed partial class GroupExamPage
{
    private Task Batches(GroupContract? contract) => Browse<GroupBatch>(
        contract is null ? "Đợt khám" : $"Đợt khám · {contract.CompanyName} · {contract.Number}",
        new(ContractId: contract?.Id), b => BatchLabel(b), Batch, [], dates: true);

    private static string BatchLabel(GroupBatch batch) =>
        $"{batch.Name} · {GroupRules.Display(batch.ExamDate)}\n{batch.CompanyName} · HĐ {batch.ContractNumber}";

    private Task Batch(GroupBatch batch)
    {
        Edit(BatchLabel(batch));
        if (desk.Operations)
        {
            right.Children.Add(Text($"Giá đã chốt: {batch.Amount}/người."));
            right.Children.Add(Link("Thành viên · Tiếp nhận", () => Members(batch)));
            right.Children.Add(Text("Nhập CSV UTF-8 · tối đa 500 dòng dữ liệu, 256 KiB. Dòng đầu:", true));
            right.Children.Add(Text("member_code,patient_code,full_name,birth_date"));
            right.Children.Add(Text("Ngày sinh yyyy-MM-dd hoặc để trống. Hồ sơ đã có: điền mã bệnh nhân. " +
                "Để trống mã chỉ khi cần lập hồ sơ mới lúc tiếp nhận.", true));
            right.Children.Add(Link("Chọn tệp CSV và xem trước", () => PickRoster(batch)));
        }
        if (desk.Finance)
            right.Children.Add(Link("Đối soát · Thu tiền · Biên nhận", () =>
                Balance(new(BatchId: batch.Id), BatchLabel(batch), batch)));
        return Task.CompletedTask;
    }

    private async Task PickRoster(GroupBatch batch)
    {
        var picker = new FileOpenPicker();
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(window));
        picker.FileTypeFilter.Add(".csv");
        var picked = await picker.PickSingleFileAsync();
        if (picked is null || scope.IsCancellationRequested) return;
        Edit(BatchLabel(batch));
        right.Children.Add(Link("Chọn tệp khác", () => PickRoster(batch)));
        using var stream = await picked.OpenReadAsync();
        var size = stream.Size;
        if (size is 0 or > GroupRules.MaxBytes)
            throw new GroupError("Tệp CSV phải có dữ liệu và không quá 256 KiB.");
        using var reader = new DataReader(stream);
        if (await reader.LoadAsync((uint)size) != size || stream.Size != size)
            throw new GroupError("Không đọc đủ tệp CSV. Kiểm tra lại tệp nguồn.");
        var bytes = new byte[(int)size];
        GroupPreview preview;
        try
        {
            reader.ReadBytes(bytes);
            preview = await desk.PreviewAsync(batch.Id, bytes, scope);
        }
        finally { Array.Clear(bytes); }
        if (scope.IsCancellationRequested) return;
        right.Children.Add(Text($"Xem trước · {preview.Total} dòng · {preview.Errors.Length} lỗi. Chưa ghi dữ liệu."));
        if (preview.Valid)
            Submit("Nhập toàn bộ danh sách", () => desk.ImportAsync(batch, preview, scope), () => Members(batch));
        else RosterErrors(preview.Errors);
        var rows = new ListView { MaxHeight = 340, SelectionMode = ListViewSelectionMode.None };
        foreach (var person in preview.Items)
            rows.Items.Add(Text($"{person.MemberCode} · {person.FullName} · {GroupRules.Display(person.BirthDate)}\n" +
                (string.IsNullOrEmpty(person.PatientCode) ? "Chưa có mã bệnh nhân" : $"BN {person.PatientCode}")));
        right.Children.Add(rows);
    }

    private void RosterErrors(GroupIssue[] errors)
    {
        right.Children.Add(Text("Không nhập một phần. Sửa tệp nguồn và xem trước lại."));
        foreach (var issue in errors)
            right.Children.Add(Text($"Dòng {issue.Row} · {issue.Column}: {issue.Message}"));
    }

    private Task Members(GroupBatch batch) => Browse<GroupMember>(BatchLabel(batch),
        new(BatchId: batch.Id), m => $"{m.MemberCode} · {m.FullName}\n{m.PatientCode} · " +
            $"{GroupRules.Display(m.BirthDate)} · {GroupRules.Status(m.Status)}",
        m => Member(batch, m), ["pending", "admitted"]);

    private Task Member(GroupBatch batch, GroupMember member)
    {
        Edit(BatchLabel(batch));
        right.Children.Add(Text($"{member.MemberCode} · {member.FullName} · {GroupRules.Display(member.BirthDate)}\n" +
            $"{member.PatientCode} · {GroupRules.Status(member.Status)}"));
        if (member.Status == "pending" && member.VisitId is null)
            Submit("Tiếp nhận vào đợt khám", () => desk.AdmitAsync(member, scope));
        else if (member.VisitId is > 0)
            right.Children.Add(Link($"Mở hồ sơ đoàn · Lượt #{member.VisitId}", async () =>
            {
                var row = await desk.RecordAsync(member, scope);
                Edit($"Thành viên #{row.Id} · Lượt khám #{row.VisitId}");
                right.Children.Add(Text(BatchLabel(batch)));
                right.Children.Add(Text($"{row.MemberCode} · BN {row.PatientCode}\n{row.FullName}\n" +
                    $"Ngày sinh: {GroupRules.Display(row.BirthDate)}\n{GroupRules.Status(row.Status)}"));
            }));
        return Task.CompletedTask;
    }
}
