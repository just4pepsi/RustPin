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

$releaseId = if ($existing -and $existing.id) { [string]$existing.id } else { "" }
if ([string]::IsNullOrWhiteSpace($releaseId)) {
    Write-Host "提示: AtomGit Release 响应未包含 id，将回退使用 tag=$Tag。" -ForegroundColor Yellow
    $releaseId = $Tag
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
                    -Uri "$apiBase/releases/$releaseId/attach_files/$($item.id)" `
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

# 2. 上传 Release 附件（GitCode/AtomGit API v5 使用 release_id 而非 tag）
foreach ($uploadAsset in $uploadList) {
    $name = Split-Path $uploadAsset -Leaf
    Remove-ExistingAttachment $name
    Write-Host "==> 2/2 上传 AtomGit 附件 ($name, release_id=$releaseId)..." -ForegroundColor Cyan
    $uploadUrl = "$apiBase/releases/$releaseId/attach_files"
    $respFile = Join-Path $env:TEMP "atomgit_upload_resp.txt"
    if (Test-Path -LiteralPath $respFile) {
        Remove-Item -LiteralPath $respFile -Force -ErrorAction SilentlyContinue
    }
    $httpCode = & curl.exe -sS -o "$respFile" -w "%{http_code}" `
        -X POST `
        -H "Authorization: Bearer $token" `
        -F "access_token=$token" `
        -F "file=@$uploadAsset" `
        "$uploadUrl"
    if ($LASTEXITCODE -ne 0 -or ($httpCode -ne "200" -and $httpCode -ne "201")) {
        $respText = if (Test-Path -LiteralPath $respFile) {
            Get-Content -LiteralPath $respFile -Raw -Encoding utf8
        } else { "" }
        throw "AtomGit 上传附件 $name 失败 (HTTP $httpCode, url=$uploadUrl): $respText"
    }
}

Write-Host "AtomGit Release 发布完成: https://atomgit.com/$AtomGitRepo/releases/tag/$Tag" -ForegroundColor Green
