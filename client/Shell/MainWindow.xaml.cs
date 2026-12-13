using System.Net.Http;
using System.Text.Json;
using Microsoft.UI.Xaml;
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
    private bool busy;
    private bool closed;
    private bool rebuilding;
    private bool printing;
    private ShellPrint? printer;

    public MainWindow()
    {
        InitializeComponent();
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(TitleBar);
        Root.Loaded += LoadBrand;
        AppWindow.Resize(new Windows.Graphics.SizeInt32(1120, 720));
        RegisterShortcut(VirtualKey.F2, 2);
        RegisterShortcut(VirtualKey.F4, 4);
        Closed += (_, _) =>
        {
            closed = true;
            lifetime.Cancel();
            session?.Dispose();
            session = null;
            Password.Password = string.Empty;
            printer?.Dispose();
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
            if (action == Shortcut.None || printing) return;
            args.Handled = true;
            if (action == Shortcut.Reception) Select(Screen.Reception);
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
        LoginError.Message = message;
        LoginError.IsOpen = true;
    }

    private void ShowWorkspace(Identity user)
    {
        rebuilding = true;
        Navigation.MenuItems.Clear();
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
            Navigation.MenuItems.Add(item);
        }
        IdentityLabel.Text = user.DisplayName;
        LoginView.Visibility = Visibility.Collapsed;
        Navigation.Visibility = Visibility.Visible;
        StatusText.Text = "Đã xác thực qua HTTPS · Chỉ dùng dữ liệu thử";
        StatusDot.Fill = (Brush)Application.Current.Resources["ClinicGreen"];
        rebuilding = false;
        if (Navigation.MenuItems.Count > 0)
        {
            var first = (NavigationViewItem)Navigation.MenuItems[0];
            if (Enum.TryParse<Screen>(first.Tag as string, out var initial)) Select(initial);
        }
        else
        {
            PageTitle.Text = "Không gian làm việc";
            PageContent.Content = Placeholder("Vai trò này chưa có màn hình trong phạm vi K5.");
            PrintButton.Visibility = Visibility.Collapsed;
        }
    }

    private void SelectionChanged(NavigationView sender, NavigationViewSelectionChangedEventArgs args)
    {
        if (!rebuilding && args.SelectedItem is NavigationViewItem item &&
            Enum.TryParse<Screen>(item.Tag as string, out var selected)) Select(selected);
    }

    private void Select(Screen selected)
    {
        if (screen == selected || session?.User is not Identity user || !NavigationPolicy.Allows(selected, user.Roles))
            return;
        screen = selected;
        PageTitle.Text = Label(selected);
        PrintButton.Visibility = Visibility.Visible;
        PageContent.Content = selected switch
        {
            Screen.Queue => new QueuePage(),
            Screen.Exam or Screen.Prescription => new ClinicalPlaceholder(Label(selected)),
            _ => Placeholder("Trang giữ chỗ. K5 chưa tìm hồ sơ hoặc tạo lượt tiếp đón.")
        };
        Navigation.SelectedItem = Navigation.MenuItems.OfType<NavigationViewItem>()
            .FirstOrDefault(item => item.Tag as string == selected.ToString());
    }

    private static Border Placeholder(string text)
    {
        var resources = Application.Current.Resources;
        return new Border
        {
            Padding = new Thickness(16), VerticalAlignment = VerticalAlignment.Top,
            BorderBrush = (Brush)resources["ClinicLine"], BorderThickness = new Thickness(1),
            Background = (Brush)resources["ClinicWhite"], CornerRadius = (CornerRadius)resources["ClinicCardRadius"],
            Child = new TextBlock { Text = text, TextWrapping = TextWrapping.Wrap }
        };
    }

    private async void LogoutClicked(object sender, RoutedEventArgs args)
    {
        if (busy || session is null || printing) return;
        var current = session;
        session = null;
        busy = true;
        LoginView.IsEnabled = false;
        // SignOutAsync clears the in-memory state synchronously before its first await.
        var signOut = current.SignOutAsync(lifetime.Token);
        rebuilding = true;
        screen = null;
        Navigation.SelectedItem = null;
        Navigation.MenuItems.Clear();
        PageContent.Content = null;
        IdentityLabel.Text = string.Empty;
        Navigation.Visibility = Visibility.Collapsed;
        LoginView.Visibility = Visibility.Visible;
        LoginError.IsOpen = false;
        StatusText.Text = "Chưa đăng nhập · Chỉ dùng dữ liệu thử";
        StatusDot.Fill = (Brush)Application.Current.Resources["ClinicQuiet"];
        rebuilding = false;
        try { await signOut; }
        catch (Exception e) when (e is HttpRequestException or OperationCanceledException)
        { ShowLoginError("Đã đăng xuất trên máy này. Chưa xác nhận hủy phiên trên máy chủ."); }
        finally
        {
            current.Dispose();
            busy = false;
            if (!closed)
            {
                Password.Password = string.Empty;
                LoginView.IsEnabled = true;
            }
        }
    }

    private async void PrintClicked(object sender, RoutedEventArgs args) => await PreviewAsync();

    private async Task PreviewAsync()
    {
        if (printing || screen is not Screen active || session?.User is not Identity user ||
            !NavigationPolicy.Allows(active, user.Roles)) return;
        printing = true;
        try
        {
            var document = active switch
            {
                Screen.Exam => "Phiếu khám mẫu",
                Screen.Prescription => "Đơn thuốc mẫu",
                _ => "Phiếu tiếp đón mẫu"
            };
            var title = "Phòng khám Minh Đức · " + document;
            const string disclaimer = "BẢN GIẢ LẬP · KHÔNG CÓ GIÁ TRỊ SỬ DỤNG";
            var content = new StackPanel { Spacing = 10 };
            content.Children.Add(new TextBlock { Text = title, TextWrapping = TextWrapping.Wrap });
            content.Children.Add(new TextBlock { Text = disclaimer, TextWrapping = TextWrapping.Wrap });
            var dialog = new ContentDialog
            {
                XamlRoot = Root.XamlRoot, Title = "Xem trước khi in", Content = content,
                PrimaryButtonText = "In", CloseButtonText = "Đóng", DefaultButton = ContentDialogButton.Close
            };
            if (await dialog.ShowAsync() != ContentDialogResult.Primary || closed) return;
            try
            {
                printer ??= new ShellPrint(this);
                if (await printer.ShowAsync(title, disclaimer)) return;
            }
            catch (Exception e) when (e is InvalidOperationException or NotSupportedException or System.Runtime.InteropServices.COMException)
            {
                // The OS may not have a printer or may disallow printing on this device.
            }
            if (!closed) await new ContentDialog
            {
                XamlRoot = Root.XamlRoot, Title = "Không mở được hộp thoại in của Windows", CloseButtonText = "Đóng"
            }.ShowAsync();
        }
        finally { printing = false; }
    }

    private static string Label(Screen value) => value switch
    {
        Screen.Reception => "Tiếp đón", Screen.Queue => "Hàng chờ",
        Screen.Exam => "Phiếu khám", Screen.Prescription => "Kê đơn", _ => ""
    };
}
