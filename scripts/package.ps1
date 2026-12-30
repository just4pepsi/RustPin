# 一键本地校验、编译 Release 单文件并按通道（dev / release）打包为便携版产物
param(
    [ValidateSet("dev", "release")]
    [string]$Channel = "release",
    [switch]$SkipChecks
)

$ErrorActionPreference = "Stop"

if (-not $SkipChecks) {
    Write-Host "==> 1/4 检查代码格式..." -ForegroundColor Cyan
    cargo fmt --all -- --check

    Write-Host "==> 2/4 执行 Clippy 静态检查..." -ForegroundColor Cyan
    cargo clippy --workspace --all-targets -- -D warnings

    Write-Host "==> 3/4 运行全部单元测试..." -ForegroundColor Cyan
    cargo test --workspace
} else {
    Write-Host "==> 已跳过格式/Clippy/单测检查（仅用于本地快速调试打包）" -ForegroundColor Yellow
}

Write-Host "==> 4/4 编译 Release 并按 [$Channel] 通道打包..." -ForegroundColor Cyan
cargo build --release

if ($Channel -eq "dev") {
    $exeName = "rustpin-dev-windows-x64.exe"
    $zipName = "RustPin-dev-windows-x64.zip"
} else {
    $exeName = "rustpin-windows-x64.exe"
    $zipName = "RustPin-windows-x64.zip"
}

New-Item -ItemType Directory -Force -Path dist | Out-Null
$exePath = "dist/$exeName"
$shaPath = "dist/$exeName.sha256"
$zipPath = "dist/$zipName"

Copy-Item target/release/rustpin.exe $exePath -Force
$hash = (Get-FileHash -LiteralPath $exePath -Algorithm SHA256).Hash.ToLowerInvariant()
"$hash  $exeName" | Set-Content -LiteralPath $shaPath -Encoding ascii
Compress-Archive -Path $exePath -DestinationPath $zipPath -Force

$sizeKb = [Math]::Round((Get-Item $exePath).Length / 1KB, 1)
Write-Host "打包完成 [$Channel]: $zipPath ($exeName = $sizeKb KB)" -ForegroundColor Green
Write-Host "校验文件: $shaPath" -ForegroundColor DarkGreen
