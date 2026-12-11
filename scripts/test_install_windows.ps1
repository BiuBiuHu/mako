param([Parameter(Mandatory=$true)][string]$Binary)
$ErrorActionPreference = 'Stop'
$binaryPath = (Resolve-Path $Binary).Path
$version = (& $binaryPath --version).Split(' ')[1].Trim()
$stage = Join-Path ([IO.Path]::GetTempPath()) ('mako-install-test-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $stage | Out-Null
$oldPath = $env:Path
$originalToken = $env:GH_TOKEN
try {
    $env:Path = "$env:SystemRoot\System32;$env:SystemRoot" # No Cargo or gh.
    $env:GH_TOKEN = 'fixture-token-not-for-persistence'
    $global:MakoFixtureVersion = $version
    $global:MakoFixtureAsset = 'mako-x86_64-pc-windows-msvc.exe'
    $global:MakoFixtureBinary = $binaryPath
    $global:MakoFixtureHash = (Get-FileHash $binaryPath -Algorithm SHA256).Hash.ToLower()
    $global:MakoFixtureCorrupt = $false
    $global:MakoFixtureMissing = $false
    function Invoke-RestMethod {
        param($Uri,$Headers)
        if ($Headers.Authorization -ne 'Bearer fixture-token-not-for-persistence') { throw 'missing auth' }
        if ($global:MakoFixtureMissing) { throw 'fixture missing release' }
        return @{ tag_name = ("v" + $global:MakoFixtureVersion); draft = $false; prerelease = $false; assets = @(
            @{name='SHA256SUMS';url='https://api.github.com/repos/BiuBiuHu/codingAgent/releases/assets/1'},
            @{name=$global:MakoFixtureAsset;url='https://api.github.com/repos/BiuBiuHu/codingAgent/releases/assets/2'}) }
    }
    function Invoke-WebRequest {
        param([switch]$UseBasicParsing,$Uri,$Headers,$OutFile)
        if ($Uri.AbsolutePath.EndsWith('/1')) { [IO.File]::WriteAllText($OutFile,"$global:MakoFixtureHash  $global:MakoFixtureAsset`n") }
        elseif ($global:MakoFixtureCorrupt) { [IO.File]::WriteAllText($OutFile,'bad binary') }
        else { [IO.File]::Copy($global:MakoFixtureBinary,$OutFile) }
    }
    $installDir = Join-Path $stage 'bin with spaces'
    $installer = Join-Path $PSScriptRoot '../install.ps1'
    & $installer -Version $version -InstallDir $installDir -NoModifyPath
    & $installer -Version $version -InstallDir $installDir -NoModifyPath
    $installed = Join-Path $installDir 'mako.exe'
    if ((& $installed --version) -ne "mako $version") { throw 'installed version mismatch' }
    & $installed providers | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'installed binary failed' }
    foreach ($mode in @('corrupt','missing')) {
        $global:MakoFixtureCorrupt = $mode -eq 'corrupt'; $global:MakoFixtureMissing = $mode -eq 'missing'
        $failed = $false
        try { & $installer -Version $version -InstallDir $installDir -NoModifyPath } catch { $failed = $true }
        if (-not $failed) { throw 'invalid package was accepted' }
        if ((Get-FileHash $installed -Algorithm SHA256).Hash.ToLower() -ne $global:MakoFixtureHash) { throw 'old binary was damaged' }
    }
    if (@(Get-ChildItem $installDir -Filter '.mako-install-*').Count -ne 0) { throw 'temporary files leaked' }
    Write-Host 'PASS Windows installer: real binary, no Rust, auth header, repeat, spaces, checksum, network, old binary preserved'
} finally {
    $env:Path = $oldPath
    $env:GH_TOKEN = $originalToken
    Remove-Variable -Scope Global -Name MakoFixture* -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force $stage
}
