using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

internal sealed partial class DrugSalesPage
{
    private void Prices(DrugPrices book)
    {
        list.Children.Add(Text($"Bảng giá thuốc · v{book.Version} · {book.Items.Length} thuốc"));
        var find = new TextBox { PlaceholderText = "Lọc theo mã hoặc tên thuốc", IsSpellCheckEnabled = false,
            IsTextPredictionEnabled = false };
        list.Children.Add(find);
        void Show(int offset)
        {
            while (list.Children.Count > 2) list.Children.RemoveAt(list.Children.Count - 1);
            var query = find.Text.Trim();
            var matches = book.Items.Where(p => p.DrugCode.Contains(query, StringComparison.OrdinalIgnoreCase)
                || p.Name.Contains(query, StringComparison.CurrentCultureIgnoreCase)).ToArray();
            if (offset > 0) list.Children.Add(Click("Trước", () => { Show(offset - 50); return Task.CompletedTask; }));
            foreach (var item in matches.Skip(offset).Take(50))
            {
                var price = item.Price?.ToString() ?? "Chưa có giá";
                Row($"{item.DrugCode} · {item.Name}", price, () =>
                {
                    Title($"{item.DrugCode} · {item.Name}");
                    detail.Children.Add(Text($"Giá hiện hành: {price} · Phiên bản {book.Version}"));
                    if (!desk.Manager) return;
                    var amount = Input("price", "Đơn giá mới (đồng / đơn vị nhỏ nhất)", limit: 25);
                    detail.Children.Add(Text("Tạo phiên bản mới chỉ thay đổi thuốc này. Các phiếu cũ giữ nguyên giá.", "ClinicQuiet"));
                    Submit("Kiểm tra và công bố", () => desk.PublishAsync(book, item, amount.Text, scope),
                        "Đã công bố bảng giá thuốc");
                });
            }
            if (offset + 50 < matches.Length)
                list.Children.Add(Click("Tiếp", () => { Show(offset + 50); return Task.CompletedTask; }));
            if (matches.Length == 0) list.Children.Add(Text("Không có thuốc phù hợp."));
            listScroll.ChangeView(null, 0, null, true);
        }
        find.TextChanged += (_, _) => { ResetDetail(); Show(0); };
        Show(0);
    }

    private Func<string> Method(out TextBox reference)
    {
        var method = new ComboBox { Header = "Phương thức", MinWidth = 180 };
        method.Items.Add("Tiền mặt");
        method.Items.Add("Chuyển khoản");
        method.SelectedIndex = 0;
        Field("method", method);
        var input = Input("transaction_code", "Mã giao dịch chuyển khoản · Không dùng lại", limit: 200);
        reference = input;
        input.Visibility = Visibility.Collapsed;
        method.SelectionChanged += (_, _) =>
        {
            input.Text = "";
            input.ClearUndoRedoHistory();
            input.Visibility = method.SelectedIndex == 1 ? Visibility.Visible : Visibility.Collapsed;
        };
        return () => method.SelectedIndex == 1 ? "transfer" : "cash";
    }

    private static Dictionary<string, string> Counts(Dictionary<string, TextBox> inputs) =>
        inputs.ToDictionary(x => x.Key, x => x.Value.Text);

    private TextBox Reason(string operation) =>
        Input("reason", $"Lý do {operation} (bắt buộc, không ghi thông tin bệnh án)", limit: 500);

    private void Order(SaleOrder order)
    {
        Title($"Đơn #{order.VisitId} · {order.PatientName} ({order.PatientCode ?? $"#{order.PatientId}"})");
        detail.Children.Add(Text("Nhập theo đơn vị nhỏ nhất. Để 0 nếu không mua. Phần còn lại được mua tiếp sau.", "ClinicQuiet"));
        var inputs = new Dictionary<string, TextBox>();
        foreach (var line in order.Lines)
        {
            Title($"{line.DrugCode} · {line.Name}");
            detail.Children.Add(Text($"Đã kê {line.Prescribed} · Đã bán {line.Sold} · Còn kê {line.Prescribed - line.Sold}" +
                $" · Tồn {line.Available} {line.Unit} · {line.Price?.ToString() ?? "Chưa có giá"}"));
            if (line.Limit > 0)
                inputs.Add(line.DrugCode, Input(SaleRules.Row(line.DrugCode), $"Mua {line.DrugCode} (0–{line.Limit} {line.Unit})", "0", 19));
            else detail.Children.Add(Text("Chưa thể bán dòng này.", "ClinicQuiet"));
        }
        if (inputs.Count == 0) return;
        if (desk.Reception)
        {
            Title("Thu tiền thuốc");
            var method = Method(out var reference);
            Submit("Xem giá và lô FEFO trước khi thu",
                () => desk.PayAsync(order, Counts(inputs), method(), reference.Text, scope),
                "Đã thu đủ và xuất thuốc · Phiếu bán", "receipts", true);
        }
        if (desk.Manager)
        {
            Title("Quản lý · Giảm trước thu");
            detail.Children.Add(Text("Chọn đúng số lượng mua ở trên. Nhập 0 để bỏ mức giảm đã duyệt.", "ClinicQuiet"));
            var amount = Input("amount", "Mức giảm mới (đồng)", limit: 25);
            var reason = Reason("đổi mức giảm");
            Submit("Xem lại mức giảm", () => desk.DiscountAsync(order, Counts(inputs), amount.Text, reason.Text, scope),
                "Đã cập nhật giảm giá");
        }
    }

    private void Receipt(DrugSale sale)
    {
        ResetDetail();
        selected = sale;
        showDocuments(desk.Printable(sale));
        var preview = ReceiptText.Preview(sale);
        Title($"Phiếu bán thuốc #{sale.SaleId} · {SaleRules.Status(sale.Status)}");
        foreach (var text in preview.Lines) detail.Children.Add(Text(text));
        if (sale.PendingId is long pending)
            detail.Children.Add(Text($"Đề nghị trả thuốc #{pending} đang chờ duyệt. Không hủy phiếu hoặc gửi thêm đề nghị."));
        if (desk.Reception)
        {
            detail.Children.Add(Text($"Đã cấp {sale.PrintCount} bản · F4 xem trước PDF và chọn khổ giấy.", "ClinicQuiet"));
            if (!sale.PendingId.HasValue && sale.Status is ("paid" or "partial_return"))
            {
                Title("Trả thuốc · Chờ quản lý duyệt");
                var inputs = new Dictionary<string, TextBox>();
                foreach (var line in sale.Lines.Where(x => x.Returned < x.Quantity))
                    inputs.Add(line.DrugCode, Input(SaleRules.Row(line.DrugCode),
                        $"Trả {line.DrugCode} · {line.Name} (0–{line.Quantity - line.Returned} {line.Unit})", "0", 19));
                var reason = Reason("trả thuốc");
                Submit("Đề nghị trả thuốc", () => desk.RequestAsync(sale, Counts(inputs), reason.Text, scope),
                    "Đã gửi đề nghị trả thuốc", "returns");
            }
        }
        if (desk.Manager && !sale.PendingId.HasValue && sale.Status == "paid")
        {
            Title("Hủy chứng từ · Không hoàn tiền");
            var cancel = Input("cancel_reason", "Lý do hủy phiếu (bắt buộc)", limit: 500);
            Submit("Kiểm tra trước khi hủy", async () =>
            {
                try { return await desk.CancelAsync(sale, cancel.Text, scope); }
                catch (SaleError e) when (e.Field == "reason") { throw new SaleError(e.Message, "cancel_reason"); }
            }, "Đã hủy phiếu bán");
        }
    }

    private void Return(SaleReturn row)
    {
        showDocuments(desk.Printable(row));
        Title(SaleRules.Status(row.Status));
        detail.Children.Add(Text(DrugSaleDesk.ReturnDetails(row)));
        if (row.Status == "approved")
            detail.Children.Add(Text("Đã hoàn · " + BillingRules.Method(row.Method) +
                (row.Method == "transfer" ? $" · Mã giao dịch: {row.TransactionCode}" : "")));
        if (row.Status == "pending" && !desk.CanDecide(row))
            detail.Children.Add(Text("Cần quản lý khác người lập đề nghị duyệt.", "ClinicQuiet"));
        if (!desk.CanDecide(row)) return;
        detail.Children.Add(Text("Trả theo thứ tự lô đã cấp. Nếu lô thực nhận khác danh sách trên, phải từ chối. Thuốc trả không nhập lại tồn.", "ClinicQuiet"));
        var reason = Reason("xử lý");
        var method = Method(out var reference);
        Submit("Duyệt trả và hoàn " + row.Amount,
            () => desk.DecideAsync(row, true, reason.Text, method(), reference.Text, scope), "Đã duyệt hoàn");
        Submit("Từ chối trả thuốc", () => desk.DecideAsync(row, false, reason.Text, "", "", scope),
            "Đã từ chối đề nghị");
    }

    private void Disposal(ReturnDisposal[] rows)
    {
        var first = rows[0];
        Title(first.Acknowledged ? "Đã tiêu hủy" : "Chờ thủ kho tiêu hủy");
        detail.Children.Add(Text(DrugSaleDesk.DisposalDetails(rows)));
        if (first.Acknowledged)
            detail.Children.Add(Text($"{first.AcknowledgedBy} · {BillingRules.Time(first.AcknowledgedAt)}\n{first.AcknowledgmentReason}"));
        else if (desk.Keeper)
        {
            detail.Children.Add(Text("Chỉ xác nhận khi đã tiêu hủy đủ các lô trên. Tồn khả dụng không thay đổi."));
            var reason = Reason("tiêu hủy");
            Submit("Xác nhận đã tiêu hủy", () => desk.DisposeReturnAsync(rows, reason.Text, scope),
                "Đã xác nhận tiêu hủy thuốc của phiếu hoàn");
        }
    }
}
