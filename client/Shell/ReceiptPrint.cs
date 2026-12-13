using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Printing;
using MinhDuc.Core;
using Windows.Graphics.Printing;
using WinRT.Interop;

namespace MinhDuc.Shell;

// One PrintDocument per server issuance. No retained receipt in ShellPrint,
// no window capture, file export, automatic printing or patient name in job title.
internal sealed class ReceiptPrint : IDisposable
{
    private readonly nint hwnd;
    private readonly PrintManager manager;
    private readonly PrintDocument document = new();
    private readonly IPrintDocumentSource source;
    private readonly ReceiptText paper;
    private readonly List<FrameworkElement> pages = [];
    private readonly TaskCompletionSource<bool> completed = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private int requested;
    private volatile bool submitted;

    internal ReceiptPrint(Window window, ReceiptText paper)
    {
        if (paper.IsPreview) throw new InvalidOperationException();
        this.paper = paper;
        hwnd = WindowNative.GetWindowHandle(window);
        manager = PrintManagerInterop.GetForWindow(hwnd);
        source = document.DocumentSource;
        document.Paginate += Paginate;
        document.GetPreviewPage += Preview;
        document.AddPages += AddPages;
        manager.PrintTaskRequested += Request;
    }

    public async Task<bool> ShowAsync(CancellationToken scope)
    {
        if (!await PrintManagerInterop.ShowPrintUIForWindowAsync(hwnd)) return false;
        // A driver that never reports completion must not trap the user in Billing.
        return await completed.Task.WaitAsync(TimeSpan.FromMinutes(2), scope);
    }

    private void Request(PrintManager sender, PrintTaskRequestedEventArgs args)
    {
        if (Interlocked.Exchange(ref requested, 1) != 0) return;
        var task = args.Request.CreatePrintTask("Biên lai Minh Đức", request => request.SetSource(source));
        task.Completed += (_, result) => completed.TrySetResult(
            result.Completion == PrintTaskCompletion.Submitted && submitted);
        try
        {
            task.Options.MediaSize = PrintMediaSize.IsoA4;
            task.Options.Orientation = PrintOrientation.Portrait;
            task.Options.NumberOfCopies = 1;
            task.Options.DisplayedOptions.Clear();
        }
        catch (Exception) { completed.TrySetResult(false); }
    }

    private static bool Supported(PrintTaskOptions options) =>
        options.MediaSize == PrintMediaSize.IsoA4 && options.NumberOfCopies == 1 &&
        options.Orientation == PrintOrientation.Portrait;

    private void Paginate(object sender, PaginateEventArgs args)
    {
        pages.Clear();
        if (Supported(args.PrintTaskOptions))
        {
            var description = args.PrintTaskOptions.GetPageDescription(0);
            var area = description.ImageableRect;
            // Keep the entire document inside this printer's actual hard margins.
            var width = area.Width - 48;
            var height = area.Height - 48;
            if (width >= 400 && height >= 600)
            {
                var lines = new Queue<string>(paper.Lines);
                while (lines.Count != 0)
                {
                    var body = new StackPanel { Width = width, Spacing = 8, RequestedTheme = ElementTheme.Light };
                    body.Children.Add(Line(paper.Heading, true));
                    body.Children.Add(Line(paper.Stamp, true));
                    body.Children.Add(Line($"Trang {pages.Count + 1}", false));
                    var before = lines.Count;
                    while (lines.TryPeek(out var text))
                    {
                        body.Children.Add(Line(text, text.StartsWith("TỔNG ĐÃ THU:", StringComparison.Ordinal)));
                        body.Measure(new Windows.Foundation.Size(width, double.PositiveInfinity));
                        if (body.DesiredSize.Height > height)
                        {
                            body.Children.RemoveAt(body.Children.Count - 1);
                            break;
                        }
                        lines.Dequeue();
                    }
                    if (before == lines.Count) { pages.Clear(); break; }
                    var page = new Canvas { Width = description.PageSize.Width, Height = description.PageSize.Height };
                    Canvas.SetLeft(body, area.X + 24);
                    Canvas.SetTop(body, area.Y + 24);
                    page.Children.Add(body);
                    page.Measure(description.PageSize);
                    page.Arrange(new Windows.Foundation.Rect(0, 0, page.Width, page.Height));
                    pages.Add(page);
                }
            }
        }
        document.SetPreviewPageCount(pages.Count, PreviewPageCountType.Final);
    }

    private static TextBlock Line(string text, bool heading) => new()
    {
        Text = text, TextWrapping = TextWrapping.Wrap,
        FontSize = (double)Application.Current.Resources[heading ? "ClinicSectionSize" : "ClinicBodySize"],
        FontWeight = heading ? Microsoft.UI.Text.FontWeights.Bold : Microsoft.UI.Text.FontWeights.Normal
    };

    private void Preview(object sender, GetPreviewPageEventArgs args)
    {
        if (args.PageNumber > 0 && args.PageNumber <= pages.Count)
            document.SetPreviewPage(args.PageNumber, pages[args.PageNumber - 1]);
    }

    private void AddPages(object sender, AddPagesEventArgs args)
    {
        if (!submitted && pages.Count != 0 && Supported(args.PrintTaskOptions))
        {
            submitted = true;
            foreach (var page in pages) document.AddPage(page);
        }
        document.AddPagesComplete();
    }

    public void Dispose()
    {
        manager.PrintTaskRequested -= Request;
        document.Paginate -= Paginate;
        document.GetPreviewPage -= Preview;
        document.AddPages -= AddPages;
        pages.Clear();
    }
}
