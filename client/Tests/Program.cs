using System.Net;
using System.Net.Security;
using System.Net.Sockets;
using System.Reflection;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Xml.Linq;
using MinhDuc.Core;

var screens = Enum.GetValues<Screen>();
var k5Cases = new (string Name, Func<Task> Run)[]
{
    ("Navigation for all twelve server roles", Sync(() =>
    {
        Dictionary<string, Screen[]> expected = new()
        {
            ["reception"] = [Screen.Reception, Screen.Queue, Screen.Cls, Screen.Billing, Screen.Prices, Screen.Stock, Screen.DrugSales, Screen.Settlement, Screen.Catalogs, Screen.Appointments],
            ["doctor"] = [Screen.Queue, Screen.Exam, Screen.Prescription, Screen.Cls, Screen.Lab, Screen.Imaging, Screen.Prices, Screen.Stock, Screen.DrugSales, Screen.Catalogs],
            ["nurse"] = [Screen.Queue], ["lab"] = [Screen.Catalogs], ["lab_tech"] = [Screen.Lab], ["imaging_tech"] = [Screen.Imaging], ["pharmacy"] = [], ["cashier"] = [Screen.GroupExam],
            ["manager"] = [Screen.Queue, Screen.Cls, Screen.Billing, Screen.Prices, Screen.Stock, Screen.DrugSales, Screen.Settlement, Screen.Reports, Screen.Catalogs, Screen.ClinicProfile, Screen.Practitioners, Screen.PaperDefaults, Screen.Appointments, Screen.GroupExam], ["admin"] = [Screen.Accounts, Screen.Catalogs], ["ksk"] = [Screen.GroupExam],
            ["stockkeeper"] = [Screen.Stock, Screen.DrugSales, Screen.Catalogs]
        };
        foreach (var (role, allowed) in expected)
            Check(screens.Where(s => NavigationPolicy.Allows(s, [role])).SequenceEqual(allowed.Append(Screen.MyPassword)), role);
    })),
    ("Composite and unrecognized roles", Sync(() =>
    {
        Check(screens.All(s => NavigationPolicy.Allows(s, ["reception", "doctor", "admin", "manager"])), "combined");
        Check(screens.Where(s => NavigationPolicy.Allows(s, ["Doctor", "unknown"])).SequenceEqual([Screen.MyPassword]),
            "unrecognized role: session password only");
    })),
    ("F2 reception; F4 Print Preview only after sign-in, on an allowed screen", Sync(() =>
    {
        Check(NavigationPolicy.Resolve(true, ["reception"], Screen.Queue, 2) == Shortcut.Reception, "F2");
        Check(NavigationPolicy.Resolve(true, ["doctor"], Screen.Queue, 2) == Shortcut.None, "gated F2");
        Check(NavigationPolicy.Resolve(true, ["doctor"], Screen.Exam, 4) == Shortcut.PrintPreview, "F4");
        Check(NavigationPolicy.Resolve(true, ["nurse"], Screen.Exam, 4) == Shortcut.None, "gated F4");
        Check(NavigationPolicy.Resolve(false, ["reception"], Screen.Queue, 2) == Shortcut.None, "signed out F2");
        Check(NavigationPolicy.Resolve(false, ["reception"], Screen.Queue, 4) == Shortcut.None, "signed out F4");
    })),
    ("Only HTTPS origins; default TLS validation with no redirects or cookies", Sync(() =>
    {
        Check(ClinicEndpoint.Validate("https://clinic.internal:8443").Port == 8443, "valid");
        foreach (var bad in new[] { "http://127.0.0.1", "http://clinic.internal", "file:///etc/passwd",
                                    "https://user@clinic.internal", "https://clinic.internal/login",
                                    "https://clinic.internal?auth=1", "https://clinic.internal/#login" })
        {
            try { ClinicEndpoint.Validate(bad); }
            catch (ArgumentException) { continue; }
            throw new Exception("accepted forbidden origin");
        }
        using var handler = ClinicEndpoint.Transport();
        Check(handler.ServerCertificateCustomValidationCallback is null, "TLS platform default");
        Check(!handler.AllowAutoRedirect && !handler.UseCookies, "no redirects or cookie persistence");
    })),
    ("Live HTTPS trust: reject an untrusted self-signed loopback certificate", RejectUntrustedCertificate),
    ("Server session roles only; sign-out revokes remotely and zeroes local token", async () =>
    {
        using var identity = new ClinicSession(new Uri("https://clinic.internal"), new ScriptedApi());
        await identity.SignInAsync("demo", "synthetic-only", default);
        Check(identity.User!.Roles.SequenceEqual(new[] { "nurse" }), "only roles from GET session");
        var buffer = TokenBuffer(identity);
        Check(buffer is { Length: 64 } && buffer.Any(b => b != 0), "live token");
        using var newSession = new ClinicSession(new Uri("https://clinic.internal"), new ScriptedApi());
        Check(newSession.User is null && TokenBuffer(newSession) is null, "new session does not restore state");
        await identity.SignOutAsync(default);
        Check(identity.User is null && TokenBuffer(identity) is null && buffer!.All(b => b == 0), "sign-out cleanup");
    }),
    ("Dispose clears memory; failed sign-out clears before the network", async () =>
    {
        using var first = new ClinicSession(new Uri("https://clinic.internal"), new ScriptedApi(failLogout: true));
        await first.SignInAsync("demo", "synthetic-only", default);
        var bytes = TokenBuffer(first)!;
        await Throws<HttpRequestException>(() => first.SignOutAsync(default));
        Check(first.User is null && TokenBuffer(first) is null && bytes.All(b => b == 0), "failed logout");
        using var second = new ClinicSession(new Uri("https://clinic.internal"), new ScriptedApi());
        await second.SignInAsync("demo", "synthetic-only", default);
        bytes = TokenBuffer(second)!;
        second.Dispose();
        Check(second.User is null && TokenBuffer(second) is null && bytes.All(b => b == 0), "dispose");
    }),
    ("Reject malformed/locked identity without keeping its token or roles", async () =>
    {
        using var session = new ClinicSession(new Uri("https://clinic.internal"), new ScriptedApi(locked: true));
        await Throws<LoginRejectedException>(() => session.SignInAsync("demo", "synthetic-only", default));
        Check(TokenBuffer(session) is null && session.User is null, "invalid session was not published");
    }),
    ("Shell contract: clinical sticky only, 36-DIP rows, shortcuts, same logo", Sync(VerifyShell)),
    ("K11: safe confirmations, secret inputs and cleanup on navigation", Sync(K11UiCases.Run)),
    ("Source guard: no session persistence/logging or TLS bypass hooks", Sync(VerifyNoPersistence)),
};

var cases = k5Cases
    .Concat(K6Cases.All()).Concat(K7Cases.All()).Concat(K9Cases.All()).Concat(K11Cases.All()).Concat(K13Cases.All()).Concat(K14Cases.All()).Concat(K15Cases.All()).Concat(K16Cases.All()).Concat(K17Cases.All()).Concat(K18Cases.All()).Concat(K19Cases.All()).Concat(K20Cases.All()).Concat(K21Cases.All()).Concat(K22Cases.All()).Concat(K24Cases.All()).Concat(K25Cases.All())
    .Concat(K27Cases.All())
    .Append(("K12: deployed HTTPS origin, no credentials or paths", Sync(TestDeploymentEndpoint))).ToArray();
var failures = 0;
foreach (var (name, run) in cases)
{
    try { await run(); Console.WriteLine("PASS " + name); }
    catch (Exception e) { failures++; Console.Error.WriteLine($"FAIL {name}: {e.GetType().Name}: {e.Message}"); }
}
Console.WriteLine($"Client K5/K6/K7/K9/K11/K12/K13/K14/K15/K16/K17/K18/K19/K20/K21/K22/K24/K25/K26/K27: {cases.Length - failures}/{cases.Length} passed");
return failures == 0 ? 0 : 1;

static void TestDeploymentEndpoint()
{
    var root = Directory.CreateTempSubdirectory("minhduc-k12-client-");
    try
    {
        var app = root.CreateSubdirectory("app").FullName;
        var cfg = Path.Combine(root.FullName, "server-url.txt");
        Check(DeploymentEndpoint.Read(app) is null, "missing config");
        File.WriteAllText(cfg, "https://clinic.internal:8443\r\n");
        Check(DeploymentEndpoint.Read(app) == "https://clinic.internal:8443/", "preload HTTPS");
        Check(DeploymentEndpoint.Read(root.FullName) is null, "only deployed layout");
        foreach (var bad in new[] { "http://clinic.internal", "https://x@clinic.internal/",
            "https://clinic.internal/api", "https://clinic.internal/?x=1",
            "https://clinic.internal/\nhttps://other.internal/", new string('x', 2049) })
        {
            File.WriteAllText(cfg, bad);
            Check(DeploymentEndpoint.Read(app) is null, "reject invalid file");
        }
    }
    finally { root.Delete(true); }
}

static Func<Task> Sync(Action action) => () => { action(); return Task.CompletedTask; };
static void Check(bool condition, string reason) { if (!condition) throw new Exception(reason); }
static byte[]? TokenBuffer(ClinicSession instance) =>
    (byte[]?)typeof(ClinicSession).GetField("bearer", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(instance);

static async Task Throws<T>(Func<Task> operation) where T : Exception
{
    try { await operation(); }
    catch (T) { return; }
    throw new Exception($"Expected {typeof(T).Name}");
}

static async Task RejectUntrustedCertificate()
{
    using var rsa = RSA.Create(2048);
    var request = new CertificateRequest("CN=localhost", rsa, HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1);
    var san = new SubjectAlternativeNameBuilder();
    san.AddIpAddress(IPAddress.Loopback);
    request.CertificateExtensions.Add(san.Build());
    using var issued = request.CreateSelfSigned(DateTimeOffset.UtcNow.AddMinutes(-1), DateTimeOffset.UtcNow.AddMinutes(10));
    // Schannel needs an imported (non-ephemeral) private key for its server credential.
    using var cert = X509CertificateLoader.LoadPkcs12(issued.Export(X509ContentType.Pfx), (string?)null);
    using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(8));
    using var listener = new TcpListener(IPAddress.Loopback, 0);
    listener.Start();
    async Task Listen()
    {
        using var connection = await listener.AcceptTcpClientAsync(deadline.Token);
        using var ssl = new SslStream(connection.GetStream());
        try { await ssl.AuthenticateAsServerAsync(new SslServerAuthenticationOptions { ServerCertificate = cert }, deadline.Token); }
        catch (Exception e) when (e is System.Security.Authentication.AuthenticationException or IOException) { return; }
    }
    var server = Listen();
    using var session = new ClinicSession($"https://127.0.0.1:{((IPEndPoint)listener.LocalEndpoint).Port}");
    try { await session.SignInAsync("demo", "synthetic-only", deadline.Token); }
    catch (HttpRequestException error) when (error.HttpRequestError == HttpRequestError.SecureConnectionError &&
                                                   error.InnerException is System.Security.Authentication.AuthenticationException)
    {
        await server;
        return;
    }
    throw new Exception("untrusted certificate was not rejected as TLS failure");
}

static void VerifyShell()
{
    XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";
    var theme = XDocument.Load("client/Shell/Theme.xaml");
    Check(theme.Descendants().Single(n => (string?)n.Attribute(x + "Key") == "QueueRowHeight").Value == "36", "36 DIP");
    var queue = File.ReadAllText("client/Shell/Pages/QueuePage.xaml.cs");
    Check(queue.Contains("new Grid") && queue.Contains("QueueRowHeight") && queue.Contains("RowGrid(false"), "table measures data rows");
    var shell = XDocument.Load("client/Shell/MainWindow.xaml");
    Check(!shell.Descendants().Any(n => (string?)n.Attribute(x + "Name") == "AllergyBanner"), "shell has no global banner");
    Check(new[] { "TitleLogo", "LoginLogo" }.All(name => shell.Descendants().Any(n =>
          n.Name.LocalName == "Image" && (string?)n.Attribute(x + "Name") == name)), "two logo surfaces");
    var project = XDocument.Load("client/Shell/Shell.csproj");
    Check(project.Descendants("EmbeddedResource").Any(n => (string?)n.Attribute("Include") == "Assets/MinhDuc.svg"
          && (string?)n.Attribute("LogicalName") == "MinhDuc.Brand.svg"), "embedded SVG");
    foreach (var page in new[] { "ExamPage", "PrescriptionPage" })
    {
        var clinical = XDocument.Load($"client/Shell/Pages/{page}.xaml");
        var banner = clinical.Descendants().Single(n => (string?)n.Attribute(x + "Name") == "AllergyBanner");
        Check(!banner.Ancestors().Any(n => n.Name.LocalName == "ScrollViewer") &&
            banner.ElementsAfterSelf().Any(n => n.DescendantsAndSelf().Any(child => child.Name.LocalName == "ScrollViewer")),
            "pinned clinical banner, outside the scrolling body");
    }
    var shellCode = File.ReadAllText("client/Shell/MainWindow.xaml.cs");
    Check(shellCode.Contains("new PrescriptionPage(") &&
          shellCode.Contains("new ExamPage(") &&
          shellCode.Contains("VirtualKey.F2, 2") && shellCode.Contains("VirtualKey.F4, 4") &&
          shellCode.Contains("DocumentPdfPreview.ShowAsync") &&
          shell.Descendants().Any(n => (string?)n.Attribute(x + "Name") == "DocumentChoice"),
          "page-scoped banner and wired PDF preview");
    Check(shellCode.Contains("TitleLogo.Source = LoginLogo.Source = logo;"), "shared logo source");
}

static void VerifyNoPersistence()
{
    string[] forbidden = ["File.", "FileStream", "Registry.", "ApplicationData.", "PasswordVault",
        "Environment.SetEnvironmentVariable", "Console.", "Trace.", "Debug.Write",
        "DangerousAcceptAnyServerCertificateValidator", "ServerCertificateCustomValidationCallback"];
    foreach (var folder in new[] { "client/Core", "client/Shell" })
    foreach (var path in Directory.GetFiles(folder, "*.cs", SearchOption.AllDirectories))
    {
        var parts = path.Split(Path.DirectorySeparatorChar);
        if (parts.Contains("obj") || parts.Contains("bin")) continue;
        var source = File.ReadAllText(path);
        // The installer writes deployment settings; the app reads only
        // a bounded non-secret HTTPS origin. No other File API is exempt.
        if (folder == "client/Core" && Path.GetFileName(path) == "DeploymentEndpoint.cs")
            source = source.Replace("File.GetAttributes(path)", "", StringComparison.Ordinal)
                .Replace("File.OpenRead(path)", "", StringComparison.Ordinal);
        Check(!forbidden.Any(source.Contains), "unsafe API in " + path);
    }
}

sealed class ScriptedApi(bool failLogout = false, bool locked = false) : HttpMessageHandler
{
    private readonly string token = new('a', 64);
    protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage message, CancellationToken cancellation)
    {
        var path = message.RequestUri!.AbsolutePath;
        if (message.RequestUri.Scheme != "https" ||
            (path != "/api/v2/login" && message.Headers.Authorization?.Parameter != token))
            throw new InvalidOperationException("HTTPS / bearer contract");
        if (path == "/api/v2/logout" && failLogout) throw new HttpRequestException("network unavailable");
        var json = path switch
        {
            "/api/v2/login" when message.Method == HttpMethod.Post => "{\"token\":\"" + token + "\",\"roles\":[\"admin\"]}",
            "/api/v2/session" when message.Method == HttpMethod.Get => locked
                ? """{"id":1,"display_name":"Mẫu","roles":["nurse"],"locked":true}"""
                : """{"id":1,"display_name":"Mẫu","roles":["nurse"],"locked":false}""",
            "/api/v2/logout" when message.Method == HttpMethod.Post => "{}",
            _ => throw new InvalidOperationException("Unexpected endpoint")
        };
        return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent(json) });
    }
}
