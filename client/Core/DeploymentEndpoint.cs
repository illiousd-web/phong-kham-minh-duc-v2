using System.Text;

namespace MinhDuc.Core;

/// <summary>Reads only the non-secret endpoint installed beside the workstation app directory.</summary>
public static class DeploymentEndpoint
{
    public static string? Read(string appDirectory)
    {
        // Looking exclusively at the deployed layout avoids accepting files in the working
        // directory or global environment. The reported address is only a login prefill.
        var directory = new DirectoryInfo(appDirectory);
        if (!string.Equals(directory.Name, "app", StringComparison.OrdinalIgnoreCase) ||
            directory.Parent is not DirectoryInfo workstation) return null;

        try
        {
            var path = Path.Combine(workstation.FullName, "server-url.txt");
            if ((File.GetAttributes(path) & (FileAttributes.ReparsePoint | FileAttributes.Directory)) != 0)
                return null;
            using var file = File.OpenRead(path);
            if (file.Length is <= 0 or > 2048) return null;
            var bytes = new byte[2049];
            var read = file.ReadAtLeast(bytes, bytes.Length, throwOnEndOfStream: false);
            if (read == bytes.Length) return null;
            var text = new UTF8Encoding(false, true).GetString(bytes, 0, read).TrimStart('\uFEFF').Trim();
            if (text.Any(char.IsControl)) return null;
            return ClinicEndpoint.Validate(text).AbsoluteUri;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or ArgumentException)
        {
            // Do not display or log untrusted file contents. Leave login address editable.
            return null;
        }
    }
}
