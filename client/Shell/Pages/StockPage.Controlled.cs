using System.Globalization;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

internal sealed partial class StockPage
{
    private string controlledSearch = "";

    private async Task ControlledCatalogAsync(long offset)
    {
        if (offset == 0)
        {
            var q = Input("Mã hoặc tên thuốc", controlledSearch);
            q.MaxLength = 120;
            list.Children.Add(q);
            list.Children.Add(Click("Tìm thuốc", () =>
            {
                controlledSearch = q.Text.Trim();
                return ReloadAsync();
            }));
            list.Children.Add(Label("Danh mục gồm cả thuốc chưa đánh dấu kiểm soát. Chọn một thuốc để kiểm tra phân loại.", "ClinicQuiet"));
            detail.Children.Add(Title("Sổ xuất – nhập – tồn thuốc kiểm soát"));
            detail.Children.Add(Label("Chọn thuốc để đối chiếu tồn hiện tại hoặc xem sổ theo kỳ và lô."));
            if (desk.Manager)
                detail.Children.Add(Label("Chỉ phân loại và đặt giới hạn sau khi xác minh căn cứ pháp lý. " +
                    "Không có giá trị giới hạn mặc định. Sau khi phân loại, không thể bỏ đánh dấu kiểm soát."));
            detail.Children.Add(Label("Báo cáo nội bộ, không thay thế biểu mẫu pháp quy.", "ClinicQuiet"));
        }
        var page = await desk.ControlledCatalogAsync(controlledSearch, offset, scope);
        foreach (var item in page.Items)
        {
            list.Children.Add(Row($"{item.DrugCode} · {item.Name}", item.Controlled ? item.Limit : "", () => ControlledDetailAsync(item)));
            list.Children.Add(Label(item.Group, item.NeedsReconfirmation ? "ExamError" : "ClinicQuiet"));
        }
        AppendNext(list, page.NextOffset, ControlledCatalogAsync);
        if (offset == 0 && page.Items.Length == 0) list.Children.Add(Label("Không có thuốc phù hợp."));
    }

    private void AppendNext(StackPanel panel, long? next, Func<long, Task> load)
    {
        if (next is not long offset) return;
        Button more = null!;
        more = Click("Xem thêm", async () =>
        {
            await load(offset);
            panel.Children.Remove(more);
        });
        panel.Children.Add(more);
    }

    private void ControlledHeading(ControlledDrug item)
    {
        ResetDetail();
        detail.Children.Add(Title($"{item.DrugCode} · {item.Name}"));
        if (item.NeedsReconfirmation) detail.Children.Add(Label(item.Warning, "ExamError"));
        detail.Children.Add(Label(item.Comparison));
        if (!item.Controlled)
        {
            detail.Children.Add(Label("Chưa đánh dấu kiểm soát · Theo dõi tại Sổ kho."));
            return;
        }
        detail.Children.Add(Label($"{item.Group} · Cấu hình v{item.Version} · {item.Limit}"));
        if (!item.NeedsReconfirmation && item.MaxQuantity is null)
            detail.Children.Add(Label("Chưa cấu hình giới hạn. Máy chủ chặn xuất và cấp phát.", "ExamError"));
    }

    private async Task ControlledDetailAsync(ControlledDrug item)
    {
        ControlledHeading(item);
        if (desk.Manager)
        {
            if (!item.CurrentIdentity.Verified)
                detail.Children.Add(Label("Kiểm tra danh mục: chưa thể xác nhận chế phẩm chưa xác minh.", "ExamError"));
            else
                detail.Children.Add(Select(item.NeedsReconfirmation ? "Đối chiếu và xác nhận lại" :
                    item.Controlled ? "Đổi nhóm hoặc giới hạn" : "Phân loại thuốc kiểm soát", () => ControlledPolicy(item)));
        }
        if (!item.Controlled) return;
        detail.Children.Add(Click("Xem sổ tất cả lô theo kỳ", () => ControlledLedgerAsync(item, null)));
        detail.Children.Add(Title("Đối chiếu hiện tại · Kho và sổ kiểm soát"));
        detail.Children.Add(Label("Bấm vào từng lô để lọc sổ. Số tồn gồm cả lô đã hết hạn, không phải số khả dụng.", "ClinicQuiet"));
        if (desk.Keeper)
            detail.Children.Add(Label("Kiểm kê hoặc hủy: Tồn thuốc và lô → chọn lô. Sửa sai: Sổ kho → chọn dòng gốc → Đề nghị đảo dòng. " +
                "Cần quản lý khác người lập duyệt.", "ClinicQuiet"));

        async Task Lots(long offset)
        {
            var page = await desk.ControlledBalancesAsync(item.DrugCode, offset, scope);
            foreach (var lot in page.Items)
            {
                detail.Children.Add(Label(lot.Summary, lot.Matches ? "ClinicInk" : "ExamError"));
                detail.Children.Add(Click($"Xem sổ lô #{lot.LotId}", () => ControlledLedgerAsync(item, lot)));
            }
            if (offset == 0 && page.Items.Length == 0) detail.Children.Add(Label("Chưa có lô thuốc."));
            AppendNext(detail, page.NextOffset, Lots);
        }
        await Lots(0);
    }

    private async Task ControlledLedgerAsync(ControlledDrug item, ControlledBalance? lot)
    {
        ControlledHeading(item);
        detail.Children.Add(Click("Quay lại đối chiếu tồn", () => ControlledDetailAsync(item)));
        detail.Children.Add(Title("Sổ nội bộ · " + (lot is null ? "Tất cả lô" : $"Lô {lot.LotNumber} · Hạn {lot.ExpiresOn:dd/MM/yyyy}")));
        var from = Input("Từ ngày");
        var to = Input("Đến hết ngày");
        from.PlaceholderText = to.PlaceholderText = "dd/MM/yyyy";
        detail.Children.Add(Pair(Field("from", from), Field("to", to)));
        detail.Children.Add(Label("Giờ Việt Nam · Để trống cả hai ô để xem toàn bộ lịch sử.", "ClinicQuiet"));
        var report = new StackPanel { Spacing = 10 };
        from.TextChanged += (_, _) => report.Children.Clear();
        to.TextChanged += (_, _) => report.Children.Clear();

        ControlledSummary? firstSummary = null;
        async Task Entries(long offset)
        {
            if (offset == 0) report.Children.Clear();
            var (start, end) = (from.Text, to.Text);
            var page = await desk.ControlledLedgerAsync(item.DrugCode, lot?.LotId, start, end, offset, scope);
            if (scope.IsCancellationRequested || from.Text != start || to.Text != end) return;
            if (offset != 0 && firstSummary != page.Summary)
            {
                report.Children.Clear();
                throw new StockError("Sổ vừa thay đổi. Lọc lại theo kỳ để xem số liệu mới nhất.");
            }
            if (offset == 0)
            {
                firstSummary = page.Summary;
                if (page.Summary is { } summary)
                    report.Children.Add(Label($"Tổng cả kỳ ({item.Unit ?? "đơn vị kho"})\n{summary.Details}"));
                if (page.Items.Length == 0) report.Children.Add(Label("Không có biến động trong kỳ."));
            }
            foreach (var entry in page.Items) report.Children.Add(Label(entry.Details));
            AppendNext(report, page.NextOffset, Entries);
        }
        detail.Children.Add(Click("Lọc theo kỳ", () => Entries(0)));
        detail.Children.Add(report);
        await Entries(0);
    }

    private void ControlledPolicy(ControlledDrug item)
    {
        ControlledHeading(item);
        var pending = item.NeedsReconfirmation;
        detail.Children.Add(Click("Quay lại", () => ControlledDetailAsync(item)));
        var group = new ComboBox { Header = "Nhóm kiểm soát", PlaceholderText = "Chọn nhóm", HorizontalAlignment = HorizontalAlignment.Stretch };
        foreach (var (code, label) in ControlledDrug.Groups)
        {
            var option = new ComboBoxItem { Content = label, Tag = code };
            group.Items.Add(option);
            if (!pending && code == item.GroupCode) group.SelectedItem = option;
        }
        detail.Children.Add(Field("group_code", group));
        var limit = Input($"Giới hạn mỗi chứng từ xuất ({item.Unit ?? "chưa có đơn vị kho"})",
            pending ? "" : item.MaxQuantity?.ToString(CultureInfo.InvariantCulture) ?? "");
        limit.IsEnabled = item.Unit is not null;
        detail.Children.Add(Field("max_quantity", limit));
        detail.Children.Add(Label(item.Unit is null
            ? "Chỉ được phân loại. Sau lần nhập kho đầu, kiểm tra đơn vị trước khi đặt giới hạn."
            : "Số nguyên dương theo đơn vị kho, tính gộp mọi lô của thuốc trên một chứng từ.", "ClinicQuiet"));
        detail.Children.Add(Label("Để trống nghĩa là chưa cấu hình và chặn cấp phát. Giới hạn theo chứng từ, không theo người bệnh hay theo ngày; " +
            "không thay thế kiểm tra quy định pháp luật. Cần xác minh căn cứ pháp lý trước khi lưu. Không thể bỏ đánh dấu kiểm soát."));
        var leaveUnset = new CheckBox { Content = Label("Chưa đặt giới hạn, tiếp tục chặn xuất và cấp phát") };
        var reviewed = new CheckBox { Content = Label("Tôi đã đối chiếu hai định danh, chọn lại nhóm và giới hạn") };
        if (pending)
        {
            detail.Children.Add(leaveUnset);
            leaveUnset.Checked += (_, _) => { limit.Text = ""; limit.IsEnabled = false; };
            leaveUnset.Unchecked += (_, _) => limit.IsEnabled = item.Unit is not null;
            detail.Children.Add(Field("confirm_identity", reviewed));
            group.SelectionChanged += (_, _) => reviewed.IsChecked = false;
            limit.TextChanged += (_, _) => reviewed.IsChecked = false;
            leaveUnset.Click += (_, _) => reviewed.IsChecked = false;
        }
        var reason = Input("Lý do và căn cứ thay đổi (không ghi thông tin người bệnh)");
        detail.Children.Add(Field("reason", reason));
        detail.Children.Add(Submit(pending ? "Kiểm tra trước khi xác nhận lại" : "Kiểm tra cấu hình",
            () => desk.ConfigureControlledAsync(item, (group.SelectedItem as ComboBoxItem)?.Tag as string ?? "",
                limit.Text, reason.Text, scope, confirmIdentity: reviewed.IsChecked == true,
                leaveUnconfigured: leaveUnset.IsChecked == true)));
    }
}
