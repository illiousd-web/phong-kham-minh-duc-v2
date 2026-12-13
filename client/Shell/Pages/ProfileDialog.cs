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

    private async Task RunAsync(Func<Task<bool>> work)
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
            stale |= error is ClinicProblem { Status: 409 };
            status.Message = error switch
            {
                ClinicProblem { Status: 409 } => "Hồ sơ đã thay đổi. Quay lại rồi mở bản mới để đối chiếu.",
                ClinicProblem { Status: 422 } e => e.Problem?.Message ?? "Kiểm tra lại trường đã nhập.",
                ArgumentException => "Chưa có thay đổi hợp lệ để gửi.",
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

    public static async Task<Patient?> FindDocumentAsync(ClinicApi api, DialogGate gate, XamlRoot root, CancellationToken ct)
    {
        var form = new ProfileDialog("Tìm theo giấy tờ", "Tìm đúng số", root, ct);
        var number = form.Text("document_number", "Nhập đủ số định danh hoặc hộ chiếu");
        var results = new ListView { MaxHeight = 205, SelectionMode = ListViewSelectionMode.Single };
        AutomationProperties.SetName(results, "Chọn bệnh nhân có giấy tờ khớp");
        var note = Label("Kết quả chỉ hiện 4 ký tự cuối. Chọn một dòng để mở hồ sơ bệnh nhân.");
        var more = new Button { Content = "Trang tiếp", Visibility = Visibility.Collapsed };
        form.fields.Children.Add(note);
        form.fields.Children.Add(results);
        form.fields.Children.Add(more);
        long? after = null;
        Patient? patient = null;
        void Clear()
        {
            after = null;
            more.Visibility = Visibility.Collapsed;
            results.Items.Clear();
        }
        number.TextChanged += (_, _) => Clear();
        Task Search(long? cursor) => form.RunAsync(async () =>
        {
            Clear();
            var page = await api.SearchDocumentAsync(number.Text, cursor, ct);
            after = page.Next.TryGetInt64Safe();
            more.Visibility = after is null ? Visibility.Collapsed : Visibility.Visible;
            note.Text = page.Items.Length == 0 ? "Không tìm thấy hồ sơ." : "Chọn đúng hồ sơ để tiếp tục.";
            foreach (var row in page.Items)
                results.Items.Add(new ListViewItem { Tag = row, Content = Label(
                    $"{row.Code} · {row.FullName} · {row.BirthDate ?? "—"} · {row.Masked}") });
            return false;
        });
        more.Click += async (_, _) => await Search(after);
        form.submit.Click += async (_, _) => await Search(null);
        results.SelectionChanged += (_, _) =>
        {
            if (form.busy || results.SelectedItem is not ListViewItem { Tag: DocumentMatch row }) return;
            patient = row.Patient;
            form.dialog.Hide();
        };
        await form.ShowAsync(gate);
        return patient;
    }

    // The K7 header may be a frozen snapshot. Read current metadata separately, only on request.
    public static async Task ReadOnlyAsync(ClinicApi api, DialogGate gate, XamlRoot root,
        Patient patient, CancellationToken ct)
    {
        using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(ct);
        var cancel = lifetime.Token;
        var content = Label("Đang lấy hồ sơ hành chính hiện tại…");
        AutomationProperties.SetLiveSetting(content, AutomationLiveSetting.Polite);
        var view = new ContentDialog
        {
            Title = $"Hành chính · {patient.Code} · Chỉ xem", XamlRoot = root,
            CloseButtonText = "Đóng", DefaultButton = ContentDialogButton.Close,
            Content = new ScrollViewer { Content = content, MaxHeight = 360 }
        };
        view.Opened += async (_, _) =>
        {
            try
            {
                var profile = await api.AdministrativeAsync(patient.Id, cancel);
                if (cancel.IsCancellationRequested) return;
                var document = profile.DocumentType switch
                {
                    "passport" => "Hộ chiếu", "identity" => "CCCD / Số định danh",
                    "none" => "Không có", _ => "Chưa khai"
                };
                var address = string.Join(", ", new[] { profile.AddressDetail, profile.Commune, profile.Province }
                    .Where(value => !string.IsNullOrWhiteSpace(value)));
                content.Text = string.Join(Environment.NewLine,
                    "Dữ liệu hiện tại, không thay đổi nội dung phiếu khám.",
                    $"Giới tính: {profile.Sex ?? "—"}", $"Giấy tờ: {document} {profile.DocumentNumber}",
                    $"Dân tộc: {profile.Ethnicity ?? "—"}", $"Nghề nghiệp: {profile.Occupation ?? "—"}",
                    $"Nơi làm việc hoặc học tập: {profile.Workplace ?? "—"}",
                    $"Địa chỉ: {(address.Length == 0 ? "—" : address)}",
                    $"Mã xã TMS: {profile.CommuneCode ?? "—"} · Mã ĐVHC: {profile.OfficialCommuneCode ?? "—"}");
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
            ("Nam", "Nam"), ("Nữ", "Nữ"), ("Khác", "Khác"));
        var type = form.Choice("document_type", "Giấy tờ", before.DocumentType, (null, "Chưa khai"),
            ("identity", "CCCD / Số định danh"), ("passport", "Hộ chiếu"), ("none", "Không có"));
        var number = form.Text("document_number", "Số định danh (12 chữ số) / hộ chiếu (6–40 ký tự)", before.DocumentNumber);
        number.IsEnabled = Value(type) is "identity" or "passport";
        type.SelectionChanged += (_, _) =>
        {
            number.Text = "";
            number.ClearUndoRedoHistory();
            number.IsEnabled = Value(type) is "identity" or "passport";
        };
        var ethnicity = form.Lookup(api, "ethnicity", "Dân tộc", before.EthnicityCode, before.Ethnicity);
        var occupation = form.Lookup(api, "occupation", "Nghề nghiệp", before.OccupationCode,
            before.OccupationCode is null ? null : before.Occupation);
        var free = form.Text("occupation", "Nghề tự nhập khi chưa có mã",
            before.OccupationCode is null ? before.Occupation : null);
        free.IsEnabled = occupation.Code is null;
        occupation.Changed = () => free.IsEnabled = occupation.Code is null;
        var workplace = form.Text("workplace", "Nơi làm việc hoặc học tập", before.Workplace);
        var province = form.Lookup(api, "province", "Tỉnh / thành", before.ProvinceCode, before.Province);
        var commune = form.Lookup(api, "commune", "Xã / phường", before.CommuneCode, before.Commune,
            before.OfficialCommuneCode, province);
        province.Changed = commune.Reset;
        var detail = form.Text("address_detail", "Địa chỉ chi tiết", before.AddressDetail);

        AdministrativeSave? saved = null;
        form.submit.Click += async (_, _) => await form.RunAsync(async () =>
        {
            var next = before with
            {
                Sex = Value(sex), DocumentType = Value(type), DocumentNumber = Read(number),
                EthnicityCode = ethnicity.Code, OccupationCode = occupation.Code,
                Occupation = occupation.Code is null ? Read(free) : null, Workplace = Read(workplace),
                ProvinceCode = province.Code, CommuneCode = commune.Code, AddressDetail = Read(detail)
            };
            saved = await api.SaveAdministrativeAsync(before, next, ct);
            return true;
        });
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
        string? official = null, Pick? parent = null)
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
        pick.Reset = () => Choose(null, null, null);
        int offset = 0;
        void ClearRows()
        {
            result.Text = "";
            more.Visibility = rows.Visibility = Visibility.Collapsed;
            rows.Items.Clear();
        }
        void Choose(string? key, string? label, string? officialCode)
        {
            var changed = pick.Code != key;
            pick.Code = key;
            query.Text = "";
            ClearRows();
            query.IsEnabled = find.IsEnabled = parent is null || parent.Code is not null;
            clear.IsEnabled = key is not null;
            chosen.Text = key is null ? (find.IsEnabled ? "Chưa chọn" : "Chọn tỉnh / thành trước.")
                : $"{label} · {(kind == "commune" ? "TMS " : "")}{key}" +
                    (officialCode is null ? "" : $" · ĐVHC {officialCode}");
            if (changed) pick.Changed?.Invoke();
        }
        Choose(code, name, official);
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
            if (rows.SelectedItem is ListViewItem { Tag: CatalogItem item }) Choose(item.Code, item.Name, item.OfficialCode);
        };
        clear.Click += (_, _) => pick.Reset();
        find.Click += async (_, _) => await Fetch(0);
        more.Click += async (_, _) => await Fetch(offset);
        return pick;
    }

    public static async Task<bool> PractitionerAsync(ClinicApi api, DialogGate gate, XamlRoot root,
        Account account, CancellationToken ct)
    {
        var before = await api.PractitionerAsync(account.Id, ct);
        if (ct.IsCancellationRequested) return false;
        var form = new ProfileDialog("Hồ sơ người hành nghề", "Lưu hồ sơ", root, ct);
        form.fields.Children.Add(Label($"{account.DisplayName} ({account.Username}) · Bản {before.Version}"));
        var name = form.Text("print_name", "Họ tên in", before.PrintName);
        var title = form.Text("professional_title", "Chức danh", before.ProfessionalTitle);
        var license = form.Text("license_number", "Số giấy phép", before.LicenseNumber);
        form.fields.Children.Add(Label("Phạm vi chuyên môn · Không cấp thêm quyền"));
        var boxes = before.AllowedScopes.Select(value => new CheckBox
            { Content = value, IsChecked = before.Scopes.Contains(value) }).ToArray();
        form.inputs.Add("scopes", boxes[0]);
        foreach (var box in boxes) form.fields.Children.Add(box);
        var saved = false;
        form.submit.Click += async (_, _) => await form.RunAsync(async () =>
        {
            var scopes = boxes.Where(x => x.IsChecked == true).Select(x => (string)x.Content).ToArray();
            await api.SavePractitionerAsync(before, Read(name), Read(title), Read(license), scopes, ct);
            return saved = true;
        });
        await form.ShowAsync(gate);
        return saved;
    }
}
