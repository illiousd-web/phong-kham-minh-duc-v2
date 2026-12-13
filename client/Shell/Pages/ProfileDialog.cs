using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

// An in-memory form bound to one identity and one server version. No timer, retry or implicit write.
internal sealed class ProfileDialog
{
    private readonly ContentDialog dialog;
    private readonly CancellationToken scope;
    private readonly ScrollViewer scroll;
    private readonly StackPanel fields = new() { Spacing = 10 };
    private readonly InfoBar status = new() { IsClosable = false, Severity = InfoBarSeverity.Error };
    private readonly Dictionary<string, Control> inputs = [];
    private readonly Button submit = new() { IsEnabled = false };
    private bool busy;
    private bool stale;

    private ProfileDialog(string title, string action, XamlRoot root, CancellationToken scope)
    {
        this.scope = scope;
        var panel = new StackPanel { Spacing = 10 };
        scroll = new ScrollViewer { Content = fields, MaxHeight = 340, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
        panel.Children.Add(status);
        panel.Children.Add(scroll);
        submit.Content = action;
        PrescriptionWarningDialog.SuppressEnter(submit);
        panel.Children.Add(submit);
        dialog = new ContentDialog
        {
            Title = title, XamlRoot = root, Content = panel,
            CloseButtonText = "Quay lại", DefaultButton = ContentDialogButton.Close
        };
        // Enter may never invoke Save, including when a text input has focus.
        PrescriptionWarningDialog.SuppressEnter(dialog);
        dialog.Opened += (_, _) => submit.IsEnabled = true;
        dialog.Closing += (_, args) => args.Cancel = busy && !scope.IsCancellationRequested;
        AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);
    }

    private static TextBlock Label(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };
    private static string? Read(TextBox box) => string.IsNullOrWhiteSpace(box.Text) ? null : box.Text.Trim();

    private TextBox Text(string key, string header, string? value = null)
    {
        var box = new TextBox { Header = header, Text = value ?? "",
            IsSpellCheckEnabled = false, IsTextPredictionEnabled = false };
        inputs.Add(key, box);
        fields.Children.Add(box);
        return box;
    }

    private ComboBox Choice(string key, string title, string? previous, params (string? Code, string Label)[] choices)
    {
        var box = new ComboBox { Header = title, HorizontalAlignment = HorizontalAlignment.Stretch };
        foreach (var (code, label) in choices)
        {
            var item = new ComboBoxItem { Content = label, Tag = code };
            box.Items.Add(item);
            if (code == previous) box.SelectedItem = item;
        }
        inputs.Add(key, box);
        fields.Children.Add(box);
        return box;
    }

    private static string? Value(ComboBox box) => (box.SelectedItem as ComboBoxItem)?.Tag as string;

    private async Task RunAsync(Func<Task<bool>> work, bool writing = false)
    {
        if (busy || scope.IsCancellationRequested) return;
        busy = true;
        status.IsOpen = scroll.IsEnabled = submit.IsEnabled = false;
        foreach (var input in inputs.Values)
        {
            AutomationProperties.SetIsDataValidForForm(input, true);
            AutomationProperties.SetHelpText(input, "");
        }
        var close = false;
        string? field = null;
        try { close = await work(); }
        catch (Exception error) when (PageErrors.Expected(error))
        {
            if (scope.IsCancellationRequested) return;
            field = (error as ClinicProblem)?.Problem?.Field;
            var uncertain = writing && error is not (ArgumentException or ClinicProblem { Status: < 500 });
            stale |= uncertain || error is ClinicProblem { Status: 409 };
            status.Message = error switch
            {
                ClinicProblem { Status: 409 } => "Hồ sơ đã thay đổi. Quay lại rồi mở bản mới để đối chiếu.",
                ClinicProblem { Status: 422 } e => e.Problem?.Message ?? "Kiểm tra lại trường đã nhập.",
                ArgumentException => "Chưa có thay đổi hợp lệ để gửi.",
                _ when uncertain => "Chưa xác nhận đã lưu. Mở lại Hồ sơ hành chính để kiểm tra, không tạo lại bệnh nhân.",
                _ => PageErrors.Text(error)
            };
            status.IsOpen = true;
        }
        finally
        {
            busy = false;
            if (!scope.IsCancellationRequested)
            {
                scroll.IsEnabled = true;
                submit.IsEnabled = !stale;
            }
        }
        if (scope.IsCancellationRequested) return;
        if (close) dialog.Hide();
        else if (field is not null && inputs.TryGetValue(field, out var target))
        {
            AutomationProperties.SetIsDataValidForForm(target, false);
            AutomationProperties.SetHelpText(target, status.Message);
            target.Focus(FocusState.Programmatic);
            target.StartBringIntoView();
        }
    }

    private async Task ShowAsync(DialogGate gate)
    {
        try { await gate.ShowAsync(dialog); }
        finally
        {
            foreach (var input in inputs.Values.OfType<TextBox>())
            {
                input.Text = "";
                input.ClearUndoRedoHistory();
            }
        }
    }

    // Do not fill old completed forms with current patient data.
    public static async Task ReadOnlyAsync(ExamEditor editor, DialogGate gate, XamlRoot root, CancellationToken ct)
    {
        using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(ct);
        var cancel = lifetime.Token;
        var content = Label("Đang lấy hồ sơ hành chính…");
        AutomationProperties.SetLiveSetting(content, AutomationLiveSetting.Polite);
        var view = new ContentDialog
        {
            Title = $"Hành chính · {editor.Patient.Code} · Chỉ xem", XamlRoot = root,
            CloseButtonText = "Đóng", DefaultButton = ContentDialogButton.Close,
            Content = new ScrollViewer { Content = content, MaxHeight = 360 }
        };
        view.Opened += async (_, _) =>
        {
            try
            {
                var profile = await editor.AdministrativeAsync(cancel);
                if (cancel.IsCancellationRequested) return;
                if (profile is null)
                {
                    content.Text = "Phiếu đã chốt không có bản chụp hành chính. Không lấy thông tin hiện tại thay thế.";
                    return;
                }
                var address = string.Join(", ", new[] { profile.AddressDetail, profile.Commune, profile.Province }
                    .Where(value => !string.IsNullOrWhiteSpace(value)));
                content.Text = string.Join(Environment.NewLine,
                    editor.Completed ? "Bản chụp lúc hoàn tất phiếu." : "Dữ liệu hiện tại, chỉ xem.",
                    $"Giới tính: {profile.Sex ?? "—"}",
                    $"Dân tộc: {profile.Ethnicity ?? "—"}", $"Nghề nghiệp: {profile.Occupation ?? "—"}",
                    $"Địa chỉ: {(address.Length == 0 ? "—" : address)}",
                    $"Mã tỉnh: {profile.ProvinceCode ?? "—"} · Mã xã: {profile.CommuneCode ?? "—"}",
                    $"Liên hệ khẩn: {profile.EmergencyName ?? "—"} · {profile.EmergencyRelationship ?? "—"}",
                    $"Điện thoại liên hệ: {profile.EmergencyPhone ?? "—"}");
            }
            catch (Exception error) when (PageErrors.Expected(error))
            {
                if (!cancel.IsCancellationRequested) content.Text = PageErrors.Text(error);
            }
        };
        try { await gate.ShowAsync(view); }
        finally { lifetime.Cancel(); content.Text = ""; }
    }

    public static async Task<AdministrativeSave?> PatientAsync(ClinicApi api, DialogGate gate, FrameworkElement owner,
        Patient patient, CancellationToken ct)
    {
        var before = await api.AdministrativeAsync(patient.Id, ct);
        if (ct.IsCancellationRequested || owner.XamlRoot is not XamlRoot root || !owner.IsLoaded) return null;
        var form = new ProfileDialog("Hồ sơ hành chính", "Lưu thay đổi", root, ct);
        form.fields.Children.Add(Label($"{patient.Code} · {patient.FullName} · Bản {before.Version}"));
        var sex = form.Choice("sex", "Giới tính", before.Sex, (null, "Chưa khai"),
            ("Nam", "Nam"), ("Nữ", "Nữ"), ("Khác", "Khác"), ("Không rõ", "Không rõ"));
        var ethnicity = form.Lookup(api, "ethnicity", "Dân tộc", before.EthnicityCode, before.Ethnicity);
        var occupation = form.Lookup(api, "occupation", "Nghề nghiệp", before.OccupationCode, before.Occupation);
        var province = form.Lookup(api, "province", "Tỉnh / thành", before.ProvinceCode, before.Province);
        var commune = form.Lookup(api, "commune", "Xã / phường", before.CommuneCode, before.Commune, province);
        province.Changed = commune.Reset;
        var detail = form.Text("address_detail", "Số nhà, thôn / tổ hoặc địa chỉ cũ", before.AddressDetail);
        var emergencyName = form.Text("emergency_name", "Họ tên người liên hệ khẩn", before.EmergencyName);
        var relationship = form.Text("emergency_relationship", "Quan hệ với bệnh nhân", before.EmergencyRelationship);
        var emergencyPhone = form.Text("emergency_phone", "Điện thoại liên hệ khẩn", before.EmergencyPhone);

        AdministrativeSave? saved = null;
        form.submit.Click += async (_, _) => await form.RunAsync(async () =>
        {
            var next = before with
            {
                Sex = Value(sex), EmergencyName = Read(emergencyName),
                EmergencyRelationship = Read(relationship), EmergencyPhone = Read(emergencyPhone),
                EthnicityCode = ethnicity.Code, OccupationCode = occupation.Code,
                ProvinceCode = province.Code, CommuneCode = commune.Code, AddressDetail = Read(detail)
            };
            saved = await api.SaveAdministrativeAsync(before, next, ct);
            return true;
        }, writing: true);
        await form.ShowAsync(gate);
        return saved;
    }

    private sealed class Pick
    {
        internal string? Code;
        internal Action? Changed;
        internal Action Reset = null!;
    }

    private Pick Lookup(ClinicApi api, string kind, string title, string? code, string? name,
        Pick? parent = null)
    {
        var query = Text(kind + "_code", title);
        query.PlaceholderText = "Tìm theo tên không dấu hoặc mã";
        var chosen = Label("");
        var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 6 };
        var find = new Button { Content = "Tìm" };
        var clear = new Button { Content = "Bỏ chọn" };
        var more = new Button { Content = "Trang tiếp", Visibility = Visibility.Collapsed };
        var rows = new ListView { MaxHeight = 155, Visibility = Visibility.Collapsed };
        AutomationProperties.SetName(rows, "Kết quả: " + title);
        var result = Label("");
        actions.Children.Add(find);
        actions.Children.Add(more);
        actions.Children.Add(clear);
        fields.Children.Add(actions);
        fields.Children.Add(chosen);
        fields.Children.Add(result);
        fields.Children.Add(rows);
        var pick = new Pick();
        pick.Reset = () => Choose(null, null);
        int offset = 0;
        void ClearRows()
        {
            result.Text = "";
            more.Visibility = rows.Visibility = Visibility.Collapsed;
            rows.Items.Clear();
        }
        void Choose(string? key, string? label)
        {
            var changed = pick.Code != key;
            pick.Code = key;
            query.Text = "";
            ClearRows();
            query.IsEnabled = find.IsEnabled = parent is null || parent.Code is not null;
            clear.IsEnabled = key is not null;
            chosen.Text = key is null ? (find.IsEnabled ? "Chưa chọn" : "Chọn tỉnh / thành trước.")
                : $"{label} · Mã {key}";
            if (changed) pick.Changed?.Invoke();
        }
        Choose(code, name);
        Task Fetch(int start) => RunAsync(async () =>
        {
            ClearRows();
            var data = await api.CatalogAsync(kind, parent?.Code, query.Text, start, false, scope);
            offset = start + data.Items.Length;
            more.Visibility = offset < data.Total ? Visibility.Visible : Visibility.Collapsed;
            rows.Visibility = data.Items.Length > 0 ? Visibility.Visible : Visibility.Collapsed;
            result.Text = data.Items.Length == 0 ? "Không tìm thấy mã đang dùng." : "Chọn một dòng để thay đổi.";
            foreach (var item in data.Items)
                rows.Items.Add(new ListViewItem { Tag = item,
                    Content = Label($"{item.Code} · {item.Name}" + (string.IsNullOrEmpty(item.Aliases) ? "" : $" ({item.Aliases})")) });
            return false;
        });
        query.TextChanged += (_, _) => ClearRows();
        rows.SelectionChanged += (_, _) =>
        {
            if (rows.SelectedItem is ListViewItem { Tag: CatalogItem item }) Choose(item.Code, item.Name);
        };
        clear.Click += (_, _) => pick.Reset();
        find.Click += async (_, _) => await Fetch(0);
        more.Click += async (_, _) => await Fetch(offset);
        return pick;
    }
}
