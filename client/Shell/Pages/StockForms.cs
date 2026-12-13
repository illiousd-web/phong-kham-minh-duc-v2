using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

internal sealed partial class StockPage
{
    private void Receive(StockDrug item)
    {
        ResetDetail();
        detail.Children.Add(Title($"Nhập kho · {item.Name} ({item.DrugCode})"));
        var unit = Input("Đơn vị nhỏ nhất", item.Unit ?? "");
        unit.IsReadOnly = item.Unit is not null;
        if (item.Unit is null) detail.Children.Add(Label("Lần nhập đầu: đối chiếu đơn vị nhỏ nhất trên nhãn. Sau khi nhập, đơn vị này sẽ cố định cho mã thuốc."));
        var lot = Input("Số lô");
        detail.Children.Add(Pair(Field("unit", unit), Field("lot_number", lot)));
        var expiry = Input("Hạn dùng");
        var received = Input("Ngày nhập");
        expiry.PlaceholderText = received.PlaceholderText = "dd/MM/yyyy";
        detail.Children.Add(Pair(Field("expires_on", expiry), Field("received_on", received)));
        detail.Children.Add(Label("Nhập lẻ: dùng cùng tên đơn vị và hệ số 1. Nhập hộp/vỉ: khai rõ số đơn vị nhỏ nhất trong mỗi gói.", "ClinicQuiet"));
        var pack = Input("Quy cách (hộp, vỉ, viên…)", item.Unit ?? "");
        var count = Input("Số gói / số lẻ");
        var factor = Input("Đơn vị nhỏ nhất / gói", "1");
        detail.Children.Add(Field("pack_unit", pack));
        detail.Children.Add(Pair(Field("pack_count", count), Field("units_per_pack", factor)));
        var total = Label("");
        void Estimate()
        {
            try
            {
                var n = StockRules.Units(StockRules.Count(count.Text), StockRules.Count(factor.Text));
                total.Text = $"Số lượng quy đổi: {n} {unit.Text}";
            }
            catch (StockError) { total.Text = ""; }
        }
        unit.TextChanged += (_, _) => Estimate();
        count.TextChanged += (_, _) => Estimate();
        factor.TextChanged += (_, _) => Estimate();
        detail.Children.Add(total);
        var document = Input("Số chứng từ nhập");
        var source = Input("Nguồn nhập");
        detail.Children.Add(Pair(Field("document", document), Field("source", source)));
        detail.Children.Add(Submit("Kiểm tra nhập kho", () =>
            desk.ReceiveAsync(item, new StockReceipt(item.DrugCode, item.CatalogRevision, unit.Text, lot.Text,
                StockRules.Date(expiry.Text, "expires_on"), StockRules.Date(received.Text, "received_on"),
                pack.Text, StockRules.Count(count.Text, "pack_count"), StockRules.Count(factor.Text, "units_per_pack"),
                document.Text, source.Text), scope)));
    }

    private void Issue(StockDrug item)
    {
        ResetDetail();
        detail.Children.Add(Title($"Xuất / cấp phát · {item.Name} ({item.DrugCode})"));
        detail.Children.Add(Label($"Khả dụng: {item.Available} {item.Unit}. Máy chủ chọn lô gần hết hạn nhất trước. " +
            "Khi trùng hạn, ưu tiên lô nhập trước. Kiểm tra từng lô trước khi xác nhận."));
        var count = Input($"Số lượng ({item.Unit})");
        var document = Input("Số chứng từ xuất");
        detail.Children.Add(Field("quantity", count));
        detail.Children.Add(Field("document", document));
        detail.Children.Add(Submit("Xem phân bổ FEFO", () =>
            desk.IssueAsync(item, StockRules.Count(count.Text), document.Text, scope)));
    }

    private void Request(StockLot lot, string kind, StockEntry? original = null)
    {
        ResetDetail();
        detail.Children.Add(Title("Đề nghị · " + StockRules.Kind(kind)));
        detail.Children.Add(Label($"{lot.Label}\n{lot.Expiry} · Tồn lô: {lot.Balance} {lot.Unit}"));
        var quantity = Input((kind == "dispose" ? "Số lượng hủy" : "Tồn thực đếm, không phải chênh lệch") + $" ({lot.Unit})");
        if (original is not null)
            detail.Children.Add(Label($"Dòng gốc #{original.Id} · {original.Document} · {original.Delta:+0;-0;0} {lot.Unit}"));
        else detail.Children.Add(Field("quantity", quantity));
        var document = Input("Số chứng từ mới");
        var reason = Input("Lý do (bắt buộc, không ghi thông tin người bệnh)");
        detail.Children.Add(Field("document", document));
        detail.Children.Add(Field("reason", reason));
        detail.Children.Add(Submit("Kiểm tra đề nghị", () =>
            desk.RequestAsync(lot, kind, original is null ? StockRules.Count(quantity.Text, "quantity", kind == "adjust") : null,
                original, document.Text, reason.Text, scope)));
    }

    private StackPanel Field(string key, Control input)
    {
        var box = new StackPanel { Spacing = 3 };
        var error = Label("", "ExamError");
        error.Visibility = Visibility.Collapsed;
        AutomationProperties.SetLiveSetting(error, AutomationLiveSetting.Assertive);
        fields[key] = (input, error);
        box.Children.Add(input);
        box.Children.Add(error);
        return box;
    }

    private Button Click(string label, Func<Task> work)
    {
        var button = new Button { Content = label };
        button.Click += async (_, _) => await RunAsync(work);
        return button;
    }

    private Button Select(string label, Action show) => Click(label, () => { show(); return Task.CompletedTask; });

    private Button Row(string left, string right, Func<Task> work)
    {
        var button = Click("", work);
        var row = new Grid { ColumnSpacing = 6 };
        row.ColumnDefinitions.Add(new ColumnDefinition());
        row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        row.Children.Add(new TextBlock { Text = left, TextTrimming = TextTrimming.CharacterEllipsis });
        var count = Label(right);
        Grid.SetColumn(count, 1);
        row.Children.Add(count);
        button.Height = (double)Application.Current.Resources["QueueRowHeight"];
        button.HorizontalAlignment = button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
        button.Content = row;
        AutomationProperties.SetName(button, left + " · " + right);
        return button;
    }

    private static Grid Pair(FrameworkElement left, FrameworkElement right)
    {
        var pair = new Grid { ColumnSpacing = 8 };
        pair.ColumnDefinitions.Add(new ColumnDefinition());
        pair.ColumnDefinitions.Add(new ColumnDefinition());
        pair.Children.Add(left);
        Grid.SetColumn(right, 1);
        pair.Children.Add(right);
        return pair;
    }

    private static Brush Paint(string name) => (Brush)Application.Current.Resources[name];
    private static TextBlock Label(string text, string ink = "ClinicInk") =>
        new() { Text = text, TextWrapping = TextWrapping.Wrap, Foreground = Paint(ink) };
    private static TextBlock Title(string text) =>
        new() { Text = text, TextWrapping = TextWrapping.Wrap, Style = (Style)Application.Current.Resources["ExamSectionTitle"] };
    private static Border Card(UIElement content) =>
        new() { Child = content, Style = (Style)Application.Current.Resources["ExamCard"] };
    private static ScrollViewer Scroll(UIElement content) =>
        new() { Content = content, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
    private static StackPanel Horizontal() => new() { Orientation = Orientation.Horizontal, Spacing = 8 };
    private static TextBox Input(string header, string value = "") =>
        new() { Header = header, Text = value, IsSpellCheckEnabled = false, IsTextPredictionEnabled = false };
}
