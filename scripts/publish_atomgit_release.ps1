# 同步 Release 与构建产物至 AtomGit (https://atomgit.com/Just4Pepsi/RustPin)
# 依赖环境变量：ATOMGIT_TOKEN（需具备仓库代码与 Release 读写权限）
param(
    [Parameter(Mandatory = $true)]
    [string]$Tag,
    [string]$AssetPath = "dist/rustpin-windows-x64.exe",
    [string]$BodyPath = "",
    [switch]$Prerelease,
    [switch]$SkipChecksum,
    [string]$AtomGitRepo = "Just4Pepsi/RustPin",
    [string]$GitHubRepo = "just4pepsi/RustPin"
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
} catch {}

$token = if ($env:ATOMGIT_TOKEN) { $env:ATOMGIT_TOKEN.Trim() } else { "" }
if ([string]::IsNullOrWhiteSpace($token)) {
    Write-Host "未检测到 ATOMGIT_TOKEN，跳过 AtomGit Release 发布。" -ForegroundColor Yellow
    exit 0
}

if (-not (Test-Path -LiteralPath $AssetPath)) {
    throw "未找到待上传产物文件: $AssetPath"
}

$resolvedAsset = (Resolve-Path -LiteralPath $AssetPath).Path
$assetName = Split-Path $resolvedAsset -Leaf
$apiBase = "https://api.atomgit.com/api/v5/repos/$AtomGitRepo"
$headers = @{
    Authorization = "Bearer $token"
    Accept        = "application/json"
}

function Get-HttpStatusCode($errRecord) {
    if ($errRecord.Exception -and $errRecord.Exception.Response) {
        try {
            return [int]$errRecord.Exception.Response.StatusCode
        } catch {}
    }
    return $null
}

# 1. 查询或创建对应 Tag 的 Release（支持重复执行幂等覆盖）
Write-Host "==> 1/2 检查 AtomGit Release ($AtomGitRepo @ $Tag)..." -ForegroundColor Cyan
$isPre = $Prerelease.IsPresent -or $Tag.Contains("-") -or ($Tag -eq "dev")
$existing = $null
try {
    $existing = Invoke-RestMethod `
        -Method Get `
        -Uri "$apiBase/releases/tags/$Tag" `
        -Headers $headers
    if ($existing -and $existing.tag_name) {
        Write-Host "已存在 AtomGit Release (tag=$Tag)，将直接上传附件。" -ForegroundColor DarkCyan
    }
} catch {
    $code = Get-HttpStatusCode $_
    if ($code -ne 404) {
        throw "查询 AtomGit Release 失败 (HTTP $code): $($_.Exception.Message)"
    }
}

if (-not $existing) {
    Write-Host "创建新的 AtomGit Release ($Tag)..." -ForegroundColor Cyan
    $releaseBody = if (-not [string]::IsNullOrWhiteSpace($BodyPath) -and (Test-Path -LiteralPath $BodyPath)) {
        Get-Content -LiteralPath $BodyPath -Raw -Encoding utf8
    } else {
        "RustPin $Tag Windows 便携版自动构建产物。`n`nGitHub Release: https://github.com/$GitHubRepo/releases/tag/$Tag"
    }
    $createPayload = @{
        tag_name         = $Tag
        name             = if ($Tag -eq "dev") { "RustPin dev (最新预览构建)" } else { "RustPin $Tag" }
        body             = $releaseBody
        target_commitish = "main"
        prerelease       = $isPre
    } | ConvertTo-Json -Depth 4
    $createBytes = [System.Text.Encoding]::UTF8.GetBytes($createPayload)

    $existing = Invoke-RestMethod `
        -Method Post `
        -Uri "$apiBase/releases" `
        -Headers $headers `
        -ContentType "application/json; charset=utf-8" `
        -Body $createBytes
    Write-Host "已创建 AtomGit Release ($Tag)" -ForegroundColor Green
}

# 删除已有同名附件（AtomGit/GitCode 同名附件不会自动覆盖）
function Remove-ExistingAttachment($targetName) {
    $assets = @()
    if ($existing -and $existing.assets) {
        $assets = @($existing.assets)
    } elseif ($existing -and $existing.attach_files) {
        $assets = @($existing.attach_files)
    }
    foreach ($item in $assets) {
        if ($item.name -eq $targetName -and $item.id) {
            Write-Host "清理已有同名附件 $targetName (id=$($item.id))..." -ForegroundColor DarkCyan
            try {
                Invoke-RestMethod `
                    -Method Delete `
                    -Uri "$apiBase/releases/$Tag/attach_files/$($item.id)" `
                    -Headers $headers | Out-Null
            } catch {
                Write-Host "清理旧附件 $targetName 失败，继续尝试上传: $($_.Exception.Message)" -ForegroundColor Yellow
            }
        }
    }
}

$uploadList = @($resolvedAsset)
if (-not $SkipChecksum.IsPresent) {
    $checksumPath = "$resolvedAsset.sha256"
    $checksum = (Get-FileHash -LiteralPath $resolvedAsset -Algorithm SHA256).Hash.ToLowerInvariant()
    "$checksum  $assetName" | Set-Content -LiteralPath $checksumPath -Encoding ascii
    $uploadList += $checksumPath
}

# 2. 通过预签名上传地址上传 Release 附件（实测 AtomGit API v5 无 POST .../attach_files，需 GET .../upload_url 再 PUT）
foreach ($uploadAsset in $uploadList) {
    $name = Split-Path $uploadAsset -Leaf
    $encodedName = [System.Uri]::EscapeDataString($name)
    Remove-ExistingAttachment $name
    Write-Host "==> 2/3 获取 AtomGit 附件上传地址 ($name)..." -ForegroundColor Cyan

    $meta = $null
    $lastErr = ""
    foreach ($candidatePath in @(
        "$apiBase/releases/$Tag/upload_url?file_name=$encodedName",
        "$apiBase/releases/$Tag/attach_files/upload_url?file_name=$encodedName"
    )) {
        try {
            $meta = Invoke-RestMethod `
                -Method Get `
                -Uri $candidatePath `
                -Headers $headers
            if ($meta) {
                Write-Host "已从 $candidatePath 获取上传地址。" -ForegroundColor DarkCyan
                break
            }
        } catch {
            $code = Get-HttpStatusCode $_
            $lastErr = "$candidatePath (HTTP $code): $($_.Exception.Message)"
        }
    }
    if (-not $meta) {
        throw "获取 AtomGit 附件 $name 上传地址失败: $lastErr"
    }

    $uploadUrl = if ($meta.url) {
        [string]$meta.url
    } elseif ($meta.upload_url) {
        [string]$meta.upload_url
    } else {
        $metaJson = $meta | ConvertTo-Json -Depth 4 -Compress
        throw "AtomGit upload_url 响应缺少 url/upload_url 字段: $metaJson"
    }

    $putHeaders = @{}
    if ($meta.headers) {
        foreach ($prop in $meta.headers.PSObject.Properties) {
            if ($null -ne $prop.Value -and $prop.Name -ne "Host") {
                $putHeaders[$prop.Name] = [string]$prop.Value
            }
        }
    }
    if (-not $putHeaders.ContainsKey("Content-Type") -and -not $putHeaders.ContainsKey("content-type")) {
        $putHeaders["Content-Type"] = "application/octet-stream"
    }

    Write-Host "==> 3/3 上传 AtomGit 附件 ($name)..." -ForegroundColor Cyan
    Invoke-WebRequest `
        -Method Put `
        -Uri $uploadUrl `
        -Headers $putHeaders `
        -InFile $uploadAsset `
        -UseBasicParsing | Out-Null
}

Write-Host "AtomGit Release 发布完成: https://atomgit.com/$AtomGitRepo/releases/tag/$Tag" -ForegroundColor Green
