using System.Security.Cryptography;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using MinhDuc.Core;
using Windows.Data.Pdf;
using Windows.Storage.Pickers;
using Windows.Storage.Streams;
using WinRT.Interop;

namespace MinhDuc.Shell.Pages;

internal sealed partial class ImagingPage
{
    private void EcgFiles(ImagingDetail info)
    {
        if (info.Modality != "ecg") return;
        detail.Children.Add(Title($"Điện tim · PDF ({info.EcgFiles.Length}/3)"));
        detail.Children.Add(Text("Tối đa 5 MiB và 20 trang mỗi tệp. Danh sách được khóa khi gửi duyệt."));
        if (!review && info.CanAddEcg)
            detail.Children.Add(ActionButton("Gắn PDF điện tim", UploadEcgAsync, true));
        foreach (var file in info.EcgFiles)
        {
            detail.Children.Add(Text(file.Label + "\nSHA-256: " + file.Sha256));
            var actions = Row();
            actions.Children.Add(ActionButton("Xem PDF", () => ReadEcgAsync(file, false)));
            actions.Children.Add(ActionButton("Tải PDF", () => ReadEcgAsync(file, true), true));
            detail.Children.Add(actions);
        }
    }

    private async Task UploadEcgAsync()
    {
        var picker = new FileOpenPicker();
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(window));
        picker.FileTypeFilter.Add(".pdf");
        var picked = await picker.PickSingleFileAsync();
        if (picked is null || scope.IsCancellationRequested) return;
        using var stream = await picked.OpenReadAsync();
        var size = stream.Size;
        if (size is 0 or > ImagingDesk.MaxEcg) throw new ImagingError("Chọn tệp PDF không rỗng, tối đa 5 MiB.");
        using var reader = new DataReader(stream);
        if (await reader.LoadAsync((uint)size) != size || stream.Size != size)
            throw new ImagingError("Không đọc đủ tệp điện tim. Hãy kiểm tra tệp nguồn.");
        var bytes = new byte[(int)size];
        string? id;
        try
        {
            reader.ReadBytes(bytes);
            id = await desk.UploadEcgAsync(bytes, picked.Name, scope);
        }
        finally { CryptographicOperations.ZeroMemory(bytes); }
        if (id is not null) await RefreshAsync("Đã gắn PDF vào phiếu điện tim.");
    }

    private async Task ReadEcgAsync(EcgFile file, bool download)
    {
        if (download && !await AccountConfirmation.ShowAsync(dialogs, XamlRoot, "Lưu PDF điện tim?",
            file.Label + "\nĐây là tài liệu lâm sàng. Chỉ chọn nơi lưu được bảo vệ.", "Chọn nơi lưu", scope)) return;
        byte[] bytes;
        try { bytes = await desk.ReadEcgAsync(file, download, scope); }
        finally { if (approveButton is not null) approveButton.IsEnabled = desk.CanApprove; }
        try
        {
            scope.ThrowIfCancellationRequested();
            if (download)
            {
                var picker = new FileSavePicker { SuggestedFileName = "dien-tim" };
                InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(window));
                picker.FileTypeChoices.Add("PDF", new List<string> { ".pdf" });
                var picked = await picker.PickSaveFileAsync();
                if (picked is null || scope.IsCancellationRequested) return;
                if (!picked.FileType.Equals(".pdf", StringComparison.OrdinalIgnoreCase))
                    throw new ImagingError("Chỉ lưu dưới dạng PDF.");
                await Windows.Storage.FileIO.WriteBytesAsync(picked, bytes);
                return;
            }
            using var memory = new InMemoryRandomAccessStream();
            using (var writer = new DataWriter(memory.GetOutputStreamAt(0)))
            {
                writer.WriteBytes(bytes);
                await writer.StoreAsync();
                await writer.FlushAsync();
                writer.DetachStream().Dispose();
            }
            memory.Seek(0);
            var pdf = await PdfDocument.LoadFromStreamAsync(memory);
            if (pdf.IsPasswordProtected || pdf.PageCount != file.Pages)
                throw new ImagingError("Không xác minh được số trang PDF điện tim.");
            var gallery = new StackPanel { Spacing = 8 };
            for (uint i = 0; i < pdf.PageCount; i++)
            {
                scope.ThrowIfCancellationRequested();
                using var page = pdf.GetPage(i);
                using var bitmap = new InMemoryRandomAccessStream();
                var options = page.Size.Width >= page.Size.Height
                    ? new PdfPageRenderOptions { DestinationWidth = 1200 }
                    : new PdfPageRenderOptions { DestinationHeight = 1200 };
                await page.RenderToStreamAsync(bitmap, options);
                bitmap.Seek(0);
                var image = new BitmapImage();
                await image.SetSourceAsync(bitmap);
                gallery.Children.Add(new Image { Source = image, Stretch = Stretch.Uniform, MaxWidth = 510 });
            }
            scope.ThrowIfCancellationRequested();
            var zoom = new ScrollViewer { Content = gallery, ZoomMode = ZoomMode.Enabled, MaxHeight = 460,
                HorizontalScrollBarVisibility = ScrollBarVisibility.Auto };
            await dialogs.ShowAsync(new ContentDialog { XamlRoot = XamlRoot, Title = "Điện tim · SHA-256 khớp",
                Content = zoom, CloseButtonText = "Quay lại", DefaultButton = ContentDialogButton.Close });
        }
        finally { CryptographicOperations.ZeroMemory(bytes); }
    }
}
