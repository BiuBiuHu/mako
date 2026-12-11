param(
    [string]$Version = 'latest',
    [string]$InstallDir = $(if ($env:MAKO_INSTALL_DIR) { $env:MAKO_INSTALL_DIR } elseif ($env:HAN_AGENT_INSTALL_DIR) { $env:HAN_AGENT_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Mako\bin' }),
    [switch]$NoModifyPath
)
$ErrorActionPreference = 'Stop'
if (-not $PSBoundParameters.ContainsKey('Version')) {
    if ($env:MAKO_VERSION) { $Version = $env:MAKO_VERSION }
    elseif ($env:HAN_AGENT_VERSION) { $Version = $env:HAN_AGENT_VERSION }
}
if ($Version -ne 'latest' -and $Version -notmatch '^v?\d+\.\d+\.\d+$') { throw '版本须为 0.4.0 形式' }
# Do not silently install x64 on 32-bit or ARM Windows.
$arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
if ($arch -ne 'AMD64') { throw '此发行仅支持 Windows x64，请使用 WSL 或自行构建其他架构。' }
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
$destination = Join-Path $InstallDir 'mako.exe'
if ((Test-Path $destination) -and ((Get-Item $destination).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw '安装目标是链接，请选择其他目录' }
$stage = Join-Path $InstallDir ('.mako-install-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    $route = if ($Version -eq 'latest') { 'latest' } else { 'tags/v' + $Version.TrimStart('v') }
    $headers = @{ Accept = 'application/vnd.github+json'; 'User-Agent' = 'mako-installer' }
    $token = if ($env:GH_TOKEN) { $env:GH_TOKEN } elseif ($env:GITHUB_TOKEN) { $env:GITHUB_TOKEN } else { $null }
    if (-not $token -and (Get-Command gh -ErrorAction SilentlyContinue)) {
        $previousPreference = $ErrorActionPreference
        try {
            $ErrorActionPreference = 'Continue'
            $candidateToken = & gh auth token --hostname github.com 2>$null
            if ($LASTEXITCODE -eq 0) { $token = $candidateToken }
        } finally { $ErrorActionPreference = $previousPreference }
    }
    if ($token) { $headers.Authorization = 'Bearer ' + $token }
    $release = Invoke-RestMethod -Uri "https://api.github.com/repos/BiuBiuHu/codingAgent/releases/$route" -Headers $headers
    if ($release.draft -or $release.prerelease -or $release.tag_name -notmatch '^v\d+\.\d+\.\d+$') { throw '只支持已发布正式版本' }
    if ($Version -ne 'latest' -and $release.tag_name -ne ('v' + $Version.TrimStart('v'))) { throw '发布版本不符' }
    $assetName = 'mako-x86_64-pc-windows-msvc.exe'
    foreach ($name in @('SHA256SUMS', $assetName)) {
        $assets = @($release.assets | Where-Object { $_.name -eq $name })
        if ($assets.Count -ne 1) { throw "发布缺少或重复包含 $name" }
        $uri = [Uri]$assets[0].url
        if ($uri.Scheme -ne 'https' -or $uri.Host -ne 'api.github.com' -or -not $uri.AbsolutePath.StartsWith('/repos/BiuBiuHu/codingAgent/releases/assets/')) { throw '无效的资产下载地址' }
        $headers.Accept = 'application/octet-stream'
        # Authorization is used only on api.github.com; never preserve it across redirects.
        Invoke-WebRequest -UseBasicParsing -Uri $uri -Headers $headers -OutFile (Join-Path $stage $name)
    }
    $matches = @(Get-Content (Join-Path $stage 'SHA256SUMS') | Where-Object { $_ -match ('^[0-9a-fA-F]{64}  ' + [regex]::Escape($assetName) + '$') })
    if ($matches.Count -ne 1) { throw 'SHA256SUMS 无效或缺少当前平台' }
    $expected = $matches[0].Substring(0,64)
    $binary = Join-Path $stage $assetName
    if ((Get-FileHash -Algorithm SHA256 $binary).Hash -ne $expected) { throw 'SHA-256 不匹配，旧程序保持不变' }
    $actualVersion = & $binary --version
    if ($LASTEXITCODE -ne 0 -or $actualVersion -ne ('mako ' + $release.tag_name.TrimStart('v'))) { throw '程序无法运行或版本不符，旧程序保持不变' }
    # File.Replace is atomic and preserves the old destination if Windows denies a busy exe.
    if (Test-Path $destination) { [IO.File]::Replace($binary, $destination, (Join-Path $stage 'previous.exe')) }
    else { [IO.File]::Move($binary, $destination) }
    if (-not $NoModifyPath -and $env:MAKO_NO_MODIFY_PATH -ne '1' -and $env:HAN_AGENT_NO_MODIFY_PATH -ne '1') {
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        if (@($userPath -split ';') -notcontains $InstallDir) {
            [Environment]::SetEnvironmentVariable('Path', ($InstallDir + ';' + $userPath), 'User')
        }
    }
    if (@($env:Path -split ';') -notcontains $InstallDir) { $env:Path = $InstallDir + ';' + $env:Path }
    Write-Host "已安装 $actualVersion → $destination"
    Write-Host '启动：mako；检查：mako update --check；升级：mako update'
} catch {
    # Do not echo request headers or token-containing diagnostic objects.
    throw ('安装失败：' + $_.Exception.Message + '。私有仓库需要 Contents:read 权限；可先 gh auth login。正在运行时请使用 mako update，或退出后重试安装。')
} finally {
    $token = $null
    Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
}
