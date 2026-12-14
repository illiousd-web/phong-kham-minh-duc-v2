#requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$ServerExe,
    [Parameter(Mandatory)][string]$ClientDir,
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    [Parameter(Mandatory)][ValidateRange(1,2147483647)][int]$Schema,
    [Parameter(Mandatory)][string]$OutputDir
)
. "$PSScriptRoot/Package.Common.ps1"
$ServerExe = [IO.Path]::GetFullPath($ServerExe)
$ClientDir = [IO.Path]::GetFullPath($ClientDir)
$OutputDir = [IO.Path]::GetFullPath($OutputDir)
Assert-PlainPath $ServerExe
Assert-PlainPath $ClientDir
if ([IO.Path]::GetFileName($ServerExe) -ine 'api.exe') { throw 'Expected api.exe' }
Assert-PlainPath ([IO.Path]::GetDirectoryName($OutputDir))
if (Test-Path -LiteralPath $OutputDir) { Assert-PlainPath $OutputDir }
if ((Test-Path -LiteralPath $OutputDir) -and @(Get-ChildItem -LiteralPath $OutputDir -Force).Count) {
    throw 'Output directory must be empty.'
}
$null = [IO.Directory]::CreateDirectory($OutputDir)
Assert-PlainPath $OutputDir
$work = [IO.Directory]::CreateTempSubdirectory('MinhDuc-')
try {
    foreach ($component in 'Server','Workstation') {
        $name = "MinhDuc-$component-$Version-win-x64"
        $stage = Join-Path $work.FullName $name
        $app = Join-Path $stage 'app'
        $null = [IO.Directory]::CreateDirectory($app)
        $scripts = @("Install-$component.ps1","Uninstall-$component.ps1",'Package.Common.ps1','Test-Deployment.ps1')
        if ($component -eq 'Server') {
            $scripts += 'Server.Common.ps1','Protect-ServerConfig.ps1','service.env.example','Uat.Common.ps1'
            [IO.File]::Copy($ServerExe, (Join-Path $app 'api.exe'))
            $fontLicense = Join-Path $PSScriptRoot '../../api/assets/FONT-LICENSE.txt'
            Assert-PlainPath $fontLicense
            [IO.File]::Copy($fontLicense, (Join-Path $app 'FONT-LICENSE.txt'))
        } else {
            foreach ($item in Read-Tree $ClientDir) {
                $relative = [IO.Path]::GetRelativePath($ClientDir, $item.FullName).Replace('\','/')
                # Optional debugger artifacts are not needed at the clinic; do not ship a dump tool.
                if ($item.Extension -ieq '.pdb' -or $relative -ieq 'createdump.exe') { continue }
                Assert-AppPath "app/$relative" $component
                $dest = Join-Path $app $relative
                $null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
                [IO.File]::Copy($item.FullName, $dest)
            }
        }
        foreach ($script in $scripts) {
            $file = Join-Path $PSScriptRoot $script
            Assert-PlainPath $file
            [IO.File]::Copy($file, (Join-Path $stage $script))
        }
        $files = @(foreach ($file in (Read-Tree $stage | Sort-Object FullName)) {
            $path = [IO.Path]::GetRelativePath($stage, $file.FullName).Replace('\','/')
            $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
            Write-Host "$component $hash  $path"
            [ordered]@{ path = $path; sha256 = $hash }
        })
        $manifest = [ordered]@{
            product = 'MinhDuc'; component = $component; version = $Version
            schema = $Schema; architecture = 'x64'; signed = $false; files = $files
        }
        $json = Join-Path $stage 'manifest.json'
        $manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $json -Encoding utf8NoBOM
        $null = Read-Package $stage $component
        [IO.File]::Copy($json, (Join-Path $OutputDir "$name.contents.json"))
        $zip = Join-Path $OutputDir "$name.zip"
        [IO.Compression.ZipFile]::CreateFromDirectory($stage, $zip)
        $checksum = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash + "  $name.zip"
        Set-Content -LiteralPath "$zip.sha256" -Value $checksum -Encoding ascii
        Write-Host "SHA-256 $checksum"
    }
} finally {
    $work.Delete($true)
}
