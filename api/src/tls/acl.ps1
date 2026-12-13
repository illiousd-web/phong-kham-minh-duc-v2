# Paths are passed as data by the service. Do not print paths or file contents.
$ErrorActionPreference = 'Stop'
$p = $env:V2_CHECK_PATH
if ($p.StartsWith('\\?\')) { $p = $p.Substring(4) }
if ($p -notmatch '^[a-zA-Z]:\\') { exit 1 }
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
$node = Get-Item -LiteralPath $p -Force
if ($node.Attributes -band [IO.FileAttributes]::ReparsePoint) { exit 1 }
if ($env:V2_CHECK_MODE -eq 'create') {
    if ($node.PSIsContainer) {
        $acl = [Security.AccessControl.DirectorySecurity]::new()
        $inherit = 'ContainerInherit, ObjectInherit'
    } else {
        $acl = [Security.AccessControl.FileSecurity]::new()
        $inherit = 'None'
    }
    $acl.SetOwner($sid)
    $acl.SetAccessRuleProtection($true,$false)
    $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
        $sid,'FullControl',$inherit,'None','Allow'))
    $node.SetAccessControl($acl)
}
$actual = $node.GetAccessControl()
if (!$actual.AreAccessRulesProtected -or $actual.GetOwner([Security.Principal.SecurityIdentifier]).Value -ne $sid.Value) { exit 1 }
$raw = [Security.AccessControl.RawSecurityDescriptor]::new($actual.GetSecurityDescriptorBinaryForm(),0)
$dacl = $raw.DiscretionaryAcl
if ($null -eq $dacl -or $dacl.Count -ne 1) { exit 1 }
$ace = $dacl[0]
if ($ace.AceType -ne 'AccessAllowed' -or $ace.IsInherited -or $ace.SecurityIdentifier.Value -ne $sid.Value) { exit 1 }
if ($ace.AceFlags.HasFlag([System.Security.AccessControl.AceFlags]::InheritOnly)) { exit 1 }
if (([int]$ace.AccessMask -band 1) -eq 0) { exit 1 }
if ($node.PSIsContainer -and -not $ace.AceFlags.HasFlag([System.Security.AccessControl.AceFlags]::ObjectInherit)) { exit 1 }
exit 0
