using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Microsoft.UI.Xaml.Printing;
using MinhDuc.Core;
using Windows.Data.Pdf;
using Windows.Graphics.Printing;
using Windows.Storage.Streams;
using WinRT.Interop;

namespace MinhDuc.Shell;

// Every visual is a rendered PDF page. Never reconstruct clinical text or the
// reprint mark in XAML, and never store the PDF in a client file.
internal static class DocumentPdfPreview
{
    internal static async Task ShowAsync(Window window, XamlRoot root, DialogGate dialogs,
        ClinicApi api, PrintKind kind, long id, Func<bool> stillSelected, CancellationToken ct)
    {
        using var preview = await api.PreviewPrintAsync(kind, id, ct);
        var pages = await ReadPagesAsync(preview, ct);
        if (!stillSelected()) throw new DocumentPrintError("Chứng từ đã đổi. Hãy chọn lại trước khi in.");
        var body = new StackPanel { Spacing = 10 };
        body.Children.Add(new TextBlock { Text = "Khổ F4 (210 × 330 mm). Chỉ cấp bản in khi chọn nút bên dưới. " +
            "Nếu hủy ở cửa sổ Windows sau khi cấp, lần sau vẫn là in lại.", TextWrapping = TextWrapping.Wrap });
        var send = new Button { Content = preview.Count == 0 ? "Cấp bản in đầu" : "Cấp bản in lại" };
        Pages.PrescriptionWarningDialog.SuppressEnter(send);
        body.Children.Add(send);
        var gallery = new StackPanel { Spacing = 8 };
        foreach (var image in pages) gallery.Children.Add(new Image { Source = image, Stretch = Stretch.Uniform, MaxWidth = 510 });
        body.Children.Add(new ScrollViewer { Content = gallery, MaxHeight = 430 });
        var modal = new ContentDialog { XamlRoot = root, Title = "Xem trước PDF từ máy chủ",
            Content = body, CloseButtonText = "Quay lại", DefaultButton = ContentDialogButton.Close };
        var confirmed = false;
        send.Click += (_, _) => { confirmed = true; modal.Hide(); };
        await dialogs.ShowAsync(modal);
        gallery.Children.Clear();
        pages.Clear();
        if (!confirmed) return;
        ct.ThrowIfCancellationRequested();
        if (!stillSelected()) throw new DocumentPrintError("Chứng từ đã đổi. Hãy xem trước lại.");
        using var issued = await api.IssuePrintAsync(preview, ct);
        try
        {
            var finalPages = await ReadPagesAsync(issued, ct);
            using var print = new DocumentPdfPrint(window, finalPages);
            if (await print.ShowAsync(ct)) return;
        }
        catch (Exception e) when (e is not OperationCanceledException)
        {
            // A copy was issued; don't leak driver text or automatically issue another.
        }
        throw new DocumentPrintError($"Đã cấp lượt in {issued.Count}, chưa xác nhận gửi tới máy in. " +
            "Kiểm tra khổ F4 (210 × 330 mm), chiều dọc, một bản. Lần sau phải in lại.");
    }

    private static async Task<List<BitmapImage>> ReadPagesAsync(PrintTicket ticket, CancellationToken ct)
    {
        using var memory = new InMemoryRandomAccessStream();
        using (var output = new DataWriter(memory.GetOutputStreamAt(0)))
        {
            output.WriteBytes(ticket.Data);
            await output.StoreAsync();
            await output.FlushAsync();
            output.DetachStream().Dispose();
        }
        memory.Seek(0);
        var pdf = await PdfDocument.LoadFromStreamAsync(memory);
        if (pdf.IsPasswordProtected || pdf.PageCount is 0 or > 48)
            throw new DocumentPrintError("PDF không hợp lệ hoặc vượt giới hạn số trang.");
        var pages = new List<BitmapImage>();
        for (uint i = 0; i < pdf.PageCount; i++)
        {
            ct.ThrowIfCancellationRequested();
            using var page = pdf.GetPage(i);
            if (!DocumentPdfPrint.IsF4(page.Size.Width, page.Size.Height))
                throw new DocumentPrintError("PDF máy chủ không đúng khổ F4 (210 × 330 mm).");
            using var bitmap = new InMemoryRandomAccessStream();
            await page.RenderToStreamAsync(bitmap, new PdfPageRenderOptions { DestinationWidth = 980 });
            bitmap.Seek(0);
            var image = new BitmapImage();
            await image.SetSourceAsync(bitmap);
            pages.Add(image);
        }
        return pages;
    }
}

internal sealed class DocumentPdfPrint : IDisposable
{
    private readonly nint hwnd;
    private readonly PrintManager manager;
    private readonly PrintDocument output = new();
    private readonly IPrintDocumentSource source;
    private readonly List<BitmapImage> bitmaps;
    private readonly List<FrameworkElement> pages = [];
    private readonly TaskCompletionSource<bool> completed = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private int requested;
    private volatile bool submitted;

    internal DocumentPdfPrint(Window window, List<BitmapImage> bitmaps)
    {
        this.bitmaps = bitmaps;
        hwnd = WindowNative.GetWindowHandle(window);
        manager = PrintManagerInterop.GetForWindow(hwnd);
        source = output.DocumentSource;
        output.Paginate += Paginate;
        output.GetPreviewPage += Preview;
        output.AddPages += AddPages;
        manager.PrintTaskRequested += Request;
    }

    internal static bool IsF4(double width, double height) =>
        Math.Abs(width - 210.0 * 96 / 25.4) <= 2 && Math.Abs(height - 330.0 * 96 / 25.4) <= 2;

    internal async Task<bool> ShowAsync(CancellationToken ct) =>
        await PrintManagerInterop.ShowPrintUIForWindowAsync(hwnd) &&
        await completed.Task.WaitAsync(TimeSpan.FromMinutes(2), ct);

    private void Request(PrintManager sender, PrintTaskRequestedEventArgs args)
    {
        if (Interlocked.Exchange(ref requested, 1) != 0) return;
        var task = args.Request.CreatePrintTask("Chứng từ F4 Minh Đức", request => request.SetSource(source));
        task.Completed += (_, result) => completed.TrySetResult(result.Completion == PrintTaskCompletion.Submitted && submitted);
        try
        {
            task.Options.Orientation = PrintOrientation.Portrait;
            task.Options.NumberOfCopies = 1;
            task.Options.DisplayedOptions.Clear();
            task.Options.DisplayedOptions.Add(StandardPrintTaskOptions.MediaSize);
        }
        catch (Exception) { completed.TrySetResult(false); }
    }

    private void Paginate(object sender, PaginateEventArgs args)
    {
        pages.Clear();
        var o = args.PrintTaskOptions;
        var description = o.GetPageDescription(0);
        var size = description.PageSize;
        var rect = description.ImageableRect;
        if (IsF4(size.Width, size.Height) && o.NumberOfCopies == 1 &&
            o.Orientation == PrintOrientation.Portrait && rect.Width > 0 && rect.Height > 0)
        {
            foreach (var bitmap in bitmaps)
            {
                var image = new Image { Source = bitmap, Width = rect.Width, Height = rect.Height, Stretch = Stretch.Uniform };
                var page = new Canvas { Width = size.Width, Height = size.Height };
                Canvas.SetLeft(image, rect.X);
                Canvas.SetTop(image, rect.Y);
                page.Children.Add(image);
                page.Measure(size);
                page.Arrange(new Windows.Foundation.Rect(0, 0, size.Width, size.Height));
                pages.Add(page);
            }
        }
        output.SetPreviewPageCount(pages.Count, PreviewPageCountType.Final);
    }

    private void Preview(object sender, GetPreviewPageEventArgs args)
    {
        if (args.PageNumber > 0 && args.PageNumber <= pages.Count)
            output.SetPreviewPage(args.PageNumber, pages[args.PageNumber - 1]);
    }

    private void AddPages(object sender, AddPagesEventArgs args)
    {
        var o = args.PrintTaskOptions;
        var size = o.GetPageDescription(0).PageSize;
        if (!submitted && pages.Count > 0 && o.NumberOfCopies == 1 &&
            o.Orientation == PrintOrientation.Portrait && IsF4(size.Width, size.Height))
        {
            submitted = true;
            foreach (var page in pages) output.AddPage(page);
        }
        output.AddPagesComplete();
    }

    public void Dispose()
    {
        manager.PrintTaskRequested -= Request;
        output.Paginate -= Paginate;
        output.GetPreviewPage -= Preview;
        output.AddPages -= AddPages;
        pages.Clear();
        bitmaps.Clear();
    }
}
