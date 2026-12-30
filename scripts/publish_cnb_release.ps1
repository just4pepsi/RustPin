# 同步 Release 与构建产物至 CNB (https://cnb.cool/rustpin.cnb/RustPin)
# 依赖环境变量：CNB_TOKEN（需具备仓库代码与 Release 读写权限）
param(
    [Parameter(Mandatory = $true)]
    [string]$Tag,
    [string]$AssetPath = "dist/rustpin-windows-x64.exe",
    [string]$BodyPath = "",
    [switch]$Prerelease,
    [switch]$SkipChecksum,
    [string]$CnbRepo = "rustpin.cnb/RustPin",
    [string]$GitHubRepo = "just4pepsi/RustPin"
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
} catch {}

$token = if ($env:CNB_TOKEN) { $env:CNB_TOKEN.Trim() } else { "" }
if ([string]::IsNullOrWhiteSpace($token)) {
    Write-Host "未检测到 CNB_TOKEN，跳过 CNB Release 发布。" -ForegroundColor Yellow
    exit 0
}

if (-not (Test-Path $AssetPath)) {
    throw "未找到待上传产物文件: $AssetPath"
}

$resolvedAsset = (Resolve-Path $AssetPath).Path
$assetName = Split-Path $resolvedAsset -Leaf
$assetSize = (Get-Item $resolvedAsset).Length
$apiBase = "https://api.cnb.cool/$CnbRepo"
$headers = @{
    Authorization = "Bearer $token"
    Accept        = "application/vnd.cnb.api+json"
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
Write-Host "==> 1/4 检查 CNB Release ($CnbRepo @ $Tag)..." -ForegroundColor Cyan
$isPre = $Prerelease.IsPresent -or $Tag.Contains("-") -or ($Tag -eq "dev")
$releaseId = $null
$existing = $null
try {
    $existing = Invoke-RestMethod `
        -Method Get `
        -Uri "$apiBase/-/releases/tags/$Tag" `
        -Headers $headers
    if ($existing -and $existing.id) {
        $releaseId = [string]$existing.id
        Write-Host "已存在 CNB Release (id=$releaseId)，将直接覆盖上传附件。" -ForegroundColor DarkCyan
    }
} catch {
    $code = Get-HttpStatusCode $_
    if ($code -ne 404) {
        throw "查询 CNB Release 失败 (HTTP $code): $($_.Exception.Message)"
    }
}

if (-not $releaseId) {
    Write-Host "创建新的 CNB Release ($Tag)..." -ForegroundColor Cyan
    $releaseBody = if (-not [string]::IsNullOrWhiteSpace($BodyPath) -and (Test-Path -LiteralPath $BodyPath)) {
        Get-Content -LiteralPath $BodyPath -Raw -Encoding utf8
    } else {
        "RustPin $Tag Windows 便携版自动构建产物。`n`nGitHub Release: https://github.com/$GitHubRepo/releases/tag/$Tag"
    }
    $createPayload = @{
        tag_name    = $Tag
        name        = if ($Tag -eq "dev") { "RustPin dev (最新预览构建)" } else { "RustPin $Tag" }
        body        = $releaseBody
        draft       = $false
        prerelease  = $isPre
        # 显式标记 latest，确保 /-/releases/latest/download/latest.json 正常重定向到最新正式版。
        make_latest = if ($isPre) { "false" } else { "true" }
    } | ConvertTo-Json -Depth 4
    $createBytes = [System.Text.Encoding]::UTF8.GetBytes($createPayload)

    $created = Invoke-RestMethod `
        -Method Post `
        -Uri "$apiBase/-/releases" `
        -Headers $headers `
        -ContentType "application/json; charset=utf-8" `
        -Body $createBytes

    if (-not $created -or -not $created.id) {
        throw "CNB 创建 Release 未返回有效 id"
    }
    $releaseId = [string]$created.id
    Write-Host "已创建 CNB Release (id=$releaseId)" -ForegroundColor Green
} elseif (-not $isPre -and $existing.make_latest -ne "true" -and -not $existing.is_latest) {
    # 复用已有正式版 Release 时补标 latest，兼容早期未传 make_latest 创建的历史版本。
    $patchPayload = @{
        draft       = $false
        prerelease  = $false
        make_latest = "true"
    } | ConvertTo-Json -Depth 4
    $patchBytes = [System.Text.Encoding]::UTF8.GetBytes($patchPayload)
    Invoke-RestMethod `
        -Method Patch `
        -Uri "$apiBase/-/releases/$releaseId" `
        -Headers $headers `
        -ContentType "application/json; charset=utf-8" `
        -Body $patchBytes | Out-Null
}

$uploadList = @($resolvedAsset)
if (-not $SkipChecksum.IsPresent) {
    $checksumPath = "$resolvedAsset.sha256"
    $checksum = (Get-FileHash -LiteralPath $resolvedAsset -Algorithm SHA256).Hash.ToLowerInvariant()
    "$checksum  $assetName" | Set-Content -LiteralPath $checksumPath -Encoding ascii
    $uploadList += $checksumPath
}

foreach ($uploadAsset in $uploadList) {
    $assetName = Split-Path $uploadAsset -Leaf
    $assetSize = (Get-Item -LiteralPath $uploadAsset).Length

    # 2. 申请预签名上传地址
    Write-Host "==> 2/4 申请附件上传地址 ($assetName, $assetSize bytes)..." -ForegroundColor Cyan
    $uploadReqPayload = @{
        asset_name = $assetName
        size       = [int64]$assetSize
        overwrite  = $true
    } | ConvertTo-Json -Depth 4
    $uploadReqBytes = [System.Text.Encoding]::UTF8.GetBytes($uploadReqPayload)

    $uploadMeta = Invoke-RestMethod `
        -Method Post `
        -Uri "$apiBase/-/releases/$releaseId/asset-upload-url" `
        -Headers $headers `
        -ContentType "application/json; charset=utf-8" `
        -Body $uploadReqBytes

    $uploadUrl = $uploadMeta.upload_url
    $verifyUrl = $uploadMeta.verify_url
    if ([string]::IsNullOrWhiteSpace($uploadUrl) -or [string]::IsNullOrWhiteSpace($verifyUrl)) {
        throw "CNB asset-upload-url 响应缺少 upload_url 或 verify_url"
    }
    if ($verifyUrl.StartsWith("/")) {
        $verifyUrl = "https://api.cnb.cool$verifyUrl"
    }

    # 3. 直传文件本体（不携带 Authorization 头）
    Write-Host "==> 3/4 上传产物 $assetName ..." -ForegroundColor Cyan
    Invoke-WebRequest `
        -Method Put `
        -Uri $uploadUrl `
        -InFile $uploadAsset `
        -ContentType "application/octet-stream" `
        -UseBasicParsing | Out-Null

    # 4. 校验并持久化附件 (ttl=0 永久保留)
    Write-Host "==> 4/4 校验并提交 CNB Release 附件..." -ForegroundColor Cyan
    $verifyFinal = $verifyUrl
    if ($verifyFinal -notmatch '(^|[?&])ttl=') {
        $sep = if ($verifyFinal.Contains("?")) { "&" } else { "?" }
        $verifyFinal = "${verifyFinal}${sep}ttl=0"
    }
    Invoke-RestMethod `
        -Method Post `
        -Uri $verifyFinal `
        -Headers $headers | Out-Null
}

Write-Host "CNB Release 发布完成: https://cnb.cool/$CnbRepo/-/releases/tag/$Tag" -ForegroundColor Green
