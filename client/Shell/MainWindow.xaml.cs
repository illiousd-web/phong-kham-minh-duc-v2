using System.Net.Http;
using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using MinhDuc.Core;
using MinhDuc.Shell.Pages;
using Windows.System;

namespace MinhDuc.Shell;

public sealed partial class MainWindow : Window
{
    private readonly CancellationTokenSource lifetime = new();
    private ClinicSession? session;
    private Screen? screen;
    private CancellationTokenSource? workspaceLifetime;
    private ClinicApi? clinic;
    private readonly DialogGate dialogs = new();
    private ReceptionPage? receptionPage;
    private AppointmentPage? appointmentPage;
    private GroupExamPage? groupExamPage;
    private QueuePage? queuePage;
    private ExamPage? examPage;
    private PrescriptionPage? prescriptionPage;
    private AccountPage? accountPage;
    private CatalogPage? catalogPage;
    private PracticePage? practicePage;
    private BillingPage? billingPage;
    private ClsPage? clsPage;
    private LabPage? labPage;
    private ImagingPage? imagingPage;
    private StockPage? stockPage;
    private DrugSalesPage? salesPage;
    private SettlementPage? settlementPage;
    private bool changingPage;
    private bool allowClose;
    private bool busy;
    private bool closed;
    private bool rebuilding;
    private bool printing;
    private PaperDefaultsPage? paperDefaultsPage;
    private IReadOnlyList<PrintChoice> printChoices = [];

    public MainWindow()
    {
        InitializeComponent();
        Address.Text = DeploymentEndpoint.Read(AppContext.BaseDirectory) ?? string.Empty;
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(TitleBar);
        Root.Loaded += LoadBrand;
        AppWindow.Resize(new Windows.Graphics.SizeInt32(1120, 720));
        RegisterShortcut(VirtualKey.F2, 2);
        RegisterShortcut(VirtualKey.F4, 4);
        AppWindow.Closing += WindowClosing;
        Closed += (_, _) =>
        {
            closed = true;
            ReleaseWorkspace();
            lifetime.Cancel();
            session?.Dispose();
            session = null;
            Password.Password = string.Empty;
        };
    }

    private async void LoadBrand(object sender, RoutedEventArgs args)
    {
        Root.Loaded -= LoadBrand;
        // Keep the vetted vector intact and load the same embedded source for both surfaces.
        using var stream = typeof(MainWindow).Assembly.GetManifestResourceStream("MinhDuc.Brand.svg");
        if (stream is null) return;
        using var randomAccess = stream.AsRandomAccessStream();
        var logo = new SvgImageSource();
        if (await logo.SetSourceAsync(randomAccess) != SvgImageSourceLoadStatus.Success || closed) return;
        TitleLogo.Source = LoginLogo.Source = logo;
    }

    private void RegisterShortcut(VirtualKey key, int number)
    {
        var accelerator = new KeyboardAccelerator { Key = key };
        accelerator.Invoked += async (_, args) =>
        {
            var user = session?.User;
            var action = NavigationPolicy.Resolve(user is not null, user?.Roles ?? [], screen, number);
            if (action == Shortcut.None || printing || dialogs.IsOpen) return;
            args.Handled = true;
            if (action == Shortcut.Reception) await NavigateAsync(Screen.Reception);
            else await PreviewAsync();
        };
        Root.KeyboardAccelerators.Add(accelerator);
    }

    private async void LoginClicked(object sender, RoutedEventArgs args)
    {
        if (busy || closed) return;
        LoginError.IsOpen = false;
        var password = Password.Password;
        Password.Password = string.Empty;
        if (string.IsNullOrWhiteSpace(Username.Text) || password.Length == 0)
        {
            ShowLoginError("Nhập tên đăng nhập và mật khẩu.");
            return;
        }
        busy = true;
        LoginView.IsEnabled = false;
        try
        {
            session = new ClinicSession(Address.Text);
            await session.SignInAsync(Username.Text.Trim(), password, lifetime.Token);
            if (!closed) ShowWorkspace(session.User!);
        }
        catch (ArgumentException) { ShowLoginError("Nhập địa chỉ gốc HTTPS của máy chủ, không kèm đường dẫn."); }
        catch (LoginRejectedException) { ShowLoginError("Không đăng nhập được. Kiểm tra tài khoản và mật khẩu."); }
        catch (HttpRequestException) { ShowLoginError("Không kết nối được qua HTTPS. Kiểm tra máy chủ, địa chỉ và chứng chỉ."); }
        catch (OperationCanceledException) { if (!closed) ShowLoginError("Máy chủ chưa phản hồi. Thử lại."); }
        catch (Exception e) when (e is JsonException or KeyNotFoundException or InvalidOperationException)
        { if (!closed) ShowLoginError("Máy chủ trả về phản hồi không hợp lệ."); }
        finally
        {
            if (session?.User is null)
            {
                session?.Dispose();
                session = null;
            }
            password = string.Empty;
            busy = false;
            if (!closed)
            {
                Password.Password = string.Empty;
                LoginView.IsEnabled = true;
            }
        }
    }

    private void ShowLoginError(string message)
    {
        if (closed) return;
        LoginError.Severity = InfoBarSeverity.Error;
        LoginError.Message = message;
        LoginError.IsOpen = true;
    }

    private void ShowWorkspace(Identity user)
    {
        workspaceLifetime = CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
        clinic = new ClinicApi(session!);
        rebuilding = true;
        Navigation.MenuItems.Clear();
        Navigation.FooterMenuItems.Clear();
        foreach (var candidate in Enum.GetValues<Screen>())
        {
            if (!NavigationPolicy.Allows(candidate, user.Roles)) continue;
            var label = Label(candidate);
            var item = new NavigationViewItem
            {
                Content = candidate == Screen.Reception ? label + "  ·  F2" : label,
                Tag = candidate.ToString(),
                FontFamily = (FontFamily)Application.Current.Resources["ClinicFont"],
                FontSize = (double)Application.Current.Resources["ClinicBodySize"]
            };
            if (candidate == Screen.Reception) AutomationProperties.SetAcceleratorKey(item, "F2");
            if (candidate == Screen.MyPassword) Navigation.FooterMenuItems.Add(item);
            else Navigation.MenuItems.Add(item);
        }
        IdentityLabel.Text = user.DisplayName;
        LoginView.Visibility = Visibility.Collapsed;
        Navigation.Visibility = Visibility.Visible;
        StatusText.Text = "Đã xác thực qua HTTPS · Minh Đức";
        StatusDot.Fill = (Brush)Application.Current.Resources["ClinicGreen"];
        rebuilding = false;
        if (Navigation.MenuItems.Count > 0)
        {
            var first = (NavigationViewItem)Navigation.MenuItems[0];
            if (Enum.TryParse<Screen>(first.Tag as string, out var initial)) ShowPage(initial);
        }
        else
        {
            ShowPage(Screen.MyPassword);
        }
    }

    private async void SelectionChanged(NavigationView sender, NavigationViewSelectionChangedEventArgs args)
    {
        if (!rebuilding && args.SelectedItem is NavigationViewItem item &&
            Enum.TryParse<Screen>(item.Tag as string, out var selected))
        {
            // NavigationView changes its selection before invoking us; keep it on the open
            // screen until the user agrees to discard any unsaved form.
            UpdateSelection();
            await NavigateAsync(selected);
        }
    }

    private async Task NavigateAsync(Screen target, long? visitId = null, bool closeExam = false, AppointmentContext? appointment = null)
    {
        if (closed || changingPage || printing || dialogs.IsOpen ||
            session?.User is not Identity user || !NavigationPolicy.Allows(target, user.Roles)) return;
        if (accountPage?.IsWorking == true || billingPage?.IsWorking == true || clsPage?.IsWorking == true || labPage?.IsWorking == true || imagingPage?.IsWorking == true || stockPage?.IsWorking == true || salesPage?.IsWorking == true || settlementPage?.IsWorking == true || catalogPage?.IsWorking == true || practicePage?.IsWorking == true || paperDefaultsPage?.IsWorking == true || groupExamPage?.IsWorking == true || appointmentPage?.IsWorking == true ||
            (screen == target && visitId is null && !closeExam && appointment is null)) return;
        changingPage = true;
        try
        {
            if (!await ConfirmCurrentLeaveAsync("Rời màn hình")) return;
            if (!closed) ShowPage(target, visitId, appointment);
        }
        finally { changingPage = false; }
    }

    private Task OpenAppointmentAsync(AppointmentContext appointment) => NavigateAsync(Screen.Appointments, appointment: appointment);
    private Task OpenExamAsync(long visitId) => NavigateAsync(Screen.Exam, visitId);
    private Task OpenPrescriptionAsync(long visitId) => NavigateAsync(Screen.Prescription, visitId);

    private Task<bool> ConfirmCurrentLeaveAsync(string action) =>
        paperDefaultsPage?.ConfirmLeaveAsync(action) ?? imagingPage?.ConfirmLeaveAsync(action) ?? labPage?.ConfirmLeaveAsync(action) ?? prescriptionPage?.ConfirmLeaveAsync(action) ?? examPage?.ConfirmLeaveAsync(action) ?? Task.FromResult(true);

    private void ShowPage(Screen selected, long? visitId = null, AppointmentContext? appointment = null)
    {
        examPage?.Dispose();
        examPage = null;
        prescriptionPage?.Dispose();
        prescriptionPage = null;
        clsPage?.Dispose();
        clsPage = null;
        labPage?.Dispose();
        labPage = null;
        imagingPage?.Dispose();
        imagingPage = null;
        billingPage?.Dispose();
        billingPage = null;
        stockPage?.Dispose();
        stockPage = null;
        salesPage?.Dispose();
        salesPage = null;
        settlementPage?.Dispose();
        settlementPage = null;
        practicePage?.Dispose();
        practicePage = null;
        paperDefaultsPage?.Dispose();
        paperDefaultsPage = null;
        appointmentPage?.Dispose();
        appointmentPage = null;
        groupExamPage?.Dispose();
        groupExamPage = null;
        catalogPage?.Dispose();
        catalogPage = null;
        accountPage?.Dispose();
        accountPage = null;
        screen = selected;
        PageTitle.Text = Label(selected);
        SetDocuments([]);
        if (!UsesDocumentChoice(selected) && NavigationPolicy.CanPrint(selected, session!.User!.Roles))
            PrintButton.Visibility = Visibility.Visible;
        PageContent.Content = selected switch
        {
            Screen.Queue => queuePage ??= new QueuePage(clinic!, dialogs, workspaceLifetime!.Token, OpenExamAsync, OpenAppointmentAsync),
            Screen.Reception => receptionPage ??= new ReceptionPage(clinic!, dialogs, workspaceLifetime!.Token, OpenAppointmentAsync),
            Screen.GroupExam => groupExamPage = new GroupExamPage(this, clinic!, dialogs, workspaceLifetime!.Token, SetDocuments),
            Screen.Appointments => appointmentPage = new AppointmentPage(clinic!, dialogs, workspaceLifetime!.Token, appointment),
            Screen.Exam when visitId is long id => examPage = new ExamPage(clinic!, id, dialogs,
                () => NavigateAsync(Screen.Exam, closeExam: true), workspaceLifetime!.Token, OpenPrescriptionAsync,
                visit => NavigateAsync(Screen.Cls, visit)),
            Screen.Exam => new ExamEntryPage(OpenExamAsync, () => NavigateAsync(Screen.Queue)),
            Screen.Prescription when visitId is long id => prescriptionPage = new PrescriptionPage(clinic!, id, dialogs,
                () => NavigateAsync(Screen.Exam, id), workspaceLifetime!.Token),
            Screen.Prescription => new ExamEntryPage(OpenPrescriptionAsync, () => NavigateAsync(Screen.Queue),
                prescription: true),
            Screen.Imaging => imagingPage = new ImagingPage(this, clinic!, dialogs, workspaceLifetime!.Token),
            Screen.Lab => labPage = new LabPage(clinic!, dialogs, workspaceLifetime!.Token),
            Screen.Cls => clsPage = new ClsPage(clinic!, dialogs, workspaceLifetime!.Token, visitId, SetDocuments),
            Screen.Billing or Screen.Prices => billingPage = new BillingPage(clinic!, dialogs,
                selected == Screen.Prices, workspaceLifetime!.Token, SetDocuments),
            Screen.DrugSales => salesPage = new DrugSalesPage(clinic!, dialogs, workspaceLifetime!.Token, SetDocuments),
            Screen.Settlement or Screen.Reports => settlementPage = new SettlementPage(clinic!, dialogs,
                selected == Screen.Reports, workspaceLifetime!.Token, SetDocuments),
            Screen.Stock => stockPage = new StockPage(clinic!, dialogs, workspaceLifetime!.Token),
            Screen.Catalogs => catalogPage = new CatalogPage(clinic!, workspaceLifetime!.Token),
            Screen.ClinicProfile or Screen.Practitioners => practicePage = new PracticePage(clinic!, dialogs,
                selected == Screen.Practitioners, workspaceLifetime!.Token),
            Screen.PaperDefaults => paperDefaultsPage = new PaperDefaultsPage(clinic!, dialogs, workspaceLifetime!.Token),
            Screen.Accounts or Screen.MyPassword => accountPage = new AccountPage(clinic!, dialogs,
                selected == Screen.MyPassword, workspaceLifetime!.Token, ReturnToLogin),
            _ => null
        };
        UpdateSelection();
    }

    private void UpdateSelection()
    {
        rebuilding = true;
        try
        {
            Navigation.SelectedItem = Navigation.MenuItems.OfType<NavigationViewItem>()
                .Concat(Navigation.FooterMenuItems.OfType<NavigationViewItem>())
                .FirstOrDefault(item => item.Tag as string == screen?.ToString());
        }
        finally { rebuilding = false; }
    }

    private async void WindowClosing(AppWindow sender, AppWindowClosingEventArgs args)
    {
        if (allowClose) return;
        if (billingPage?.IsWorking == true || clsPage?.IsWorking == true || labPage?.IsWorking == true || imagingPage?.IsWorking == true || stockPage?.IsWorking == true || salesPage?.IsWorking == true || settlementPage?.IsWorking == true || catalogPage?.IsWorking == true || practicePage?.IsWorking == true || paperDefaultsPage?.IsWorking == true || groupExamPage?.IsWorking == true || appointmentPage?.IsWorking == true || printing) { args.Cancel = true; return; }
        if (examPage is null && prescriptionPage is null && labPage is null && imagingPage is null && paperDefaultsPage is null) return;
        if (imagingPage?.HasChanges != true && labPage?.HasChanges != true && examPage?.RequiresCloseGuard != true && prescriptionPage?.RequiresCloseGuard != true &&
            paperDefaultsPage?.HasChanges != true && !dialogs.IsOpen && !printing) return;
        args.Cancel = true;
        if (changingPage || dialogs.IsOpen || printing) return;
        changingPage = true;
        try
        {
            if (await ConfirmCurrentLeaveAsync("Đóng ứng dụng"))
            {
                allowClose = true;
                DispatcherQueue.TryEnqueue(Close);
            }
        }
        finally { changingPage = false; }
    }

    private async void LogoutClicked(object sender, RoutedEventArgs args)
    {
        if (busy || session is null || printing || dialogs.IsOpen || changingPage || accountPage?.IsWorking == true || billingPage?.IsWorking == true || clsPage?.IsWorking == true || labPage?.IsWorking == true || imagingPage?.IsWorking == true || stockPage?.IsWorking == true || salesPage?.IsWorking == true || settlementPage?.IsWorking == true || catalogPage?.IsWorking == true || practicePage?.IsWorking == true || paperDefaultsPage?.IsWorking == true || groupExamPage?.IsWorking == true || appointmentPage?.IsWorking == true) return;
        if (examPage is not null || prescriptionPage is not null || labPage is not null || imagingPage is not null || paperDefaultsPage is not null)
        {
            changingPage = true;
            try { if (!await ConfirmCurrentLeaveAsync("Đăng xuất")) return; }
            finally { changingPage = false; }
        }
        if (closed || session is null) return;
        var current = session;
        ReleaseWorkspace();
        session = null;
        busy = true;
        LoginView.IsEnabled = false;
        // SignOutAsync clears the in-memory state synchronously before its first await.
        var signOut = current.SignOutAsync(lifetime.Token);
        ResetWorkspaceView();
        try { await signOut; }
        catch (Exception e) when (e is HttpRequestException or OperationCanceledException)
        { ShowLoginError("Đã đăng xuất trên máy này. Chưa xác nhận hủy phiên trên máy chủ."); }
        finally
        {
            current.Dispose();
            busy = false;
            if (!closed) LoginView.IsEnabled = true;
        }
    }

    private void ReturnToLogin(string message)
    {
        if (closed) return;
        ReleaseWorkspace();
        session?.Dispose();
        session = null;
        ResetWorkspaceView();
        LoginError.Severity = InfoBarSeverity.Informational;
        LoginError.Message = message;
        LoginError.IsOpen = true;
    }

    private void ResetWorkspaceView()
    {
        rebuilding = true;
        screen = null;
        Navigation.SelectedItem = null;
        Navigation.MenuItems.Clear();
        Navigation.FooterMenuItems.Clear();
        PageContent.Content = null;
        IdentityLabel.Text = string.Empty;
        Navigation.Visibility = Visibility.Collapsed;
        LoginView.Visibility = Visibility.Visible;
        LoginError.IsOpen = false;
        StatusText.Text = "Chưa đăng nhập · Kết nối HTTPS";
        StatusDot.Fill = (Brush)Application.Current.Resources["ClinicQuiet"];
        Password.Password = string.Empty;
        rebuilding = false;
    }

    private void ReleaseWorkspace()
    {
        dialogs.Close();
        SetDocuments([]);
        examPage?.Dispose();
        examPage = null;
        prescriptionPage?.Dispose();
        prescriptionPage = null;
        clsPage?.Dispose();
        clsPage = null;
        labPage?.Dispose();
        labPage = null;
        imagingPage?.Dispose();
        imagingPage = null;
        billingPage?.Dispose();
        billingPage = null;
        stockPage?.Dispose();
        stockPage = null;
        salesPage?.Dispose();
        salesPage = null;
        settlementPage?.Dispose();
        settlementPage = null;
        practicePage?.Dispose();
        practicePage = null;
        paperDefaultsPage?.Dispose();
        paperDefaultsPage = null;
        appointmentPage?.Dispose();
        appointmentPage = null;
        groupExamPage?.Dispose();
        groupExamPage = null;
        catalogPage?.Dispose();
        catalogPage = null;
        accountPage?.Dispose();
        accountPage = null;
        workspaceLifetime?.Cancel();
        workspaceLifetime?.Dispose();
        workspaceLifetime = null;
        clinic = null;
        receptionPage = null;
        queuePage = null;
    }

    private async void PrintClicked(object sender, RoutedEventArgs args) => await PreviewAsync();

    private static bool UsesDocumentChoice(Screen active) =>
        active is Screen.GroupExam or Screen.Cls or Screen.Settlement or Screen.Reports or Screen.Billing or Screen.DrugSales;

    // The list is rebuilt when a row/day is selected, cleared or refreshed.
    // Do not reveal hidden editing pages to print approved results at reception.
    private void SetDocuments(IReadOnlyList<PrintChoice> choices)
    {
        printChoices = choices;
        DocumentChoice.Items.Clear();
        foreach (var choice in choices) DocumentChoice.Items.Add(choice.Label);
        var visible = choices.Count != 0 && screen is Screen active && UsesDocumentChoice(active)
            && session?.User is Identity user && NavigationPolicy.CanPrint(active, user.Roles);
        DocumentChoice.Visibility = PrintButton.Visibility =
            visible ? Visibility.Visible : Visibility.Collapsed;
        if (visible) DocumentChoice.SelectedIndex = 0;
    }

    private (PrintKind Kind, long? Id)? CurrentPrintTarget(Screen active) => active switch
    {
        Screen.Appointments => (PrintKind.Appointment, appointmentPage?.PrintId),
        Screen.Exam => (PrintKind.Exam, examPage?.PrintId),
        Screen.Prescription => (PrintKind.Prescription, prescriptionPage?.PrintId),
        Screen.Lab => (PrintKind.Lab, labPage?.PrintId),
        Screen.Imaging => (PrintKind.Imaging, imagingPage?.PrintId),
        _ when UsesDocumentChoice(active) && DocumentChoice.SelectedIndex >= 0 &&
            DocumentChoice.SelectedIndex < printChoices.Count =>
                (printChoices[DocumentChoice.SelectedIndex].Kind, printChoices[DocumentChoice.SelectedIndex].Id),
        _ => null
    };

    private async Task PreviewAsync()
    {
        if (printing || changingPage || dialogs.IsOpen || prescriptionPage?.IsWorking == true ||
            clsPage?.IsWorking == true || settlementPage?.IsWorking == true || billingPage?.IsWorking == true ||
            salesPage?.IsWorking == true || groupExamPage?.IsWorking == true || appointmentPage?.IsWorking == true || screen is not Screen active || session?.User is not Identity user ||
            PrintButton.Visibility != Visibility.Visible || !NavigationPolicy.CanPrint(active, user.Roles)) return;
        printing = true;
        try
        {
            if (CurrentPrintTarget(active) is not { } printTarget || printTarget.Id is not long id || clinic is null)
                throw new DocumentPrintError("Chọn chứng từ đã chốt hoặc tải lại trước khi in.");
            DocumentChoice.IsEnabled = PageContent.IsEnabled = false;
            await DocumentPdfPreview.ShowAsync(this, Root.XamlRoot, dialogs, clinic, printTarget.Kind, id,
                () => screen == active && CurrentPrintTarget(active) == printTarget,
                workspaceLifetime?.Token ?? lifetime.Token);
        }
        catch (Exception e) when (e is DocumentPrintError or ClinicProblem or HttpRequestException
            or OperationCanceledException or JsonException or InvalidOperationException or NotSupportedException
            or System.Runtime.InteropServices.COMException or TimeoutException)
        {
            if (!closed && workspaceLifetime?.IsCancellationRequested == false)
                await dialogs.ShowAsync(new ContentDialog
                {
                    XamlRoot = Root.XamlRoot, Title = "Chưa hoàn tất in",
                    Content = e switch { DocumentPrintError input => input.Message, ClinicProblem server => server.UserMessage,
                        _ => "Chưa xác nhận được PDF hoặc thao tác in. Hãy xem trước lại, không tự gửi lại." },
                    CloseButtonText = "Đóng", DefaultButton = ContentDialogButton.Close
                });
        }
        finally
        {
            printing = false;
            if (!closed) DocumentChoice.IsEnabled = PageContent.IsEnabled = true;
        }
    }

    private string Label(Screen value) => value switch
    {
        Screen.Reception => "Tiếp đón", Screen.Queue => "Hàng chờ", Screen.Appointments => "Lịch hẹn",
        Screen.GroupExam => "Khám sức khỏe đoàn",
        Screen.Exam => "Phiếu khám", Screen.Prescription => "Kê đơn",
        Screen.Cls => "Cận lâm sàng", Screen.Lab => "Kết quả xét nghiệm",
        Screen.Imaging => "Chẩn đoán hình ảnh", Screen.Billing => "Thu tiền dịch vụ", Screen.Prices => "Bảng giá",
        Screen.DrugSales => session!.User!.Roles.Any(r => r is "manager" or "reception")
            ? "Bán thuốc theo đơn" : session.User.Roles.Contains("stockkeeper") ? "Thuốc trả và giá" : "Giá thuốc",
        Screen.Settlement => "Quyết toán ngày", Screen.Reports => "Báo cáo quyết toán",
        Screen.Catalogs => "Danh mục chuẩn", Screen.ClinicProfile => "Hồ sơ phòng khám",
        Screen.Practitioners => "Người hành nghề", Screen.PaperDefaults => "Khổ giấy mặc định",
        Screen.Stock => "Kho thuốc", Screen.Accounts => "Quản trị tài khoản", Screen.MyPassword => "Đổi mật khẩu", _ => ""
    };
}
