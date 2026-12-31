# 根据本次正式版构建产物生成或合并多平台更新清单 `latest.json`（供 Release 附件分发）。
param(
    [Parameter(Mandatory = $true)]
    [string]$Tag,
    [string]$PlatformKey = "windows-x64",
    [string]$Sha256Path = "dist/rustpin-windows-x64.exe.sha256",
    [string]$ExeName = "rustpin-windows-x64.exe",
    [string]$NotesPath = "dist/RELEASE_NOTES.md",
    [string]$OutputPath = "latest.json",
    [string]$CnbRepo = "rustpin.cnb/RustPin",
    [string]$GitHubRepo = "just4pepsi/RustPin",
    [string]$AtomGitRepo = "Just4Pepsi/RustPin"
)

$ErrorActionPreference = "Stop"

$cleanTag = $Tag.Trim()
if ($cleanTag.Contains("-")) {
    throw "预发布标签 ($cleanTag) 不应更新正式版 latest.json"
}
$version = $cleanTag.TrimStart("v", "V")
if ($version -notmatch '^\d+\.\d+\.\d+$') {
    throw "非法的语义化版本号标签: $cleanTag"
}

if (-not (Test-Path -LiteralPath $Sha256Path)) {
    throw "未找到校验文件: $Sha256Path"
}
$shaText = Get-Content -LiteralPath $Sha256Path -Raw -Encoding utf8
if ($shaText -notmatch '(?i)([0-9a-f]{64})') {
    throw "校验文件格式异常: $Sha256Path"
}
$sha256 = $Matches[1].ToLowerInvariant()

$pubDate = (Get-Date).ToUniversalTime().ToString("yyyy-MM-dd")
$notes = ""
if (-not [string]::IsNullOrWhiteSpace($NotesPath) -and (Test-Path -LiteralPath $NotesPath)) {
    $rawLines = Get-Content -LiteralPath $NotesPath -Encoding utf8
    $picked = New-Object System.Collections.Generic.List[string]
    foreach ($line in $rawLines) {
        $t = $line.Trim()
        if ($t -match '^-\s+(.+)$') {
            $item = $Matches[1] -replace '\*\*', '' -replace '`', ''
            $picked.Add("$($picked.Count + 1). $item")
            if ($picked.Count -ge 6) {
                break
            }
        }
    }
    if ($picked.Count -gt 0) {
        $notes = $picked -join "`n"
    }
}
if ([string]::IsNullOrWhiteSpace($notes)) {
    $notes = "RustPin $cleanTag 正式版发布。"
}

$targetPath = if ([System.IO.Path]::IsPathRooted($OutputPath)) {
    $OutputPath
} else {
    Join-Path (Get-Location) $OutputPath
}

# 同一版本下保留已有的其他平台条目（如 macos-arm64 / macos-x64 / linux-x64），升级版本时重建清单。
$platforms = [ordered]@{}
if (Test-Path -LiteralPath $targetPath) {
    try {
        $existing = Get-Content -LiteralPath $targetPath -Raw -Encoding utf8 | ConvertFrom-Json
        if ($existing -and $existing.version -eq $version -and $existing.platforms) {
            foreach ($prop in $existing.platforms.PSObject.Properties) {
                $platforms[$prop.Name] = $prop.Value
            }
        }
    } catch {
        Write-Host "忽略无法解析的旧 $OutputPath，将重新生成。" -ForegroundColor Yellow
    }
}

$platforms[$PlatformKey] = [ordered]@{
    sha256 = $sha256
    urls   = [ordered]@{
        cnb     = "https://cnb.cool/$CnbRepo/-/releases/download/$cleanTag/$ExeName"
        github  = "https://github.com/$GitHubRepo/releases/download/$cleanTag/$ExeName"
        atomgit = "https://api.atomgit.com/api/v5/repos/$AtomGitRepo/releases/$cleanTag/attach_files/$ExeName/download"
    }
}

$manifest = [ordered]@{
    version   = $version
    pub_date  = $pubDate
    notes     = $notes
    platforms = $platforms
}

$json = ($manifest | ConvertTo-Json -Depth 6) + "`n"
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($targetPath, $json, $utf8NoBom)
Write-Host "已生成 $OutputPath (version=$version, platform=$PlatformKey, sha256=$sha256)" -ForegroundColor Green
