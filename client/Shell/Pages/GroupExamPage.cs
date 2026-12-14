using System.IO;
using System.Net.Http;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

// Always navigate through an explicit company, contract, batch or member row.
// Search never selects a person or a payment, even with exactly one match.
internal sealed partial class GroupExamPage : UserControl, IDisposable
{
    private readonly Window window;
    private readonly GroupExamDesk desk;
    private readonly Action<IReadOnlyList<PrintChoice>> documents;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly ProgressRing progress = new() { Width = 22, Height = 22, IsActive = false };
    private readonly InfoBar notice = new() { IsClosable = false };
    private readonly StackPanel left = new() { Spacing = 9 }, right = new() { Spacing = 9 };
    private readonly ScrollViewer list, detail;
    private readonly Dictionary<string, (Control Input, TextBlock Message)> fields = [];
    private Func<Task> refresh = () => Task.CompletedTask;
    public bool IsWorking { get; private set; }

    internal GroupExamPage(Window window, ClinicApi api, DialogGate dialogs, CancellationToken workspace,
        Action<IReadOnlyList<PrintChoice>> documents)
    {
        this.window = window;
        this.documents = documents;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        desk = new GroupExamDesk(api, (title, message, action) =>
            AccountConfirmation.ShowAsync(dialogs, XamlRoot, title, message, action, scope));
        var body = new Grid { RowSpacing = 8 };
        body.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        body.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        body.RowDefinitions.Add(new RowDefinition());
        var nav = Row();
        nav.Children.Add(Link("Doanh nghiệp", Companies));
        if (desk.Operations) nav.Children.Add(Link("Gói khám", () => Packages(null)));
        nav.Children.Add(Link("Hợp đồng", () => Contracts(null)));
        nav.Children.Add(Link("Đợt khám", () => Batches(null)));
        nav.Children.Add(Link("Tải lại", () => refresh()));
        nav.Children.Add(progress);
        body.Children.Add(nav);
        Grid.SetRow(notice, 1);
        AutomationProperties.SetLiveSetting(notice, AutomationLiveSetting.Polite);
        body.Children.Add(notice);
        var columns = new Grid { ColumnSpacing = 12 };
        list = Pane(columns, left, 2);
        detail = Pane(columns, right, 3);
        Grid.SetRow(columns, 2);
        body.Children.Add(columns);
        Content = body;
        Loaded += Start;
    }

    private async void Start(object sender, RoutedEventArgs args)
    {
        Loaded -= Start;
        await RunAsync(Companies);
    }

    private static ScrollViewer Pane(Grid columns, StackPanel panel, int weight)
    {
        var scroll = new ScrollViewer { Content = panel, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
        var card = new Border { Style = (Style)Application.Current.Resources["ExamCard"], Child = scroll };
        Grid.SetColumn(card, columns.ColumnDefinitions.Count);
        columns.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(weight, GridUnitType.Star) });
        columns.Children.Add(card);
        return scroll;
    }

    private static StackPanel Row() => new() { Orientation = Orientation.Horizontal, Spacing = 8 };
    private static TextBlock Text(string message, bool quiet = false)
    {
        var value = new TextBlock { Text = message, TextWrapping = TextWrapping.Wrap };
        if (quiet) value.Foreground = (Brush)Application.Current.Resources["ClinicQuiet"];
        return value;
    }

    private Button Link(string label, Func<Task> work, bool sensitive = false)
    {
        var button = new Button
        {
            Content = Text(label), HorizontalAlignment = HorizontalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Bottom
        };
        if (sensitive) PrescriptionWarningDialog.SuppressEnter(button);
        button.Click += async (_, _) => await RunAsync(work);
        return button;
    }

    private void Edit(string title)
    {
        documents([]);
        desk.Clear();
        fields.Clear();
        right.Children.Clear();
        detail.ChangeView(null, 0, null, true);
        right.Children.Add(Text(title));
    }

    private TextBox Field(string key, string label, string? value = null)
    {
        var box = AppointmentPage.Input(label, value ?? "");
        var error = Text("");
        error.Visibility = Visibility.Collapsed;
        fields[key] = (box, error);
        right.Children.Add(box);
        right.Children.Add(error);
        return box;
    }

    private void Notify(string message, InfoBarSeverity severity)
    {
        notice.Severity = severity;
        notice.Message = message;
        notice.IsOpen = true;
    }

    private async Task RunAsync(Func<Task> work)
    {
        if (IsWorking || scope.IsCancellationRequested) return;
        IsWorking = true;
        progress.IsActive = true;
        IsEnabled = false;
        notice.IsOpen = false;
        foreach (var pair in fields.Values)
        {
            AutomationProperties.SetIsDataValidForForm(pair.Input, true);
            pair.Message.Visibility = Visibility.Collapsed;
        }
        try { await work(); }
        catch (Exception error)
        {
            if (scope.IsCancellationRequested) return;
            if (error is ClinicProblem { Problem.Errors: { Length: > 0 } errors })
            {
                Edit("Danh sách không còn hợp lệ. Không ghi dữ liệu.");
                RosterErrors(errors);
            }
            var message = error switch
            {
                GroupError e => e.Message,
                BillingError e => e.Message,
                OverflowException => "Tổng tiền vượt giới hạn. Kiểm tra số lượng và đơn giá.",
                ClinicProblem p => GroupError.MessageFor(p),
                UnauthorizedAccessException or IOException or System.Runtime.InteropServices.COMException =>
                    "Không đọc được tệp. Kiểm tra lại định dạng, dung lượng và quyền truy cập.",
                _ => PageErrors.Text(error)
            };
            var field = (error as GroupError)?.Field ?? (error as ClinicProblem)?.Problem?.Field;
            if (field is not null && fields.TryGetValue(field, out var pair))
            {
                pair.Message.Text = message;
                pair.Message.Visibility = Visibility.Visible;
                AutomationProperties.SetIsDataValidForForm(pair.Input, false);
                pair.Message.StartBringIntoView();
            }
            if (error is ClinicProblem { Status: 401 or 403 })
            {
                left.Children.Clear();
                Edit("Quyền đã thay đổi. Hãy đăng nhập lại.");
            }
            Notify(message, InfoBarSeverity.Error);
        }
        finally { progress.IsActive = false; IsWorking = false; IsEnabled = true; }
    }

    private void Submit(string label, Func<Task<GroupResult?>> send, Func<Task>? reload = null)
    {
        right.Children.Add(Link(label, async () =>
        {
            GroupResult? saved;
            try { saved = await send(); }
            catch (Exception e) when (e is HttpRequestException or OperationCanceledException or
                System.Text.Json.JsonException or ClinicProblem { Status: >= 500 })
            {
                Edit("Chưa xác định kết quả. Tải lại và đối chiếu trước khi lập yêu cầu mới.");
                Notify("Không gửi lại yêu cầu vừa rồi. Hãy kiểm tra trên máy chủ.", InfoBarSeverity.Warning);
                return;
            }
            if (saved is null || scope.IsCancellationRequested) return;
            var message = saved switch
            {
                { Count: long count } => $"Đã nhập {count} thành viên.",
                { VisitId: long visit } => $"Đã tiếp nhận · Lượt khám #{visit}.",
                { PatientCode: string code } => $"Đã gắn hồ sơ {code}. Chọn Tiếp nhận để tạo lượt khám.",
                { Remaining: Money remaining } => $"Đã ghi phiếu #{saved.Id} · Còn phải thu {remaining}.",
                _ => $"Đã lưu thành công · #{saved.Id}."
            };
            Edit(message);
            try
            {
                await (reload ?? refresh)();
                Notify(message, InfoBarSeverity.Success);
            }
            catch (Exception)
            {
                Edit(message);
                Notify(message + " Chưa tải lại được. Không gửi lại.", InfoBarSeverity.Warning);
            }
        }, true));
    }

    private async Task Browse<T>(string title, GroupScope path, Func<T, string> label, Func<T, Task> select,
        string[] states, bool dates = false, string? addLabel = null, Func<Task>? add = null)
    {
        left.Children.Clear();
        list.ChangeView(null, 0, null, true);
        left.Children.Add(Text(title));
        if (addLabel is not null && add is not null) left.Children.Add(Link(addLabel, add));
        var search = AppointmentPage.Input("Tìm kiếm");
        var status = new ComboBox { Header = "Trạng thái", HorizontalAlignment = HorizontalAlignment.Stretch };
        status.Items.Add("Tất cả");
        foreach (var state in states) status.Items.Add(GroupRules.Status(state));
        status.SelectedIndex = 0;
        var from = AppointmentPage.Input("Từ ngày (dd/MM/yyyy)");
        var to = AppointmentPage.Input("Đến ngày (dd/MM/yyyy)");
        left.Children.Add(search);
        if (states.Length > 0) left.Children.Add(status);
        if (dates) { left.Children.Add(from); left.Children.Add(to); }
        var results = new StackPanel { Spacing = 6 };
        void Invalidate()
        {
            results.Children.Clear();
            Edit("Chọn Tìm để tải danh sách theo bộ lọc.");
        }
        async Task Load(long offset)
        {
            refresh = () => Load(0);
            Invalidate();
            var filter = new GroupFilter(search.Text,
                status.SelectedIndex > 0 ? states[status.SelectedIndex - 1] : null, from.Text, to.Text);
            Edit("Chọn Tìm để tải lại nếu danh sách chưa hiện.");
            var page = await desk.SearchAsync<T>(path, filter, offset, scope);
            if (scope.IsCancellationRequested) return;
            Edit(page.Items.Length == 0 ? "Không tìm thấy dữ liệu. Kiểm tra lại bộ lọc." :
                "Chọn một dòng để xem chi tiết và thực hiện thao tác.");
            var pager = Row();
            if (offset > 0) pager.Children.Add(Link("Trước", () => Load(offset - 25)));
            if (page.Next is long next) pager.Children.Add(Link("Trang sau", () => Load(next)));
            results.Children.Add(pager);
            results.Children.Add(Text($"Trang {offset / 25 + 1} · {page.Items.Length} kết quả", true));
            foreach (var item in page.Items)
                results.Children.Add(Link(label(item), () => select(item)));
        }
        search.TextChanged += (_, _) => Invalidate();
        from.TextChanged += (_, _) => Invalidate();
        to.TextChanged += (_, _) => Invalidate();
        status.SelectionChanged += (_, _) => Invalidate();
        left.Children.Add(Link("Tìm", () => Load(0)));
        left.Children.Add(results);
        await Load(0);
    }

    private Task Companies() => Browse<GroupCompany>("Doanh nghiệp", new(),
        c => $"{c.Code} · {c.Name}\n{c.TaxCode} · {(c.Active ? "Đang dùng" : "Ngừng dùng")}",
        Company, ["active", "inactive"], addLabel: desk.Operations ? "+ Doanh nghiệp" : null, add: () => Company(null));

    private Task Company(GroupCompany? row)
    {
        Edit(row is null ? "Doanh nghiệp mới" : $"{row.Code} · {row.Name}");
        if (row is not null)
        {
            right.Children.Add(Link("Hợp đồng doanh nghiệp", () => Contracts(row)));
            if (desk.Operations && row.Active)
                right.Children.Add(Link("+ Hợp đồng · Chọn gói khám", () => Packages(row)));
            if (desk.Finance) right.Children.Add(Link("Đối soát doanh nghiệp", () =>
                Balance(new(CompanyId: row.Id), row.Name)));
        }
        if (!desk.Operations) return Task.CompletedTask;
        var code = Field("code", "Mã doanh nghiệp *", row?.Code);
        var name = Field("name", "Tên doanh nghiệp *", row?.Name);
        var tax = Field("tax_code", "Mã số thuế (10 hoặc 13 số)", row?.TaxCode);
        var address = Field("address", "Địa chỉ", row?.Address);
        var contact = Field("contact", "Người liên hệ", row?.Contact);
        var phone = Field("phone", "Điện thoại", row?.Phone);
        var email = Field("email", "Thư điện tử", row?.Email);
        var active = Active(row?.Active);
        Submit("Lưu doanh nghiệp", () => desk.CompanyAsync(new GroupCompany(row?.Id ?? 0, row?.Version ?? 0,
            code.Text, name.Text, active.IsChecked == true, tax.Text, address.Text, contact.Text, phone.Text, email.Text), scope));
        return Task.CompletedTask;
    }

    private CheckBox Active(bool? initial)
    {
        var box = new CheckBox { IsChecked = initial ?? true, Content = "Đang sử dụng" };
        right.Children.Add(box);
        return box;
    }

    private Task Packages(GroupCompany? forCompany) => Browse<GroupPackage>(
        forCompany is null ? "Gói khám" : $"Chọn gói để ký · {forCompany.Name}", new(),
        p => $"{p.Code} · {p.Name} · v{p.Version}\n{p.Amount}/người" + (p.Active ? "" : " · Ngừng dùng"),
        p => forCompany is null ? Package(p) : NewContract(forCompany, p), ["active", "inactive"],
        addLabel: forCompany is null ? "+ Gói khám" : null, add: () => Package(null));

    private Task Package(GroupPackage? row)
    {
        Edit(row is null ? "Gói mới" : $"Sửa gói · {row.Name} · phiên bản {row.Version}");
        var code = Field("code", "Mã gói *", row?.Code);
        var name = Field("name", "Tên gói *", row?.Name);
        var active = Active(row?.Active);
        right.Children.Add(Text("Dịch vụ · Đơn giá bằng đồng nguyên, mỗi mã một dòng."));
        var lines = new StackPanel { Spacing = 10 };
        var entries = new List<(TextBox Code, TextBox Name, TextBox Price)>();
        void Add(ServicePrice? existing)
        {
            if (entries.Count >= 100) throw new GroupError("Gói có tối đa 100 dịch vụ.");
            var item = (Code: AppointmentPage.Input("Mã", existing?.Code ?? ""),
                Name: AppointmentPage.Input("Tên dịch vụ", existing?.Name ?? ""),
                Price: AppointmentPage.Input("Đơn giá", existing?.Price.Dong.ToString() ?? ""));
            entries.Add(item);
            var grid = new Grid { ColumnSpacing = 4 };
            foreach (var box in new[] { item.Code, item.Name, item.Price })
            {
                Grid.SetColumn(box, grid.ColumnDefinitions.Count);
                grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(box == item.Name ? 2 : 1, GridUnitType.Star) });
                grid.Children.Add(box);
            }
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var remove = Link("Bỏ", () =>
            {
                entries.Remove(item);
                lines.Children.Remove(grid);
                return Task.CompletedTask;
            });
            Grid.SetColumn(remove, 3);
            grid.Children.Add(remove);
            lines.Children.Add(grid);
        }
        if (row is null) Add(null); else foreach (var service in row.Items) Add(service);
        right.Children.Add(lines);
        right.Children.Add(Link("+ Dịch vụ", () => { Add(null); return Task.CompletedTask; }));
        Submit("Lưu gói", () => desk.PackageAsync(row, code.Text, name.Text, active.IsChecked == true,
            entries.Select(x => new ServicePrice(x.Code.Text, x.Name.Text, GroupRules.Amount(x.Price.Text, "items"))).ToArray(), scope));
        return Task.CompletedTask;
    }

    private void Snapshot(IEnumerable<ServicePrice>? items)
    {
        if (items is null) return;
        foreach (var item in items) right.Children.Add(Text($"{item.Code} · {item.Name} · {item.Price}", true));
    }

    private Task NewContract(GroupCompany company, GroupPackage package)
    {
        Edit($"{company.Name} · {package.Name} · v{package.Version} · {package.Amount}/người");
        if (!package.Active) throw new GroupError("Gói đã ngừng dùng. Chọn gói khác.");
        Snapshot(package.Items);
        var number = Field("number", "Số hợp đồng *");
        var signed = Field("signed_on", "Ngày ký (dd/MM/yyyy) *");
        var from = Field("valid_from", "Hiệu lực từ (dd/MM/yyyy) *");
        var to = Field("valid_to", "Đến hết ngày (dd/MM/yyyy) *");
        var value = Field("value", "Giá trị hợp đồng (đồng) *");
        var terms = Field("terms", "Điều khoản thanh toán");
        right.Children.Add(Text("Số phải thu tính theo số người đã tiếp nhận và giá gói chốt tại đây.", true));
        Submit("Lập hợp đồng", () => desk.ContractAsync(company, package, number.Text, signed.Text,
            from.Text, to.Text, value.Text, terms.Text, scope), () => Contracts(company));
        return Task.CompletedTask;
    }

    private Task Contracts(GroupCompany? company) => Browse<GroupContract>(
        company is null ? "Hợp đồng" : $"Hợp đồng · {company.Name}", new(CompanyId: company?.Id),
        c => $"{c.Number} · {c.CompanyName}\n{GroupRules.Status(c.Status)} · {c.PackageName}",
        Contract, ["draft", "active", "closed", "cancelled"], dates: true);

    private Task Contract(GroupContract row)
    {
        Edit($"Hợp đồng {row.Number} · {row.CompanyName} · {GroupRules.Status(row.Status)}");
        right.Children.Add(Text($"Ký {GroupRules.Display(row.SignedOn)} · {GroupRules.Display(row.ValidFrom)} đến {GroupRules.Display(row.ValidTo)}"));
        right.Children.Add(Link("Xem đợt khám", () => Batches(row)));
        if (desk.Finance)
        {
            right.Children.Add(Link("Đối soát hợp đồng", () =>
                Balance(new(ContractId: row.Id), $"{row.CompanyName} · {row.Number}")));
            right.Children.Add(Link("Quyết toán hợp đồng", () => Settlement(row)));
        }
        if (!desk.Operations) return Task.CompletedTask;
        right.Children.Add(Text($"{row.PackageName} · v{row.PackageVersion} · {row.Amount}/người\nGiá trị: {row.Value} · {row.Terms}"));
        Snapshot(row.Items);
        if (row.Status == "draft")
        {
            Submit("Kích hoạt hợp đồng", () => desk.TransitionAsync(row, "active", scope));
            Submit("Hủy hợp đồng", () => desk.TransitionAsync(row, "cancelled", scope));
        }
        if (row.Status == "active")
        {
            var name = Field("name", "Tên đợt khám mới *");
            var day = Field("exam_date", "Ngày khám (dd/MM/yyyy) *");
            Submit("Mở đợt khám", () => desk.BatchAsync(row, name.Text, day.Text, scope), () => Batches(row));
            Submit("Đóng hợp đồng", () => desk.TransitionAsync(row, "closed", scope));
        }
        return Task.CompletedTask;
    }

    public void Dispose()
    {
        lifetime.Cancel();
        lifetime.Dispose();
        desk.Clear();
    }
}
