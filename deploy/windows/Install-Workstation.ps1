#requires -Version 7.4
[CmdletBinding()]
param([string]$ServerUrl)
. "$PSScriptRoot/Package.Common.ps1"
Assert-WindowsSession $false
$package = Read-Package $PSScriptRoot Workstation

$homeDir = [Environment]::GetFolderPath('LocalApplicationData')
foreach ($folder in 'MinhDuc','Workstation') {
    Assert-PlainPath $homeDir
    $homeDir = Join-Path $homeDir $folder
    $null = [IO.Directory]::CreateDirectory($homeDir)
    Assert-PlainPath $homeDir
}
$setting = Join-Path $homeDir 'server-url.txt'
$existing = Test-Path -LiteralPath $setting
if ($existing) {
    Assert-PlainPath $setting
    $previous = [IO.File]::ReadAllText($setting).Trim()
    if ($ServerUrl -and $ServerUrl.TrimEnd('/') -ine $previous.TrimEnd('/')) {
        throw 'Upgrade does not replace the existing server address.'
    }
    $ServerUrl = $previous
}
$uri = $null
if (![Uri]::TryCreate($ServerUrl, [UriKind]::Absolute, [ref]$uri) -or
    $uri.Scheme -ne 'https' -or !$uri.Host -or $uri.UserInfo -or $uri.Fragment -or
    $uri.PathAndQuery -ne '/' -or $uri.Port -lt 1) {
    throw 'Provide -ServerUrl with an HTTPS origin, no credentials, path, query or fragment.'
}
$app = Join-Path $homeDir 'app'
Install-Payload $PSScriptRoot $app Workstation
if (!$existing) {
    $file = [IO.File]::Open($setting, 'CreateNew', 'Write', 'None')
    try { $file.Write([Text.Encoding]::UTF8.GetBytes($uri.AbsoluteUri)) }
    finally { $file.Dispose() }
}
Write-Host "MinhDuc workstation $($package.version) installed. Run: $app\Shell.exe"
