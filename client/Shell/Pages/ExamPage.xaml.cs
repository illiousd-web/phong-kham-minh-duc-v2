using System.Globalization;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

public sealed partial class ExamPage : UserControl, IDisposable
{
    internal long? PrintId => !editor.Busy && editor.Visit is { Status: "completed" } v ? v.Id : null;

    private static readonly (string Key, string Label)[] Vitals =
    [
        ("systolic", "Tâm thu · mmHg"), ("diastolic", "Tâm trương · mmHg"), ("pulse", "Mạch · lần/phút"),
        ("temperature_c", "Nhiệt độ · °C"), ("spo2", "SpO₂ · %"), ("weight_kg", "Cân nặng · kg"),
        ("height_cm", "Chiều cao · cm")
    ];

    private readonly ClinicApi api;
    private readonly ExamEditor editor;
    private readonly DialogGate dialogs;
    private readonly Func<Task> close;
    private readonly Func<long, Task>? openPrescription, openCls;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly DispatcherTimer clock = new() { Interval = TimeSpan.FromSeconds(1) };
    private readonly Dictionary<string, (TextBox Box, TextBlock Error)> fields = new();
    private readonly List<Button> icdButtons = [];
    private readonly TextBlock bmi = new();
    private readonly TextBlock diagnoses = new();
    private bool filling;
    private bool editingText;
    private bool renderQueued;
    private bool navigating;
    private bool disposed;

    public ExamPage(ClinicApi api, long visitId, DialogGate dialogs, Func<Task> close, CancellationToken workspace,
        Func<long, Task>? openPrescription = null, Func<long, Task>? openCls = null)
    {
        this.api = api;
        this.dialogs = dialogs;
        this.close = close;
        this.openPrescription = openPrescription;
        this.openCls = openCls;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        editor = new ExamEditor(api, visitId);
        InitializeComponent();
        BuildFields();
        editor.Changed += Render;
        Loaded += FirstLoad;
        Unloaded += (_, _) => clock.Stop();
        clock.Tick += Tick;
        Render();
    }

    private async void FirstLoad(object sender, RoutedEventArgs args)
    {
        Loaded -= FirstLoad;
        if (disposed) return;
        await LoadAsync();
        if (!disposed) clock.Start();
    }

    private async void Tick(object? sender, object args)
    {
        if (!navigating && !disposed) await editor.TickAsync(scope);
    }

    private void BuildFields()
    {
        for (var i = 0; i < Vitals.Length; i++)
        {
            var item = Field(Vitals[i].Key, Vitals[i].Label);
            Grid.SetRow(item, i / 3);
            Grid.SetColumn(item, i % 3);
            VitalGrid.Children.Add(item);
        }
        var bmiField = new StackPanel { Spacing = 4, Margin = new Thickness(0, 5, 0, 0) };
        bmiField.Children.Add(new TextBlock { Text = "BMI máy chủ · kg/m²", TextWrapping = TextWrapping.Wrap });
        bmi.Text = "—";
        bmiField.Children.Add(bmi);
        Grid.SetRow(bmiField, 2);
        Grid.SetColumn(bmiField, 1);
        Grid.SetColumnSpan(bmiField, 2);
        VitalGrid.Children.Add(bmiField);
        ClinicalFields.Children.Add(Field("reason", "Lý do khám", multiline: true));
        ClinicalFields.Children.Add(Field("clinical", "Khám lâm sàng", multiline: true));
        DiagnosisFields.Children.Add(Field("primary", "ICD chính (bắt buộc khi hoàn tất)"));
        DiagnosisFields.Children.Add(IcdButton("Tìm ICD chính", "primary"));
        DiagnosisFields.Children.Add(Field("secondary", "ICD phụ (cách nhau bằng dấu phẩy)", multiline: true));
        DiagnosisFields.Children.Add(IcdButton("Thêm ICD phụ", "secondary"));
        diagnoses.TextWrapping = TextWrapping.Wrap;
        diagnoses.IsTextSelectionEnabled = true;
        DiagnosisFields.Children.Add(diagnoses);
        ConclusionFields.Children.Add(Field("conclusion", "Kết luận", multiline: true));
        CorrectionFields.Children.Add(Field("correction_reason", "Lý do điều chỉnh (bắt buộc)", multiline: true));
    }

    private FrameworkElement Field(string key, string label, bool multiline = false)
    {
        var stack = new StackPanel { Spacing = 2 };
        var box = new TextBox
        {
            Header = label,
            AcceptsReturn = multiline,
            TextWrapping = multiline ? TextWrapping.Wrap : TextWrapping.NoWrap,
            MinHeight = multiline ? 65 : 33,
            MaxHeight = multiline ? 200 : double.PositiveInfinity,
            IsSpellCheckEnabled = false,
            IsTextPredictionEnabled = false
        };
        var error = new TextBlock
        {
            Visibility = Visibility.Collapsed,
            TextWrapping = TextWrapping.Wrap,
            FontSize = (double)Application.Current.Resources["ClinicSmallSize"],
            Foreground = (Brush)Application.Current.Resources["ExamError"]
        };
        AutomationProperties.SetLiveSetting(error, AutomationLiveSetting.Polite);
        fields.Add(key, (box, error));
        box.TextChanging += (_, _) =>
        {
            if (filling || disposed) return;
            editingText = true;
            try { editor.Set(key, box.Text); }
            finally { editingText = false; }
            if (!renderQueued)
                renderQueued = DispatcherQueue.TryEnqueue(() => { renderQueued = false; Render(); });
        };
        stack.Children.Add(box);
        stack.Children.Add(error);
        return stack;
    }

    private Button IcdButton(string label, string field)
    {
        var button = new Button { Content = label };
        button.Click += async (_, _) => await SearchIcdAsync(field);
        icdButtons.Add(button);
        return button;
    }

    private async Task SearchIcdAsync(string field)
    {
        if (!editor.CanEdit || disposed || navigating || dialogs.IsOpen) return;
        var selected = await IcdPicker.ShowAsync(api, dialogs, XamlRoot, scope);
        if (selected is null || !editor.CanEdit || disposed) return;
        var box = fields[field].Box;
        box.Text = field == "primary" || string.IsNullOrWhiteSpace(box.Text)
            ? selected.Code : box.Text.TrimEnd().TrimEnd(',', ';') + ", " + selected.Code;
    }

    private void FillInputs()
    {
        if (disposed || !editor.Loaded) return;
        filling = true;
        try
        {
            foreach (var (key, field) in fields)
            {
                field.Box.Text = editor.Get(key);
                field.Box.ClearUndoRedoHistory();
            }
        }
        finally { filling = false; }
        Render();
    }

    private void Render()
    {
        if (disposed || editingText) return;
        var loaded = editor.Loaded;
        ExamHeader.Visibility = ExamColumns.Visibility = Visible(loaded);
        SaveStatus.Text = editor.Status;
        foreach (var (key, field) in fields)
        {
            field.Box.IsReadOnly = !editor.CanEdit;
            var error = editor.Errors.TryGetValue(key, out var message) ? message : "";
            field.Error.Text = error;
            field.Error.Visibility = Visible(error.Length > 0);
            AutomationProperties.SetHelpText(field.Box, error);
        }
        foreach (var button in icdButtons) button.IsEnabled = editor.CanEdit;
        SaveButton.Visibility = FinishButton.Visibility = Visible(loaded && !editor.Completed && !editor.NeedsReload);
        SaveButton.IsEnabled = editor.CanSave;
        FinishButton.IsEnabled = editor.CanFinish;
        CorrectButton.Visibility = Visible(loaded && editor.Completed && !editor.Correcting);
        CorrectButton.IsEnabled = editor.CanCorrect;
        CorrectionPanel.Visibility = SubmitCorrection.Visibility = CancelCorrection.Visibility = Visible(editor.Correcting);
        SubmitCorrection.IsEnabled = editor.Correcting && !editor.Busy && !editor.NeedsReload;
        CancelCorrection.IsEnabled = !editor.Busy && !editor.PendingPost && !editor.NeedsReload;
        RetryButton.Visibility = Visible(editor.PendingPost);
        RetryButton.IsEnabled = !editor.Busy;
        LoadButton.IsEnabled = CloseButton.IsEnabled = !editor.Busy;
        PrescriptionButton.Visibility = Visible(loaded && openPrescription is not null);
        PrescriptionButton.IsEnabled = !editor.Busy && !editor.NeedsReload && !editor.Correcting &&
            (editor.Completed || editor.Version > 0);
        ConflictNotice.IsOpen = editor.NeedsReload;
        if (!loaded) return;

        var patient = editor.Patient;
        var visit = editor.Visit;
        ProfileButton.IsEnabled = !editor.Busy && !editor.NeedsReload && visit.DoctorId == api.User.Id;
        ClsButton.Visibility = Visible(!editor.Completed && openCls is not null);
        ClsButton.IsEnabled = !editor.Completed && ProfileButton.IsEnabled && openCls is not null && !editor.Correcting && !editor.PendingPost;
        PatientName.Text = patient.FullName ?? patient.Code;
        var day = DateOnly.TryParseExact(visit.ServiceDate, "yyyy-MM-dd", CultureInfo.InvariantCulture,
            DateTimeStyles.None, out var service) ? service.ToString("dd/MM/yyyy", CultureInfo.InvariantCulture) : "—";
        VisitHeader.Text = $"{patient.Code}  ·  Ngày sinh {patient.BirthDate ?? "—"}  ·  Lượt #{visit.Id}" +
            (visit.QueueNumber is long number ? $"  ·  STT {number}" : "") + $"  ·  Ngày khám {day}";
        ExamTime.Text = $"Bác sĩ {editor.DoctorName}  ·  Tiếp đón {FormatTime(editor.RegisteredAt)}" +
            (editor.RecordedAt is DateTimeOffset recorded ? $"  ·  Ghi bản phiếu {FormatTime(recorded)}" : "");
        SnapshotReason.Text = editor.CorrectionReason is { Length: > 0 } originalReason
            ? "Lý do bản điều chỉnh: " + originalReason : "";
        SnapshotReason.Visibility = Visible(SnapshotReason.Text.Length > 0);
        RevisionStatus.Text = editor.Completed ? (editor.NeedsReload ? "Chỉ xem · Chưa tải lại ảnh chụp máy chủ"
            : $"Đã hoàn tất · Bản {editor.Revision}") :
            (editor.Version > 0 ? $"Nháp · Phiên bản {editor.Version}" : "Chưa có nháp trên máy chủ");
        bmi.Text = (editor.Bmi?.ToString("0.0", CultureInfo.GetCultureInfo("vi-VN")) ?? "—") +
            (editor.HasUnsaved ? " · Theo bản đã lưu" : "");
        diagnoses.Text = editor.Diagnoses.Count == 0 ? "" : string.Join(Environment.NewLine,
            editor.Diagnoses.Select(item => item.Code + " · " + item.Name));
        RenderAllergy(patient.Allergy);
    }

    private void RenderAllergy(Allergy? allergy)
    {
        AllergyBanner.Visibility = Visibility.Visible;
        var state = allergy?.State;
        var known = state is "unknown" or "none" or "present";
        var (text, palette) = known ? ClinicRules.AllergyLabel(state!) : ("Chưa tải được thông tin", "Unknown");
        var resources = Application.Current.Resources;
        AllergyBanner.Background = (Brush)resources["Allergy" + palette + "Fill"];
        AllergyBanner.BorderBrush = (Brush)resources["Allergy" + palette + "Line"];
        AllergyDetails.Foreground = AllergyStatus.Foreground = (Brush)resources["Allergy" + palette + "Ink"];
        AllergyStatus.Text = "Dị ứng · " + text;
        AllergyDetails.Text = allergy?.Details ??
            (state == "none" ? "" : "Không suy diễn là không dị ứng.");
        AllergyDetailsScroll.Visibility = Visible(AllergyDetails.Text.Length > 0);
    }

    public bool RequiresCloseGuard => editor.Busy || editor.HasUnsaved || editor.PendingPost;

    public async Task<bool> ConfirmLeaveAsync(string action)
    {
        if (editor.Busy || dialogs.IsOpen || navigating) return false;
        if (!editor.HasUnsaved && !editor.PendingPost) return true;
        return await ConfirmAsync("Phiếu còn thay đổi chưa xác nhận",
            "Dữ liệu chưa lưu chỉ có trong bộ nhớ. Hãy quay lại để xem, sao chép hoặc xử lý trước khi rời phiếu.",
            action);
    }

    private async Task<bool> ConfirmAsync(string title, string message, string confirm)
    {
        if (disposed || XamlRoot is null || dialogs.IsOpen || navigating) return false;
        navigating = true;
        try
        {
            return await dialogs.ShowAsync(new ContentDialog
            {
                XamlRoot = XamlRoot, Title = title, Content = new TextBlock { Text = message, TextWrapping = TextWrapping.Wrap },
                PrimaryButtonText = confirm, CloseButtonText = "Quay lại", DefaultButton = ContentDialogButton.Close
            }) == ContentDialogResult.Primary && !disposed;
        }
        finally { navigating = false; }
    }

    private async Task LoadAsync()
    {
        await editor.LoadAsync(scope);
        FillInputs();
    }

    private async void ProfileClicked(object sender, RoutedEventArgs args)
    {
        if (disposed || !editor.Loaded || editor.Busy || editor.NeedsReload || dialogs.IsOpen || navigating ||
            XamlRoot is null || editor.Visit.DoctorId != api.User.Id) return;
        await ProfileDialog.ReadOnlyAsync(editor, dialogs, XamlRoot, scope);
    }

    private async void ReloadClicked(object sender, RoutedEventArgs args)
    {
        if (editor.Busy || disposed) return;
        if ((editor.HasUnsaved || editor.PendingPost) && !await ConfirmAsync("Thay bản đang mở?",
            "Bản mới từ máy chủ sẽ thay nội dung cục bộ chưa lưu nếu tải thành công. Chọn Quay lại để xem hoặc sao chép trước.",
            "Xác nhận tải lại")) return;
        await LoadAsync();
    }

    private async void SaveClicked(object sender, RoutedEventArgs args) => await editor.SaveAsync(scope);
    private async void RetryClicked(object sender, RoutedEventArgs args)
    {
        await editor.RetryAsync(scope);
        if (!editor.PendingPost && !editor.NeedsReload && editor.Completed && !editor.Correcting) FillInputs();
    }

    private async void FinishClicked(object sender, RoutedEventArgs args)
    {
        if (string.IsNullOrWhiteSpace(editor.Get("primary")))
        {
            await editor.FinishAsync(scope); // Core renders the required-field error without sending.
            fields["primary"].Box.Focus(FocusState.Programmatic);
            return;
        }
        if (!await ConfirmAsync("Hoàn tất phiếu khám?",
            $"Chốt phiếu của {editor.Patient.FullName} ({editor.Patient.Code}), lượt #{editor.Visit.Id}. Sau khi hoàn tất, phiếu chuyển sang chỉ xem.",
            "Xác nhận hoàn tất")) return;
        await editor.FinishAsync(scope);
        if (editor.Completed && !editor.NeedsReload) FillInputs();
    }

    private void StartCorrectionClicked(object sender, RoutedEventArgs args)
    {
        editor.BeginCorrection();
        FillInputs();
        fields["correction_reason"].Box.Focus(FocusState.Programmatic);
    }

    private async void CancelCorrectionClicked(object sender, RoutedEventArgs args)
    {
        if (editor.HasUnsaved && !await ConfirmAsync("Bỏ nội dung điều chỉnh?",
            "Nội dung điều chỉnh chưa gửi chỉ có trong bộ nhớ.", "Bỏ điều chỉnh")) return;
        editor.CancelCorrection();
        FillInputs();
    }

    private async void CorrectClicked(object sender, RoutedEventArgs args)
    {
        await editor.CorrectAsync(scope);
        if (!editor.Correcting && !editor.NeedsReload) FillInputs();
    }

    private async void ClsClicked(object sender, RoutedEventArgs args)
    {
        if (editor.Loaded && ClsButton.IsEnabled && openCls is not null) await openCls(editor.Visit.Id);
    }

    private async void PrescriptionClicked(object sender, RoutedEventArgs args)
    {
        if (editor.Loaded && PrescriptionButton.IsEnabled && openPrescription is not null)
            await openPrescription(editor.Visit.Id);
    }

    private async void CloseClicked(object sender, RoutedEventArgs args) => await close();
    private static string FormatTime(DateTimeOffset? time) => time?.ToOffset(TimeSpan.FromHours(7))
        .ToString("dd/MM/yyyy HH:mm", CultureInfo.InvariantCulture) ?? "—";
    private static Visibility Visible(bool value) => value ? Visibility.Visible : Visibility.Collapsed;

    public void Dispose()
    {
        if (disposed) return;
        disposed = true;
        clock.Stop();
        clock.Tick -= Tick;
        editor.Changed -= Render;
        lifetime.Cancel();
        lifetime.Dispose();
    }
}
