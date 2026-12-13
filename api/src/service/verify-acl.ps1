# Executed only for SCM startup. No input values, exceptions or paths are printed.
$ErrorActionPreference = 'Stop'
try {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    $account = [Security.Principal.NTAccount]::new('NT SERVICE', 'MinhDucApi')
    $sid = $account.Translate([Security.Principal.SecurityIdentifier]).Value
    $groups = @($id.Groups | ForEach-Object { $_.Value })
    if ($id.User.Value -ne $sid -or $sid -notlike 'S-1-5-80-*' -or
        $groups -notcontains 'S-1-5-6' -or $groups -contains 'S-1-5-4' -or
        $groups -contains 'S-1-5-32-544') { exit 1 }
    $admin = 'S-1-5-32-544'
    function Assert-Profile([string] $path, [bool] $isDir, [bool] $modify) {
        $item = Get-Item -Force -LiteralPath $path
        if ($item.PSIsContainer -ne $isDir -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { exit 1 }
        $security = $item.GetAccessControl()
        if (!$security.AreAccessRulesProtected -or $security.GetOwner([Security.Principal.SecurityIdentifier]).Value -ne $admin) { exit 1 }
        $descriptor = [Security.AccessControl.RawSecurityDescriptor]::new($security.GetSecurityDescriptorBinaryForm(), 0)
        $acl = $descriptor.DiscretionaryAcl
        if ($null -eq $acl -or $acl.Count -ne 3) { exit 1 }
        $masks = @{ 'S-1-5-32-544' = 0x1f01ff; 'S-1-5-18' = 0x1f01ff }
        $masks[$sid] = if ($modify) { 0x1301bf } elseif ($isDir) { 0x1200a9 } else { 0x120089 }
        $flags = if ($isDir) { 3 } else { 0 }
        foreach ($ace in $acl) {
            $principal = $ace.SecurityIdentifier.Value
            if ($ace.AceType -ne 'AccessAllowed' -or [int]$ace.AceFlags -ne $flags -or
                !$masks.ContainsKey($principal) -or $ace.AccessMask -ne $masks[$principal]) { exit 1 }
            $masks.Remove($principal)
        }
    }
    $base = Join-Path $env:ProgramData 'MinhDuc'
    Assert-Profile $base $true $false
    $root = Join-Path $base 'Server'
    Assert-Profile $root $true $false
    Assert-Profile "$root\logs" $true $true
    Assert-Profile "$root\config" $true $false
    Assert-Profile "$root\config\service.env" $false $false
    Assert-Profile "$root\config\tls" $true $false
    foreach ($name in @('ca.cer','server.cer','server.key')) {
        Assert-Profile "$root\config\tls\$name" $false $false
    }
    exit 0
} catch { exit 1 }
