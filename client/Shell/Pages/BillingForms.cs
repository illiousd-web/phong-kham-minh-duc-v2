using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

internal sealed partial class BillingPage
{
    private void RenderPrices(PriceList prices)
    {
        detail.Children.Clear();
        detail.Children.Add(Title(prices.Version == 0 ? "Chưa có bảng giá" : $"Đang áp dụng · Phiên bản {prices.Version}"));
        if (prices.Version > 0)
            detail.Children.Add(Note($"Hiệu lực: {BillingRules.Time(prices.EffectiveAt)} (giờ Việt Nam) · Người tạo #{prices.CreatedBy}"));
        else detail.Children.Add(Note("Quản lý cần công bố bảng giá đầu tiên trước khi lễ tân lập phiếu."));
        if (desk.Manager)
            detail.Children.Add(Click("Tạo phiên bản mới", () => { EditPrices(prices); return Task.CompletedTask; }));
        foreach (var item in prices.Items)
            detail.Children.Add(Label($"{item.Code}   ·   {item.Name}   ·   {item.Price}"));
    }

    private void EditPrices(PriceList prices)
    {
        detail.Children.Clear();
        detail.Children.Add(Title("Phiên bản mới"));
        detail.Children.Add(Note("Áp dụng ngay khi công bố. Không thay đổi dịch vụ hoặc giá của phiếu cũ."));
        detail.Children.Add(Note("Giá cận lâm sàng: nhập CLS_ và 7 chữ số của mã chỉ số đang dùng. Lễ tân chỉ thu theo chỉ định."));
        var rows = new StackPanel { Spacing = 8 };
        var fields = new List<(TextBox Code, TextBox Name, TextBox Price)>();
        void Add(string code, string name, string price)
        {
            if (fields.Count >= 30) { Notice("Tối đa 30 dịch vụ.", true); return; }
            var entry = new Grid { ColumnSpacing = 10 };
            foreach (var weight in new[] { 2, 4, 3, 1 })
                entry.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(weight, GridUnitType.Star) });
            var key = Input("Mã", 24);
            var service = Input("Tên dịch vụ", 80);
            var amount = Input("Đơn giá (đồng)", 25);
            key.Text = code;
            service.Text = name;
            amount.Text = price;
            key.IsReadOnly = service.IsReadOnly = code == "KHAM";
            fields.Add((key, service, amount));
            var remove = new Button { Content = "Bỏ", IsEnabled = code != "KHAM",
                VerticalAlignment = VerticalAlignment.Bottom };
            remove.Click += (_, _) => { rows.Children.Remove(entry); fields.Remove((key, service, amount)); };
            foreach (var input in new FrameworkElement[] { key, service, amount, remove })
            {
                Grid.SetColumn(input, entry.Children.Count);
                entry.Children.Add(input);
            }
            rows.Children.Add(entry);
        }
        if (prices.Items.Length == 0) Add("KHAM", "Khám bệnh", "");
        foreach (var item in prices.Items) Add(item.Code, item.Name, item.Price.ToString()[..^2]);
        detail.Children.Add(rows);
        var actions = Horizontal();
        actions.Children.Add(Click("Thêm dịch vụ", () => { Add("", "", ""); return Task.CompletedTask; }));
        actions.Children.Add(Click("Bỏ thay đổi", () => { RenderPrices(prices); return Task.CompletedTask; }));
        actions.Children.Add(Click("Công bố bảng giá", async () =>
        {
            var items = fields.Select(x => new ServicePrice(x.Code.Text.Trim(), x.Name.Text.Trim(),
                Money.Parse(x.Price.Text))).ToArray();
            BillingRules.ValidatePrices(items);
            var text = string.Join("\n", items.Select(i => $"{i.Code} · {i.Name} · {i.Price}"));
            if (!await Confirm("Công bố bảng giá mới?", "Bảng dưới đây có hiệu lực ngay.\n\n" + text,
                    "Xác nhận công bố")) return;
            var updated = await desk.PublishAsync(prices, items, scope);
            RenderPrices(updated);
            Notice($"Đã công bố. Bảng giá đang áp dụng: v{updated.Version}.");
        }, true));
        detail.Children.Add(actions);
    }

    private void ServiceSelection(Bill bill, PriceList prices)
    {
        if (prices.Version == 0) throw new BillingError("Chưa có bảng giá. Liên hệ quản lý để công bố giá.");
        detail.Children.Clear();
        detail.Children.Add(Title(bill.Label));
        detail.Children.Add(Note($"Chọn dịch vụ · Bảng giá v{prices.Version}. Lưu lựa chọn chưa thu tiền."));
        if (bill.ReceiptId is not null)
            detail.Children.Add(Note("Lập lại phiếu theo bảng giá đang áp dụng. Dịch vụ không còn trong bảng sẽ bị bỏ."));
        var options = new Dictionary<string, CheckBox>();
        var chosen = BillingRules.DefaultSelection(bill, prices);
        var total = Title("");
        string[] Codes() => options.Where(x => x.Value.IsChecked == true).Select(x => x.Key).ToArray();
        void Estimate()
        {
            try { total.Text = "Tạm tính: " + BillingRules.Estimate(prices, Codes()); }
            catch (BillingError error) { total.Text = error.Message; }
        }
        foreach (var item in prices.Items.Where(BillingRules.IsGeneralService))
        {
            var check = new CheckBox { Content = Label($"{item.Name} ({item.Code})   ·   {item.Price}"),
                IsChecked = chosen.Contains(item.Code) };
            options.Add(item.Code, check);
            check.Click += (_, _) => Estimate();
            detail.Children.Add(check);
        }
        Estimate();
        detail.Children.Add(total);
        var actions = Horizontal();
        actions.Children.Add(Click("Quay lại", () => { Display(bill); return Task.CompletedTask; }));
        actions.Children.Add(Click("Lập phiếu thu", async () =>
        {
            var codes = Codes();
            var sum = BillingRules.Estimate(prices, codes);
            var lines = prices.Items.Where(x => codes.Contains(x.Code)).Select(x => $"{x.Name} · {x.Price}");
            if (!await Confirm("Lập phiếu thu?", $"{bill.Label}\nBảng giá v{prices.Version}\n" +
                string.Join("\n", lines) + $"\nTổng: {sum}. Chưa thu tiền.", "Xác nhận lập phiếu")) return;
            await AfterChange(desk.SelectAsync(bill, prices, codes, scope));
        }, true));
        detail.Children.Add(actions);
    }

    private void Payment(Bill bill)
    {
        var payment = MethodChooser(detail, bill.Due is { Dong: > 0 });
        detail.Children.Add(Click("Thu đủ " + bill.Due, async () =>
        {
            var (method, code) = payment();
            var text = $"{bill.Label}\nPhiếu {bill.ReceiptId} · Tổng {bill.Total} · Giảm {bill.Discount}\n" +
                $"Thu đủ: {bill.Due} · {BillingRules.Method(method)}" +
                (code is null ? "" : $"\nMã giao dịch: {code}") +
                "\nKiểm tra đã nhận đủ tiền. Không thể thu lần hai.";
            if (!await Confirm("Xác nhận đã thu tiền?", text, "Xác nhận thu đủ")) return;
            await AfterChange(desk.PayAsync(bill, method, code ?? "", scope));
        }, true));
    }

    private static Func<(string Method, string? Code)> MethodChooser(StackPanel host, bool allowTransfer)
    {
        var method = new ComboBox { Header = "Phương thức", MinWidth = 180 };
        method.Items.Add("Tiền mặt");
        if (allowTransfer) method.Items.Add("Chuyển khoản");
        method.SelectedIndex = 0;
        var code = Input("Mã giao dịch chuyển khoản (bắt buộc)");
        code.Visibility = Visibility.Collapsed;
        method.SelectionChanged += (_, _) =>
        {
            code.Visibility = method.SelectedIndex == 1 ? Visibility.Visible : Visibility.Collapsed;
            code.Text = "";
            code.ClearUndoRedoHistory();
        };
        host.Children.Add(method);
        host.Children.Add(code);
        return () =>
        {
            var value = method.SelectedIndex == 1 ? "transfer" : "cash";
            return (value, BillingRules.Transaction(value, code.Text));
        };
    }

    private void Adjustments(Bill bill)
    {
        var actions = new[] { BillAction.Discount, BillAction.Cancel, BillAction.Refund, BillAction.NoCharge }
            .Where(a => desk.Allows(bill, a)).ToArray();
        if (actions.Length == 0) return;
        detail.Children.Add(Title("Quản lý"));
        var choice = new ComboBox { MinWidth = 200, PlaceholderText = "Chọn thao tác" };
        AutomationProperties.SetName(choice, "Điều chỉnh có ghi nhật ký");
        foreach (var kind in actions)
            choice.Items.Add(new ComboBoxItem { Tag = kind.ToString(), Content = kind switch
            {
                BillAction.Discount => "Duyệt giảm giá",
                BillAction.Cancel => "Hủy phiếu thu",
                BillAction.Refund => "Hoàn tiền",
                _ => "Bỏ về · Không thu"
            } });
        var form = new StackPanel { Spacing = 8 };
        detail.Children.Add(choice);
        detail.Children.Add(form);
        choice.SelectionChanged += (_, _) =>
        {
            form.Children.Clear();
            if (choice.SelectedItem is not ComboBoxItem option ||
                !Enum.TryParse<BillAction>((string)option.Tag, out var action)) return;
            var label = (string)option.Content;
            var explanation = action switch
            {
                BillAction.Discount => "Chỉ giảm một lần. Sau khi duyệt, lễ tân không thể đổi dịch vụ.",
                BillAction.Refund => "Chỉ hoàn một lần, kể cả khi hoàn ít hơn số đã thu.",
                BillAction.Cancel => "Hủy phiếu không phải là hoàn tiền. Không thu lại hoặc hoàn sau khi hủy.",
                _ when bill.Status == "active" => "Đóng lượt chưa hoàn tất, giữ nháp và không thu tiền.",
                _ => "Đóng Không thu. Không thể thu tiền cho lượt này sau khi đóng."
            };
            form.Children.Add(Note(explanation));
            var amount = Input("Số tiền (đồng)", 25);
            var withAmount = action is BillAction.Discount or BillAction.Refund;
            if (withAmount) form.Children.Add(amount);
            var refund = action == BillAction.Refund ? MethodChooser(form, true) : null;
            var reason = Input("Lý do (bắt buộc, không ghi bí mật hoặc nội dung bệnh án)", 500);
            form.Children.Add(reason);
            form.Children.Add(Click(label, async () =>
            {
                var why = BillingRules.Reason(reason.Text);
                var before = bill.Status == "paid" ? bill.Paid : bill.Due;
                Money? value = withAmount ? Money.Parse(amount.Text) : null;
                if (withAmount && (value is not { Dong: > 0 } || before is null || value.Value.Dong > before.Value.Dong))
                    throw new BillingError($"Nhập số tiền lớn hơn 0 đ và không quá {before}.");
                var (method, code) = refund?.Invoke() ?? ("", null);
                var text = bill.Label + (bill.ReceiptId is null ? "" : $"\nPhiếu {bill.ReceiptId}") +
                    $"\n{explanation}\nSố tiền trước điều chỉnh: {before}" +
                    (value is null ? "" : $"\n{label}: {value}") +
                    (refund is null ? "" : "\n" + BillingRules.Method(method)) +
                    (code is null ? "" : $"\nMã giao dịch: {code}") + $"\nLý do: {why}";
                if (!await Confirm(label + "?", text, "Xác nhận · " + label)) return;
                await AfterChange(desk.AdjustAsync(bill, action, why, value, method, code ?? "", scope));
            }, true));
        };
    }
}
