#Requires -Version 7.4
[CmdletBinding()]
param([Parameter(Mandatory)][string] $PackageDir)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$passes = 0

function Assert-Check([bool] $Success, [string] $Name) {
    if (-not $Success) { throw "FAIL K12: $Name" }
    $script:passes++
    Write-Output "PASS K12: $Name"
}
function ScriptAst([string] $Name) {
    $tokens = $null; $errors = $null
    $tree = [System.Management.Automation.Language.Parser]::ParseFile(
        (Join-Path $root $Name), [ref] $tokens, [ref] $errors)
    if ($errors.Count -ne 0) { throw "Syntax failure: $Name" }
    return $tree
}
function Commands($Tree) {
    @($Tree.FindAll({ param($node) $node -is [System.Management.Automation.Language.CommandAst] }, $true))
}
function SourceCode($Tree) {
    # Inspect code (not help/comments) and tolerate different whitespace.
    $tokens = $null; $errors = $null
    $null = [System.Management.Automation.Language.Parser]::ParseInput($Tree.Extent.Text, [ref] $tokens, [ref] $errors)
    ($tokens | Where-Object Kind -NotIn Comment, NewLine, EndOfInput | ForEach-Object Text) -join ' '
}
function BytesDigest([System.IO.Stream] $Stream) {
    try { [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($Stream)) }
    finally { $Stream.Dispose() }
}
function TextEntry($Entry) {
    $reader = [IO.StreamReader]::new($Entry.Open())
    try { $reader.ReadToEnd() } finally { $reader.Dispose() }
}

$ast = @{}
$files = @(Get-ChildItem -LiteralPath $root -Filter '*.ps1' -File -Recurse)
foreach ($f in $files) {
    $relative = [IO.Path]::GetRelativePath($root, $f.FullName)
    $ast[$relative] = ScriptAst $relative
}
Assert-Check ($files.Count -ge 10) "syntactically valid PowerShell scripts ($($files.Count))"

$install = $ast['Install-Server.ps1']
$serverCommon = $ast['Server.Common.ps1']
$serverSource = (SourceCode $install) + ' ' + (SourceCode $serverCommon)
$startupFunction = $install.Find({
    param($node)
    $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Get-StartupPolicy'
}, $true)
. ([scriptblock]::Create($startupFunction.Extent.Text))
foreach ($case in @(
    @{ StartMode = 'Manual'; DelayedAutoStart = $false; Expect = 'demand' },
    @{ StartMode = 'Disabled'; DelayedAutoStart = $false; Expect = 'disabled' },
    @{ StartMode = 'Auto'; DelayedAutoStart = $false; Expect = 'auto' },
    @{ StartMode = 'Auto'; DelayedAutoStart = $true; Expect = 'delayed-auto' }
)) {
    Assert-Check ((Get-StartupPolicy ([pscustomobject]$case)) -eq $case.Expect) "upgrade preserves SCM policy $($case.Expect)"
}
foreach ($case in @(@{ StartMode = 'Unknown'; DelayedAutoStart = $false }, @{ StartMode = 'Auto'; DelayedAutoStart = 'ambiguous' })) {
    $rejected = $false
    try { $null = Get-StartupPolicy ([pscustomobject]$case) } catch { $rejected = $true }
    Assert-Check $rejected "upgrade refuses unknown/ambiguous startup policy ($($case.StartMode))"
}
$serverCommands = @(Commands $install) + @(Commands $serverCommon)
$fw = @($serverCommands | Where-Object { $_.GetCommandName() -eq 'New-NetFirewallRule' })
Assert-Check ($fw.Count -eq 1) 'single install firewall rule constructor'
$rule = $fw[0].Extent.Text
Assert-Check ($rule -match '(?is)-Profile\s+(?:\(?\s*(?:@\(\s*)?)["'']?(Private|Domain)["'']?\s*,\s*["'']?(Private|Domain)["'']?' -and
    $rule -match '(?i)Private' -and $rule -match '(?i)Domain' -and $rule -notmatch '(?i)Public|\bAny\b' -and
    $rule -match '(?i)-Direction\s+Inbound' -and $rule -match '(?i)-Protocol\s+TCP' -and
    $rule -match '(?i)-Program\s+' -and $rule -match '(?i)-LocalPort\s+') 'firewall scoped to program + TCP port, Private/Domain only'
$create = @(Commands $install | Where-Object {
    $_.GetCommandName() -eq 'Invoke-ServiceControl' -and $_.Extent.Text -match 'Invoke-ServiceControl create '
})
Assert-Check ($create.Count -eq 1 -and $create[0].Extent.Text -match '(?i)''obj=''\s+\$serviceAccount' -and
    $create[0].Extent.Text -match '(?i)''start=''\s+disabled' -and
    $serverSource -match '(?i)NT SERVICE\\MinhDucApi' -and
    $serverSource -notmatch '(?i)(?:obj=|ServiceStartName\s*[:=]|-Credential)\s*["'']?LocalSystem') 'named virtual service account, no LocalSystem creation'
Assert-Check ($serverSource -match 'windows-service' -and $serverSource -notmatch '(?i)\bmigrate\b|\bStart-Service\b') 'installer neither migrates nor starts service'
$repo = [IO.Path]::GetFullPath((Join-Path $root '../..'))
$serviceFiles = @(Get-ChildItem -LiteralPath (Join-Path $repo 'api/src/service') -Filter '*.rs' -File)
$serviceCode = ($serviceFiles | ForEach-Object { Get-Content -LiteralPath $_.FullName -Raw }) -join "`n"
$scmCode = Get-Content -LiteralPath (Join-Path $repo 'api/src/service/scm.rs') -Raw
$schemaCode = Get-Content -LiteralPath (Join-Path $repo 'store/src/schema.rs') -Raw
$gateAt = $scmCode.IndexOf('store::open_runtime_database(', [StringComparison]::Ordinal)
$bindAt = $scmCode.IndexOf('TcpListener::bind(', [StringComparison]::Ordinal)
Assert-Check ($gateAt -ge 0 -and $bindAt -gt $gateAt -and
    $schemaCode -match 'expected\(version\(' -and $schemaCode -match 'k24::compatible\(' -and
    $schemaCode -match 'schema/k26\.sql' -and $schemaCode -match 'schema/k27\.sql' -and
    $schemaCode -match 'schema/kn2\.sql' -and $schemaCode -match 'verify_integrity\(' -and
    $schemaCode -match 'pg_try_advisory_lock_shared\(' -and
    $serviceCode -notmatch 'store::migrate|Command::Migrate|--[Mm]igrate|"migrate"' -and
    $schemaCode -notmatch '(?:crate::|super::|store::)?\bmigrate\s*\(') 'service verifies schema before binding without automatic migration'
$uninstall = $ast['Uninstall-Server.ps1']
$uninstallSource = SourceCode $uninstall
$deletes = @($uninstall.FindAll({
    param($node)
    $node -is [System.Management.Automation.Language.InvokeMemberExpressionAst] -and
        $node.Member.Value -eq 'Delete'
}, $true))
Assert-Check ($deletes.Count -eq 1 -and $deletes[0].Extent.Text -match '^\[IO.Directory\]::Delete\(\$program,\s*\$true\)$' -and
    $serverSource -match '\$program\s*=\s*Join-Path\s+\$programRoot\s+''Server''' -and
    $serverSource -match 'GetFolderPath\s*\(\s*''ProgramFiles''' -and
    $uninstallSource -notmatch '(?i)DROP\s+DATABASE|\brestore\b|\bmigrate\b|Remove-Item|\$stateDir|\$settings|\$tls') 'server uninstall deletes only the verified Program Files directory'
$embeddedAcl = Join-Path $repo 'api/src/service/verify-acl.ps1'
$tok = $null; $err = $null
$null = [System.Management.Automation.Language.Parser]::ParseFile($embeddedAcl, [ref]$tok, [ref]$err)
Assert-Check ($err.Count -eq 0) 'embedded Windows ACL gate syntax'
Assert-Check ((SourceCode $ast['Protect-ServerConfig.ps1']) -match 'Get-DeploymentAcl\s+\$false\s+Read(\s|$)' -and
    (Get-Content -LiteralPath $embeddedAcl -Raw) -match 'else \{ 0x120089 \}') 'runtime ACL allows reading secrets without granting execute on secret files'
$clientSource = (SourceCode $ast['Install-Workstation.ps1']) + (SourceCode $ast['Uninstall-Workstation.ps1'])
Assert-Check ($clientSource -notmatch '(?i)(NetFirewallRule|New-Service|Start-Service|Invoke-RestMethod|DROP\s+DATABASE)') 'workstation installer and remover are local only'

$zips = @(Get-ChildItem -LiteralPath $PackageDir -Filter '*.zip' -File)
Assert-Check ($zips.Count -eq 2) 'two versioned archives'
$seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
foreach ($zip in $zips) {
    $m = [regex]::Match($zip.Name, '^MinhDuc-(Server|Workstation)-([0-9]+\.[0-9]+\.[0-9]+)-win-x64\.zip$')
    if (-not $m.Success) { throw 'Unexpected archive name' }
    $component = $m.Groups[1].Value
    $version = $m.Groups[2].Value
    $expected = "$((Get-FileHash -LiteralPath $zip.FullName -Algorithm SHA256).Hash)  $($zip.Name)"
    Assert-Check ($seen.Add($component) -and
        (Get-Content -LiteralPath "$($zip.FullName).sha256" -Raw).Trim() -ceq $expected) "$component ZIP has matching SHA-256"
    $archive = [IO.Compression.ZipFile]::OpenRead($zip.FullName)
    try {
        $manifestEntry = $archive.GetEntry('manifest.json')
        $actual = TextEntry $manifestEntry
        $manifest = $actual | ConvertFrom-Json
        # Support either conventional naming of the external copy, but it must match bytes/text.
        $listing = "$($zip.FullName).contents.json"
        if (-not (Test-Path -LiteralPath $listing)) { $listing = [IO.Path]::ChangeExtension($zip.FullName, '.contents.json') }
        Assert-Check ($manifest.product -ceq 'MinhDuc' -and $manifest.version -ceq $version -and
            $manifest.component -ceq $component -and $manifest.architecture -ceq 'x64' -and
            $manifest.schema -is [ValueType] -and $manifest.schema -gt 0 -and $manifest.signed -eq $false -and
            (Get-Content -LiteralPath $listing -Raw).Trim() -ceq $actual.Trim()) "$component unsigned, versioned manifest matches external listing"
        $real = [Collections.Generic.Dictionary[string,IO.Compression.ZipArchiveEntry]]::new([StringComparer]::OrdinalIgnoreCase)
        foreach ($entry in $archive.Entries) {
            if (-not $entry.Name) { continue }
            if ($entry.FullName -notmatch '^[a-zA-Z0-9._ /+@()-]+$' -or
                $entry.FullName -match '(^|/)\.\.?(/|$)|^/|(^|/)createdump\.exe$|\.(key|pfx|p12|pem|cer|crt|env|dump|backup|db|pdb)$') {
                throw 'Unsafe or secret-bearing package entry'
            }
            $real.Add($entry.FullName, $entry)
        }
        if ($real.Count -ne @($manifest.files).Count + 1) { throw 'Archive contents do not match manifest cardinality' }
        $covered = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
        foreach ($item in $manifest.files) {
            if ($item.path -eq 'manifest.json' -or -not $covered.Add($item.path) -or
                -not $real.ContainsKey($item.path) -or (BytesDigest ($real[$item.path].Open())) -ne $item.sha256) {
                throw 'Manifest content or hash mismatch'
            }
        }
        $exe = if ($component -eq 'Server') { 'app/api.exe' } else { 'app/Shell.exe' }
        $allRequired = @($exe, 'manifest.json', "Install-$component.ps1", "Uninstall-$component.ps1", 'Test-Deployment.ps1')
        Assert-Check ($real.ContainsKey('Uat.Common.ps1') -eq ($component -ceq 'Server')) "$component UAT bootstrap is only in the Server package"
        Assert-Check (@($allRequired | Where-Object { -not $real.ContainsKey($_) }).Count -eq 0) "$component complete; every payload file hash verified"
    }
    finally { $archive.Dispose() }
}
Write-Output "K12 package tests: $passes/$passes passed"
