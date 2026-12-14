using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

// Manager-only metadata, separate from the K11 user directory and from all print flows.
internal sealed class PracticePage : UserControl, IDisposable
{
    private readonly ClinicApi api;
    private readonly DialogGate dialogs;
    private readonly bool practitioners;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly InfoBar notice = new() { IsClosable = false };
    private readonly ComboBox doctors = new() { Header = "Tài khoản bác sĩ", MinWidth = 270 };
    private readonly StackPanel form = new() { Spacing = 9 };
    private readonly Dictionary<string, TextBox> inputs = [];
    private readonly Button save = new() { Content = "Kiểm tra và lưu" };
    private ClinicProfile? clinic;
    private PractitionerProfile? profile;
    private string target = "";
    public bool IsWorking { get; private set; }

    public PracticePage(ClinicApi api, DialogGate dialogs, bool practitioners, CancellationToken workspace)
    {
        this.api = api;
        this.dialogs = dialogs;
        this.practitioners = practitioners;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        var layout = new Grid { RowSpacing = 9 };
        layout.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        layout.RowDefinitions.Add(new RowDefinition());
        AutomationProperties.SetLiveSetting(notice, AutomationLiveSetting.Polite);
        layout.Children.Add(notice);
        var column = new StackPanel { Spacing = 10 };
        var toolbar = new StackPanel { Spacing = 8, Orientation = Orientation.Horizontal };
        if (practitioners)
        {
            toolbar.Children.Add(doctors);
            var open = new Button { Content = "Mở hồ sơ", VerticalAlignment = VerticalAlignment.Bottom };
            open.Click += async (_, _) => await RunAsync(async () =>
            {
                if (doctors.SelectedItem is ComboBoxItem { Tag: DoctorAccount doctor } && await CanReplaceAsync())
                    await LoadDoctorAsync(doctor);
            });
            toolbar.Children.Add(open);
        }
        var refresh = new Button { Content = practitioners ? "Tải lại danh sách" : "Tải lại",
            VerticalAlignment = VerticalAlignment.Bottom };
        refresh.Click += async (_, _) => await RunAsync(async () =>
        {
            if (await CanReplaceAsync()) await LoadAsync();
        });
        toolbar.Children.Add(refresh);
        if (!practitioners)
        {
            var ultrasound = new Button { Content = "Cấu hình tự duyệt siêu âm",
                VerticalAlignment = VerticalAlignment.Bottom };
            PrescriptionWarningDialog.SuppressEnter(ultrasound);
            ultrasound.Click += async (_, _) =>
            {
                if (!dialogs.IsOpen) await RunAsync(ConfigureUltrasoundAsync);
            };
            toolbar.Children.Add(ultrasound);
        }
        column.Children.Add(toolbar);
        column.Children.Add(form);
        PrescriptionWarningDialog.SuppressEnter(save);
        save.Click += async (_, _) =>
        {
            if (save.IsEnabled && !dialogs.IsOpen) await RunAsync(SaveAsync);
        };
        var scroll = new ScrollViewer { VerticalScrollBarVisibility = ScrollBarVisibility.Auto, Content = column };
        var card = new Border { Style = (Style)Application.Current.Resources["ExamCard"], Child = scroll };
        Grid.SetRow(card, 1);
        layout.Children.Add(card);
        Content = layout;
        Loaded += FirstLoad;
    }

    private async void FirstLoad(object sender, RoutedEventArgs args)
    {
        Loaded -= FirstLoad;
        await RunAsync(LoadAsync);
    }

    private async Task<bool> CanReplaceAsync() =>
        inputs.Values.All(box => Equals(box.Text, box.Tag)) ||
        await AccountConfirmation.ShowAsync(dialogs, XamlRoot, "Thay nội dung đang sửa?",
            "Các thay đổi chưa lưu sẽ bị thay thế.", "Bỏ thay đổi và tải lại", scope);

    private static TextBlock Text(string value) => new() { Text = value, TextWrapping = TextWrapping.Wrap };

    private void Begin(string title, long version)
    {
        Clear();
        target = title;
        var heading = Text(title + " · " + (version == 0 ? "Chưa lập hồ sơ" : $"Bản {version}"));
        heading.Style = (Style)Application.Current.Resources["ExamSectionTitle"];
        form.Children.Add(heading);
        save.IsEnabled = true;
    }

    private void Add(string field, string label, string? value)
    {
        var box = new TextBox { Text = value ?? "", Tag = value ?? "", Header = label,
            IsSpellCheckEnabled = false, IsTextPredictionEnabled = false };
        inputs.Add(field, box);
        form.Children.Add(box);
    }

    private string? Read(string field) => string.IsNullOrWhiteSpace(inputs[field].Text)
        ? null : inputs[field].Text.Trim();

    private async Task LoadAsync()
    {
        if (!practitioners)
        {
            var row = await api.ReadClinicAsync(scope);
            Begin("Hồ sơ phòng khám", row.Version);
            clinic = row;
            Add("name", "Tên phòng khám (bắt buộc)", row.Name);
            Add("address", "Địa chỉ", row.Address);
            Add("phone", "Điện thoại", row.Phone);
            Add("license_number", "Số giấy phép hoạt động", row.LicenseNumber);
            Add("medical_lead", "Người chịu trách nhiệm chuyên môn", row.MedicalLead);
            Add("logo_path", "Đường dẫn tương đối trong thư mục logo trên máy chủ", row.LogoPath);
            Add("reason", "Lý do cập nhật (bắt buộc)", null);
            form.Children.Add(save);
            return;
        }
        var accounts = await api.DoctorsAsync(scope);
        Clear();
        doctors.Items.Clear();
        foreach (var doctor in accounts)
            doctors.Items.Add(new ComboBoxItem { Tag = doctor, Content = DoctorLabel(doctor) });
        form.Children.Add(Text(accounts.Length == 0 ? "Không có tài khoản bác sĩ." :
            "Chọn bác sĩ rồi bấm Mở hồ sơ. Thay đổi hồ sơ không cấp thêm quyền."));
    }

    private static string DoctorLabel(DoctorAccount account) =>
        $"{account.DisplayName} · #{account.UserId}" + (account.Active ? "" : " · Đã khóa");

    private async Task LoadDoctorAsync(DoctorAccount account)
    {
        var row = await api.PractitionerAsync(account.UserId, scope);
        Begin(DoctorLabel(account), row.Version);
        profile = row;
        Add("print_name", "Họ tên in", row.PrintName);
        Add("professional_title", "Chức danh", row.ProfessionalTitle);
        Add("license_number", "Số CCHH / giấy phép hành nghề", row.LicenseNumber);
        Add("scope", "Phạm vi chuyên môn (chỉ lưu, không in)", row.Scope);
        Add("issued_on", "Ngày cấp (YYYY-MM-DD)", row.IssuedOn);
        Add("issued_at", "Nơi cấp", row.IssuedAt);
        form.Children.Add(save);
    }

    private async Task ConfigureUltrasoundAsync()
    {
        var current = await api.UltrasoundSettingsAsync(scope);
        var action = current.Enabled ? "Tắt tự duyệt" : "Bật tự duyệt";
        var message = current.Enabled
            ? "Đang bật. Nếu tắt, bác sĩ không được duyệt phiếu siêu âm do mình soạn."
            : "Đang tắt. Nếu bật, bác sĩ được duyệt phiếu siêu âm của mình. Phiếu và bản in sẽ ghi TỰ DUYỆT.";
        if (!await AccountConfirmation.ShowAsync(dialogs, XamlRoot, "Tự duyệt kết quả siêu âm",
            message + " Không thay đổi kết quả đã duyệt, kỹ thuật khác hoặc xét nghiệm.", action, scope))
            return;
        var result = await api.ChangeUltrasoundSettingsAsync(current, scope);
        Show(result.Enabled ? "Đã bật tự duyệt siêu âm." : "Đã tắt tự duyệt siêu âm.", InfoBarSeverity.Success);
    }

    private async Task SaveAsync()
    {
        if (clinic is null && profile is null) return;
        var account = (doctors.SelectedItem as ComboBoxItem)?.Tag as DoctorAccount;
        if (profile is not null && profile.UserId != account?.UserId)
        {
            Show("Bác sĩ đang chọn khác hồ sơ đang mở. Chọn lại hoặc bấm Mở hồ sơ trước khi lưu.", InfoBarSeverity.Warning);
            return;
        }
        if (inputs.Values.All(box => Equals(box.Text, box.Tag)))
        {
            Show("Chưa có thay đổi để lưu.", InfoBarSeverity.Informational);
            return;
        }
        if (clinic is not null)
        {
            if (Read("name") is null) { FieldError("name", "Nhập tên phòng khám."); return; }
            if (!ClinicRules.ValidReason(inputs["reason"].Text))
            { FieldError("reason", "Nhập lý do từ 1 đến 500 ký tự."); return; }
        }
        if (!await AccountConfirmation.ShowAsync(dialogs, XamlRoot, "Lưu phiên bản mới?",
            target + "\nChỉ cập nhật hồ sơ. Không sửa quyền, mẫu in hoặc chứng từ cũ.", "Xác nhận lưu", scope))
            return;
        AdministrativeSave result;
        try
        {
            result = clinic is not null ? await api.SaveClinicAsync(clinic with
            {
                Name = Read("name"), Address = Read("address"), Phone = Read("phone"),
                LicenseNumber = Read("license_number"), MedicalLead = Read("medical_lead"),
                LogoPath = Read("logo_path")
            }, inputs["reason"].Text, scope) : await api.SavePractitionerAsync(profile! with
            {
                PrintName = Read("print_name"), ProfessionalTitle = Read("professional_title"),
                LicenseNumber = Read("license_number"), Scope = Read("scope"),
                IssuedOn = Read("issued_on"), IssuedAt = Read("issued_at")
            }, scope);
        }
        catch (Exception e) when (PageErrors.Expected(e))
        {
            if (e is not ClinicProblem { Status: 400 or 422 }) save.IsEnabled = false;
            throw;
        }

        // Refresh only by GET. A failed refresh does not turn an acknowledged write into a failed save.
        save.IsEnabled = false;
        try
        {
            if (practitioners) await LoadDoctorAsync(account!);
            else await LoadAsync();
            Show($"Đã lưu bản {result.Version} và tải lại hồ sơ.", InfoBarSeverity.Success);
        }
        catch (Exception e) when (PageErrors.Expected(e))
        {
            if (!scope.IsCancellationRequested)
                Show($"Đã lưu bản {result.Version}, chưa tải lại được. Mở lại hồ sơ để kiểm tra.", InfoBarSeverity.Warning);
        }
    }

    private void Show(string text, InfoBarSeverity level)
    {
        notice.Message = text;
        notice.Severity = level;
        notice.IsOpen = true;
    }

    private void FieldError(string key, string message)
    {
        Show(message, InfoBarSeverity.Error);
        if (!inputs.TryGetValue(key, out var box)) return;
        AutomationProperties.SetIsDataValidForForm(box, false);
        AutomationProperties.SetHelpText(box, message);
        DispatcherQueue.TryEnqueue(() =>
        {
            if (scope.IsCancellationRequested) return;
            box.Focus(FocusState.Programmatic);
            box.StartBringIntoView();
        });
    }

    private async Task RunAsync(Func<Task> work)
    {
        if (IsWorking || scope.IsCancellationRequested) return;
        IsWorking = true;
        IsEnabled = notice.IsOpen = false;
        foreach (var input in inputs.Values)
        {
            AutomationProperties.SetIsDataValidForForm(input, true);
            AutomationProperties.SetHelpText(input, "");
        }
        try { await work(); }
        catch (Exception e) when (PageErrors.Expected(e))
        {
            if (scope.IsCancellationRequested) return;
            var message = e switch
            {
                ClinicProblem { Status: 409 } => "Hồ sơ thay đổi hoặc yêu cầu bị trùng. Tải lại để kiểm tra.",
                ClinicProblem { Status: 422 } p => p.Problem?.Message ?? "Kiểm tra trường đã nhập.",
                _ => PageErrors.Text(e)
            };
            FieldError((e as ClinicProblem)?.Problem?.Field ?? "", message);
        }
        finally
        {
            IsWorking = false;
            if (!scope.IsCancellationRequested) IsEnabled = true;
        }
    }

    private void Clear()
    {
        foreach (var input in inputs.Values)
        {
            input.Text = "";
            input.Tag = null;
            input.ClearUndoRedoHistory();
        }
        form.Children.Clear();
        inputs.Clear();
        clinic = null;
        profile = null;
    }

    public void Dispose()
    {
        lifetime.Cancel();
        Clear();
        lifetime.Dispose();
    }
}
